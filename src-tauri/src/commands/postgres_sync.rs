//! PostgreSQL schema compare and sync commands. Thin: validate, then call `db::postgres`.

use tauri::State;

use super::{pg, required};
use crate::AppState;
use crate::db::postgres::tools::sync::apply::{self, SyncReport};
use crate::db::postgres::tools::sync::{self, SchemaDdl, SchemaModel, SyncPlan};
use crate::error::Result;

/// A schema's `CREATE` text for the comparison tab.
#[tauri::command]
pub async fn postgres_schema_ddl(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
) -> Result<SchemaDdl> {
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    let model = sync::load::schema_model(&pg(&state, &id).await?, &database, &schema).await?;
    Ok(sync::schema_ddl(&model))
}

/// A schema's tables, views and sequences as the sync reads them. Sent back to the sync
/// commands as read.
#[tauri::command]
pub async fn postgres_schema_model(
    state: State<'_, AppState>,
    id: String,
    database: String,
    schema: String,
) -> Result<SchemaModel> {
    required(&database, "Database")?;
    required(&schema, "Schema")?;
    sync::load::schema_model(&pg(&state, &id).await?, &database, &schema).await
}

/// Every difference between A and B as items to tick. Needs no connection.
#[tauri::command]
pub async fn postgres_sync_plan(a: SchemaModel, b: SchemaModel) -> Result<SyncPlan> {
    Ok(sync::plan(&a, &b))
}

/// The script that makes B like A for the items with these ids. Nothing is run: the frontend
/// puts it in an editor tab.
#[tauri::command]
pub async fn postgres_sync_sql(
    a: SchemaModel,
    b: SchemaModel,
    selected: Vec<String>,
) -> Result<String> {
    Ok(sync::plan(&a, &b).script(&selected))
}

/// Runs the chosen items on B (this connection, `b.database`, `b.schema`) in one transaction,
/// after reading B again and refusing when it is no longer what `b` says. The frontend confirms
/// the script first and reloads the comparison afterwards. `request_id` names the run for
/// `cancel_query`.
#[tauri::command]
pub async fn postgres_sync_apply(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    a: SchemaModel,
    b: SchemaModel,
    selected: Vec<String>,
) -> Result<SyncReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&b.database, "Database")?;
    required(&b.schema, "Schema")?;
    let db = pg(&state, &id).await?;
    let job = state.runs.start(&request_id);
    apply::apply(&db, &a, &b, &selected, &job).await
}
