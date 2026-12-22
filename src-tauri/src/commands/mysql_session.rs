//! MySQL session commands. Thin: validate, then call `db::mysql`.
//! A query tab's runs on the connection it keeps.

use tauri::State;

use super::required;
use crate::AppState;
use crate::db;
use crate::db::mysql::exec::{ScriptOptions, run_with};
use crate::db::postgres::exec::Ran;
use crate::db::postgres::session::{Setup, lost_commit};
use crate::error::{AppError, Result};

/// `execute_script` for a MySQL query tab: `setup` says whether it keeps its session. A statement
/// that fails is an outcome, not an error of the call.
#[tauri::command]
pub async fn mysql_run_script(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    statements: Vec<String>,
    database: Option<String>,
    options: ScriptOptions,
    setup: Setup,
) -> Result<Ran> {
    required(&request_id, "Request id")?;
    if statements.is_empty() || statements.iter().any(|s| s.trim().is_empty()) {
        return Err(AppError::Invalid("Query is required".into()));
    }
    let conn = state.connection(&id)?;
    let session = state.session(&conn).await?;
    run_with(
        session.mysql_db()?,
        &state.runs,
        &conn,
        &request_id,
        db::target_db(&conn, database.as_deref()),
        &statements,
        options,
        &setup,
    )
    .await
}

/// Ends the connection the tab `tab` keeps: what it had open is rolled back. The frontend asks
/// first when a transaction is open. A connection that is not open has nothing to end.
#[tauri::command]
pub async fn mysql_end_session(state: State<'_, AppState>, id: String, tab: String) -> Result<()> {
    if let Some(session) = state.open_session(&id).await {
        session.mysql_db()?.end_kept(&tab);
    }
    Ok(())
}

/// COMMIT or ROLLBACK on the connection the tab keeps. Whether a transaction is still open. A
/// Commit that did not commit is an error, also when the connection or its session is gone: the
/// transaction was rolled back with it.
#[tauri::command]
pub async fn mysql_finish_session(
    state: State<'_, AppState>,
    id: String,
    tab: String,
    commit: bool,
) -> Result<bool> {
    let Some(session) = state.open_session(&id).await else {
        return if commit {
            Err(lost_commit())
        } else {
            Ok(false)
        };
    };
    session.mysql_db()?.finish_kept(&tab, commit).await
}
