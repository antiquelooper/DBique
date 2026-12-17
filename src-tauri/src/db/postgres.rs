//! PostgreSQL: a server like MySQL, but a connection cannot change databases (there is no `USE`),
//! so a session keeps a small pool of connections per database, each pool made when its
//! database is first used, all through the session's one SSH tunnel. A script borrows one
//! connection for all its statements, while the tree and completion borrow others, so a long
//! query holds up neither. A connection that comes back is reset to how it started, so no
//! setting, temporary table or prepared statement of one script reaches the next. A query tab
//! that keeps its session has a connection of its own instead (`session`), which is not reset.

pub mod exec;
pub mod session;
mod tls;
pub mod tools;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::Deref;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_postgres::config::SslMode;
use tokio_postgres::error::{DbError, ErrorPosition, SqlState};
use tokio_postgres::types::{FromSql, Kind as TypeKind, Type};
use tokio_postgres::{AsyncMessage, Client, Config, Row, SimpleQueryMessage};

use self::session::Kept;
use self::tls::Tls;
use super::mysql::exec::Notice;
use super::mysql::schema_names::{Collect, ColumnName, MAX_COLUMNS, SchemaNames};
use super::mysql::{
    ColumnInfo, ForeignKey, IndexInfo, SCHEMA_TABLE_LIMIT, SchemaSummary, TableDescription,
    TableInfo,
};
use super::{
    CONNECT_TIMEOUT, Capped, FIELD_LIMIT, LIST_LIMIT, ObjectKind, ObjectNode, QueryResult,
    float_value, int_value, lock,
};
use crate::error::{AppError, Result};
use crate::store::Connection;

/// Connections a database's pool lends at most; the next borrower waits for one to come back.
const POOL_SIZE: usize = 4;
/// An idle connection unused this long is closed instead of lent: firewalls and servers drop
/// quiet ones, and a pool per database would otherwise hold its connections until disconnect.
const IDLE_MAX: Duration = Duration::from_secs(5 * 60);
/// A quiet connection sends TCP keepalives after this long, so a path that silently dropped it
/// shows up as closed (the OS default is two hours).
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
/// Between unanswered keepalives. Left unset, Windows sends its ten within about 150 ms, so a
/// short network hiccup closes a healthy connection (with a tab's session or a running query).
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
/// What a connection that comes back is reset with: `DISCARD ALL` (after ending a transaction
/// left open, also one an error aborted), except that it keeps the statements the driver
/// prepared for itself, which it would go on using. The statements the user's SQL prepared go
/// after it, one by one.
const RESET: &str = "ROLLBACK; CLOSE ALL; SET SESSION AUTHORIZATION DEFAULT; RESET ALL; \
     UNLISTEN *; SELECT pg_advisory_unlock_all(); DISCARD PLANS; DISCARD TEMP; DISCARD SEQUENCES";
/// The user's schemas: users cannot create `pg_…` ones, which are the server's (`pg_catalog`,
/// `pg_toast`, the temporary ones).
pub(crate) const USER_SCHEMAS: &str =
    "left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema'";
/// Tables, partitioned tables, views, materialized views and foreign tables; a partitioned
/// table's partitions stay behind their parent.
pub(crate) const RELATIONS: &str =
    "c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition";
/// `public` first, so the caps cut other schemas before it.
pub(crate) const SCHEMA_ORDER: &str = "n.nspname <> 'public', n.nspname, c.relname";

/// Notices one statement may report; the rest are dropped.
const NOTICE_LIMIT: usize = 100;
/// The longest message kept, with its DETAIL and HINT (bytes): one can quote a whole query.
const NOTICE_BYTES: usize = 4096;

/// The notices (NOTICE, WARNING, INFO …) a connection received since they were last taken. The
/// task that reads the socket fills it, and hands a statement's reply to its caller only after
/// the notices that came before it, so what `take` returns once a statement is done is that
/// statement's.
#[derive(Clone, Default)]
pub(crate) struct Notices(Arc<Mutex<Pending>>);

/// What `Notices` holds: the kept notices, and how many more came past the limit.
#[derive(Default)]
struct Pending {
    kept: Vec<Notice>,
    dropped: u64,
}

impl Notices {
    fn push(&self, e: &DbError) {
        let mut all = lock(&self.0);
        if all.kept.len() >= NOTICE_LIMIT {
            all.dropped += 1;
        } else {
            let mut message = e.message().to_owned();
            if let Some(detail) = e.detail() {
                let _ = write!(message, "\nDETAIL: {detail}");
            }
            if let Some(hint) = e.hint() {
                let _ = write!(message, "\nHINT: {hint}");
            }
            if message.len() > NOTICE_BYTES {
                let mut end = NOTICE_BYTES;
                while !message.is_char_boundary(end) {
                    end -= 1;
                }
                message.truncate(end);
                message.push('…');
            }
            all.kept.push(Notice {
                severity: e.severity().to_owned(),
                message,
            });
        }
    }

    /// The notices since the last call, and how many more were dropped past the limit.
    pub(crate) fn take(&self) -> (Vec<Notice>, u64) {
        let taken = std::mem::take(&mut *lock(&self.0));
        (taken.kept, taken.dropped)
    }
}

/// The backend process ids of the connections this session has open: what the Activity panel
/// calls its own. Another DBique on the same machine, or the same user's other tools, are not.
#[derive(Clone, Default)]
struct Backends(Arc<Mutex<HashSet<i32>>>);

/// A connection's place in `Backends`, left when the connection is dropped.
struct BackendMark {
    backends: Backends,
    pid: i32,
}

impl Drop for BackendMark {
    fn drop(&mut self) {
        lock(&self.backends.0).remove(&self.pid);
    }
}

/// A connection and its notices.
pub(crate) struct Link {
    client: Client,
    notices: Notices,
    _backend: BackendMark,
}

/// A session: what connecting takes, and a pool per database. Cloning it is cheap.
#[derive(Clone)]
pub struct Db(Arc<Inner>);

struct Inner {
    /// Server, login and options; each pool adds its database.
    config: Config,
    tls: Tls,
    /// The database a connection goes to when none is named.
    default_db: String,
    pools: Mutex<HashMap<String, Arc<Pool>>>,
    /// The connections query tabs keep (`session`), by tab id.
    kept: Mutex<HashMap<String, Arc<Kept>>>,
    backends: Backends,
}

struct Pool {
    lent: Arc<Semaphore>,
    /// With the time each came back.
    idle: Mutex<Vec<(Link, Instant)>>,
}

impl Pool {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            lent: Arc::new(Semaphore::new(POOL_SIZE)),
            idle: Mutex::default(),
        })
    }
}

/// Closes the idle connections unused for `IDLE_MAX`, and forgets the pools that are left with
/// none and are not in use (a borrower, or one waiting to be, holds the pool), except `keep`.
fn sweep(pools: &mut HashMap<String, Arc<Pool>>, keep: &str) {
    pools.retain(|name, pool| {
        let mut idle = lock(&pool.idle);
        idle.retain(|(_, since)| since.elapsed() < IDLE_MAX);
        name == keep || !idle.is_empty() || Arc::strong_count(pool) > 1
    });
}

/// A connection borrowed from a pool. `release` gives it back; dropped instead, it closes.
pub struct Pooled {
    link: Link,
    pool: Arc<Pool>,
    permit: OwnedSemaphorePermit,
}

impl Deref for Pooled {
    type Target = Client;

    fn deref(&self) -> &Client {
        &self.link.client
    }
}

fn blank_to_none(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

impl Db {
    /// Nothing connects yet. Like libpq, a blank user is `postgres` and a blank database is the
    /// user's name.
    pub fn new(conn: &Connection, password: Option<&str>) -> Result<Self> {
        let user = blank_to_none(conn.username.as_deref()).unwrap_or("postgres");
        let mut config = Config::new();
        config
            .host(conn.host.as_str())
            .port(conn.port)
            .user(user)
            .connect_timeout(CONNECT_TIMEOUT)
            .keepalives_idle(KEEPALIVE_IDLE)
            .keepalives_interval(KEEPALIVE_INTERVAL)
            // The Activity panel tells the app's own backends by this name.
            .application_name("DBique")
            // Off is plain text, never upgraded behind the user's back; on fails without TLS.
            .ssl_mode(if conn.tls {
                SslMode::Require
            } else {
                SslMode::Disable
            });
        if let Some(password) = password.filter(|p| !p.is_empty()) {
            config.password(password);
        }
        if conn.read_only {
            // Every connection starts read-only and the reset keeps it so: the server refuses
            // the writes the statement check misses (a function that writes, called by SELECT).
            config.options("-c default_transaction_read_only=on");
        }
        Ok(Self(Arc::new(Inner {
            config,
            tls: Tls::new(conn)?,
            default_db: blank_to_none(conn.database.as_deref())
                .unwrap_or(user)
                .to_owned(),
            pools: Mutex::default(),
            kept: Mutex::default(),
            backends: Backends::default(),
        })))
    }

    /// A connection to `database` (`None` or blank: the default one), waiting while all of its
    /// pool's are lent out.
    pub async fn get(&self, database: Option<&str>) -> Result<Pooled> {
        let database = self.database(database);
        let pool = self.pool(database);
        let permit = Arc::clone(&pool.lent)
            .acquire_owned()
            .await
            .map_err(AppError::internal)?;
        self.take(database, pool, permit).await
    }

    pub(crate) fn database<'a>(&'a self, database: Option<&'a str>) -> &'a str {
        blank_to_none(database).unwrap_or(&self.0.default_db)
    }

    fn pool(&self, database: &str) -> Arc<Pool> {
        let mut pools = lock(&self.0.pools);
        sweep(&mut pools, database);
        Arc::clone(pools.entry(database.to_owned()).or_insert_with(Pool::new))
    }

    async fn take(
        &self,
        database: &str,
        pool: Arc<Pool>,
        permit: OwnedSemaphorePermit,
    ) -> Result<Pooled> {
        // One the server or the network dropped while it sat idle is left behind.
        let idle = std::iter::from_fn(|| lock(&pool.idle).pop())
            .find(|(l, since)| !l.client.is_closed() && since.elapsed() < IDLE_MAX);
        let link = match idle {
            Some((link, _)) => {
                // What the reset on its way back reported (`ROLLBACK` warns of no transaction).
                link.notices.take();
                link
            }
            None => self.connect(database, None).await?,
        };
        Ok(Pooled { link, pool, permit })
    }

    /// Connects to `database`, and reads and writes the socket in a task until the client is
    /// dropped or the server goes away. The task keeps the connection's notices; with `forward`
    /// every message also goes there (notifications of `LISTEN`).
    async fn connect(
        &self,
        database: &str,
        forward: Option<mpsc::UnboundedSender<AsyncMessage>>,
    ) -> Result<Link> {
        let mut config = self.0.config.clone();
        config.dbname(database);
        // The driver's own timeout covers reaching the server, not the login after it.
        let (client, mut connection) =
            tokio::time::timeout(CONNECT_TIMEOUT, config.connect(self.0.tls.clone()))
                .await
                .map_err(|_| AppError::Connection("Timed out connecting to PostgreSQL".into()))?
                .map_err(|e| AppError::Connection(error_text(&e, None)))?;
        let notices = Notices::default();
        let collect = notices.clone();
        tokio::spawn(async move {
            // Polling drives the socket, so it goes on after the receiver is gone.
            let mut messages = futures_util::stream::poll_fn(|cx| connection.poll_message(cx));
            while let Some(Ok(message)) = messages.next().await {
                if let AsyncMessage::Notice(notice) = &message {
                    collect.push(notice);
                }
                if let Some(tx) = &forward {
                    let _ = tx.send(message);
                }
            }
        });
        // Unlike the cancel token, the driver does not tell the process id.
        let pid = backend_pid(&client).await?;
        lock(&self.0.backends.0).insert(pid);
        Ok(Link {
            client,
            notices,
            _backend: BackendMark {
                backends: self.0.backends.clone(),
                pid,
            },
        })
    }

    /// Whether backend `pid` is one of this session's own connections (pooled, kept by a tab,
    /// or a listener's).
    pub fn is_own_backend(&self, pid: i32) -> bool {
        lock(&self.0.backends.0).contains(&pid)
    }

    /// A connection of its own to `database`, outside the pools, with the server's notices and
    /// notifications (`LISTEN`) on the receiver. It closes when the link is dropped.
    pub(crate) async fn open_unpooled(
        &self,
        database: Option<&str>,
    ) -> Result<(Link, mpsc::UnboundedReceiver<AsyncMessage>)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let link = self.connect(self.database(database), Some(tx)).await?;
        Ok((link, rx))
    }

    /// Runs `work` on a connection to `database` and gives the connection back.
    pub(crate) async fn with<T>(
        &self,
        database: Option<&str>,
        work: impl AsyncFnOnce(&Client) -> Result<T>,
    ) -> Result<T> {
        let c = self.get(database).await?;
        let out = work(&c).await;
        c.release();
        out
    }

    /// Closes every pool: idle connections now, lent ones as they come back. The connections
    /// tabs keep close too, rolling back what they had open.
    pub fn close(&self) {
        lock(&self.0.pools).clear();
        lock(&self.0.kept).clear();
    }

    /// What the server's cancel request is sent with: the same TLS as the connection.
    pub(crate) fn tls(&self) -> Tls {
        self.0.tls.clone()
    }
}

impl Pooled {
    /// Gives the connection back once `RESET` has run on it; one that cannot be reset closes.
    /// Its place stays taken until then, so the next borrower always gets a clean connection.
    pub fn release(self) {
        let Self { link, pool, permit } = self;
        if link.client.is_closed() {
            return;
        }
        tokio::spawn(async move {
            if reset(&link.client).await.is_ok() {
                lock(&pool.idle).push((link, Instant::now()));
            }
            drop(permit);
        });
    }

    /// What the server reported to this connection.
    pub(crate) fn notices(&self) -> &Notices {
        &self.link.notices
    }
}

/// The server process behind `c`.
async fn backend_pid(c: &Client) -> Result<i32> {
    let rows = c
        .simple_query("SELECT pg_backend_pid()")
        .await
        .map_err(|e| AppError::Connection(error_text(&e, None)))?;
    rows.iter()
        .find_map(|m| match m {
            SimpleQueryMessage::Row(row) => row.try_get(0).ok().flatten()?.parse().ok(),
            _ => None,
        })
        .ok_or_else(|| AppError::internal("The server did not tell its process id"))
}

async fn reset(c: &Client) -> Result<(), tokio_postgres::Error> {
    c.batch_execute(RESET).await?;
    let prepared = c
        .simple_query("SELECT name FROM pg_prepared_statements WHERE from_sql")
        .await?;
    for message in prepared {
        if let SimpleQueryMessage::Row(row) = message
            && let Some(name) = row.try_get(0)?
        {
            c.batch_execute(&format!("DEALLOCATE {}", quote_ident(name)))
                .await?;
        }
    }
    Ok(())
}

/// Builds the session and connects once to its database, so a login that fails fails here.
pub async fn connect(conn: &Connection, password: Option<&str>) -> Result<Db> {
    let db = Db::new(conn, password)?;
    ping(&db).await?;
    Ok(db)
}

/// `SELECT 1` on the default database. When all of its connections are lent out, the session is
/// in use and their statements report any failure, so there is nothing to ask.
pub async fn ping(db: &Db) -> Result<()> {
    let database = db.database(None);
    let pool = db.pool(database);
    let Ok(permit) = Arc::clone(&pool.lent).try_acquire_owned() else {
        return Ok(());
    };
    let c = db.take(database, pool, permit).await?;
    let pinged = c.simple_query("SELECT 1").await;
    c.release();
    pinged
        .map(|_| ())
        .map_err(|e| AppError::Connection(error_text(&e, None)))
}

// --- Errors ---

/// A PostgreSQL error the way psql shows it: severity, SQLSTATE and message, the line of `sql`
/// it points at, DETAIL and HINT. Errors that are not the server's (network, TLS, a refused
/// login method) in the driver's words. Neither carries the password.
pub(crate) fn error_text(e: &tokio_postgres::Error, sql: Option<&str>) -> String {
    let Some(db) = e.as_db_error() else {
        // The driver's words leave the reason (a refused connect, an untrusted certificate) to
        // the cause. It answers GSSAPI, SSPI and Kerberos requests alike with this cause and
        // exposes no error kind to match on.
        return match std::error::Error::source(e).map(ToString::to_string) {
            Some(cause) if cause == "unsupported authentication method" => {
                "The server asks for a login DBique does not support (GSSAPI/Kerberos or SSPI). \
                 Give this user a password login (scram-sha-256 or md5) in pg_hba.conf"
                    .into()
            }
            Some(cause) => format!("{e}: {cause}"),
            None => e.to_string(),
        };
    };
    let mut out = format!("{} {}: {}", db.severity(), db.code().code(), db.message());
    if let (Some(ErrorPosition::Original(position)), Some(sql)) = (db.position(), sql) {
        point_at(&mut out, sql, *position as usize);
    }
    if let Some(detail) = db.detail() {
        let _ = write!(out, "\nDETAIL: {detail}");
    }
    if let Some(hint) = db.hint() {
        let _ = write!(out, "\nHINT: {hint}");
    }
    out
}

/// Appends the line of `sql` holding character `position` (1-based) and a caret under it.
fn point_at(out: &mut String, sql: &str, position: usize) {
    let Some(at) = sql
        .char_indices()
        .map(|(i, _)| i)
        .chain([sql.len()])
        .nth(position.saturating_sub(1))
    else {
        return;
    };
    let start = sql[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = sql[at..].find('\n').map_or(sql.len(), |i| at + i);
    let label = format!("LINE {}: ", sql[..at].matches('\n').count() + 1);
    let column = label.chars().count() + sql[start..at].chars().count();
    let _ = write!(
        out,
        "\n{label}{}\n{}^",
        sql[start..end].trim_end_matches('\r'),
        " ".repeat(column)
    );
}

/// A failed statement as the user sees it. Text with several statements fails to prepare with
/// words about prepared statements, which the user never made.
pub(crate) fn query_error(e: &tokio_postgres::Error, sql: &str) -> AppError {
    if e.code() == Some(&SqlState::SYNTAX_ERROR)
        && e.as_db_error()
            .is_some_and(|db| db.message().starts_with("cannot insert multiple commands"))
    {
        return AppError::Query(
            "This text holds more than one statement; run them one at a time".into(),
        );
    }
    AppError::Query(error_text(e, Some(sql)))
}

pub(crate) fn pg_error(e: tokio_postgres::Error) -> AppError {
    AppError::Query(error_text(&e, None))
}

pub(crate) fn text(row: &Row, i: usize) -> Result<String> {
    row.try_get(i).map_err(AppError::internal)
}

/// Column `i` of `row` as a `T`; a type that does not match is an internal error, not a panic.
pub(crate) fn get<'a, T: FromSql<'a>>(row: &'a Row, i: usize) -> Result<T> {
    row.try_get(i).map_err(AppError::internal)
}

pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `"schema"."name"`.
pub(crate) fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name))
}

// --- Tree ---

/// `[]`: the databases one can connect to. `[db]`: its schemas. `[db, schema]`: its tables and
/// views, marked `view`, `matview` (materialized) and `foreign` (foreign tables).
pub async fn list_objects(db: &Db, path: &[String]) -> Result<Vec<ObjectNode>> {
    let node = |path: Vec<String>, kind, leaf, meta: Option<&str>| ObjectNode {
        name: path.last().cloned().unwrap_or_default(),
        path,
        kind,
        leaf,
        meta: meta.map(Into::into),
    };
    match path {
        [] => Ok(list_databases(db)
            .await?
            .into_iter()
            .map(|name| node(vec![name], ObjectKind::Database, false, None))
            .collect()),
        [database] => {
            let sql = format!(
                "SELECT n.nspname::text FROM pg_namespace n WHERE {USER_SCHEMAS} ORDER BY 1"
            );
            let rows = db
                .with(Some(database), async |c| {
                    c.query(&sql, &[]).await.map_err(pg_error)
                })
                .await?;
            rows.iter()
                .map(|row| {
                    let path = vec![database.clone(), text(row, 0)?];
                    Ok(node(path, ObjectKind::Schema, false, None))
                })
                .collect()
        }
        [database, schema] => {
            let sql = format!(
                "SELECT c.relname::text, c.relkind::text FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND {RELATIONS} ORDER BY 1"
            );
            let rows = db
                .with(Some(database), async |c| {
                    c.query(&sql, &[schema]).await.map_err(pg_error)
                })
                .await?;
            rows.iter()
                .map(|row| {
                    let meta = match text(row, 1)?.as_str() {
                        "v" => Some("view"),
                        "m" => Some("matview"),
                        "f" => Some("foreign"),
                        _ => None,
                    };
                    let path = vec![database.clone(), schema.clone(), text(row, 0)?];
                    Ok(node(path, ObjectKind::Table, true, meta))
                })
                .collect()
        }
        _ => Err(AppError::Invalid(
            "Path is too deep; tables have nothing to expand".into(),
        )),
    }
}

/// The databases one can connect to: not the templates, nor the ones that refuse connections or
/// this user.
pub async fn list_databases(db: &Db) -> Result<Vec<String>> {
    let rows = db
        .with(None, async |c| {
            c.query(
                "SELECT datname::text FROM pg_database WHERE datallowconn AND NOT datistemplate \
                 AND has_database_privilege(oid, 'CONNECT') ORDER BY 1",
                &[],
            )
            .await
            .map_err(pg_error)
        })
        .await?;
    rows.iter().map(|row| text(row, 0)).collect()
}

/// Tables, views and their columns with types in the user's schemas of `database`, for
/// completion. Names only, no values.
pub async fn schema_names(db: &Db, database: &str) -> Result<SchemaNames> {
    // One row past the column cap tells that more existed.
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, c.relkind IN ('v', 'm'), a.attname::text, \
         format_type(a.atttypid, a.atttypmod) \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         WHERE {RELATIONS} AND {USER_SCHEMAS} ORDER BY {SCHEMA_ORDER}, a.attnum LIMIT {}",
        MAX_COLUMNS + 1
    );
    db.with(Some(database), async |c| {
        let mut rows = pin!(
            c.query_raw(&sql, std::iter::empty::<&str>())
                .await
                .map_err(pg_error)?
        );
        let mut names = Collect::default();
        while let Some(row) = rows.next().await {
            let row = row.map_err(pg_error)?;
            let view: bool = row.try_get(2).map_err(AppError::internal)?;
            let column = row
                .try_get::<_, Option<String>>(3)
                .map_err(AppError::internal)?
                .map(|name| -> Result<ColumnName> {
                    Ok(ColumnName {
                        name,
                        column_type: text(&row, 4)?,
                    })
                })
                .transpose()?;
            let kind = if view { "view" } else { "table" };
            if !names.push(Some(text(&row, 0)?), text(&row, 1)?, kind, column) {
                break;
            }
        }
        Ok(names.finish())
    })
    .await
}

/// `schema.table(column type, ...)` lines for the AI prompt, capped by table count.
pub async fn schema_summary(db: &Db, database: Option<&str>) -> Result<String> {
    let sql = format!(
        "SELECT n.nspname::text, c.relname::text, a.attname::text, \
         format_type(a.atttypid, a.atttypmod) \
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE a.attnum > 0 AND NOT a.attisdropped AND {RELATIONS} AND {USER_SCHEMAS} \
         ORDER BY {SCHEMA_ORDER}, a.attnum"
    );
    db.with(database, async |c| {
        let mut rows = pin!(
            c.query_raw(&sql, std::iter::empty::<&str>())
                .await
                .map_err(pg_error)?
        );
        let mut summary = SchemaSummary::default();
        while let Some(row) = rows.next().await {
            let row = row.map_err(pg_error)?;
            summary.push(
                text(&row, 0)?,
                text(&row, 1)?,
                &text(&row, 2)?,
                &text(&row, 3)?,
                SCHEMA_TABLE_LIMIT,
            );
        }
        Ok(summary.finish())
    })
    .await
}

/// One statement, whole up to the row cap, on a connection of its own. The app runs statements
/// through `exec::run_script`; this serves `Session::execute`.
pub async fn execute(db: &Db, query: &str, database: Option<&str>) -> Result<QueryResult> {
    let name = db.database(database);
    db.with(database, async |c| {
        exec::run_statement(c, name, &Default::default(), query, None)
            .await
            .map_err(|f| f.error)
    })
    .await
}

// --- Values ---

/// A cell from PostgreSQL's text form by its column's type (a domain by its base type). Numbers
/// a JSON number holds exactly become one, `numeric` stays text, `bytea` becomes `0x…`; every
/// other type, extension types included, is the server's own text.
pub(crate) fn cell(ty: Option<&Type>, text: Option<&str>) -> Value {
    let Some(text) = text else {
        return Value::Null;
    };
    let Some(ty) = ty.map(base_type) else {
        return Value::String(text.to_owned());
    };
    let as_text = || Value::String(text.to_owned());
    if [Type::INT2, Type::INT4, Type::INT8].contains(ty) {
        text.parse().map_or_else(|_| as_text(), int_value)
    } else if [Type::FLOAT4, Type::FLOAT8].contains(ty) {
        // `NaN` and `Infinity` stay as the server writes them.
        match text.parse::<f64>() {
            Ok(f) if f.is_finite() => float_value(f),
            _ => as_text(),
        }
    } else if *ty == Type::BOOL {
        Value::Bool(text == "t")
    } else if *ty == Type::BYTEA {
        // The hex output format; the old escape format (`bytea_output`) stays as it is.
        text.strip_prefix("\\x")
            .map_or_else(as_text, |hex| Value::String(format!("0x{hex}")))
    } else {
        as_text()
    }
}

fn base_type(ty: &Type) -> &Type {
    match ty.kind() {
        TypeKind::Domain(base) => base_type(base),
        _ => ty,
    }
}

// --- MCP schema tools: names, types and counts only ---

/// `schema.table` and its kind, with the planner's row estimate for tables and materialized views.
pub async fn list_tables(db: &Db, database: Option<&str>) -> Result<Capped<TableInfo>> {
    let sql = format!(
        "SELECT n.nspname || '.' || c.relname, c.relkind::text, \
         CASE WHEN c.relkind IN ('r', 'p', 'm') AND c.reltuples >= 0 THEN c.reltuples::int8 END \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE {RELATIONS} AND {USER_SCHEMAS} ORDER BY {SCHEMA_ORDER} LIMIT {}",
        LIST_LIMIT + 1
    );
    let rows = db
        .with(database, async |c| {
            c.query(&sql, &[]).await.map_err(pg_error)
        })
        .await?;
    let tables = rows
        .iter()
        .map(|row| {
            let kind = match text(row, 1)?.as_str() {
                "p" => "partitioned table",
                "v" => "view",
                "m" => "materialized view",
                "f" => "foreign table",
                _ => "table",
            };
            let rows: Option<i64> = row.try_get(2).map_err(AppError::internal)?;
            Ok(TableInfo {
                name: text(row, 0)?,
                kind: kind.into(),
                rows: rows.and_then(|n| u64::try_from(n).ok()),
            })
        })
        .collect::<Result<_>>()?;
    Ok(Capped::new(tables, LIST_LIMIT))
}

/// Columns, primary key, indexes and foreign keys of `schema.table` (a bare name is in
/// `public`) from the catalogs; no row data is read.
pub async fn describe_table(
    db: &Db,
    database: Option<&str>,
    table: &str,
) -> Result<TableDescription> {
    let (schema, name) = table.split_once('.').unwrap_or(("public", table));
    db.with(database, async |c| {
        let found = c
            .query_opt(
                &format!(
                    "SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND c.relname = $2 AND {RELATIONS}"
                ),
                &[&schema, &name],
            )
            .await
            .map_err(pg_error)?;
        let Some(found) = found else {
            return Err(AppError::NotFound(format!("Table {table} not found")));
        };
        let oid: u32 = found.try_get(0).map_err(AppError::internal)?;
        let limit = FIELD_LIMIT as i64 + 1;
        let columns = c
            .query(
                "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                 EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid \
                         AND i.indisprimary AND a.attnum = ANY (i.indkey)), \
                 pg_get_expr(d.adbin, d.adrelid), \
                 CASE WHEN a.attidentity <> '' THEN 'identity' \
                      WHEN a.attgenerated <> '' THEN 'generated' ELSE '' END \
                 FROM pg_attribute a \
                 LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY a.attnum LIMIT $2",
                &[&oid, &limit],
            )
            .await
            .map_err(pg_error)?
            .iter()
            .map(|row| {
                let get = |i: usize| row.try_get(i).map_err(AppError::internal);
                Ok(ColumnInfo {
                    name: text(row, 0)?,
                    column_type: text(row, 1)?,
                    nullable: get(2)?,
                    key: if get(3)? { "PRI" } else { "" }.into(),
                    default: row.try_get(4).map_err(AppError::internal)?,
                    extra: text(row, 5)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let indexes = c
            .query(
                "SELECT ic.relname::text, i.indisunique, \
                 ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) \
                       FROM generate_series(1, i.indnkeyatts) AS k ORDER BY k) \
                 FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
                 WHERE i.indrelid = $1 ORDER BY 1",
                &[&oid],
            )
            .await
            .map_err(pg_error)?
            .iter()
            .map(|row| {
                Ok(IndexInfo {
                    name: text(row, 0)?,
                    unique: row.try_get(1).map_err(AppError::internal)?,
                    columns: row.try_get(2).map_err(AppError::internal)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let names = |key: &str, rel: &str| {
            format!(
                "ARRAY(SELECT a.attname::text FROM unnest(con.{key}) WITH ORDINALITY AS k(num, ord) \
                 JOIN pg_attribute a ON a.attrelid = con.{rel} AND a.attnum = k.num ORDER BY k.ord)"
            )
        };
        let foreign_keys = c
            .query(
                &format!(
                    "SELECT con.conname::text, {}, fn.nspname || '.' || fc.relname, {} \
                     FROM pg_constraint con JOIN pg_class fc ON fc.oid = con.confrelid \
                     JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
                     WHERE con.conrelid = $1 AND con.contype = 'f' ORDER BY 1",
                    names("conkey", "conrelid"),
                    names("confkey", "confrelid"),
                ),
                &[&oid],
            )
            .await
            .map_err(pg_error)?
            .iter()
            .map(|row| {
                Ok(ForeignKey {
                    name: text(row, 0)?,
                    columns: row.try_get(1).map_err(AppError::internal)?,
                    ref_table: text(row, 2)?,
                    ref_columns: row.try_get(3).map_err(AppError::internal)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(TableDescription {
            columns: Capped::new(columns, FIELD_LIMIT),
            indexes,
            foreign_keys,
        })
    })
    .await
}

/// The plan of one read statement from `EXPLAIN (COSTS OFF)` without ANALYZE, which plans it
/// without running it. `COSTS OFF` leaves out the cost and row estimates: they come from the
/// table statistics, and this serves the MCP server, which hands the plan to an AI agent.
pub async fn explain_plan(db: &Db, database: Option<&str>, query: &str) -> Result<String> {
    if !exec::pageable(query) {
        return Err(AppError::Invalid(
            "Only one read statement (SELECT, WITH … SELECT, VALUES, TABLE) can be explained"
                .into(),
        ));
    }
    let sql = format!("EXPLAIN (COSTS OFF) {}", exec::body(query));
    let rows = db
        .with(database, async |c| {
            c.query(&sql, &[]).await.map_err(|e| query_error(&e, &sql))
        })
        .await?;
    let mut out = String::new();
    for row in rows.iter().take(LIST_LIMIT) {
        let _ = writeln!(out, "{}", text(row, 0)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn cells_follow_the_column_type() {
        let cases = [
            (Type::INT4, "42", json!(42)),
            (Type::INT8, "9007199254740993", json!("9007199254740993")),
            (
                Type::INT8,
                "-9007199254740992",
                json!(-9007199254740992_i64),
            ),
            (Type::FLOAT4, "1.5", json!(1.5)),
            (Type::FLOAT8, "NaN", json!("NaN")),
            (Type::FLOAT8, "-Infinity", json!("-Infinity")),
            (
                Type::NUMERIC,
                "12345678901234567890.0123",
                json!("12345678901234567890.0123"),
            ),
            (Type::BOOL, "t", json!(true)),
            (Type::BOOL, "f", json!(false)),
            (Type::BYTEA, "\\xdeadbeef", json!("0xdeadbeef")),
            (Type::BYTEA, "\\x", json!("0x")),
            (
                Type::TIMESTAMPTZ,
                "2026-12-03 04:45:01+00",
                json!("2026-12-03 04:45:01+00"),
            ),
            (Type::INT4_ARRAY, "{1,2}", json!("{1,2}")),
        ];
        for (ty, text, want) in cases {
            assert_eq!(cell(Some(&ty), Some(text)), want, "{ty} {text}");
        }
        assert_eq!(cell(Some(&Type::INT4), None), Value::Null);
        // A type the driver does not know keeps the server's text.
        assert_eq!(cell(None, Some("(1,2)")), json!("(1,2)"));
        let domain = Type::new(
            "positive".into(),
            0,
            TypeKind::Domain(Type::INT4),
            "public".into(),
        );
        assert_eq!(cell(Some(&domain), Some("7")), json!(7));
    }

    #[test]
    fn pools_nobody_uses_are_forgotten() {
        let mut pools: HashMap<String, Arc<Pool>> = ["a", "b", "c"]
            .into_iter()
            .map(|name| (name.to_owned(), Pool::new()))
            .collect();
        // A borrower (or one waiting to be) holds its pool; the wanted one stays either way.
        let borrowed = Arc::clone(&pools["b"]);
        sweep(&mut pools, "c");
        let mut left: Vec<_> = pools.keys().map(String::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["b", "c"]);
        drop(borrowed);
        sweep(&mut pools, "c");
        assert_eq!(pools.len(), 1);
    }

    #[test]
    fn errors_point_at_the_statement_line() {
        let mut out = String::new();
        let caret = |n: usize| format!("{}^", " ".repeat(n));
        point_at(&mut out, "SELECT 1,\n  nope FROM t", 13);
        assert_eq!(out, format!("\nLINE 2:   nope FROM t\n{}", caret(10)));
        let mut out = String::new();
        point_at(&mut out, "SELECT 'é' FRM", 12);
        assert_eq!(out, format!("\nLINE 1: SELECT 'é' FRM\n{}", caret(19)));
        // Past the end: the error is at the end of the text.
        let mut out = String::new();
        point_at(&mut out, "SELECT (", 9);
        assert_eq!(out, format!("\nLINE 1: SELECT (\n{}", caret(16)));
        let mut out = String::new();
        point_at(&mut out, "SELECT", 50);
        assert!(out.is_empty());
    }
}
