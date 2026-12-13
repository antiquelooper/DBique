//! PostgreSQL transfer commands. Thin: validate, then call `db::postgres`.

use tauri::{State, WebviewWindow};

use super::mysql_tools::CSV_FILES;
use super::{pg, pick_path, required};
use crate::AppState;
use crate::db::mysql::tools::transfer::{
    ExportFormat, ExportReport, ImportOptions, ImportPick, ImportReport, export_file_name,
};
use crate::db::postgres::tools::transfer;
use crate::db::result_export::{ROW_CAP, ResultExportReport, ResultFormat};
use crate::db::target_db;
use crate::error::Result;

/// Writes the table, view or materialized view to a file the user picks. `None` if they cancel.
/// `request_id` names the export for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn postgres_export_table(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    schema: String,
    table: String,
    format: ExportFormat,
    title: String,
) -> Result<Option<ExportReport>> {
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    let db = pg(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = export_file_name(&table, format);
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    transfer::export_table(&db, &database, &schema, &table, format, &path, &job)
        .await
        .map(Some)
}

/// Runs the statement of a result again and writes its whole result (not just the rows the grid
/// holds) to a file the user picks. `None` if they cancel. `request_id` names the export for
/// `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn postgres_export_query(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: Option<String>,
    schema: Option<String>,
    query: String,
    format: ResultFormat,
    title: String,
) -> Result<Option<ResultExportReport>> {
    required(&request_id, "Request id")?;
    required(&query, "Query")?;
    // Before the dialog: a statement that cannot be exported should not ask for a file.
    transfer::ensure_read_only(&query)?;
    let conn = state.connection(&id)?;
    let db = pg(&state, &id).await?;
    let job = state.runs.start(&request_id);
    let name = format.file_name("result");
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    let database = target_db(&conn, database.as_deref());
    let schema = schema.as_deref();
    transfer::export_query(&db, database, schema, &query, format, &path, ROW_CAP, &job)
        .await
        .map(Some)
}

/// First step of a CSV import: the user picks the file, the backend remembers it and returns
/// what the mapping prompt needs. `None` if they cancel.
#[tauri::command]
pub async fn postgres_import_pick(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
    table: String,
    title: String,
) -> Result<Option<ImportPick>> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    let db = pg(&state, &id).await?;
    let Some(path) = pick_path(&window, &title, CSV_FILES, None).await? else {
        return Ok(None);
    };
    transfer::import_pick(&db, &database, &schema, &table, path)
        .await
        .map(Some)
}

/// Second step: inserts the picked file (by `token`) in one transaction. The frontend confirms
/// first. `request_id` names the import for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn postgres_import_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    schema: String,
    table: String,
    token: String,
    options: ImportOptions,
) -> Result<ImportReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    required(&table, "Table")?;
    let db = pg(&state, &id).await?;
    let job = state.runs.start(&request_id);
    transfer::import_csv(&db, &database, &schema, &table, &token, &options, &job).await
}
