//! SQLite table tools behind the object menu: Table info, SQL to put in the editor, the exact
//! row count, emptying, dropping and renaming. Names are quoted with `quote_ident`; values never
//! appear in the statements built here.

use rusqlite::{Connection, OptionalExtension, Row};
use serde::Serialize;

// SQLite quotes names like PostgreSQL and standard SQL, and its menu offers the same statements.
use crate::db::postgres::quote_ident;
use crate::db::postgres::tools::table::Generate;
use crate::db::sqlite::{Db, MAIN, exec, query_error, quote_schema};
use crate::error::{AppError, Result};

/// Rows a generated SELECT asks for.
const SELECT_LIMIT: usize = 100;
/// Stands where a template wants a value. Not `?`: SQLite runs an unbound `?` as NULL, while
/// this is a syntax error, so a template never runs before it is filled in.
const VALUE: &str = "<value>";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDetail {
    pub name: String,
    /// As declared; empty for a column declared without a type.
    pub data_type: String,
    pub not_null: bool,
    pub default: Option<String>,
    /// Position in the primary key from 1; 0 when not in it.
    pub primary_key: u32,
    /// `virtual` or `stored` for a generated column.
    pub generated: Option<String>,
    /// A hidden column of a virtual table, which `SELECT *` leaves out.
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexColumn {
    /// None for an expression.
    pub name: Option<String>,
    pub desc: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDetail {
    pub name: String,
    pub unique: bool,
    /// `c` for `CREATE INDEX`, `u` for a `UNIQUE` constraint, `pk` for the `PRIMARY KEY`.
    pub origin: String,
    /// Has a `WHERE`.
    pub partial: bool,
    /// The key columns in index order.
    pub columns: Vec<IndexColumn>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyDetail {
    pub columns: Vec<String>,
    pub ref_table: String,
    /// Empty when the key points at the parent's primary key.
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerDetail {
    pub name: String,
    /// `CREATE TRIGGER …` as stored.
    pub definition: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetails {
    pub name: String,
    /// `table`, `view` or `virtual`.
    pub kind: String,
    pub without_rowid: bool,
    pub strict: bool,
    pub columns: Vec<ColumnDetail>,
    pub indexes: Vec<IndexDetail>,
    pub foreign_keys: Vec<ForeignKeyDetail>,
    pub triggers: Vec<TriggerDetail>,
    /// The stored `CREATE` text, then the indexes and triggers of the table.
    pub ddl: String,
}

/// The rows `sql` gives for `params`.
fn rows<T>(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    row: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = c.prepare(sql).map_err(query_error)?;
    stmt.query_map(params, row)
        .and_then(Iterator::collect)
        .map_err(query_error)
}

fn not_found(name: &str) -> AppError {
    AppError::NotFound(format!("{name} not found"))
}

/// `"schema"."table"`: a bare name would be looked up in every attached database too.
fn in_schema(schema: &str, table: &str) -> String {
    format!("{}.{}", quote_schema(schema), quote_ident(table))
}

/// As the editor gets it: a table of `main` by its bare name, as before databases were attached.
fn qualified(schema: &str, table: &str) -> String {
    if schema.eq_ignore_ascii_case(MAIN) {
        quote_ident(table)
    } else {
        in_schema(schema, table)
    }
}

/// Everything the Table info panel shows about a table or view of `schema`.
pub async fn table_details(db: &Db, schema: &str, name: &str) -> Result<TableDetails> {
    let (schema, name) = (schema.to_string(), name.to_string());
    db.with(move |c| details(c, &schema, &name)).await
}

fn details(c: &Connection, schema: &str, name: &str) -> Result<TableDetails> {
    let (kind, without_rowid, strict) = c
        .query_row(
            "SELECT type, wr, strict FROM pragma_table_list(?1) WHERE schema = ?2 COLLATE NOCASE",
            [name, schema],
            |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(query_error)?
        .ok_or_else(|| not_found(name))?;

    let columns = rows(
        c,
        "SELECT name, type, \"notnull\", dflt_value, pk, hidden \
         FROM pragma_table_xinfo(?1, ?2) ORDER BY cid",
        [name, schema],
        |row| {
            let hidden: i64 = row.get(5)?;
            Ok(ColumnDetail {
                name: row.get(0)?,
                data_type: row.get(1)?,
                not_null: row.get(2)?,
                default: row.get(3)?,
                primary_key: row.get(4)?,
                generated: match hidden {
                    2 => Some("virtual".into()),
                    3 => Some("stored".into()),
                    _ => None,
                },
                hidden: hidden == 1,
            })
        },
    )?;

    let parts = rows(
        c,
        "SELECT il.name, il.\"unique\", il.origin, il.partial, ii.name, ii.\"desc\" \
         FROM pragma_index_list(?1, ?2) il JOIN pragma_index_xinfo(il.name, ?2) ii \
         WHERE ii.key ORDER BY il.origin <> 'pk', il.name, ii.seqno",
        [name, schema],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                IndexColumn {
                    name: row.get(4)?,
                    desc: row.get(5)?,
                },
            ))
        },
    )?;
    let mut indexes: Vec<IndexDetail> = Vec::new();
    for (index, unique, origin, partial, column) in parts {
        match indexes.last_mut() {
            Some(last) if last.name == index => last.columns.push(column),
            _ => indexes.push(IndexDetail {
                name: index,
                unique,
                origin,
                partial,
                columns: vec![column],
            }),
        }
    }

    let parts = rows(
        c,
        "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete \
         FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
        [name, schema],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;
    let mut keys: Vec<(i64, ForeignKeyDetail)> = Vec::new();
    for (id, ref_table, from, to, on_update, on_delete) in parts {
        match keys.last_mut() {
            Some((last, key)) if *last == id => {
                key.columns.push(from);
                key.ref_columns.extend(to);
            }
            _ => keys.push((
                id,
                ForeignKeyDetail {
                    columns: vec![from],
                    ref_table,
                    ref_columns: to.into_iter().collect(),
                    on_update,
                    on_delete,
                },
            )),
        }
    }

    let triggers = rows(
        c,
        &format!(
            "SELECT name, sql FROM {}.sqlite_schema \
             WHERE type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE ORDER BY name",
            quote_schema(schema)
        ),
        [name],
        |row| {
            Ok(TriggerDetail {
                name: row.get(0)?,
                definition: row.get(1)?,
            })
        },
    )?;

    Ok(TableDetails {
        name: name.into(),
        kind: match kind.as_str() {
            "view" => "view",
            "virtual" => "virtual",
            _ => "table",
        }
        .into(),
        without_rowid,
        strict,
        columns,
        indexes,
        foreign_keys: keys.into_iter().map(|(_, key)| key).collect(),
        triggers,
        ddl: ddl(c, schema, name)?,
    })
}

/// The stored `CREATE` of the table or view, then its indexes and triggers, each ended by `;`.
/// The indexes SQLite makes for `PRIMARY KEY` and `UNIQUE` have no text: the table's covers them.
fn ddl(c: &Connection, schema: &str, name: &str) -> Result<String> {
    let statements: Vec<String> = rows(
        c,
        &format!(
            "SELECT sql FROM {}.sqlite_schema \
             WHERE tbl_name = ?1 COLLATE NOCASE AND sql IS NOT NULL \
             ORDER BY CASE type WHEN 'index' THEN 1 WHEN 'trigger' THEN 2 ELSE 0 END, name",
            quote_schema(schema)
        ),
        [name],
        |row| row.get(0),
    )?;
    if statements.is_empty() {
        return Err(not_found(name));
    }
    Ok(statements
        .iter()
        .map(|s| format!("{s};\n"))
        .collect::<Vec<_>>()
        .join("\n"))
}

// --- SQL for the editor ---

/// A column as the templates need it.
struct TemplateColumn {
    name: String,
    /// `table_xinfo.hidden`: 1 for a virtual table's hidden column, 2 and 3 for generated ones.
    hidden: i64,
    /// Position in the primary key from 1; 0 when not in it.
    pk: i64,
}

/// A statement for the table or view of `schema`, to go in an editor: a template, or its
/// `CREATE`.
pub async fn generate(db: &Db, schema: &str, name: &str, what: Generate) -> Result<String> {
    let (schema, name) = (schema.to_string(), name.to_string());
    db.with(move |c| {
        if what == Generate::Create {
            return ddl(c, &schema, &name);
        }
        let columns = rows(
            c,
            "SELECT name, hidden, pk FROM pragma_table_xinfo(?1, ?2) ORDER BY cid",
            [&name, &schema],
            |row| {
                Ok(TemplateColumn {
                    name: row.get(0)?,
                    hidden: row.get(1)?,
                    pk: row.get(2)?,
                })
            },
        )?;
        if columns.is_empty() {
            return Err(not_found(&name));
        }
        template_sql(what, &qualified(&schema, &name), &columns)
    })
    .await
}

/// A skeleton for `target`, the quoted table: `VALUE` stands where a value goes.
fn template_sql(what: Generate, target: &str, columns: &[TemplateColumn]) -> Result<String> {
    // A virtual table's hidden columns stay out, as they do from `SELECT *`.
    let shown: Vec<&TemplateColumn> = columns.iter().filter(|c| c.hidden != 1).collect();
    if what == Generate::Select {
        let lines: Vec<String> = shown
            .iter()
            .map(|c| format!("  {}", quote_ident(&c.name)))
            .collect();
        return Ok(format!(
            "SELECT\n{}\nFROM {target}\nLIMIT {SELECT_LIMIT};\n",
            lines.join(",\n")
        ));
    }
    // Generated columns take no value.
    let writable: Vec<&str> = shown
        .iter()
        .filter(|c| c.hidden == 0)
        .map(|c| c.name.as_str())
        .collect();
    if writable.is_empty() && what != Generate::Delete {
        return Err(AppError::Invalid(
            "The table has no writable columns".into(),
        ));
    }
    if what == Generate::Insert {
        let names: Vec<String> = writable.iter().map(|n| quote_ident(n)).collect();
        return Ok(format!(
            "INSERT INTO {target} ({})\nVALUES ({});\n",
            names.join(", "),
            vec![VALUE; writable.len()].join(", ")
        ));
    }
    // UPDATE and DELETE find the row by its primary key; without one, by every column.
    let mut key: Vec<&TemplateColumn> = shown.iter().copied().filter(|c| c.pk > 0).collect();
    key.sort_by_key(|c| c.pk);
    let key: Vec<&str> = key.iter().map(|c| c.name.as_str()).collect();
    let (matched, note): (Vec<&str>, &str) = if key.is_empty() {
        (
            shown.iter().map(|c| c.name.as_str()).collect(),
            "-- No primary key: rows are matched on every column, so identical rows change together.\n",
        )
    } else {
        (key.clone(), "")
    };
    let equals = |name: &&str| format!("{} = {VALUE}", quote_ident(name));
    let wheres = matched
        .iter()
        .map(equals)
        .collect::<Vec<_>>()
        .join("\n  AND ");
    if what == Generate::Delete {
        return Ok(format!("{note}DELETE FROM {target}\nWHERE {wheres};\n"));
    }
    // The key stays out of SET, unless the table is all key.
    let mut set: Vec<&str> = writable
        .iter()
        .copied()
        .filter(|n| !key.contains(n))
        .collect();
    if set.is_empty() {
        set = writable;
    }
    let sets = set.iter().map(equals).collect::<Vec<_>>().join(",\n    ");
    Ok(format!(
        "{note}UPDATE {target}\nSET {sets}\nWHERE {wheres};\n"
    ))
}

// --- Changes ---

/// Exact `COUNT(*)`, given up after 30 s.
pub async fn count_rows(db: &Db, schema: &str, name: &str) -> Result<u64> {
    exec::count_rows(db, &format!("SELECT * FROM {}", in_schema(schema, name))).await
}

/// Runs one statement that changes the file.
async fn change(db: &Db, sql: String) -> Result<()> {
    db.with(move |c| c.execute(&sql, []).map(drop).map_err(query_error))
        .await
}

/// `DELETE FROM`, as SQLite has no `TRUNCATE`; delete triggers fire for every row.
pub async fn empty_table(db: &Db, schema: &str, name: &str) -> Result<()> {
    change(db, format!("DELETE FROM {}", in_schema(schema, name))).await
}

/// `DROP TABLE` or `DROP VIEW`, by what `name` is.
pub async fn drop_table(db: &Db, schema: &str, name: &str) -> Result<()> {
    let (schema, name) = (schema.to_string(), name.to_string());
    db.with(move |c| {
        let view = c
            .query_row(
                &format!(
                    "SELECT type = 'view' FROM {}.sqlite_schema \
                     WHERE type IN ('table', 'view') AND name = ?1 COLLATE NOCASE",
                    quote_schema(&schema)
                ),
                [&name],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .map_err(query_error)?
            .ok_or_else(|| not_found(&name))?;
        let noun = if view { "VIEW" } else { "TABLE" };
        c.execute(&format!("DROP {noun} {}", in_schema(&schema, &name)), [])
            .map(drop)
            .map_err(query_error)
    })
    .await
}

/// `ALTER TABLE … RENAME TO`. SQLite renames the table in its indexes and triggers and in the
/// views, triggers and foreign keys that name it. A view cannot be renamed.
pub async fn rename_table(db: &Db, schema: &str, from: &str, to: &str) -> Result<()> {
    let to = to.trim();
    if to.is_empty() {
        return Err(AppError::Invalid("The new name is required".into()));
    }
    if to == from {
        return Err(AppError::Invalid(
            "The new name is the same as the old one".into(),
        ));
    }
    change(
        db,
        format!(
            "ALTER TABLE {} RENAME TO {}",
            in_schema(schema, from),
            quote_ident(to)
        ),
    )
    .await
}
