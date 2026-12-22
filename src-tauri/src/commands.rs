//! Thin IPC layer: validate input, then call `store`, `secrets`, `db`, `ai` and `fonts`.
//! Engine tools (context-menu features) live in the submodules, one per engine.

pub mod about;
pub mod editor;
pub mod mongo_tools;
pub mod mysql_session;
pub mod mysql_tools;
pub mod postgres_dump;
pub mod postgres_edit;
pub mod postgres_roles;
pub mod postgres_server;
pub mod postgres_session;
pub mod postgres_sync;
pub mod postgres_table;
pub mod postgres_transfer;
pub mod redis_cli;
pub mod redis_mem;
pub mod redis_tools;
pub mod sqlite_database;
pub mod sqlite_dump;
pub mod sqlite_edit;
pub mod sqlite_session;
pub mod sqlite_sync;
pub mod sqlite_table;
pub mod sqlite_transfer;
pub mod update;

use std::path::PathBuf;

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::AppState;
use crate::ai;
use crate::bundle_crypto;
use crate::db::mongo::exec as mongo_exec;
use crate::db::mysql::dump::restore::{self, RestoreOptions, RestorePick, RestoreReport};
use crate::db::mysql::dump::{self as mysql_dump, DumpOptions, DumpPlan, DumpReport};
use crate::db::mysql::exec::{self as mysql_exec, ScriptOptions, ScriptResult};
use crate::db::postgres::exec as postgres_exec;
use crate::db::postgres::tools::server as pg_server;
use crate::db::redis::{self, KeyEdit, KeyInfo, KeyList, KeyPage};
use crate::db::sqlite::exec as sqlite_exec;
use crate::db::{self, ObjectNode, QueryResult, Session};
use crate::error::{AppError, Result};
use crate::fonts;
use crate::history;
use crate::secrets::{AI_ACCOUNT, Secrets};
use crate::ssh;
use crate::store::{self, AiSettings, Connection, Folder, Kind, Provider, Ssh, Tree};

/// The connection's PostgreSQL session (a cheap clone), connecting on first use.
pub(crate) async fn pg(state: &State<'_, AppState>, id: &str) -> Result<db::postgres::Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.postgres()?.clone())
}

pub(crate) fn required(value: &str, what: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AppError::Invalid(format!("{what} is required")));
    }
    Ok(())
}

/// Installed font family names for the font picker.
#[tauri::command]
pub async fn list_fonts() -> Result<Vec<String>> {
    tauri::async_runtime::spawn_blocking(fonts::installed_families)
        .await
        .map_err(AppError::internal)
}

#[tauri::command]
pub async fn list_tree(state: State<'_, AppState>) -> Result<Tree> {
    Ok(state.store()?.tree().clone())
}

#[tauri::command]
pub async fn save_folder(state: State<'_, AppState>, folder: Folder) -> Result<Folder> {
    state.store()?.save_folder(folder)
}

#[tauri::command]
pub async fn delete_folder(state: State<'_, AppState>, id: String) -> Result<()> {
    state.store()?.delete_folder(&id)
}

#[tauri::command]
pub async fn save_connection(
    state: State<'_, AppState>,
    conn: Connection,
    password: Option<String>,
    ssh_secret: Option<String>,
) -> Result<Connection> {
    let is_new = conn.id.is_empty();
    let saved = state.store()?.save_connection(conn)?;
    // A database file has no login: nothing goes to the keyring for it, and what another kind
    // left there goes.
    let password = if saved.kind == Kind::Sqlite {
        Some(String::new())
    } else {
        password
    };
    // A connection without a tunnel keeps no SSH secret.
    let ssh_secret = if saved.ssh.is_some() {
        ssh_secret
    } else {
        Some(String::new())
    };
    // Both are tried; the first error is returned once the session is dropped, whose cleanup
    // a keyring failure must not skip: the store already has the new settings.
    let applied = state
        .secrets
        .apply(&Secrets::conn_account(&saved.id), password.as_deref())
        .and(
            state
                .secrets
                .apply(&Secrets::ssh_account(&saved.id), ssh_secret.as_deref()),
        );
    state.drop_session(&saved.id).await;
    end_streams(&saved.id);
    forget_chat(&state, &saved.id).await;
    if is_new && applied.is_err() {
        discard_connection(&state, &saved.id);
    }
    // A Production connection keeps no history. Last, so a file that cannot be removed does not
    // skip the steps above; the error says the history is still there.
    let purged = if saved.production {
        history::clear(&state.config_dir, &saved.id)
    } else {
        Ok(())
    };
    applied?;
    purged?;
    Ok(saved)
}

/// Moves a connection to another folder (None: the root) or place (`before`: the connection it
/// goes in front of, None: last) without dropping its session.
#[tauri::command]
pub async fn move_connection(
    state: State<'_, AppState>,
    id: String,
    folder_id: Option<String>,
    before: Option<String>,
) -> Result<()> {
    state
        .store()?
        .move_connection(&id, folder_id, before.as_deref())
}

/// Moves a folder under another one (None: the root), in front of `before` (None: last).
#[tauri::command]
pub async fn move_folder(
    state: State<'_, AppState>,
    id: String,
    parent_id: Option<String>,
    before: Option<String>,
) -> Result<()> {
    state
        .store()?
        .move_folder(&id, parent_id, before.as_deref())
}

#[tauri::command]
pub async fn delete_connection(state: State<'_, AppState>, id: String) -> Result<()> {
    state.store()?.delete_connection(&id)?;
    // The connection is gone, so a retry would only find NotFound: leave nothing behind that
    // an error on the way could skip, and report the first one.
    let deleted = state
        .secrets
        .delete(&Secrets::conn_account(&id))
        .and(state.secrets.delete(&Secrets::ssh_account(&id)));
    state.drop_session(&id).await;
    end_streams(&id);
    forget_chat(&state, &id).await;
    deleted
}

/// Saves a copy of connection `id` named `name`, with its stored password and SSH secret.
#[tauri::command]
pub async fn duplicate_connection(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<Connection> {
    let copy = state.store()?.duplicate_connection(&id, &name)?;
    let copy_secret = |account: fn(&str) -> String| {
        let secret = state.secrets.get(&account(&id))?;
        state.secrets.apply(&account(&copy.id), secret.as_deref())
    };
    let copied = copy_secret(Secrets::conn_account).and(copy_secret(Secrets::ssh_account));
    if copied.is_err() {
        discard_connection(&state, &copy.id);
    }
    copied?;
    Ok(copy)
}

/// Takes back a connection just created whose secrets did not reach the keyring, so it is not
/// left without its password and a retry does not add another copy. Best effort: the caller
/// reports the keyring error.
fn discard_connection(state: &AppState, id: &str) {
    let _ = state
        .store()
        .and_then(|mut store| store.delete_connection(id));
    let _ = state.secrets.delete(&Secrets::conn_account(id));
    let _ = state.secrets.delete(&Secrets::ssh_account(id));
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    mut conn: Connection,
    password: Option<String>,
    ssh_secret: Option<String>,
) -> Result<()> {
    store::validate_connection(&mut conn)?;
    let stored = |account: String, given: Option<String>| match given {
        Some(secret) => Ok(Some(secret)),
        None if !conn.id.is_empty() => state.secrets.get(&account),
        None => Ok(None),
    };
    let password = stored(Secrets::conn_account(&conn.id), password)?;
    let ssh_secret = stored(Secrets::ssh_account(&conn.id), ssh_secret)?;
    let (session, _tunnel) =
        Session::connect_tunneled(&conn, password.as_deref(), ssh_secret.as_deref()).await?;
    session.close().await;
    Ok(())
}

/// Opens the connection's session now instead of on first use.
#[tauri::command]
pub async fn connect_session(state: State<'_, AppState>, id: String) -> Result<()> {
    let conn = state.connection(&id)?;
    state.session(&conn).await?;
    Ok(())
}

/// Ends what a connection's panels keep running on connections of their own (Redis streams,
/// PostgreSQL listeners): none of it may outlive the session, an edit or a delete.
fn end_streams(id: &str) {
    redis::tools::streams::stop_conn_streams(id);
    pg_server::stop_conn_listeners(id);
}

/// Disconnect: drops the session and ends its Redis streams and PostgreSQL listeners. The AI chat stays; it holds no connection.
#[tauri::command]
pub async fn close_session(state: State<'_, AppState>, id: String) -> Result<()> {
    state.drop_session(&id).await;
    end_streams(&id);
    Ok(())
}

/// Connections by session state now; later changes come as the `sessions` event.
#[tauri::command]
pub async fn open_sessions(state: State<'_, AppState>) -> Result<crate::SessionStatus> {
    Ok(state.sessions.lock().await.status())
}

/// The frontend calls this after a call on `id` failed: drops the session if its server is gone.
#[tauri::command]
pub async fn check_session(state: State<'_, AppState>, id: String) -> Result<()> {
    state.check_session(&id).await;
    Ok(())
}

/// Which secrets of a connection are in the keyring, so the dialog can say "not set" (an
/// imported connection has none yet). The secrets themselves never leave the backend.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSecrets {
    password: bool,
    ssh: bool,
}

#[tauri::command]
pub async fn connection_secrets(
    state: State<'_, AppState>,
    id: String,
) -> Result<ConnectionSecrets> {
    Ok(ConnectionSecrets {
        password: state.secrets.get(&Secrets::conn_account(&id))?.is_some(),
        ssh: state.secrets.get(&Secrets::ssh_account(&id))?.is_some(),
    })
}

/// Native open dialog for an SSH private key (any file name). The path goes into the
/// connection; the key itself is read only when the tunnel opens.
#[tauri::command]
pub async fn pick_ssh_key(window: WebviewWindow, title: String) -> Result<Option<String>> {
    pick_any_file(&window, &title).await
}

/// Native open dialog for a TLS CA certificate (PEM, any file name). Only the path is stored;
/// the file is read and checked when the connection opens.
#[tauri::command]
pub async fn pick_tls_ca(window: WebviewWindow, title: String) -> Result<Option<String>> {
    pick_any_file(&window, &title).await
}

/// Open dialog without a file type filter: keys and certificates come with any extension.
async fn pick_any_file(window: &WebviewWindow, title: &str) -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .pick_file(move |path| drop(tx.send(path)));
    rx.await
        .map_err(AppError::internal)?
        .map(|path| {
            path.into_path()
                .map(|p| p.display().to_string())
                .map_err(AppError::internal)
        })
        .transpose()
}

/// The SSH server's host key fingerprint, for the "trust this key?" question. Nothing is
/// trusted or logged in; the frontend stores the answer in the connection.
#[tauri::command]
pub async fn ssh_host_key(mut ssh: Ssh) -> Result<String> {
    store::validate_ssh(&mut ssh)?;
    ssh::host_key(&ssh).await
}

const JSON_FILES: (&str, &[&str]) = ("JSON", &["json"]);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsExport {
    path: String,
    folders: usize,
    connections: usize,
}

/// Writes every folder and connection to a file the user picks. The saved DB/SSH
/// passwords go in too, encrypted with `passphrase`; plaintext secrets never reach the file.
/// `None` if they cancel the dialog.
#[tauri::command]
pub async fn export_connections(
    window: WebviewWindow,
    state: State<'_, AppState>,
    passphrase: String,
    title: String,
) -> Result<Option<ConnectionsExport>> {
    // Before the dialog, so a weak passphrase does not cost the user a picked file name.
    bundle_crypto::check_passphrase(&passphrase)?;
    let Some(path) = pick_path(
        &window,
        &title,
        JSON_FILES,
        Some("dbique-connections.json".into()),
    )
    .await?
    else {
        return Ok(None);
    };
    // A copy, so deriving the key and reading the keyring run without the store locked.
    let store = state.store()?.clone();
    let bundle = store.export_bundle(&passphrase, |c| {
        state.secrets.connection(&c.id, c.ssh.is_some())
    })?;
    store::write_bundle(&path, &bundle)?;
    Ok(Some(ConnectionsExport {
        path: path.display().to_string(),
        folders: bundle.folders.len(),
        connections: bundle.connections.len(),
    }))
}

/// First step of an import: the user picks a file, which is read and checked; nothing is
/// added. The preview carries the checked file back for `import_connections`.
#[tauri::command]
pub async fn import_connections_pick(
    window: WebviewWindow,
    state: State<'_, AppState>,
    title: String,
) -> Result<Option<store::ImportPreview>> {
    let Some(path) = pick_path(&window, &title, JSON_FILES, None).await? else {
        return Ok(None);
    };
    let bundle = store::read_bundle(&path)?;
    state.store()?.preview_import(bundle).map(Some)
}

/// Second step: adds what the preview showed. With the file's `passphrase`, the passwords saved
/// in it go to the keyring for the connections that were created; without it (or for a file
/// that has none) the imported connections have no password until the user enters it.
#[tauri::command]
pub async fn import_connections(
    state: State<'_, AppState>,
    bundle: store::ConnectionBundle,
    passphrase: Option<String>,
) -> Result<store::ImportReport> {
    store::import_connections(
        &state.store,
        bundle,
        passphrase.as_deref(),
        |items| state.secrets.restore(items),
        |items| state.secrets.discard(items),
    )
}

/// Does `query` write? Production connections ask before running one. Read off
/// the text, so it needs no connection.
#[tauri::command]
pub fn classify_write(kind: Kind, query: String) -> bool {
    db::protect::is_write(kind, &query)
}

/// `classify_write` for a whole script in one call, one answer per statement in order.
#[tauri::command]
pub fn classify_writes(kind: Kind, statements: Vec<String>) -> Vec<bool> {
    statements
        .iter()
        .map(|s| db::protect::is_write(kind, s))
        .collect()
}

#[tauri::command]
pub async fn list_objects(
    state: State<'_, AppState>,
    id: String,
    path: Vec<String>,
    filter: Option<String>,
) -> Result<Vec<ObjectNode>> {
    let conn = state.connection(&id)?;
    state
        .session(&conn)
        .await?
        .list_objects(&conn, &path, filter.as_deref())
        .await
}

/// Runs the statements the editor cut out of its text, in order (MySQL, PostgreSQL and SQLite on
/// one connection). `request_id` names the run for `cancel_query`. A statement
/// that fails is an outcome, not an error of the call.
#[tauri::command]
pub async fn execute_script(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    statements: Vec<String>,
    database: Option<String>,
    options: ScriptOptions,
) -> Result<ScriptResult> {
    required(&request_id, "Request id")?;
    if statements.is_empty() || statements.iter().any(|s| s.trim().is_empty()) {
        return Err(AppError::Invalid("Query is required".into()));
    }
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    let db = db::target_db(&conn, database.as_deref());
    match &session {
        Session::MySql(pool) => {
            mysql_exec::run_script(
                pool,
                &state.runs,
                &conn,
                &request_id,
                db,
                &statements,
                options,
            )
            .await
        }
        Session::Postgres(pg) => {
            postgres_exec::run_script(
                pg,
                &state.runs,
                &conn,
                &request_id,
                db,
                &statements,
                options,
            )
            .await
        }
        Session::Mongo(client) => {
            mongo_exec::run_script(
                client,
                &state.mongo_runs,
                &conn,
                &request_id,
                db,
                &statements,
                options,
            )
            .await
        }
        Session::Redis(_) => Err(AppError::Invalid("Redis commands run one at a time".into())),
        Session::Sqlite(file) => {
            sqlite_exec::run_script(file, &state.runs, &conn, &request_id, statements, options)
                .await
        }
    }
}

/// Stops the run `request_id` of a connection. `false` when it already finished.
#[tauri::command]
pub async fn cancel_query(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
) -> Result<bool> {
    let conn = state.connection(&id)?;
    // MySQL, MongoDB and SQLite jobs hold what they cancel through; only PostgreSQL needs the
    // current session, so the others stay stoppable after the connection was edited.
    match conn.kind {
        Kind::Mysql => mysql_exec::cancel(&state.runs, &request_id).await,
        Kind::Postgres => {
            let session = state.session(&conn).await?;
            postgres_exec::cancel(session.postgres()?, &state.runs, &request_id).await
        }
        Kind::Mongodb => mongo_exec::cancel(&state.mongo_runs, &request_id).await,
        Kind::Redis => Ok(false),
        Kind::Sqlite => Ok(sqlite_exec::cancel(&state.runs, &request_id)),
    }
}

/// How many rows one SELECT statement returns in all, for the result's `Count`. `setup`: the
/// query tab's kept session, when it has one.
#[tauri::command]
pub async fn mysql_count_result(
    state: State<'_, AppState>,
    id: String,
    query: String,
    database: Option<String>,
    setup: Option<db::postgres::session::Setup>,
) -> Result<u64> {
    required(&query, "Query")?;
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    mysql_exec::count_rows_with(
        session.mysql_db()?,
        db::target_db(&conn, database.as_deref()),
        &query,
        &setup.unwrap_or_default(),
    )
    .await
}

/// How many rows one SELECT, WITH … SELECT, VALUES or TABLE statement returns in all. `setup`:
/// the query tab's schema and kept session, when it has them.
#[tauri::command]
pub async fn postgres_count_result(
    state: State<'_, AppState>,
    id: String,
    query: String,
    database: Option<String>,
    setup: Option<db::postgres::session::Setup>,
) -> Result<u64> {
    required(&query, "Query")?;
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    postgres_exec::count_rows_with(
        session.postgres()?,
        db::target_db(&conn, database.as_deref()),
        &query,
        &setup.unwrap_or_default(),
    )
    .await
}

/// How many rows one SELECT, WITH or VALUES statement of a SQLite file returns in all. `setup`:
/// the query tab's kept session, when it has one.
#[tauri::command]
pub async fn sqlite_count_result(
    state: State<'_, AppState>,
    id: String,
    query: String,
    database: Option<String>,
    setup: Option<db::postgres::session::Setup>,
) -> Result<u64> {
    // Only `main` exists, which every statement already names by default.
    let _ = database;
    required(&query, "Query")?;
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    sqlite_exec::count_rows_with(session.sqlite()?, &query, &setup.unwrap_or_default()).await
}

const SQLITE_FILES: (&str, &[&str]) = ("SQLite database", &["db", "sqlite", "sqlite3", "db3"]);

/// The database file of a SQLite connection, from a native dialog: an existing one, or with
/// `create` a new one, which is created empty right away (an empty file is an empty database).
/// A file already at the picked place is kept as it is, never truncated, even when the dialog
/// asked to replace it. `None` if the user cancels.
#[tauri::command]
pub async fn pick_sqlite_file(
    window: WebviewWindow,
    create: bool,
    title: String,
) -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(title)
        .add_filter(SQLITE_FILES.0, SQLITE_FILES.1)
        .add_filter("All files", &["*"]);
    if create {
        dialog
            .set_file_name("database.db")
            .save_file(move |path| drop(tx.send(path)));
    } else {
        dialog.pick_file(move |path| drop(tx.send(path)));
    }
    let Some(picked) = rx.await.map_err(AppError::internal)? else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(AppError::internal)?;
    if create {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(AppError::Invalid(format!(
                    "Cannot create {}: {e}",
                    path.display()
                )));
            }
        }
    }
    Ok(Some(path.display().to_string()))
}

/// Shows a native file dialog without blocking the async runtime: save when `save_as` is a
/// file name, else open. `filter` is a name and its extensions, e.g. `("SQL", &["sql"])`.
/// `None` when the user cancels. File access stays in Rust; the frontend never gets a path API.
pub(crate) async fn pick_path(
    window: &WebviewWindow,
    title: &str,
    filter: (&str, &[&str]),
    save_as: Option<String>,
) -> Result<Option<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let dialog = window
        .dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .add_filter(filter.0, filter.1);
    match save_as {
        Some(name) => dialog
            .set_file_name(name)
            .save_file(move |path| drop(tx.send(path))),
        None => dialog.pick_file(move |path| drop(tx.send(path))),
    }
    let picked = rx.await.map_err(AppError::internal)?;
    picked
        .map(|path| path.into_path().map_err(AppError::internal))
        .transpose()
}

const SQL_FILES: (&str, &[&str]) = ("SQL", &["sql"]);

/// The tables of one MySQL database (with size estimates) and how many triggers, routines and
/// events it has, for the dump options dialog.
#[tauri::command]
pub async fn mysql_dump_plan(
    state: State<'_, AppState>,
    id: String,
    database: String,
) -> Result<DumpPlan> {
    required(&database, "Database")?;
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    mysql_dump::dump_plan(session.mysql()?, &database).await
}

/// Dumps one MySQL database to a file the user picks, as `options` say. `None` if
/// they cancel the save dialog. `request_id` names the dump for `cancel_query`.
#[tauri::command]
pub async fn mysql_dump(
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
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    let pool = session.mysql()?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = mysql_dump::dump_file_name(&database);
    let Some(path) = pick_path(&window, &title, SQL_FILES, Some(name)).await? else {
        return Ok(None);
    };
    mysql_dump::dump_with(pool, &database, &path, &options, &job)
        .await
        .map(Some)
}

/// First step of a restore: the user picks a `.sql` file, which is scanned (nothing runs) so
/// the frontend can say what it would do in `database`, the one right-clicked. `None` if they
/// cancel the file dialog.
#[tauri::command]
pub async fn mysql_restore_pick(
    window: WebviewWindow,
    database: String,
    title: String,
) -> Result<Option<RestorePick>> {
    required(&database, "Database")?;
    let Some(path) = pick_path(&window, &title, SQL_FILES, None).await? else {
        return Ok(None);
    };
    restore::pick(path, &database).await.map(Some)
}

/// Second step: runs the picked file (by `token`) in `database`, or in a new database first.
/// The frontend confirms with the scan in front of the user. `request_id` names the restore for
/// `cancel_query`.
#[tauri::command]
pub async fn mysql_restore_run(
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
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    let job = state.runs.start(&request_id);
    restore::run(session.mysql()?, &database, &token, &options, &job).await
}

/// `CREATE` statements of one database's tables and views, or of the one table or view `table`
/// names, for the schema diff.
#[tauri::command]
pub async fn mysql_schema_ddl(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: Option<String>,
) -> Result<mysql_dump::SchemaDdl> {
    required(&database, "Database")?;
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    mysql_dump::schema_ddl(session.mysql()?, &database, table.as_deref()).await
}

/// A database's keys for the tree, and whether the list stops short of the matching keys.
#[tauri::command]
pub async fn redis_list_keys(
    state: State<'_, AppState>,
    id: String,
    db: String,
    filter: Option<String>,
) -> Result<KeyList> {
    let conn = state.connection(&id)?;
    let filter = filter.as_deref().filter(|f| !f.is_empty());
    redis::list_keys(
        state.session(&conn).await?.redis()?,
        &db,
        filter,
        redis::LIST_BUDGET,
    )
    .await
}

#[tauri::command]
pub async fn redis_key_info(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
) -> Result<KeyInfo> {
    let conn = state.connection(&id)?;
    redis::key_info(state.session(&conn).await?.redis()?, &db, &key).await
}

/// `cursor` "0" starts over; `filter` is a substring or glob for hash fields and (sorted) set members.
#[tauri::command]
pub async fn redis_key_page(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    cursor: String,
    count: usize,
    filter: Option<String>,
) -> Result<KeyPage> {
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    redis::key_page(
        session.redis()?,
        &db,
        &key,
        &cursor,
        count,
        filter.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn redis_key_edit(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    edit: KeyEdit,
) -> Result<()> {
    state.writable(&id)?;
    let conn = state.connection(&id)?;
    redis::edit_key(state.session(&conn).await?.redis()?, &db, &key, edit).await
}

/// `values`: one whole `stringSet`/`jsonSet`/`streamAdd`, or rows of one adding edit
/// (`hashSet`, `listPush`, `setAdd`, `zsetAdd`), written by one command.
#[tauri::command]
pub async fn redis_key_create(
    state: State<'_, AppState>,
    id: String,
    db: String,
    key: String,
    values: Vec<KeyEdit>,
    ttl_ms: Option<i64>,
) -> Result<()> {
    state.writable(&id)?;
    required(&key, "Key name")?;
    let conn = state.connection(&id)?;
    redis::create_key_items(
        state.session(&conn).await?.redis()?,
        &db,
        &key,
        &values,
        ttl_ms,
    )
    .await
}

#[tauri::command]
pub async fn get_ai_settings(state: State<'_, AppState>) -> Result<AiSettings> {
    let settings = state.store()?.ai_settings().clone();
    Ok(AiSettings {
        has_api_key: state.secrets.get(AI_ACCOUNT)?.is_some(),
        ..settings
    })
}

#[tauri::command]
pub async fn save_ai_settings(
    state: State<'_, AppState>,
    settings: AiSettings,
    api_key: Option<String>,
) -> Result<()> {
    state.store()?.save_ai_settings(settings)?;
    // Chats survive: the next turn catches a restarted agent up from their history.
    state.agent.stop();
    state.secrets.apply(AI_ACCOUNT, api_key.as_deref())
}

/// One chat turn on a connection. The answer streams to `on_chunk` as it comes; the result is
/// the cleaned-up answer (queries in fenced code blocks), or after `ai_cancel(request_id)` what
/// came until then. `message` may be blank right after `ai_run`: the turn then carries the
/// run's result.
#[tauri::command]
pub async fn ai_chat(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    message: String,
    database: Option<String>,
    on_chunk: Channel<ai::Chunk>,
) -> Result<ai::Reply> {
    required(&request_id, "Request id")?;
    // Registered first, so a Stop pressed while the schema loads is not lost.
    let mut turn = state.ai_turns.start(&request_id);
    let conn = state.connection(&id)?;
    let database = db::target_db(&conn, database.as_deref()).map(str::to_owned);
    let (history, text, schema) = {
        let chats = state.chats.lock().await;
        let empty = ai::Chat::default();
        let chat = chats.get(&id).unwrap_or(&empty);
        (
            chat.messages.clone(),
            chat.turn_text(&message, database.as_deref())?,
            chat.schema(database.as_deref()).map(str::to_owned),
        )
    };
    // Awaited only when the prompt needs it, which an agent's follow-up turns do not. The schema
    // is read once per chat and database: on MongoDB that is a query per collection.
    let system = async {
        let schema = match schema {
            Some(schema) => schema,
            None => {
                let schema = state
                    .session(&conn)
                    .await?
                    .schema_summary(&conn, database.as_deref())
                    .await?;
                state
                    .chats
                    .lock()
                    .await
                    .entry(id.clone())
                    .or_default()
                    .keep_schema(database.clone(), schema.clone());
                schema
            }
        };
        Ok::<_, AppError>(ai::system_prompt(conn.kind, database.as_deref(), &schema))
    };
    let settings = state.store()?.ai_settings().clone();
    // A closed panel no longer listens; the answer is still recorded.
    let mut stream = |chunk: ai::Chunk| {
        let _ = on_chunk.send(chunk);
    };
    let reply = match settings.provider {
        Provider::Openai => {
            let api_key = state.secrets.get(AI_ACCOUNT)?;
            let system = system.await?;
            ai::chat(
                &settings,
                api_key.as_deref(),
                &system,
                &history,
                &text,
                &mut turn.stop,
                &mut stream,
            )
            .await?
        }
        // The agent authenticates itself; DBique's keyring is never handed to it.
        Provider::Acp => {
            let mcp = ai::acp::McpServer::for_connection(&state.config_dir, &id)?;
            state
                .agent
                .chat(
                    &settings.acp_command,
                    settings.acp_agent,
                    &settings.acp_model,
                    &id,
                    system,
                    &history,
                    &text,
                    Some(&mcp),
                    &mut turn.stop,
                    &mut stream,
                )
                .await?
        }
    };
    state
        .chats
        .lock()
        .await
        .entry(id)
        .or_default()
        .record(text, reply.history_text(), database);
    Ok(reply)
}

/// Stops the answer `request_id` of `ai_chat`. `false` when it already ended.
#[tauri::command]
pub fn ai_cancel(state: State<'_, AppState>, request_id: String) -> bool {
    state.ai_turns.stop(&request_id)
}

/// New chat: forgets a connection's chat and restarts the agent, so a new agent version the
/// user installed takes effect. Other connections' chats continue from their history.
#[tauri::command]
pub async fn ai_reset(state: State<'_, AppState>, id: String) -> Result<()> {
    state.chats.lock().await.remove(&id);
    state.agent.restart();
    Ok(())
}

/// The running ACP agent's name and version, for the diagnostics in Settings > About.
#[tauri::command]
pub fn ai_agent_info(state: State<'_, AppState>) -> Option<String> {
    state.agent.info()
}

/// Drops a connection's chat (its history holds approved result rows) and closes the agent
/// session behind it, whose `dbique mcp` server keeps the connection as it was: host, password,
/// tunnel. The agent may be busy answering another chat for minutes, so the close does not
/// hold up the caller; the next turn queues behind it.
async fn forget_chat(state: &AppState, id: &str) {
    state.chats.lock().await.remove(id);
    let app = state.app.clone();
    let id = id.to_string();
    tauri::async_runtime::spawn(async move { app.state::<AppState>().agent.reset(&id).await });
}

/// The ACP agent's models; None for the OpenAI-compatible API or an agent that
/// reports no model option. Starts the agent without prompting it.
#[tauri::command]
pub async fn ai_models(state: State<'_, AppState>) -> Result<Option<ai::acp::ModelChoice>> {
    let settings = state.store()?.ai_settings().clone();
    if settings.provider != Provider::Acp {
        return Ok(None);
    }
    state
        .agent
        .models(&settings.acp_command, settings.acp_agent)
        .await
}

/// Whether a Run card's result values go to the AI (Production connections never send them).
#[tauri::command]
pub async fn ai_set_send_results(state: State<'_, AppState>, send: bool) -> Result<()> {
    state.store()?.set_send_results(send)
}

/// Picks the ACP agent's model; empty is the agent's default. Open chats switch to it.
#[tauri::command]
pub async fn ai_set_model(state: State<'_, AppState>, model: String) -> Result<()> {
    state.store()?.set_acp_model(model.clone())?;
    state.agent.set_model(model.trim()).await
}

/// Runs a query the user approved on an AI Run card the way the editor runs one statement, so
/// `cancel_query(id, request_id)` can stop it (Redis commands cannot be stopped). `None`: Stop
/// ended it. The outcome also goes to the AI with the next chat turn, capped, and without the
/// values on a Production connection or when the user turned sending results off.
#[tauri::command]
pub async fn ai_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    query: String,
    database: Option<String>,
) -> Result<Option<QueryResult>> {
    required(&request_id, "Request id")?;
    required(&query, "Query")?;
    let conn = state.connection(&id)?;
    let withheld = if conn.production {
        Some(ai::Withheld::Production)
    } else if !state.store()?.ai_settings().send_results {
        Some(ai::Withheld::Setting)
    } else {
        None
    };
    let db = db::target_db(&conn, database.as_deref());
    let result = match state.session(&conn).await {
        Ok(session) => run_approved(&state, &session, &conn, &request_id, &query, db).await,
        Err(e) => Err(e),
    };
    let note = ai::result_note(&query, db, &result, withheld);
    state
        .chats
        .lock()
        .await
        .entry(id)
        .or_default()
        .attach_result(note);
    result
}

/// One statement through the editor's cancellable script path; `None`: Stop ended it.
async fn run_approved(
    state: &AppState,
    session: &Session,
    conn: &Connection,
    request_id: &str,
    query: &str,
    db: Option<&str>,
) -> Result<Option<QueryResult>> {
    let statements = vec![query.to_string()];
    let options = ScriptOptions {
        continue_on_error: false,
        // Clamped to the largest page there is.
        page_size: db::ROW_LIMIT,
        page: 0,
    };
    let script = match session {
        Session::Sqlite(file) => {
            sqlite_exec::run_script(file, &state.runs, conn, request_id, statements, options)
                .await?
        }
        Session::MySql(pool) => {
            mysql_exec::run_script(
                pool,
                &state.runs,
                conn,
                request_id,
                db,
                &statements,
                options,
            )
            .await?
        }
        Session::Postgres(pg) => {
            postgres_exec::run_script(pg, &state.runs, conn, request_id, db, &statements, options)
                .await?
        }
        Session::Mongo(client) => {
            mongo_exec::run_script(
                client,
                &state.mongo_runs,
                conn,
                request_id,
                db,
                &statements,
                options,
            )
            .await?
        }
        Session::Redis(_) => return session.execute(conn, query, db).await.map(Some),
    };
    // A result, an error, or neither when Stop ended it (also before it started).
    match script.outcomes.into_iter().next() {
        Some(outcome) => match (outcome.result, outcome.error) {
            (Some(mut result), _) => {
                // One capped result, not a page: the result tab would fetch further pages in
                // its own database, which need not be the one the AI ran it in.
                if let Some(paging) = result.paging.take() {
                    result.truncated |= paging.has_more;
                }
                Ok(Some(result))
            }
            (None, Some(e)) => Err(e),
            (None, None) => Ok(None),
        },
        None => Ok(None),
    }
}

/// Checks unsaved settings without spending tokens. `api_key`: `None` uses the stored key.
#[tauri::command]
pub async fn ai_test(
    state: State<'_, AppState>,
    mut settings: AiSettings,
    api_key: Option<String>,
) -> Result<String> {
    store::validate_ai_settings(&mut settings)?;
    match settings.provider {
        Provider::Openai => {
            let api_key = match api_key {
                Some(key) => Some(key),
                None => state.secrets.get(AI_ACCOUNT)?,
            };
            ai::test(&settings, api_key.as_deref()).await
        }
        Provider::Acp => {
            state
                .agent
                .test(&settings.acp_command, settings.acp_agent)
                .await
        }
    }
}
