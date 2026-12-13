//! PostgreSQL table commands. Thin: validate, then call `db::postgres`.

use tauri::State;

use super::{pg, required};
use crate::AppState;
use crate::db::postgres::tools::table::{self, Generate, TableDetails};
use crate::error::Result;

/// A relation's address; the frontend sends a tree path as three names.
fn named(database: &str, schema: &str, table: &str) -> Result<()> {
    required(database, "Database")?;
    required(schema, "Schema")?;
    required(table, "Table")
}

#[tauri::command]
pub async fn postgres_table_details(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<TableDetails> {
    named(&database, &schema, &table)?;
    table::table_details(&pg(&state, &id).await?, &database, &schema, &table).await
}

/// A statement for the editor; nothing runs.
#[tauri::command]
pub async fn postgres_generate(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
    what: Generate,
) -> Result<String> {
    named(&database, &schema, &table)?;
    table::generate(&pg(&state, &id).await?, &database, &schema, &table, what).await
}

/// Exact `count(*)`; the server stops it after 30 s.
#[tauri::command]
pub async fn postgres_count_rows(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<u64> {
    named(&database, &schema, &table)?;
    table::count_rows(&pg(&state, &id).await?, &database, &schema, &table).await
}

/// `TRUNCATE TABLE`. The frontend makes the user type the table name first.
#[tauri::command]
pub async fn postgres_truncate_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    named(&database, &schema, &table)?;
    table::truncate_table(&pg(&state, &id).await?, &database, &schema, &table).await
}

/// `DROP TABLE`, `DROP VIEW`, … The frontend makes the user type the name first.
#[tauri::command]
pub async fn postgres_drop_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    named(&database, &schema, &table)?;
    table::drop_table(&pg(&state, &id).await?, &database, &schema, &table).await
}

#[tauri::command]
pub async fn postgres_rename_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
    new_name: String,
) -> Result<()> {
    state.writable(&id)?;
    named(&database, &schema, &table)?;
    table::rename_table(
        &pg(&state, &id).await?,
        &database,
        &schema,
        &table,
        &new_name,
    )
    .await
}

/// `REFRESH MATERIALIZED VIEW`. `request_id` names it for `cancel_query`.
#[tauri::command]
pub async fn postgres_refresh_matview(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    schema: String,
    name: String,
) -> Result<()> {
    state.writable(&id)?;
    named(&database, &schema, &name)?;
    table::refresh_matview(
        &pg(&state, &id).await?,
        &state.runs,
        &request_id,
        &database,
        &schema,
        &name,
    )
    .await
}
