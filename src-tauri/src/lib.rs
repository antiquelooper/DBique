pub mod ai;
pub mod bundle_crypto;
mod commands;
pub mod db;
pub mod error;
mod fonts;
pub mod history;
pub mod mcp;
pub mod secrets;
pub mod ssh;
pub mod store;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::Serialize;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::db::Session;
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use crate::store::{Connection, Store};

/// An open session and the SSH tunnel it runs through; they live and die together.
struct Open {
    session: Session,
    tunnel: Option<ssh::Tunnel>,
    /// Tells this session from a later one for the same connection: a ping that started on
    /// this one must not drop its replacement.
    seq: u64,
}

impl Open {
    /// A tunnel whose SSH session died cannot carry anything any more.
    fn usable(&self) -> bool {
        !self.tunnel.as_ref().is_some_and(ssh::Tunnel::is_closed)
    }
}

/// The session cache and what the tree shows of it: a connection is connected
/// (green), failed (red: the last contact with its server failed), or neither.
#[derive(Default)]
struct Sessions {
    open: HashMap<String, Open>,
    failed: HashSet<String>,
    next_seq: u64,
    /// Per connection id, how often it was closed, edited or deleted. A connect that runs without
    /// the cache lock cannot see that in `open` (there was nothing for `close` to remove), so it
    /// compares this before and after.
    epochs: HashMap<String, u64>,
}

/// The `sessions` event and `open_sessions`: connection ids by state.
#[derive(Clone, Serialize)]
pub(crate) struct SessionStatus {
    connected: Vec<String>,
    failed: Vec<String>,
}

impl Sessions {
    fn status(&self) -> SessionStatus {
        SessionStatus {
            connected: self
                .open
                .iter()
                .filter(|(_, open)| open.usable())
                .map(|(id, _)| id.clone())
                .collect(),
            failed: self.failed.iter().cloned().collect(),
        }
    }

    fn epoch(&self, id: &str) -> u64 {
        self.epochs.get(id).copied().unwrap_or(0)
    }

    /// Forgets the cached session and failed mark of `id` and ends every connect still running
    /// for it. Whether the tree's marks changed.
    fn close(&mut self, id: &str) -> bool {
        *self.epochs.entry(id.to_string()).or_default() += 1;
        let open = self.open.remove(id);
        // What MySQL, PostgreSQL and SQLite tabs keep rolls back and closes now, not when the
        // last clone of the session (a run still going holds one) is gone.
        match open.as_ref().map(|open| &open.session) {
            Some(Session::MySql(db)) => db.close(),
            Some(Session::Postgres(db)) => db.close(),
            Some(Session::Sqlite(db)) => db.close(),
            _ => {}
        }
        self.failed.remove(id) || open.is_some()
    }

    /// A connect of `id` that began at `epoch` failed: marks it failed, unless the connection was
    /// closed meanwhile or a session is open again. Whether the tree's marks changed.
    fn connect_failed(&mut self, id: &str, epoch: u64) -> bool {
        self.epoch(id) == epoch
            && !self.open.get(id).is_some_and(Open::usable)
            && self.failed.insert(id.to_string())
    }

    /// Where a dedicated connection to `conn` goes, given what is open now: the server itself,
    /// or the local end of its SSH tunnel.
    fn endpoint(&self, conn: &Connection) -> Result<Connection> {
        let tunnel = self
            .open
            .get(&conn.id)
            .and_then(|open| open.tunnel.as_ref());
        match (tunnel, &conn.ssh) {
            (Some(tunnel), _) => Ok(tunnel.routed(conn)),
            (None, None) => Ok(conn.clone()),
            // Closed or dropped since the caller opened it: going direct would bypass the tunnel.
            (None, Some(_)) => Err(AppError::Connection(
                "The SSH tunnel closed; try again".into(),
            )),
        }
    }
}

/// How often open sessions are pinged, so a server that went away turns its row red without
/// anyone using it. Longer than `CONNECT_TIMEOUT`, which `check_session` holds one ping to, so
/// pings never pile up.
const PING_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Shared state behind every command.
pub(crate) struct AppState {
    store: Mutex<Store>,
    secrets: Secrets,
    /// Open sessions by connection id; opened on first use. Every change is announced to the
    /// frontend as a `sessions` event (`SessionStatus`), so the tree can mark the rows.
    sessions: tokio::sync::Mutex<Sessions>,
    app: AppHandle,
    /// Editor executions in flight, for `cancel_query`.
    runs: db::mysql::exec::Runs,
    /// MongoDB editor executions in flight, for `cancel_query`.
    mongo_runs: db::mongo::exec::Runs,
    /// Local ACP agent process for `Provider::Acp`; started on first use.
    agent: ai::acp::Agent,
    /// AI chat per connection id, in memory only.
    chats: tokio::sync::Mutex<HashMap<String, ai::Chat>>,
    /// AI answers in progress, for `ai_cancel`.
    ai_turns: ai::Turns,
    /// Where `Store` lives; DBique's MCP server process loads it from here too.
    config_dir: PathBuf,
}

impl AppState {
    fn store(&self) -> Result<MutexGuard<'_, Store>> {
        self.store
            .lock()
            .map_err(|_| AppError::Internal("Connection store is unavailable".into()))
    }

    fn connection(&self, id: &str) -> Result<Connection> {
        self.store()?.connection(id).cloned()
    }

    /// Refuses a command that changes data when the connection is read-only. Every
    /// command that writes calls this first; reads must not.
    fn writable(&self, id: &str) -> Result<()> {
        let conn = self.connection(id)?;
        if conn.read_only {
            return Err(db::protect::refused(&conn));
        }
        Ok(())
    }

    /// Cached session for `conn`, connecting with the stored password (through the SSH tunnel,
    /// if it has one) when none is open. A failed connect marks the connection failed.
    async fn session(&self, conn: &Connection) -> Result<Session> {
        let epoch = {
            let mut sessions = self.sessions.lock().await;
            match sessions.open.get(&conn.id) {
                Some(open) if open.usable() => return Ok(open.session.clone()),
                // A dead tunnel: the server is out of reach, whether or not reconnecting works.
                Some(_) => {
                    sessions.open.remove(&conn.id);
                    sessions.failed.insert(conn.id.clone());
                    self.announce(&sessions);
                }
                None => {}
            }
            sessions.epoch(&conn.id)
        };
        // Connect without holding the cache lock so other connections stay usable meanwhile.
        let password = self.secrets.get(&Secrets::conn_account(&conn.id))?;
        let ssh_secret = self.secrets.get(&Secrets::ssh_account(&conn.id))?;
        let connected =
            Session::connect_tunneled(conn, password.as_deref(), ssh_secret.as_deref()).await;
        let mut sessions = self.sessions.lock().await;
        let (session, tunnel) = match connected {
            Ok(pair) => pair,
            Err(e) => {
                if sessions.connect_failed(&conn.id, epoch) {
                    self.announce(&sessions);
                }
                return Err(e);
            }
        };
        // A call that connected meanwhile wins; ours goes away with its tunnel.
        if let Some(open) = sessions.open.get(&conn.id)
            && open.usable()
        {
            return Ok(open.session.clone());
        }
        // Closed, edited or deleted while connecting: ours belongs to the old settings.
        if sessions.epoch(&conn.id) != epoch {
            return Err(AppError::Connection(
                "The connection changed while connecting; try again".into(),
            ));
        }
        sessions.next_seq += 1;
        let seq = sessions.next_seq;
        sessions.open.insert(
            conn.id.clone(),
            Open {
                session: session.clone(),
                tunnel,
                seq,
            },
        );
        sessions.failed.remove(&conn.id);
        self.announce(&sessions);
        Ok(session)
    }

    /// The cached session of `id`, if one is open: never connects.
    async fn open_session(&self, id: &str) -> Option<Session> {
        let sessions = self.sessions.lock().await;
        let open = sessions.open.get(id)?;
        open.usable().then(|| open.session.clone())
    }

    fn announce(&self, sessions: &Sessions) {
        // Only the tree's marks depend on it; a failed emit (window closing) loses nothing.
        let _ = self.app.emit("sessions", sessions.status());
    }

    /// Where a dedicated connection (MONITOR, SUBSCRIBE) connects: the server itself, or the
    /// local end of the connection's SSH tunnel.
    async fn endpoint(&self, conn: &Connection) -> Result<Connection> {
        self.session(conn).await?;
        self.sessions.lock().await.endpoint(conn)
    }

    /// Drops the cached handle and the tunnel, and any failed mark: the connection was closed,
    /// edited or deleted on purpose. In-flight calls keep their clone until they finish; a
    /// connect still running is discarded when it ends.
    async fn drop_session(&self, id: &str) {
        let mut sessions = self.sessions.lock().await;
        if sessions.close(id) {
            self.announce(&sessions);
        }
    }

    /// Pings `id`'s cached session; when the server no longer answers within `CONNECT_TIMEOUT`,
    /// drops it and marks the connection failed. Runs after a failed call and every
    /// `PING_EVERY`. No session, no-op.
    async fn check_session(&self, id: &str) {
        let open = self
            .sessions
            .lock()
            .await
            .open
            .get(id)
            .map(|open| (open.session.clone(), open.seq, open.usable()));
        let Some((session, seq, usable)) = open else {
            return;
        };
        // The drivers bound only connecting; a route that swallows packets would otherwise keep
        // the ping, and the row's green dot, waiting.
        if usable
            && tokio::time::timeout(db::CONNECT_TIMEOUT, session.ping())
                .await
                .is_ok_and(|ping| ping.is_ok())
        {
            return;
        }
        let mut sessions = self.sessions.lock().await;
        // Reconnected or closed while the ping waited: that newer state stands.
        if sessions.open.get(id).is_none_or(|open| open.seq != seq) {
            return;
        }
        sessions.open.remove(id);
        sessions.failed.insert(id.to_string());
        self.announce(&sessions);
    }
}

/// Pings every open session each `PING_EVERY`, each on its own task so a slow server holds up
/// no other.
async fn ping_sessions(app: AppHandle) {
    let mut every = tokio::time::interval(PING_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let ids: Vec<String> = {
            let state = app.state::<AppState>();
            let sessions = state.sessions.lock().await;
            sessions.open.keys().cloned().collect()
        };
        for id in ids {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                app.state::<AppState>().check_session(&id).await;
            });
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // One app per user: every instance rewrites connections.json whole, so a second one would
        // silently undo the first one's saves. Starting it again shows the running window instead.
        // It has to be the first plugin.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        // Rust-side native dialogs only; no capability lets the frontend call the plugin.
        .plugin(tauri_plugin_dialog::init())
        // Rust-side only as well: the commands below check and install, nothing else can.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let store = match Store::load(config_dir.clone()) {
                Ok(store) => store,
                Err(e) => {
                    // A release build has no console and a failing `setup` only panics, so nothing
                    // would say why DBique does not open. The dialog is not blocking: it needs
                    // this thread, the main one, to run its event loop.
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(format!(
                            "DBique cannot read its saved connections or settings.\n\n{e}"
                        ))
                        .title("DBique")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            // The window is built here rather than in tauri.conf.json so that its WebView starts
            // with the OS theme's background (App.css's --bg). Set later, WebView2's default white
            // shows until the page paints, a flash in dark mode. A theme forced
            // opposite to the OS in Settings still shows the OS color for that moment.
            let dark = os_prefers_dark();
            let background = if dark {
                Color(0x19, 0x19, 0x19, 0xff)
            } else {
                Color(0xff, 0xff, 0xff, 0xff)
            };
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("DBique")
                .inner_size(1280.0, 800.0)
                .min_inner_size(800.0, 500.0)
                .background_color(background);
            // The app's first row is the title bar: it draws the window buttons on Windows and
            // Linux, and leaves room for macOS's traffic lights.
            #[cfg(not(target_os = "macos"))]
            let window = window.decorations(false);
            #[cfg(target_os = "macos")]
            let window = window
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                // The buttons' top sits `y` below the window's top: centered in the 38px first row.
                .traffic_light_position(tauri::LogicalPosition::new(14.0, 12.0));
            // WebKitGTK's prefers-color-scheme follows GTK's dark preference, which tao sets from
            // the settings portal. Without one (WSL) the page would paint light over the dark
            // background; with one, tao still applies the portal's later changes over this.
            #[cfg(all(unix, not(target_os = "macos")))]
            let window = window.theme(dark.then_some(tauri::Theme::Dark));
            window.build()?;
            app.manage(AppState {
                store: Mutex::new(store),
                secrets: Secrets::new(secrets::SERVICE),
                sessions: Default::default(),
                app: app.handle().clone(),
                runs: Default::default(),
                mongo_runs: Default::default(),
                agent: ai::acp::Agent::new(app.path().app_cache_dir()?.join("acp-workspace")),
                chats: Default::default(),
                ai_turns: Default::default(),
                config_dir,
            });
            app.manage(commands::update::Updates::default());
            tauri::async_runtime::spawn(ping_sessions(app.handle().clone()));
            #[cfg(not(debug_assertions))]
            tauri::async_runtime::spawn(commands::update::watch(app.handle().clone()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_tree,
            commands::list_fonts,
            commands::save_folder,
            commands::delete_folder,
            commands::move_folder,
            commands::save_connection,
            commands::move_connection,
            commands::delete_connection,
            commands::test_connection,
            commands::duplicate_connection,
            commands::connect_session,
            commands::close_session,
            commands::open_sessions,
            commands::check_session,
            commands::list_objects,
            // Query history and completion names
            commands::editor::history_record,
            commands::editor::history_list,
            commands::editor::history_count,
            commands::editor::history_clear,
            commands::editor::history_enabled,
            commands::editor::history_set_enabled,
            commands::editor::schema_names,
            // Connection features: SSH tunnel, import/export, write protection
            commands::connection_secrets,
            commands::pick_ssh_key,
            commands::pick_tls_ca,
            commands::ssh_host_key,
            commands::export_connections,
            commands::import_connections_pick,
            commands::import_connections,
            commands::classify_write,
            commands::classify_writes,
            commands::execute_script,
            commands::cancel_query,
            commands::mysql_count_result,
            commands::postgres_count_result,
            commands::sqlite_count_result,
            commands::pick_sqlite_file,
            // SQLite database tools
            commands::sqlite_database::sqlite_database_info,
            commands::sqlite_database::sqlite_integrity_check,
            commands::sqlite_database::sqlite_vacuum,
            commands::sqlite_database::sqlite_optimize,
            commands::sqlite_database::sqlite_backup,
            // SQLite dump and restore
            commands::sqlite_dump::sqlite_dump,
            commands::sqlite_dump::sqlite_dump_tables,
            commands::sqlite_dump::sqlite_restore_pick,
            commands::sqlite_dump::sqlite_restore_run,
            // SQLite transfer
            commands::sqlite_transfer::sqlite_export_table,
            commands::sqlite_transfer::sqlite_export_query,
            commands::sqlite_transfer::sqlite_import_pick,
            commands::sqlite_transfer::sqlite_import_run,
            // SQLite table tools
            commands::sqlite_table::sqlite_table_details,
            commands::sqlite_table::sqlite_generate,
            commands::sqlite_table::sqlite_count_rows,
            commands::sqlite_table::sqlite_empty_table,
            commands::sqlite_table::sqlite_drop_table,
            commands::sqlite_table::sqlite_rename_table,
            commands::sqlite_table::sqlite_table_def,
            commands::sqlite_table::sqlite_alter_preview,
            commands::sqlite_table::sqlite_alter_apply,
            commands::sqlite_table::sqlite_create_table_preview,
            commands::sqlite_table::sqlite_create_table,
            // SQLite schema compare and sync
            commands::sqlite_sync::sqlite_schema_ddl,
            commands::sqlite_sync::sqlite_schema_model,
            commands::sqlite_sync::sqlite_sync_plan,
            commands::sqlite_sync::sqlite_sync_sql,
            commands::sqlite_sync::sqlite_sync_apply,
            // SQLite result tools
            commands::sqlite_edit::sqlite_table_keys,
            commands::sqlite_edit::sqlite_row_sql,
            commands::sqlite_edit::sqlite_where_sql,
            commands::sqlite_edit::sqlite_edit_info,
            commands::sqlite_edit::sqlite_edit_preview,
            commands::sqlite_edit::sqlite_apply_edits,
            // PostgreSQL table tools
            commands::postgres_table::postgres_table_details,
            commands::postgres_table::postgres_generate,
            commands::postgres_table::postgres_count_rows,
            commands::postgres_table::postgres_truncate_table,
            commands::postgres_table::postgres_drop_table,
            commands::postgres_table::postgres_rename_table,
            commands::postgres_table::postgres_refresh_matview,
            // PostgreSQL server tools
            commands::postgres_server::postgres_server_info,
            commands::postgres_server::postgres_database_sizes,
            commands::postgres_server::postgres_activity,
            commands::postgres_server::postgres_kill,
            commands::postgres_server::postgres_listen_start,
            commands::postgres_server::postgres_listen_poll,
            commands::postgres_server::postgres_listen_stop,
            commands::postgres_server::postgres_notify,
            // PostgreSQL roles and extensions
            commands::postgres_roles::postgres_roles,
            commands::postgres_roles::postgres_role_privileges,
            commands::postgres_roles::postgres_create_role_preview,
            commands::postgres_roles::postgres_create_role,
            commands::postgres_roles::postgres_drop_role,
            commands::postgres_roles::postgres_extensions,
            commands::postgres_roles::postgres_create_extension,
            commands::postgres_roles::postgres_drop_extension,
            // PostgreSQL transfer
            commands::postgres_transfer::postgres_export_table,
            commands::postgres_transfer::postgres_export_query,
            commands::postgres_transfer::postgres_import_pick,
            commands::postgres_transfer::postgres_import_run,
            // PostgreSQL result tools
            commands::postgres_edit::postgres_table_keys,
            commands::postgres_edit::postgres_row_sql,
            commands::postgres_edit::postgres_where_sql,
            commands::postgres_edit::postgres_edit_info,
            commands::postgres_edit::postgres_edit_preview,
            commands::postgres_edit::postgres_apply_edits,
            // PostgreSQL session
            commands::postgres_session::postgres_run_script,
            commands::postgres_session::postgres_end_session,
            commands::postgres_session::postgres_finish_session,
            // MySQL session
            commands::mysql_session::mysql_run_script,
            commands::mysql_session::mysql_end_session,
            commands::mysql_session::mysql_finish_session,
            // SQLite session
            commands::sqlite_session::sqlite_run_script,
            commands::sqlite_session::sqlite_end_session,
            commands::sqlite_session::sqlite_finish_session,
            // PostgreSQL schema sync
            commands::postgres_sync::postgres_schema_ddl,
            commands::postgres_sync::postgres_schema_model,
            commands::postgres_sync::postgres_sync_plan,
            commands::postgres_sync::postgres_sync_sql,
            commands::postgres_sync::postgres_sync_apply,
            // PostgreSQL dump and restore
            commands::postgres_dump::postgres_dump_plan,
            commands::postgres_dump::postgres_dump,
            commands::postgres_dump::postgres_restore_pick,
            commands::postgres_dump::postgres_restore_run,
            // MySQL tools
            commands::mysql_dump_plan,
            commands::mysql_dump,
            commands::mysql_restore_pick,
            commands::mysql_restore_run,
            commands::mysql_schema_ddl,
            commands::mysql_tools::mysql_server_info,
            commands::mysql_tools::mysql_processlist,
            commands::mysql_tools::mysql_kill,
            commands::mysql_tools::mysql_users,
            commands::mysql_tools::mysql_grants,
            commands::mysql_tools::mysql_create_user,
            commands::mysql_tools::mysql_create_user_preview,
            commands::mysql_tools::mysql_charsets,
            commands::mysql_tools::mysql_create_database,
            commands::mysql_tools::mysql_database_info,
            commands::mysql_tools::mysql_drop_database,
            commands::mysql_tools::mysql_create_table_preview,
            commands::mysql_tools::mysql_create_table,
            commands::mysql_tools::mysql_generate,
            commands::mysql_tools::mariadb_create_sequence,
            commands::mysql_tools::mariadb_restart_sequence,
            commands::mysql_tools::mariadb_history_sql,
            commands::mysql_tools::mysql_table_details,
            commands::mysql_tools::mysql_table_def,
            commands::mysql_tools::mysql_alter_preview,
            commands::mysql_tools::mysql_alter_apply,
            commands::mysql_tools::mysql_schema_defs,
            commands::mysql_tools::mysql_sync_plan,
            commands::mysql_tools::mysql_sync_sql,
            commands::mysql_tools::mysql_sync_apply,
            commands::mysql_tools::mysql_table_keys,
            commands::mysql_tools::mysql_count_rows,
            commands::mysql_tools::mysql_truncate_table,
            commands::mysql_tools::mysql_drop_table,
            commands::mysql_tools::mysql_rename_table,
            commands::mysql_tools::mysql_export_table,
            commands::mysql_tools::mysql_export_query,
            commands::mysql_tools::mysql_import_pick,
            commands::mysql_tools::mysql_import_run,
            commands::mysql_tools::mysql_row_sql,
            commands::mysql_tools::mysql_where_sql,
            commands::mysql_tools::mysql_edit_preview,
            commands::mysql_tools::mysql_apply_edits,
            // MongoDB tools
            commands::mongo_tools::mongo_server_status,
            commands::mongo_tools::mongo_host_info,
            commands::mongo_tools::mongo_current_op,
            commands::mongo_tools::mongo_kill_op,
            commands::mongo_tools::mongo_users,
            commands::mongo_tools::mongo_roles,
            commands::mongo_tools::mongo_create_user_preview,
            commands::mongo_tools::mongo_create_user,
            commands::mongo_tools::mongo_create_database,
            commands::mongo_tools::mongo_create_collection,
            commands::mongo_tools::mongo_db_stats,
            commands::mongo_tools::mongo_drop_database,
            commands::mongo_tools::mongo_drop_collection,
            commands::mongo_tools::mongo_empty_collection,
            commands::mongo_tools::mongo_rename_collection,
            commands::mongo_tools::mongo_duplicate_collection,
            commands::mongo_tools::mongo_collection_stats,
            commands::mongo_tools::mongo_list_indexes,
            commands::mongo_tools::mongo_create_index,
            commands::mongo_tools::mongo_drop_index,
            commands::mongo_tools::mongo_schema_analysis,
            commands::mongo_tools::mongo_get_validation,
            commands::mongo_tools::mongo_set_validation,
            commands::mongo_tools::mongo_export_collection,
            commands::mongo_tools::mongo_export_database,
            commands::mongo_tools::mongo_export_query,
            commands::mongo_tools::mongo_import,
            commands::mongo_tools::mongo_apply_edits,
            commands::mongo_tools::mongo_parse_document,
            //
            // Redis keys and tools
            commands::redis_list_keys,
            commands::redis_key_info,
            commands::redis_key_page,
            commands::redis_key_edit,
            commands::redis_key_create,
            commands::redis_tools::redis_info,
            commands::redis_tools::redis_slowlog,
            commands::redis_tools::redis_slowlog_reset,
            commands::redis_tools::redis_clients,
            commands::redis_tools::redis_client_kill,
            commands::redis_tools::redis_pubsub_channels,
            commands::redis_tools::redis_publish,
            commands::redis_tools::redis_monitor_start,
            commands::redis_tools::redis_subscribe_start,
            commands::redis_tools::redis_stream_poll,
            commands::redis_tools::redis_stream_stop,
            commands::redis_tools::redis_db_size,
            commands::redis_tools::redis_flush_db,
            commands::redis_tools::redis_export,
            commands::redis_tools::redis_import,
            commands::redis_tools::redis_count_keys,
            commands::redis_tools::redis_delete_keys,
            commands::redis_tools::redis_expire_keys,
            commands::redis_tools::redis_memory_keys,
            commands::redis_tools::redis_key_rename,
            commands::redis_tools::redis_key_copy,
            commands::redis_tools::redis_key_move,
            commands::redis_tools::redis_key_stats,
            commands::redis_tools::redis_key_script,
            commands::redis_tools::redis_key_copy_to,
            commands::redis_tools::redis_command_info,
            commands::redis_cli::redis_cli,
            commands::redis_cli::redis_command_docs,
            commands::redis_mem::redis_mem_start,
            commands::redis_mem::redis_mem_poll,
            commands::redis_mem::redis_mem_stop,
            // AI
            commands::get_ai_settings,
            commands::save_ai_settings,
            commands::ai_chat,
            commands::ai_cancel,
            commands::ai_reset,
            commands::ai_agent_info,
            commands::ai_models,
            commands::ai_set_model,
            commands::ai_set_send_results,
            commands::ai_run,
            commands::ai_test,
            // Auto-update
            commands::update::update_status,
            commands::update::update_check,
            commands::update::update_download,
            commands::update::update_install,
            // Settings > About
            commands::about::app_info,
            commands::about::open_link,
            commands::about::open_data_dir,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Windows' "app mode" (Settings › Personalization › Colors): `AppsUseLightTheme` is 0 for dark.
#[cfg(windows)]
fn os_prefers_dark() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("AppsUseLightTheme"))
        .is_ok_and(|light| light == 0)
}

/// macOS: `AppleInterfaceStyle` is set (to "Dark") only in dark mode.
#[cfg(target_os = "macos")]
fn os_prefers_dark() -> bool {
    std::process::Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("Dark"))
}

/// Linux: the freedesktop color-scheme setting that GNOME and most GTK desktops follow.
#[cfg(all(unix, not(target_os = "macos")))]
fn os_prefers_dark() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("dark"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_that_outlives_a_close_cannot_mark_the_connection_failed() {
        let mut sessions = Sessions::default();
        let started = sessions.epoch("a");

        // The user edits or deletes the connection while it connects: nothing cached to remove.
        assert!(!sessions.close("a"));
        assert!(!sessions.connect_failed("a", started));
        assert!(sessions.failed.is_empty());

        // A connect that began after that one counts, once.
        let current = sessions.epoch("a");
        assert!(sessions.connect_failed("a", current));
        assert!(!sessions.connect_failed("a", current));
        assert_eq!(sessions.status().failed, ["a"]);

        // Closing clears the mark, and only for that connection.
        let other = sessions.epoch("b");
        assert!(sessions.close("a"));
        assert!(sessions.failed.is_empty());
        assert_eq!(sessions.epoch("b"), other);
    }

    #[test]
    fn a_tunneled_connection_closed_before_its_endpoint_is_read_is_refused() {
        let mut conn = Connection {
            attached: Vec::new(),
            id: "a".into(),
            name: "a".into(),
            folder_id: None,
            kind: store::Kind::Redis,
            host: "redis".into(),
            port: 6379,
            username: None,
            database: None,
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: false,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        };
        // `endpoint` opened the session, then the user disconnected before it read the tunnel.
        let mut sessions = Sessions::default();
        sessions.close("a");
        assert_eq!(sessions.endpoint(&conn).unwrap(), conn);

        conn.ssh = Some(store::Ssh {
            host: "bastion".into(),
            port: 22,
            username: "u".into(),
            auth: store::SshAuth::Password,
            key_path: None,
            verify_host_key: false,
            host_key: None,
            routed_host: None,
        });
        // Never the server's own address: that would skip the bastion.
        assert!(matches!(
            sessions.endpoint(&conn),
            Err(AppError::Connection(m)) if m.contains("SSH tunnel closed")
        ));
    }
}
