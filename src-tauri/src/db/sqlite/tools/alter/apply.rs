//! Running a table change on the file: reading the definition, the review with the notes only the
//! rows can give, the change itself in one transaction, and CREATE TABLE.

use rusqlite::{Connection, OptionalExtension};

use super::{
    ColumnDef, ColumnDefault, Generated, IndexColumn, IndexDef, TableDef, TableOptions,
    create_statements, diff, invalid, parse, prefix, script,
};
pub use crate::db::mysql::tools::alter::apply::AlterPreview;
use crate::db::postgres::quote_ident;
use crate::db::sqlite::{Db, exec, query_error, quote_schema};
use crate::error::Result;

/// The table of `schema` (`main` or an attached database) as the editor works on it, with the
/// stored SQL a rebuild needs.
pub async fn table_def(db: &Db, schema: &str, table: &str) -> Result<TableDef> {
    let (schema, table) = (schema.to_string(), table.to_string());
    db.with(move |c| load(c, &schema, &table)).await
}

/// A default as `table_info` reports it: the text after `DEFAULT`.
fn read_default(text: Option<String>) -> ColumnDefault {
    let Some(text) = text else {
        return ColumnDefault::Absent;
    };
    if text.eq_ignore_ascii_case("null") {
        return ColumnDefault::Null;
    }
    match parse::tokens(&text).as_slice() {
        [t] if t.kind == parse::Kind::Str && t.span == (0..text.len()) => {
            ColumnDefault::Literal(t.text.clone())
        }
        _ => ColumnDefault::Expr(text),
    }
}

pub(crate) fn load(c: &Connection, schema: &str, table: &str) -> Result<TableDef> {
    let stored = format!("{}.sqlite_schema", quote_schema(schema));
    let (kind, without_rowid, strict) = c
        .query_row(
            "SELECT type, wr, strict FROM pragma_table_list(?1) WHERE schema = ?2 COLLATE NOCASE",
            [table, schema],
            |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(query_error)?
        .ok_or_else(|| crate::error::AppError::NotFound(format!("Table {table} not found")))?;
    if kind != "table" {
        return Err(invalid(format!(
            "{table} is a {kind}; only a table's structure can be edited"
        )));
    }
    let sql: String = c
        .query_row(
            &format!("SELECT sql FROM {stored} WHERE type = 'table' AND name = ?1 COLLATE NOCASE"),
            [table],
            |row| row.get(0),
        )
        .map_err(query_error)?;
    let parsed = parse::create_table(&sql)?;

    let mut stmt = c
        .prepare(
            "SELECT name, type, \"notnull\", dflt_value, pk, hidden \
             FROM pragma_table_xinfo(?1, ?2) ORDER BY cid",
        )
        .map_err(query_error)?;
    let rows = stmt
        .query_map([table, schema], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)?;
    let mut key: Vec<(i64, String)> = Vec::new();
    let mut columns = Vec::with_capacity(rows.len());
    for (name, column_type, not_null, default, pk, hidden) in rows {
        if pk > 0 {
            key.push((pk, name.clone()));
        }
        let generated = matches!(hidden, 2 | 3).then(|| Generated {
            expression: parsed
                .column(&name)
                .and_then(|c| c.generated.clone())
                .unwrap_or_default(),
            stored: hidden == 3,
        });
        columns.push(ColumnDef {
            name,
            renamed_from: None,
            column_type,
            nullable: !not_null,
            default: read_default(default),
            generated,
        });
    }
    key.sort();

    let mut stmt = c
        .prepare(&format!(
            "SELECT il.name, il.\"unique\", il.partial, s.sql \
             FROM pragma_index_list(?1, ?2) il \
             JOIN {stored} s ON s.type = 'index' AND s.name = il.name \
             WHERE il.origin = 'c' ORDER BY il.name"
        ))
        .map_err(query_error)?;
    let found = stmt
        .query_map([table, schema], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)?;
    let mut parts = c
        .prepare("SELECT name, \"desc\" FROM pragma_index_xinfo(?1, ?2) WHERE key ORDER BY seqno")
        .map_err(query_error)?;
    let mut indexes = Vec::with_capacity(found.len());
    for (name, unique, partial, sql) in found {
        let columns = parts
            .query_map([name.as_str(), schema], |row| {
                Ok(IndexColumn {
                    name: row.get(0)?,
                    desc: row.get(1)?,
                })
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(query_error)?;
        indexes.push(IndexDef {
            where_clause: if partial {
                parse::index_where(&sql)
            } else {
                None
            },
            name,
            unique,
            columns,
            sql: Some(sql),
        });
    }

    let mut stmt = c
        .prepare(&format!(
            "SELECT sql FROM {stored} \
             WHERE type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE ORDER BY rowid"
        ))
        .map_err(query_error)?;
    let triggers = stmt
        .query_map([table], |row| row.get(0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<String>>>)
        .map_err(query_error)?;

    Ok(TableDef {
        columns,
        primary_key: key.into_iter().map(|(_, name)| name).collect(),
        indexes,
        options: TableOptions {
            strict,
            without_rowid,
        },
        sql,
        triggers,
    })
}

/// Refuses a change planned on a definition someone has changed since: the plan would rebuild
/// the table from text that is no longer there.
fn refuse_stale(c: &Connection, schema: &str, table: &str, current: &TableDef) -> Result<()> {
    if load(c, schema, table)? != *current {
        return Err(invalid(
            "The table was changed by someone else after it was loaded. \
             Refresh the panel and make the changes again.",
        ));
    }
    Ok(())
}

/// A name for the rebuild's new table that nothing in the database has.
fn temp_name(c: &Connection, schema: &str) -> Result<String> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT 1 FROM {}.sqlite_schema WHERE name = ?1 COLLATE NOCASE",
            quote_schema(schema)
        ))
        .map_err(query_error)?;
    let mut n = 1u64;
    loop {
        let name = format!("_dbique_rebuild{n}");
        if !stmt.exists([&name]).map_err(query_error)? {
            return Ok(name);
        }
        n += 1;
    }
}

pub(crate) fn foreign_keys(c: &Connection) -> Result<bool> {
    c.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .map_err(query_error)
}

/// The review: the statements with their warnings, and the NULL counts of the columns that
/// become NOT NULL.
pub async fn preview(
    db: &Db,
    schema: &str,
    table: &str,
    current: TableDef,
    desired: TableDef,
) -> Result<AlterPreview> {
    let (within, name) = (schema.to_string(), table.to_string());
    let (plan, foreign_keys) = db
        .with(move |c| {
            refuse_stale(c, &within, &name, &current)?;
            let plan = diff(&within, &name, &current, &desired, &temp_name(c, &within)?)?;
            Ok((plan, foreign_keys(c)?))
        })
        .await?;
    if plan.statements.is_empty() {
        return Ok(AlterPreview {
            sql: String::new(),
            destructive: false,
        });
    }
    let mut warnings = plan.warnings.clone();
    let mut destructive = plan.destructive;
    for (column, filled) in &plan.not_null {
        let nulls = exec::count_rows(
            db,
            &format!(
                "SELECT 1 FROM {}{} WHERE {} IS NULL",
                prefix(schema),
                quote_ident(table),
                quote_ident(column)
            ),
        )
        .await;
        match nulls {
            Ok(0) => {}
            Ok(n) => {
                destructive = true;
                warnings.push(if *filled {
                    format!(
                        "Column {column} becomes NOT NULL: its default replaces NULL in {n} rows."
                    )
                } else {
                    format!(
                        "Column {column} becomes NOT NULL but {n} rows hold NULL and it has no \
                         default: applying fails and nothing changes."
                    )
                });
            }
            Err(e) => warnings.push(format!("Could not check whether {column} holds NULLs: {e}")),
        }
    }
    Ok(AlterPreview {
        sql: script(&warnings, &plan.script(schema, foreign_keys)),
        destructive,
    })
}

/// Views of `schema` that read fine now, by name: a rebuild must leave them that way. Only views
/// of the table's own database can name it.
pub(crate) fn working_views(c: &Connection, schema: &str) -> Result<Vec<String>> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT name FROM {}.sqlite_schema WHERE type = 'view'",
            quote_schema(schema)
        ))
        .map_err(query_error)?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)?;
    Ok(names
        .into_iter()
        .filter(|v| view_reads(c, schema, v).is_ok())
        .collect())
}

/// Preparing a SELECT over a view resolves every table and column it names.
pub(crate) fn view_reads(c: &Connection, schema: &str, view: &str) -> rusqlite::Result<()> {
    c.prepare(&format!(
        "SELECT * FROM {}.{} LIMIT 0",
        quote_schema(schema),
        quote_ident(view)
    ))
    .map(drop)
}

/// Rows of `schema` whose parent row is missing.
pub(crate) fn broken_foreign_keys(c: &Connection, schema: &str) -> Result<i64> {
    c.query_row(
        // A NULL table checks them all; `WHERE schema = ?` would not pick the database.
        "SELECT count(*) FROM pragma_foreign_key_check(NULL, ?1)",
        [schema],
        |row| row.get(0),
    )
    .map_err(query_error)
}

/// Runs the change in one transaction: all of it or, on any error, none of it. The table is read
/// again inside the transaction, and a change by someone else since `current` was read refuses
/// it. A rebuild runs with foreign keys off, as SQLite prescribes, and must not leave more rows
/// with a missing parent, or a view that no longer reads.
pub async fn apply(
    db: &Db,
    schema: &str,
    table: &str,
    current: TableDef,
    desired: TableDef,
) -> Result<()> {
    let (schema, table) = (schema.to_string(), table.to_string());
    db.with(move |c| {
        let plan = diff(&schema, &table, &current, &desired, &temp_name(c, &schema)?)?;
        if plan.statements.is_empty() {
            return Err(invalid("There are no changes to apply"));
        }
        let switch = plan.rebuild && foreign_keys(c)?;
        if switch {
            c.execute_batch("PRAGMA foreign_keys = OFF")
                .map_err(query_error)?;
        }
        c.execute_batch("BEGIN IMMEDIATE").map_err(query_error)?;
        let done = (|| {
            refuse_stale(c, &schema, &table, &current)?;
            let (views, broken) = if plan.rebuild {
                (working_views(c, &schema)?, broken_foreign_keys(c, &schema)?)
            } else {
                (Vec::new(), 0)
            };
            for statement in &plan.statements {
                c.execute_batch(statement).map_err(query_error)?;
            }
            if plan.rebuild {
                let now = broken_foreign_keys(c, &schema)?;
                if now > broken {
                    return Err(invalid(format!(
                        "PRAGMA foreign_key_check finds {} more rows whose parent row is missing; \
                         nothing was changed.",
                        now - broken
                    )));
                }
                for view in &views {
                    view_reads(c, &schema, view).map_err(|e| {
                        invalid(format!(
                            "View {view} would no longer read ({}); nothing was changed.",
                            query_error(e)
                        ))
                    })?;
                }
            }
            c.execute_batch("COMMIT").map_err(query_error)
        })();
        if done.is_err() {
            let _ = c.execute_batch("ROLLBACK");
        }
        if switch {
            let _ = c.execute_batch("PRAGMA foreign_keys = ON");
        }
        done
    })
    .await
}

/// The review of a new table of `schema`: its `CREATE TABLE` and `CREATE INDEX` statements.
pub fn create_preview(schema: &str, table: &str, def: &TableDef) -> Result<String> {
    Ok(create_statements(schema, table, def)?.join("\n\n"))
}

/// Creates the table and its indexes in `schema`, in one transaction. An existing table of that
/// name is SQLite's error.
pub async fn create(db: &Db, schema: &str, table: &str, def: TableDef) -> Result<()> {
    let statements = create_statements(schema, table, &def)?;
    db.with(move |c| {
        let tx = c.unchecked_transaction().map_err(query_error)?;
        for statement in &statements {
            tx.execute_batch(statement).map_err(query_error)?;
        }
        tx.commit().map_err(query_error)
    })
    .await
}
