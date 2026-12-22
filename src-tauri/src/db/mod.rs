pub mod mongo;
pub mod mysql;
pub mod postgres;
pub mod protect;
pub mod redis;
pub mod result_export;
pub mod sqlite;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::ssh::Tunnel;
use crate::store::{Connection, Kind};

/// Maximum rows (or keys) returned by one call.
pub const ROW_LIMIT: usize = 1000;
/// Cell bytes one result may hold at most. The row cap alone does not bound a result of wide
/// blobs or long texts: collection stops once a row has taken it past this, and marks the result
/// truncated. Whole rows only, a cell is never cut.
pub const RESULT_BYTE_LIMIT: usize = 64 * 1024 * 1024;

/// Locks `mutex`; the plain collections kept behind these are consistent whatever a panicking
/// holder did.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The PEM text of the connection's CA file, when the server's certificate is to be verified
/// with it. Read and checked before connecting: the drivers would drop what they cannot parse,
/// trust nothing, and report a failed handshake instead of the wrong file.
pub(crate) fn tls_ca_pem(conn: &Connection) -> Result<Option<Vec<u8>>> {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    let Some(path) = conn.tls_ca_file.as_deref() else {
        return Ok(None);
    };
    if !conn.tls || conn.tls_skip_verify {
        return Ok(None);
    }
    let pem = std::fs::read(path).map_err(|e| {
        AppError::Invalid(format!("Cannot read the CA certificate file {path}: {e}"))
    })?;
    let mut certs = CertificateDer::pem_slice_iter(&pem);
    match certs.next() {
        Some(Ok(_)) if certs.all(|c| c.is_ok()) => Ok(Some(pem)),
        _ => Err(AppError::Invalid(format!(
            "The CA certificate file {path} holds no PEM certificate"
        ))),
    }
}

/// Tables or collections an MCP schema listing shows at most.
pub const LIST_LIMIT: usize = 500;
/// Fields (columns or document paths) an MCP table or collection description shows at most.
pub const FIELD_LIMIT: usize = 200;

/// A capped list for the MCP schema tools, so a huge schema cannot flood the agent's context.
#[derive(Debug)]
pub struct Capped<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

impl<T> Capped<T> {
    /// Cuts `items` to `limit`; callers may fetch one extra item to detect that more existed.
    pub(crate) fn new(mut items: Vec<T>, limit: usize) -> Self {
        let truncated = items.len() > limit;
        items.truncate(limit);
        Self { items, truncated }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Database,
    /// PostgreSQL: the level between a database and its tables.
    Schema,
    Table,
    Collection,
    Key,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectNode {
    pub name: String,
    pub path: Vec<String>,
    pub kind: ObjectKind,
    pub leaf: bool,
    /// MySQL: `view` for a view. PostgreSQL: `view` or `matview` (materialized). Redis: a key's
    /// type (`hash`, `ReJSON-RL`, …) or a database's key count.
    pub meta: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub affected: Option<u64>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    /// MongoDB only: each result document as canonical Extended JSON, so BSON types
    /// survive for the document view. `rows` is then empty: the flat table is built from these
    /// where it is read (`mongo::table_rows`), so the result is sent once.
    pub documents: Option<Vec<Value>>,
    /// MySQL only: where each column comes from, so tools can write SQL against the base table.
    pub sources: Option<Vec<mysql::ColumnSource>>,
    /// Set when the server fetched only one page of the statement's rows.
    pub paging: Option<Paging>,
    /// MongoDB only: what the statement ran as.
    pub mongo: Option<MongoMeta>,
}

impl QueryResult {
    /// Rows of the result, also of a MongoDB one that holds only its `documents`.
    pub fn row_count(&self) -> usize {
        self.documents.as_ref().map_or(self.rows.len(), Vec::len)
    }
}

/// What a MongoDB statement ran as, so tools read the same query whatever syntax it was written in.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoMeta {
    /// The database it ran in.
    pub database: String,
    /// The command document of a `find` or `aggregate` as canonical Extended JSON, the form the
    /// result tools (editing, filters, export) read. `None` for other statements.
    pub command: Option<Value>,
    /// `use <db>`: the database the tab continues in.
    pub select: Option<String>,
}

/// Which page of a statement's rows a result holds. `rows` is that page only; page N is fetched
/// by running the statement again (not a cursor), so rows can shift between pages.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paging {
    /// 0-based.
    pub page: usize,
    pub page_size: usize,
    /// Rows exist after this page.
    pub has_more: bool,
    /// All rows of the statement, once known: the last page shows it, `Count` asks for it.
    pub total: Option<u64>,
    /// How far `total` can be trusted.
    #[serde(skip_serializing_if = "TotalKind::is_exact")]
    pub total_kind: TotalKind,
}

/// How exact a `Paging::total` is. MongoDB counts without a filter come from collection metadata
/// and a count that takes too long gives up with what it has seen so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TotalKind {
    #[default]
    Exact,
    /// `~N`: the server's estimate.
    Estimate,
    /// `N+`: at least this many.
    AtLeast,
}

impl TotalKind {
    fn is_exact(&self) -> bool {
        *self == Self::Exact
    }
}

/// An open connection to one server. Every variant is a cheap, cloneable handle,
/// so callers clone it out of the session cache instead of holding the cache lock.
#[derive(Clone)]
pub enum Session {
    /// A pool, and the connections query tabs keep.
    MySql(mysql::Db),
    /// A pool per database, opened as each is first used.
    Postgres(postgres::Db),
    Mongo(mongodb::Client),
    Redis(::redis::aio::ConnectionManager),
    /// The file to open: SQLite holds no connection between operations.
    Sqlite(sqlite::Db),
}

impl Session {
    /// Connects and pings, so a returned session is known to work.
    pub async fn connect(conn: &Connection, password: Option<&str>) -> Result<Self> {
        match conn.kind {
            Kind::Mysql => mysql::connect(conn, password).await.map(Self::MySql),
            Kind::Postgres => postgres::connect(conn, password).await.map(Self::Postgres),
            Kind::Mongodb => mongo::connect(conn, password, None).await.map(Self::Mongo),
            Kind::Redis => redis::connect(conn, password).await.map(Self::Redis),
            Kind::Sqlite => sqlite::connect(conn).await.map(Self::Sqlite),
        }
    }

    /// Like `connect`, through the connection's SSH tunnel when it has one. The
    /// session works only while the tunnel lives, so the two are kept together.
    pub async fn connect_tunneled(
        conn: &Connection,
        password: Option<&str>,
        ssh_secret: Option<&str>,
    ) -> Result<(Self, Option<Tunnel>)> {
        let Some(ssh) = &conn.ssh else {
            return Ok((Self::connect(conn, password).await?, None));
        };
        // The driver checks the certificate against the host it dials, and has no separate name
        // for it: through a SOCKS proxy it dials the real host instead of the tunnel's local end.
        if conn.kind == Kind::Mongodb && conn.tls {
            let tunnel = Tunnel::open_socks(ssh, ssh_secret, &conn.host, conn.port).await?;
            let client = mongo::connect(conn, password, Some(tunnel.port())).await?;
            return Ok((Self::Mongo(client), Some(tunnel)));
        }
        let tunnel = Tunnel::open(ssh, ssh_secret, &conn.host, conn.port).await?;
        let session = Self::connect(&tunnel.routed(conn), password).await?;
        Ok((session, Some(tunnel)))
    }

    /// The MySQL pool, for the MySQL-only dump, restore and schema commands.
    pub fn mysql(&self) -> Result<&mysql_async::Pool> {
        self.mysql_db().map(|db| &**db)
    }

    /// The MySQL pool with the connections query tabs keep, for the commands of a query tab.
    pub fn mysql_db(&self) -> Result<&mysql::Db> {
        match self {
            Self::MySql(db) => Ok(db),
            _ => Err(AppError::Invalid("This needs a MySQL connection".into())),
        }
    }

    /// The PostgreSQL pools, for the PostgreSQL-only commands.
    pub fn postgres(&self) -> Result<&postgres::Db> {
        match self {
            Self::Postgres(db) => Ok(db),
            _ => Err(AppError::Invalid(
                "This needs a PostgreSQL connection".into(),
            )),
        }
    }

    /// The MongoDB client, for the MongoDB-only tool commands.
    pub fn mongo(&self) -> Result<&mongodb::Client> {
        match self {
            Self::Mongo(client) => Ok(client),
            _ => Err(AppError::Invalid("This needs a MongoDB connection".into())),
        }
    }

    /// The Redis handle, for the Redis-only key commands.
    pub fn redis(&self) -> Result<&::redis::aio::ConnectionManager> {
        match self {
            Self::Redis(manager) => Ok(manager),
            _ => Err(AppError::Invalid("Only Redis connections have keys".into())),
        }
    }

    /// The SQLite file, for the SQLite-only commands.
    pub fn sqlite(&self) -> Result<&sqlite::Db> {
        match self {
            Self::Sqlite(db) => Ok(db),
            _ => Err(AppError::Invalid("This needs a SQLite connection".into())),
        }
    }

    pub async fn close(self) {
        match self {
            Self::MySql(db) => {
                db.close();
                // Best effort: the server drops the connections anyway once the socket closes.
                let _ = mysql_async::Pool::clone(&db).disconnect().await;
            }
            Self::Postgres(db) => db.close(),
            Self::Sqlite(db) => db.close(),
            _ => {}
        }
    }

    /// A round trip to the server, as `connect` makes: an error means this session no longer
    /// reaches it (server stopped, network gone), so the cached one should go.
    pub async fn ping(&self) -> Result<()> {
        match self {
            Self::MySql(pool) => mysql::ping(pool).await,
            Self::Postgres(db) => postgres::ping(db).await,
            Self::Mongo(client) => mongo::ping(client).await,
            Self::Redis(manager) => redis::ping(manager).await,
            Self::Sqlite(db) => sqlite::ping(db).await,
        }
    }

    /// Lazy tree: `[]` lists the top level, `[db]` lists a database's tables, collections or
    /// keys. `filter` narrows names: a Redis glob/substring, elsewhere a case-insensitive substring.
    pub async fn list_objects(
        &self,
        conn: &Connection,
        path: &[String],
        filter: Option<&str>,
    ) -> Result<Vec<ObjectNode>> {
        let filter = filter.filter(|f| !f.is_empty());
        match self {
            Self::MySql(pool) => mysql::list_objects(pool, path).await,
            Self::Postgres(db) => postgres::list_objects(db, path).await,
            Self::Mongo(client) => mongo::list_objects(client, path).await,
            Self::Redis(manager) => {
                return redis::list_objects(manager, target_db(conn, None), path, filter).await;
            }
            Self::Sqlite(db) => sqlite::list_objects(db, path).await,
        }
        .map(|nodes| retain_matching(nodes, filter))
    }

    /// Runs one query. `database` overrides the connection's default database. A read-only
    /// connection refuses a write before it reaches the server. The app uses this for an approved
    /// Redis run; the MySQL and MongoDB arms serve the integration tests (the app runs those through
    /// `exec::run_script`).
    pub async fn execute(
        &self,
        conn: &Connection,
        query: &str,
        database: Option<&str>,
    ) -> Result<QueryResult> {
        if conn.read_only && protect::is_write(conn.kind, query) {
            return Err(protect::refused(conn));
        }
        let started = Instant::now();
        let db = target_db(conn, database);
        let mut result = match self {
            Self::MySql(pool) => mysql::execute(pool, query, db).await,
            Self::Postgres(pg) => postgres::execute(pg, query, db).await,
            Self::Mongo(client) => mongo::execute(client, query, db).await,
            Self::Redis(manager) => redis::execute(manager, query, db).await,
            Self::Sqlite(file) => sqlite::execute(file, query).await,
        }?;
        result.elapsed_ms = elapsed_ms(started);
        Ok(result)
    }

    /// Schema metadata (names and types only, never row values) for the AI prompt.
    pub async fn schema_summary(
        &self,
        conn: &Connection,
        database: Option<&str>,
    ) -> Result<String> {
        let db = target_db(conn, database);
        match self {
            Self::MySql(pool) => mysql::schema_summary(pool, db).await,
            Self::Postgres(pg) => postgres::schema_summary(pg, db).await,
            Self::Mongo(client) => mongo::schema_summary(client, db).await,
            Self::Redis(_) => Ok(String::new()),
            Self::Sqlite(db) => sqlite::schema_summary(db).await,
        }
    }
}

/// Milliseconds since `since`, saturating.
pub(crate) fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The explicit database wins over the connection default; blank means unset.
pub(crate) fn target_db<'a>(conn: &'a Connection, database: Option<&'a str>) -> Option<&'a str> {
    let pick = |d: Option<&'a str>| d.map(str::trim).filter(|d| !d.is_empty());
    pick(database).or_else(|| pick(conn.database.as_deref()))
}

fn single_level(path: &[String]) -> Result<Option<&str>> {
    match path {
        [] => Ok(None),
        [db] => Ok(Some(db)),
        _ => Err(AppError::Invalid(
            "Path is too deep; only databases can be expanded".into(),
        )),
    }
}

/// Table and collection listings are small, so filtering after fetching is cheap enough.
fn retain_matching(mut nodes: Vec<ObjectNode>, filter: Option<&str>) -> Vec<ObjectNode> {
    if let Some(filter) = filter {
        let needle = filter.to_lowercase();
        nodes.retain(|n| n.name.to_lowercase().contains(&needle));
    }
    nodes
}

/// Integers beyond 2^53 lose precision in JS numbers, so they become strings.
pub(crate) fn int_value(v: i128) -> Value {
    const MAX_EXACT: i128 = 1 << 53;
    if (-MAX_EXACT..=MAX_EXACT).contains(&v) {
        Value::from(v as i64)
    } else {
        Value::String(v.to_string())
    }
}

/// NaN and infinities are not valid JSON numbers.
pub(crate) fn float_value(f: f64) -> Value {
    serde_json::Number::from_f64(f).map_or_else(|| Value::String(f.to_string()), Value::Number)
}

pub(crate) fn hex_value(bytes: &[u8]) -> Value {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("0x");
    push_hex(&mut s, bytes);
    Value::String(s)
}

/// Appends `bytes` as lowercase hex, two digits each.
pub(crate) fn push_hex(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0xf)]));
    }
}

/// Text when it is valid UTF-8, otherwise hex.
pub(crate) fn bytes_value(bytes: &[u8]) -> Value {
    match std::str::from_utf8(bytes) {
        Ok(s) => Value::String(s.to_string()),
        Err(_) => hex_value(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_beyond_2_pow_53_become_strings() {
        assert_eq!(int_value(1 << 53), Value::from(9_007_199_254_740_992_i64));
        assert_eq!(
            int_value(-(1 << 53)),
            Value::from(-9_007_199_254_740_992_i64)
        );
        assert_eq!(int_value((1 << 53) + 1), Value::from("9007199254740993"));
        assert_eq!(
            int_value(u64::MAX as i128),
            Value::from("18446744073709551615")
        );
        assert_eq!(int_value(-(1 << 53) - 1), Value::from("-9007199254740993"));
    }

    #[test]
    fn bytes_are_text_or_hex() {
        assert_eq!(bytes_value(b"abc"), Value::from("abc"));
        assert_eq!(
            bytes_value(&[0xde, 0xad, 0xbe, 0xef]),
            Value::from("0xdeadbeef")
        );
        assert_eq!(hex_value(&[]), Value::from("0x"));
        let all: Vec<u8> = (0..=255).collect();
        let old: String = all.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex_value(&all), Value::String(format!("0x{old}")));
        assert_eq!(float_value(f64::NAN), Value::from("NaN"));
        assert_eq!(float_value(1.5), Value::from(1.5));
    }

    #[test]
    fn a_total_says_how_far_it_can_be_trusted_only_when_it_is_not_exact() {
        let paging = |total_kind| {
            serde_json::to_value(Paging {
                page: 0,
                page_size: 100,
                has_more: true,
                total: Some(1234),
                total_kind,
            })
            .unwrap()
        };
        // MySQL's paging, and every exact total, keep their shape.
        assert_eq!(
            paging(TotalKind::Exact),
            serde_json::json!({"page": 0, "pageSize": 100, "hasMore": true, "total": 1234})
        );
        assert_eq!(paging(TotalKind::Estimate)["totalKind"], "estimate");
        assert_eq!(paging(TotalKind::AtLeast)["totalKind"], "atLeast");
    }

    #[test]
    fn explicit_database_wins_over_default() {
        let conn = Connection {
            attached: Vec::new(),
            id: String::new(),
            name: "c".into(),
            folder_id: None,
            kind: Kind::Mysql,
            host: "h".into(),
            port: 1,
            username: None,
            database: Some("app".into()),
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: false,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        };
        assert_eq!(target_db(&conn, Some("other")), Some("other"));
        assert_eq!(target_db(&conn, None), Some("app"));
        assert_eq!(target_db(&conn, Some(" ")), Some("app"));
    }

    #[test]
    fn ca_file_must_exist_and_hold_pem_certificates() {
        let dir = tempfile::tempdir().unwrap();
        let ca = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");
        let garbage = dir.path().join("garbage.pem");
        std::fs::write(&garbage, "not a certificate").unwrap();
        let with = |path: &str, skip: bool| Connection {
            attached: Vec::new(),
            id: String::new(),
            name: "c".into(),
            folder_id: None,
            kind: Kind::Mysql,
            host: "h".into(),
            port: 1,
            username: None,
            database: None,
            tls: true,
            tls_ca_file: Some(path.into()),
            tls_skip_verify: skip,
            srv: false,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        };
        assert!(tls_ca_pem(&with(ca, false)).unwrap().is_some());
        for bad in [
            garbage.to_str().unwrap(),
            dir.path().join("missing.pem").to_str().unwrap(),
        ] {
            assert!(matches!(
                tls_ca_pem(&with(bad, false)),
                Err(AppError::Invalid(_))
            ));
            // Nothing is verified, so the file is not needed.
            assert_eq!(tls_ca_pem(&with(bad, true)).unwrap(), None);
        }
    }

    #[test]
    fn filters_names_case_insensitively() {
        let node = |name: &str| ObjectNode {
            name: name.into(),
            path: vec![name.into()],
            kind: ObjectKind::Table,
            leaf: true,
            meta: None,
        };
        let nodes = vec![node("Orders"), node("order_items"), node("users")];
        let names = |nodes: Vec<ObjectNode>| nodes.into_iter().map(|n| n.name).collect::<Vec<_>>();
        assert_eq!(
            names(retain_matching(nodes.clone(), Some("ORDER"))),
            ["Orders", "order_items"]
        );
        assert_eq!(names(retain_matching(nodes, None)).len(), 3);
    }
}
