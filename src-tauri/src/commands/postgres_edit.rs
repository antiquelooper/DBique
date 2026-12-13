//! PostgreSQL edit commands. Thin: validate, then call `db::postgres`.

use serde_json::Value;
use tauri::State;

use super::{pg, required};
use crate::AppState;
use crate::db::mysql::tools::TableKeys;
use crate::db::mysql::tools::edit::{self as mysql_edit, EditReport, RowEdit};
use crate::db::mysql::tools::sql::{Condition, RowColumn, Statement};
use crate::db::postgres::tools::edit::{self, EditInfo, Origin};
use crate::db::postgres::tools::sources;
use crate::error::Result;

/// What the grid menu needs to follow keys from a cell: the row key and both directions of
/// foreign keys of `schema.table`.
#[tauri::command]
pub async fn postgres_table_keys(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<TableKeys> {
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    pg(&state, &id)
        .await?
        .with(Some(database.as_str()), async |c| {
            sources::table_keys(c, &schema, &table).await
        })
        .await
}

/// INSERT, UPDATE or DELETE statements for result rows, as text for an editor. `origin` is the
/// result's origin table, if it has a single one.
#[tauri::command]
pub async fn postgres_row_sql(
    state: State<'_, AppState>,
    id: String,
    statement: Statement,
    origin: Option<Origin>,
    columns: Vec<RowColumn>,
    rows: Vec<Vec<Value>>,
) -> Result<String> {
    edit::row_sql(
        &pg(&state, &id).await?,
        statement,
        origin.as_ref(),
        &columns,
        &rows,
    )
    .await
}

/// ``SELECT * FROM "schema"."table" WHERE … LIMIT n``: a filter or a foreign key lookup.
#[tauri::command]
pub async fn postgres_where_sql(
    schema: String,
    table: String,
    conditions: Vec<Condition>,
    limit: usize,
) -> Result<String> {
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    edit::select_where(Some(&schema), &table, &conditions, limit)
}

/// Whether the result of `query` can be edited as `schema.table`, and what its columns allow.
#[tauri::command]
pub async fn postgres_edit_info(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
    query: String,
) -> Result<EditInfo> {
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    edit::edit_info(
        &pg(&state, &id).await?,
        Some(database.as_str()),
        &schema,
        &table,
        &query,
    )
    .await
}

/// The statements `postgres_apply_edits` runs, as text for the review dialog. Nothing is
/// executed, so no connection is needed.
#[tauri::command]
pub async fn postgres_edit_preview(
    schema: String,
    table: String,
    edits: Vec<RowEdit>,
) -> Result<String> {
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    mysql_edit::validate(&edits)?;
    Ok(edit::preview_sql(&schema, &table, &edits))
}

/// Applies the edits of a result grid in one transaction; any failure changes nothing. The
/// frontend shows `postgres_edit_preview` and asks first.
#[tauri::command]
pub async fn postgres_apply_edits(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
    edits: Vec<RowEdit>,
) -> Result<EditReport> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    edit::apply(
        &pg(&state, &id).await?,
        Some(database.as_str()),
        &schema,
        &table,
        &edits,
    )
    .await
}
