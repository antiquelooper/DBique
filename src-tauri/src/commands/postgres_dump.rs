//! PostgreSQL dump commands. Thin: validate, then call `db::postgres`.

use tauri::{State, WebviewWindow};

use super::{SQL_FILES, pg, pick_path, required};
use crate::AppState;
use crate::db::mysql::dump::restore::RestoreReport;
use crate::db::postgres::tools::dump::restore::{self, RestoreOptions, RestorePick};
use crate::db::postgres::tools::dump::{self, DumpOptions, DumpPlan, DumpReport};
use crate::error::Result;

/// The schemas of one database (with size estimates), for the dump options dialog.
#[tauri::command]
pub async fn postgres_dump_plan(
    state: State<'_, AppState>,
    id: String,
    database: String,
) -> Result<DumpPlan> {
    required(&database, "Database")?;
    dump::dump_plan(&pg(&state, &id).await?, &database).await
}

/// Dumps one database to a file the user picks, as `options` say. `None` if they cancel the
/// save dialog. `request_id` names the dump for `cancel_query`.
#[tauri::command]
pub async fn postgres_dump(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    options: DumpOptions,
    title: String,
) -> Result<Option<DumpReport>> {
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    options.validate()?;
    let db = pg(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = dump::dump_file_name(&database);
    let Some(path) = pick_path(&window, &title, SQL_FILES, Some(name)).await? else {
        return Ok(None);
    };
    dump::dump_with(&db, &database, &path, &options, &job)
        .await
        .map(Some)
}

/// First step of a restore: the user picks a `.sql` file, which is scanned (nothing runs) so
/// the frontend can say what it would do. `None` if they cancel the file dialog.
#[tauri::command]
pub async fn postgres_restore_pick(
    window: WebviewWindow,
    title: String,
) -> Result<Option<RestorePick>> {
    let Some(path) = pick_path(&window, &title, SQL_FILES, None).await? else {
        return Ok(None);
    };
    restore::pick(path).await.map(Some)
}

/// Second step: runs the picked file (by `token`) in `database`, or in a new database first.
/// The frontend confirms with the scan in front of the user. `request_id` names the restore for
/// `cancel_query`.
#[tauri::command]
pub async fn postgres_restore_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    token: String,
    options: RestoreOptions,
) -> Result<RestoreReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    if let Some(name) = &options.new_database {
        required(name, "New database name")?;
    }
    let db = pg(&state, &id).await?;
    let job = state.runs.start(&request_id);
    restore::run(&db, &database, &token, &options, &job).await
}
