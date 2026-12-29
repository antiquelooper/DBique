pub mod dump;
pub mod exec;
pub mod schema_names;
pub mod session;
pub mod tools;

use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Deref;
use std::sync::{Arc, Mutex};

use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{
    ChangeUserOpts, Column, Conn, Opts, OptsBuilder, Params, Pool, Row, SslOpts, TextProtocol,
};
use serde::Serialize;
use serde_json::Value as Json;

use super::{
    CONNECT_TIMEOUT, Capped, FIELD_LIMIT, LIST_LIMIT, ObjectKind, ObjectNode, QueryResult,
    RESULT_BYTE_LIMIT, ROW_LIMIT, bytes_value, float_value, hex_value, int_value, protect,
    single_level, tls_ca_pem,
};
use crate::error::{AppError, Result};
use crate::store::{Connection, Kind};

/// Tables described to the AI at most, to keep the prompt bounded.
pub(super) const SCHEMA_TABLE_LIMIT: usize = 200;
/// MySQL reports this character set number for binary strings and blobs.
pub(super) const BINARY_CHARSET: u16 = 63;
/// The server's own schemas; schema exploration only wants the user's.
pub(super) const SYSTEM_SCHEMAS: [&str; 4] =
    ["mysql", "sys", "information_schema", "performance_schema"];

/// A connection's session: the pool everything borrows from, and the connections query tabs keep
/// beside it.
#[derive(Clone)]
pub struct Db {
    pool: Pool,
    /// What the pool connects with, for the kept connections.
    opts: Opts,
    kept: Arc<Mutex<HashMap<String, session::Slot>>>,
}

impl Deref for Db {
    type Target = Pool;

    fn deref(&self) -> &Pool {
        &self.pool
    }
}

pub async fn connect(conn: &Connection, password: Option<&str>) -> Result<Db> {
    let mut opts = OptsBuilder::default()
        .ip_or_hostname(conn.host.clone())
        .tcp_port(conn.port)
        .user(conn.username.clone())
        .pass(password.filter(|p| !p.is_empty()))
        .db_name(conn.database.clone())
        .prefer_socket(false);
    if conn.tls {
        let mut ssl = SslOpts::default()
            .with_danger_accept_invalid_certs(conn.tls_skip_verify)
            .with_danger_skip_domain_validation(conn.tls_skip_verify)
            // Not a weakening: behind an SSH tunnel the driver dials 127.0.0.1, and this checks the
            // certificate against (and sends as SNI) the server's own name instead.
            .with_danger_tls_hostname_override(Some(conn.tls_name().to_owned()));
        if let Some(ca) = tls_ca_pem(conn)? {
            // Only the given CA, as the other engines do.
            ssl = ssl
                .with_root_certs(vec![ca.into()])
                .with_disable_built_in_roots(true);
        }
        opts = opts.ssl_opts(ssl);
    }
    // `setup`, not `init`: the pool resets a connection when it takes it back, which drops what
    // `init` set once.
    // MySQL 5.7's reset falls back to the server's character set (`latin1`), and text written
    // then was stored double-encoded.
    let mut setup = vec!["SET NAMES utf8mb4".into(), sql_mode_setup()];
    if conn.read_only {
        // Every connection starts read-only, so the server refuses writes from any command, not
        // only from queries typed in the editor.
        setup.push("SET SESSION TRANSACTION READ ONLY".into());
    }
    let opts = Opts::from(opts.setup(setup));
    let pool = Pool::new(opts.clone());
    let no_user = conn.username.as_deref().is_none_or(|u| u.trim().is_empty());
    ping(&pool).await.map_err(|e| match e {
        // Without a user name MySQL 8 does not refuse the login: it asks for `sha256_password`,
        // which the driver lacks, so the error would name a plugin instead of the missing user.
        // Newer servers refuse it as `Access denied for user ''`, which reads like a bad password.
        AppError::Connection(m)
            if no_user
                && (m.contains("Unknown authentication plugin")
                    || m.contains("Access denied for user ''")) =>
        {
            AppError::Connection("No user name: MySQL needs one to log in".into())
        }
        e => e,
    })?;
    Ok(Db {
        pool,
        opts,
        kept: Arc::default(),
    })
}

/// Session modes under which the SQL this app builds and splits means something else: with
/// NO_BACKSLASH_ESCAPES the `\'` of `quote_str` ends the string (a CSV cell could inject SQL), and
/// with ANSI_QUOTES `"x"` is a name and `SHOW CREATE` quotes names that way. The combination
/// modes that include ANSI_QUOTES go too: `@@sql_mode` lists them beside their parts, and setting
/// one back would bring ANSI_QUOTES back. Their other parts stay.
const FOREIGN_SQL_MODES: [&str; 8] = [
    "NO_BACKSLASH_ESCAPES",
    "ANSI_QUOTES",
    "ANSI",
    "DB2",
    "MAXDB",
    "MSSQL",
    "ORACLE",
    "POSTGRESQL",
];

/// The statement that drops `FOREIGN_SQL_MODES` from the session's `sql_mode` and keeps every
/// other mode. Each is matched as `,MODE,` in the comma-wrapped list, so `ANSI` leaves
/// `ANSI_QUOTES` alone and no empty entry is left behind.
pub fn sql_mode_setup() -> String {
    let modes = FOREIGN_SQL_MODES.iter().fold(
        "CONCAT(',', @@SESSION.sql_mode, ',')".to_string(),
        |list, mode| format!("REPLACE({list}, ',{mode},', ',')"),
    );
    format!("SET SESSION sql_mode = TRIM(BOTH ',' FROM {modes})")
}

pub(super) async fn ping(pool: &Pool) -> Result<()> {
    get_conn(pool)
        .await?
        .ping()
        .await
        .map_err(AppError::connection)
}

pub(super) async fn get_conn(pool: &Pool) -> Result<Conn> {
    // mysql_async has no connect timeout of its own.
    tokio::time::timeout(CONNECT_TIMEOUT, pool.get_conn())
        .await
        .map_err(|_| AppError::Connection("Timed out connecting to MySQL".into()))?
        .map_err(AppError::connection)
}

// --- Typed reads ---
//
// `Queryable::query::<T>`, `exec::<T>` and their `_first` forms convert rows with the panicking
// `FromRow::from_row`, and the release profile aborts on a panic: a NULL where this code expects
// text (MariaDB's `uca1400` collations have no character set) would kill the whole app. These
// helpers turn a row that does not convert into an `AppError` instead; clippy.toml bans the
// panicking calls everywhere else.

/// `row` as `T`, or an error naming the columns of the row that did not fit.
pub(super) fn row_as<T: FromRow>(row: Row) -> Result<T> {
    T::from_row_opt(row).map_err(|mysql_async::FromRowError(row)| {
        let names: Vec<_> = row.columns_ref().iter().map(|c| c.name_str()).collect();
        AppError::query(format!(
            "The server sent a row this app cannot read (columns: {})",
            names.join(", ")
        ))
    })
}

/// Column `name` of `row`; a missing or unconvertible one is an error.
pub(super) fn field<T: FromValue>(row: &Row, name: &str) -> Result<T> {
    row.get_opt::<T, _>(name)
        .ok_or_else(|| AppError::query(format!("The server's reply has no column {name}")))?
        .map_err(|_| AppError::query(format!("The server sent an unexpected value in {name}")))
}

/// All rows of `query` as `T`.
pub(super) async fn query_rows<T: FromRow + Send + 'static>(
    c: &mut impl Queryable,
    query: impl AsQuery,
) -> Result<Vec<T>> {
    #[allow(clippy::disallowed_methods)]
    let rows: Vec<Row> = c.query(query).await.map_err(AppError::query)?;
    rows.into_iter().map(row_as).collect()
}

/// The first row of `query` as `T`.
pub(super) async fn query_row<T: FromRow + Send + 'static>(
    c: &mut impl Queryable,
    query: impl AsQuery,
) -> Result<Option<T>> {
    #[allow(clippy::disallowed_methods)]
    let row: Option<Row> = c.query_first(query).await.map_err(AppError::query)?;
    row.map(row_as).transpose()
}

/// All rows of the statement as `T`.
pub(super) async fn exec_rows<T, S, P>(c: &mut impl Queryable, stmt: S, params: P) -> Result<Vec<T>>
where
    T: FromRow + Send + 'static,
    S: StatementLike,
    P: Into<Params> + Send,
{
    #[allow(clippy::disallowed_methods)]
    let rows: Vec<Row> = c.exec(stmt, params).await.map_err(AppError::query)?;
    rows.into_iter().map(row_as).collect()
}

/// The first row of the statement as `T`.
pub(super) async fn exec_row<T, S, P>(
    c: &mut impl Queryable,
    stmt: S,
    params: P,
) -> Result<Option<T>>
where
    T: FromRow + Send + 'static,
    S: StatementLike,
    P: Into<Params> + Send,
{
    #[allow(clippy::disallowed_methods)]
    let row: Option<Row> = c.exec_first(stmt, params).await.map_err(AppError::query)?;
    row.map(row_as).transpose()
}

// --- MariaDB ---

/// Whether the server is MariaDB, whose information_schema differs from MySQL's in places.
pub(super) async fn is_mariadb(c: &mut impl Queryable) -> Result<bool> {
    let version = query_row::<String>(c, "SELECT VERSION()").await?;
    Ok(version.is_some_and(|v| v.contains("MariaDB")))
}

/// MariaDB before 12, which ignores the `MAX_EXECUTION_TIME` hint.
pub(super) async fn is_legacy_mariadb(c: &mut impl Queryable) -> Result<bool> {
    let version = query_row::<String>(c, "SELECT VERSION()").await?;
    Ok(version.is_some_and(|v| mariadb_before_12(&v)))
}

fn mariadb_before_12(version: &str) -> bool {
    // MariaDB can report `5.5.5-10.11.6-MariaDB` to keep old replication clients working.
    let v = version.strip_prefix("5.5.5-").unwrap_or(version);
    version.contains("MariaDB")
        && v.split('.')
            .next()
            .and_then(|major| major.parse::<u32>().ok())
            .is_some_and(|major| major < 12)
}

/// Whether the server keeps `DESC` index parts. MySQL before 8.0 and MariaDB before 10.8 accept
/// the word but store every part ascending.
pub(super) async fn keeps_desc_indexes(c: &mut impl Queryable) -> Result<bool> {
    let version = query_row::<String>(c, "SELECT VERSION()").await?;
    Ok(version.is_some_and(|v| desc_indexes_kept(&v)))
}

fn desc_indexes_kept(version: &str) -> bool {
    let v = version.strip_prefix("5.5.5-").unwrap_or(version);
    let mut parts = v.split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0));
    let major_minor = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if version.contains("MariaDB") {
        major_minor >= (10, 8)
    } else {
        major_minor >= (8, 0)
    }
}

/// `SELECT {rest}` that the server stops after `ms` milliseconds. MySQL (and MariaDB 12+) take
/// the optimizer hint; older MariaDB takes `SET STATEMENT max_statement_time` (seconds) instead.
pub(super) fn timed_select(rest: &str, ms: u32, legacy_mariadb: bool) -> String {
    if legacy_mariadb {
        format!(
            "SET STATEMENT max_statement_time={} FOR SELECT {rest}",
            f64::from(ms) / 1000.0
        )
    } else {
        format!("SELECT /*+ MAX_EXECUTION_TIME({ms}) */ {rest}")
    }
}

/// A MariaDB `COLUMN_DEFAULT`. MySQL reports the raw value (`x@y`); MariaDB reports SQL text:
/// a quoted literal (`'x@y'`), the text `NULL`, a number or an expression.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MariaDefault {
    Null,
    /// A string or number default, as its value.
    Literal(String),
    /// A function call or other expression, as written.
    Expr(String),
}

pub(super) fn mariadb_default(raw: &str) -> MariaDefault {
    if raw == "NULL" {
        return MariaDefault::Null;
    }
    if let Some(value) = unquote(raw) {
        return MariaDefault::Literal(value);
    }
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    let number = digits.parse::<f64>().is_ok_and(f64::is_finite)
        && digits.starts_with(|c: char| c.is_ascii_digit());
    let bits = raw
        .strip_prefix("b'")
        .and_then(|r| r.strip_suffix('\''))
        .is_some_and(|b| !b.is_empty() && b.bytes().all(|c| matches!(c, b'0' | b'1')));
    if number || bits {
        MariaDefault::Literal(raw.to_string())
    } else {
        MariaDefault::Expr(raw.to_string())
    }
}

/// The value inside a single-quoted SQL string: `''` is a quote and a backslash starts an
/// escape. `None` when `text` is not exactly one such string.
fn unquote(text: &str) -> Option<String> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' if chars.next() == Some('\'') => out.push('\''),
            '\'' => return None,
            '\\' => out.push(match chars.next()? {
                '0' => '\0',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'Z' => '\u{1a}',
                'b' => '\u{8}',
                other => other,
            }),
            c => out.push(c),
        }
    }
    Some(out)
}

/// A column default for display: the value, without MariaDB's SQL quoting, and `None` for NULL
/// or none.
pub(super) fn plain_default(raw: Option<String>, mariadb: bool) -> Option<String> {
    if !mariadb {
        return raw;
    }
    match mariadb_default(&raw?) {
        MariaDefault::Null => None,
        MariaDefault::Literal(text) | MariaDefault::Expr(text) => Some(text),
    }
}

pub async fn list_objects(pool: &Pool, path: &[String]) -> Result<Vec<ObjectNode>> {
    let db = single_level(path)?;
    let mut c = get_conn(pool).await?;
    Ok(match db {
        None => query_rows::<String>(&mut c, "SHOW DATABASES")
            .await?
            .into_iter()
            .map(|name| ObjectNode {
                path: vec![name.clone()],
                name,
                kind: ObjectKind::Database,
                leaf: false,
                meta: None,
            })
            .collect(),
        Some(db) => exec_rows::<(String, String), _, _>(
            &mut c,
            "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
            (db,),
        )
        .await?
        .into_iter()
        .map(|(name, kind)| ObjectNode {
            path: vec![db.to_string(), name.clone()],
            name,
            kind: ObjectKind::Table,
            leaf: true,
            // Lets the tree menus tell views, and MariaDB's sequences and tables with a row
            // history, from tables.
            meta: match kind.as_str() {
                "VIEW" => Some("view".into()),
                "SEQUENCE" => Some("sequence".into()),
                "SYSTEM VERSIONED" => Some("versioned".into()),
                _ => None,
            },
        })
        .collect(),
    })
}

/// How a result cell is rendered as a SQL literal, decided by the column type the same way
/// `text_cell` decides the JSON form.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColumnKind {
    /// Integers, floats, DECIMAL, YEAR: bare in SQL (big ones arrive as strings).
    Number,
    /// The cell is `0x…` hex: written back as `X'…'`.
    Binary,
    #[default]
    Text,
}

/// Where one result column comes from; `None` fields mean a computed column (`COUNT(*)`, an
/// expression). Names are the base table's, not the aliases of the query; `alias` is the table's
/// name in the query, which tells two uses of one table (a self join) apart. `schema` is
/// PostgreSQL's, where `db` is the database; the other engines leave it empty.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnSource {
    pub db: Option<String>,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub alias: Option<String>,
    pub column: Option<String>,
    pub kind: ColumnKind,
}

fn column_source(col: &Column) -> ColumnSource {
    let own = |s: std::borrow::Cow<str>| (!s.is_empty()).then(|| s.into_owned());
    let table = own(col.org_table_str());
    // A column of a table always names its schema; without a table there is nothing to point at.
    let origin = table.is_some();
    ColumnSource {
        db: origin.then(|| own(col.schema_str())).flatten(),
        schema: None,
        column: origin.then(|| own(col.org_name_str())).flatten(),
        alias: origin.then(|| own(col.table_str())).flatten(),
        table,
        kind: column_kind(col.column_type(), col.character_set()),
    }
}

pub(super) fn column_kind(ty: ColumnType, charset: u16) -> ColumnKind {
    use ColumnType::*;
    match ty {
        MYSQL_TYPE_TINY
        | MYSQL_TYPE_SHORT
        | MYSQL_TYPE_LONG
        | MYSQL_TYPE_INT24
        | MYSQL_TYPE_LONGLONG
        | MYSQL_TYPE_YEAR
        | MYSQL_TYPE_FLOAT
        | MYSQL_TYPE_DOUBLE
        | MYSQL_TYPE_DECIMAL
        | MYSQL_TYPE_NEWDECIMAL => ColumnKind::Number,
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => ColumnKind::Binary,
        // Temporal and JSON values are text on the wire even though they report the binary charset.
        MYSQL_TYPE_DATE
        | MYSQL_TYPE_NEWDATE
        | MYSQL_TYPE_TIME
        | MYSQL_TYPE_TIME2
        | MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2
        | MYSQL_TYPE_JSON => ColumnKind::Text,
        _ if charset == BINARY_CHARSET => ColumnKind::Binary,
        _ => ColumnKind::Text,
    }
}

/// Pooled connections keep the schema of their last `USE`, and the pool's reset on return
/// (COM_RESET_CONNECTION) keeps it too, so always select the target. With no target, changing to
/// the same user goes back to the connection's own database (none) instead of a leftover `USE`.
pub(super) async fn use_db(c: &mut Conn, db: Option<&str>) -> Result<()> {
    match db {
        Some(db) => c.query_drop(format!("USE {}", quote_ident(db))).await,
        None => c.change_user(ChangeUserOpts::default()).await,
    }
    .map_err(AppError::query)
}

/// Runs one statement over the text protocol and returns the first result set.
pub async fn execute(pool: &Pool, query: &str, db: Option<&str>) -> Result<QueryResult> {
    let mut c = get_conn(pool).await?;
    use_db(&mut c, db).await?;
    run_on(Some(pool), &mut c, query, ROW_LIMIT)
        .await
        .map_err(AppError::query)
}

/// `KILL QUERY` from a second connection for the statement running on server connection `id`,
/// which ends it with error 1317 and leaves its connection usable.
pub(super) async fn kill_query(pool: &Pool, id: u32) -> Result<()> {
    get_conn(pool)
        .await?
        .query_drop(format!("KILL QUERY {id}"))
        .await
        .map_err(AppError::query)
}

/// Ends a result the caller has read enough of. Dropped as it is, the rest is read and thrown away
/// before the connection is used again, which for a big table is every remaining row; killing
/// the statement makes the server stop and the drain here swallows the error it ends with. Run
/// while `result` still holds the connection, so the kill cannot reach another user of it. A write
/// is left to finish (a statement cut in half is worse than a drained one), and a failed kill
/// leaves the drain as it was.
pub(super) async fn stop_stream(
    pool: &Pool,
    id: u32,
    query: &str,
    result: &mut mysql_async::QueryResult<'_, '_, TextProtocol>,
) {
    if !protect::is_write(Kind::Mysql, query) && kill_query(pool, id).await.is_ok() {
        while result.next().await.is_ok_and(|row| row.is_some()) {}
    }
}

/// The first result set of `query` on `c` (server connection `c.id()`), at most `limit` rows
/// (`truncated` says there were more). The server's error comes back unmapped so a script can tell
/// a cancelled statement (error 1317) and a dead connection from an ordinary failure. `pool` is
/// what kills the statement past the limit; without one it runs to its end.
pub(super) async fn run_on(
    pool: Option<&Pool>,
    c: &mut Conn,
    query: &str,
    limit: usize,
) -> Result<QueryResult, mysql_async::Error> {
    let id = c.id();
    let mut result = c.query_iter(query).await?;
    let columns = result.columns().unwrap_or_default();
    if columns.is_empty() {
        return Ok(QueryResult {
            affected: Some(result.affected_rows()),
            ..QueryResult::default()
        });
    }
    let mut rows = Vec::new();
    let mut truncated = false;
    let mut bytes = 0;
    while let Some(row) = result.next().await? {
        // Whole rows only: the budget is checked before a row is taken, so a cell is never cut.
        if rows.len() == limit || bytes >= RESULT_BYTE_LIMIT {
            match pool {
                // The rest of the result would be read and thrown away otherwise.
                Some(pool) => stop_stream(pool, id, query, &mut result).await,
                None => while result.next().await?.is_some() {},
            }
            truncated = true;
            break;
        }
        bytes += (0..columns.len())
            .map(|i| match row.as_ref(i) {
                Some(mysql_async::Value::Bytes(b)) => b.len(),
                _ => 0,
            })
            .sum::<usize>();
        rows.push(
            columns
                .iter()
                .enumerate()
                .map(|(i, col)| cell(col, row.as_ref(i)))
                .collect(),
        );
    }
    Ok(QueryResult {
        columns: columns.iter().map(|c| c.name_str().into_owned()).collect(),
        rows,
        truncated,
        sources: Some(columns.iter().map(column_source).collect()),
        ..QueryResult::default()
    })
}

/// The `schema.table(column type, ...)` lines of `schema_summary`: at most `SCHEMA_TABLE_LIMIT`
/// tables, and a closing line that counts the ones left out, so the model knows how much it does
/// not see.
#[derive(Default)]
pub(super) struct SchemaSummary {
    out: String,
    current: (String, String),
    tables: usize,
    omitted: usize,
}

impl SchemaSummary {
    /// One column; the rows of a table come together.
    pub(super) fn push(
        &mut self,
        schema: String,
        table: String,
        column: &str,
        ty: &str,
        limit: usize,
    ) {
        if (&self.current.0, &self.current.1) != (&schema, &table) {
            if self.tables == limit {
                self.omitted += 1;
            } else {
                if self.tables > 0 {
                    self.out.push_str(")\n");
                }
                self.tables += 1;
                let _ = write!(self.out, "{schema}.{table}(");
            }
            self.current = (schema, table);
        } else if self.omitted == 0 {
            self.out.push_str(", ");
        }
        if self.omitted == 0 {
            let _ = write!(self.out, "{column} {ty}");
        }
    }

    pub(super) fn finish(mut self) -> String {
        if self.tables > 0 {
            self.out.push_str(")\n");
        }
        if self.omitted > 0 {
            let plural = if self.omitted == 1 { "" } else { "s" };
            let _ = writeln!(self.out, "… {} more table{plural} not listed", self.omitted);
        }
        self.out
    }
}

/// `schema.table(column type, ...)` lines from information_schema, capped by table count.
pub async fn schema_summary(pool: &Pool, db: Option<&str>) -> Result<String> {
    let mut c = get_conn(pool).await?;
    let base = "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, COLUMN_TYPE \
                FROM information_schema.COLUMNS WHERE ";
    let order = " ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION";
    let mut result = match db {
        Some(db) => c
            .exec_iter(format!("{base}TABLE_SCHEMA = ?{order}"), (db,))
            .await
            .map_err(AppError::query)?,
        None => c
            .exec_iter(
                format!(
                    "{base}TABLE_SCHEMA NOT IN \
                     ('mysql', 'sys', 'information_schema', 'performance_schema'){order}"
                ),
                (),
            )
            .await
            .map_err(AppError::query)?,
    };
    let mut summary = SchemaSummary::default();
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        let (schema, table, column, ty): (String, String, String, String) = row_as(row)?;
        summary.push(schema, table, &column, &ty, SCHEMA_TABLE_LIMIT);
    }
    Ok(summary.finish())
}

#[derive(Debug)]
pub struct TableInfo {
    pub name: String,
    /// `BASE TABLE` or `VIEW`.
    pub kind: String,
    /// The server's estimate (exact only for MyISAM); `None` for views.
    pub rows: Option<u64>,
}

#[derive(Debug)]
pub struct ColumnInfo {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    /// `PRI`, `UNI`, `MUL` or empty.
    pub key: String,
    pub default: Option<String>,
    pub extra: String,
}

#[derive(Debug)]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Debug)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    /// `schema.table`.
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

#[derive(Debug)]
pub struct TableDescription {
    pub columns: Capped<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKey>,
}

/// Databases without the server's own schemas.
pub async fn list_databases(pool: &Pool) -> Result<Vec<String>> {
    let mut c = get_conn(pool).await?;
    let mut names = query_rows::<String>(&mut c, "SHOW DATABASES").await?;
    names.retain(|n| !SYSTEM_SCHEMAS.contains(&n.to_lowercase().as_str()));
    names.sort();
    Ok(names)
}

pub async fn list_tables(pool: &Pool, db: &str) -> Result<Capped<TableInfo>> {
    let mut c = get_conn(pool).await?;
    let rows = exec_rows::<(String, String, Option<u64>), _, _>(
        &mut c,
        "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME LIMIT ?",
        (db, LIST_LIMIT as u64 + 1),
    )
    .await?;
    let tables = rows
        .into_iter()
        .map(|(name, kind, rows)| TableInfo { name, kind, rows })
        .collect();
    Ok(Capped::new(tables, LIST_LIMIT))
}

/// Columns, indexes and foreign keys from information_schema; no row data is read.
pub async fn describe_table(pool: &Pool, db: &str, table: &str) -> Result<TableDescription> {
    let mut c = get_conn(pool).await?;
    let mariadb = is_mariadb(&mut c).await?;
    let columns = exec_rows::<(String, String, String, String, Option<String>, String), _, _>(
        &mut c,
        "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA \
         FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
         ORDER BY ORDINAL_POSITION LIMIT ?",
        (db, table, FIELD_LIMIT as u64 + 1),
    )
    .await?;
    if columns.is_empty() {
        return Err(AppError::NotFound(format!("Table {db}.{table} not found")));
    }
    let columns = columns
        .into_iter()
        .map(
            |(name, column_type, nullable, key, default, extra)| ColumnInfo {
                name,
                column_type,
                nullable: nullable == "YES",
                key,
                default: plain_default(default, mariadb),
                extra,
            },
        )
        .collect();

    let mut indexes: Vec<IndexInfo> = Vec::new();
    let rows = exec_rows::<(String, i64, Option<String>), _, _>(
        &mut c,
        "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME FROM information_schema.STATISTICS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
         ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX",
        (db, table),
    )
    .await?;
    for (name, non_unique, column) in rows {
        // Functional index parts have no column name.
        let column = column.unwrap_or_else(|| "(expression)".into());
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(column),
            _ => indexes.push(IndexInfo {
                name,
                unique: non_unique == 0,
                columns: vec![column],
            }),
        }
    }

    let mut foreign_keys: Vec<ForeignKey> = Vec::new();
    let rows = exec_rows::<(String, String, String, String, String), _, _>(
        &mut c,
        "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, \
         REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
         ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
        (db, table),
    )
    .await?;
    for (name, column, ref_schema, ref_table, ref_column) in rows {
        match foreign_keys.last_mut() {
            Some(fk) if fk.name == name => {
                fk.columns.push(column);
                fk.ref_columns.push(ref_column);
            }
            _ => foreign_keys.push(ForeignKey {
                name,
                columns: vec![column],
                ref_table: format!("{ref_schema}.{ref_table}"),
                ref_columns: vec![ref_column],
            }),
        }
    }

    Ok(TableDescription {
        columns: Capped::new(columns, FIELD_LIMIT),
        indexes,
        foreign_keys,
    })
}

pub(super) fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

pub(super) fn cell(col: &Column, value: Option<&mysql_async::Value>) -> Json {
    match value {
        None | Some(mysql_async::Value::NULL) => Json::Null,
        Some(mysql_async::Value::Bytes(bytes)) => {
            text_cell(col.column_type(), col.character_set(), bytes)
        }
        // The text protocol only yields bytes; keep a readable fallback anyway.
        Some(other) => Json::String(other.as_sql(true)),
    }
}

/// Maps a text-protocol cell to JSON by its column type.
fn text_cell(ty: ColumnType, charset: u16, bytes: &[u8]) -> Json {
    use ColumnType::*;
    let text = || String::from_utf8_lossy(bytes);
    match ty {
        MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_LONG | MYSQL_TYPE_INT24
        | MYSQL_TYPE_LONGLONG | MYSQL_TYPE_YEAR => text()
            .parse::<i128>()
            .map_or_else(|_| bytes_value(bytes), int_value),
        MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => text()
            .parse::<f64>()
            .map_or_else(|_| bytes_value(bytes), float_value),
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => Json::String(text().into_owned()),
        MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2 => Json::String(text().replacen(' ', "T", 1)),
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => hex_value(bytes),
        // These report the binary charset too but are text on the wire.
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE | MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2
        | MYSQL_TYPE_JSON => bytes_value(bytes),
        _ if charset == BINARY_CHARSET => hex_value(bytes),
        _ => bytes_value(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ColumnType::*;

    const UTF8MB4: u16 = 255;

    #[test]
    fn maps_text_protocol_values() {
        assert_eq!(
            text_cell(MYSQL_TYPE_LONGLONG, BINARY_CHARSET, b"42"),
            Json::from(42)
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_LONGLONG, BINARY_CHARSET, b"18446744073709551615"),
            Json::from("18446744073709551615")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_NEWDECIMAL, BINARY_CHARSET, b"12.30"),
            Json::from("12.30")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_DOUBLE, BINARY_CHARSET, b"1.5"),
            Json::from(1.5)
        );
        assert_eq!(
            text_cell(
                MYSQL_TYPE_DATETIME,
                BINARY_CHARSET,
                b"2024-01-02 03:04:05.123"
            ),
            Json::from("2024-01-02T03:04:05.123")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_DATE, BINARY_CHARSET, b"2024-01-02"),
            Json::from("2024-01-02")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_VAR_STRING, BINARY_CHARSET, b"ab"),
            Json::from("0x6162")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_BLOB, UTF8MB4, b"text"),
            Json::from("text")
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_JSON, BINARY_CHARSET, br#"{"a":1}"#),
            Json::from(r#"{"a":1}"#)
        );
        assert_eq!(
            text_cell(MYSQL_TYPE_BIT, BINARY_CHARSET, &[1]),
            Json::from("0x01")
        );
    }

    #[test]
    fn column_kind_follows_the_cell_mapping() {
        // A column is Binary exactly when `text_cell` renders its bytes as `0x…` hex.
        for (ty, charset, expected) in [
            (MYSQL_TYPE_LONGLONG, BINARY_CHARSET, ColumnKind::Number),
            (MYSQL_TYPE_NEWDECIMAL, BINARY_CHARSET, ColumnKind::Number),
            (MYSQL_TYPE_DOUBLE, BINARY_CHARSET, ColumnKind::Number),
            (MYSQL_TYPE_YEAR, BINARY_CHARSET, ColumnKind::Number),
            (MYSQL_TYPE_BIT, BINARY_CHARSET, ColumnKind::Binary),
            (MYSQL_TYPE_GEOMETRY, BINARY_CHARSET, ColumnKind::Binary),
            (MYSQL_TYPE_BLOB, BINARY_CHARSET, ColumnKind::Binary),
            (MYSQL_TYPE_VAR_STRING, BINARY_CHARSET, ColumnKind::Binary),
            (MYSQL_TYPE_BLOB, UTF8MB4, ColumnKind::Text),
            (MYSQL_TYPE_VAR_STRING, UTF8MB4, ColumnKind::Text),
            (MYSQL_TYPE_DATE, BINARY_CHARSET, ColumnKind::Text),
            (MYSQL_TYPE_DATETIME, BINARY_CHARSET, ColumnKind::Text),
            (MYSQL_TYPE_JSON, BINARY_CHARSET, ColumnKind::Text),
        ] {
            assert_eq!(column_kind(ty, charset), expected, "{ty:?}/{charset}");
            // UTF-8 bytes: only the binary mapping turns them into hex.
            let hex = text_cell(ty, charset, b"ab")
                .as_str()
                .is_some_and(|s| s.starts_with("0x"));
            assert_eq!(hex, expected == ColumnKind::Binary, "{ty:?}/{charset}");
        }
    }

    #[test]
    fn a_time_limit_uses_what_the_server_enforces() {
        for (version, legacy) in [
            ("8.0.36", false),
            ("11.4.2-MariaDB", true),
            ("10.11.6-MariaDB-1:10.11.6+maria~ubu2204", true),
            ("5.5.5-10.6.16-MariaDB", true),
            ("12.0.1-MariaDB", false),
            ("5.5.5-12.1.0-MariaDB", false),
        ] {
            assert_eq!(mariadb_before_12(version), legacy, "{version}");
        }
        assert_eq!(
            timed_select("COUNT(*) FROM t", 30_000, false),
            "SELECT /*+ MAX_EXECUTION_TIME(30000) */ COUNT(*) FROM t"
        );
        assert_eq!(
            timed_select("COUNT(*) FROM t", 1500, true),
            "SET STATEMENT max_statement_time=1.5 FOR SELECT COUNT(*) FROM t"
        );
    }

    #[test]
    fn descending_index_parts_need_mysql_8_or_mariadb_10_8() {
        for (version, kept) in [
            ("5.7.44", false),
            ("5.7.44-log", false),
            ("8.0.36", true),
            ("8.4.3", true),
            ("10.6.16-MariaDB", false),
            ("5.5.5-10.6.16-MariaDB", false),
            ("10.8.8-MariaDB", true),
            ("10.11.6-MariaDB-1:10.11.6+maria~ubu2204", true),
            ("5.5.5-11.4.2-MariaDB", true),
        ] {
            assert_eq!(desc_indexes_kept(version), kept, "{version}");
        }
    }

    #[test]
    fn quotes_identifiers() {
        assert_eq!(quote_ident("a`b"), "`a``b`");
    }

    #[test]
    fn schema_summary_lists_tables_and_counts_the_ones_left_out() {
        let summary = |limit: usize, rows: &[(&str, &str, &str)]| {
            let mut s = SchemaSummary::default();
            for (table, column, ty) in rows {
                s.push("db".into(), table.to_string(), column, ty, limit);
            }
            s.finish()
        };
        let rows = [
            ("a", "id", "int"),
            ("a", "name", "text"),
            ("b", "id", "int"),
            ("c", "id", "int"),
            ("c", "x", "int"),
            ("d", "id", "int"),
        ];
        assert_eq!(
            summary(10, &rows),
            "db.a(id int, name text)\ndb.b(id int)\ndb.c(id int, x int)\ndb.d(id int)\n"
        );
        // Columns of the tables past the limit are not listed, only the tables counted.
        assert_eq!(
            summary(2, &rows),
            "db.a(id int, name text)\ndb.b(id int)\n… 2 more tables not listed\n"
        );
        assert_eq!(
            summary(3, &rows),
            "db.a(id int, name text)\ndb.b(id int)\ndb.c(id int, x int)\n… 1 more table not listed\n"
        );
        assert_eq!(summary(2, &[]), "");
    }

    #[test]
    fn mariadb_reports_defaults_as_sql_text() {
        use MariaDefault::*;
        let literal = |s: &str| Literal(s.to_string());
        for (raw, expected) in [
            ("NULL", Null),
            ("'x@y'", literal("x@y")),
            ("''", literal("")),
            ("'it''s'", literal("it's")),
            (r"'a\\b\nc\0'", literal("a\\b\nc\0")),
            ("'NULL'", literal("NULL")),
            ("0", literal("0")),
            ("-5", literal("-5")),
            ("1.50", literal("1.50")),
            ("1e3", literal("1e3")),
            ("b'101'", literal("b'101'")),
            ("current_timestamp()", Expr("current_timestamp()".into())),
            ("uuid()", Expr("uuid()".into())),
            ("(1 + 1)", Expr("(1 + 1)".into())),
            ("0x0102", Expr("0x0102".into())),
            ("inf", Expr("inf".into())),
            // Not one string: an expression that merely starts and ends with a quote.
            ("'a' 'b'", Expr("'a' 'b'".into())),
        ] {
            assert_eq!(mariadb_default(raw), expected, "{raw}");
        }
        assert_eq!(
            plain_default(Some("'x@y'".into()), true),
            Some("x@y".into())
        );
        assert_eq!(plain_default(Some("NULL".into()), true), None);
        assert_eq!(plain_default(None, true), None);
        // MySQL's value is shown as it is, even when it looks like SQL.
        assert_eq!(plain_default(Some("'x'".into()), false), Some("'x'".into()));
    }
}
