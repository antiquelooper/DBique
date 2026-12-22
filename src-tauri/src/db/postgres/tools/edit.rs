//! PostgreSQL result tools: INSERT/UPDATE/DELETE text for copied rows, filter and key lookups,
//! and applying the edits of a result grid. `preview_sql` writes the statements for the review
//! dialog (literals, text for the human only); `apply` builds the same statements with `$n`
//! parameters and runs them in one transaction. Statement text is built by pure functions (unit
//! tested); the wire types are MySQL's, which are engine-neutral.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use super::sources::row_key;
use crate::db::ROW_LIMIT;
use crate::db::mysql::ColumnKind;
use crate::db::mysql::tools::edit::{EditReport, NewCell, RowEdit, in_order, row_name, validate};
use crate::db::mysql::tools::sql::{Condition, RowColumn, Statement, is_number};
use crate::db::postgres::{Db, error_text, pg_error, quote_ident, text};
use crate::db::protect::postgres_statements;
use crate::error::{AppError, Result};

// --- Text of statements ---

/// A string literal. `standard_conforming_strings` is on (the default since 9.1), so a
/// backslash is itself.
fn quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `"schema"."table"`, or just `"table"` without a schema.
fn table_ref(schema: Option<&str>, table: &str) -> String {
    match schema {
        Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(table)),
        None => quote_ident(table),
    }
}

/// The hex digits of a binary cell: `0x` and whole bytes.
fn bytea_hex(s: &str) -> Option<&str> {
    let hex = s.strip_prefix("0x")?;
    (hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// A result cell as a SQL literal. `kind` says how the cell was rendered: numbers beyond 2^53 and
/// `numeric` arrive as strings but stay bare; `bytea` cells (`0x…`) become `'\x…'::bytea`;
/// everything else (dates, JSON, arrays and ranges in the server's text form) is quoted and read
/// back by the column's type.
fn literal(value: &Value, kind: ColumnKind) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => match kind {
            ColumnKind::Number if is_number(s) => s.clone(),
            ColumnKind::Binary => {
                bytea_hex(s).map_or_else(|| quote_str(s), |hex| format!("'\\x{hex}'::bytea"))
            }
            _ => quote_str(s),
        },
        other => quote_str(&other.to_string()),
    }
}

/// `"col" = 1`, `"col" IS NULL`, or their negations.
fn condition(column: &str, value: &Value, kind: ColumnKind, negate: bool) -> String {
    let name = quote_ident(column);
    match (value.is_null(), negate) {
        (true, false) => format!("{name} IS NULL"),
        (true, true) => format!("{name} IS NOT NULL"),
        (false, false) => format!("{name} = {}", literal(value, kind)),
        (false, true) => format!("{name} <> {}", literal(value, kind)),
    }
}

/// The primary key columns of `pk`, as indexes into `columns`, when all of them are there.
fn key_indexes(columns: &[RowColumn], pk: &[String]) -> Option<Vec<usize>> {
    let found: Vec<usize> = pk
        .iter()
        .filter_map(|k| columns.iter().position(|c| c.name == *k))
        .collect();
    (!pk.is_empty() && found.len() == pk.len()).then_some(found)
}

/// What the table says about its columns: the row key, and the ones a statement cannot give a
/// value (the server refuses). Empty when the table is not known.
#[derive(Debug, Default)]
struct Layout {
    pk: Vec<String>,
    /// Generated columns: no statement writes them.
    generated: Vec<String>,
    /// `GENERATED ALWAYS AS IDENTITY`: only an INSERT with `OVERRIDING SYSTEM VALUE` writes them.
    always: Vec<String>,
}

impl Layout {
    fn is_generated(&self, column: &RowColumn) -> bool {
        self.generated.contains(&column.name)
    }

    fn is_always(&self, column: &RowColumn) -> bool {
        self.always.contains(&column.name)
    }
}

/// Statements for the given result rows. INSERT is one statement with a tuple per row, leaving
/// out generated columns and keeping `GENERATED ALWAYS` identity values with `OVERRIDING SYSTEM
/// VALUE` (as the table export does, so the copy is the same rows). UPDATE and DELETE are one
/// per row, matched on the row key, or, when the result does not hold the whole key, on every
/// selected column, for one row only (PostgreSQL has no `LIMIT` there, so the row is picked by
/// `ctid`) with a comment saying so; `json`, `xml` and `point` columns have no `=`, so that
/// fallback fails on them when run. UPDATE never sets generated or `GENERATED ALWAYS` columns;
/// they still serve as key.
fn row_statements(
    statement: Statement,
    schema: Option<&str>,
    table: &str,
    columns: &[RowColumn],
    rows: &[Vec<Value>],
    layout: &Layout,
) -> Result<String> {
    let pk = layout.pk.as_slice();
    if columns.is_empty() || rows.is_empty() {
        return Err(AppError::Invalid("Select at least one row".into()));
    }
    if rows.iter().any(|row| row.len() != columns.len()) {
        return Err(AppError::Invalid(
            "A row does not have as many cells as there are columns".into(),
        ));
    }
    let target = table_ref(schema, table);
    let names: Vec<String> = columns.iter().map(|c| quote_ident(&c.name)).collect();
    let cell = |row: &[Value], i: usize| literal(&row[i], columns[i].kind);
    if statement == Statement::Insert {
        let kept: Vec<usize> = (0..columns.len())
            .filter(|&i| !layout.is_generated(&columns[i]))
            .collect();
        if kept.is_empty() {
            return Err(AppError::Invalid(
                "Every selected column is generated: there is nothing to insert".into(),
            ));
        }
        let overriding = if kept.iter().any(|&i| layout.is_always(&columns[i])) {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        let tuples: Vec<String> = rows
            .iter()
            .map(|row| {
                let cells: Vec<String> = kept.iter().map(|&i| cell(row, i)).collect();
                format!("({})", cells.join(", "))
            })
            .collect();
        let list: Vec<&str> = kept.iter().map(|&i| names[i].as_str()).collect();
        return Ok(format!(
            "INSERT INTO {target} ({}){overriding}\nVALUES\n  {};\n",
            list.join(", "),
            tuples.join(",\n  ")
        ));
    }

    let keyed = key_indexes(columns, pk);
    let all: Vec<usize> = (0..columns.len()).collect();
    let key = keyed.as_ref().unwrap_or(&all);
    let mut out = String::new();
    if keyed.is_none() {
        out.push_str(&if pk.is_empty() {
            format!("-- {table} has no primary or unique key: rows are matched on every selected column, one at a time.\n")
        } else {
            format!(
                "-- The key ({}) is not selected in full: rows are matched on every selected column, one at a time.\n",
                pk.join(", ")
            )
        });
    }
    // Key columns are not updated; if nothing else was selected, update everything. Columns the
    // server will not write are left out either way.
    let mut set: Vec<usize> = all.iter().copied().filter(|i| !key.contains(i)).collect();
    if set.is_empty() || keyed.is_none() {
        set.clone_from(&all);
    }
    set.retain(|&i| !layout.is_generated(&columns[i]) && !layout.is_always(&columns[i]));
    if statement == Statement::Update && set.is_empty() {
        return Err(AppError::Invalid(
            "Every selected column is generated or GENERATED ALWAYS: there is nothing to update"
                .into(),
        ));
    }
    for row in rows {
        let wheres: Vec<String> = key
            .iter()
            .map(|&i| condition(&columns[i].name, &row[i], columns[i].kind, false))
            .collect();
        let wheres = if keyed.is_some() {
            wheres.join("\n  AND ")
        } else {
            format!(
                "ctid = (SELECT ctid FROM {target} WHERE {} LIMIT 1)",
                wheres.join(" AND ")
            )
        };
        if statement == Statement::Update {
            let sets: Vec<String> = set
                .iter()
                .map(|&i| format!("{} = {}", names[i], cell(row, i)))
                .collect();
            out.push_str(&format!(
                "UPDATE {target}\nSET {}\nWHERE {wheres};\n",
                sets.join(",\n    ")
            ));
        } else {
            out.push_str(&format!("DELETE FROM {target}\nWHERE {wheres};\n"));
        }
    }
    Ok(out)
}

/// ``SELECT * FROM "schema"."table" WHERE … LIMIT n;`` for filters and foreign key lookups.
pub fn select_where(
    schema: Option<&str>,
    table: &str,
    conditions: &[Condition],
    limit: usize,
) -> Result<String> {
    if conditions.is_empty() {
        return Err(AppError::Invalid("A condition is required".into()));
    }
    let wheres: Vec<String> = conditions
        .iter()
        .map(|c| condition(&c.column, &c.value, c.kind, c.negate))
        .collect();
    Ok(format!(
        "SELECT * FROM {} WHERE {} LIMIT {};",
        table_ref(schema, table),
        wheres.join(" AND "),
        limit.clamp(1, ROW_LIMIT)
    ))
}

// --- Edits ---

/// Renders one value of a statement, given its column: a literal for the preview, a `$n` cast to
/// the column's type plus a bound value to apply.
type Slot<'a> = &'a mut dyn FnMut(&str, &Value, ColumnKind) -> String;

/// `` WHERE "k1" = … AND "k2" = … `` over the row's original key.
fn where_clause(row: &RowEdit, slot: Slot<'_>) -> String {
    let terms: Vec<String> = row
        .key
        .iter()
        .map(|k| {
            format!(
                "{} = {}",
                quote_ident(&k.column),
                slot(&k.column, &k.value, k.kind)
            )
        })
        .collect();
    format!(" WHERE {}", terms.join(" AND "))
}

/// The row's `INSERT`, `UPDATE` or `DELETE`, without the closing `;`. Deleting wins over editing.
fn statement(schema: &str, table: &str, row: &RowEdit, slot: Slot<'_>) -> String {
    let target = table_ref(Some(schema), table);
    if row.insert {
        if row.set.is_empty() {
            return format!("INSERT INTO {target} DEFAULT VALUES");
        }
        let names: Vec<String> = row.set.iter().map(|c| quote_ident(&c.column)).collect();
        let values: Vec<String> = row
            .set
            .iter()
            .map(|c| {
                let value = c.value.as_deref().map_or(Value::Null, Value::from);
                slot(&c.column, &value, c.kind)
            })
            .collect();
        return format!(
            "INSERT INTO {target} ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        );
    }
    let head = if row.delete {
        format!("DELETE FROM {target}")
    } else {
        let sets: Vec<String> = row
            .set
            .iter()
            .map(|c| {
                let value = c.value.as_deref().map_or(Value::Null, Value::from);
                format!(
                    "{} = {}",
                    quote_ident(&c.column),
                    slot(&c.column, &value, c.kind)
                )
            })
            .collect();
        format!("UPDATE {target} SET {}", sets.join(", "))
    };
    head + &where_clause(row, slot)
}

/// The statements `apply` runs, one per row and in its order, with values written as SQL
/// literals. For the human to read: nothing here is ever executed.
pub fn preview_sql(schema: &str, table: &str, edits: &[RowEdit]) -> String {
    in_order(edits)
        .map(|(_, row)| {
            let sql = statement(schema, table, row, &mut |_, value, kind| {
                literal(value, kind)
            });
            format!("{sql};")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A cell as the text the server reads through the column's type: NULL as NULL, `0x…` as
/// `\x…`, everything else as it was shown (`true`, `12`, `{1,2}`). `validate` has refused
/// binary cells that are not hex, so the fallback only keeps this total.
fn param(value: &Value, kind: ColumnKind) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) if kind == ColumnKind::Binary => {
            Some(bytea_hex(s).map_or_else(|| s.clone(), |hex| format!("\\x{hex}")))
        }
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// A statement with `$n::text::<column type>` for each value (the text goes to the server as is
/// and its input function reads it, so one rule serves every type), and the values in order.
fn bound(
    types: &HashMap<String, String>,
    build: impl FnOnce(Slot<'_>) -> String,
) -> (String, Vec<Option<String>>) {
    let mut values = Vec::new();
    let sql = build(&mut |column, value, kind| {
        values.push(param(value, kind));
        let ty = types.get(column).map_or("text", String::as_str);
        format!("${}::text::{ty}", values.len())
    });
    (sql, values)
}

// --- Catalog ---

/// One column of a table: its type as SQL writes it, and whether a value can be stored in it.
struct Col {
    name: String,
    /// The type without its modifiers (`character varying`, not `character varying(20)`): an
    /// explicit cast would cut a longer text to fit, while the assignment into the column
    /// refuses it.
    ty: String,
    /// The column's own NOT NULL or its domain's.
    not_null: bool,
    generated: bool,
    /// `GENERATED ALWAYS AS IDENTITY`.
    always: bool,
    /// An identity of either kind, or a default that reads a sequence (`serial`).
    auto: bool,
    /// The column's default, else its domain's.
    default: Option<String>,
}

impl Col {
    /// The server refuses a value for it (except `OVERRIDING SYSTEM VALUE` for an identity).
    fn locked(&self) -> bool {
        self.generated || self.always
    }
}

struct Relation {
    /// `pg_class.relkind`: `r` table, `p` partitioned table, `v` view, `m` materialized view,
    /// `f` foreign table.
    kind: String,
    columns: Vec<Col>,
}

async fn relation(c: &Client, schema: &str, table: &str) -> Result<Option<Relation>> {
    // A domain takes its base domain's default when it is made, but not its NOT NULL.
    const COLUMNS: &str = "SELECT c.relkind::text, a.attname::text, \
         pg_catalog.format_type(a.atttypid, NULL), \
         a.attnotnull OR EXISTS ( \
           WITH RECURSIVE d AS ( \
             SELECT t.typtype, t.typnotnull, t.typbasetype \
             UNION ALL \
             SELECT b.typtype, b.typnotnull, b.typbasetype \
             FROM d JOIN pg_catalog.pg_type b ON b.oid = d.typbasetype \
             WHERE d.typtype = 'd') \
           SELECT 1 FROM d WHERE typtype = 'd' AND typnotnull), \
         a.attgenerated <> '', a.attidentity = 'a', a.attidentity <> '', \
         CASE WHEN a.attgenerated = '' THEN \
           COALESCE(pg_catalog.pg_get_expr(f.adbin, f.adrelid), t.typdefault) END \
         FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 \
           AND NOT a.attisdropped \
         JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
         LEFT JOIN pg_catalog.pg_attrdef f ON f.adrelid = c.oid AND f.adnum = a.attnum \
         WHERE n.nspname = $1::text AND c.relname = $2::text \
         ORDER BY a.attnum";
    let rows = c
        .query(COLUMNS, &[&schema, &table])
        .await
        .map_err(pg_error)?;
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let kind = text(first, 0)?;
    let columns = rows
        .iter()
        .map(|row| {
            let identity: bool = row.try_get(6).map_err(AppError::internal)?;
            let default: Option<String> = row.try_get(7).map_err(AppError::internal)?;
            // `DEFAULT NULL` is kept only to hide a domain's default: `NULL::the_domain`.
            let default = default.filter(|d| !d.starts_with("NULL::"));
            Ok(Col {
                name: text(row, 1)?,
                ty: text(row, 2)?,
                not_null: row.try_get(3).map_err(AppError::internal)?,
                generated: row.try_get(4).map_err(AppError::internal)?,
                always: row.try_get(5).map_err(AppError::internal)?,
                auto: identity || default.as_ref().is_some_and(|d| d.starts_with("nextval(")),
                default,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Some(Relation { kind, columns }))
}

// --- What a result can do ---

/// Why a result cannot be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadOnly {
    /// Not a plain `SELECT` from one relation: a join, subquery, set operation, `WITH`, …
    Query,
    /// The table is gone.
    Missing,
    View,
    Matview,
    Foreign,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditInfo {
    pub read_only: Option<ReadOnly>,
    /// The columns that find a row again: primary key, else a unique not-null key. Empty when the
    /// table has none.
    pub key: Vec<String>,
    /// Columns that accept NULL.
    pub nullable: Vec<String>,
    /// Columns the server will not let a value be written to.
    pub locked: Vec<String>,
    /// What a new row gets in each column left out.
    pub columns: Vec<NewCell>,
}

impl EditInfo {
    fn read_only(why: ReadOnly) -> Self {
        Self {
            read_only: Some(why),
            key: Vec::new(),
            nullable: Vec::new(),
            locked: Vec::new(),
            columns: Vec::new(),
        }
    }
}

/// Whether `words` (one statement, lowercase, quoted names as placeholders) is a `SELECT` whose
/// `FROM` names exactly one plain relation: then every result column that has a table column
/// behind it comes from that one use of the table. PostgreSQL does not report which use of a
/// table a column is, so a self join (`FROM t a JOIN t b`), a comma list, a subquery or CTE
/// over the same table would pass as one table; anything beyond the plain form is refused.
fn one_relation(words: &[String]) -> bool {
    let mut depth = 0usize;
    let mut from = None;
    let mut end = words.len();
    for (i, w) in words.iter().enumerate() {
        match w.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            "join" | "union" | "intersect" | "except" | "lateral" => return false,
            // `a IS DISTINCT FROM b` in a `WHERE` is no second `FROM`.
            "from" if i > 0 && words[i - 1] == "distinct" => {}
            "from" if from.is_some() => return false,
            "from" => from = Some(i + 1),
            "where" | "group" | "having" | "window" | "order" | "limit" | "offset" | "fetch"
            | "for"
                if from.is_some() && end == words.len() =>
            {
                end = i;
            }
            _ => {}
        }
    }
    words.first().is_some_and(|w| w == "select")
        && from.is_some_and(|from| !words[from..end].iter().any(|w| w == "," || w == "("))
}

/// [`one_relation`] of the one statement `sql` holds, under both readings of a backslash in a
/// string.
pub fn plain_select(sql: &str) -> bool {
    [false, true].into_iter().all(|backslash| {
        matches!(postgres_statements(sql, backslash).as_slice(), [words] if one_relation(words))
    })
}

/// What editing `schema.table` as shown by `query` needs: the row key and which columns accept
/// NULL or take no value, or why the result is read-only.
pub async fn edit_info(
    db: &Db,
    database: Option<&str>,
    schema: &str,
    table: &str,
    query: &str,
) -> Result<EditInfo> {
    if !plain_select(query) {
        return Ok(EditInfo::read_only(ReadOnly::Query));
    }
    db.with(database, async |c| {
        let Some(relation) = relation(c, schema, table).await? else {
            return Ok(EditInfo::read_only(ReadOnly::Missing));
        };
        let why = match relation.kind.as_str() {
            "v" => Some(ReadOnly::View),
            "m" => Some(ReadOnly::Matview),
            "f" => Some(ReadOnly::Foreign),
            _ => None,
        };
        if let Some(why) = why {
            return Ok(EditInfo::read_only(why));
        }
        let names = |keep: fn(&Col) -> bool| {
            relation
                .columns
                .iter()
                .filter(|c| keep(c))
                .map(|c| c.name.clone())
                .collect()
        };
        Ok(EditInfo {
            read_only: None,
            key: row_key(c, schema, table).await?,
            nullable: names(|c| !c.not_null),
            locked: names(Col::locked),
            columns: relation
                .columns
                .into_iter()
                .map(|c| NewCell {
                    name: c.name,
                    auto: c.auto,
                    default: c.default,
                    nullable: !c.not_null,
                })
                .collect(),
        })
    })
    .await
}

// --- Row statements for the grid menu ---

/// The one table a result's columns come from.
#[derive(Debug, Deserialize)]
pub struct Origin {
    pub database: String,
    pub schema: String,
    pub table: String,
}

/// INSERT, UPDATE or DELETE statements for result rows. `origin` is the result's single origin
/// table; without it only INSERT works, against a placeholder table name. The row key is read
/// here, so the frontend does not have to.
pub async fn row_sql(
    db: &Db,
    statement: Statement,
    origin: Option<&Origin>,
    columns: &[RowColumn],
    rows: &[Vec<Value>],
) -> Result<String> {
    let Some(Origin {
        database,
        schema,
        table,
    }) = origin
    else {
        if statement != Statement::Insert {
            return Err(AppError::Invalid(
                "UPDATE and DELETE need a result that comes from one table".into(),
            ));
        }
        return row_statements(statement, None, "table", columns, rows, &Layout::default());
    };
    let layout = db
        .with(Some(database.as_str()), async |c| {
            layout(c, schema, table).await
        })
        .await?;
    row_statements(
        statement,
        Some(schema.as_str()),
        table,
        columns,
        rows,
        &layout,
    )
}

/// The key and the unwritable columns of `schema.table`; none of either when it is gone.
async fn layout(c: &Client, schema: &str, table: &str) -> Result<Layout> {
    let Some(relation) = relation(c, schema, table).await? else {
        return Ok(Layout::default());
    };
    let named = |keep: fn(&Col) -> bool| {
        relation
            .columns
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.name.clone())
            .collect()
    };
    Ok(Layout {
        pk: row_key(c, schema, table).await?,
        generated: named(|c| c.generated),
        always: named(|c| c.always && !c.generated),
    })
}

// --- Applying ---

/// Refuses an edit of a column the table does not have (renamed or dropped since the result).
fn check_columns(
    types: &HashMap<String, String>,
    schema: &str,
    table: &str,
    edits: &[RowEdit],
) -> Result<()> {
    for (i, row) in edits.iter().enumerate() {
        let sets = row.set.iter().filter(|_| !row.delete).map(|c| &c.column);
        let missing = row
            .key
            .iter()
            .map(|k| &k.column)
            .chain(sets)
            .find(|c| !types.contains_key(*c));
        if let Some(column) = missing {
            return Err(AppError::Query(format!(
                "{}: {schema}.{table} has no column {column} any more",
                row_name(edits, i)
            )));
        }
    }
    Ok(())
}

/// Runs every edit in one transaction, in the order of `in_order`: each statement must change
/// exactly one row (an existing row's key must still match). The first failure rolls everything
/// back and names the row (`row_name`).
pub async fn apply(
    db: &Db,
    database: Option<&str>,
    schema: &str,
    table: &str,
    edits: &[RowEdit],
) -> Result<EditReport> {
    validate(edits)?;
    db.with(database, async |c| {
        let relation = relation(c, schema, table)
            .await?
            .ok_or_else(|| AppError::Query(format!("{schema}.{table} does not exist")))?;
        let types: HashMap<String, String> = relation
            .columns
            .into_iter()
            .map(|col| (col.name, col.ty))
            .collect();
        check_columns(&types, schema, table, edits)?;
        c.batch_execute("BEGIN").await.map_err(pg_error)?;
        match write(c, &types, schema, table, edits).await {
            Ok(report) => {
                c.batch_execute("COMMIT").await.map_err(pg_error)?;
                Ok(report)
            }
            Err(e) => {
                let _ = c.batch_execute("ROLLBACK").await;
                Err(e)
            }
        }
    })
    .await
}

async fn write(
    c: &Client,
    types: &HashMap<String, String>,
    schema: &str,
    table: &str,
    edits: &[RowEdit],
) -> Result<EditReport> {
    let mut report = EditReport::default();
    for (i, row) in in_order(edits) {
        let failed = |why: &str| AppError::Query(format!("{}: {why}", row_name(edits, i)));
        let (sql, values) = bound(types, |slot| statement(schema, table, row, slot));
        let params: Vec<&(dyn ToSql + Sync)> =
            values.iter().map(|v| v as &(dyn ToSql + Sync)).collect();
        let changed = c
            .execute(&sql, &params)
            .await
            .map_err(|e| failed(&error_text(&e, None)))?;
        match changed {
            1 => {}
            0 if row.insert => return Err(failed("a trigger or rule skipped it")),
            0 => {
                return Err(failed(
                    "no row matches its key any more, or a trigger skipped it",
                ));
            }
            _ => return Err(failed("its key matches several rows")),
        }
        report.count(row);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::db::mysql::tools::edit::{Change, KeyValue};

    fn key(column: &str, kind: ColumnKind, value: Value) -> KeyValue {
        KeyValue {
            column: column.into(),
            kind,
            value,
        }
    }

    fn set(column: &str, kind: ColumnKind, value: Option<&str>) -> Change {
        Change {
            column: column.into(),
            kind,
            value: value.map(str::to_string),
        }
    }

    fn update(key: Vec<KeyValue>, set: Vec<Change>) -> RowEdit {
        RowEdit {
            key,
            set,
            ..RowEdit::default()
        }
    }

    #[test]
    fn an_insert_casts_like_an_update_and_an_empty_one_takes_the_defaults() {
        let types: HashMap<String, String> = [("a\"b".to_string(), "integer".to_string())].into();
        let row = |set| RowEdit {
            insert: true,
            set,
            ..RowEdit::default()
        };
        let filled = row(vec![
            set("a\"b", ColumnKind::Number, Some("12")),
            set("note", ColumnKind::Text, None),
        ]);
        let (sql, values) = bound(&types, |slot| statement("s", "t", &filled, slot));
        assert_eq!(
            sql,
            "INSERT INTO \"s\".\"t\" (\"a\"\"b\", \"note\") VALUES ($1::text::integer, $2::text::text)"
        );
        assert_eq!(values, [Some("12".to_string()), None]);
        assert_eq!(
            preview_sql("s", "t", &[row(vec![]), filled]),
            "INSERT INTO \"s\".\"t\" DEFAULT VALUES;\n\
             INSERT INTO \"s\".\"t\" (\"a\"\"b\", \"note\") VALUES (12, NULL);"
        );
    }

    fn keyed(pk: &[&str]) -> Layout {
        Layout {
            pk: pk.iter().map(ToString::to_string).collect(),
            ..Layout::default()
        }
    }

    fn col(name: &str, kind: ColumnKind) -> RowColumn {
        RowColumn {
            name: name.into(),
            kind,
        }
    }

    #[test]
    fn literals_follow_postgresql_rules() {
        use ColumnKind::{Binary, Number, Text};
        let cases = [
            (json!(null), Text, "NULL"),
            (json!(true), Text, "true"),
            (json!(false), Text, "false"),
            (json!(42), Number, "42"),
            (json!(1.5), Number, "1.5"),
            // Big integers and numeric arrive as strings and stay bare.
            (json!("9007199254740993"), Number, "9007199254740993"),
            (json!("-12.50"), Number, "-12.50"),
            (json!("1e-3"), Number, "1e-3"),
            // Not a plain number: quoted, the server reads `NaN` and `Infinity` itself.
            (json!("NaN"), Number, "'NaN'"),
            (json!("Infinity"), Number, "'Infinity'"),
            (json!("12"), Text, "'12'"),
            (json!("O'Brien"), Text, "'O''Brien'"),
            // A backslash is itself, and a newline stays in the string.
            (json!("C:\\dir\nnext"), Text, "'C:\\dir\nnext'"),
            (json!("0xdeadBEEF"), Binary, "'\\xdeadBEEF'::bytea"),
            (json!("0x"), Binary, "'\\x'::bytea"),
            (json!("0xabc"), Binary, "'0xabc'"),
            (json!("0xzz"), Binary, "'0xzz'"),
            // JSON, arrays and ranges are the server's text.
            (json!("{\"a\": \"it's\"}"), Text, "'{\"a\": \"it''s\"}'"),
            (json!("{1,2,NULL}"), Text, "'{1,2,NULL}'"),
            (json!("{\"a b\",\"c\"}"), Text, "'{\"a b\",\"c\"}'"),
            (json!("[1,5)"), Text, "'[1,5)'"),
        ];
        for (value, kind, expected) in cases {
            assert_eq!(literal(&value, kind), expected, "{value}");
        }
    }

    #[test]
    fn names_are_quoted_with_double_quotes() {
        assert_eq!(table_ref(Some("my\"s"), "t\"1"), "\"my\"\"s\".\"t\"\"1\"");
        assert_eq!(table_ref(None, "Orders"), "\"Orders\"");
    }

    #[test]
    fn insert_is_one_statement_with_a_tuple_per_row() {
        let columns = [
            col("id", ColumnKind::Number),
            col("note", ColumnKind::Text),
            col("pic", ColumnKind::Binary),
        ];
        let rows = [
            vec![json!(1), json!("a'b"), json!("0x00ff")],
            vec![json!(2), json!(null), json!(null)],
        ];
        assert_eq!(
            row_statements(
                Statement::Insert,
                Some("s"),
                "t",
                &columns,
                &rows,
                &Layout::default()
            )
            .unwrap(),
            "INSERT INTO \"s\".\"t\" (\"id\", \"note\", \"pic\")\nVALUES\n  \
             (1, 'a''b', '\\x00ff'::bytea),\n  (2, NULL, NULL);\n"
        );
        // No origin table: a placeholder to rename.
        let one = row_statements(
            Statement::Insert,
            None,
            "table",
            &columns,
            &rows[..1],
            &Layout::default(),
        );
        assert!(one.unwrap().starts_with("INSERT INTO \"table\" ("));
    }

    #[test]
    fn update_and_delete_match_on_the_key_and_skip_it_when_setting() {
        let columns = [
            col("id", ColumnKind::Number),
            col("name", ColumnKind::Text),
            col("gone", ColumnKind::Text),
        ];
        let rows = [vec![json!(7), json!("x"), json!(null)]];
        let pk = keyed(&["id"]);
        assert_eq!(
            row_statements(Statement::Update, Some("s"), "t", &columns, &rows, &pk).unwrap(),
            "UPDATE \"s\".\"t\"\nSET \"name\" = 'x',\n    \"gone\" = NULL\nWHERE \"id\" = 7;\n"
        );
        assert_eq!(
            row_statements(Statement::Delete, Some("s"), "t", &columns, &rows, &pk).unwrap(),
            "DELETE FROM \"s\".\"t\"\nWHERE \"id\" = 7;\n"
        );
    }

    #[test]
    fn without_the_whole_key_one_row_is_picked_by_ctid() {
        let columns = [col("a", ColumnKind::Number), col("b", ColumnKind::Text)];
        let rows = [vec![json!(1), json!(null)]];
        let out = row_statements(
            Statement::Delete,
            Some("s"),
            "t",
            &columns,
            &rows,
            &Layout::default(),
        )
        .unwrap();
        assert_eq!(
            out,
            "-- t has no primary or unique key: rows are matched on every selected column, one at a time.\n\
             DELETE FROM \"s\".\"t\"\nWHERE ctid = (SELECT ctid FROM \"s\".\"t\" WHERE \"a\" = 1 AND \"b\" IS NULL LIMIT 1);\n"
        );
        let partial = keyed(&["a", "missing"]);
        let out = row_statements(Statement::Update, None, "t", &columns, &rows, &partial).unwrap();
        assert!(
            out.starts_with("-- The key (a, missing) is not selected in full"),
            "{out}"
        );
        assert!(
            out.contains("SET \"a\" = 1,\n    \"b\" = NULL\nWHERE ctid = "),
            "{out}"
        );
    }

    /// `select * from items`: `id` GENERATED ALWAYS AS IDENTITY (the key), `name`, `total` generated.
    fn items() -> ([RowColumn; 3], [Vec<Value>; 1], Layout) {
        (
            [
                col("id", ColumnKind::Number),
                col("name", ColumnKind::Text),
                col("total", ColumnKind::Number),
            ],
            [vec![json!(7), json!("x"), json!(14)]],
            Layout {
                pk: vec!["id".into()],
                generated: vec!["total".into()],
                always: vec!["id".into()],
            },
        )
    }

    #[test]
    fn insert_leaves_out_generated_columns_and_overrides_identity_always() {
        let (columns, rows, layout) = items();
        let sql = |layout: &Layout| {
            row_statements(Statement::Insert, Some("s"), "t", &columns, &rows, layout).unwrap()
        };
        assert_eq!(
            sql(&layout),
            "INSERT INTO \"s\".\"t\" (\"id\", \"name\") OVERRIDING SYSTEM VALUE\nVALUES\n  (7, 'x');\n"
        );
        // Without an identity among the kept columns there is nothing to override.
        let (cols, rows) = (&columns[1..], [vec![json!("x"), json!(14)]]);
        let out = row_statements(Statement::Insert, None, "t", cols, &rows, &layout).unwrap();
        assert_eq!(out, "INSERT INTO \"t\" (\"name\")\nVALUES\n  ('x');\n");
        let only_generated = (&columns[2..], [vec![json!(14)]]);
        assert!(
            row_statements(
                Statement::Insert,
                None,
                "t",
                only_generated.0,
                &only_generated.1,
                &layout
            )
            .is_err()
        );
    }

    #[test]
    fn update_never_sets_generated_or_identity_always_columns_but_keys_on_them() {
        let (columns, rows, layout) = items();
        let update = |columns: &[RowColumn], rows: &[Vec<Value>], layout: &Layout| {
            row_statements(Statement::Update, Some("s"), "t", columns, rows, layout)
        };
        assert_eq!(
            update(&columns, &rows, &layout).unwrap(),
            "UPDATE \"s\".\"t\"\nSET \"name\" = 'x'\nWHERE \"id\" = 7;\n"
        );
        assert_eq!(
            row_statements(Statement::Delete, Some("s"), "t", &columns, &rows, &layout).unwrap(),
            "DELETE FROM \"s\".\"t\"\nWHERE \"id\" = 7;\n"
        );
        // Matched on every column (no key selected), the generated ones are still read, not set.
        let (columns, rows) = (&columns[1..], [vec![json!("x"), json!(14)]]);
        let out = update(columns, &rows, &layout).unwrap();
        assert!(
            out.contains("SET \"name\" = 'x'\nWHERE ctid = (SELECT ctid FROM \"s\".\"t\" WHERE \"name\" = 'x' AND \"total\" = 14 LIMIT 1);"),
            "{out}"
        );
        assert!(
            !out.split("\nWHERE").next().unwrap().contains("total"),
            "{out}"
        );
        // Nothing left to set is refused, not written as an empty SET.
        let ids = [
            col("id", ColumnKind::Number),
            col("total", ColumnKind::Number),
        ];
        let rows = [vec![json!(7), json!(14)]];
        assert!(update(&ids, &rows, &layout).is_err());
    }

    #[test]
    fn row_statements_refuse_nothing_to_write() {
        let columns = [col("a", ColumnKind::Text)];
        assert!(
            row_statements(
                Statement::Insert,
                None,
                "t",
                &columns,
                &[],
                &Layout::default()
            )
            .is_err()
        );
        let ragged = [vec![json!(1), json!(2)]];
        assert!(
            row_statements(
                Statement::Insert,
                None,
                "t",
                &columns,
                &ragged,
                &Layout::default()
            )
            .is_err()
        );
    }

    #[test]
    fn filters_select_by_value_or_null() {
        let conditions = [
            Condition {
                column: "id".into(),
                kind: ColumnKind::Number,
                value: json!(5),
                negate: false,
            },
            Condition {
                column: "n\"ote".into(),
                kind: ColumnKind::Text,
                value: json!(null),
                negate: true,
            },
            Condition {
                column: "k".into(),
                kind: ColumnKind::Text,
                value: json!("a'b"),
                negate: true,
            },
        ];
        assert_eq!(
            select_where(Some("s"), "t", &conditions, 100).unwrap(),
            "SELECT * FROM \"s\".\"t\" WHERE \"id\" = 5 AND \"n\"\"ote\" IS NOT NULL \
             AND \"k\" <> 'a''b' LIMIT 100;"
        );
        assert!(select_where(None, "t", &[], 100).is_err());
        let limited = select_where(None, "t", &conditions[..1], 1_000_000).unwrap();
        assert!(
            limited.ends_with(&format!("LIMIT {ROW_LIMIT};")),
            "{limited}"
        );
    }

    #[test]
    fn update_writes_changed_columns_and_the_original_key() {
        let row = update(
            vec![key("id", ColumnKind::Number, json!(7))],
            vec![
                set("name", ColumnKind::Text, Some("O'Brien \\ \n")),
                set("note", ColumnKind::Text, None),
                set("qty", ColumnKind::Number, Some("12")),
                set("price", ColumnKind::Number, Some("9.50")),
                set("pic", ColumnKind::Binary, Some("0xdeadBEEF")),
                set("tags", ColumnKind::Text, Some("{a,\"b c\"}")),
            ],
        );
        assert_eq!(
            preview_sql("shop", "items", &[row]),
            "UPDATE \"shop\".\"items\" SET \"name\" = 'O''Brien \\ \n', \"note\" = NULL, \
             \"qty\" = 12, \"price\" = 9.50, \"pic\" = '\\xdeadBEEF'::bytea, \
             \"tags\" = '{a,\"b c\"}' WHERE \"id\" = 7;"
        );
    }

    #[test]
    fn a_composite_key_matches_on_every_column_and_delete_wins() {
        let keys = || {
            vec![
                key("a", ColumnKind::Number, json!("9007199254740993")),
                key("b", ColumnKind::Text, json!("x")),
                key("c", ColumnKind::Binary, json!("0x00ff")),
                key("d", ColumnKind::Text, json!(true)),
            ]
        };
        let mut row = update(keys(), vec![set("n", ColumnKind::Text, Some("1"))]);
        row.delete = true;
        let other = update(keys(), vec![set("n", ColumnKind::Text, None)]);
        assert_eq!(
            preview_sql("s", "t", &[row, other]),
            "DELETE FROM \"s\".\"t\" WHERE \"a\" = 9007199254740993 AND \"b\" = 'x' \
             AND \"c\" = '\\x00ff'::bytea AND \"d\" = true;\n\
             UPDATE \"s\".\"t\" SET \"n\" = NULL WHERE \"a\" = 9007199254740993 AND \"b\" = 'x' \
             AND \"c\" = '\\x00ff'::bytea AND \"d\" = true;"
        );
    }

    #[test]
    fn applied_statements_bind_text_cast_to_each_columns_type() {
        let types: HashMap<String, String> = [
            ("id", "bigint"),
            ("price", "numeric"),
            ("pic", "bytea"),
            ("tags", "text[]"),
            ("note", "character varying"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        let row = update(
            vec![key("id", ColumnKind::Number, json!("9007199254740993"))],
            vec![
                set("price", ColumnKind::Number, Some("9.50")),
                set("pic", ColumnKind::Binary, Some("0xdeadbeef")),
                set("tags", ColumnKind::Text, Some("{a,b}")),
                set("note", ColumnKind::Text, None),
            ],
        );
        let (sql, values) = bound(&types, |slot| statement("s", "t", &row, slot));
        assert_eq!(
            sql,
            "UPDATE \"s\".\"t\" SET \"price\" = $1::text::numeric, \
             \"pic\" = $2::text::bytea, \"tags\" = $3::text::text[], \
             \"note\" = $4::text::character varying WHERE \"id\" = $5::text::bigint"
        );
        assert_eq!(
            values,
            [
                Some("9.50".to_string()),
                Some("\\xdeadbeef".to_string()),
                Some("{a,b}".to_string()),
                None,
                Some("9007199254740993".to_string()),
            ]
        );
    }

    #[test]
    fn bound_values_keep_json_cells_exact() {
        assert_eq!(param(&json!(true), ColumnKind::Text), Some("true".into()));
        assert_eq!(param(&json!(1.5), ColumnKind::Number), Some("1.5".into()));
        assert_eq!(param(&json!(null), ColumnKind::Text), None);
        // A text cell that happens to look binary is text.
        assert_eq!(param(&json!("0x10"), ColumnKind::Text), Some("0x10".into()));
    }

    #[test]
    fn edits_of_missing_columns_are_refused_with_the_row() {
        let types: HashMap<String, String> = [("id".to_string(), "int".to_string())].into();
        let ok = update(
            vec![key("id", ColumnKind::Number, json!(1))],
            vec![set("id", ColumnKind::Number, Some("2"))],
        );
        let bad = update(
            vec![key("id", ColumnKind::Number, json!(1))],
            vec![set("gone", ColumnKind::Text, Some("x"))],
        );
        assert!(check_columns(&types, "s", "t", std::slice::from_ref(&ok)).is_ok());
        let err = check_columns(&types, "s", "t", &[ok, bad])
            .unwrap_err()
            .to_string();
        assert!(err.contains("Row 2") && err.contains("gone"), "{err}");
    }

    fn plain(sql: &str) -> bool {
        plain_select(sql)
    }

    #[test]
    fn only_a_select_from_one_plain_relation_is_editable() {
        for sql in [
            "SELECT * FROM t",
            "select id, name from public.t as x where x.id > 1 order by 1 limit 10;",
            "SELECT t.id FROM t WHERE name = 'a join b' -- join u",
            "SELECT * FROM \"My Table\" WHERE id IN (SELECT id FROM u)",
            "SELECT * FROM t WHERE a IS DISTINCT FROM b",
            "SELECT extract(year FROM d), * FROM ONLY t GROUP BY id",
            "SELECT * FROM t FOR UPDATE",
        ] {
            assert!(plain(sql), "{sql}");
        }
        for sql in [
            // The same table twice looks like one: a self join, a comma list, a lateral, a CTE.
            "SELECT a.id, b.name FROM t a JOIN t b ON a.parent = b.id",
            "SELECT a.id, b.name FROM t a, t b",
            "SELECT * FROM t NATURAL JOIN u",
            "SELECT * FROM t, LATERAL (SELECT 1) s",
            "SELECT * FROM (SELECT * FROM t) s",
            "WITH x AS (SELECT * FROM t) SELECT * FROM x",
            "SELECT * FROM t UNION SELECT * FROM t",
            "SELECT * FROM t WHERE true EXCEPT SELECT * FROM t",
            "SELECT * FROM generate_series(1, 3)",
            "SELECT 1",
            "TABLE t",
            "INSERT INTO t VALUES (1) RETURNING *",
            "SELECT * FROM t; SELECT * FROM u",
            "",
        ] {
            assert!(!plain(sql), "{sql}");
        }
        // A string that hides a join only when a backslash escapes in it.
        assert!(!plain("SELECT 'a\\' FROM t JOIN u ON true -- '"));
    }
}
