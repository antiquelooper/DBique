//! PostgreSQL table tools behind the object menu: Table info, SQL to put in the editor, the exact
//! row count, truncate, drop, rename and refreshing a materialized view. Names are quoted with
//! `quote_ident`; values never appear in the statements built here (the templates have `?`).

use futures_util::future::{try_join, try_join4};
use serde::{Deserialize, Serialize};
use tokio_postgres::Client;
use tokio_postgres::error::SqlState;

use super::ddl;
use crate::db::Capped;
use crate::db::mysql::exec::{Job, Runs};
use crate::db::postgres::{Db, exec, get, pg_error, qualified, query_error, quote_ident};
use crate::error::{AppError, Result};

/// Partitions and referencing foreign keys listed at most; the panel says when more exist.
const LIST_LIMIT: usize = 1000;
/// How long a change waits for a lock another session holds, so a Drop behind a long
/// transaction fails with the server's reason instead of hanging with no way to stop it.
const LOCK_TIMEOUT_MS: u32 = 10_000;
/// Longest name PostgreSQL keeps; it cuts longer ones silently.
const MAX_NAME_BYTES: usize = 63;
/// Rows a generated SELECT asks for.
const SELECT_LIMIT: usize = 100;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDetail {
    pub name: String,
    /// `format_type`: `character varying(20)`, `numeric(10,2)`, `public.mood`.
    pub data_type: String,
    pub not_null: bool,
    /// Not for a generated column; its expression is `generated`.
    pub default: Option<String>,
    /// `always` or `by default`.
    pub identity: Option<String>,
    /// The expression of a generated column.
    pub generated: Option<String>,
    pub primary_key: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDetail {
    pub name: String,
    pub unique: bool,
    pub primary: bool,
    /// `false` while an index is being built or after a failed concurrent build.
    pub valid: bool,
    /// `btree`, `hash`, `gin`, …
    pub method: String,
    /// The key columns or expressions, in index order.
    pub columns: Vec<String>,
    /// `INCLUDE` columns.
    pub include: Vec<String>,
    /// The `WHERE` of a partial index.
    pub predicate: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstraintDetail {
    pub name: String,
    /// `primary key`, `unique`, `foreign key`, `check` or `exclusion`.
    pub kind: String,
    /// What the server prints after the name: `FOREIGN KEY (a) REFERENCES t (id) ON DELETE CASCADE`.
    pub definition: String,
    /// `false` for a `NOT VALID` constraint: new rows are checked, old rows are not.
    pub validated: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerDetail {
    pub name: String,
    /// `enabled`, `disabled`, `replica` or `always`.
    pub enabled: String,
    /// `CREATE TRIGGER …`.
    pub definition: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionOf {
    pub schema: String,
    pub table: String,
    /// `FOR VALUES …` or `DEFAULT`.
    pub bound: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartitionDetail {
    pub schema: String,
    pub name: String,
    pub bound: String,
    /// Partitioned itself.
    pub partitioned: bool,
    pub rows_estimate: Option<u64>,
}

/// A foreign key of another table that points at this one.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Referrer {
    pub name: String,
    pub schema: String,
    pub table: String,
    pub definition: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetails {
    pub schema: String,
    pub name: String,
    /// `table`, `partitioned`, `view`, `matview` or `foreign`.
    pub kind: String,
    pub unlogged: bool,
    pub owner: String,
    pub comment: Option<String>,
    /// The planner's estimate; none before the first `ANALYZE`, and for views.
    pub rows_estimate: Option<u64>,
    /// Table data with its TOAST and maps, without the indexes; a partitioned table's partitions.
    pub table_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    pub columns: Vec<ColumnDetail>,
    pub indexes: Vec<IndexDetail>,
    pub constraints: Vec<ConstraintDetail>,
    pub triggers: Vec<TriggerDetail>,
    /// `RANGE (created)` of a partitioned table.
    pub partition_key: Option<String>,
    /// Set when this table is a partition.
    pub partition_of: Option<PartitionOf>,
    pub partitions: Vec<PartitionDetail>,
    pub partitions_truncated: bool,
    pub referenced_by: Vec<Referrer>,
    pub referenced_by_truncated: bool,
    pub ddl: String,
}

const HEADER: &str = "\
    SELECT c.oid, c.relkind::text, c.relpersistence = 'u', pg_get_userbyid(c.relowner)::text, \
    obj_description(c.oid, 'pg_class'), \
    CASE WHEN c.relkind = 'p' THEN \
      (SELECT sum(greatest(x.reltuples, 0))::float8 FROM pg_partition_tree(c.oid) pt \
       JOIN pg_class x ON x.oid = pt.relid WHERE pt.isleaf) \
    WHEN c.relkind IN ('r', 'm') AND c.reltuples >= 0 THEN c.reltuples::float8 END, \
    CASE WHEN c.relkind = 'p' THEN \
      (SELECT sum(pg_table_size(pt.relid))::int8 FROM pg_partition_tree(c.oid) pt WHERE pt.isleaf) \
    WHEN c.relkind IN ('r', 'm') THEN pg_table_size(c.oid) END, \
    CASE WHEN c.relkind = 'p' THEN \
      (SELECT sum(pg_indexes_size(pt.relid))::int8 FROM pg_partition_tree(c.oid) pt WHERE pt.isleaf) \
    WHEN c.relkind IN ('r', 'm') THEN pg_indexes_size(c.oid) END, \
    CASE WHEN c.relkind = 'p' THEN pg_get_partkeydef(c.oid) END, \
    pg_get_expr(c.relpartbound, c.oid), \
    (SELECT ARRAY[pn.nspname::text, pc.relname::text] FROM pg_inherits i \
     JOIN pg_class pc ON pc.oid = i.inhparent JOIN pg_namespace pn ON pn.oid = pc.relnamespace \
     WHERE i.inhrelid = c.oid AND c.relispartition) \
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'v', 'm', 'f')";

fn kind_name(relkind: &str) -> &'static str {
    match relkind {
        "p" => "partitioned",
        "v" => "view",
        "m" => "matview",
        "f" => "foreign",
        _ => "table",
    }
}

/// An estimate or size as the panel counts it; `float4` estimates come as `f64`.
fn count(n: Option<f64>) -> Option<u64> {
    n.map(|n| n.max(0.0).round() as u64)
}

fn bytes(n: Option<i64>) -> Option<u64> {
    n.and_then(|n| u64::try_from(n).ok())
}

/// Everything the Table info panel shows about `schema.name`.
pub async fn table_details(
    db: &Db,
    database: &str,
    schema: &str,
    name: &str,
) -> Result<TableDetails> {
    db.with(Some(database), async |c| details(c, schema, name).await)
        .await
}

async fn details(c: &Client, schema: &str, name: &str) -> Result<TableDetails> {
    let head = c
        .query_opt(HEADER, &[&schema, &name])
        .await
        .map_err(pg_error)?
        .ok_or_else(|| AppError::NotFound(format!("{schema}.{name} not found")))?;
    let oid: u32 = get(&head, 0)?;
    let relkind: String = get(&head, 1)?;
    let bound: Option<String> = get(&head, 9)?;
    let parent: Option<Vec<String>> = get(&head, 10)?;
    let (columns, indexes, constraints, triggers) = try_join4(
        columns(c, oid),
        indexes(c, oid),
        constraints(c, oid),
        triggers(c, oid),
    )
    .await?;
    let (partitions, referenced_by) =
        try_join(partitions(c, oid, relkind == "p"), referenced_by(c, oid)).await?;
    let view = matches!(relkind.as_str(), "v" | "m");
    let ddl = if view {
        let mut statements = vec![ddl::view_ddl(c, schema, name).await?];
        statements.extend(ddl::view_extras(c, schema, name).await?);
        ddl::script(&statements)
    } else {
        ddl::table_ddl(c, schema, name).await?.script()
    };
    Ok(TableDetails {
        schema: schema.into(),
        name: name.into(),
        kind: kind_name(&relkind).into(),
        unlogged: get(&head, 2)?,
        owner: get(&head, 3)?,
        comment: get(&head, 4)?,
        rows_estimate: count(get(&head, 5)?),
        table_bytes: bytes(get(&head, 6)?),
        index_bytes: bytes(get(&head, 7)?),
        columns,
        indexes,
        constraints,
        triggers,
        partition_key: get(&head, 8)?,
        partition_of: match (parent.as_deref(), bound) {
            (Some([schema, table]), Some(bound)) => Some(PartitionOf {
                schema: schema.clone(),
                table: table.clone(),
                bound,
            }),
            _ => None,
        },
        partitions: partitions.items,
        partitions_truncated: partitions.truncated,
        referenced_by: referenced_by.items,
        referenced_by_truncated: referenced_by.truncated,
        ddl,
    })
}

async fn columns(c: &Client, oid: u32) -> Result<Vec<ColumnDetail>> {
    c.query(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
         pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, a.attgenerated::text, \
         col_description(a.attrelid, a.attnum), \
         EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid AND i.indisprimary \
                 AND a.attnum = ANY (i.indkey)) \
         FROM pg_attribute a \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        let expression: Option<String> = get(row, 3)?;
        let generated = !get::<String>(row, 5)?.is_empty();
        Ok(ColumnDetail {
            name: get(row, 0)?,
            data_type: get(row, 1)?,
            not_null: get(row, 2)?,
            default: expression.clone().filter(|_| !generated),
            identity: match get::<String>(row, 4)?.as_str() {
                "a" => Some("always".into()),
                "d" => Some("by default".into()),
                _ => None,
            },
            generated: expression.filter(|_| generated),
            primary_key: get(row, 7)?,
            comment: get(row, 6)?,
        })
    })
    .collect()
}

async fn indexes(c: &Client, oid: u32) -> Result<Vec<IndexDetail>> {
    c.query(
        "SELECT ic.relname::text, i.indisunique, i.indisprimary, i.indisvalid, am.amname::text, \
         ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) \
               FROM generate_series(1, i.indnkeyatts) AS k ORDER BY k), \
         ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) \
               FROM generate_series(i.indnkeyatts + 1, i.indnatts) AS k ORDER BY k), \
         pg_get_expr(i.indpred, i.indrelid), obj_description(i.indexrelid, 'pg_class') \
         FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
         JOIN pg_am am ON am.oid = ic.relam \
         WHERE i.indrelid = $1 ORDER BY i.indisprimary DESC, ic.relname",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        Ok(IndexDetail {
            name: get(row, 0)?,
            unique: get(row, 1)?,
            primary: get(row, 2)?,
            valid: get(row, 3)?,
            method: get(row, 4)?,
            columns: get(row, 5)?,
            include: get(row, 6)?,
            predicate: get(row, 7)?,
            comment: get(row, 8)?,
        })
    })
    .collect()
}

async fn constraints(c: &Client, oid: u32) -> Result<Vec<ConstraintDetail>> {
    c.query(
        "SELECT con.conname::text, con.contype::text, pg_get_constraintdef(con.oid, true), \
         con.convalidated \
         FROM pg_constraint con \
         WHERE con.conrelid = $1 AND con.contype IN ('p', 'u', 'f', 'c', 'x') \
         ORDER BY CASE con.contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 \
                  WHEN 'c' THEN 3 ELSE 4 END, con.conname",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        let kind = match get::<String>(row, 1)?.as_str() {
            "p" => "primary key",
            "u" => "unique",
            "f" => "foreign key",
            "c" => "check",
            _ => "exclusion",
        };
        Ok(ConstraintDetail {
            name: get(row, 0)?,
            kind: kind.into(),
            definition: get(row, 2)?,
            validated: get(row, 3)?,
        })
    })
    .collect()
}

async fn triggers(c: &Client, oid: u32) -> Result<Vec<TriggerDetail>> {
    c.query(
        "SELECT t.tgname::text, t.tgenabled::text, pg_get_triggerdef(t.oid, true) \
         FROM pg_trigger t WHERE t.tgrelid = $1 AND NOT t.tgisinternal ORDER BY t.tgname",
        &[&oid],
    )
    .await
    .map_err(pg_error)?
    .iter()
    .map(|row| {
        let enabled = match get::<String>(row, 1)?.as_str() {
            "D" => "disabled",
            "R" => "replica",
            "A" => "always",
            _ => "enabled",
        };
        Ok(TriggerDetail {
            name: get(row, 0)?,
            enabled: enabled.into(),
            definition: get(row, 2)?,
        })
    })
    .collect()
}

/// The partitions directly under a partitioned table.
async fn partitions(c: &Client, oid: u32, partitioned: bool) -> Result<Capped<PartitionDetail>> {
    if !partitioned {
        return Ok(Capped::new(Vec::new(), LIST_LIMIT));
    }
    let rows = c
        .query(
            "SELECT n.nspname::text, x.relname::text, pg_get_expr(x.relpartbound, x.oid), \
             x.relkind = 'p', CASE WHEN x.reltuples >= 0 THEN x.reltuples::float8 END \
             FROM pg_inherits i JOIN pg_class x ON x.oid = i.inhrelid \
             JOIN pg_namespace n ON n.oid = x.relnamespace \
             WHERE i.inhparent = $1 ORDER BY n.nspname, x.relname LIMIT $2",
            &[&oid, &(LIST_LIMIT as i64 + 1)],
        )
        .await
        .map_err(pg_error)?;
    let items = rows
        .iter()
        .map(|row| {
            Ok(PartitionDetail {
                schema: get(row, 0)?,
                name: get(row, 1)?,
                bound: get(row, 2)?,
                partitioned: get(row, 3)?,
                rows_estimate: count(get(row, 4)?),
            })
        })
        .collect::<Result<_>>()?;
    Ok(Capped::new(items, LIST_LIMIT))
}

/// Foreign keys of other tables that point at `oid`; the copies a partitioned table makes on its
/// partitions are not listed.
async fn referenced_by(c: &Client, oid: u32) -> Result<Capped<Referrer>> {
    let rows = c
        .query(
            "SELECT con.conname::text, n.nspname::text, x.relname::text, \
             pg_get_constraintdef(con.oid, true) \
             FROM pg_constraint con JOIN pg_class x ON x.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = x.relnamespace \
             WHERE con.confrelid = $1 AND con.contype = 'f' AND con.conparentid = 0 \
             ORDER BY n.nspname, x.relname, con.conname LIMIT $2",
            &[&oid, &(LIST_LIMIT as i64 + 1)],
        )
        .await
        .map_err(pg_error)?;
    let items = rows
        .iter()
        .map(|row| {
            Ok(Referrer {
                name: get(row, 0)?,
                schema: get(row, 1)?,
                table: get(row, 2)?,
                definition: get(row, 3)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Capped::new(items, LIST_LIMIT))
}

// --- SQL for the editor ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Generate {
    Select,
    Insert,
    Update,
    Delete,
    Create,
}

/// A column as the templates need it.
#[derive(Debug, PartialEq, Eq)]
struct TemplateColumn {
    name: String,
    /// Generated columns and `GENERATED ALWAYS` identity columns refuse values.
    read_only: bool,
}

/// A statement for the relation, to go in an editor: a template, or its `CREATE`.
pub async fn generate(
    db: &Db,
    database: &str,
    schema: &str,
    name: &str,
    what: Generate,
) -> Result<String> {
    db.with(Some(database), async |c| {
        let (oid, relkind) = relation(c, schema, name).await?;
        if what == Generate::Create {
            return if matches!(relkind.as_str(), "v" | "m") {
                let mut statements = vec![ddl::view_ddl(c, schema, name).await?];
                statements.extend(ddl::view_extras(c, schema, name).await?);
                Ok(ddl::script(&statements))
            } else {
                Ok(ddl::table_ddl(c, schema, name).await?.script())
            };
        }
        let columns = c
            .query(
                "SELECT a.attname::text, a.attgenerated <> '' OR a.attidentity = 'a' \
                 FROM pg_attribute a \
                 WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY a.attnum",
                &[&oid],
            )
            .await
            .map_err(pg_error)?
            .iter()
            .map(|row| {
                Ok(TemplateColumn {
                    name: get(row, 0)?,
                    read_only: get(row, 1)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let key = c
            .query(
                "SELECT a.attname::text FROM pg_index i \
                 CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY AS k(num, ord) \
                 JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.num \
                 WHERE i.indrelid = $1 AND i.indisprimary ORDER BY k.ord",
                &[&oid],
            )
            .await
            .map_err(pg_error)?
            .iter()
            .map(|row| get(row, 0))
            .collect::<Result<Vec<String>>>()?;
        template_sql(what, schema, name, &columns, &key)
    })
    .await
}

/// A skeleton for the relation: `?` stands where a value goes. `?` is a syntax error where it
/// stands, so a template never runs before it is filled in.
fn template_sql(
    what: Generate,
    schema: &str,
    name: &str,
    columns: &[TemplateColumn],
    key: &[String],
) -> Result<String> {
    let target = qualified(schema, name);
    let writable: Vec<&TemplateColumn> = columns.iter().filter(|c| !c.read_only).collect();
    let names = |columns: &[&TemplateColumn]| {
        columns
            .iter()
            .map(|c| quote_ident(&c.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if what == Generate::Select {
        let lines: Vec<String> = columns
            .iter()
            .map(|c| format!("  {}", quote_ident(&c.name)))
            .collect();
        return Ok(format!(
            "SELECT\n{}\nFROM {target}\nLIMIT {SELECT_LIMIT};\n",
            lines.join(",\n")
        ));
    }
    if what == Generate::Insert {
        if writable.is_empty() {
            return Err(AppError::Invalid(
                "The table has no writable columns".into(),
            ));
        }
        return Ok(format!(
            "INSERT INTO {target} ({})\nVALUES ({});\n",
            names(&writable),
            vec!["?"; writable.len()].join(", ")
        ));
    }
    // UPDATE and DELETE find the row by its primary key; without one, by every column.
    let keyed = !key.is_empty() && key.iter().all(|k| columns.iter().any(|c| &c.name == k));
    let matched: Vec<&str> = if keyed {
        key.iter().map(String::as_str).collect()
    } else {
        columns.iter().map(|c| c.name.as_str()).collect()
    };
    let note = if keyed {
        ""
    } else {
        "-- No primary key: rows are matched on every column, so identical rows change together.\n"
    };
    let wheres = matched
        .iter()
        .map(|k| format!("{} = ?", quote_ident(k)))
        .collect::<Vec<_>>()
        .join("\n  AND ");
    if what == Generate::Delete {
        return Ok(format!("{note}DELETE FROM {target}\nWHERE {wheres};\n"));
    }
    let mut set: Vec<&TemplateColumn> = writable
        .iter()
        .copied()
        .filter(|c| !keyed || !key.contains(&c.name))
        .collect();
    if set.is_empty() {
        set.clone_from(&writable);
    }
    if set.is_empty() {
        return Err(AppError::Invalid(
            "The table has no writable columns".into(),
        ));
    }
    let sets = set
        .iter()
        .map(|c| format!("{} = ?", quote_ident(&c.name)))
        .collect::<Vec<_>>()
        .join(",\n    ");
    Ok(format!(
        "{note}UPDATE {target}\nSET {sets}\nWHERE {wheres};\n"
    ))
}

// --- Changes ---

/// The server's own schemas (`pg_catalog`, `information_schema`, `pg_toast`, …) keep their
/// tables; the tree does not list them, and a command that names one is refused.
pub(super) fn refuse_system(schema: &str) -> Result<()> {
    if schema.starts_with("pg_") || schema == "information_schema" {
        return Err(AppError::Invalid(format!("{schema} is a system schema")));
    }
    Ok(())
}

/// The oid and `pg_class.relkind` of `schema.name`: a table, view, materialized view or foreign
/// table.
async fn relation(c: &Client, schema: &str, name: &str) -> Result<(u32, String)> {
    let row = c
        .query_opt(
            "SELECT c.oid, c.relkind::text FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'v', 'm', 'f')",
            &[&schema, &name],
        )
        .await
        .map_err(pg_error)?
        .ok_or_else(|| AppError::NotFound(format!("{schema}.{name} not found")))?;
    Ok((get(&row, 0)?, get(&row, 1)?))
}

/// What `DROP` and `ALTER` call a relation of this `relkind`.
fn noun(relkind: &str) -> &'static str {
    match relkind {
        "v" => "VIEW",
        "m" => "MATERIALIZED VIEW",
        "f" => "FOREIGN TABLE",
        _ => "TABLE",
    }
}

/// Runs the statement `statement` builds for the relation's `relkind`, giving up on a lock held
/// longer than `LOCK_TIMEOUT_MS`. The pool's reset puts the timeout back.
async fn change(
    db: &Db,
    database: &str,
    schema: &str,
    name: &str,
    statement: impl FnOnce(&str) -> String,
) -> Result<()> {
    refuse_system(schema)?;
    db.with(Some(database), async |c| {
        let (_, relkind) = relation(c, schema, name).await?;
        c.batch_execute(&format!(
            "SET lock_timeout = {LOCK_TIMEOUT_MS}; {}",
            statement(&relkind)
        ))
        .await
        .map_err(pg_error)
    })
    .await
}

/// Exact `count(*)`, given up by the server after 30 s.
pub async fn count_rows(db: &Db, database: &str, schema: &str, name: &str) -> Result<u64> {
    exec::count_rows(
        db,
        Some(database),
        &format!("SELECT * FROM {}", qualified(schema, name)),
    )
    .await
}

/// `TRUNCATE TABLE`; tables that foreign keys point at are refused with the server's hint.
pub async fn truncate_table(db: &Db, database: &str, schema: &str, name: &str) -> Result<()> {
    change(db, database, schema, name, |_| {
        format!("TRUNCATE TABLE {}", qualified(schema, name))
    })
    .await
}

/// `DROP TABLE`, `DROP VIEW`, … by what the relation is. Dependent objects are not dropped: the
/// server refuses and names them.
pub async fn drop_table(db: &Db, database: &str, schema: &str, name: &str) -> Result<()> {
    change(db, database, schema, name, |relkind| {
        format!("DROP {} {}", noun(relkind), qualified(schema, name))
    })
    .await
}

pub async fn rename_table(
    db: &Db,
    database: &str,
    schema: &str,
    from: &str,
    to: &str,
) -> Result<()> {
    let to = to.trim();
    if to.is_empty() {
        return Err(AppError::Invalid("The new name is required".into()));
    }
    if to == from {
        return Err(AppError::Invalid(
            "The new name is the same as the old one".into(),
        ));
    }
    if to.len() > MAX_NAME_BYTES {
        return Err(AppError::Invalid(format!(
            "A name is at most {MAX_NAME_BYTES} bytes long"
        )));
    }
    change(db, database, schema, from, |relkind| {
        format!(
            "ALTER {} {} RENAME TO {}",
            noun(relkind),
            qualified(schema, from),
            quote_ident(to)
        )
    })
    .await
}

/// `REFRESH MATERIALIZED VIEW`, which can take long: `request_id` names it for `cancel`. It
/// locks the view against reads meanwhile; a cancelled refresh leaves the old rows. Waiting for
/// a lock another session holds is bounded like in `change`; the refresh itself is not.
pub async fn refresh_matview(
    db: &Db,
    runs: &Runs,
    request_id: &str,
    database: &str,
    schema: &str,
    name: &str,
) -> Result<()> {
    refuse_system(schema)?;
    // Registered before connecting, so a Cancel pressed early is not lost.
    let job = runs.start(request_id);
    let c = db.get(Some(database)).await?;
    job.on_postgres(&c);
    let sql = format!("REFRESH MATERIALIZED VIEW {}", qualified(schema, name));
    let ran = async {
        c.batch_execute(&format!("SET lock_timeout = {LOCK_TIMEOUT_MS}"))
            .await?;
        c.batch_execute(&sql).await
    }
    .await;
    let stopped = Job::clone(&job);
    drop(job);
    // A cancel request already on its way would hit the next borrower's statement.
    if !stopped.cancelled() {
        c.release();
    }
    match ran {
        Err(e) if stopped.cancelled() && e.code() == Some(&SqlState::QUERY_CANCELED) => {
            Err(AppError::Query("Cancelled".into()))
        }
        Err(e) => Err(query_error(&e, &sql)),
        Ok(()) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, read_only: bool) -> TemplateColumn {
        TemplateColumn {
            name: name.into(),
            read_only,
        }
    }

    fn sql(what: Generate, columns: &[TemplateColumn], key: &[&str]) -> String {
        let key: Vec<String> = key.iter().map(ToString::to_string).collect();
        template_sql(what, "my schema", "T", columns, &key).unwrap()
    }

    #[test]
    fn templates_quote_names_and_leave_values_as_question_marks() {
        let columns = [
            column("id", true),
            column("Name", false),
            column("n", false),
        ];
        assert_eq!(
            sql(Generate::Select, &columns, &["id"]),
            "SELECT\n  \"id\",\n  \"Name\",\n  \"n\"\nFROM \"my schema\".\"T\"\nLIMIT 100;\n"
        );
        // A generated or `ALWAYS` identity column takes no value.
        assert_eq!(
            sql(Generate::Insert, &columns, &["id"]),
            "INSERT INTO \"my schema\".\"T\" (\"Name\", \"n\")\nVALUES (?, ?);\n"
        );
        // The key stays out of SET and goes in WHERE.
        let columns = [column("id", false), column("Name", false)];
        assert_eq!(
            sql(Generate::Update, &columns, &["id"]),
            "UPDATE \"my schema\".\"T\"\nSET \"Name\" = ?\nWHERE \"id\" = ?;\n"
        );
        assert_eq!(
            sql(Generate::Delete, &columns, &["id"]),
            "DELETE FROM \"my schema\".\"T\"\nWHERE \"id\" = ?;\n"
        );
    }

    #[test]
    fn without_a_primary_key_rows_are_matched_on_every_column() {
        let columns = [column("a", false), column("b", false)];
        let delete = sql(Generate::Delete, &columns, &[]);
        assert!(delete.starts_with("-- No primary key"), "{delete}");
        assert!(
            delete.ends_with("WHERE \"a\" = ?\n  AND \"b\" = ?;\n"),
            "{delete}"
        );
        // A key naming a column the table lacks is no key.
        assert_eq!(delete, sql(Generate::Delete, &columns, &["gone"]));
    }

    #[test]
    fn templates_refuse_a_table_nothing_can_be_written_to() {
        let columns = [column("g", true)];
        for what in [Generate::Insert, Generate::Update] {
            assert!(template_sql(what, "s", "t", &columns, &[]).is_err());
        }
        // A table that is all key still updates: its key columns are what SET names.
        let columns = [column("a", false)];
        assert_eq!(
            sql(Generate::Update, &columns, &["a"]),
            "UPDATE \"my schema\".\"T\"\nSET \"a\" = ?\nWHERE \"a\" = ?;\n"
        );
    }

    #[test]
    fn system_schemas_are_refused() {
        for schema in ["pg_catalog", "pg_toast", "pg_temp_3", "information_schema"] {
            assert!(refuse_system(schema).is_err(), "{schema}");
        }
        for schema in ["public", "pgx", "PG_x"] {
            assert!(refuse_system(schema).is_ok(), "{schema}");
        }
    }

    #[test]
    fn drop_and_rename_use_the_word_of_the_relation() {
        let words: Vec<_> = ["r", "p", "v", "m", "f"].map(noun).into();
        assert_eq!(
            words,
            [
                "TABLE",
                "TABLE",
                "VIEW",
                "MATERIALIZED VIEW",
                "FOREIGN TABLE"
            ]
        );
    }

    #[test]
    fn estimates_and_sizes_are_never_negative() {
        assert_eq!(count(Some(-1.0)), Some(0));
        assert_eq!(count(Some(12.6)), Some(13));
        assert_eq!(count(None), None);
        assert_eq!(bytes(Some(-5)), None);
        assert_eq!(bytes(Some(5)), Some(5));
    }
}
