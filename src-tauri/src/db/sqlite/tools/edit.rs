//! SQLite result tools: INSERT/UPDATE/DELETE text for copied rows, filter and key lookups, and
//! applying the edits of a result grid. Every value goes through `stored`, which decides what
//! SQLite is given: `preview_sql` writes that as a literal for the review dialog, `apply` binds
//! it to the same statements and runs them in one transaction. The wire types are MySQL's, which
//! are engine-neutral.

use std::fmt::Write;

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, Transaction, TransactionBehavior, params_from_iter};
use serde::Serialize;
use serde_json::Value;

use crate::db::ROW_LIMIT;
use crate::db::mysql::ColumnKind;
use crate::db::mysql::tools::edit::{EditReport, NewCell, RowEdit, in_order, row_name, validate};
use crate::db::mysql::tools::sql::{Condition, RowColumn, Statement, is_number};
use crate::db::mysql::tools::{ForeignKeyRef, Referrer, TableKeys};
use crate::db::postgres::quote_ident;
use crate::db::sqlite::{Db, MAIN, query_error};
use crate::error::{AppError, Result};

/// The row number of a table without a primary key. A result names it `rowid` whichever alias
/// (`rowid`, `oid`, `_rowid_`) selected it.
const ROWID: &str = "rowid";

// --- Values ---

/// The bytes of a `0x…` cell: `0x` and whole bytes of hex.
fn blob(s: &str) -> Option<Vec<u8>> {
    let hex = s.strip_prefix("0x")?;
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

/// Text that reads as a number, as that number: an integer when it fits, else a finite real.
fn number(s: &str) -> Option<Sql> {
    if !is_number(s) {
        return None;
    }
    s.parse().map(Sql::Integer).ok().or_else(|| {
        s.parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .map(Sql::Real)
    })
}

/// A cell as the value SQLite is given. Text of a number column (INTEGER, REAL or NUMERIC
/// affinity) that reads as a number is that number, as the column's affinity would store it;
/// `0x…` text of a BLOB column is its bytes; anything else stays text.
fn stored(value: &Value, kind: ColumnKind) -> Sql {
    let text = |s: &str| Sql::Text(s.to_owned());
    match value {
        Value::Null => Sql::Null,
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .or_else(|| n.as_f64().map(Sql::Real))
            .unwrap_or_else(|| text(&n.to_string())),
        Value::String(s) => match kind {
            ColumnKind::Number => number(s),
            ColumnKind::Binary => blob(s).map(Sql::Blob),
            ColumnKind::Text => None,
        }
        .unwrap_or_else(|| text(s)),
        other => text(&other.to_string()),
    }
}

/// A string literal: `''` inside, a backslash is itself.
pub(super) fn quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A cell as SQL text that SQLite reads back as `stored` gives it.
fn literal(value: &Value, kind: ColumnKind) -> String {
    match stored(value, kind) {
        Sql::Null => "NULL".into(),
        Sql::Integer(i) => i.to_string(),
        // `{:?}` keeps every digit and writes an exponent where one is due (`1e300`, not 301 digits).
        Sql::Real(f) => format!("{f:?}"),
        Sql::Text(s) => quote_str(&s),
        Sql::Blob(bytes) => {
            let mut out = String::with_capacity(3 + bytes.len() * 2);
            out.push_str("X'");
            crate::db::push_hex(&mut out, &bytes);
            out.push('\'');
            out
        }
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

// --- Statements for copied rows and lookups ---

/// What the table says about its columns. Empty when the table is not known.
#[derive(Debug, Default)]
struct Layout {
    /// What finds one row: the primary key, else the rowid.
    key: Vec<String>,
    /// Generated columns: no statement writes them.
    generated: Vec<String>,
}

/// The `key` columns as indexes into `columns`, when all of them are there. SQLite names ignore
/// ASCII case.
fn key_indexes(columns: &[RowColumn], key: &[String]) -> Option<Vec<usize>> {
    let found: Vec<usize> = key
        .iter()
        .filter_map(|k| columns.iter().position(|c| c.name.eq_ignore_ascii_case(k)))
        .collect();
    (!key.is_empty() && found.len() == key.len()).then_some(found)
}

/// Statements for the given result rows. INSERT is one statement with a tuple per row, leaving
/// out generated columns. UPDATE and DELETE are one per row, matched on the row key, or, when the
/// result does not hold the whole key, on every selected column for one row only (SQLite has no
/// `LIMIT` there, so the row is picked by its key) with a comment saying so. UPDATE never sets
/// generated columns; they still serve to match.
fn row_statements(
    statement: Statement,
    table: &str,
    columns: &[RowColumn],
    rows: &[Vec<Value>],
    layout: &Layout,
) -> Result<String> {
    if columns.is_empty() || rows.is_empty() {
        return Err(AppError::Invalid("Select at least one row".into()));
    }
    if rows.iter().any(|row| row.len() != columns.len()) {
        return Err(AppError::Invalid(
            "A row does not have as many cells as there are columns".into(),
        ));
    }
    let target = quote_ident(table);
    let names: Vec<String> = columns.iter().map(|c| quote_ident(&c.name)).collect();
    let cell = |row: &[Value], i: usize| literal(&row[i], columns[i].kind);
    let generated = |i: usize| {
        layout
            .generated
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&columns[i].name))
    };
    if statement == Statement::Insert {
        let kept: Vec<usize> = (0..columns.len()).filter(|&i| !generated(i)).collect();
        if kept.is_empty() {
            return Err(AppError::Invalid(
                "Every selected column is generated: there is nothing to insert".into(),
            ));
        }
        let tuples: Vec<String> = rows
            .iter()
            .map(|row| {
                let cells: Vec<String> = kept.iter().map(|&i| cell(row, i)).collect();
                format!("({})", cells.join(", "))
            })
            .collect();
        let list: Vec<&str> = kept.iter().map(|&i| names[i].as_str()).collect();
        return Ok(format!(
            "INSERT INTO {target} ({})\nVALUES\n  {};\n",
            list.join(", "),
            tuples.join(",\n  ")
        ));
    }

    let key = &layout.key;
    if key.is_empty() {
        return Err(AppError::Invalid(format!(
            "{table} has no primary key, and a column named rowid hides its rowid: its rows cannot be told apart"
        )));
    }
    let keyed = key_indexes(columns, key);
    let all: Vec<usize> = (0..columns.len()).collect();
    let matched = keyed.as_ref().unwrap_or(&all);
    let mut out = String::new();
    if keyed.is_none() {
        let _ = writeln!(
            out,
            "-- The key ({}) is not in the result: rows are matched on every selected column, one at a time.",
            key.join(", ")
        );
    }
    // Key columns are not updated; if nothing else was selected, update everything.
    let mut set: Vec<usize> = all
        .iter()
        .copied()
        .filter(|i| !matched.contains(i))
        .collect();
    if set.is_empty() || keyed.is_none() {
        set.clone_from(&all);
    }
    set.retain(|&i| !generated(i));
    if statement == Statement::Update && set.is_empty() {
        return Err(AppError::Invalid(
            "Every selected column is generated: there is nothing to update".into(),
        ));
    }
    let key_list: Vec<String> = key.iter().map(|k| quote_ident(k)).collect();
    let key_list = key_list.join(", ");
    let picked = if key.len() > 1 {
        format!("({key_list})")
    } else {
        key_list.clone()
    };
    for row in rows {
        let wheres: Vec<String> = matched
            .iter()
            .map(|&i| condition(&columns[i].name, &row[i], columns[i].kind, false))
            .collect();
        let wheres = if keyed.is_some() {
            wheres.join("\n  AND ")
        } else {
            format!(
                "{picked} = (SELECT {key_list} FROM {target} WHERE {} LIMIT 1)",
                wheres.join(" AND ")
            )
        };
        if statement == Statement::Update {
            let sets: Vec<String> = set
                .iter()
                .map(|&i| format!("{} = {}", names[i], cell(row, i)))
                .collect();
            let _ = writeln!(
                out,
                "UPDATE {target}\nSET {}\nWHERE {wheres};",
                sets.join(",\n    ")
            );
        } else {
            let _ = writeln!(out, "DELETE FROM {target}\nWHERE {wheres};");
        }
    }
    Ok(out)
}

/// ``SELECT * FROM "table" WHERE … LIMIT n;`` for filters and foreign key lookups.
pub fn select_where(table: &str, conditions: &[Condition], limit: usize) -> Result<String> {
    if conditions.is_empty() {
        return Err(AppError::Invalid("A condition is required".into()));
    }
    let wheres: Vec<String> = conditions
        .iter()
        .map(|c| condition(&c.column, &c.value, c.kind, c.negate))
        .collect();
    Ok(format!(
        "SELECT * FROM {} WHERE {} LIMIT {};",
        quote_ident(table),
        wheres.join(" AND "),
        limit.clamp(1, ROW_LIMIT)
    ))
}

// --- Edits ---

/// Renders one value of a statement: a literal for the preview, `?n` plus a bound value to apply.
type Slot<'a> = &'a mut dyn FnMut(&Value, ColumnKind) -> String;

/// The row's `INSERT`, or its `UPDATE` or `DELETE` over its original key, without the closing
/// `;`. Deleting wins over editing.
fn statement(table: &str, row: &RowEdit, slot: Slot<'_>) -> String {
    let target = quote_ident(table);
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
                slot(&value, c.kind)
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
                format!("{} = {}", quote_ident(&c.column), slot(&value, c.kind))
            })
            .collect();
        format!("UPDATE {target} SET {}", sets.join(", "))
    };
    let wheres: Vec<String> = row
        .key
        .iter()
        .map(|k| format!("{} = {}", quote_ident(&k.column), slot(&k.value, k.kind)))
        .collect();
    format!("{head} WHERE {}", wheres.join(" AND "))
}

/// The statements `apply` runs, one per row and in its order, with values written as SQL
/// literals. For the human to read: nothing here is ever executed.
pub fn preview_sql(table: &str, edits: &[RowEdit]) -> String {
    in_order(edits)
        .map(|(_, row)| format!("{};", statement(table, row, &mut literal)))
        .collect::<Vec<_>>()
        .join("\n")
}

// --- Catalog ---

/// One column of a table, from `pragma_table_xinfo`.
struct Col {
    name: String,
    /// The declared type.
    ty: String,
    not_null: bool,
    default: Option<String>,
    /// Place in the primary key from 1; 0 outside it.
    pk: i64,
    /// Generated, or hidden in a virtual table: no statement writes it.
    hidden: bool,
}

/// The columns of `table` in `main`, in order; none when there is no such table.
fn columns(c: &Connection, table: &str) -> Result<Vec<Col>> {
    let mut stmt = c
        .prepare(
            "SELECT name, \"notnull\", pk, hidden <> 0, type, dflt_value \
             FROM pragma_table_xinfo(?1, 'main') ORDER BY cid",
        )
        .map_err(query_error)?;
    stmt.query_map([table], |row| {
        Ok(Col {
            name: row.get(0)?,
            not_null: row.get(1)?,
            pk: row.get(2)?,
            hidden: row.get(3)?,
            ty: row.get(4)?,
            default: row.get(5)?,
        })
    })
    .and_then(Iterator::collect)
    .map_err(query_error)
}

/// The primary key columns, in key order.
fn primary_key(cols: &[Col]) -> Vec<String> {
    let mut pk: Vec<&Col> = cols.iter().filter(|c| c.pk > 0).collect();
    pk.sort_by_key(|c| c.pk);
    pk.into_iter().map(|c| c.name.clone()).collect()
}

/// Whether `table`'s primary key is an INTEGER PRIMARY KEY, the rowid under its own name. Any
/// other key, also of a WITHOUT ROWID table and `INTEGER PRIMARY KEY DESC`, has an index.
fn rowid_key(c: &Connection, table: &str, cols: &[Col]) -> Result<bool> {
    let mut pk = cols.iter().filter(|c| c.pk > 0);
    if !pk
        .next()
        .is_some_and(|c| c.ty.eq_ignore_ascii_case("INTEGER"))
        || pk.next().is_some()
    {
        return Ok(false);
    }
    c.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM pragma_index_list(?1, 'main') WHERE origin = 'pk')",
        [table],
        |row| row.get(0),
    )
    .map_err(query_error)
}

/// What a new row gets in each column left out, the rowid's own name included.
fn new_cells(c: &Connection, table: &str, cols: Vec<Col>) -> Result<Vec<NewCell>> {
    let rowid_key = rowid_key(c, table, &cols)?;
    let hidden = cols.iter().any(|c| c.name.eq_ignore_ascii_case(ROWID));
    let rowid = (!hidden).then(|| NewCell {
        name: ROWID.into(),
        auto: true,
        default: None,
        nullable: false,
    });
    Ok(cols
        .into_iter()
        .map(|c| NewCell {
            auto: rowid_key && c.pk > 0,
            default: c.default.filter(|d| !d.eq_ignore_ascii_case("NULL")),
            // SQLite says NOT NULL for the key columns that are: STRICT and WITHOUT ROWID tables'.
            nullable: !c.not_null,
            name: c.name,
        })
        .chain(rowid)
        .collect())
}

/// What finds one row: the primary key, else the rowid (a WITHOUT ROWID table always has a
/// primary key). None when a column named rowid hides it.
fn row_key(cols: &[Col]) -> Vec<String> {
    let pk = primary_key(cols);
    if !pk.is_empty() || cols.iter().any(|c| c.name.eq_ignore_ascii_case(ROWID)) {
        return pk;
    }
    vec![ROWID.into()]
}

/// A table or view of `main` by a name as SQLite resolves it (ASCII case ignored): its own name,
/// and whether it is a view.
fn object(c: &Connection, name: &str) -> Result<Option<(String, bool)>> {
    let mut stmt = c
        .prepare(
            "SELECT name, type = 'view' FROM main.sqlite_schema \
             WHERE type IN ('table', 'view') AND name = ?1 COLLATE NOCASE LIMIT 1",
        )
        .map_err(query_error)?;
    let mut rows = stmt
        .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(query_error)?;
    rows.next().transpose().map_err(query_error)
}

/// One foreign key: the child table and its columns, the parent table and its columns (`None`
/// where the key names none: the parent's primary key).
struct Fk {
    child: String,
    columns: Vec<String>,
    parent: String,
    ref_columns: Vec<Option<String>>,
    on_update: String,
    on_delete: String,
}

/// The foreign keys of `table` (`own`), or of every table pointing at it, in key order.
fn foreign_keys_of(c: &Connection, own: bool, table: &str) -> Result<Vec<Fk>> {
    let filter = if own {
        "m.name = ?1"
    } else {
        "f.\"table\" = ?1 COLLATE NOCASE"
    };
    let mut stmt = c
        .prepare(&format!(
            "SELECT m.name, f.id, f.\"table\", f.\"from\", f.\"to\", f.on_update, f.on_delete \
             FROM main.sqlite_schema m JOIN pragma_foreign_key_list(m.name, 'main') f \
             WHERE m.type = 'table' AND {filter} ORDER BY m.name, f.id, f.seq"
        ))
        .map_err(query_error)?;
    let rows = stmt
        .query_map([table], |row| {
            Ok((
                row.get::<_, i64>(1)?,
                Fk {
                    child: row.get(0)?,
                    columns: vec![row.get(3)?],
                    parent: row.get(2)?,
                    ref_columns: vec![row.get(4)?],
                    on_update: row.get(5)?,
                    on_delete: row.get(6)?,
                },
            ))
        })
        .map_err(query_error)?;
    // A key of several columns comes as a row per column.
    let mut out: Vec<(i64, Fk)> = Vec::new();
    for row in rows {
        let (id, fk) = row.map_err(query_error)?;
        match out.last_mut() {
            Some((last_id, last)) if *last_id == id && last.child == fk.child => {
                last.columns.extend(fk.columns);
                last.ref_columns.extend(fk.ref_columns);
            }
            _ => out.push((id, fk)),
        }
    }
    Ok(out.into_iter().map(|(_, fk)| fk).collect())
}

/// The parent columns of `fk`, taking its primary key for a key that names none. None when they
/// do not pair up with the child's columns (SQLite reports such a key as a mismatch on use).
fn parent_columns(
    c: &Connection,
    fk: &Fk,
    parent_cols: Option<&[Col]>,
) -> Result<Option<Vec<String>>> {
    let named: Option<Vec<String>> = fk.ref_columns.iter().cloned().collect();
    let resolved = match named {
        Some(named) => named,
        None => match parent_cols {
            Some(cols) => primary_key(cols),
            None => primary_key(&columns(c, &fk.parent)?),
        },
    };
    Ok((resolved.len() == fk.columns.len()).then_some(resolved))
}

/// What the grid menu needs to follow keys from a cell: the row key and both directions of
/// foreign keys. SQLite does not name its foreign keys, so each goes by its columns.
pub async fn table_keys(db: &Db, table: String) -> Result<TableKeys> {
    db.with(move |c| {
        let cols = columns(c, &table)?;
        if cols.is_empty() {
            return Err(AppError::NotFound(format!("Table {table} not found")));
        }
        let mut foreign_keys = Vec::new();
        for fk in foreign_keys_of(c, true, &table)? {
            if let Some(ref_columns) = parent_columns(c, &fk, None)? {
                foreign_keys.push(ForeignKeyRef {
                    name: fk.columns.join(", "),
                    columns: fk.columns,
                    ref_schema: MAIN.into(),
                    ref_table: fk.parent,
                    ref_columns,
                    on_update: fk.on_update,
                    on_delete: fk.on_delete,
                });
            }
        }
        let mut referenced_by = Vec::new();
        for fk in foreign_keys_of(c, false, &table)? {
            if let Some(ref_columns) = parent_columns(c, &fk, Some(&cols))? {
                referenced_by.push(Referrer {
                    name: fk.columns.join(", "),
                    schema: MAIN.into(),
                    table: fk.child,
                    columns: fk.columns,
                    ref_columns,
                    on_update: fk.on_update,
                    on_delete: fk.on_delete,
                });
            }
        }
        Ok(TableKeys {
            primary_key: row_key(&cols),
            foreign_keys,
            referenced_by,
        })
    })
    .await
}

/// INSERT, UPDATE or DELETE statements for result rows. `table` is the result's single origin
/// table; without it only INSERT works, against a placeholder table name. The row key is read
/// here, so the frontend does not have to.
pub async fn row_sql(
    db: &Db,
    statement: Statement,
    table: Option<String>,
    columns: Vec<RowColumn>,
    rows: Vec<Vec<Value>>,
) -> Result<String> {
    let Some(table) = table else {
        if statement != Statement::Insert {
            return Err(AppError::Invalid(
                "UPDATE and DELETE need a result that comes from one table".into(),
            ));
        }
        return row_statements(statement, "table", &columns, &rows, &Layout::default());
    };
    db.with(move |c| {
        let cols = self::columns(c, &table)?;
        if cols.is_empty() && statement != Statement::Insert {
            return Err(AppError::NotFound(format!("Table {table} not found")));
        }
        let layout = Layout {
            key: row_key(&cols),
            generated: cols
                .iter()
                .filter(|c| c.hidden)
                .map(|c| c.name.clone())
                .collect(),
        };
        row_statements(statement, &table, &columns, &rows, &layout)
    })
    .await
}

// --- What a result can do ---

/// The tokens of `sql` as SQLite cuts them, enough to read a statement's shape: bare words with
/// ASCII lowercased (SQLite folds no other case), a quoted name (`"…"`, `` `…` ``, `[…]`) as `"`
/// and the name, a string as `'`, any other character on its own; comments dropped.
fn tokens(sql: &str) -> Vec<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || !c.is_ascii();
    let mut out = Vec::new();
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '`' | '[' => {
                let close = if c == '[' { ']' } else { c };
                let mut text = String::new();
                while let Some(d) = chars.next() {
                    // A doubled quote is one quote of the text; `]` has no escape.
                    if d == close && (close == ']' || chars.next_if_eq(&close).is_none()) {
                        break;
                    }
                    text.push(d);
                }
                out.push(if c == '\'' {
                    "'".into()
                } else {
                    format!("\"{text}")
                });
            }
            '-' if chars.peek() == Some(&'-') => {
                for d in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            c if word(c) => {
                let mut w = String::from(c.to_ascii_lowercase());
                while let Some(d) = chars.next_if(|&d| word(d)) {
                    w.push(d.to_ascii_lowercase());
                }
                out.push(w);
            }
            c if c.is_whitespace() => {}
            c => out.push(c.into()),
        }
    }
    out
}

/// A name token without the mark of a quoted one.
fn unquote(token: &str) -> &str {
    token.strip_prefix('"').unwrap_or(token)
}

/// The relation a `SELECT` reads when its `FROM` names one table or view and nothing else (no
/// join, comma list, subquery, set operation or CTE): its schema if named, and its name. SQLite
/// reports a column's table even through a view or a subquery, and not which use of a table a
/// column is, so only this plain form ties each result row to one row of the table.
fn single_from(tokens: &[String]) -> Option<(Option<&str>, &str)> {
    let mut tokens = tokens;
    while let [rest @ .., last] = tokens
        && last == ";"
    {
        tokens = rest;
    }
    if tokens.first().is_none_or(|w| w != "select") {
        return None;
    }
    let mut depth = 0usize;
    let mut from = None;
    let mut end = tokens.len();
    for (i, w) in tokens.iter().enumerate() {
        match w.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            "join" | "union" | "intersect" | "except" | ";" => return None,
            // `a IS DISTINCT FROM b` is no second `FROM`.
            "from" if i > 0 && tokens[i - 1] == "distinct" => {}
            "from" if from.is_some() => return None,
            "from" => from = Some(i + 1),
            "where" | "group" | "having" | "window" | "order" | "limit"
                if from.is_some() && end == tokens.len() =>
            {
                end = i;
            }
            _ => {}
        }
    }
    match tokens.get(from?..end)? {
        relation if relation.iter().any(|w| w == "," || w == "(") => None,
        [schema, dot, name, ..] if dot == "." => Some((Some(unquote(schema)), unquote(name))),
        [name, ..] => Some((None, unquote(name))),
        [] => None,
    }
}

/// Why a result cannot be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadOnly {
    /// Not a plain `SELECT` from one relation: a join, subquery, set operation, `WITH`, …
    Query,
    /// Not a table of the file: gone, temporary or attached.
    Missing,
    View,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditInfo {
    pub read_only: Option<ReadOnly>,
    /// The columns that find a row again: the primary key, else `rowid`. Empty when a column
    /// named rowid hides the rowid of a table without a primary key.
    pub key: Vec<String>,
    /// `key` is the rowid: the table has no primary key.
    pub rowid: bool,
    /// Columns that accept NULL.
    pub nullable: Vec<String>,
    /// Columns no value can be written to: generated ones.
    pub locked: Vec<String>,
    /// What a new row gets in each column left out; `rowid` counts as one.
    pub columns: Vec<NewCell>,
}

impl EditInfo {
    fn read_only(why: ReadOnly) -> Self {
        Self {
            read_only: Some(why),
            key: Vec::new(),
            rowid: false,
            nullable: Vec::new(),
            locked: Vec::new(),
            columns: Vec::new(),
        }
    }
}

/// What editing `table` as shown by `query` needs: the row key and which columns accept NULL or
/// take no value, or why the result is read-only.
pub async fn edit_info(db: &Db, table: String, query: &str) -> Result<EditInfo> {
    let tokens = tokens(query);
    let Some((schema, from)) = single_from(&tokens) else {
        return Ok(EditInfo::read_only(ReadOnly::Query));
    };
    // Each operation opens the file anew: temporary and attached tables are not there.
    if schema.is_some_and(|s| !s.eq_ignore_ascii_case(MAIN)) {
        return Ok(EditInfo::read_only(ReadOnly::Missing));
    }
    let from = from.to_owned();
    db.with(move |c| {
        let Some((name, view)) = object(c, &from)? else {
            return Ok(EditInfo::read_only(ReadOnly::Missing));
        };
        if view {
            return Ok(EditInfo::read_only(ReadOnly::View));
        }
        // The result's columns come from another table than the one `FROM` names.
        if name != table {
            return Ok(EditInfo::read_only(ReadOnly::Query));
        }
        let cols = columns(c, &name)?;
        let names = |keep: fn(&Col) -> bool| {
            cols.iter()
                .filter(|c| keep(c))
                .map(|c| c.name.clone())
                .collect()
        };
        let key = row_key(&cols);
        Ok(EditInfo {
            read_only: None,
            rowid: !key.is_empty() && cols.iter().all(|c| c.pk == 0),
            key,
            // A key column must keep a value to find its row by.
            nullable: names(|c| !c.not_null && c.pk == 0),
            locked: names(|c| c.hidden),
            columns: new_cells(c, &name, cols)?,
        })
    })
    .await
}

// --- Applying ---

/// Runs every edit in one transaction, in the order of `in_order`: each statement must change
/// exactly one row (an existing row's key must still match). The first failure rolls everything
/// back and names the row (`row_name`).
pub async fn apply(db: &Db, table: String, edits: Vec<RowEdit>) -> Result<EditReport> {
    validate(&edits)?;
    db.with(move |c| {
        // Takes the write lock at once: a deferred one could fail half way, waiting on a reader.
        let tx =
            Transaction::new_unchecked(c, TransactionBehavior::Immediate).map_err(query_error)?;
        let mut report = EditReport::default();
        for (i, row) in in_order(&edits) {
            let failed = |why: &dyn std::fmt::Display| {
                AppError::Query(format!("{}: {why}", row_name(&edits, i)))
            };
            let mut values = Vec::new();
            let sql = statement(&table, row, &mut |value, kind| {
                values.push(stored(value, kind));
                format!("?{}", values.len())
            });
            let changed = tx
                .execute(&sql, params_from_iter(&values))
                .map_err(|e| failed(&query_error(e)))?;
            match changed {
                1 => {}
                0 if row.insert => return Err(failed(&"a constraint or trigger skipped it")),
                0 => {
                    return Err(failed(
                        &"no row matches its key any more, or a trigger skipped it",
                    ));
                }
                _ => return Err(failed(&"its key matches several rows")),
            }
            report.count(row);
        }
        tx.commit().map_err(query_error)?;
        Ok(report)
    })
    .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::db::mysql::tools::edit::{Change, KeyValue};

    fn col(name: &str, kind: ColumnKind) -> RowColumn {
        RowColumn {
            name: name.into(),
            kind,
        }
    }

    fn layout(key: &[&str], generated: &[&str]) -> Layout {
        Layout {
            key: key.iter().map(ToString::to_string).collect(),
            generated: generated.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn literals_follow_sqlite_rules() {
        use ColumnKind::{Binary, Number, Text};
        let cases = [
            (json!(null), Text, "NULL"),
            (json!(42), Number, "42"),
            (json!(1.5), Number, "1.5"),
            (json!(1e300), Number, "1e300"),
            // Text that reads as a number is one in a number column, and text elsewhere.
            (json!("9007199254740993"), Number, "9007199254740993"),
            (json!("-12.50"), Number, "-12.5"),
            (json!(".5"), Number, "0.5"),
            (json!("1e3"), Number, "1000.0"),
            (json!("12"), Text, "'12'"),
            (json!("12abc"), Number, "'12abc'"),
            (json!("inf"), Number, "'inf'"),
            (json!("1e999"), Number, "'1e999'"),
            (json!("O'Brien"), Text, "'O''Brien'"),
            // A backslash is itself, and a newline stays in the string.
            (json!("C:\\dir\nnext"), Text, "'C:\\dir\nnext'"),
            (json!("0xdeadBEEF"), Binary, "X'deadbeef'"),
            (json!("0x"), Binary, "X''"),
            (json!("0xabc"), Binary, "'0xabc'"),
            (json!("0xzz"), Binary, "'0xzz'"),
            // Only a BLOB column reads 0x as bytes.
            (json!("0x01"), Text, "'0x01'"),
        ];
        for (value, kind, expected) in cases {
            assert_eq!(literal(&value, kind), expected, "{value}");
        }
    }

    #[test]
    fn insert_is_one_statement_with_a_tuple_per_row_without_generated_columns() {
        let columns = [
            col("id", ColumnKind::Number),
            col("it's \"x\"", ColumnKind::Text),
            col("pic", ColumnKind::Binary),
            col("total", ColumnKind::Number),
        ];
        let rows = [
            vec![json!(1), json!("a'b"), json!("0x00ff"), json!(3)],
            vec![json!(2), json!(null), json!(null), json!(4)],
        ];
        assert_eq!(
            row_statements(
                Statement::Insert,
                "my \"t\"",
                &columns,
                &rows,
                &layout(&["id"], &["TOTAL"])
            )
            .unwrap(),
            "INSERT INTO \"my \"\"t\"\"\" (\"id\", \"it's \"\"x\"\"\", \"pic\")\nVALUES\n  \
             (1, 'a''b', X'00ff'),\n  (2, NULL, NULL);\n"
        );
        let only = row_statements(
            Statement::Insert,
            "t",
            &columns[3..],
            &[vec![json!(1)]],
            &layout(&[], &["total"]),
        );
        assert!(matches!(only, Err(AppError::Invalid(_))));
    }

    #[test]
    fn update_and_delete_match_the_key_without_regard_to_case() {
        let columns = [col("ID", ColumnKind::Number), col("note", ColumnKind::Text)];
        let rows = [vec![json!(7), json!("x\\y")]];
        let keyed = layout(&["id"], &[]);
        assert_eq!(
            row_statements(Statement::Update, "t", &columns, &rows, &keyed).unwrap(),
            "UPDATE \"t\"\nSET \"note\" = 'x\\y'\nWHERE \"ID\" = 7;\n"
        );
        assert_eq!(
            row_statements(Statement::Delete, "t", &columns, &rows, &keyed).unwrap(),
            "DELETE FROM \"t\"\nWHERE \"ID\" = 7;\n"
        );
        // Selected generated columns still match, and are never set.
        let generated = layout(&["id"], &["note"]);
        assert!(matches!(
            row_statements(Statement::Update, "t", &columns, &rows, &generated),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn without_the_whole_key_one_row_is_picked_by_its_key() {
        let columns = [col("a", ColumnKind::Text), col("n", ColumnKind::Number)];
        let rows = [vec![json!("x"), json!(null)]];
        assert_eq!(
            row_statements(
                Statement::Delete,
                "t",
                &columns,
                &rows,
                &layout(&["rowid"], &[])
            )
            .unwrap(),
            "-- The key (rowid) is not in the result: rows are matched on every selected column, \
             one at a time.\nDELETE FROM \"t\"\nWHERE \"rowid\" = (SELECT \"rowid\" FROM \"t\" \
             WHERE \"a\" = 'x' AND \"n\" IS NULL LIMIT 1);\n"
        );
        assert_eq!(
            row_statements(
                Statement::Update,
                "t",
                &columns,
                &rows,
                &layout(&["k1", "k2"], &[])
            )
            .unwrap(),
            "-- The key (k1, k2) is not in the result: rows are matched on every selected \
             column, one at a time.\nUPDATE \"t\"\nSET \"a\" = 'x',\n    \"n\" = NULL\n\
             WHERE (\"k1\", \"k2\") = (SELECT \"k1\", \"k2\" FROM \"t\" WHERE \"a\" = 'x' AND \
             \"n\" IS NULL LIMIT 1);\n"
        );
        // A table whose rowid a column hides, with no primary key, has nothing to match on.
        assert!(matches!(
            row_statements(Statement::Delete, "t", &columns, &rows, &Layout::default()),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn filters_quote_names_and_values() {
        let conditions = [
            Condition {
                column: "a\"b".into(),
                kind: ColumnKind::Text,
                value: json!("it's"),
                negate: true,
            },
            Condition {
                column: "pic".into(),
                kind: ColumnKind::Binary,
                value: json!("0x0A"),
                negate: false,
            },
            Condition {
                column: "n".into(),
                kind: ColumnKind::Number,
                value: json!(null),
                negate: true,
            },
        ];
        assert_eq!(
            select_where("Or\"ders", &conditions, 5000).unwrap(),
            "SELECT * FROM \"Or\"\"ders\" WHERE \"a\"\"b\" <> 'it''s' AND \"pic\" = X'0a' \
             AND \"n\" IS NOT NULL LIMIT 1000;"
        );
        assert!(select_where("t", &[], 10).is_err());
    }

    #[test]
    fn the_preview_writes_the_values_apply_binds() {
        let edits = [
            RowEdit {
                key: vec![KeyValue {
                    column: "id".into(),
                    kind: ColumnKind::Number,
                    value: json!("7"),
                }],
                delete: false,
                insert: false,
                set: vec![
                    Change {
                        column: "n".into(),
                        kind: ColumnKind::Number,
                        value: Some("12".into()),
                    },
                    Change {
                        column: "s".into(),
                        kind: ColumnKind::Text,
                        value: Some("12".into()),
                    },
                    Change {
                        column: "b".into(),
                        kind: ColumnKind::Binary,
                        value: Some("0xFF".into()),
                    },
                    Change {
                        column: "z".into(),
                        kind: ColumnKind::Text,
                        value: None,
                    },
                ],
            },
            RowEdit {
                key: vec![KeyValue {
                    column: "id".into(),
                    kind: ColumnKind::Number,
                    value: json!(8),
                }],
                delete: true,
                ..RowEdit::default()
            },
        ];
        assert_eq!(
            preview_sql("t", &edits),
            "DELETE FROM \"t\" WHERE \"id\" = 8;\nUPDATE \"t\" SET \"n\" = 12, \"s\" = '12', \
             \"b\" = X'ff', \"z\" = NULL WHERE \"id\" = 7;"
        );
        let mut values = Vec::new();
        let sql = statement("t", &edits[0], &mut |value, kind| {
            values.push(stored(value, kind));
            format!("?{}", values.len())
        });
        assert_eq!(
            sql,
            "UPDATE \"t\" SET \"n\" = ?1, \"s\" = ?2, \"b\" = ?3, \"z\" = ?4 WHERE \"id\" = ?5"
        );
        assert_eq!(
            values,
            [
                Sql::Integer(12),
                Sql::Text("12".into()),
                Sql::Blob(vec![0xff]),
                Sql::Null,
                Sql::Integer(7),
            ]
        );
    }

    #[test]
    fn only_a_plain_select_from_one_relation_names_it() {
        let from = |sql: &str| {
            single_from(&tokens(sql)).map(|(s, t)| (s.map(str::to_owned), t.to_owned()))
        };
        let plain = |t: &str| Some((None, t.to_owned()));
        assert_eq!(from("SELECT * FROM t"), plain("t"));
        assert_eq!(
            from("select rowid, * from Orders as o where x = 1;"),
            plain("orders")
        );
        assert_eq!(
            from("SELECT * FROM \"my \"\"t\"\" \" LIMIT 5"),
            plain("my \"t\" ")
        );
        assert_eq!(from("SELECT * FROM [a b] ORDER BY 1"), plain("a b"));
        assert_eq!(from("SELECT * FROM `Été`"), plain("Été"));
        // Only ASCII letters fold.
        assert_eq!(from("SELECT * FROM Été"), plain("Été"));
        assert_eq!(
            from("SELECT * FROM main.\"T\" INDEXED BY i"),
            Some((Some("main".into()), "T".into()))
        );
        // Subqueries, strings and comments do not count.
        assert_eq!(
            from(
                "SELECT (SELECT max(x) FROM u JOIN v), 'a JOIN b' -- , c\n\
                 FROM t /* JOIN u */ WHERE id IN (SELECT id FROM u UNION SELECT 1) \
                 AND a IS NOT DISTINCT FROM b"
            ),
            plain("t")
        );
        for sql in [
            "SELECT * FROM t a JOIN t b ON a.id = b.p",
            "SELECT * FROM t, u",
            "SELECT * FROM t NATURAL JOIN u",
            "SELECT * FROM (SELECT * FROM t)",
            "SELECT * FROM t UNION SELECT * FROM u",
            "WITH c AS (SELECT 1) SELECT * FROM t",
            "SELECT * FROM pragma_table_info('t')",
            "SELECT 1",
            "SELECT * FROM t; SELECT * FROM u",
            "UPDATE t SET a = 1",
            "",
        ] {
            assert_eq!(from(sql), None, "{sql}");
        }
    }
}
