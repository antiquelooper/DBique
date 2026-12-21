//! Editor support commands: query history and the names behind completion
//!. Thin: find the connection, then call `history` or the engine's schema names.

use tauri::State;

use super::required;
use crate::AppState;
use crate::db::mysql::schema_names::{self, SchemaNames};
use crate::db::{Session, postgres, sqlite};
use crate::error::{AppError, Result};
use crate::history::{self, Entry};

/// Records statements that ran, unless the connection's history is off.
#[tauri::command]
pub async fn history_record(
    state: State<'_, AppState>,
    id: String,
    entries: Vec<Entry>,
) -> Result<()> {
    let conn = state.connection(&id)?;
    let dir = state.config_dir.clone();
    // The append is synced to disk: keep that wait off the async runtime.
    tauri::async_runtime::spawn_blocking(move || history::record(&dir, &conn, entries))
        .await
        .map_err(AppError::internal)?
        .map(|_| ())
}

/// The connection's recorded statements, newest first (at most 1000).
#[tauri::command]
pub async fn history_list(state: State<'_, AppState>, id: String) -> Result<Vec<Entry>> {
    state.connection(&id)?;
    history::list(&state.config_dir, &id)
}

/// How many statements `history_list` would return.
#[tauri::command]
pub async fn history_count(state: State<'_, AppState>, id: String) -> Result<usize> {
    state.connection(&id)?;
    history::count(&state.config_dir, &id)
}

#[tauri::command]
pub async fn history_clear(state: State<'_, AppState>, id: String) -> Result<()> {
    state.connection(&id)?;
    history::clear(&state.config_dir, &id)
}

/// What the user chose for the connection; `None` = the default (on, off for Production).
#[tauri::command]
pub async fn history_enabled(state: State<'_, AppState>, id: String) -> Result<Option<bool>> {
    state.connection(&id)?;
    history::preference(&state.config_dir, &id)
}

#[tauri::command]
pub async fn history_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: Option<bool>,
) -> Result<()> {
    state.connection(&id)?;
    history::set_preference(&state.config_dir, &id, enabled)
}

/// Tables, views and column types of a MySQL or PostgreSQL database or a SQLite schema (`main`
/// or an attached file), for completion.
#[tauri::command]
pub async fn schema_names(
    state: State<'_, AppState>,
    id: String,
    db: String,
) -> Result<SchemaNames> {
    required(&db, "Database")?;
    let conn = state.connection(&id)?;
    match state.session(&conn).await? {
        Session::Sqlite(file) => sqlite::schema_names(&file, &db).await,
        Session::Postgres(pg) => postgres::schema_names(&pg, &db).await,
        session => schema_names::mysql(session.mysql()?, &db).await,
    }
}
