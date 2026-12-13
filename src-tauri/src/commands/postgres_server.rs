//! PostgreSQL server commands. Thin: validate, then call `db::postgres::tools::server`.

use tauri::State;

use super::{pg, required};
use crate::AppState;
use crate::db::postgres::tools::server::{self, Activity, DatabaseSizes, NotifyPoll, ServerInfo};
use crate::db::redis::tools::streams::StreamStart;
use crate::error::Result;

#[tauri::command]
pub async fn postgres_server_info(state: State<'_, AppState>, id: String) -> Result<ServerInfo> {
    server::server_info(&pg(&state, &id).await?).await
}

/// Every database with its size; separate from `postgres_server_info` because measuring reads disk.
#[tauri::command]
pub async fn postgres_database_sizes(
    state: State<'_, AppState>,
    id: String,
) -> Result<DatabaseSizes> {
    server::database_sizes(&pg(&state, &id).await?).await
}

#[tauri::command]
pub async fn postgres_activity(state: State<'_, AppState>, id: String) -> Result<Activity> {
    server::activity(&pg(&state, &id).await?).await
}

/// `pg_cancel_backend`, or with `terminate` `pg_terminate_backend`. The frontend confirms first.
#[tauri::command]
pub async fn postgres_kill(
    state: State<'_, AppState>,
    id: String,
    pid: i32,
    terminate: bool,
) -> Result<()> {
    state.writable(&id)?;
    server::kill(&pg(&state, &id).await?, pid, terminate).await
}

/// `LISTEN` on its own connection to `database`; read it with `postgres_listen_poll`.
#[tauri::command]
pub async fn postgres_listen_start(
    state: State<'_, AppState>,
    id: String,
    database: Option<String>,
    channels: Vec<String>,
) -> Result<StreamStart> {
    server::listen_start(&pg(&state, &id).await?, &id, database.as_deref(), &channels).await
}

/// Notifications after `since`; reading keeps the listener alive. `notFound` once it was stopped.
#[tauri::command]
pub async fn postgres_listen_poll(stream: String, since: u64) -> Result<NotifyPoll> {
    server::listen_poll(&stream, since)
}

#[tauri::command]
pub async fn postgres_listen_stop(stream: String) {
    server::listen_stop(&stream).await;
}

/// `NOTIFY`. The frontend asks first on a production connection.
#[tauri::command]
pub async fn postgres_notify(
    state: State<'_, AppState>,
    id: String,
    database: Option<String>,
    channel: String,
    payload: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&channel, "Channel")?;
    server::notify(
        &pg(&state, &id).await?,
        database.as_deref(),
        &channel,
        &payload,
    )
    .await
}
