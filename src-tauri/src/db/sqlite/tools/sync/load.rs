//! Reading a database for the sync and the comparison tab.

use rusqlite::Connection;

use super::{Note, NoteKind, OBJECT_LIMIT, Object, SchemaDdl, SchemaModel, Table, schema_ddl};
use crate::db::sqlite::tools::alter::apply::load as table_def;
use crate::db::sqlite::{Db, query_error, quote_schema};
use crate::error::{AppError, Result};

/// `schema` (`main` or an attached database) as the sync reads it: at most `limit` tables (in
/// name order), views and triggers (in the order they were made), and how many it holds. Virtual
/// tables, and tables whose definition cannot be read, are left out with a note; SQLite's own
/// tables and a virtual table's shadow tables silently.
pub(crate) fn read(c: &Connection, schema: &str, limit: usize) -> Result<(SchemaModel, usize)> {
    let mut stmt = c
        .prepare("SELECT schema, name, type FROM pragma_table_list")
        .map_err(query_error)?;
    let mut listed: Vec<(String, bool)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)?
        .into_iter()
        .filter(|(s, name, kind)| {
            s.eq_ignore_ascii_case(schema)
                && matches!(kind.as_str(), "table" | "virtual")
                && !name
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case("sqlite_"))
        })
        .map(|(_, name, kind)| (name, kind == "virtual"))
        .collect();
    listed.sort_by_cached_key(|(name, _)| (name.to_ascii_lowercase(), name.clone()));

    let objects = |kind: &str| -> Result<Vec<Object>> {
        let mut stmt = c
            .prepare(&format!(
                "SELECT name, tbl_name, sql FROM {}.sqlite_schema \
                 WHERE type = ?1 AND sql IS NOT NULL ORDER BY rowid",
                quote_schema(schema)
            ))
            .map_err(query_error)?;
        stmt.query_map([kind], |row| {
            Ok(Object {
                name: row.get(0)?,
                table: row.get(1)?,
                sql: row.get(2)?,
            })
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)
    };
    let mut views = objects("view")?;
    let mut triggers = objects("trigger")?;
    let tables_held = listed
        .iter()
        .filter(|(_, virtual_table)| !virtual_table)
        .count();
    let total = tables_held + views.len() + triggers.len();

    let mut tables = Vec::new();
    let mut notes = Vec::new();
    let mut left = limit;
    for (name, virtual_table) in listed {
        if virtual_table {
            notes.push(Note::new(NoteKind::VirtualTable).with("name", &name));
            continue;
        }
        if left == 0 {
            continue;
        }
        left -= 1;
        match table_def(c, schema, &name) {
            Ok(def) => tables.push(Table { name, def }),
            Err(e) => notes.push(
                Note::new(NoteKind::TableUnreadable)
                    .with("name", &name)
                    .with("reason", e),
            ),
        }
    }
    views.truncate(left);
    left -= views.len();
    triggers.truncate(left);
    Ok((
        SchemaModel {
            schema: schema.to_string(),
            tables,
            views,
            triggers,
            notes,
        },
        total,
    ))
}

/// `schema` for the sync. More objects than the sync reads is refused: a cut list would make
/// it drop what it did not read.
pub(crate) fn model(c: &Connection, schema: &str) -> Result<SchemaModel> {
    let (model, total) = read(c, schema, OBJECT_LIMIT)?;
    if total > OBJECT_LIMIT {
        return Err(AppError::invalid(format!(
            "{schema} holds {total} tables, views and triggers; the sync reads at most \
             {OBJECT_LIMIT}"
        )));
    }
    Ok(model)
}

/// The tables, views and triggers of `schema` (`main` or an attached database) for the sync.
pub async fn schema_model(db: &Db, schema: &str) -> Result<SchemaModel> {
    db.file(schema)?;
    let schema = schema.to_string();
    db.with(move |c| model(c, &schema)).await
}

/// The `CREATE` text of `schema` for the comparison tab, cut at the sync's limit.
pub async fn ddl(db: &Db, schema: &str) -> Result<SchemaDdl> {
    db.file(schema)?;
    let schema = schema.to_string();
    db.with(move |c| {
        let (model, total) = read(c, &schema, OBJECT_LIMIT)?;
        Ok(schema_ddl(&model, total))
    })
    .await
}
