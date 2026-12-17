//! SQLite transfer commands. Thin: validate, then call `db::sqlite::tools::transfer`.

use tauri::{State, WebviewWindow};

use super::mysql_tools::CSV_FILES;
use super::{pick_path, required};
use crate::AppState;
use crate::db::mysql::tools::transfer::{
    ExportFormat, ExportReport, ImportOptions, ImportPick, ImportReport, export_file_name,
};
use crate::db::postgres::session::Setup;
use crate::db::result_export::{ROW_CAP, ResultExportReport, ResultFormat};
use crate::db::sqlite::{self, tools::transfer};
use crate::error::Result;

/// The connection's database file (a cheap clone), opened on first use.
async fn file(state: &State<'_, AppState>, id: &str) -> Result<sqlite::Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

/// Writes the table or view to a file the user picks. `None` if they cancel. `request_id` names
/// the export for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sqlite_export_table(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
    table: String,
    format: ExportFormat,
    title: String,
) -> Result<Option<ExportReport>> {
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    let db = file(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = export_file_name(&table, format);
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    transfer::export_table(&db, &schema, &table, format, &path, &job)
        .await
        .map(Some)
}

/// Runs the statement of a result again and writes its whole result (not just the rows the grid
/// holds) to a file the user picks. `None` if they cancel. `request_id` names the export for
/// `cancel_query`. `setup`: the query tab's kept session, which it then runs on.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sqlite_export_query(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    query: String,
    format: ResultFormat,
    title: String,
    setup: Option<Setup>,
) -> Result<Option<ResultExportReport>> {
    required(&request_id, "Request id")?;
    required(&query, "Query")?;
    // Before the dialog: a statement that cannot be exported should not ask for a file.
    transfer::ensure_read_only(&query)?;
    let db = file(&state, &id).await?;
    let job = state.runs.start(&request_id);
    let name = format.file_name("result");
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    transfer::export_query(
        &db,
        &query,
        format,
        &path,
        ROW_CAP,
        &job,
        &setup.unwrap_or_default(),
    )
    .await
    .map(Some)
}

/// First step of a CSV import: the user picks the file, the backend remembers it and returns
/// what the mapping prompt needs. `None` if they cancel.
#[tauri::command]
pub async fn sqlite_import_pick(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    schema: String,
    table: String,
    title: String,
) -> Result<Option<ImportPick>> {
    state.writable(&id)?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    let db = file(&state, &id).await?;
    let Some(path) = pick_path(&window, &title, CSV_FILES, None).await? else {
        return Ok(None);
    };
    transfer::import_pick(&db, &schema, &table, path)
        .await
        .map(Some)
}

/// Second step: inserts the picked file (by `token`) in one transaction. The frontend confirms
/// first. `request_id` names the import for `cancel_query`.
#[tauri::command]
pub async fn sqlite_import_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
    table: String,
    token: String,
    options: ImportOptions,
) -> Result<ImportReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    required(&table, "Table")?;
    let db = file(&state, &id).await?;
    let job = state.runs.start(&request_id);
    transfer::import_csv(&db, &schema, &table, &token, options, &job).await
}
