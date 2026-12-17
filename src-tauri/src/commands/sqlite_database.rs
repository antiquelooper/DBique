//! SQLite database commands. Thin: validate, then call `db::sqlite::tools::database`.

use tauri::{State, WebviewWindow};

use super::{SQLITE_FILES, pick_path, required};
use crate::AppState;
use crate::db::sqlite::Db;
use crate::db::sqlite::tools::database::{self, BackupReport, DatabaseInfo};
use crate::error::Result;

/// The connection's SQLite file (a cheap clone), checked on first use.
async fn sqlite(state: &State<'_, AppState>, id: &str) -> Result<Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

/// `schema` is `main` or a database the connection attaches; so for every command here.
#[tauri::command]
pub async fn sqlite_database_info(
    state: State<'_, AppState>,
    id: String,
    schema: String,
) -> Result<DatabaseInfo> {
    required(&schema, "Database")?;
    database::database_info(&sqlite(&state, &id).await?, &schema).await
}

/// `PRAGMA integrity_check`. `request_id` names it for `cancel_query`.
#[tauri::command]
pub async fn sqlite_integrity_check(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
) -> Result<Vec<String>> {
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    let db = sqlite(&state, &id).await?;
    let job = state.runs.start(&request_id);
    database::integrity_check(&db, &schema, &job).await
}

/// `VACUUM`. The frontend confirms first; `request_id` names it for `cancel_query`.
#[tauri::command]
pub async fn sqlite_vacuum(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    let db = sqlite(&state, &id).await?;
    let job = state.runs.start(&request_id);
    database::vacuum(&db, &schema, &job).await
}

/// `PRAGMA optimize`. The frontend confirms first; `request_id` names it for `cancel_query`.
#[tauri::command]
pub async fn sqlite_optimize(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    let db = sqlite(&state, &id).await?;
    let job = state.runs.start(&request_id);
    database::optimize(&db, &schema, &job).await
}

/// Copies the database to a file the user picks. `None` if they cancel the dialog.
/// `request_id` names the backup for `cancel_query`. Reads only, so read-only connections may.
#[tauri::command]
pub async fn sqlite_backup(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    schema: String,
    title: String,
) -> Result<Option<BackupReport>> {
    required(&request_id, "Request id")?;
    required(&schema, "Database")?;
    let db = sqlite(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = database::backup_file_name(&db, &schema)?;
    let Some(path) = pick_path(&window, &title, SQLITE_FILES, Some(name)).await? else {
        return Ok(None);
    };
    database::backup(&db, &schema, &path, &job).await.map(Some)
}
