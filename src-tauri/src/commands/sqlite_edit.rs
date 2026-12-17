//! SQLite result tools commands. Thin: validate, then call `db::sqlite::tools::edit`.

use serde_json::Value;
use tauri::State;

use super::required;
use crate::AppState;
use crate::db::mysql::tools::TableKeys;
use crate::db::mysql::tools::edit::{EditReport, RowEdit, validate};
use crate::db::mysql::tools::sql::{Condition, RowColumn, Statement};
use crate::db::sqlite::Db;
use crate::db::sqlite::tools::edit::{self, EditInfo};
use crate::error::Result;

async fn sqlite(state: &State<'_, AppState>, id: &str) -> Result<Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

/// What the grid menu needs to follow keys from a cell: the row key and both directions of
/// foreign keys of `table`.
#[tauri::command]
pub async fn sqlite_table_keys(
    state: State<'_, AppState>,
    id: String,
    table: String,
) -> Result<TableKeys> {
    required(&table, "Table")?;
    edit::table_keys(&sqlite(&state, &id).await?, table).await
}

/// INSERT, UPDATE or DELETE statements for result rows, as text for an editor. `table` is the
/// result's origin table, if it has a single one.
#[tauri::command]
pub async fn sqlite_row_sql(
    state: State<'_, AppState>,
    id: String,
    statement: Statement,
    table: Option<String>,
    columns: Vec<RowColumn>,
    rows: Vec<Vec<Value>>,
) -> Result<String> {
    edit::row_sql(&sqlite(&state, &id).await?, statement, table, columns, rows).await
}

/// ``SELECT * FROM "table" WHERE … LIMIT n``: a filter or a foreign key lookup.
#[tauri::command]
pub async fn sqlite_where_sql(
    table: String,
    conditions: Vec<Condition>,
    limit: usize,
) -> Result<String> {
    required(&table, "Table")?;
    edit::select_where(&table, &conditions, limit)
}

/// Whether the result of `query` can be edited as `table`, and what its columns allow.
#[tauri::command]
pub async fn sqlite_edit_info(
    state: State<'_, AppState>,
    id: String,
    table: String,
    query: String,
) -> Result<EditInfo> {
    required(&table, "Table")?;
    edit::edit_info(&sqlite(&state, &id).await?, table, &query).await
}

/// The statements `sqlite_apply_edits` runs, as text for the review dialog. Nothing is executed,
/// so no connection is needed.
#[tauri::command]
pub async fn sqlite_edit_preview(table: String, edits: Vec<RowEdit>) -> Result<String> {
    required(&table, "Table")?;
    validate(&edits)?;
    Ok(edit::preview_sql(&table, &edits))
}

/// Applies the edits of a result grid in one transaction; any failure changes nothing. The
/// frontend shows `sqlite_edit_preview` and asks first.
#[tauri::command]
pub async fn sqlite_apply_edits(
    state: State<'_, AppState>,
    id: String,
    table: String,
    edits: Vec<RowEdit>,
) -> Result<EditReport> {
    state.writable(&id)?;
    required(&table, "Table")?;
    edit::apply(&sqlite(&state, &id).await?, table, edits).await
}
