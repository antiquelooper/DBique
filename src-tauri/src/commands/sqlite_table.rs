//! SQLite table commands. Thin: validate, then call `db::sqlite`.

use tauri::State;

use super::required;
use crate::AppState;
use crate::db::postgres::tools::table::Generate;
use crate::db::sqlite::Db;
use crate::db::sqlite::tools::table::{self, TableDetails};
use crate::error::Result;

/// The connection's SQLite file (a cheap clone), checked on first use.
async fn file(state: &State<'_, AppState>, id: &str) -> Result<Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

#[tauri::command]
pub async fn sqlite_table_details(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
) -> Result<TableDetails> {
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::table_details(&file(&state, &id).await?, &schema, &table).await
}

/// A statement for the editor; nothing runs.
#[tauri::command]
pub async fn sqlite_generate(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
    what: Generate,
) -> Result<String> {
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::generate(&file(&state, &id).await?, &schema, &table, what).await
}

/// Exact `COUNT(*)`, stopped after 30 s.
#[tauri::command]
pub async fn sqlite_count_rows(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
) -> Result<u64> {
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::count_rows(&file(&state, &id).await?, &schema, &table).await
}

/// `DELETE FROM` the table. The frontend makes the user type the table name first.
#[tauri::command]
pub async fn sqlite_empty_table(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::empty_table(&file(&state, &id).await?, &schema, &table).await
}

/// `DROP TABLE` or `DROP VIEW`. The frontend makes the user type the name first.
#[tauri::command]
pub async fn sqlite_drop_table(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::drop_table(&file(&state, &id).await?, &schema, &table).await
}

#[tauri::command]
pub async fn sqlite_rename_table(
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
    new_name: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    table::rename_table(&file(&state, &id).await?, &schema, &table, &new_name).await
}
