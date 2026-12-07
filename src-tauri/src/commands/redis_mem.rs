//! Redis memory analysis commands. Thin: the panel starts a background scan,
//! polls it and stops it; the logic is in `db::redis::mem`.

use tauri::State;

use crate::AppState;
use crate::db::redis::mem::{self as redis_mem, MemPoll, MemStart};
use crate::error::Result;

/// Starts sampling `db`: `sample` keys at most (1 to 100000).
#[tauri::command]
pub async fn redis_mem_start(
    state: State<'_, AppState>,
    id: String,
    db: String,
    sample: u64,
) -> Result<MemStart> {
    let conn = state.connection(&id)?;
    let manager = state.session(&conn).await?.redis()?.clone();
    redis_mem::start(&manager, &db, sample).await
}

/// Progress, and the report once the scan ended. Reading keeps the scan alive.
#[tauri::command]
pub fn redis_mem_poll(job: String) -> Result<MemPoll> {
    redis_mem::poll(&job)
}

/// The scan ends after its current page; poll for the partial report.
#[tauri::command]
pub fn redis_mem_stop(job: String) -> Result<()> {
    redis_mem::stop(&job);
    Ok(())
}
