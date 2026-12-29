import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { t } from "./i18n";
import { withMongoRows } from "./mongoTable";
import type {
  AboutLink,
  AcpModelChoice,
  AiChunk,
  AiReply,
  AiSettings,
  AppInfo,
  BulkReport,
  Charset,
  ClientsPage,
  CliOutput,
  CommandDoc,
  CommandInfo,
  Condition,
  Connection,
  ConnectionBundle,
  ConnectionSecrets,
  ConnectionsExport,
  CopyTarget,
  DatabaseInfo,
  DumpOptions,
  DumpPlan,
  DumpReport,
  ExportFormat,
  Folder,
  Grants,
  HistoryEntry,
  ImportOptions,
  ImportPick,
  ImportPreview,
  ImportReport,
  InfoSection,
  KeyCount,
  KeyEdit,
  KeyInfo,
  KeyList,
  KeyPage,
  KeyScript,
  KeyStats,
  Kind,
  MemoryReport,
  MongoCollectionOptions,
  MongoCurrentOps,
  MongoDocumentEdit,
  MongoDuplicateReport,
  MongoEditReport,
  MongoExportFormat,
  MongoExportReport,
  MongoHostInfo,
  MongoImportFormat,
  MongoImportReport,
  MongoIndex,
  MongoIndexSpec,
  MongoNewUser,
  MongoSchema,
  MongoServerStatus,
  MongoStats,
  MongoUser,
  MongoValidation,
  MysqlAlterPreview,
  MysqlEditReport,
  MysqlExportReport,
  MysqlImportReport,
  MysqlNewUser,
  MysqlRowEdit,
  MysqlSchemaDdl,
  MysqlSchemaDefs,
  MysqlSyncOptions,
  MysqlSyncPlan,
  MysqlSyncReport,
  MysqlTableDef,
  NewSequence,
  ObjectNode,
  PgActivity,
  PgDatabaseSizes,
  PgDumpOptions,
  PgDumpPlan,
  PgDumpReport,
  PgEditInfo,
  PgExtensions,
  PgNewRole,
  PgNotifyPoll,
  PgOrigin,
  PgRestoreOptions,
  PgRestorePick,
  PgRolePrivileges,
  PgRoles,
  PgSchemaDdl,
  PgSchemaModel,
  PgServerInfo,
  PgSyncPlan,
  PgSyncReport,
  PgTableDetails,
  ProcessList,
  PubsubChannels,
  QueryResult,
  RedisExportReport,
  RedisImportReport,
  RedisMemPoll,
  RedisMemStart,
  RestoreOptions,
  RestorePick,
  RestoreReport,
  ResultExportReport,
  ResultFormat,
  RowColumn,
  RowStatement,
  SchemaNames,
  ScriptOptions,
  ScriptResult,
  ServerInfo,
  SessionSetup,
  SessionStatus,
  SlowlogPage,
  SqliteBackupReport,
  SqliteDatabaseInfo,
  SqliteDumpOptions,
  SqliteEditInfo,
  SqliteSchemaModel,
  SqliteTableDef,
  SqliteTableDetails,
  SqlTemplate,
  SshTunnel,
  StreamPoll,
  StreamStart,
  TableDetails,
  TableKeys,
  Tree,
  UpdateStatus,
  Users,
} from "./types";

/**
 * Every command goes through here. When a call on a connection (`id`) fails, the backend pings
 * that connection's session and drops it if the server is gone, so the tree's "connected" dot
 * goes out. The check runs on its own; the caller gets the original error at once.
 */
async function invoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await tauriInvoke<T>(cmd, args);
  } catch (e) {
    const id = args?.id;
    if (typeof id === "string" && cmd !== "check_session")
      // Only the dot depends on it; a failed check leaves it as it was.
      tauriInvoke("check_session", { id }).catch(() => {});
    throw e;
  }
}

/** Format names in the titles of the native save dialogs. */
const FORMAT_NAME = {
  csv: "CSV",
  json: "JSON",
  jsonl: "JSON lines",
  xlsx: "Excel",
} as const;

// The only module that calls invoke(). Rust command params are snake_case; Tauri maps them to camelCase keys.

export const api = {
  listTree: () => invoke<Tree>("list_tree"),
  /** Installed font family names, sorted. */
  listFonts: () => invoke<string[]>("list_fonts"),

  saveFolder: (folder: Folder) => invoke<Folder>("save_folder", { folder }),
  /** Rejects with kind "invalid" when the folder is not empty. */
  deleteFolder: (id: string) => invoke<void>("delete_folder", { id }),

  /** password / sshSecret: null keeps the stored one, "" clears it. sshSecret is the SSH password or the key's passphrase. */
  saveConnection: (
    conn: Connection,
    password: string | null,
    sshSecret: string | null = null,
  ) => invoke<Connection>("save_connection", { conn, password, sshSecret }),
  /** Moves a connection into `folderId` (null: the root), in front of `before` (null: last); secrets and the open session stay. */
  moveConnection: (
    id: string,
    folderId: string | null,
    before: string | null,
  ) => invoke<void>("move_connection", { id, folderId, before }),
  /** Moves a folder under `parentId` (null: the root), in front of `before` (null: last). */
  moveFolder: (id: string, parentId: string | null, before: string | null) =>
    invoke<void>("move_folder", { id, parentId, before }),
  deleteConnection: (id: string) => invoke<void>("delete_connection", { id }),
  /** Saves a copy named `name` right after it, with its stored password and SSH secret. */
  duplicateConnection: (id: string, name: string) =>
    invoke<Connection>("duplicate_connection", { id, name }),
  /** password / sshSecret: null uses the stored one of conn.id. Goes through the SSH tunnel when conn has one. */
  testConnection: (
    conn: Connection,
    password: string | null,
    sshSecret: string | null = null,
  ) => invoke<void>("test_connection", { conn, password, sshSecret }),
  /** Whether the keyring holds the connection's password and SSH secret. */
  connectionSecrets: (id: string) =>
    invoke<ConnectionSecrets>("connection_secrets", { id }),
  /** Native file dialog for an SSH private key; the path, or null when the user cancels. */
  pickSshKey: () =>
    invoke<string | null>("pick_ssh_key", { title: t("common.dialog.sshKey") }),
  /** Native file dialog for a TLS CA certificate (PEM); the path, or null when the user cancels. */
  pickTlsCa: () =>
    invoke<string | null>("pick_tls_ca", { title: t("common.dialog.tlsCa") }),
  /** Native open dialog (create: save dialog, then an empty file is created unless one exists) for a SQLite database file; the path, or null when the user cancels. */
  pickSqliteFile: (create: boolean) =>
    invoke<string | null>("pick_sqlite_file", {
      create,
      title: t(create ? "common.dialog.sqliteNew" : "common.dialog.sqliteOpen"),
    }),
  /** The SSH server's host key fingerprint (SHA256:…), for the trust question. Nothing is trusted or logged in. */
  sshHostKey: (ssh: SshTunnel) => invoke<string>("ssh_host_key", { ssh }),
  /** Passphrase first (at least 8 characters), then a native save dialog and every folder and connection as JSON; the saved passwords go in encrypted with it. null when the user cancels. */
  exportConnections: (passphrase: string) =>
    invoke<ConnectionsExport | null>("export_connections", {
      passphrase,
      title: t("conn.export.title"),
    }),
  /** Native open dialog; the checked file as a preview (nothing is added), null when the user cancels. */
  importConnectionsPick: () =>
    invoke<ImportPreview | null>("import_connections_pick", {
      title: t("conn.import.title"),
    }),
  /** Adds what the preview showed; duplicates are skipped. With the file's passphrase the saved passwords go to the keyring too (a wrong one fails and adds nothing); null imports without passwords. */
  importConnections: (bundle: ConnectionBundle, passphrase: string | null) =>
    invoke<ImportReport>("import_connections", { bundle, passphrase }),
  /** Does the query write? Read from its text. */
  classifyWrite: (kind: Kind, query: string) =>
    invoke<boolean>("classify_write", { kind, query }),
  /** `classifyWrite` for every statement of a script in one call, answers in order. */
  classifyWrites: (kind: Kind, statements: string[]) =>
    invoke<boolean[]>("classify_writes", { kind, statements }),

  /** Sessions open lazily on first use; this opens one now. */
  connectSession: (id: string) => invoke<void>("connect_session", { id }),
  /** Drops the cached session and ends the connection's Redis streams. */
  closeSession: (id: string) => invoke<void>("close_session", { id }),
  /** Connections by session state (the tree marks them green or red). */
  openSessions: () => invoke<SessionStatus>("open_sessions"),
  /** Every change to the session states; resolves to the unsubscribe. */
  onSessions: (handler: (status: SessionStatus) => void) =>
    listen<SessionStatus>("sessions", (e) => handler(e.payload)),
  /** Query history. Recording is skipped on the backend while the connection's history is off. */
  historyRecord: (id: string, entries: HistoryEntry[]) =>
    invoke<void>("history_record", { id, entries }),
  /** Newest first, at most 1000. */
  historyList: (id: string) => invoke<HistoryEntry[]>("history_list", { id }),
  historyCount: (id: string) => invoke<number>("history_count", { id }),
  historyClear: (id: string) => invoke<void>("history_clear", { id }),
  /** The user's choice; null = never chose (default: on, off for Production). */
  historyEnabled: (id: string) =>
    invoke<boolean | null>("history_enabled", { id }),
  historySetEnabled: (id: string, enabled: boolean | null) =>
    invoke<void>("history_set_enabled", { id, enabled }),
  /** MySQL, SQLite or PostgreSQL tables, views and column types of a database, for completion. */
  schemaNames: (id: string, db: string) =>
    invoke<SchemaNames>("schema_names", { id, db }),
  listObjects: (id: string, path: string[]) =>
    invoke<ObjectNode[]>("list_objects", { id, path }),
  /** MySQL: runs the statements in order on one connection. A failed statement is an outcome, not a rejection. `requestId` names the run for `cancelQuery`. */
  executeScript: (
    id: string,
    requestId: string,
    statements: string[],
    database: string | null,
    options: ScriptOptions,
  ) =>
    invoke<ScriptResult>("execute_script", {
      id,
      requestId,
      statements,
      database,
      options,
    }).then((r) => {
      for (const o of r.outcomes) withMongoRows(o.result);
      return r;
    }),
  /** Stops the run `requestId` (KILL QUERY); false when it already finished. */
  cancelQuery: (id: string, requestId: string) =>
    invoke<boolean>("cancel_query", { id, requestId }),
  /** How many rows one MySQL SELECT returns in all (30 s limit on the server). `setup`: the query tab's kept session. */
  mysqlCountResult: (
    id: string,
    query: string,
    database: string | null,
    setup: SessionSetup,
  ) => invoke<number>("mysql_count_result", { id, query, database, setup }),
  /** How many rows one SQLite read statement returns in all (stopped after 30 s). `setup`: the query tab's kept session. */
  sqliteCountResult: (
    id: string,
    query: string,
    database: string | null,
    setup: SessionSetup,
  ) => invoke<number>("sqlite_count_result", { id, query, database, setup }),
  /** How many rows one PostgreSQL read statement returns in all (30 s limit on the server). `setup`: the query tab's schema and kept session. */
  postgresCountResult: (
    id: string,
    query: string,
    database: string | null,
    setup: SessionSetup,
  ) => invoke<number>("postgres_count_result", { id, query, database, setup }),

  // SQLite transfer. `schema` is `main` or an attached database, here and in the tools below.
  /** Writes a table or view to a file the user picks (null if they cancel). `cancelQuery(id, requestId)` stops it. */
  sqliteExportTable: (
    id: string,
    requestId: string,
    schema: string,
    table: string,
    format: ExportFormat,
  ) =>
    invoke<MysqlExportReport | null>("sqlite_export_table", {
      id,
      requestId,
      schema,
      table,
      format,
      title: t("common.dialog.exportTable"),
    }),
  /** Runs a read statement again and writes its whole result (up to a million rows) to a file the user picks (null if they cancel). `setup`: on the query tab's kept session. */
  sqliteExportQuery: (
    id: string,
    requestId: string,
    query: string,
    format: ResultFormat,
    setup: SessionSetup,
  ) =>
    invoke<ResultExportReport | null>("sqlite_export_query", {
      id,
      requestId,
      query,
      format,
      title: t("common.dialog.exportResult", { format: FORMAT_NAME[format] }),
      setup,
    }),
  /** Step one of a CSV import: the user picks the file; null if they cancel. */
  sqliteImportPick: (id: string, schema: string, table: string) =>
    invoke<ImportPick | null>("sqlite_import_pick", {
      id,
      schema,
      table,
      title: t("common.dialog.chooseCsv"),
    }),
  /** Step two: inserts the picked file (by token) in one transaction. Confirm with the user first. `cancelQuery(id, requestId)` stops it and rolls it back. */
  sqliteImportRun: (
    id: string,
    requestId: string,
    schema: string,
    table: string,
    token: string,
    options: ImportOptions,
  ) =>
    invoke<MysqlImportReport>("sqlite_import_run", {
      id,
      requestId,
      schema,
      table,
      token,
      options,
    }),

  // PostgreSQL table tools
  postgresTableDetails: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) =>
    invoke<PgTableDetails>("postgres_table_details", {
      id,
      database,
      schema,
      table,
    }),
  /** SQL for the editor: a template or the CREATE; nothing runs. */
  postgresGenerate: (
    id: string,
    database: string,
    schema: string,
    table: string,
    what: SqlTemplate,
  ) =>
    invoke<string>("postgres_generate", {
      id,
      database,
      schema,
      table,
      what,
    }),
  /** Exact count(*) of a table, view or materialized view; the server stops it after 30 s. */
  postgresCountRows: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) => invoke<number>("postgres_count_rows", { id, database, schema, table }),
  /** Confirm with the user (typed name) first. */
  postgresTruncateTable: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) =>
    invoke<void>("postgres_truncate_table", {
      id,
      database,
      schema,
      table,
    }),
  /** Drops a table, view, materialized view or foreign table. Confirm with the user (typed name) first. */
  postgresDropTable: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) => invoke<void>("postgres_drop_table", { id, database, schema, table }),
  postgresRenameTable: (
    id: string,
    database: string,
    schema: string,
    table: string,
    newName: string,
  ) =>
    invoke<void>("postgres_rename_table", {
      id,
      database,
      schema,
      table,
      newName,
    }),
  /** `cancelQuery(id, requestId)` stops it. */
  postgresRefreshMatview: (
    id: string,
    requestId: string,
    database: string,
    schema: string,
    name: string,
  ) =>
    invoke<void>("postgres_refresh_matview", {
      id,
      requestId,
      database,
      schema,
      name,
    }),

  // PostgreSQL server tools
  postgresServerInfo: (id: string) =>
    invoke<PgServerInfo>("postgres_server_info", { id }),
  /** Reads every database's files, so ask when the user looks, not on a timer. */
  postgresDatabaseSizes: (id: string) =>
    invoke<PgDatabaseSizes>("postgres_database_sizes", { id }),
  postgresActivity: (id: string) =>
    invoke<PgActivity>("postgres_activity", { id }),
  /** terminate: pg_terminate_backend (closes the connection) instead of pg_cancel_backend (stops its statement). Confirm with the user first. */
  postgresKill: (id: string, pid: number, terminate: boolean) =>
    invoke<void>("postgres_kill", { id, pid, terminate }),
  /** LISTEN on a connection of its own to `database`; channel names are used exactly as given. Read it with postgresListenPoll. */
  postgresListenStart: (
    id: string,
    database: string | null,
    channels: string[],
  ) => invoke<StreamStart>("postgres_listen_start", { id, database, channels }),
  /** Notifications after `since`; rejects with kind "notFound" once the listener was stopped. Not polling for 15 s ends it. */
  postgresListenPoll: (stream: string, since: number) =>
    invoke<PgNotifyPoll>("postgres_listen_poll", { stream, since }),
  postgresListenStop: (stream: string) =>
    invoke<void>("postgres_listen_stop", { stream }),
  /** NOTIFY via pg_notify; a production connection is confirmed first. */
  postgresNotify: (
    id: string,
    database: string | null,
    channel: string,
    payload: string,
  ) => invoke<void>("postgres_notify", { id, database, channel, payload }),

  // PostgreSQL roles and extensions

  postgresRoles: (id: string) => invoke<PgRoles>("postgres_roles", { id }),
  /** What the role may do on the server's databases and in `database` (null: the connection's). */
  postgresRolePrivileges: (id: string, role: string, database: string | null) =>
    invoke<PgRolePrivileges>("postgres_role_privileges", {
      id,
      role,
      database,
    }),
  /** The CREATE ROLE statement `postgresCreateRole` runs, password masked. Needs no connection. */
  postgresCreateRolePreview: (spec: PgNewRole) =>
    invoke<string>("postgres_create_role_preview", { spec }),
  postgresCreateRole: (id: string, spec: PgNewRole) =>
    invoke<void>("postgres_create_role", { id, spec }),
  postgresDropRole: (id: string, name: string) =>
    invoke<void>("postgres_drop_role", { id, name }),
  postgresExtensions: (id: string, database: string) =>
    invoke<PgExtensions>("postgres_extensions", { id, database }),
  /** `schema` null: the extension's default. */
  postgresCreateExtension: (
    id: string,
    database: string,
    name: string,
    schema: string | null,
  ) =>
    invoke<void>("postgres_create_extension", { id, database, name, schema }),
  postgresDropExtension: (id: string, database: string, name: string) =>
    invoke<void>("postgres_drop_extension", { id, database, name }),

  // PostgreSQL transfer
  /** Writes a table, view or materialized view to a file the user picks (null if they cancel). `cancelQuery(id, requestId)` stops it. */
  postgresExportTable: (
    id: string,
    requestId: string,
    database: string,
    schema: string,
    table: string,
    format: ExportFormat,
  ) =>
    invoke<MysqlExportReport | null>("postgres_export_table", {
      id,
      requestId,
      database,
      schema,
      table,
      format,
      title: t("common.dialog.exportTable"),
    }),
  /** Runs a read statement again and writes its whole result (up to a million rows) to a file the user picks (null if they cancel). */
  postgresExportQuery: (
    id: string,
    requestId: string,
    database: string | null,
    schema: string | null,
    query: string,
    format: ResultFormat,
  ) =>
    invoke<ResultExportReport | null>("postgres_export_query", {
      id,
      requestId,
      database,
      schema,
      query,
      format,
      title: t("common.dialog.exportResult", { format: FORMAT_NAME[format] }),
    }),
  /** Step one of a CSV import: the user picks the file; null if they cancel. */
  postgresImportPick: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) =>
    invoke<ImportPick | null>("postgres_import_pick", {
      id,
      database,
      schema,
      table,
      title: t("common.dialog.chooseCsv"),
    }),
  /** Step two: inserts the picked file (by token) in one transaction. Confirm with the user first. `cancelQuery(id, requestId)` stops it and rolls it back. */
  postgresImportRun: (
    id: string,
    requestId: string,
    database: string,
    schema: string,
    table: string,
    token: string,
    options: ImportOptions,
  ) =>
    invoke<MysqlImportReport>("postgres_import_run", {
      id,
      requestId,
      database,
      schema,
      table,
      token,
      options,
    }),

  // PostgreSQL result tools
  /** The row key and both directions of foreign keys of a PostgreSQL table, for the grid menu. */
  postgresTableKeys: (
    id: string,
    database: string,
    schema: string,
    table: string,
  ) =>
    invoke<TableKeys>("postgres_table_keys", {
      id,
      database,
      schema,
      table,
    }),
  /**
   * INSERT/UPDATE/DELETE statements for result rows, with PostgreSQL literals. `origin` is the
   * result's one origin table, else null (INSERT then uses a placeholder table name; UPDATE and
   * DELETE reject).
   */
  postgresRowSql: (
    id: string,
    statement: RowStatement,
    origin: PgOrigin | null,
    columns: RowColumn[],
    rows: unknown[][],
  ) =>
    invoke<string>("postgres_row_sql", {
      id,
      statement,
      origin,
      columns,
      rows,
    }),
  /** `SELECT * FROM schema.table WHERE … LIMIT n;` for filters and foreign key lookups. */
  postgresWhereSql: (
    schema: string,
    table: string,
    conditions: Condition[],
    limit: number,
  ) =>
    invoke<string>("postgres_where_sql", { schema, table, conditions, limit }),
  /** Whether the result of `query` can be edited as `schema.table`, and what its columns allow. */
  postgresEditInfo: (
    id: string,
    database: string,
    schema: string,
    table: string,
    query: string,
  ) =>
    invoke<PgEditInfo>("postgres_edit_info", {
      id,
      database,
      schema,
      table,
      query,
    }),
  /** The statements `postgresApplyEdits` runs, as text to review. Needs no connection. */
  postgresEditPreview: (schema: string, table: string, edits: MysqlRowEdit[]) =>
    invoke<string>("postgres_edit_preview", { schema, table, edits }),
  /** Applies edits of a result grid in one transaction; rejects, changing nothing, naming the failed row. */
  postgresApplyEdits: (
    id: string,
    database: string,
    schema: string,
    table: string,
    edits: MysqlRowEdit[],
  ) =>
    invoke<MysqlEditReport>("postgres_apply_edits", {
      id,
      database,
      schema,
      table,
      edits,
    }),

  // PostgreSQL session
  /** Like `executeScript` for a PostgreSQL query tab: `setup` names its default schema and whether it keeps its session. */
  postgresRunScript: (
    id: string,
    requestId: string,
    statements: string[],
    database: string | null,
    options: ScriptOptions,
    setup: SessionSetup,
  ) =>
    invoke<ScriptResult>("postgres_run_script", {
      id,
      requestId,
      statements,
      database,
      options,
      setup,
    }),
  /** Closes the connection the tab keeps, rolling back what it had open. */
  postgresEndSession: (id: string, tab: string) =>
    invoke<void>("postgres_end_session", { id, tab }),
  /** COMMIT or ROLLBACK on the connection the tab keeps; whether a transaction is still open. */
  postgresFinishSession: (id: string, tab: string, commit: boolean) =>
    invoke<boolean>("postgres_finish_session", { id, tab, commit }),

  // MySQL session
  /** Like `executeScript` for a MySQL query tab: `setup` says whether it keeps its session. */
  mysqlRunScript: (
    id: string,
    requestId: string,
    statements: string[],
    database: string | null,
    options: ScriptOptions,
    setup: SessionSetup,
  ) =>
    invoke<ScriptResult>("mysql_run_script", {
      id,
      requestId,
      statements,
      database,
      options,
      setup,
    }),
  /** Closes the connection the tab keeps, rolling back what it had open. */
  mysqlEndSession: (id: string, tab: string) =>
    invoke<void>("mysql_end_session", { id, tab }),
  /** COMMIT or ROLLBACK on the connection the tab keeps; whether a transaction is still open. */
  mysqlFinishSession: (id: string, tab: string, commit: boolean) =>
    invoke<boolean>("mysql_finish_session", { id, tab, commit }),

  // SQLite session
  /** Like `executeScript` for a SQLite query tab: `setup` says whether it keeps its session. */
  sqliteRunScript: (
    id: string,
    requestId: string,
    statements: string[],
    options: ScriptOptions,
    setup: SessionSetup,
  ) =>
    invoke<ScriptResult>("sqlite_run_script", {
      id,
      requestId,
      statements,
      options,
      setup,
    }),
  /** Closes the connection the tab keeps, rolling back what it had open. */
  sqliteEndSession: (id: string, tab: string) =>
    invoke<void>("sqlite_end_session", { id, tab }),
  /** COMMIT or ROLLBACK on the connection the tab keeps; whether a transaction is still open. */
  sqliteFinishSession: (id: string, tab: string, commit: boolean) =>
    invoke<boolean>("sqlite_finish_session", { id, tab, commit }),

  // PostgreSQL schema sync

  /** A schema's CREATE text (names unqualified) for the comparison tab. */
  postgresSchemaDdl: (id: string, database: string, schema: string) =>
    invoke<PgSchemaDdl>("postgres_schema_ddl", { id, database, schema }),
  /** A schema's tables, views and sequences as the sync reads them. */
  postgresSchemaModel: (id: string, database: string, schema: string) =>
    invoke<PgSchemaModel>("postgres_schema_model", { id, database, schema }),
  /** Every difference between A and B as items to tick. Needs no connection; runs nothing. */
  postgresSyncPlan: (a: PgSchemaModel, b: PgSchemaModel) =>
    invoke<PgSyncPlan>("postgres_sync_plan", { a, b }),
  /** The script that makes B like A for the items with these ids. Put it in an editor tab; never run it from here. */
  postgresSyncSql: (a: PgSchemaModel, b: PgSchemaModel, selected: string[]) =>
    invoke<string>("postgres_sync_sql", { a, b, selected }),
  /** Runs those items on B (id, `b.database`, `b.schema`) in one transaction, after reading B again: refuses when B is no longer what `b` says. Confirm the script with the user first. `cancelQuery(id, requestId)` stops it. */
  postgresSyncApply: (
    id: string,
    requestId: string,
    a: PgSchemaModel,
    b: PgSchemaModel,
    selected: string[],
  ) =>
    invoke<PgSyncReport>("postgres_sync_apply", {
      id,
      requestId,
      a,
      b,
      selected,
    }),

  // PostgreSQL dump and restore
  /** Schemas (with size estimates) of a database, for the dump options dialog. */
  postgresDumpPlan: (id: string, database: string) =>
    invoke<PgDumpPlan>("postgres_dump_plan", { id, database }),
  /** Opens a native save dialog and dumps `database` there as `options` say; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  postgresDump: (
    id: string,
    requestId: string,
    database: string,
    options: PgDumpOptions,
  ) =>
    invoke<PgDumpReport | null>("postgres_dump", {
      id,
      requestId,
      database,
      options,
      title: t("common.dialog.saveDump"),
    }),
  /** Opens a native file dialog and scans the chosen .sql file (nothing runs); null when the user cancels. */
  postgresRestorePick: () =>
    invoke<PgRestorePick | null>("postgres_restore_pick", {
      title: t("common.dialog.chooseSql"),
    }),
  /** Runs the picked file (by `token`) in `database`, or in a new database created first. Confirm with the user first. `cancelQuery(id, requestId)` stops it; the error then says at which statement. */
  postgresRestoreRun: (
    id: string,
    requestId: string,
    database: string,
    token: string,
    options: PgRestoreOptions,
  ) =>
    invoke<RestoreReport>("postgres_restore_run", {
      id,
      requestId,
      database,
      token,
      options,
    }),

  // SQLite database
  sqliteDatabaseInfo: (id: string, schema: string) =>
    invoke<SqliteDatabaseInfo>("sqlite_database_info", { id, schema }),
  /** `PRAGMA integrity_check`: ["ok"], or up to 100 problems. `cancelQuery(id, requestId)` stops it. */
  sqliteIntegrityCheck: (id: string, requestId: string, schema: string) =>
    invoke<string[]>("sqlite_integrity_check", { id, requestId, schema }),
  /** Confirm with the user first. `cancelQuery(id, requestId)` stops it; the file stays as it was. */
  sqliteVacuum: (id: string, requestId: string, schema: string) =>
    invoke<void>("sqlite_vacuum", { id, requestId, schema }),
  /** `PRAGMA optimize` over every table. Confirm with the user first. */
  sqliteOptimize: (id: string, requestId: string, schema: string) =>
    invoke<void>("sqlite_optimize", { id, requestId, schema }),
  /** Opens a native save dialog and copies the database's file there by VACUUM INTO; null when the user cancels. An existing file is replaced only when the copy is complete. `cancelQuery(id, requestId)` stops it. */
  sqliteBackup: (id: string, requestId: string, schema: string) =>
    invoke<SqliteBackupReport | null>("sqlite_backup", {
      id,
      requestId,
      schema,
      title: t("sqlitedb.backupDialog"),
    }),
  // SQLite dump and restore
  /** Opens a native save dialog and dumps the database there as `options` say; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  sqliteDump: (id: string, requestId: string, options: SqliteDumpOptions) =>
    invoke<DumpReport | null>("sqlite_dump", {
      id,
      requestId,
      options,
      title: t("common.dialog.saveDump"),
    }),
  /** The tables a dump writes, by name: a virtual table's own tables are left out. */
  sqliteDumpTables: (id: string) =>
    invoke<string[]>("sqlite_dump_tables", { id }),
  /** Opens a native file dialog and scans the chosen .sql file (nothing runs); null when the user cancels. The lists are PostgreSQL's. */
  sqliteRestorePick: () =>
    invoke<PgRestorePick | null>("sqlite_restore_pick", {
      title: t("common.dialog.chooseSql"),
    }),
  /** Runs the picked file (by `token`) in one transaction. Confirm with the user first. `cancelQuery(id, requestId)` stops it and rolls it back. */
  sqliteRestoreRun: (id: string, requestId: string, token: string) =>
    invoke<RestoreReport>("sqlite_restore_run", { id, requestId, token }),
  // SQLite table tools
  sqliteTableDetails: (id: string, schema: string, table: string) =>
    invoke<SqliteTableDetails>("sqlite_table_details", { id, schema, table }),
  /** SQL for the editor: a template or the CREATE; nothing runs. */
  sqliteGenerate: (
    id: string,
    schema: string,
    table: string,
    what: SqlTemplate,
  ) => invoke<string>("sqlite_generate", { id, schema, table, what }),
  /** Exact COUNT(*), stopped after 30 s. */
  sqliteCountRows: (id: string, schema: string, table: string) =>
    invoke<number>("sqlite_count_rows", { id, schema, table }),
  /** DELETE FROM the table. Confirm with the user (typed name) first. */
  sqliteEmptyTable: (id: string, schema: string, table: string) =>
    invoke<void>("sqlite_empty_table", { id, schema, table }),
  /** Drops a table or view. Confirm with the user (typed name) first. */
  sqliteDropTable: (id: string, schema: string, table: string) =>
    invoke<void>("sqlite_drop_table", { id, schema, table }),
  sqliteRenameTable: (
    id: string,
    schema: string,
    table: string,
    newName: string,
  ) => invoke<void>("sqlite_rename_table", { id, schema, table, newName }),
  /** The table's structure for the edit mode of Table info, with the stored SQL a rebuild needs. */
  sqliteTableDef: (id: string, schema: string, table: string) =>
    invoke<SqliteTableDef>("sqlite_table_def", { id, schema, table }),
  /** The statements that turn `current` into `desired`, warnings as SQL comments; nothing runs. */
  sqliteAlterPreview: (
    id: string,
    schema: string,
    table: string,
    current: SqliteTableDef,
    desired: SqliteTableDef,
  ) =>
    invoke<MysqlAlterPreview>("sqlite_alter_preview", {
      id,
      schema,
      table,
      current,
      desired,
    }),
  /** Runs them in one transaction; refused if the table changed since `current` was read. Confirm with the user first. */
  sqliteAlterApply: (
    id: string,
    schema: string,
    table: string,
    current: SqliteTableDef,
    desired: SqliteTableDef,
  ) =>
    invoke<void>("sqlite_alter_apply", {
      id,
      schema,
      table,
      current,
      desired,
    }),
  /** The CREATE TABLE and CREATE INDEX statements of a new table; nothing runs. */
  sqliteCreateTablePreview: (
    id: string,
    schema: string,
    table: string,
    def: SqliteTableDef,
  ) =>
    invoke<string>("sqlite_create_table_preview", { id, schema, table, def }),
  /** Creates the table. Confirm with the user first. */
  sqliteCreateTable: (
    id: string,
    schema: string,
    table: string,
    def: SqliteTableDef,
  ) => invoke<void>("sqlite_create_table", { id, schema, table, def }),
  // SQLite schema compare and sync
  /** A database's CREATE text (`main` or an attached one) for the comparison tab. */
  sqliteSchemaDdl: (id: string, schema: string) =>
    invoke<PgSchemaDdl>("sqlite_schema_ddl", { id, schema }),
  /** A database's tables, views and triggers as the sync reads them. */
  sqliteSchemaModel: (id: string, schema: string) =>
    invoke<SqliteSchemaModel>("sqlite_schema_model", { id, schema }),
  /** Every difference between A and B as items to tick. Needs no connection; runs nothing. */
  sqliteSyncPlan: (a: SqliteSchemaModel, b: SqliteSchemaModel) =>
    invoke<PgSyncPlan>("sqlite_sync_plan", { a, b }),
  /** The script that makes B like A for the items with these ids. Put it in an editor tab; never run it from here. */
  sqliteSyncSql: (
    a: SqliteSchemaModel,
    b: SqliteSchemaModel,
    selected: string[],
  ) => invoke<string>("sqlite_sync_sql", { a, b, selected }),
  /** Runs those items on B (id, `b.schema`) in one transaction, after reading B again: refuses when B is no longer what `b` says. Confirm the script with the user first. `cancelQuery(id, requestId)` stops it. */
  sqliteSyncApply: (
    id: string,
    requestId: string,
    a: SqliteSchemaModel,
    b: SqliteSchemaModel,
    selected: string[],
  ) =>
    invoke<PgSyncReport>("sqlite_sync_apply", {
      id,
      requestId,
      a,
      b,
      selected,
    }),
  // SQLite result tools
  /** The row key and both directions of foreign keys of a SQLite table, for the grid menu. */
  sqliteTableKeys: (id: string, table: string) =>
    invoke<TableKeys>("sqlite_table_keys", { id, table }),
  /**
   * INSERT/UPDATE/DELETE statements for result rows, with SQLite literals. `table` is the
   * result's one origin table, else null (INSERT then uses a placeholder table name; UPDATE and
   * DELETE reject).
   */
  sqliteRowSql: (
    id: string,
    statement: RowStatement,
    table: string | null,
    columns: RowColumn[],
    rows: unknown[][],
  ) =>
    invoke<string>("sqlite_row_sql", { id, statement, table, columns, rows }),
  /** `SELECT * FROM "table" WHERE … LIMIT n;` for filters and foreign key lookups. */
  sqliteWhereSql: (table: string, conditions: Condition[], limit: number) =>
    invoke<string>("sqlite_where_sql", { table, conditions, limit }),
  /** Whether the result of `query` can be edited as `table`, and what its columns allow. */
  sqliteEditInfo: (id: string, table: string, query: string) =>
    invoke<SqliteEditInfo>("sqlite_edit_info", { id, table, query }),
  /** The statements `sqliteApplyEdits` runs, as text to review. Needs no connection. */
  sqliteEditPreview: (table: string, edits: MysqlRowEdit[]) =>
    invoke<string>("sqlite_edit_preview", { table, edits }),
  /** Applies edits of a result grid in one transaction; rejects, changing nothing, naming the failed row. */
  sqliteApplyEdits: (id: string, table: string, edits: MysqlRowEdit[]) =>
    invoke<MysqlEditReport>("sqlite_apply_edits", { id, table, edits }),

  // MySQL tools

  /** Tables (with size estimates) and object counts of a database, for the dump options dialog. */
  mysqlDumpPlan: (id: string, database: string) =>
    invoke<DumpPlan>("mysql_dump_plan", { id, database }),
  /** Opens a native save dialog and dumps `database` there as `options` say; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  mysqlDump: (
    id: string,
    requestId: string,
    database: string,
    options: DumpOptions,
  ) =>
    invoke<DumpReport | null>("mysql_dump", {
      id,
      requestId,
      database,
      options,
      title: t("common.dialog.saveDump"),
    }),
  /** Opens a native file dialog and scans the chosen .sql file as a restore into `database` would see it (nothing runs); null when the user cancels. */
  mysqlRestorePick: (database: string) =>
    invoke<RestorePick | null>("mysql_restore_pick", {
      database,
      title: t("common.dialog.chooseSql"),
    }),
  /** Runs the picked file (by `token`) in `database`, or in a new database created first. Confirm with the user first. `cancelQuery(id, requestId)` stops it; the error then says at which statement. */
  mysqlRestoreRun: (
    id: string,
    requestId: string,
    database: string,
    token: string,
    options: RestoreOptions,
  ) =>
    invoke<RestoreReport>("mysql_restore_run", {
      id,
      requestId,
      database,
      token,
      options,
    }),
  /** CREATE statements of a database's tables and views, or of the one table or view `table` names, for the schema diff. */
  mysqlSchemaDdl: (id: string, database: string, table: string | null = null) =>
    invoke<MysqlSchemaDdl>("mysql_schema_ddl", { id, database, table }),
  /** A database's tables (columns, keys, foreign keys) and views as the schema sync reads them, or just `tables` of it. `withCreate` also reads each table's CREATE text: only the side new tables come from needs it. */
  mysqlSchemaDefs: (
    id: string,
    database: string,
    tables: string[] | null,
    withCreate: boolean,
  ) =>
    invoke<MysqlSchemaDefs>("mysql_schema_defs", {
      id,
      database,
      tables,
      withCreate,
    }),
  /** Every difference between A and B as items to tick, and the column pairs that could be renames. Needs no connection; runs nothing. */
  mysqlSyncPlan: (
    a: MysqlSchemaDefs,
    b: MysqlSchemaDefs,
    options: MysqlSyncOptions,
  ) => invoke<MysqlSyncPlan>("mysql_sync_plan", { a, b, options }),
  /** The script that makes B like A for the items with these ids. Put it in an editor tab; never run it from here. */
  mysqlSyncSql: (
    a: MysqlSchemaDefs,
    b: MysqlSchemaDefs,
    options: MysqlSyncOptions,
    selected: string[],
  ) => invoke<string>("mysql_sync_sql", { a, b, options, selected }),
  /** Runs those items on B (id, database) one statement at a time, after reading B again: refuses when B is no longer what `b` says. Confirm the script with the user first; the report says how far it got. `cancelQuery(id, requestId)` stops it. */
  mysqlSyncApply: (
    id: string,
    requestId: string,
    database: string,
    a: MysqlSchemaDefs,
    b: MysqlSchemaDefs,
    options: MysqlSyncOptions,
    selected: string[],
  ) =>
    invoke<MysqlSyncReport>("mysql_sync_apply", {
      id,
      requestId,
      database,
      a,
      b,
      options,
      selected,
    }),

  mysqlServerInfo: (id: string) =>
    invoke<ServerInfo>("mysql_server_info", { id }),
  mysqlProcesslist: (id: string) =>
    invoke<ProcessList>("mysql_processlist", { id }),
  /** connection: KILL CONNECTION (closes it) instead of KILL QUERY. Confirm with the user first. */
  mysqlKill: (id: string, processId: number, connection: boolean) =>
    invoke<void>("mysql_kill", { id, processId, connection }),
  /** Rejects when the account may not read mysql.user. */
  mysqlUsers: (id: string) => invoke<Users>("mysql_users", { id }),
  mysqlGrants: (id: string, user: string, host: string) =>
    invoke<Grants>("mysql_grants", { id, user, host }),
  /** The CREATE USER / GRANT statements `mysqlCreateUser` runs, password masked. Needs no connection. */
  mysqlCreateUserPreview: (spec: MysqlNewUser) =>
    invoke<string>("mysql_create_user_preview", { spec }),
  /** Creates the account and its grants; a failed GRANT removes the account again. */
  mysqlCreateUser: (id: string, spec: MysqlNewUser) =>
    invoke<void>("mysql_create_user", { id, spec }),
  mysqlCharsets: (id: string) => invoke<Charset[]>("mysql_charsets", { id }),
  mysqlCreateDatabase: (
    id: string,
    name: string,
    charset: string | null,
    collation: string | null,
  ) => invoke<void>("mysql_create_database", { id, name, charset, collation }),
  mysqlDatabaseInfo: (id: string, database: string) =>
    invoke<DatabaseInfo>("mysql_database_info", { id, database }),
  /** Confirm with the user (typed name) first. System schemas are refused. */
  mysqlDropDatabase: (id: string, database: string) =>
    invoke<void>("mysql_drop_database", { id, database }),
  /** The CREATE TABLE text `mysqlCreateTable` would run. Runs nothing. */
  mysqlCreateTablePreview: (
    id: string,
    database: string,
    table: string,
    def: MysqlTableDef,
  ) =>
    invoke<string>("mysql_create_table_preview", {
      id,
      database,
      table,
      def,
    }),
  /** Creates the table; one that exists already is the server's error. Confirm with the user (the preview) first. */
  mysqlCreateTable: (
    id: string,
    database: string,
    table: string,
    def: MysqlTableDef,
  ) => invoke<void>("mysql_create_table", { id, database, table, def }),
  /** A statement for the editor; `?` marks the values to fill in. */
  mysqlGenerate: (
    id: string,
    database: string,
    table: string,
    what: SqlTemplate,
  ) => invoke<string>("mysql_generate", { id, database, table, what }),
  mariadbCreateSequence: (
    id: string,
    database: string,
    sequence: NewSequence,
  ) => invoke<void>("mariadb_create_sequence", { id, database, sequence }),
  /** Makes `next` the number the sequence gives next. */
  mariadbRestartSequence: (
    id: string,
    database: string,
    name: string,
    next: string,
  ) => invoke<void>("mariadb_restart_sequence", { id, database, name, next }),
  /** The query that lists every version of the rows of a system-versioned table. Runs nothing. */
  mariadbHistorySql: (id: string, database: string, table: string) =>
    invoke<string>("mariadb_history_sql", { id, database, table }),
  mysqlTableDetails: (id: string, database: string, table: string) =>
    invoke<TableDetails>("mysql_table_details", { id, database, table }),
  mysqlTableKeys: (id: string, database: string, table: string) =>
    invoke<TableKeys>("mysql_table_keys", { id, database, table }),
  /** The table's structure as the edit mode of Table info works on it. Rejects for views and system schemas. */
  mysqlTableDef: (id: string, database: string, table: string) =>
    invoke<MysqlTableDef>("mysql_table_def", { id, database, table }),
  /** The ALTER TABLE text `mysqlAlterApply` would run (warnings as SQL comments); empty `sql` when nothing changes. Runs nothing. */
  mysqlAlterPreview: (
    id: string,
    database: string,
    table: string,
    current: MysqlTableDef,
    desired: MysqlTableDef,
  ) =>
    invoke<MysqlAlterPreview>("mysql_alter_preview", {
      id,
      database,
      table,
      current,
      desired,
    }),
  /** Alters the table; rejects when it changed since `current` was read. Confirm with the user (the preview, typed name for destructive changes) first. */
  mysqlAlterApply: (
    id: string,
    database: string,
    table: string,
    current: MysqlTableDef,
    desired: MysqlTableDef,
  ) =>
    invoke<void>("mysql_alter_apply", {
      id,
      database,
      table,
      current,
      desired,
    }),
  /** Exact COUNT(*); a full scan. */
  mysqlCountRows: (id: string, database: string, table: string) =>
    invoke<number>("mysql_count_rows", { id, database, table }),
  /** Confirm with the user (typed name) first. */
  mysqlTruncateTable: (id: string, database: string, table: string) =>
    invoke<void>("mysql_truncate_table", { id, database, table }),
  /** Drops a table or a view. Confirm with the user (typed name) first. */
  mysqlDropTable: (id: string, database: string, table: string) =>
    invoke<void>("mysql_drop_table", { id, database, table }),
  mysqlRenameTable: (
    id: string,
    database: string,
    table: string,
    newName: string,
  ) => invoke<void>("mysql_rename_table", { id, database, table, newName }),
  /** Opens a native save dialog and streams the table there; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  mysqlExportTable: (
    id: string,
    requestId: string,
    database: string,
    table: string,
    format: ExportFormat,
  ) =>
    invoke<MysqlExportReport | null>("mysql_export_table", {
      id,
      requestId,
      database,
      table,
      format,
      title: t("common.dialog.exportTable"),
    }),
  /** Runs the statement of a result again and streams all its rows to a native save dialog's file; null when the user cancels. `cancelQuery(id, requestId)` stops it. `setup`: on the query tab's kept session. */
  mysqlExportQuery: (
    id: string,
    requestId: string,
    database: string | null,
    query: string,
    format: ResultFormat,
    setup: SessionSetup,
  ) =>
    invoke<ResultExportReport | null>("mysql_export_query", {
      id,
      requestId,
      database,
      query,
      format,
      title: t("common.dialog.exportResult", { format: FORMAT_NAME[format] }),
      setup,
    }),
  /** Opens a native file dialog; null when the user cancels. Step one of a CSV import. */
  mysqlImportPick: (id: string, database: string, table: string) =>
    invoke<ImportPick | null>("mysql_import_pick", {
      id,
      database,
      table,
      title: t("common.dialog.chooseCsv"),
    }),
  /** Step two: inserts the picked file (by token) in one transaction. Confirm with the user first. `cancelQuery(id, requestId)` stops it and rolls it back. */
  mysqlImportRun: (
    id: string,
    requestId: string,
    database: string,
    table: string,
    token: string,
    options: ImportOptions,
  ) =>
    invoke<MysqlImportReport>("mysql_import_run", {
      id,
      requestId,
      database,
      table,
      token,
      options,
    }),
  /**
   * INSERT/UPDATE/DELETE text for result rows. database/table: the result's one origin table, or
   * null (INSERT then uses a placeholder table name; UPDATE and DELETE reject).
   */
  mysqlRowSql: (
    id: string,
    statement: RowStatement,
    database: string | null,
    table: string | null,
    columns: RowColumn[],
    rows: unknown[][],
  ) =>
    invoke<string>("mysql_row_sql", {
      id,
      statement,
      database,
      table,
      columns,
      rows,
    }),
  /** `SELECT * FROM database.table WHERE … LIMIT n;` for filters and foreign key lookups. */
  mysqlWhereSql: (
    database: string,
    table: string,
    conditions: Condition[],
    limit: number,
  ) =>
    invoke<string>("mysql_where_sql", { database, table, conditions, limit }),
  /** The statements `mysqlApplyEdits` runs, as text to review. Needs no connection. */
  mysqlEditPreview: (database: string, table: string, edits: MysqlRowEdit[]) =>
    invoke<string>("mysql_edit_preview", { database, table, edits }),
  /** Applies edits of a result grid in one transaction; rejects, changing nothing, naming the failed row. */
  mysqlApplyEdits: (
    id: string,
    database: string,
    table: string,
    edits: MysqlRowEdit[],
  ) =>
    invoke<MysqlEditReport>("mysql_apply_edits", {
      id,
      database,
      table,
      edits,
    }),

  // MongoDB tools

  mongoServerStatus: (id: string) =>
    invoke<MongoServerStatus>("mongo_server_status", { id }),
  /** The machine behind the server; null without the hostInfo privilege. Does not change while the server runs. */
  mongoHostInfo: (id: string) =>
    invoke<MongoHostInfo | null>("mongo_host_info", { id }),
  /** all: include idle connections, idle sessions and system operations. */
  mongoCurrentOp: (id: string, all: boolean) =>
    invoke<MongoCurrentOps>("mongo_current_op", { id, all }),
  /** op: an opid from mongoCurrentOp. */
  mongoKillOp: (id: string, op: number | string) =>
    invoke<void>("mongo_kill_op", { id, op }),
  mongoUsers: (id: string, db: string) =>
    invoke<MongoUser[]>("mongo_users", { id, db }),
  /** Names of the custom roles defined in `db`. */
  mongoRoles: (id: string, db: string) =>
    invoke<string[]>("mongo_roles", { id, db }),
  /** The createUser command mongoCreateUser runs, with the password masked. Needs no connection. */
  mongoCreateUserPreview: (spec: MongoNewUser) =>
    invoke<string>("mongo_create_user_preview", { spec }),
  /** Rejects with kind "invalid" when the user exists. */
  mongoCreateUser: (id: string, spec: MongoNewUser) =>
    invoke<void>("mongo_create_user", { id, spec }),
  /** MongoDB makes the database with its first collection. */
  mongoCreateDatabase: (id: string, db: string, collection: string) =>
    invoke<void>("mongo_create_database", { id, db, collection }),
  mongoCreateCollection: (
    id: string,
    db: string,
    name: string,
    options: MongoCollectionOptions,
  ) => invoke<void>("mongo_create_collection", { id, db, name, options }),
  mongoDbStats: (id: string, db: string) =>
    invoke<MongoStats>("mongo_db_stats", { id, db }),
  /** Rejects with kind "invalid" for admin, local and config. */
  mongoDropDatabase: (id: string, db: string) =>
    invoke<void>("mongo_drop_database", { id, db }),
  mongoDropCollection: (id: string, db: string, collection: string) =>
    invoke<void>("mongo_drop_collection", { id, db, collection }),
  /** Deletes every document, keeping indexes and validator; resolves to how many were deleted. */
  mongoEmptyCollection: (id: string, db: string, collection: string) =>
    invoke<number>("mongo_empty_collection", { id, db, collection }),
  /** Fails when `to` exists. */
  mongoRenameCollection: (id: string, db: string, from: string, to: string) =>
    invoke<void>("mongo_rename_collection", { id, db, from, to }),
  /** Copies documents, indexes and create-time options; fails when `to` exists. `cancelQuery(id, requestId)` stops it. */
  mongoDuplicateCollection: (
    id: string,
    requestId: string,
    db: string,
    from: string,
    to: string,
  ) =>
    invoke<MongoDuplicateReport>("mongo_duplicate_collection", {
      id,
      requestId,
      db,
      from,
      to,
    }),
  mongoCollectionStats: (id: string, db: string, collection: string) =>
    invoke<MongoStats>("mongo_collection_stats", { id, db, collection }),
  mongoListIndexes: (id: string, db: string, collection: string) =>
    invoke<MongoIndex[]>("mongo_list_indexes", { id, db, collection }),
  /** Resolves to the new index's name. */
  mongoCreateIndex: (
    id: string,
    db: string,
    collection: string,
    spec: MongoIndexSpec,
  ) => invoke<string>("mongo_create_index", { id, db, collection, spec }),
  /** Rejects with kind "invalid" for the _id index. */
  mongoDropIndex: (id: string, db: string, collection: string, name: string) =>
    invoke<void>("mongo_drop_index", { id, db, collection, name }),
  /** sample: documents to inspect; null = 1000 (at most 10000). Paths and types only, never values. */
  mongoSchemaAnalysis: (
    id: string,
    db: string,
    collection: string,
    sample: number | null,
  ) =>
    invoke<MongoSchema>("mongo_schema_analysis", {
      id,
      db,
      collection,
      sample,
    }),
  mongoGetValidation: (id: string, db: string, collection: string) =>
    invoke<MongoValidation>("mongo_get_validation", { id, db, collection }),
  mongoSetValidation: (
    id: string,
    db: string,
    collection: string,
    validation: MongoValidation,
  ) => invoke<void>("mongo_set_validation", { id, db, collection, validation }),
  /** Opens a native save dialog and streams the collection there; null when the user cancels. */
  mongoExportCollection: (
    id: string,
    requestId: string,
    db: string,
    collection: string,
    format: MongoExportFormat,
  ) =>
    invoke<MongoExportReport | null>("mongo_export_collection", {
      id,
      requestId,
      db,
      collection,
      format,
      title: t("common.dialog.exportAs", { format: FORMAT_NAME[format] }),
    }),
  /** Runs the find/aggregate of a result again and streams all its documents to a native save dialog's file; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  mongoExportQuery: (
    id: string,
    requestId: string,
    db: string,
    query: string,
    format: ResultFormat,
  ) =>
    invoke<ResultExportReport | null>("mongo_export_query", {
      id,
      requestId,
      db,
      query,
      format,
      title: t("common.dialog.exportResult", { format: FORMAT_NAME[format] }),
    }),
  /** Opens a native save dialog and streams every collection into one JSON file; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  mongoExportDatabase: (id: string, requestId: string, db: string) =>
    invoke<MongoExportReport | null>("mongo_export_database", {
      id,
      requestId,
      db,
      title: t("common.dialog.exportDatabase"),
    }),
  /** Opens a native file dialog and inserts its documents into `collection`; null when the user cancels. `cancelQuery(id, requestId)` stops it. */
  mongoImport: (
    id: string,
    requestId: string,
    db: string,
    collection: string,
    format: MongoImportFormat,
  ) =>
    invoke<MongoImportReport | null>("mongo_import", {
      id,
      requestId,
      db,
      collection,
      format,
      title: t(
        format === "json"
          ? "common.dialog.importJson"
          : "common.dialog.importCsv",
      ),
    }),
  /**
   * Applies edits of a find result one document at a time, by `_id`. Nothing changes when an `_id`
   * is gone; a failing edit stops the rest, and the error says how many went in.
   */
  mongoApplyEdits: (
    id: string,
    db: string,
    collection: string,
    edits: MongoDocumentEdit[],
  ) =>
    invoke<MongoEditReport>("mongo_apply_edits", {
      id,
      db,
      collection,
      edits,
    }),
  /** Extended JSON text, relaxed or canonical, as one canonical Extended JSON document. */
  mongoParseDocument: (text: string) =>
    invoke<Record<string, unknown>>("mongo_parse_document", { text }),

  // Redis keys and tools

  /** The keys of a database, and whether the list stops short of them all. filter: substring or glob. */
  redisListKeys: (id: string, db: string, filter: string | null) =>
    invoke<KeyList>("redis_list_keys", { id, db, filter }),
  /** Rejects with kind "notFound" when the key is gone. */
  redisKeyInfo: (id: string, db: string, key: string) =>
    invoke<KeyInfo>("redis_key_info", { id, db, key }),
  /** cursor "0" starts over. filter: substring or glob, applied by the server to hash fields and (sorted) set members. */
  redisKeyPage: (
    id: string,
    db: string,
    key: string,
    cursor: string,
    count: number,
    filter: string | null,
  ) =>
    invoke<KeyPage>("redis_key_page", { id, db, key, cursor, count, filter }),
  redisKeyEdit: (id: string, db: string, key: string, edit: KeyEdit) =>
    invoke<void>("redis_key_edit", { id, db, key, edit }),
  /** values: one stringSet/jsonSet/streamAdd, or rows of one adding edit (hashSet, listPush, setAdd, zsetAdd) written by one command. Rejects with kind "invalid" when the key exists. */
  redisKeyCreate: (
    id: string,
    db: string,
    key: string,
    values: KeyEdit[],
    ttlMs: number | null,
  ) => invoke<void>("redis_key_create", { id, db, key, values, ttlMs }),
  /** Reads a command line like `execute` does, without running it. */
  redisCommandInfo: (query: string) =>
    invoke<CommandInfo>("redis_command_info", { query }),
  /**
   * One command line of the Redis CLI, the reply with its RESP type. Whole-collection
   * reads come back a page at a time; `cursor` (a page's `more`) fetches the next.
   */
  redisCli: (
    id: string,
    line: string,
    db: string | null,
    cursor: string | null = null,
  ) => invoke<CliOutput>("redis_cli", { id, line, db, cursor }),
  /** The commands the CLI's completion offers; empty when the server does not tell (before 7.0, ACL). */
  redisCommandDocs: (id: string) =>
    invoke<CommandDoc[]>("redis_command_docs", { id }),

  // Redis tools. Every `db` is the database number as a string.

  redisInfo: (id: string) => invoke<InfoSection[]>("redis_info", { id }),
  redisSlowlog: (id: string) => invoke<SlowlogPage>("redis_slowlog", { id }),
  redisSlowlogReset: (id: string) =>
    invoke<void>("redis_slowlog_reset", { id }),
  redisClients: (id: string) => invoke<ClientsPage>("redis_clients", { id }),
  /** Returns how many connections were closed. */
  redisClientKill: (id: string, clientId: number) =>
    invoke<number>("redis_client_kill", { id, clientId }),
  redisPubsubChannels: (id: string, pattern: string | null) =>
    invoke<PubsubChannels>("redis_pubsub_channels", { id, pattern }),
  /** Returns how many subscribers received the message. */
  redisPublish: (id: string, channel: string, message: string) =>
    invoke<number>("redis_publish", { id, channel, message }),
  /** MONITOR on its own connection; stops itself at 5000 lines or 30 s. Read it with redisStreamPoll. */
  redisMonitorStart: (id: string) =>
    invoke<StreamStart>("redis_monitor_start", { id }),
  /** SUBSCRIBE / PSUBSCRIBE on its own connection. Read it with redisStreamPoll. */
  redisSubscribeStart: (id: string, channels: string[], patterns: string[]) =>
    invoke<StreamStart>("redis_subscribe_start", { id, channels, patterns }),
  /** Lines after `since`; rejects with kind "notFound" once the stream was stopped. Not polling for 15 s ends the stream. */
  redisStreamPoll: (stream: string, since: number) =>
    invoke<StreamPoll>("redis_stream_poll", { stream, since }),
  redisStreamStop: (stream: string) =>
    invoke<void>("redis_stream_stop", { stream }),
  redisDbSize: (id: string, db: string) =>
    invoke<number>("redis_db_size", { id, db }),
  redisFlushDb: (id: string, db: string) =>
    invoke<void>("redis_flush_db", { id, db }),
  /** Opens a native save dialog and writes the keys under `prefix` (all when null) there; null when the user cancels. */
  redisExport: (id: string, db: string, prefix: string | null) =>
    invoke<RedisExportReport | null>("redis_export", {
      id,
      db,
      prefix,
      title: t("common.dialog.exportKeys"),
    }),
  /** Opens a native file dialog and loads the chosen export; null when the user cancels. */
  redisImport: (id: string, db: string, overwrite: boolean) =>
    invoke<RedisImportReport | null>("redis_import", {
      id,
      db,
      overwrite,
      title: t("common.dialog.chooseExport"),
    }),
  /** `prefix` ends with ":" (a folder); "" counts the whole database. */
  redisCountKeys: (id: string, db: string, prefix: string) =>
    invoke<KeyCount>("redis_count_keys", { id, db, prefix }),
  redisDeleteKeys: (id: string, db: string, prefix: string) =>
    invoke<BulkReport>("redis_delete_keys", { id, db, prefix }),
  /** ttlSecs null removes the TTL (PERSIST). */
  redisExpireKeys: (
    id: string,
    db: string,
    prefix: string,
    ttlSecs: number | null,
  ) => invoke<BulkReport>("redis_expire_keys", { id, db, prefix, ttlSecs }),
  redisMemoryKeys: (id: string, db: string, prefix: string) =>
    invoke<MemoryReport>("redis_memory_keys", { id, db, prefix }),
  /** Starts a sampled memory scan of one database; read it with redisMemPoll. */
  redisMemStart: (id: string, db: string, sample: number) =>
    invoke<RedisMemStart>("redis_mem_start", { id, db, sample }),
  /** Progress, and the report once the scan ended. Reading keeps the scan alive. */
  redisMemPoll: (job: string) =>
    invoke<RedisMemPoll>("redis_mem_poll", { job }),
  /** The scan ends after its current page; poll for what it found. */
  redisMemStop: (job: string) => invoke<void>("redis_mem_stop", { job }),
  /** Rejects with kind "invalid" when `to` exists and `overwrite` is false. */
  redisKeyRename: (
    id: string,
    db: string,
    key: string,
    to: string,
    overwrite: boolean,
  ) => invoke<void>("redis_key_rename", { id, db, key, to, overwrite }),
  redisKeyCopy: (
    id: string,
    db: string,
    key: string,
    toDb: string,
    to: string,
    replace: boolean,
  ) => invoke<void>("redis_key_copy", { id, db, key, toDb, to, replace }),
  redisKeyMove: (id: string, db: string, key: string, toDb: string) =>
    invoke<void>("redis_key_move", { id, db, key, toDb }),
  redisKeyStats: (id: string, db: string, key: string) =>
    invoke<KeyStats>("redis_key_stats", { id, db, key }),
  /** Commands that recreate the key; nothing is written. */
  redisKeyScript: (id: string, db: string, key: string) =>
    invoke<KeyScript>("redis_key_script", { id, db, key }),
  /** DUMP here, RESTORE on `target.connId` (may be this connection). */
  redisKeyCopyTo: (id: string, db: string, key: string, target: CopyTarget) =>
    invoke<void>("redis_key_copy_to", { id, db, key, target }),

  getAiSettings: () => invoke<AiSettings>("get_ai_settings"),
  /** apiKey: null keeps the stored key, "" clears it. */
  saveAiSettings: (settings: AiSettings, apiKey: string | null) =>
    invoke<void>("save_ai_settings", { settings, apiKey }),
  /** One chat turn: the answer streams to `onChunk` as it comes, then resolves cleaned up (queries in fenced code blocks). `aiCancel(requestId)` stops it; it then resolves with what came so far. */
  aiChat: (
    id: string,
    requestId: string,
    message: string,
    database: string | null,
    onChunk: (chunk: AiChunk) => void,
  ) => {
    const channel = new Channel<AiChunk>();
    channel.onmessage = onChunk;
    return invoke<AiReply>("ai_chat", {
      id,
      requestId,
      message,
      database,
      onChunk: channel,
    });
  },
  /** Stops an `aiChat` answer; false when it already ended. */
  aiCancel: (requestId: string) => invoke<boolean>("ai_cancel", { requestId }),
  /** New chat: forgets the connection's chat and restarts the agent, so an updated agent takes effect. */
  aiReset: (id: string) => invoke<void>("ai_reset", { id }),
  /** The running ACP agent's name and version; null when none runs. */
  aiAgentInfo: () => invoke<string | null>("ai_agent_info"),
  /** Runs a query the user approved on a Run card; the outcome also goes to the AI next turn. `cancelQuery(id, requestId)` stops it (not on Redis); it then resolves to null. */
  aiRun: (
    id: string,
    requestId: string,
    query: string,
    database: string | null,
  ) =>
    invoke<QueryResult | null>("ai_run", {
      id,
      requestId,
      query,
      database,
    }).then(withMongoRows),
  /** Checks unsaved settings without spending tokens; resolves to a status line. apiKey: null uses the stored key. */
  aiTest: (settings: AiSettings, apiKey: string | null) =>
    invoke<string>("ai_test", { settings, apiKey }),
  /** The ACP agent's models; null for the HTTP API or an agent without a model option. Starts the agent without prompting it. */
  aiModels: () => invoke<AcpModelChoice | null>("ai_models"),
  /** Picks the ACP agent's model ("" = its default); open chats switch to it. */
  aiSetModel: (model: string) => invoke<void>("ai_set_model", { model }),
  /** Whether a Run card's result values go to the AI (Production connections never send them). */
  aiSetSendResults: (send: boolean) =>
    invoke<void>("ai_set_send_results", { send }),

  /** The running version and a newer release found or downloaded, if any. */
  updateStatus: () => invoke<UpdateStatus>("update_status"),
  /** Checks now; it does not download. */
  updateCheck: () => invoke<UpdateStatus>("update_check"),
  /** Downloads and verifies the release a check found; resolves once it is ready to install. */
  updateDownload: () => invoke<UpdateStatus>("update_download"),
  /** Installs the downloaded release and restarts the app: it settles only on failure. */
  updateInstall: () => invoke<void>("update_install"),
  /** Release builds check after start and hourly; this hears a newer release once, when it is found. */
  onUpdate: (handler: (version: string) => void) =>
    listen<string>("update", (e) => handler(e.payload)),

  appInfo: () => invoke<AppInfo>("app_info"),
  /** Opens one of About's pages in the default browser. */
  openLink: (link: AboutLink) => invoke<void>("open_link", { link }),
  /** Opens the folder of connections, settings and history in the file manager. */
  openDataDir: () => invoke<void>("open_data_dir"),
};
