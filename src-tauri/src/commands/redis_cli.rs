//! The Redis CLI's command. Thin: check the connection allows it,
//! then call `db::redis::cli`.

use tauri::State;

use super::required;
use crate::AppState;
use crate::db::redis::cli::{self as redis_cli, CliOutput};
use crate::db::{self, protect};
use crate::error::Result;

/// Runs one command line of the CLI on `db` (the tab's database; default the connection's).
/// `cursor` asks for the next page of a paged command, as the last page's `more` gave it.
#[tauri::command]
pub async fn redis_cli(
    state: State<'_, AppState>,
    id: String,
    line: String,
    db: Option<String>,
    cursor: Option<String>,
) -> Result<CliOutput> {
    required(&line, "Command")?;
    let conn = state.connection(&id)?;
    // Same guard as `Session::execute`: a read-only connection refuses writes before the server.
    if conn.read_only && protect::is_write(conn.kind, &line) {
        return Err(protect::refused(&conn));
    }
    let session = state.session(&conn).await?;
    redis_cli::run(
        session.redis()?,
        &line,
        db::target_db(&conn, db.as_deref()),
        cursor.as_deref(),
    )
    .await
}
