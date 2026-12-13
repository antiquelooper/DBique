//! PostgreSQL: server info, activity (`pg_stat_activity`) and LISTEN/NOTIFY.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_postgres::AsyncMessage;

use crate::db::postgres::{Db, Link, pg_error, quote_ident};
use crate::db::redis::tools::streams::{StopReason, StreamStart};
use crate::db::{ROW_LIMIT, lock};
use crate::error::{AppError, Result};

// --- Server info ---

/// Settings listed at most (`pg_settings` has about 400), and databases.
const SETTING_LIMIT: usize = 2000;
const DATABASE_LIMIT: usize = 1000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub name: String,
    pub value: String,
    /// `8kB`, `MB`, `ms`, … The value counts in it; none for plain numbers and text.
    pub unit: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSize {
    pub name: String,
    /// Bytes; none when this user may not connect to it (the server refuses to measure it).
    pub size: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    /// `version()`: the server's full banner.
    pub version: String,
    pub server_version: String,
    pub uptime_seconds: i64,
    /// Client backends connected now, this app's included.
    pub connections: i64,
    /// Databases that are not templates. Their sizes come with `database_sizes`: measuring them
    /// reads the disk, which the panel's auto refresh must not do.
    pub database_count: i64,
    pub settings: Vec<Setting>,
    /// Settings were cut at `SETTING_LIMIT`.
    pub truncated: bool,
}

pub async fn server_info(db: &Db) -> Result<ServerInfo> {
    db.with(None, async |c| {
        let head = c
            .query_one(
                "SELECT version(), current_setting('server_version'), \
                 extract(epoch FROM now() - pg_postmaster_start_time())::bigint, \
                 (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'), \
                 (SELECT count(*) FROM pg_database WHERE NOT datistemplate)",
                &[],
            )
            .await
            .map_err(pg_error)?;
        // A setting the user may not read comes back without a value.
        let settings = c
            .query(
                &format!(
                    "SELECT name, setting, unit FROM pg_settings ORDER BY name LIMIT {}",
                    SETTING_LIMIT + 1
                ),
                &[],
            )
            .await
            .map_err(pg_error)?;
        Ok(ServerInfo {
            version: head.try_get(0).map_err(AppError::internal)?,
            server_version: head.try_get(1).map_err(AppError::internal)?,
            uptime_seconds: head.try_get(2).map_err(AppError::internal)?,
            connections: head.try_get(3).map_err(AppError::internal)?,
            database_count: head.try_get(4).map_err(AppError::internal)?,
            truncated: settings.len() > SETTING_LIMIT,
            settings: settings
                .iter()
                .take(SETTING_LIMIT)
                .map(|r| {
                    Ok(Setting {
                        name: r.try_get(0).map_err(AppError::internal)?,
                        value: r
                            .try_get::<_, Option<String>>(1)
                            .map_err(AppError::internal)?
                            .unwrap_or_default(),
                        unit: r.try_get(2).map_err(AppError::internal)?,
                    })
                })
                .collect::<Result<_>>()?,
        })
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct DatabaseSizes {
    pub items: Vec<DatabaseSize>,
    /// Cut at `DATABASE_LIMIT`.
    pub truncated: bool,
}

/// Every database with its size on disk. Reads each one's files: ask when the user looks.
pub async fn database_sizes(db: &Db) -> Result<DatabaseSizes> {
    let rows = db
        .with(None, async |c| {
            c.query(
                &format!(
                    "SELECT datname::text, CASE WHEN has_database_privilege(oid, 'CONNECT') \
                     THEN pg_database_size(oid) END \
                     FROM pg_database WHERE NOT datistemplate ORDER BY 1 LIMIT {}",
                    DATABASE_LIMIT + 1
                ),
                &[],
            )
            .await
            .map_err(pg_error)
        })
        .await?;
    Ok(DatabaseSizes {
        truncated: rows.len() > DATABASE_LIMIT,
        items: rows
            .iter()
            .take(DATABASE_LIMIT)
            .map(|r| {
                Ok(DatabaseSize {
                    name: r.try_get(0).map_err(AppError::internal)?,
                    size: r.try_get(1).map_err(AppError::internal)?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

// --- Activity ---

/// A statement is shown cut at this many characters.
const QUERY_CHARS: usize = 4000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backend {
    pub pid: i32,
    pub user: Option<String>,
    pub database: Option<String>,
    pub app: String,
    /// `address:port`; none on a Unix socket.
    pub client: Option<String>,
    pub state: Option<String>,
    /// `Lock:relation`, `IO:DataFileRead`, … while it waits.
    pub wait: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub query_start: Option<i64>,
    /// Since `query_start`.
    pub seconds: Option<i64>,
    /// The running or last statement.
    pub query: Option<String>,
    /// `client backend`, `autovacuum worker`, …
    pub kind: String,
    /// This app's own connection: the panel cannot cancel or end it.
    pub own: bool,
}

#[derive(Debug, Serialize)]
pub struct Activity {
    pub rows: Vec<Backend>,
    pub truncated: bool,
}

pub async fn activity(db: &Db) -> Result<Activity> {
    let sql = format!(
        "SELECT pid, usename::text, datname::text, application_name, \
         CASE WHEN client_addr IS NULL THEN NULL ELSE host(client_addr) || ':' || client_port END, \
         state, NULLIF(concat_ws(':', wait_event_type, wait_event), ''), \
         (extract(epoch FROM query_start) * 1000)::bigint, \
         extract(epoch FROM now() - query_start)::bigint, \
         CASE WHEN length(query) > {QUERY_CHARS} THEN left(query, {QUERY_CHARS}) || '…' ELSE query END, \
         backend_type \
         FROM pg_stat_activity \
         ORDER BY backend_type <> 'client backend', state IS DISTINCT FROM 'active', \
           query_start NULLS LAST, pid LIMIT {}",
        ROW_LIMIT + 1
    );
    let rows = db
        .with(None, async |c| c.query(&sql, &[]).await.map_err(pg_error))
        .await?;
    let truncated = rows.len() > ROW_LIMIT;
    let rows = rows
        .iter()
        .take(ROW_LIMIT)
        .map(|r| {
            let get = AppError::internal;
            let pid = r.try_get(0).map_err(get)?;
            Ok(Backend {
                pid,
                user: r.try_get(1).map_err(get)?,
                database: r.try_get(2).map_err(get)?,
                app: r
                    .try_get::<_, Option<String>>(3)
                    .map_err(get)?
                    .unwrap_or_default(),
                client: r.try_get(4).map_err(get)?,
                state: r.try_get(5).map_err(get)?,
                wait: r.try_get(6).map_err(get)?,
                query_start: r.try_get(7).map_err(get)?,
                seconds: r.try_get(8).map_err(get)?,
                query: r.try_get(9).map_err(get)?,
                kind: r
                    .try_get::<_, Option<String>>(10)
                    .map_err(get)?
                    .unwrap_or_default(),
                // The connections this session opened, not every `DBique` the server sees.
                own: db.is_own_backend(pid),
            })
        })
        .collect::<Result<_>>()?;
    Ok(Activity { rows, truncated })
}

/// `pg_cancel_backend` (stops its statement) or, with `terminate`, `pg_terminate_backend`
/// (closes its connection). The frontend confirms first. Refused: a connection of this session
/// (a tab's own Stop cancels its statements) and the server's own processes (checkpointer,
/// autovacuum launcher, …), which are not client connections.
pub async fn kill(db: &Db, pid: i32, terminate: bool) -> Result<()> {
    if db.is_own_backend(pid) {
        return Err(AppError::Invalid("That is a DBique connection".into()));
    }
    let function = if terminate {
        "pg_terminate_backend"
    } else {
        "pg_cancel_backend"
    };
    // The signal goes only to a client backend; no row: it is gone.
    let row = db
        .with(None, async |c| {
            c.query_opt(
                &format!(
                    "SELECT backend_type = 'client backend', \
                     CASE WHEN backend_type = 'client backend' THEN {function}(pid) END \
                     FROM pg_stat_activity WHERE pid = $1"
                ),
                &[&pid],
            )
            .await
            .map_err(pg_error)
        })
        .await?;
    let Some(row) = row else {
        return Err(AppError::NotFound(
            "That connection no longer exists".into(),
        ));
    };
    if !row.try_get::<_, bool>(0).map_err(AppError::internal)? {
        return Err(AppError::Invalid(
            "That is a server process, not a client connection".into(),
        ));
    }
    // False: it ended between the listing and the signal.
    if row
        .try_get::<_, Option<bool>>(1)
        .map_err(AppError::internal)?
        == Some(true)
    {
        Ok(())
    } else {
        Err(AppError::NotFound(
            "That connection no longer exists".into(),
        ))
    }
}

// --- LISTEN / NOTIFY ---

/// The newest notifications a listener keeps.
const KEEP: usize = 1000;
const LISTEN_TIME: Duration = Duration::from_secs(600);
/// A listener nobody polls for this long stops itself, so a closed webview cannot leave a
/// connection behind.
const IDLE: Duration = Duration::from_secs(15);
/// A stopped listener stays readable this long after its last poll, then the next start drops it.
const STALE: Duration = Duration::from_secs(60);
const MAX_LISTENERS: usize = 8;
const MAX_CHANNELS: usize = 50;
/// How often a listener looks at its stop conditions while nothing arrives.
const TICK: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub seq: u64,
    /// Milliseconds since the Unix epoch when it arrived here.
    pub at_ms: u64,
    pub channel: String,
    pub payload: String,
    /// The backend that sent it.
    pub pid: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyPoll {
    pub lines: Vec<Notification>,
    /// Pass back as `since` to get what came after.
    pub next: u64,
    /// Notifications between `since` and the oldest kept one, lost to the cap.
    pub dropped: u64,
    /// Why the listener ended, once it has; every notification is in this or an earlier poll.
    pub stopped: Option<StopReason>,
}

struct Buf {
    lines: VecDeque<Notification>,
    next_seq: u64,
    stopped: Option<StopReason>,
    last_poll: Instant,
}

impl Buf {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            next_seq: 0,
            stopped: None,
            last_poll: Instant::now(),
        }
    }

    fn push(&mut self, channel: &str, payload: &str, pid: i32) {
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        self.lines.push_back(Notification {
            seq: self.next_seq,
            at_ms,
            channel: channel.to_owned(),
            payload: payload.to_owned(),
            pid,
        });
        self.next_seq += 1;
        while self.lines.len() > KEEP {
            self.lines.pop_front();
        }
    }

    fn poll(&mut self, since: u64) -> NotifyPoll {
        self.last_poll = Instant::now();
        let oldest = self.lines.front().map_or(self.next_seq, |l| l.seq);
        let skip = usize::try_from(since.saturating_sub(oldest)).unwrap_or(usize::MAX);
        NotifyPoll {
            lines: self.lines.iter().skip(skip).cloned().collect(),
            next: self.next_seq.max(since),
            dropped: oldest.saturating_sub(since),
            stopped: self.stopped.clone(),
        }
    }
}

struct Listener {
    /// The connection it was started on, so closing, editing or deleting that connection ends it.
    conn_id: String,
    buf: Mutex<Buf>,
    stop: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Every running or just-ended listener by id. A global because the session cache belongs to
/// the app state, which listeners must not add to (as the Redis streams).
static LISTENERS: LazyLock<Mutex<HashMap<String, Arc<Listener>>>> = LazyLock::new(Default::default);

/// Holds the connection until the listener ends; dropping it closes the connection.
async fn run(listener: Arc<Listener>, link: Link, mut messages: UnboundedReceiver<AsyncMessage>) {
    let started = Instant::now();
    let reason = loop {
        if listener.stop.load(Ordering::Relaxed) {
            break StopReason::Stopped;
        }
        if started.elapsed() >= LISTEN_TIME {
            break StopReason::TimeLimit {
                seconds: LISTEN_TIME.as_secs(),
            };
        }
        if lock(&listener.buf).last_poll.elapsed() > IDLE {
            break StopReason::Idle;
        }
        match tokio::time::timeout(TICK, messages.recv()).await {
            Err(_) => {}
            Ok(None) => break StopReason::ServerClosed,
            Ok(Some(AsyncMessage::Notification(n))) => {
                lock(&listener.buf).push(n.channel(), n.payload(), n.process_id());
            }
            // Notices are not this panel's.
            Ok(Some(_)) => {}
        }
    };
    drop(link);
    lock(&listener.buf).stopped.get_or_insert(reason);
}

/// `LISTEN` on `channels` (names exactly as given) on a connection of its own to `database`.
/// Answers only once LISTEN has run, so a notification sent after the answer is not missed.
/// Read it with `listen_poll`, which never waits: it returns what is buffered.
pub async fn listen_start(
    db: &Db,
    conn_id: &str,
    database: Option<&str>,
    channels: &[String],
) -> Result<StreamStart> {
    if channels.is_empty() || channels.iter().any(|c| c.is_empty()) {
        return Err(AppError::Invalid("Enter a channel".into()));
    }
    if channels.len() > MAX_CHANNELS {
        return Err(AppError::Invalid(format!(
            "Listen to at most {MAX_CHANNELS} channels at once"
        )));
    }
    let (link, messages) = db.open_unpooled(database).await?;
    let sql: String = channels
        .iter()
        .map(|c| format!("LISTEN {};", quote_ident(c)))
        .collect();
    link.client.batch_execute(&sql).await.map_err(pg_error)?;

    let listener = Arc::new(Listener {
        conn_id: conn_id.to_owned(),
        buf: Mutex::new(Buf::new()),
        stop: AtomicBool::new(false),
        task: Mutex::new(None),
    });
    let id = uuid::Uuid::new_v4().to_string();
    {
        let mut listeners = lock(&LISTENERS);
        listeners.retain(|_, l| {
            let buf = lock(&l.buf);
            buf.stopped.is_none() || buf.last_poll.elapsed() < STALE
        });
        let live = listeners
            .values()
            .filter(|l| lock(&l.buf).stopped.is_none())
            .count();
        if live >= MAX_LISTENERS {
            return Err(AppError::Invalid(
                "Too many live listeners; stop one first".into(),
            ));
        }
        listeners.insert(id.clone(), Arc::clone(&listener));
    }
    *lock(&listener.task) = Some(tokio::spawn(run(Arc::clone(&listener), link, messages)));
    Ok(StreamStart {
        stream: id,
        max_lines: KEEP,
        max_seconds: LISTEN_TIME.as_secs(),
    })
}

/// Notifications after `since` (0 reads everything kept). Reading is what keeps a listener alive.
pub fn listen_poll(stream: &str, since: u64) -> Result<NotifyPoll> {
    let listener = lock(&LISTENERS).get(stream).cloned();
    let listener = listener
        .ok_or_else(|| AppError::NotFound("That listener has already been stopped".into()))?;
    Ok(lock(&listener.buf).poll(since))
}

/// Ends the listener and waits (briefly) until its task has closed the connection. Unknown ids
/// are fine: it may have ended and been cleaned up already.
pub async fn listen_stop(stream: &str) {
    let listener = lock(&LISTENERS).remove(stream);
    let Some(listener) = listener else { return };
    listener.stop.store(true, Ordering::Relaxed);
    let task = lock(&listener.task).take();
    if let Some(task) = task {
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    }
}

/// Ends every listener of `conn_id`; each says "Stopped" to its panel's next poll.
pub fn stop_conn_listeners(conn_id: &str) {
    for listener in lock(&LISTENERS).values() {
        if listener.conn_id == conn_id {
            listener.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// `NOTIFY channel, payload` in `database` (`pg_notify`, so any text is a valid name and payload).
pub async fn notify(db: &Db, database: Option<&str>, channel: &str, payload: &str) -> Result<()> {
    db.with(database, async |c| {
        c.execute("SELECT pg_notify($1, $2)", &[&channel, &payload])
            .await
            .map(|_| ())
            .map_err(pg_error)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_keeps_the_newest_and_reports_what_a_slow_reader_lost() {
        let mut buf = Buf::new();
        for i in 0..KEEP + 5 {
            buf.push("c", &i.to_string(), 7);
        }
        let all = buf.poll(0);
        assert_eq!(all.lines.len(), KEEP);
        assert_eq!(all.lines[0].payload, "5");
        assert_eq!((all.next, all.dropped), ((KEEP + 5) as u64, 5));

        buf.push("c", "last", 7);
        let more = buf.poll(all.next);
        assert_eq!(more.lines.len(), 1);
        assert_eq!(more.lines[0].payload, "last");
        assert_eq!(more.dropped, 0);
        assert!(buf.poll(more.next).lines.is_empty());
    }
}
