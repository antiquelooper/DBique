// TS mirrors of the Rust IPC types (serde camelCase). Change both sides in the same commit.

export type Kind =
  | "mysql"
  | "mariadb"
  | "mongodb"
  | "redis"
  | "sqlite"
  | "postgres";

export interface Folder {
  /** Empty string = new folder; the backend assigns a UUID. */
  id: string;
  name: string;
  parentId: string | null;
}

/** How the SSH tunnel logs in; the password or key passphrase is a keyring secret, not a field here. */
export type SshAuth = "password" | "key";

/** A connection reached through an SSH bastion. */
export interface SshTunnel {
  host: string;
  port: number;
  username: string;
  auth: SshAuth;
  /** Private key file for auth "key": only the path is stored. */
  keyPath: string | null;
  /** Refuse a server whose host key is not `hostKey`. */
  verifyHostKey: boolean;
  /** The trusted host key, `SHA256:<base64>`, set when the user trusts it. */
  hostKey: string | null;
}

export interface Connection {
  /** Empty string = new connection; the backend assigns a UUID. */
  id: string;
  name: string;
  folderId: string | null;
  kind: Kind;
  host: string;
  port: number;
  username: string | null;
  /** MySQL schema, PostgreSQL database, MongoDB database, or Redis db index as a string. */
  database: string | null;
  tls: boolean;
  /** PEM file of the CA that signs the server certificate; absent or null: the default roots. */
  tlsCaFile?: string | null;
  /** Accept any server certificate and host name. Absent: false. */
  tlsSkipVerify?: boolean;
  /** MongoDB only: use mongodb+srv://. */
  srv: boolean;
  /** Writes ask first, a PROD tag marks it and a red dot its tabs, MONITOR is refused. Panels refresh at most every 10 s. */
  production: boolean;
  /** The backend refuses writes. */
  readOnly: boolean;
  ssh: SshTunnel | null;
  /** MongoDB only: the database the user was created in (the login's authSource). Empty or absent: `admin`. */
  authDatabase?: string | null;
  /** SQLite only: absolute path of the database file. */
  file?: string | null;
  /** SQLite only: files attached in this order each time the connection opens. Absent: none. */
  attached?: AttachedDb[];
}

/** A file a SQLite connection attaches under `schema`. */
export interface AttachedDb {
  /** Absolute path. */
  file: string;
  schema: string;
}

/** Which secrets of a connection are in the keyring. */
export interface ConnectionSecrets {
  password: boolean;
  ssh: boolean;
}

/** The saved passwords of an export file, encrypted with the export passphrase. Opaque here: it only travels with the bundle. */
export interface SealedSecrets {
  kdf: string;
  iterations: number;
  salt: string;
  nonce: string;
  data: string;
}

/** The export/import file: secrets only as ciphertext in `secrets`. */
export interface ConnectionBundle {
  dbique: number;
  folders: Folder[];
  connections: Connection[];
  secrets?: SealedSecrets;
}

export interface ConnectionsExport {
  path: string;
  folders: number;
  connections: number;
}

export interface ImportItem {
  name: string;
  kind: Kind;
  host: string;
  port: number;
  /** SQLite only: the database file (`host` is empty and `port` 0). */
  file?: string;
  /** Same name and address (host and port, or SQLite file) as an existing connection: skipped. */
  duplicate: boolean;
}

/** What importing a file would do; `bundle` goes back to `importConnections`. */
export interface ImportPreview {
  bundle: ConnectionBundle;
  items: ImportItem[];
  /** Folders that do not exist yet; the others are reused. */
  newFolders: number;
  /** The file carries encrypted passwords: ask for the passphrase. */
  hasSecrets: boolean;
}

export interface ImportReport {
  added: number;
  skipped: number;
  foldersAdded: number;
  /** Created connections whose saved passwords came back from the file. */
  secretsRestored: number;
  /** Created connections imported without their saved passwords: the file's server for them is not the one the passwords were saved for. */
  secretsRejected: number;
}

export interface Tree {
  folders: Folder[];
  connections: Connection[];
}

export type ObjectKind = "database" | "schema" | "table" | "collection" | "key";

/** Connection ids by session state (`SessionStatus` in lib.rs). `failed`: the last contact with the server failed. */
export interface SessionStatus {
  connected: string[];
  failed: string[];
}

/** `update_status`/`update_check`/`update_download`: `available` is a newer release not downloaded
 * yet, `ready` one downloaded and ready to install. */
export interface UpdateStatus {
  current: string;
  available: string | null;
  ready: string | null;
  /** When a check last reached the server (Unix ms); null before the first one. */
  checkedAt: number | null;
}

/** Settings > About: what is running and where its files are. */
export interface AppInfo {
  version: string;
  /** OS and CPU architecture, e.g. `windows x86_64`. */
  os: string;
  webview: string | null;
  dataDir: string;
}

/** The pages Settings > About can open; the backend owns the URLs. */
export type AboutLink =
  | "repo"
  | "releaseNotes"
  | "newIssue"
  | "manual"
  | "manualEn";

export interface ObjectNode {
  name: string;
  /** Path to pass back to listObjects to expand this node, e.g. ["app"] or ["app", "users"] (PostgreSQL: ["app", "public", "users"]). */
  path: string[];
  kind: ObjectKind;
  /** True when the node has no children (tables, collections, keys). */
  leaf: boolean;
  /** MySQL and SQLite: "view" for a view, "sequence" for a MariaDB sequence, "versioned" for a MariaDB table that keeps its old rows; PostgreSQL also "matview" and "foreign" (foreign table). Redis: a key's type ("hash", "ReJSON-RL", …) or a database's key count. */
  meta: string | null;
}

export interface QueryResult {
  columns: string[];
  rows: unknown[][];
  /** Rows affected by INSERT/UPDATE/DELETE, else null. */
  affected: number | null;
  /** True when the row cap was hit. */
  truncated: boolean;
  elapsedMs: number;
  /** MongoDB only: result documents as canonical Extended JSON ({"$oid": …}, {"$numberLong": …}, …). The backend sends these alone; `api` fills `rows` from them (`mongoRows`). */
  documents: unknown[] | null;
  /** MySQL and SQLite: where each column comes from (null for statements without a result set). */
  sources: ColumnSource[] | null;
  /** Set when the server fetched only one page of the statement's rows. */
  paging: Paging | null;
  /** MongoDB only: what the statement ran as. */
  mongo?: MongoMeta | null;
}

/** What a MongoDB statement ran as, so the result tools read one query whatever syntax it was written in. */
export interface MongoMeta {
  /** The database it ran in. */
  database: string;
  /** A find or aggregate: its command document as canonical Extended JSON. */
  command: unknown;
  /** `use <db>`: the database the tab continues in. */
  select: string | null;
}

/** Which page of a statement's rows a result holds; `rows` is that page only. */
export interface Paging {
  /** 0-based. */
  page: number;
  pageSize: number;
  /** Rows exist after this page. */
  hasMore: boolean;
  /** All rows, once the server knows (the last page; `Count` asks for it). */
  total: number | null;
  /** MongoDB: `estimate` is `~N`, `atLeast` is `N+`. Absent: exact. */
  totalKind?: "estimate" | "atLeast";
}

// Running the editor's text

export interface ScriptOptions {
  /** After a failed statement go on instead of stopping. */
  continueOnError: boolean;
  /** Rows per page of a row-returning statement. */
  pageSize: number;
  /** 0-based page of every statement of the call. */
  page: number;
}

/** What one statement of a run did. */
export interface StatementOutcome {
  status: "ok" | "error" | "cancelled";
  elapsedMs: number;
  /** `ok` only; past the cap of kept result sets its rows are dropped (`dropped`). */
  result: QueryResult | null;
  /** Rows the statement returned, for the log. */
  rows: number;
  dropped: boolean;
  /** `error` only. */
  error: AppError | null;
  /** PostgreSQL: what the server reported while it ran (also when it failed), at most 100. Absent: nothing. */
  notices?: Notice[];
  /** PostgreSQL: how many more notices it reported past those in `notices`. Absent: none. */
  noticesDropped?: number;
}

export interface ScriptResult {
  /** The statements that ran, in order; fewer than asked when the run stopped early. */
  outcomes: StatementOutcome[];
  /** Stop was pressed. */
  cancelled: boolean;
  /** SQLite and PostgreSQL: a transaction was still open when the script ended (or a failed or stopped statement ended it) and was rolled back. Absent: none was. */
  rolledBack?: boolean;
  /** Kept session: a transaction is open on it after the run, also one an error aborted. Absent: none. */
  transaction?: boolean;
  /** Kept session: the connection kept before is gone (the server or a disconnect closed it, or PostgreSQL's Stop ended the run), so its transaction, settings and temporary tables are too. Absent: not. */
  lost?: boolean;
  /** PostgreSQL kept session: the connection was closed after this run (Stop, or DISCARD ALL), so none is open until the next run. Absent: it is. */
  ended?: boolean;
}

// MySQL tools

/** What a dump holds. */
export type DumpContent = "both" | "structure" | "data";

/** The statement a dump writes rows with. */
export type InsertMode = "insert" | "ignore" | "replace";

/** What the Dump dialog sends to `mysqlDump`. */
export interface DumpOptions {
  content: DumpContent;
  /** Only these base tables (and the triggers on them); null is every table and the views. */
  tables: string[] | null;
  /** DROP … IF EXISTS before each object. */
  dropObjects: boolean;
  /** CREATE DATABASE IF NOT EXISTS and USE first. */
  createDatabase: boolean;
  triggers: boolean;
  /** Procedures and functions. */
  routines: boolean;
  events: boolean;
  insert: InsertMode;
}

/** A base table of the Dump dialog's list; rows and bytes are the server's estimates. */
export interface DumpTable {
  name: string;
  /** Keeps a history the dump leaves out (MariaDB only). */
  versioned: boolean;
  rows: number;
  bytes: number;
}

/** What a database holds, for the Dump dialog. */
export interface DumpPlan {
  tables: DumpTable[];
  views: number;
  triggers: number;
  /** Procedures and functions. */
  routines: number;
  events: number;
}

/** What `mysqlDump` wrote. */
export interface DumpReport {
  path: string;
  tables: number;
  views: number;
  /** MariaDB only. */
  sequences: number;
  triggers: number;
  /** Procedures and functions. */
  routines: number;
  events: number;
  rows: number;
  bytes: number;
  elapsedMs: number;
}

/** The first `names` of something a restore scan found, and how many there were in all. */
export interface NameList {
  total: number;
  names: string[];
}

/** What a .sql file would do, found without running it. */
export interface RestoreScan {
  fileName: string;
  bytes: number;
  /** Statements in the file, numbered as the restore numbers them. */
  statements: number;
  /** Tables a DROP TABLE removes, named without a database: the one restored into. */
  dropped: NameList;
  /** Tables dropped by a statement that names the database the scan was started on, and no other. */
  droppedSame: NameList;
  /** Tables dropped by a statement that names another database; a statement with several tables goes by its farthest ("a, other.b" lists both here). */
  droppedOther: NameList;
  /** Tables a CREATE TABLE makes, split like `dropped`. */
  created: NameList;
  createdSame: NameList;
  createdOther: NameList;
  /** Triggers, procedures, functions and events the file creates, as "TRIGGER name". */
  routines: NameList;
  /** Statements reaching beyond the database the scan was started on: USE, CREATE/DROP/ALTER DATABASE, users and roles, global settings, and table statements naming another database ("USE name"). */
  databaseStatements: NameList;
  /** Table statements naming the database the scan was started on ("DELETE db.table"): they run in a restore into it, and reach beyond a new database. */
  sameDatabase: NameList;
}

/** A scanned file; `token` stands for it in `mysqlRestoreRun`. */
export interface RestorePick extends RestoreScan {
  token: string;
}

/** What the Restore dialog sends to `mysqlRestoreRun`. */
export interface RestoreOptions {
  /** Create this database first and restore into it; null restores into the chosen database. */
  newDatabase: string | null;
  /** Skip USE and CREATE/DROP/ALTER DATABASE statements in the file. */
  ignoreDatabaseStatements: boolean;
  /** Record statements the server refuses and carry on, instead of stopping at the first. */
  continueOnErrors: boolean;
}

export interface RestoreFailure {
  /** 1-based position in the file. */
  number: number;
  /** The server's error and the start of the statement. */
  message: string;
}

/** What `mysqlRestoreRun` ran. */
export interface RestoreReport {
  path: string;
  /** The database the file ran in. */
  database: string;
  /** Statements in the file, the skipped and failed ones included. */
  statements: number;
  /** USE and DATABASE statements left out. */
  skipped: number;
  failed: number;
  /** The first 100 failures. */
  failures: RestoreFailure[];
  elapsedMs: number;
}

/** How a result cell is written as a SQL literal: numbers bare, `0x…` cells as X'…', the rest quoted. */
export type ColumnKind = "number" | "binary" | "text";

/** The base table column behind a result column; db/table/column are null for computed columns. */
export interface ColumnSource {
  db: string | null;
  /** PostgreSQL only: the schema, with `db` the database. */
  schema?: string | null;
  table: string | null;
  /** The table's name in the query; tells two uses of one table (a self join) apart. */
  alias: string | null;
  column: string | null;
  kind: ColumnKind;
}

export interface Pair {
  name: string;
  value: string;
}

export interface ServerInfo {
  version: string;
  versionComment: string;
  status: Pair[];
  variables: Pair[];
  /** Status or variables were cut at the backend's cap. */
  truncated: boolean;
}

export interface Process {
  id: number;
  user: string;
  host: string;
  db: string | null;
  command: string;
  /** Seconds in the current state. */
  time: number;
  state: string | null;
  /** The statement, cut at 4000 characters. */
  info: string | null;
}

export interface ProcessList {
  rows: Process[];
  truncated: boolean;
  /** The connection that listed them. */
  ownId: number;
}

export interface UserAccount {
  user: string;
  host: string;
  /** Null on servers without the column (MariaDB). */
  locked: boolean | null;
  expired: boolean | null;
  plugin: string | null;
  /** A MariaDB role, which has no host. */
  role: boolean;
}

export interface Users {
  items: UserAccount[];
  truncated: boolean;
}

export interface Grants {
  grants: string[];
  /** CREATE USER + the grants, as an editor template. */
  script: string;
}

/** Where a new account's privileges apply. */
export type MysqlGrantScope =
  | { kind: "global" }
  | { kind: "database"; database: string }
  | { kind: "table"; database: string; table: string };

export interface MysqlNewUser {
  user: string;
  host: string;
  /** Empty creates an account without a password. */
  password: string;
  scope: MysqlGrantScope;
  privileges: string[];
  grantOption: boolean;
  locked: boolean;
}

export interface Charset {
  name: string;
  defaultCollation: string;
  collations: string[];
}

export interface DatabaseInfo {
  name: string;
  charset: string;
  collation: string;
  tables: number;
  views: number;
  /** The server's estimate over all tables. */
  rows: number;
  dataBytes: number;
  indexBytes: number;
  /** The lists below hold at most 1000 entries each. */
  tableList: MysqlDbTable[];
  viewNames: string[];
  triggers: MysqlDbTrigger[];
  routines: MysqlDbRoutine[];
  events: MysqlDbEvent[];
  /** One of the lists was cut. */
  truncated: boolean;
}

export interface MysqlDbTable {
  name: string;
  engine: string | null;
  /** The server's estimate. */
  rows: number | null;
  dataBytes: number | null;
  indexBytes: number | null;
  collation: string | null;
  updated: string | null;
  comment: string;
}

export interface MysqlDbTrigger {
  name: string;
  table: string;
  /** "BEFORE" or "AFTER". */
  timing: string;
  /** "INSERT", "UPDATE" or "DELETE". */
  event: string;
}

export interface MysqlDbRoutine {
  name: string;
  /** "PROCEDURE" or "FUNCTION". */
  kind: string;
}

export interface MysqlDbEvent {
  name: string;
  status: string;
  /** "every 1 DAY" or "at 2030-01-01 00:00:00". */
  schedule: string;
}

/** MariaDB: the numbers as typed (a BIGINT may not fit a number); empty is the server's default. */
export interface NewSequence {
  name: string;
  start: string;
  increment: string;
  minimum: string;
  maximum: string;
  cache: string;
  cycle: boolean;
}

export type SqlTemplate = "select" | "insert" | "update" | "delete" | "create";

export interface ForeignKeyRef {
  name: string;
  columns: string[];
  refSchema: string;
  refTable: string;
  refColumns: string[];
  onUpdate: string;
  onDelete: string;
}

/** A foreign key of another table that points at the table. */
export interface Referrer {
  name: string;
  schema: string;
  table: string;
  /** Columns of the referencing table… */
  columns: string[];
  /** …and the columns of the table they point at. */
  refColumns: string[];
  onUpdate: string;
  onDelete: string;
}

export interface TableKeys {
  primaryKey: string[];
  foreignKeys: ForeignKeyRef[];
  referencedBy: Referrer[];
}

export interface ColumnDetail {
  name: string;
  columnType: string;
  nullable: boolean;
  default: string | null;
  /** "PRI", "UNI", "MUL" or "". */
  key: string;
  extra: string;
  comment: string;
}

export interface IndexDetail {
  name: string;
  unique: boolean;
  indexType: string;
  /** In index order; a prefix index shows its length: "title(20)". */
  columns: string[];
  comment: string;
}

export interface TableDetails {
  schema: string;
  name: string;
  /** "BASE TABLE", "VIEW", or MariaDB's "SEQUENCE" and "SYSTEM VERSIONED". */
  kind: string;
  engine: string | null;
  collation: string | null;
  /** The server's estimate. */
  rowsEstimate: number | null;
  dataBytes: number | null;
  indexBytes: number | null;
  autoIncrement: number | null;
  comment: string;
  created: string | null;
  updated: string | null;
  columns: ColumnDetail[];
  columnsTruncated: boolean;
  indexes: IndexDetail[];
  foreignKeys: ForeignKeyRef[];
  referencedBy: Referrer[];
  ddl: string;
}

export type ExportFormat = "csv" | "json" | "sql";

/** What `mysqlExportTable` wrote. */
export interface MysqlExportReport {
  path: string;
  rows: number;
  bytes: number;
  elapsedMs: number;
}

/** Formats of a whole-result export. */
export type ResultFormat = "csv" | "json" | "xlsx";

/** What `mysqlExportQuery` and `mongoExportQuery` wrote. */
export interface ResultExportReport {
  path: string;
  rows: number;
  bytes: number;
  elapsedMs: number;
  /** The result had more rows than an export holds; the file has the first `rows`. */
  capped: boolean;
  /** Excel: cells cut to the 32,767 characters a cell holds. */
  clippedCells: number;
}

/** A CSV field: null when empty and unquoted. */
export type CsvField = string | null;

/** A picked CSV file as the mapping prompt needs it; the file itself stays on the backend. */
export interface ImportPick {
  /** Pass back to `mysqlImportRun`. */
  token: string;
  fileName: string;
  delimiter: string;
  /** The first record (a header, if the file has one). */
  header: CsvField[];
  sample: CsvField[][];
  /** The table's writable columns. */
  columns: { name: string; columnType: string }[];
}

export interface ImportOptions {
  delimiter: string;
  /** The first record is column names, not data. */
  hasHeader: boolean;
  /** Per CSV field the table column it goes to; null skips the field. */
  mapping: (string | null)[];
  /** Unquoted empty fields become NULL instead of an empty string. */
  emptyAsNull: boolean;
}

export interface MysqlImportReport {
  rows: number;
  elapsedMs: number;
}

export type RowStatement = "insert" | "update" | "delete";

/** A result column as the SQL builders need it: the base table's column name and cell kind. */
export interface RowColumn {
  name: string;
  kind: ColumnKind;
}

/** One WHERE term: `column = value`, or `<>` when negate. */
export interface Condition {
  column: string;
  kind: ColumnKind;
  value: unknown;
  negate: boolean;
}

/** One cell of a row's primary key, as the result showed it. */
export interface MysqlKeyValue {
  column: string;
  kind: ColumnKind;
  value: unknown;
}

/** A column's new value: text the server converts (`0x…` for binary columns), null for NULL. */
export interface MysqlChange {
  column: string;
  kind: ColumnKind;
  value: string | null;
}

/** One row of an applied edit: found by its original key, deleted or updated. */
export interface MysqlRowEdit {
  key: MysqlKeyValue[];
  delete: boolean;
  /** A new row: no key, and `set` holds only the columns filled in. */
  insert?: boolean;
  set: MysqlChange[];
}

export interface MysqlEditReport {
  updated: number;
  deleted: number;
  inserted: number;
}

/** What a new row gets in a column its INSERT leaves out. */
export interface NewCell {
  name: string;
  /** The server numbers it: AUTO_INCREMENT, identity, serial, SQLite's rowid. */
  auto: boolean;
  /** The default as the server writes it; null: none, or NULL. */
  default: string | null;
  nullable: boolean;
}

// Table structure edits

/** What a column's DEFAULT says. "none" and "null" are the same on a nullable column. */
export type MysqlColumnDefault =
  | { kind: "none" }
  | { kind: "null" }
  /** A string literal; an empty string is a value. */
  | { kind: "literal"; value: string }
  /** Written without quotes: CURRENT_TIMESTAMP, UUID(), (1+1). */
  | { kind: "expr"; value: string };

export interface MysqlGenerated {
  expression: string;
  stored: boolean;
}

export interface MysqlColumnDef {
  name: string;
  /** Desired side only: the name the column has now, when it is renamed. */
  renamedFrom?: string | null;
  /** As COLUMN_TYPE spells it: "varchar(255)", "int unsigned", "enum('a','b')". */
  columnType: string;
  nullable: boolean;
  default: MysqlColumnDefault;
  autoIncrement: boolean;
  /** "CURRENT_TIMESTAMP[(n)]" of ON UPDATE. */
  onUpdate: string | null;
  invisible: boolean;
  generated: MysqlGenerated | null;
  comment: string;
  /** Character columns only; a new column without one takes the table's collation. */
  collation: string | null;
  /** Spatial columns only: the SRID every value must have; null takes any. */
  srid: number | null;
  /** MariaDB only: the expression of the CHECK that is part of the column. */
  check: string | null;
}

export type MysqlIndexKind = "index" | "unique" | "fulltext" | "spatial";

export interface MysqlIndexColumn {
  /** Empty for a functional part, which has an expression. */
  name: string;
  prefix: number | null;
  desc: boolean;
  expression: string | null;
}

export interface MysqlIndexDef {
  name: string;
  kind: MysqlIndexKind;
  columns: MysqlIndexColumn[];
  comment: string;
}

export interface MysqlTableOptions {
  engine: string | null;
  /** The table's default collation. */
  collation: string | null;
  comment: string;
  /** The next AUTO_INCREMENT value; null leaves it alone. */
  autoIncrement: number | null;
  /** Desired side only: change the collation with CONVERT TO, which rewrites the data. */
  convert: boolean;
}

export interface MysqlTableDef {
  columns: MysqlColumnDef[];
  /** Column names in key order. */
  primaryKey: string[];
  /** Every index but the primary key. */
  indexes: MysqlIndexDef[];
  options: MysqlTableOptions;
}

export interface MysqlAlterPreview {
  /** Warnings (as SQL comments) and statements; empty when nothing changes. */
  sql: string;
  /** Something is dropped or rewritten: ask for the table's name first. */
  destructive: boolean;
}

// Schema sync A → B

export interface MysqlForeignKeyDef {
  name: string;
  columns: string[];
  /** Null for the table's own database. */
  refSchema: string | null;
  refTable: string;
  refColumns: string[];
  onUpdate: string;
  onDelete: string;
}

export interface MysqlTableSchema {
  name: string;
  def: MysqlTableDef;
  foreignKeys: MysqlForeignKeyDef[];
  /** SHOW CREATE TABLE; only read for the side new tables come from. */
  createSql: string;
  /** MariaDB only: the CHECKs that are no part of a column, as [name, expression]. */
  checks: [string, string][];
}

export interface MysqlViewSchema {
  name: string;
  createSql: string;
}

/** A table the sync cannot model; both sides leave it alone. */
export interface MysqlSkippedTable {
  name: string;
  reason: string;
}

/** The CREATE statements `mysql_schema_ddl` read, and how much of the database they cover. */
export interface MysqlSchemaDdl {
  ddl: string;
  /** Tables and views in `ddl`. */
  shown: number;
  /** Tables and views the database has; more than `shown` when the list was cut. */
  total: number;
}

/** What a database (or the picked tables of it) holds. Sent back to the sync commands as read. */
export interface MysqlSchemaDefs {
  database: string;
  tables: MysqlTableSchema[];
  /** In creation order. */
  views: MysqlViewSchema[];
  /** MariaDB only. */
  sequences: { name: string; createSql: string }[];
  skipped: MysqlSkippedTable[];
  /** The server's collations, lower-cased; empty when unknown. */
  collations: string[];
  /** The server keeps column SRIDs (MySQL 5.7 does not). */
  srids: boolean;
  /** The server keeps DESC index parts (MySQL 5.7 and MariaDB before 10.8 do not). */
  descIndexes: boolean;
  /** The server is MariaDB. */
  mariadb: boolean;
}

/** B's column `from` is A's column `to`, renamed. */
export interface MysqlColumnPair {
  /** By B's name. */
  table: string;
  from: string;
  to: string;
}

export interface MysqlSyncOptions {
  /** Compare this table (or view) of A with this one of B; null compares whole databases. */
  pair: [string, string] | null;
  renames: MysqlColumnPair[];
}

export interface MysqlSyncItem {
  /** Stable across plans of the same two sides. */
  id: string;
  /** The table, view or sequence it belongs to. */
  table: string;
  view: boolean;
  kind: "create" | "drop" | "alter" | "replace";
  label: string;
  /** The statement as the script will have it. */
  sql: string;
  /** Data or a schema object goes away: unchecked until asked for. */
  destructive: boolean;
  warning: string | null;
  /** B lacks what the statement needs (a collation): unchecked until asked for. */
  blocked: boolean;
}

export interface MysqlColumnBrief {
  name: string;
  columnType: string;
  /** Equal for types the sync treats as the same (int and int(11)). */
  typeKey: string;
}

/** A table with columns only in A and columns only in B: some pair may be one column renamed. */
export interface MysqlRenameChoices {
  table: string;
  onlyA: MysqlColumnBrief[];
  onlyB: MysqlColumnBrief[];
}

export interface MysqlSyncPlan {
  items: MysqlSyncItem[];
  renames: MysqlRenameChoices[];
  /** What the sync could not handle. */
  notes: string[];
}

/** What applying a sync did. DDL commits per statement: those before `done` stay applied. */
export interface MysqlSyncReport {
  /** Every statement the apply meant to run, in order. */
  statements: string[];
  /** How many ran. When `error` is set, `statements[done]` is the one that failed. */
  done: number;
  error: string | null;
}

// MongoDB tools

/** Ordered name/value pairs, in the order the panels show them. */
export type MongoPairs = [string, number][];

export interface MongoServerStatus {
  version: string;
  /** "mongod" or "mongos". */
  process: string;
  host: string;
  uptimeSecs: number;
  storageEngine: string | null;
  /** current, available, active. */
  connections: MongoPairs;
  /** Counters since the server started; the panel turns two samples into rates. */
  opcounters: MongoPairs;
  /** Megabytes: resident. */
  memory: MongoPairs;
  /** Bytes since the server started: bytesIn, bytesOut. */
  network: MongoPairs;
  /** Per kind (reads, writes, commands): total microseconds and operations since the start. */
  opLatencies: { name: string; micros: number; ops: number }[];
  /** Operations waiting for a lock: readers, writers. */
  queued: MongoPairs;
  /** Clients running operations: readers, writers. */
  activeClients: MongoPairs;
  /** WiredTiger only; bytes. */
  cache: { used: number; max: number; dirty: number } | null;
  /** Replica set members only. */
  repl: MongoRepl | null;
}

export interface MongoRepl {
  set: string;
  /** The queried member's state: PRIMARY, SECONDARY, ... */
  state: string;
  members: number;
  /** Seconds the slowest secondary is behind; null without a primary. */
  maxLagSecs: number | null;
}

/** The machine behind the server; the fields the server did not give are null. */
export interface MongoHostInfo {
  os: string | null;
  cores: number | null;
  memoryMb: number | null;
}

export interface MongoOp {
  /** A number on a single server, a string like "shard:123" behind mongos. */
  opid: number | string;
  op: string;
  ns: string;
  active: boolean;
  secsRunning: number | null;
  client: string | null;
  desc: string | null;
  appName: string | null;
  waitingForLock: boolean;
  planSummary: string | null;
  /** The command as compact Extended JSON, cut. */
  command: string | null;
  /** The whole operation as indented Extended JSON. */
  raw: string;
}

export interface MongoCurrentOps {
  ops: MongoOp[];
  truncated: boolean;
}

export interface MongoRoleRef {
  role: string;
  db: string;
}

export interface MongoUser {
  user: string;
  db: string;
  roles: MongoRoleRef[];
  mechanisms: string[];
}

/** createUser input. The password only travels to the backend; it is never kept after that. */
export interface MongoNewUser {
  /** Authentication database: where the user lives, and what clients name as authSource. */
  db: string;
  user: string;
  password: string;
  roles: MongoRoleRef[];
}

export interface MongoCollectionOptions {
  /** Bytes; makes the collection capped. */
  cappedSize: number | null;
  cappedMax: number | null;
  /** Extended JSON object text; null or blank for none. */
  validator: string | null;
}

/** Server statistics: sizes are bytes. */
export interface MongoStats {
  entries: [string, number][];
  /** Collection stats only. */
  indexSizes: [string, number][];
  /** Collection stats only. */
  capped: boolean;
}

export interface MongoIndex {
  name: string;
  /** The key spec in order, e.g. {"userId": 1, "createdAt": -1}. */
  keys: Record<string, unknown>;
  unique: boolean;
  sparse: boolean;
  hidden: boolean;
  ttlSeconds: number | null;
  partialFilter: Record<string, unknown> | null;
  sizeBytes: number | null;
}

export interface MongoIndexSpec {
  /** Extended JSON object text: field → 1, -1 or "text", "2dsphere", … */
  keys: string;
  /** Blank derives the usual name (email_1). */
  name: string | null;
  unique: boolean;
  sparse: boolean;
  ttlSeconds: number | null;
  /** Extended JSON object text; null for none. */
  partialFilter: string | null;
}

export interface MongoSchemaField {
  /** Dotted path; "[]" marks array elements (items[].sku). */
  path: string;
  /** Sampled documents that have this path. */
  docs: number;
  /** BSON type name and the sampled documents with that type here, most common first. */
  types: [string, number][];
}

export interface MongoSchema {
  sampled: number;
  fields: MongoSchemaField[];
  /** More distinct paths than the list holds. */
  truncated: boolean;
}

export interface MongoValidation {
  /** Indented Extended JSON; "{}" means none. */
  validator: string;
  /** "off", "moderate" or "strict". */
  level: string;
  /** "error" or "warn". */
  action: string;
}

export interface MongoDuplicateReport {
  documents: number;
  indexes: number;
}

export type MongoExportFormat = "json" | "jsonl" | "csv";
/** "json" reads a JSON array or JSON lines. */
export type MongoImportFormat = "json" | "csv";

/** What an export wrote. */
export interface MongoExportReport {
  path: string;
  collections: number;
  documents: number;
  bytes: number;
  elapsedMs: number;
}

/** What an import did; refused documents are counted, the rest went in. */
export interface MongoImportReport {
  path: string;
  inserted: number;
  skipped: number;
  /** The first refusal's message. */
  firstError: string | null;
  elapsedMs: number;
}

/** What to do to the document with one `_id`: set fields, replace it, or delete it. */
export interface MongoDocumentEdit {
  /** The document's `_id` as canonical Extended JSON. */
  id: unknown;
  /** Dotted field path → new value (canonical Extended JSON). */
  set?: Record<string, unknown>;
  replace?: unknown;
  delete?: boolean;
}

/** Documents changed per kind. */
export interface MongoEditReport {
  updated: number;
  replaced: number;
  deleted: number;
}

// Redis keys and tools

/** `redis_list_keys`: a database's keys for the tree. */
export interface KeyList {
  keys: ObjectNode[];
  /** The key cap that `truncated: "limit"` refers to. */
  limit: number;
  /** Why the list stops short of every matching key: "limit" is the key cap, "time" the scan's time budget. Null when it is complete. */
  truncated: "limit" | "time" | null;
}

/** Header of a Redis key view. */
export interface KeyInfo {
  /** TYPE: "string", "hash", "list", "set", "zset", "stream", "ReJSON-RL", … */
  type: string;
  /** PTTL: -1 when the key does not expire. */
  ttlMs: number;
  /** Elements, or bytes for a string; null for JSON and module types. */
  size: number | null;
}

export interface KeyItem {
  /** Hash field, list index or stream entry id; null for (sorted) set members and whole values. */
  key: string | null;
  /** Hash/list value, (sorted) set member, stream fields as a JSON object, or a whole string/JSON value. */
  value: string;
  /** Sorted sets only, as Redis prints it ("1500", "inf"). */
  score: string | null;
  /** Not valid UTF-8: shown lossily, and the backend refuses to edit it. */
  binary: boolean;
}

export interface KeyPage {
  items: KeyItem[];
  /** Pass back for the next page; "0" starts over. */
  cursor: string;
  done: boolean;
  /** Strings and JSON only: cut at 1 MiB. */
  truncated: boolean;
}

/** One change to a key. Adding ops without old* also serve as a new key's first value. */
export type KeyEdit =
  | { op: "hashSet"; field: string; value: string; oldField: string | null }
  | { op: "hashDel"; field: string }
  | { op: "listPush"; value: string; head: boolean }
  | { op: "listSet"; index: number; old: string; value: string }
  | { op: "listRem"; index: number; value: string }
  | { op: "setAdd"; member: string; oldMember: string | null }
  | { op: "setRem"; member: string }
  | { op: "zsetAdd"; member: string; score: string; oldMember: string | null }
  | { op: "zsetRem"; member: string }
  | { op: "streamAdd"; id: string | null; fields: [string, string][] }
  | { op: "streamDel"; id: string }
  | { op: "stringSet"; value: string }
  | { op: "jsonSet"; value: string }
  | { op: "expire"; ttlMs: number }
  | { op: "persist" }
  | { op: "delete" };

/** What a Redis command line does to keys and the database (`redis_command_info`). */
export interface CommandInfo {
  /** `SELECT n`: the database the tab moves to. */
  select: string | null;
  /** First key argument; null for commands without one and for DEL/UNLINK. */
  key: string | null;
  /** TYPE the command leaves `key` as, for commands that can create it. */
  creates: string | null;
  /** Keys DEL and UNLINK remove. */
  removes: string[];
  /** Keys change in ways not described here (RENAME, FLUSHDB, …): refetch them. */
  refresh: boolean;
}

/**
 * A Redis reply with its RESP type kept, so the CLI prints it like redis-cli. Integers
 * are decimal text. `bulk.bin`: not UTF-8, `v` is already the escaped form (`\x80`); `cut`: the
 * string had that many bytes and `v` holds the first part.
 */
export type Reply =
  | { t: "nil" }
  | { t: "int"; v: string }
  | { t: "double"; v: string }
  | { t: "bool"; v: boolean }
  | { t: "big"; v: string }
  | { t: "status"; v: string }
  | { t: "bulk"; v: string; bin: boolean; cut?: number }
  | { t: "error"; v: string }
  | { t: "array"; v: Reply[] }
  | { t: "set"; v: Reply[] }
  | { t: "map"; v: [Reply, Reply][] };

/** How a command's pages combine under "Load more". */
export type CliJoin =
  /** A page of its own (a SCAN the user typed). */
  | "alone"
  /** The next page's elements follow this page's. */
  | "append"
  /** Like append, minus elements already shown (SCAN may repeat one). */
  | "union";

/** A command or subcommand of the server (`redis_command_docs`), names in upper case. */
export interface CommandDoc {
  name: string;
  /** The first argument (after the subcommand) is a key. */
  key: boolean;
  /** Every word its arguments may hold (`NX`, `EX`, …), in the order the server documents them. */
  options: string[];
  subcommands: CommandDoc[];
}

/** What `redis_cli` returns for one command line. */
export interface CliOutput {
  reply: Reply;
  /** What was sent when that differs from the typed line (a translated page, a SCAN continued from a cursor). */
  executed: string | null;
  /** Pass back with the same line to fetch the next page; null when there is none. */
  more: string | null;
  join: CliJoin;
  /** The top-level collection was cut at 1000 elements. */
  truncated: boolean;
  elapsedMs: number;
}

// Redis tools

/** One `# Section` of INFO; entries keep the server's order. */
export interface InfoSection {
  name: string;
  entries: [string, string][];
}

export interface SlowlogEntry {
  id: number;
  /** Unix seconds. */
  atSecs: number;
  micros: number;
  /** Arguments cut to 128 characters each, 512 overall. */
  command: string;
  client: string;
  name: string;
}

export interface SlowlogPage {
  entries: SlowlogEntry[];
  /** Entries the server holds; only the newest 128 are listed. */
  total: number;
}

export interface ClientInfo {
  id: number;
  addr: string;
  name: string;
  user: string;
  ageSecs: number;
  idleSecs: number;
  db: string;
  /** The last command, e.g. "client|list". */
  cmd: string;
  flags: string;
}

export interface ClientsPage {
  clients: ClientInfo[];
  /** More than 1000 clients are connected. */
  truncated: boolean;
  /** The app's own shared connection. */
  currentId: number | null;
}

export interface ChannelInfo {
  name: string;
  subscribers: number;
}

export interface PubsubChannels {
  /** At most 500, by name. */
  channels: ChannelInfo[];
  /** Active channels, of which `channels` lists the first ones. */
  total: number;
  /** Pattern subscriptions across all clients. */
  patterns: number;
}

/** A SUBSCRIBE message or a MONITOR line. */
export interface StreamLine {
  seq: number;
  /** Milliseconds since the Unix epoch when it reached the app. */
  atMs: number;
  channel: string | null;
  /** The pattern subscription that matched. */
  pattern: string | null;
  /** The payload, or a whole MONITOR line. */
  text: string;
}

export interface StreamStart {
  stream: string;
  /** Lines kept at most. */
  maxLines: number;
  /** The stream stops by itself after this many seconds. */
  maxSeconds: number;
}

export interface StreamPoll {
  lines: StreamLine[];
  /** Pass back as `since`. */
  next: number;
  /** Lines lost to the buffer cap since `since`. */
  dropped: number;
  /** Why the stream ended; every line has been delivered by then. */
  stopped: StreamStop | null;
}

/** Why a Redis stream ended, as a code to word in the UI language. */
export type StreamStop =
  | { kind: "stopped" | "idle" | "serverClosed" }
  | { kind: "timeLimit"; seconds: number }
  | { kind: "lineLimit"; lines: number };

export interface KeyCount {
  count: number;
  /** False: counting stopped at its cap, so there are at least `count`. */
  complete: boolean;
  /** The first few keys found. */
  sample: string[];
}

export interface BulkReport {
  matched: number;
  /** Keys deleted, or whose TTL was set or removed. */
  changed: number;
  /** False: the time limit stopped it; run it again for the rest. */
  complete: boolean;
}

export interface MemoryReport {
  keys: number;
  bytes: number;
  /** False: only the first 10000 keys were summed. */
  complete: boolean;
}

/** Redis memory analysis. */
export interface RedisMemStart {
  job: string;
  total: number;
}

export interface RedisMemKey {
  key: string;
  type: string;
  bytes: number;
  /** Entries (fields, items, members) or string length; null for types without a count. */
  elements: number | null;
  /** Null when the key does not expire. */
  ttlMs: number | null;
}

export interface RedisMemGroup {
  name: string;
  keys: number;
  bytes: number;
}

export interface RedisMemReport {
  dbSize: number;
  sampled: number;
  bytes: number;
  /** The scan went through the whole database. */
  complete: boolean;
  cancelled: boolean;
  estimatedBytes: number;
  usedMemory: number | null;
  top: RedisMemKey[];
  types: RedisMemGroup[];
  /** Index 0 is prefix depth 1. */
  prefixes: RedisMemGroup[][];
  prefixesTruncated: boolean;
}

export interface RedisMemPoll {
  scanned: number;
  bytes: number;
  total: number;
  running: boolean;
  error: string | null;
  report: RedisMemReport | null;
}

export interface RedisExportReport {
  path: string;
  keys: number;
  skipped: number;
  /** The first few reasons keys were skipped. */
  errors: string[];
  bytes: number;
  complete: boolean;
}

export interface RedisImportReport {
  path: string;
  /** Keys the file holds. */
  keys: number;
  written: number;
  /** Left alone because they exist. */
  existing: number;
  failed: number;
  errors: string[];
  bytes: number;
}

export interface KeyStats {
  memoryBytes: number | null;
  encoding: string | null;
  refcount: number | null;
  idleSecs: number | null;
}

export interface KeyScript {
  /** One command per line, in the syntax of the Redis query tab. */
  text: string;
  /** The value has more elements than the commands hold. */
  truncated: boolean;
}

/** Where `redisKeyCopyTo` puts the copy. */
export interface CopyTarget {
  /** May be the source connection (another database of the same server). */
  connId: string;
  db: string;
  name: string;
  replace: boolean;
}

export type AiProvider = "openai" | "acp";

/** Which ACP agent `acpCommand` launches; "custom" is any other command. */
export type AcpAgent = "codex" | "claude" | "grok" | "omp" | "custom";

export interface AiSettings {
  /** "openai": OpenAI-compatible HTTP API. "acp": local coding agent over the Agent Client Protocol. */
  provider: AiProvider;
  /** OpenAI-compatible base URL, e.g. https://api.openai.com/v1 or http://localhost:11434/v1 */
  baseUrl: string;
  model: string;
  /** ACP agent command line, e.g. npx -y @agentclientprotocol/claude-agent-acp */
  acpCommand: string;
  acpAgent: AcpAgent;
  /** The ACP agent's model option value; "" is the agent's own default. Set with `api.aiSetModel`, kept as is by `saveAiSettings`. */
  acpModel: string;
  /** Read-only: whether an API key is stored in the keyring. Ignored on save. */
  hasApiKey: boolean;
  /** Whether a Run card's result values go to the AI; Production connections never send them. Set with `api.aiSetSendResults`, kept as is by `saveAiSettings`. */
  sendResults: boolean;
}

/** Streamed by `api.aiChat` while an answer comes in. `clear`: drop the text so far (a preamble before a tool call). */
export type AiChunk = { kind: "text"; text: string } | { kind: "clear" };

/** A finished chat turn: the cleaned-up answer, or what came before Stop. */
export interface AiReply {
  text: string;
  stopped: boolean;
}

/** The models an ACP agent offers. */
export interface AcpModelChoice {
  /** The agent's own default: what a new session starts with and what "" means. */
  default: string;
  options: { value: string; name: string; description: string }[];
}

export type ErrorKind =
  | "connection"
  | "query"
  | "notFound"
  | "invalid"
  | "ai"
  | "internal";

/** Shape of every rejected invoke(). */
export interface AppError {
  kind: ErrorKind;
  message: string;
}

// Query history and completion names

/** One statement that ran in a query tab, as the backend keeps it per connection. */
export interface HistoryEntry {
  /** When it started: ms since the Unix epoch. */
  at: number;
  /** The database it ran in (Redis: the db number). */
  db: string | null;
  statement: string;
  durationMs: number;
  ok: boolean;
  /** First line of the error message when `ok` is false; null for a statement that was stopped. */
  error: string | null;
  /** Rows a row-returning statement returned. */
  rows: number | null;
  affected: number | null;
}

/** Tables, views and column types of one MySQL, SQLite or PostgreSQL database; no data. */
export interface SchemaNames {
  tables: {
    name: string;
    /** PostgreSQL: the table's schema. */
    schema?: string;
    /** "sequence": MariaDB. */
    kind: "table" | "view" | "sequence";
    columns: { name: string; type: string }[];
  }[];
  /** The database has more tables or columns than the caps (2000 tables, 50000 columns). */
  truncated: boolean;
}

// --- PostgreSQL table tools ---

export type PgRelationKind =
  | "table"
  | "partitioned"
  | "view"
  | "matview"
  | "foreign";

export interface PgTableColumn {
  name: string;
  /** format_type: "character varying(20)", "numeric(10,2)". */
  dataType: string;
  notNull: boolean;
  /** Not for a generated column. */
  default: string | null;
  identity: "always" | "by default" | null;
  /** The expression of a generated column. */
  generated: string | null;
  primaryKey: boolean;
  comment: string | null;
}

export interface PgTableIndex {
  name: string;
  unique: boolean;
  primary: boolean;
  /** False while an index is being built or after a failed concurrent build. */
  valid: boolean;
  method: string;
  columns: string[];
  include: string[];
  /** The WHERE of a partial index. */
  predicate: string | null;
  comment: string | null;
}

export interface PgTableConstraint {
  name: string;
  kind: "primary key" | "unique" | "foreign key" | "check" | "exclusion";
  /** What the server prints after the name: "FOREIGN KEY (a) REFERENCES t (id)". */
  definition: string;
  /** False for NOT VALID: new rows are checked, old rows are not. */
  validated: boolean;
}

export interface PgTableTrigger {
  name: string;
  enabled: "enabled" | "disabled" | "replica" | "always";
  /** CREATE TRIGGER … */
  definition: string;
}

export interface PgTablePartition {
  schema: string;
  name: string;
  /** "FOR VALUES FROM (…) TO (…)" or "DEFAULT". */
  bound: string;
  partitioned: boolean;
  rowsEstimate: number | null;
}

export interface PgTableReferrer {
  name: string;
  schema: string;
  table: string;
  definition: string;
}

export interface PgTableDetails {
  schema: string;
  name: string;
  kind: PgRelationKind;
  unlogged: boolean;
  owner: string;
  comment: string | null;
  /** The planner's estimate; null before the first ANALYZE, and for views. */
  rowsEstimate: number | null;
  tableBytes: number | null;
  indexBytes: number | null;
  columns: PgTableColumn[];
  indexes: PgTableIndex[];
  constraints: PgTableConstraint[];
  triggers: PgTableTrigger[];
  /** "RANGE (created)" of a partitioned table. */
  partitionKey: string | null;
  /** Set when this table is a partition. */
  partitionOf: { schema: string; table: string; bound: string } | null;
  partitions: PgTablePartition[];
  partitionsTruncated: boolean;
  referencedBy: PgTableReferrer[];
  referencedByTruncated: boolean;
  ddl: string;
}

// --- PostgreSQL server tools ---

export interface PgSetting {
  name: string;
  value: string;
  /** `8kB`, `MB`, `ms`, …: the value counts in it. */
  unit: string | null;
}

export interface PgDatabaseSize {
  name: string;
  /** Bytes; null when this user may not connect to the database. */
  size: number | null;
}

export interface PgServerInfo {
  /** The server's full banner (`version()`). */
  version: string;
  serverVersion: string;
  uptimeSeconds: number;
  /** Client backends connected now. */
  connections: number;
  /** Databases that are not templates; their sizes come with postgresDatabaseSizes. */
  databaseCount: number;
  settings: PgSetting[];
  /** Settings were cut at 2000. */
  truncated: boolean;
}

export interface PgDatabaseSizes {
  items: PgDatabaseSize[];
  /** Cut at 1000. */
  truncated: boolean;
}

export interface PgBackend {
  pid: number;
  user: string | null;
  database: string | null;
  app: string;
  /** `address:port`; null on a Unix socket. */
  client: string | null;
  state: string | null;
  /** `Lock:relation`, … while it waits. */
  wait: string | null;
  /** Milliseconds since the Unix epoch. */
  queryStart: number | null;
  /** Since queryStart. */
  seconds: number | null;
  /** The running or last statement. */
  query: string | null;
  /** `client backend`, `autovacuum worker`, … */
  kind: string;
  /** This app's own connection: it cannot cancel or end it. */
  own: boolean;
}

export interface PgActivity {
  rows: PgBackend[];
  /** Cut at 1000. */
  truncated: boolean;
}

export interface PgNotification {
  seq: number;
  /** Milliseconds since the Unix epoch when it reached the app. */
  atMs: number;
  channel: string;
  payload: string;
  /** The backend that sent it. */
  pid: number;
}

export interface PgNotifyPoll {
  lines: PgNotification[];
  /** Pass back as `since`. */
  next: number;
  /** Notifications lost to the buffer cap since `since`. */
  dropped: number;
  /** Why the listener ended; every notification has been delivered by then. */
  stopped: StreamStop | null;
}

// --- PostgreSQL roles and extensions ---

export interface PgRole {
  name: string;
  canLogin: boolean;
  superuser: boolean;
  createDb: boolean;
  createRole: boolean;
  replication: boolean;
  /** -1: no limit. */
  connectionLimit: number;
  /** The server's text, e.g. `2030-01-01 00:00:00+00`; null: never. */
  validUntil: string | null;
  memberOf: string[];
}

export interface PgRoles {
  items: PgRole[];
  truncated: boolean;
}

export interface PgRolePrivileges {
  /** The database the schemas and tables belong to. */
  database: string;
  databases: {
    name: string;
    connect: boolean;
    create: boolean;
    temp: boolean;
  }[];
  schemas: { name: string; usage: boolean; create: boolean }[];
  /** Only tables and views the role holds a privilege on. */
  tables: {
    schema: string;
    name: string;
    kind: "table" | "view" | "matview" | "foreign";
    privileges: string[];
  }[];
  /** A list was cut at 1000 rows. */
  truncated: boolean;
}

export interface PgNewRole {
  name: string;
  login: boolean;
  /** Empty creates a role without a password. */
  password: string;
  superuser: boolean;
  createDb: boolean;
  createRole: boolean;
  replication: boolean;
  /** Null: no limit. */
  connectionLimit: number | null;
  /** A date the server reads; empty: never. */
  validUntil: string;
  memberOf: string[];
}

export interface PgExtensions {
  installed: { name: string; version: string; schema: string }[];
  /** Not installed in this database yet. */
  available: {
    name: string;
    defaultVersion: string | null;
    comment: string | null;
  }[];
  truncated: boolean;
}

// --- PostgreSQL result tools ---

/** Why a PostgreSQL result cannot be edited: not a plain one-table SELECT, the table is gone, or it is a view, materialized view or foreign table. */
export type PgReadOnly = "query" | "missing" | "view" | "matview" | "foreign";

/** The one table the columns of a PostgreSQL result come from. */
export interface PgOrigin {
  database: string;
  schema: string;
  table: string;
}

/** What editing a result as one PostgreSQL table needs from the catalog. */
export interface PgEditInfo {
  /** Null: the result can be edited. */
  readOnly: PgReadOnly | null;
  /** The columns that find a row again: primary key, else a unique not-null key. */
  key: string[];
  /** Columns that accept NULL. */
  nullable: string[];
  /** Columns the server does not let a value be written to (generated, `GENERATED ALWAYS`). */
  locked: string[];
  columns: NewCell[];
}

// --- PostgreSQL session ---

/** A message the server sent beside a statement's result (NOTICE, WARNING, INFO …). */
export interface Notice {
  /** The server's word for it, in the server's language. */
  severity: string;
  /** With its DETAIL and HINT lines when it has them. */
  message: string;
}

/** How a MySQL, PostgreSQL or SQLite query tab's statements run. */
export interface SessionSetup {
  /** PostgreSQL: put first in `search_path` while they run. */
  schema: string | null;
  /** The tab's id when it keeps its session (one connection that carries a transaction, settings and temporary tables from run to run). */
  keep: string | null;
  /** The tab used its kept session before, so a missing connection is a loss. */
  resumed: boolean;
}

// --- PostgreSQL schema sync ---

/** The CREATE text `postgres_schema_ddl` read, and how much of the schema it covers. */
export type PgSchemaDdl = MysqlSchemaDdl;

export interface PgColumn {
  name: string;
  type: string;
  notNull: boolean;
  default: string | null;
  identity: "always" | "byDefault" | null;
  generated: string | null;
  collation: string | null;
}

export interface PgConstraint {
  name: string;
  kind: "primary" | "unique" | "foreign" | "check" | "exclusion";
  def: string;
  refTable: string | null;
}

export interface PgIndex {
  name: string;
  unique: boolean;
  tail: string;
}

/** What the PostgreSQL or SQLite sync says about a schema or a change: `code` picks the `pgsync.note.<code>` text, `params` fill it. */
export interface PgNote {
  code:
    | "partition"
    | "partitioned"
    | "foreignTable"
    | "indexUnreadable"
    | "dropTable"
    | "dropColumn"
    | "recreateColumn"
    | "addNotNull"
    | "narrowType"
    | "changeType"
    | "dropConstraint"
    | "dropIndex"
    | "dropSequence"
    | "dropMatview"
    | "dropView"
    | "viewAgain"
    | "viewsAgain"
    | "virtualTable"
    | "tableUnreadable"
    | "dropTrigger"
    | "notNull";
  /** Names and types to put in the text; `side` ("A" or "B") on the notes of a plan. */
  params: Record<string, string>;
}

export interface PgSchemaModel {
  database: string;
  schema: string;
  tables: {
    name: string;
    columns: PgColumn[];
    constraints: PgConstraint[];
    indexes: PgIndex[];
  }[];
  views: {
    name: string;
    materialized: boolean;
    populated: boolean;
    definition: string;
    /** A plain view's options, e.g. `security_invoker=true`. */
    options: string[];
    columns: { name: string; type: string }[];
    deps: string[];
    /** The columns of tables it reads; an empty `column` is a whole row. */
    uses: { table: string; column: string }[];
    indexes: PgIndex[];
  }[];
  sequences: {
    name: string;
    type: string;
    start: string;
    increment: string;
    min: string;
    max: string;
    cache: string;
    cycle: boolean;
    ownedBy: { table: string; column: string } | null;
  }[];
  /** What the sync leaves alone and why. */
  notes: PgNote[];
}

/** One change of a PostgreSQL or SQLite sync plan: `create` and `drop` make or remove the whole object. */
export interface PgSyncItem {
  /** Stable across plans of the same two schemas. */
  id: string;
  /** `sequence`: PostgreSQL only; `trigger`: SQLite only. */
  object: "table" | "view" | "sequence" | "trigger";
  /** The table, view, sequence or trigger it belongs to. */
  name: string;
  kind: "create" | "drop" | "alter" | "replace";
  label: string;
  sql: string;
  /** Deletes data or a schema object for good: unchecked until the user asks. */
  destructive: boolean;
  warnings: PgNote[];
}

export interface PgSyncPlan {
  items: PgSyncItem[];
  notes: PgNote[];
}

/** They ran in one transaction: on an `error` nothing was kept, `done` is how far it got. */
export interface PgSyncReport {
  statements: string[];
  done: number;
  error: string | null;
  /** B was no longer what the plan was made from: nothing ran. */
  stale: boolean;
}

// --- PostgreSQL dump and restore ---

/** What the PostgreSQL Dump dialog sends to `postgresDump`. */
export interface PgDumpOptions {
  content: DumpContent;
  /** Only these schemas; null is every schema of the database. */
  schemas: string[] | null;
  /** DROP … IF EXISTS before the objects are created. */
  dropObjects: boolean;
  triggers: boolean;
  /** Functions and procedures. */
  routines: boolean;
  /** For rows alone: the file starts with SET session_replication_role = replica, so loading skips triggers and foreign key checks (needs a superuser). */
  replica: boolean;
}

/** A schema of the Dump dialog's list; rows and bytes are the server's estimates. */
export interface PgDumpSchema {
  name: string;
  tables: number;
  views: number;
  rows: number;
  bytes: number;
}

/** What a database holds, for the Dump dialog. */
export interface PgDumpPlan {
  schemas: PgDumpSchema[];
}

/** What `postgresDump` wrote. */
export interface PgDumpReport {
  path: string;
  schemas: number;
  tables: number;
  views: number;
  triggers: number;
  /** Functions and procedures. */
  routines: number;
  rows: number;
  bytes: number;
  elapsedMs: number;
}

/** What a .sql file would do to a PostgreSQL database, found without running it. */
export interface PgRestoreScan {
  fileName: string;
  bytes: number;
  /** Statements in the file, numbered as the restore numbers them. */
  statements: number;
  /** Schemas, tables, views, sequences, types, functions, triggers and extensions it creates, as "TABLE public.orders". */
  created: NameList;
  /** What DROP, TRUNCATE and DELETE without a WHERE remove, as "DROP TABLE public.orders". */
  dropped: NameList;
  /** Tables INSERT and COPY … FROM STDIN add rows to, once per run of statements. */
  loaded: NameList;
  /** Existing objects UPDATE, ALTER, GRANT/REVOKE … ON and DELETE … WHERE change, as "ALTER TABLE public.orders", each once. */
  changed: NameList;
  /** Left out: psql commands, database-level and role statements. */
  outside: NameList;
}

/** A scanned file; `token` stands for it in `postgresRestoreRun`. */
export interface PgRestorePick extends PgRestoreScan {
  token: string;
}

/** What the PostgreSQL Restore dialog sends to `postgresRestoreRun`. */
export interface PgRestoreOptions {
  /** Create this database first and restore into it; null restores into the chosen database. */
  newDatabase: string | null;
  /** Record statements the server refuses and carry on, instead of stopping at the first. */
  continueOnErrors: boolean;
}

// --- SQLite database ---

/** What `sqliteDatabaseInfo` reads from the file and its PRAGMAs. */
export interface SqliteDatabaseInfo {
  path: string;
  /** The database file alone, without a `-wal` file beside it. */
  fileBytes: number;
  /** The SQLite library DBique opens the file with. */
  sqliteVersion: string;
  pageSize: number;
  pageCount: number;
  freelistCount: number;
  journalMode: string;
  encoding: string;
  userVersion: number;
  /** "none", "full" or "incremental". */
  autoVacuum: string;
  /** The user's objects; SQLite's own `sqlite_…` ones are not counted. */
  tables: number;
  views: number;
  indexes: number;
  triggers: number;
}

/** What `sqliteBackup` wrote. */
export interface SqliteBackupReport {
  path: string;
  bytes: number;
}

// --- SQLite dump and restore ---

/** What the SQLite Dump dialog sends to `sqliteDump`. */
export interface SqliteDumpOptions {
  content: DumpContent;
  /** Only these tables, with their indexes and triggers; null is every table and the views. */
  tables: string[] | null;
}

// --- SQLite table tools ---

export interface SqliteTableColumn {
  name: string;
  /** As declared; empty for a column declared without a type. */
  dataType: string;
  notNull: boolean;
  default: string | null;
  /** Position in the primary key from 1; 0 when not in it. */
  primaryKey: number;
  generated: "virtual" | "stored" | null;
  /** A hidden column of a virtual table, which SELECT * leaves out. */
  hidden: boolean;
}

export interface SqliteTableIndex {
  name: string;
  unique: boolean;
  /** "c": CREATE INDEX, "u": a UNIQUE constraint, "pk": the PRIMARY KEY. */
  origin: "c" | "u" | "pk";
  /** Has a WHERE. */
  partial: boolean;
  /** Key columns in index order; name null for an expression. */
  columns: { name: string | null; desc: boolean }[];
}

export interface SqliteForeignKey {
  columns: string[];
  refTable: string;
  /** Empty when the key points at the parent's primary key. */
  refColumns: string[];
  onUpdate: string;
  onDelete: string;
}

export interface SqliteTableDetails {
  name: string;
  kind: "table" | "view" | "virtual";
  withoutRowid: boolean;
  strict: boolean;
  columns: SqliteTableColumn[];
  indexes: SqliteTableIndex[];
  foreignKeys: SqliteForeignKey[];
  /** CREATE TRIGGER text as stored. */
  triggers: { name: string; definition: string }[];
  /** The stored CREATE text, then the indexes and triggers of the table. */
  ddl: string;
}

// --- SQLite table structure edits ---

export interface SqliteColumnDef {
  name: string;
  /** Desired side only: the name the column has now, when it is renamed. */
  renamedFrom?: string | null;
  /** As declared; empty for a column without a type. */
  columnType: string;
  nullable: boolean;
  default: MysqlColumnDefault;
  /** A generated column, which the editor keeps as written. */
  generated: MysqlGenerated | null;
}

export interface SqliteIndexDef {
  name: string;
  unique: boolean;
  /** Key columns in index order; name null for an expression. */
  columns: { name: string | null; desc: boolean }[];
  /** A partial index's condition. */
  where: string | null;
  /** Loaded side: the stored CREATE INDEX. */
  sql: string | null;
}

/** Chosen when the table is created; an edit keeps them. */
export interface SqliteTableOptions {
  strict: boolean;
  withoutRowid: boolean;
}

export interface SqliteTableDef {
  columns: SqliteColumnDef[];
  /** Column names in key order. */
  primaryKey: string[];
  /** The indexes made by CREATE INDEX. */
  indexes: SqliteIndexDef[];
  options: SqliteTableOptions;
  /** Loaded side: the stored CREATE TABLE. */
  sql: string;
  /** Loaded side: the stored CREATE TRIGGER of each of the table's triggers. */
  triggers: string[];
}

// --- SQLite schema sync ---

/** A view or trigger of a SQLite database, as stored. */
export interface SqliteSchemaObject {
  name: string;
  /** A trigger's table or view; a view's own name. */
  table: string;
  sql: string;
}

/** A SQLite database (`main` or attached) as the sync reads it. The plan and report are PostgreSQL's types. */
export interface SqliteSchemaModel {
  schema: string;
  tables: { name: string; def: SqliteTableDef }[];
  views: SqliteSchemaObject[];
  triggers: SqliteSchemaObject[];
  /** What the sync leaves out and why. */
  notes: PgNote[];
}

// --- SQLite result tools ---

/** Why a SQLite result cannot be edited: not a plain one-table SELECT, not a table of the file (gone, temporary or attached), or read through a view. */
export type SqliteReadOnly = "query" | "missing" | "view";

/** What editing a result as one SQLite table needs from the schema. */
export interface SqliteEditInfo {
  /** Null: the result can be edited. */
  readOnly: SqliteReadOnly | null;
  /** The columns that find a row again: the primary key, else `rowid`. */
  key: string[];
  /** `key` is the rowid: the table has no primary key. */
  rowid: boolean;
  /** Columns that accept NULL. */
  nullable: string[];
  /** Generated columns: no value can be written to them. */
  locked: string[];
  /** The table's columns, and `rowid` where it has one. */
  columns: NewCell[];
}
