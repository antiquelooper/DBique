//! Redis tool commands behind the context menus. Thin: validate, then
//! call `db::redis::tools`.

use ::redis::aio::ConnectionManager;
use serde::Deserialize;
use tauri::{State, WebviewWindow};

use super::{pick_path, required};
use crate::AppState;
use crate::db::protect;
use crate::db::redis::tools::streams::{StreamPoll, StreamStart};
use crate::db::redis::tools::transfer::{ExportReport, ImportReport};
use crate::db::redis::tools::{
    self as redis_tools, BulkReport, ClientsPage, InfoSection, KeyCount, KeyScript, KeyStats,
    MemoryReport, PubsubChannels, SlowlogPage,
};
use crate::db::redis::{CommandInfo, command_info};
use crate::error::Result;
use crate::secrets::Secrets;

const JSON_LINES: (&str, &[&str]) = ("JSON lines", &["jsonl", "json"]);

/// The connection's shared handle, connecting first if needed.
async fn manager(state: &State<'_, AppState>, id: &str) -> Result<ConnectionManager> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.redis()?.clone())
}

#[tauri::command]
pub async fn redis_info(state: State<'_, AppState>, id: String) -> Result<Vec<InfoSection>> {
    redis_tools::info(&manager(&state, &id).await?).await
}

#[tauri::command]
pub async fn redis_slowlog(state: State<'_, AppState>, id: String) -> Result<SlowlogPage> {
    redis_tools::slowlog(&manager(&state, &id).await?).await
}

#[tauri::command]
pub async fn redis_slowlog_reset(state: State<'_, AppState>, id: String) -> Result<()> {
    state.writable(&id)?;
    redis_tools::slowlog_reset(&manager(&state, &id).await?).await
}

#[tauri::command]
pub async fn redis_clients(state: State<'_, AppState>, id: String) -> Result<ClientsPage> {
    redis_tools::clients(&manager(&state, &id).await?).await
}

/// Returns how many connections were closed. The frontend confirms first.
#[tauri::command]
pub async fn redis_client_kill(
    state: State<'_, AppState>,
    id: String,
    client_id: u64,
) -> Result<u64> {
    state.writable(&id)?;
    redis_tools::kill_client(&manager(&state, &id).await?, client_id).await
}

#[tauri::command]
pub async fn redis_pubsub_channels(
    state: State<'_, AppState>,
    id: String,
    pattern: Option<String>,
) -> Result<PubsubChannels> {
    redis_tools::pubsub_channels(&manager(&state, &id).await?, pattern.as_deref()).await
}

/// Returns how many subscribers received the message.
#[tauri::command]
pub async fn redis_publish(
    state: State<'_, AppState>,
    id: String,
    channel: String,
    message: String,
) -> Result<u64> {
    // PUBLISH counts as a write, as it does when typed in the CLI.
    state.writable(&id)?;
    required(&channel, "Channel")?;
    redis_tools::publish(&manager(&state, &id).await?, &channel, &message).await
}

/// Starts MONITOR on its own connection (30 s or 5000 lines); read it with `redis_stream_poll`.
#[tauri::command]
pub async fn redis_monitor_start(state: State<'_, AppState>, id: String) -> Result<StreamStart> {
    let conn = state.connection(&id)?;
    protect::monitor_allowed(&conn)?;
    let password = state.secrets.get(&Secrets::conn_account(&conn.id))?;
    redis_tools::streams::start_monitor(&state.endpoint(&conn).await?, password.as_deref()).await
}

/// Subscribes to channels and patterns on its own connection; read with `redis_stream_poll`.
#[tauri::command]
pub async fn redis_subscribe_start(
    state: State<'_, AppState>,
    id: String,
    channels: Vec<String>,
    patterns: Vec<String>,
) -> Result<StreamStart> {
    let conn = state.connection(&id)?;
    let password = state.secrets.get(&Secrets::conn_account(&conn.id))?;
    redis_tools::streams::start_subscribe(
        &state.endpoint(&conn).await?,
        password.as_deref(),
        &channels,
        &patterns,
    )
    .await
}

/// Lines after `since`; reading keeps the stream alive. `notFound` once it was stopped.
#[tauri::command]
pub async fn redis_stream_poll(stream: String, since: u64) -> Result<StreamPoll> {
    redis_tools::streams::poll_stream(&stream, since)
}

#[tauri::command]
pub async fn redis_stream_stop(stream: String) -> Result<()> {
    redis_tools::streams::stop_stream(&stream).await;
    Ok(())
}

#[tauri::command]
pub async fn redis_db_size(state: State<'_, AppState>, id: String, db: String) -> Result<u64> {
    redis_tools::db_size(&manager(&state, &id).await?, &db).await
}

/// Empties one database. The frontend asks for the typed `db<N>` name first.
#[tauri::command]
pub async fn redis_flush_db(state: State<'_, AppState>, id: String, db: String) -> Result<()> {
    state.writable(&id)?;
    redis_tools::flush_db(&manager(&state, &id).await?, &db).await
}

/// Exports the keys under `prefix` (all when blank) to a file the user picks.
/// `None` if they cancel.
#[tauri::command]
pub async fn redis_export(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    db: String,
    prefix: Option<String>,
    title: String,
) -> Result<Option<ExportReport>> {
    let manager = manager(&state, &id).await?;
    let prefix = prefix.unwrap_or_default();
    let name = redis_tools::transfer::export_file_name(&db, &prefix);
    let Some(path) = pick_path(&window, &title, JSON_LINES, Some(name)).await? else {
        return Ok(None);
    };
    redis_tools::transfer::export_keys(&manager, &db, &prefix, &path)
        .await
        .map(Some)
}

/// Imports a file `redis_export` wrote. The frontend asks which mode first. `None` if the
/// user cancels the file dialog.
#[tauri::command]
pub async fn redis_import(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    db: String,
    overwrite: bool,
    title: String,
) -> Result<Option<ImportReport>> {
    state.writable(&id)?;
    let manager = manager(&state, &id).await?;
    let Some(path) = pick_path(&window, &title, JSON_LINES, None).await? else {
        return Ok(None);
    };
    redis_tools::transfer::import_keys(&manager, &db, &path, overwrite)
        .await
        .map(Some)
}

#[tauri::command]
pub async fn redis_count_keys(
    state: State<'_, AppState>,
    id: String,
    db: String,
    prefix: String,
) -> Result<KeyCount> {
    redis_tools::count_keys(&manager(&state, &id).await?, &db, &prefix).await
}

/// `UNLINK`s every key under `prefix`. The frontend previews and asks for the typed pattern.
#[tauri::command]
pub async fn redis_delete_keys(
    state: State<'_, AppState>,
    id: String,
    db: String,
    prefix: String,
) -> Result<BulkReport> {
    state.writable(&id)?;
    required(&prefix, "Key prefix")?;
    redis_tools::delete_keys(&manager(&state, &id).await?, &db, &prefix).await
}

/// `EXPIRE`s every key under `prefix` to `ttl_secs`, or `PERSIST`s them when it is `None`.
#[tauri::command]
pub async fn redis_expire_keys(
    state: State<'_, AppState>,
    id: String,
    db: String,
    prefix: String,
    ttl_secs: Option<i64>,
) -> Result<BulkReport> {
    state.writable(&id)?;
    required(&prefix, "Key prefix")?;
    redis_tools::expire_keys(&manager(&state, &id).await?, &db, &prefix, ttl_secs).await
}

#[tauri::command]
pub async fn redis_memory_keys(
    state: State<'_, AppState>,
    id: String,
    db: String,
    prefix: String,
) -> Result<MemoryReport> {
    redis_tools::memory_keys(&manager(&state, &id).await?, &db, &prefix).await
}

/// `RENAMENX`, or `RENAME` with `overwrite`.
#[tauri::command]
pub async fn redis_key_rename(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    to: String,
    overwrite: bool,
) -> Result<()> {
    state.writable(&id)?;
    redis_tools::rename_key(&manager(&state, &id).await?, &db, &key, &to, overwrite).await
}

/// `COPY key to DB to_db [REPLACE]`.
#[tauri::command]
pub async fn redis_key_copy(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    to_db: String,
    to: String,
    replace: bool,
) -> Result<()> {
    state.writable(&id)?;
    redis_tools::copy_key(
        &manager(&state, &id).await?,
        &db,
        &key,
        &to_db,
        &to,
        replace,
    )
    .await
}

#[tauri::command]
pub async fn redis_key_move(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    to_db: String,
) -> Result<()> {
    state.writable(&id)?;
    redis_tools::move_key(&manager(&state, &id).await?, &db, &key, &to_db).await
}

#[tauri::command]
pub async fn redis_key_stats(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
) -> Result<KeyStats> {
    redis_tools::key_stats(&manager(&state, &id).await?, &db, &key).await
}

/// Commands that recreate the key; nothing is written.
#[tauri::command]
pub async fn redis_key_script(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
) -> Result<KeyScript> {
    redis_tools::key_script(&manager(&state, &id).await?, &db, &key).await
}

/// Where `redis_key_copy_to` puts the copy.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyTarget {
    /// May be the source connection itself (another database of the same server).
    pub conn_id: String,
    pub db: String,
    /// The new key name.
    pub name: String,
    pub replace: bool,
}

/// DUMP on this connection (which may be read-only: it is only read), RESTORE on the target,
/// keeping the TTL.
#[tauri::command]
pub async fn redis_key_copy_to(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    target: CopyTarget,
) -> Result<()> {
    state.writable(&target.conn_id)?;
    required(&target.name, "New key name")?;
    let source = manager(&state, &id).await?;
    let dest = manager(&state, &target.conn_id).await?;
    redis_tools::copy_to(
        &source,
        &db,
        &key,
        &dest,
        &target.db,
        &target.name,
        target.replace,
    )
    .await
}

/// What a command line does to keys and the database (`SELECT`), read from its tokens; the
/// server is not asked.
#[tauri::command]
pub fn redis_command_info(query: String) -> Result<CommandInfo> {
    command_info(&query)
}
