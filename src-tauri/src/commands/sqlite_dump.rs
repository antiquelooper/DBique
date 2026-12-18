//! SQLite dump and restore commands. Thin: validate, then call `db::sqlite::tools::dump`.

use tauri::{State, WebviewWindow};

use super::{SQL_FILES, pick_path, required};
use crate::AppState;
use crate::db::mysql::dump::DumpReport;
use crate::db::mysql::dump::restore::RestoreReport;
use crate::db::postgres::tools::dump::restore::RestorePick;
use crate::db::sqlite::Db;
use crate::db::sqlite::tools::dump::{self, DumpOptions, restore};
use crate::error::Result;

/// The connection's SQLite file (a cheap clone), checked on first use.
async fn sqlite(state: &State<'_, AppState>, id: &str) -> Result<Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

/// Dumps the database to a file the user picks, as `options` say. `None` if they cancel the
/// save dialog. `request_id` names the dump for `cancel_query`. Reads only, so read-only
/// connections may.
#[tauri::command]
pub async fn sqlite_dump(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    options: DumpOptions,
    title: String,
) -> Result<Option<DumpReport>> {
    required(&request_id, "Request id")?;
    options.validate()?;
    let db = sqlite(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = dump::dump_file_name(&db)?;
    let Some(path) = pick_path(&window, &title, SQL_FILES, Some(name)).await? else {
        return Ok(None);
    };
    dump::dump(&db, &path, &options, &job).await.map(Some)
}

/// The tables the Dump dialog offers: those a dump writes, so not a virtual table's own.
#[tauri::command]
pub async fn sqlite_dump_tables(state: State<'_, AppState>, id: String) -> Result<Vec<String>> {
    dump::tables(&sqlite(&state, &id).await?).await
}

/// First step of a restore: the user picks a `.sql` file, which is scanned (nothing runs) so
/// the frontend can say what it would do. `None` if they cancel the file dialog.
#[tauri::command]
pub async fn sqlite_restore_pick(
    window: WebviewWindow,
    title: String,
) -> Result<Option<RestorePick>> {
    let Some(path) = pick_path(&window, &title, SQL_FILES, None).await? else {
        return Ok(None);
    };
    restore::pick(path).await.map(Some)
}

/// Second step: runs the picked file (by `token`) in one transaction. The frontend confirms with
/// the scan in front of the user. `request_id` names the restore for `cancel_query`.
#[tauri::command]
pub async fn sqlite_restore_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    token: String,
) -> Result<RestoreReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    let db = sqlite(&state, &id).await?;
    let job = state.runs.start(&request_id);
    restore::run(&db, &token, &job).await
}
