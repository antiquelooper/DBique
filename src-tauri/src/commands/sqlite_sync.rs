//! SQLite schema compare and sync commands. Thin: validate, then call
//! `db::sqlite::tools::sync`.

use tauri::State;

use super::required;
use crate::AppState;
use crate::db::sqlite::Db;
use crate::db::sqlite::tools::sync::apply::{self, SyncReport};
use crate::db::sqlite::tools::sync::{self, SchemaDdl, SchemaModel, SyncPlan, load};
use crate::error::Result;

/// The connection's SQLite file (a cheap clone), checked on first use.
async fn sqlite(state: &State<'_, AppState>, id: &str) -> Result<Db> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.sqlite()?.clone())
}

/// A database's `CREATE` text (`main` or an attached one) for the comparison tab.
#[tauri::command]
pub async fn sqlite_schema_ddl(
    state: State<'_, AppState>,
    id: String,
    schema: String,
) -> Result<SchemaDdl> {
    required(&schema, "Database")?;
    load::ddl(&sqlite(&state, &id).await?, &schema).await
}

/// A database's tables, views and triggers as the sync reads them. Sent back to the sync
/// commands as read.
#[tauri::command]
pub async fn sqlite_schema_model(
    state: State<'_, AppState>,
    id: String,
    schema: String,
) -> Result<SchemaModel> {
    required(&schema, "Database")?;
    load::schema_model(&sqlite(&state, &id).await?, &schema).await
}

/// Every difference between A and B as items to tick. Needs no connection.
#[tauri::command]
pub async fn sqlite_sync_plan(a: SchemaModel, b: SchemaModel) -> Result<SyncPlan> {
    sync::plan(&a, &b)
}

/// The script that makes B like A for the items with these ids. Nothing is run.
#[tauri::command]
pub async fn sqlite_sync_sql(
    a: SchemaModel,
    b: SchemaModel,
    selected: Vec<String>,
) -> Result<String> {
    sync::script(&a, &b, &selected)
}

/// Runs the chosen items on B (this connection's `b.schema`) in one transaction, after reading B
/// again and refusing when it is no longer what `b` says. The frontend confirms the script first
/// and reloads the comparison afterwards. `request_id` names the run for `cancel_query`.
#[tauri::command]
pub async fn sqlite_sync_apply(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    a: SchemaModel,
    b: SchemaModel,
    selected: Vec<String>,
) -> Result<SyncReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&b.schema, "Database")?;
    let db = sqlite(&state, &id).await?;
    let job = state.runs.start(&request_id);
    apply::apply(&db, &a, &b, &selected, &job).await
}
