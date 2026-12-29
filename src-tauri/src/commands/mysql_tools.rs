//! MySQL tool commands behind the context menus. Thin: validate, then
//! call `db::mysql::tools`.

use mysql_async::Pool;
use serde_json::Value;
use tauri::{State, WebviewWindow};

use super::{pick_path, required};
use crate::AppState;
use crate::db::mysql::tools::alter::apply::AlterPreview;
use crate::db::mysql::tools::alter::{self, TableDef};
use crate::db::mysql::tools::edit::{self, EditReport, RowEdit};
use crate::db::mysql::tools::mariadb::{self, NewSequence};
use crate::db::mysql::tools::query_export;
use crate::db::mysql::tools::sql::{Condition, RowColumn, Statement};
use crate::db::mysql::tools::sync::apply::SyncReport;
use crate::db::mysql::tools::sync::{self, SchemaDefs, SyncOptions, SyncPlan};
use crate::db::mysql::tools::transfer::{
    ExportFormat, ExportReport, ImportOptions, ImportPick, ImportReport, export_file_name,
};
use crate::db::mysql::tools::users::{self, NewUser};
use crate::db::mysql::tools::{
    self as mysql_tools, DatabaseInfo, Generate, Grants, ProcessList, ServerInfo, TableDetails,
    TableKeys, Users,
};
use crate::db::postgres::session::Setup;
use crate::db::result_export::{ROW_CAP, ResultExportReport, ResultFormat};
use crate::db::target_db;
use crate::error::Result;

pub(super) const CSV_FILES: (&str, &[&str]) = ("CSV", &["csv", "tsv", "txt"]);

/// The connection's MySQL pool (a cheap clone), connecting on first use.
async fn pool(state: &State<'_, AppState>, id: &str) -> Result<Pool> {
    let conn = state.connection(id)?;
    Ok(state.session(&conn).await?.mysql()?.clone())
}

#[tauri::command]
pub async fn mysql_server_info(state: State<'_, AppState>, id: String) -> Result<ServerInfo> {
    mysql_tools::server_info(&pool(&state, &id).await?, mysql_tools::PAIR_LIMIT).await
}

#[tauri::command]
pub async fn mysql_processlist(state: State<'_, AppState>, id: String) -> Result<ProcessList> {
    mysql_tools::processlist(&pool(&state, &id).await?).await
}

/// `KILL QUERY` or, with `connection`, `KILL CONNECTION`. The frontend confirms first.
#[tauri::command]
pub async fn mysql_kill(
    state: State<'_, AppState>,
    id: String,
    process_id: u64,
    connection: bool,
) -> Result<()> {
    state.writable(&id)?;
    mysql_tools::kill(&pool(&state, &id).await?, process_id, connection).await
}

#[tauri::command]
pub async fn mysql_users(state: State<'_, AppState>, id: String) -> Result<Users> {
    mysql_tools::users(&pool(&state, &id).await?).await
}

/// `user` may be empty: that is the anonymous account.
#[tauri::command]
pub async fn mysql_grants(
    state: State<'_, AppState>,
    id: String,
    user: String,
    host: String,
) -> Result<Grants> {
    // No host: a MariaDB role.
    mysql_tools::grants(&pool(&state, &id).await?, &user, &host).await
}

/// The statements `mysql_create_user` runs, with the password masked. Needs no connection.
#[tauri::command]
pub fn mysql_create_user_preview(spec: NewUser) -> Result<String> {
    users::preview(&spec)
}

/// Creates the account and its grants; removes the account again if the grant fails. The
/// frontend confirms the preview first.
#[tauri::command]
pub async fn mysql_create_user(
    state: State<'_, AppState>,
    id: String,
    spec: NewUser,
) -> Result<()> {
    state.writable(&id)?;
    users::create(&pool(&state, &id).await?, &spec).await
}

#[tauri::command]
pub async fn mysql_charsets(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<mysql_tools::Charset>> {
    mysql_tools::charsets(&pool(&state, &id).await?).await
}

#[tauri::command]
pub async fn mysql_create_database(
    state: State<'_, AppState>,
    id: String,
    name: String,
    charset: Option<String>,
    collation: Option<String>,
) -> Result<()> {
    state.writable(&id)?;
    required(&name, "Database name")?;
    mysql_tools::create_database(
        &pool(&state, &id).await?,
        &name,
        charset.as_deref(),
        collation.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn mysql_database_info(
    state: State<'_, AppState>,
    id: String,
    database: String,
) -> Result<DatabaseInfo> {
    required(&database, "Database")?;
    mysql_tools::database_info(&pool(&state, &id).await?, &database).await
}

/// `DROP DATABASE`. The frontend makes the user type the name first.
#[tauri::command]
pub async fn mysql_drop_database(
    state: State<'_, AppState>,
    id: String,
    database: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    mysql_tools::drop_database(&pool(&state, &id).await?, &database).await
}

/// The `CREATE TABLE` text that `mysql_create_table` would run. Nothing is changed.
#[tauri::command]
pub async fn mysql_create_table_preview(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    def: TableDef,
) -> Result<String> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    // The connection is not used, but an unknown id is still an error.
    pool(&state, &id).await?;
    alter::create_statement(&database, &table, &def)
}

/// Creates a table from a definition; the frontend shows `mysql_create_table_preview` and asks first.
#[tauri::command]
pub async fn mysql_create_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    def: TableDef,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    alter::apply::create(&pool(&state, &id).await?, &database, &table, &def).await
}

#[tauri::command]
pub async fn mysql_generate(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    what: Generate,
) -> Result<String> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::generate(&pool(&state, &id).await?, &database, &table, what).await
}

#[tauri::command]
pub async fn mariadb_create_sequence(
    state: State<'_, AppState>,
    id: String,
    database: String,
    sequence: NewSequence,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    mariadb::create_sequence(&pool(&state, &id).await?, &database, &sequence).await
}

#[tauri::command]
pub async fn mariadb_restart_sequence(
    state: State<'_, AppState>,
    id: String,
    database: String,
    name: String,
    next: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&name, "Sequence")?;
    mariadb::restart_sequence(&pool(&state, &id).await?, &database, &name, &next).await
}

#[tauri::command]
pub async fn mariadb_history_sql(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<String> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mariadb::history_sql(&pool(&state, &id).await?, &database, &table).await
}

#[tauri::command]
pub async fn mysql_table_details(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<TableDetails> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::table_details(&pool(&state, &id).await?, &database, &table).await
}

/// The table's structure as the edit mode of Table info needs it.
#[tauri::command]
pub async fn mysql_table_def(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<TableDef> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    alter::load::table_def(&pool(&state, &id).await?, &database, &table).await
}

/// The `ALTER TABLE` text that `mysql_alter_apply` would run for these two definitions, with
/// warnings as SQL comments. Nothing is changed.
#[tauri::command]
pub async fn mysql_alter_preview(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    current: TableDef,
    desired: TableDef,
) -> Result<AlterPreview> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    alter::apply::preview(
        &pool(&state, &id).await?,
        &database,
        &table,
        &current,
        &desired,
    )
    .await
}

/// Alters the table; refuses when it changed since `current` was read. The frontend shows
/// `mysql_alter_preview` and asks first.
#[tauri::command]
pub async fn mysql_alter_apply(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    current: TableDef,
    desired: TableDef,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    alter::apply::apply(
        &pool(&state, &id).await?,
        &database,
        &table,
        &current,
        &desired,
    )
    .await
}

/// A database's tables (columns, keys, foreign keys) and views as the schema sync reads them, or
/// just `tables` of it. `with_create` also reads each table's `CREATE` text, which only the side
/// that new tables come from needs.
#[tauri::command]
pub async fn mysql_schema_defs(
    state: State<'_, AppState>,
    id: String,
    database: String,
    tables: Option<Vec<String>>,
    with_create: bool,
) -> Result<SchemaDefs> {
    required(&database, "Database")?;
    sync::load::schema_defs(
        &pool(&state, &id).await?,
        &database,
        tables.as_deref(),
        with_create,
    )
    .await
}

/// Every difference between A and B as items to tick, and the column pairs the user could mark
/// as renames. Needs no connection.
#[tauri::command]
pub async fn mysql_sync_plan(
    a: SchemaDefs,
    b: SchemaDefs,
    options: SyncOptions,
) -> Result<SyncPlan> {
    sync::plan(&a, &b, &options)
}

/// The script that makes B like A for the items with these ids. Nothing is run: the frontend
/// puts it in an editor tab.
#[tauri::command]
pub async fn mysql_sync_sql(
    a: SchemaDefs,
    b: SchemaDefs,
    options: SyncOptions,
    selected: Vec<String>,
) -> Result<String> {
    Ok(sync::plan(&a, &b, &options)?.script(&selected))
}

/// Runs the chosen items on B (this connection and database) statement by statement, after
/// reading B again and refusing when it is no longer what `b` says. The frontend confirms the
/// script first and reloads the comparison afterwards. `request_id` names the run for
/// `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mysql_sync_apply(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    a: SchemaDefs,
    b: SchemaDefs,
    options: SyncOptions,
    selected: Vec<String>,
) -> Result<SyncReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    let pool = pool(&state, &id).await?;
    let job = state.runs.start(&request_id);
    sync::apply::apply(&pool, &database, &a, &b, &options, &selected, &job).await
}

#[tauri::command]
pub async fn mysql_table_keys(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<TableKeys> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::table_keys(&pool(&state, &id).await?, &database, &table).await
}

#[tauri::command]
pub async fn mysql_count_rows(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<u64> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::count_rows(&pool(&state, &id).await?, &database, &table).await
}

/// `TRUNCATE TABLE`. The frontend makes the user type the table name first.
#[tauri::command]
pub async fn mysql_truncate_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::truncate_table(&pool(&state, &id).await?, &database, &table).await
}

/// `DROP TABLE` / `DROP VIEW`. The frontend makes the user type the name first.
#[tauri::command]
pub async fn mysql_drop_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::drop_table(&pool(&state, &id).await?, &database, &table).await
}

#[tauri::command]
pub async fn mysql_rename_table(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    new_name: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::rename_table(&pool(&state, &id).await?, &database, &table, &new_name).await
}

/// Writes the table to a file the user picks. `None` if they cancel. `request_id` names the
/// export for `cancel_query`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mysql_export_table(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    table: String,
    format: ExportFormat,
    title: String,
) -> Result<Option<ExportReport>> {
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    let pool = pool(&state, &id).await?;
    // Before the dialog: the busy notice offers Cancel from the start.
    let job = state.runs.start(&request_id);
    let name = export_file_name(&table, format);
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    mysql_tools::transfer::export_table(&pool, &database, &table, format, &path, &job)
        .await
        .map(Some)
}

/// Runs the statement of a result again and writes its whole result (not just the rows the grid
/// holds) to a file the user picks. `None` if they cancel. `request_id` names the export for
/// `cancel_query`. `setup`: the query tab's kept session, which it then runs on.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mysql_export_query(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: Option<String>,
    query: String,
    format: ResultFormat,
    title: String,
    setup: Option<Setup>,
) -> Result<Option<ResultExportReport>> {
    required(&request_id, "Request id")?;
    required(&query, "Query")?;
    // Before the dialog: a statement that cannot be exported should not ask for a file.
    query_export::ensure_read_only(&query)?;
    let conn = state.connection(&id)?;
    let mysql = state.session(&conn).await?.mysql_db()?.clone();
    let job = state.runs.start(&request_id);
    let name = format.file_name("result");
    let Some(path) = pick_path(&window, &title, format.filter(), Some(name)).await? else {
        return Ok(None);
    };
    let db = target_db(&conn, database.as_deref());
    let setup = setup.unwrap_or_default();
    query_export::export_query_with(&mysql, db, &query, format, &path, ROW_CAP, &job, &setup)
        .await
        .map(Some)
}

/// First step of a CSV import: the user picks the file, the backend remembers it and returns
/// what the mapping prompt needs. `None` if they cancel.
#[tauri::command]
pub async fn mysql_import_pick(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    title: String,
) -> Result<Option<ImportPick>> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    let pool = pool(&state, &id).await?;
    let Some(path) = pick_path(&window, &title, CSV_FILES, None).await? else {
        return Ok(None);
    };
    mysql_tools::transfer::import_pick(&pool, &database, &table, path)
        .await
        .map(Some)
}

/// Second step: inserts the picked file (by `token`) in one transaction. The frontend confirms
/// first. `request_id` names the import for `cancel_query`.
#[tauri::command]
pub async fn mysql_import_run(
    state: State<'_, AppState>,
    id: String,
    request_id: String,
    database: String,
    table: String,
    token: String,
    options: ImportOptions,
) -> Result<ImportReport> {
    state.writable(&id)?;
    required(&request_id, "Request id")?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    let pool = pool(&state, &id).await?;
    let job = state.runs.start(&request_id);
    mysql_tools::transfer::import_csv(&pool, &database, &table, &token, &options, &job).await
}

/// INSERT, UPDATE or DELETE statements for result rows, as text for an editor. `database` and
/// `table` are the result's origin table, if it has a single one.
#[tauri::command]
pub async fn mysql_row_sql(
    state: State<'_, AppState>,
    id: String,
    statement: Statement,
    database: Option<String>,
    table: Option<String>,
    columns: Vec<RowColumn>,
    rows: Vec<Vec<Value>>,
) -> Result<String> {
    mysql_tools::row_sql(
        &pool(&state, &id).await?,
        statement,
        database.as_deref(),
        table.as_deref(),
        &columns,
        &rows,
    )
    .await
}

/// ``SELECT * FROM `db`.`table` WHERE … LIMIT n``: a filter or a foreign key lookup.
#[tauri::command]
pub async fn mysql_where_sql(
    database: String,
    table: String,
    conditions: Vec<Condition>,
    limit: usize,
) -> Result<String> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    mysql_tools::sql::select_where(Some(&database), &table, &conditions, limit)
}

/// The statements `mysql_apply_edits` runs, as text for the review dialog. Nothing is executed,
/// so no connection is needed.
#[tauri::command]
pub async fn mysql_edit_preview(
    database: String,
    table: String,
    edits: Vec<RowEdit>,
) -> Result<String> {
    required(&database, "Database")?;
    required(&table, "Table")?;
    edit::validate(&edits)?;
    Ok(edit::preview_sql(&database, &table, &edits))
}

/// Applies the edits of a result grid in one transaction; any failure changes nothing. The
/// frontend shows `mysql_edit_preview` and asks first.
#[tauri::command]
pub async fn mysql_apply_edits(
    state: State<'_, AppState>,
    id: String,
    database: String,
    table: String,
    edits: Vec<RowEdit>,
) -> Result<EditReport> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&table, "Table")?;
    edit::apply(&pool(&state, &id).await?, &database, &table, &edits).await
}
