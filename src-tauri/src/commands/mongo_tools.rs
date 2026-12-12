//! MongoDB tool commands behind the context menus. Thin: validate, then call `db::mongo::tools`.

use serde_json::Value;
use tauri::{State, WebviewWindow};

use super::{pick_path, required};
use crate::AppState;
use crate::db::mongo::tools::query_export;
use crate::db::mongo::tools::{
    self as mongo_tools, CollectionOptions, CurrentOps, DocumentEdit, DuplicateReport, EditReport,
    ExportFormat, HostInfo, ImportFormat, ImportReport, IndexDetail, IndexSpec, MongoUser, NewUser,
    SchemaAnalysis, ServerStatus, Stats, TransferReport, Validation,
};
use crate::db::result_export::{ROW_CAP, ResultExportReport, ResultFormat};
use crate::error::Result;

/// The session's client; cheap to clone, so no cache lock is held while a tool runs.
async fn client(state: &State<'_, AppState>, id: &str) -> Result<mongodb::Client> {
    let conn = state.connection(id)?;
    let session = state.session(&conn).await?;
    Ok(session.mongo()?.clone())
}

fn collection_target(db: &str, collection: &str) -> Result<()> {
    required(db, "Database")?;
    required(collection, "Collection")
}

#[tauri::command]
pub async fn mongo_server_status(state: State<'_, AppState>, id: String) -> Result<ServerStatus> {
    mongo_tools::server_status(&client(&state, &id).await?).await
}

/// The machine the header describes; none without the `hostInfo` privilege. Fetched once, apart
/// from the polled status.
#[tauri::command]
pub async fn mongo_host_info(state: State<'_, AppState>, id: String) -> Result<Option<HostInfo>> {
    Ok(mongo_tools::host_info(&client(&state, &id).await?).await)
}

/// `all` adds idle connections, idle sessions and system operations.
#[tauri::command]
pub async fn mongo_current_op(
    state: State<'_, AppState>,
    id: String,
    all: bool,
) -> Result<CurrentOps> {
    mongo_tools::current_ops(&client(&state, &id).await?, all).await
}

/// `op` is an `opid` from `mongo_current_op`: a number or a string.
#[tauri::command]
pub async fn mongo_kill_op(state: State<'_, AppState>, id: String, op: Value) -> Result<()> {
    state.writable(&id)?;
    mongo_tools::kill_op(&client(&state, &id).await?, op).await
}

#[tauri::command]
pub async fn mongo_users(
    state: State<'_, AppState>,
    id: String,
    db: String,
) -> Result<Vec<MongoUser>> {
    required(&db, "Database")?;
    mongo_tools::users(&client(&state, &id).await?, &db).await
}

/// Custom roles defined in `db`, for the New user form.
#[tauri::command]
pub async fn mongo_roles(
    state: State<'_, AppState>,
    id: String,
    db: String,
) -> Result<Vec<String>> {
    required(&db, "Database")?;
    mongo_tools::custom_roles(&client(&state, &id).await?, &db).await
}

/// The `createUser` command `mongo_create_user` runs, with the password masked. Needs no connection.
#[tauri::command]
pub fn mongo_create_user_preview(spec: NewUser) -> Result<String> {
    mongo_tools::create_user_preview(&spec)
}

/// Creates the user; one that already exists is refused. The frontend confirms the preview first.
#[tauri::command]
pub async fn mongo_create_user(
    state: State<'_, AppState>,
    id: String,
    spec: NewUser,
) -> Result<()> {
    state.writable(&id)?;
    mongo_tools::create_user(&client(&state, &id).await?, &spec).await
}

#[tauri::command]
pub async fn mongo_create_database(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::create_database(&client(&state, &id).await?, &db, &collection).await
}

#[tauri::command]
pub async fn mongo_create_collection(
    state: State<'_, AppState>,
    id: String,
    db: String,
    name: String,
    options: CollectionOptions,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &name)?;
    mongo_tools::create_collection(&client(&state, &id).await?, &db, &name, &options).await
}

#[tauri::command]
pub async fn mongo_db_stats(state: State<'_, AppState>, id: String, db: String) -> Result<Stats> {
    required(&db, "Database")?;
    mongo_tools::db_stats(&client(&state, &id).await?, &db).await
}

#[tauri::command]
pub async fn mongo_drop_database(state: State<'_, AppState>, id: String, db: String) -> Result<()> {
    state.writable(&id)?;
    required(&db, "Database")?;
    mongo_tools::drop_database(&client(&state, &id).await?, &db).await
}

#[tauri::command]
pub async fn mongo_drop_collection(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::drop_collection(&client(&state, &id).await?, &db, &collection).await
}

/// Deletes every document, keeping indexes and validator; returns how many. The frontend asks
/// for the collection's name first.
#[tauri::command]
pub async fn mongo_empty_collection(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<u64> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::empty_collection(&client(&state, &id).await?, &db, &collection).await
}

#[tauri::command]
pub async fn mongo_rename_collection(
    state: State<'_, AppState>,
    id: String,
    db: String,
    from: String,
    to: String,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &from)?;
    required(&to, "New name")?;
    mongo_tools::rename_collection(&client(&state, &id).await?, &db, &from, &to).await
}

/// Copies documents, indexes and create-time options into a new collection. `request_id` names
/// the copy for `cancel_query`.
#[tauri::command]
pub async fn mongo_duplicate_collection(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    db: String,
    from: String,
    to: String,
) -> Result<DuplicateReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    collection_target(&db, &from)?;
    required(&to, "New name")?;
    let client = client(&state, &id).await?;
    let job = state.mongo_runs.start(&request_id, &client);
    mongo_tools::duplicate_collection(&client, &db, &from, &to, &job).await
}

#[tauri::command]
pub async fn mongo_collection_stats(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<Stats> {
    collection_target(&db, &collection)?;
    mongo_tools::collection_stats(&client(&state, &id).await?, &db, &collection).await
}

#[tauri::command]
pub async fn mongo_list_indexes(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<Vec<IndexDetail>> {
    collection_target(&db, &collection)?;
    mongo_tools::list_indexes(&client(&state, &id).await?, &db, &collection).await
}

/// Returns the new index's name.
#[tauri::command]
pub async fn mongo_create_index(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
    spec: IndexSpec,
) -> Result<String> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::create_index(&client(&state, &id).await?, &db, &collection, &spec).await
}

#[tauri::command]
pub async fn mongo_drop_index(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
    name: String,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    required(&name, "Index name")?;
    mongo_tools::drop_index(&client(&state, &id).await?, &db, &collection, &name).await
}

/// `sample`: documents to inspect (default 1000, at most 10000).
#[tauri::command]
pub async fn mongo_schema_analysis(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
    sample: Option<u32>,
) -> Result<SchemaAnalysis> {
    collection_target(&db, &collection)?;
    mongo_tools::schema_analysis(&client(&state, &id).await?, &db, &collection, sample).await
}

#[tauri::command]
pub async fn mongo_get_validation(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<Validation> {
    collection_target(&db, &collection)?;
    mongo_tools::get_validation(&client(&state, &id).await?, &db, &collection).await
}

#[tauri::command]
pub async fn mongo_set_validation(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
    validation: Validation,
) -> Result<()> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::set_validation(&client(&state, &id).await?, &db, &collection, &validation).await
}

/// Streams a collection to a file the user picks. `None` if they cancel the dialog. `request_id`
/// names the export for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mongo_export_collection(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    db: String,
    collection: String,
    format: ExportFormat,
    title: String,
) -> Result<Option<TransferReport>> {
    required(&request_id, "Request id")?;
    collection_target(&db, &collection)?;
    let client = client(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.mongo_runs.start(&request_id, &client);
    let (filter, extension): ((&str, &[&str]), _) = match format {
        ExportFormat::Json => (("JSON", &["json"]), "json"),
        ExportFormat::Jsonl => (("JSON Lines", &["jsonl", "ndjson"]), "jsonl"),
        ExportFormat::Csv => (("CSV", &["csv"]), "csv"),
    };
    let name = format!("{collection}.{extension}");
    let Some(path) = pick_path(&window, &title, filter, Some(name)).await? else {
        return Ok(None);
    };
    mongo_tools::export_collection(&client, &db, &collection, format, &path, &job)
        .await
        .map(Some)
}

/// Runs the `find` or `aggregate` of a result again and writes all its documents (not just the
/// ones the view holds) to a file the user picks. `None` if they cancel. `request_id` names the
/// export for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mongo_export_query(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    db: String,
    query: String,
    format: ResultFormat,
    title: String,
) -> Result<Option<ResultExportReport>> {
    required(&request_id, "Request id")?;
    required(&db, "Database")?;
    // Before the dialog: a query that cannot be exported should not ask for a file.
    let (command, collection) = query_export::read_command(&query)?;
    let client = client(&state, &id).await?;
    let job = state.mongo_runs.start(&request_id, &client);
    let name = format.file_name(&collection);
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    query_export::export_query(&client, &db, &command, format, &path, ROW_CAP, &job)
        .await
        .map(Some)
}

/// Streams every collection of a database into one JSON file. `None` if they cancel the dialog.
/// `request_id` names the export for `cancel_query`.
#[tauri::command]
pub async fn mongo_export_database(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    db: String,
    title: String,
) -> Result<Option<TransferReport>> {
    required(&request_id, "Request id")?;
    required(&db, "Database")?;
    let client = client(&state, &id).await?;
    let job = state.mongo_runs.start(&request_id, &client);
    let Some(path) = pick_path(
        &window,
        &title,
        ("JSON", &["json"]),
        Some(format!("{db}.json")),
    )
    .await?
    else {
        return Ok(None);
    };
    mongo_tools::export_database(&client, &db, &path, &job)
        .await
        .map(Some)
}

/// Inserts the documents of a file the user picks into `collection` (created if missing). The
/// frontend asks for confirmation first. `None` if the user cancels the file dialog.
/// `request_id` names the import for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mongo_import(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    db: String,
    collection: String,
    format: ImportFormat,
    title: String,
) -> Result<Option<ImportReport>> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    collection_target(&db, &collection)?;
    let client = client(&state, &id).await?;
    let job = state.mongo_runs.start(&request_id, &client);
    let filter: (&str, &[&str]) = match format {
        ImportFormat::Json => ("JSON", &["json", "jsonl", "ndjson"]),
        ImportFormat::Csv => ("CSV", &["csv"]),
    };
    let Some(path) = pick_path(&window, &title, filter, None).await? else {
        return Ok(None);
    };
    mongo_tools::import_file(&client, &db, &collection, format, &path, &job)
        .await
        .map(Some)
}

/// Applies the edits of a find result one document at a time, by `_id`. Nothing
/// changes when an `_id` is missing; a failing edit stops the rest and says how far it got.
#[tauri::command]
pub async fn mongo_apply_edits(
    state: State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
    edits: Vec<DocumentEdit>,
) -> Result<EditReport> {
    state.writable(&id)?;
    collection_target(&db, &collection)?;
    mongo_tools::apply_edits(&client(&state, &id).await?, &db, &collection, edits).await
}

/// Extended JSON text (relaxed or canonical) as one canonical Extended JSON document.
#[tauri::command]
pub async fn mongo_parse_document(text: String) -> Result<Value> {
    mongo_tools::parse_document(&text)
}
