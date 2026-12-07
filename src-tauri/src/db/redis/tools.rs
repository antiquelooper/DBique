//! Redis tools behind the context menus: server panels, live streams
//! (SUBSCRIBE, MONITOR), bulk work on key prefixes, JSON-lines export/import and key copies.
//! Keys travel as bytes here; the tree only knows their lossy UTF-8 names.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use redis::aio::ConnectionManager;
use redis::{Cmd, ProtocolVersion, RedisError, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};

use super::{SCAN_COUNT, client, db_index, missing, on_db, optional, pairs, query};
use crate::db::CONNECT_TIMEOUT;
use crate::db::result_export::{part_path, settle_part};
use crate::error::{AppError, Result};
use crate::store::Connection;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicked holder cannot leave these plain collections inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The bytes of a reply element that holds text or a number.
fn bytes(value: Value) -> Vec<u8> {
    match value {
        Value::BulkString(b) | Value::BigNumber(b) => b,
        Value::SimpleString(s) | Value::VerbatimString { text: s, .. } => s.into_bytes(),
        Value::Int(i) => i.to_string().into_bytes(),
        Value::Double(f) => f.to_string().into_bytes(),
        _ => Vec::new(),
    }
}

/// The elements of an array-like reply (RESP3 may send sets).
fn items(value: Value) -> Vec<Value> {
    match value {
        Value::Array(v) | Value::Set(v) => v,
        Value::Attribute { data, .. } => items(*data),
        _ => Vec::new(),
    }
}

fn int(value: &Value) -> i64 {
    match value {
        Value::Int(i) => *i,
        _ => 0,
    }
}

/// Cuts `s` to at most `max` bytes at a character boundary and marks the cut.
fn truncate_text(mut s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
    s
}

/// Redis errors that mean the transport broke, not that the server refused the command.
fn setup_error(e: RedisError) -> AppError {
    if e.is_io_error() || e.is_timeout() || e.is_connection_dropped() {
        AppError::connection(e)
    } else {
        AppError::query(e)
    }
}

// --- INFO ---

/// Entries `parse_info` returns at most.
const INFO_ENTRY_LIMIT: usize = 5000;

#[derive(Debug, PartialEq, Serialize)]
pub struct InfoSection {
    /// `Server`, `Clients`, … (the `# ` heading).
    pub name: String,
    pub entries: Vec<(String, String)>,
}

/// `INFO everything`, or the default sections when the server refuses `everything`.
pub async fn info(manager: &ConnectionManager) -> Result<Vec<InfoSection>> {
    let m = &mut manager.clone();
    let everything = optional::<String>(redis::cmd("INFO").arg("everything").query_async(m).await)?;
    let text = match everything {
        Some(text) => text,
        None => redis::cmd("INFO")
            .query_async(m)
            .await
            .map_err(AppError::query)?,
    };
    Ok(parse_info(&text))
}

/// `# Section` headings and `key:value` lines; blank lines and `\r` are ignored.
pub fn parse_info(text: &str) -> Vec<InfoSection> {
    let mut sections: Vec<InfoSection> = Vec::new();
    let mut total = 0;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(name) = line.strip_prefix('#') {
            sections.push(InfoSection {
                name: name.trim().to_string(),
                entries: Vec::new(),
            });
        } else if let Some((key, value)) = line.split_once(':') {
            if total >= INFO_ENTRY_LIMIT {
                break;
            }
            total += 1;
            if sections.is_empty() {
                sections.push(InfoSection {
                    name: "Info".into(),
                    entries: Vec::new(),
                });
            }
            if let Some(section) = sections.last_mut() {
                section.entries.push((key.to_string(), value.to_string()));
            }
        }
    }
    sections
}

// --- SLOWLOG ---

const SLOWLOG_LIMIT: usize = 128;
const SLOWLOG_ARG_CHARS: usize = 128;
const SLOWLOG_COMMAND_CHARS: usize = 512;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowlogEntry {
    pub id: i64,
    /// Unix seconds when the command ran.
    pub at_secs: i64,
    pub micros: i64,
    /// Arguments cut to 128 characters each, 512 overall.
    pub command: String,
    pub client: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowlogPage {
    pub entries: Vec<SlowlogEntry>,
    /// `SLOWLOG LEN`: entries the server holds, of which the newest `SLOWLOG_LIMIT` are listed.
    pub total: u64,
}

pub async fn slowlog(manager: &ConnectionManager) -> Result<SlowlogPage> {
    let (reply, total): (Value, u64) = redis::pipe()
        .cmd("SLOWLOG")
        .arg("GET")
        .arg(SLOWLOG_LIMIT)
        .cmd("SLOWLOG")
        .arg("LEN")
        .query_async(&mut manager.clone())
        .await
        .map_err(AppError::query)?;
    Ok(SlowlogPage {
        entries: parse_slowlog(reply),
        total,
    })
}

pub async fn slowlog_reset(manager: &ConnectionManager) -> Result<()> {
    redis::cmd("SLOWLOG")
        .arg("RESET")
        .query_async::<Value>(&mut manager.clone())
        .await
        .map(drop)
        .map_err(AppError::query)
}

/// `[[id, unix time, micros, [args…], client addr, client name], …]`; the last two need Redis 4.
pub fn parse_slowlog(reply: Value) -> Vec<SlowlogEntry> {
    items(reply)
        .into_iter()
        .map(|entry| {
            let mut parts = items(entry).into_iter();
            let mut next = || parts.next().unwrap_or(Value::Nil);
            let (id, at, micros) = (next(), next(), next());
            let args: Vec<String> = items(next())
                .into_iter()
                .map(|a| truncate_text(lossy(&bytes(a)), SLOWLOG_ARG_CHARS))
                .collect();
            SlowlogEntry {
                id: int(&id),
                at_secs: int(&at),
                micros: int(&micros),
                command: truncate_text(args.join(" "), SLOWLOG_COMMAND_CHARS),
                client: lossy(&bytes(next())),
                name: lossy(&bytes(next())),
            }
        })
        .collect()
}

// --- CLIENT LIST ---

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub id: u64,
    pub addr: String,
    pub name: String,
    pub user: String,
    pub age_secs: u64,
    pub idle_secs: u64,
    pub db: String,
    /// The last command, e.g. `client|list`.
    pub cmd: String,
    pub flags: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientsPage {
    pub clients: Vec<ClientInfo>,
    /// More than `ROW_LIMIT` clients are connected.
    pub truncated: bool,
    /// The app's own shared connection, so the panel can warn before it is killed.
    pub current_id: Option<u64>,
}

pub async fn clients(manager: &ConnectionManager) -> Result<ClientsPage> {
    let (text, current_id): (String, Option<u64>) = redis::pipe()
        .cmd("CLIENT")
        .arg("LIST")
        .cmd("CLIENT")
        .arg("ID")
        .query_async(&mut manager.clone())
        .await
        .map_err(AppError::query)?;
    let mut clients = parse_clients(&text);
    let truncated = clients.len() > crate::db::ROW_LIMIT;
    clients.truncate(crate::db::ROW_LIMIT);
    Ok(ClientsPage {
        clients,
        truncated,
        current_id,
    })
}

/// One line per client of `key=value` pairs (values never hold spaces).
pub fn parse_clients(text: &str) -> Vec<ClientInfo> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let fields: HashMap<&str, &str> = line
                .split_whitespace()
                .filter_map(|kv| kv.split_once('='))
                .collect();
            let text = |k: &str| fields.get(k).copied().unwrap_or_default().to_string();
            let number = |k: &str| fields.get(k).and_then(|v| v.parse().ok()).unwrap_or(0);
            ClientInfo {
                id: number("id"),
                addr: text("addr"),
                name: text("name"),
                user: text("user"),
                age_secs: number("age"),
                idle_secs: number("idle"),
                db: text("db"),
                cmd: text("cmd"),
                flags: text("flags"),
            }
        })
        .collect()
}

/// `CLIENT KILL ID`; returns how many connections were closed.
pub async fn kill_client(manager: &ConnectionManager, id: u64) -> Result<u64> {
    redis::cmd("CLIENT")
        .arg("KILL")
        .arg("ID")
        .arg(id)
        .query_async(&mut manager.clone())
        .await
        .map_err(AppError::query)
}

// --- Pub/Sub ---

/// Channels `pubsub_channels` lists at most.
const CHANNEL_LIMIT: usize = 500;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelInfo {
    pub name: String,
    pub subscribers: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PubsubChannels {
    pub channels: Vec<ChannelInfo>,
    /// Active channels, of which the first `CHANNEL_LIMIT` (by name) are listed.
    pub total: usize,
    /// `PUBSUB NUMPAT`: pattern subscriptions across all clients.
    pub patterns: u64,
}

pub async fn pubsub_channels(
    manager: &ConnectionManager,
    pattern: Option<&str>,
) -> Result<PubsubChannels> {
    let m = &mut manager.clone();
    let mut list = redis::cmd("PUBSUB");
    list.arg("CHANNELS");
    if let Some(pattern) = pattern.filter(|p| !p.is_empty()) {
        list.arg(pattern);
    }
    let mut names: Vec<Vec<u8>> = items(list.query_async(m).await.map_err(AppError::query)?)
        .into_iter()
        .map(bytes)
        .collect();
    names.sort_unstable();
    names.dedup();
    let total = names.len();
    names.truncate(CHANNEL_LIMIT);

    let mut counts: HashMap<Vec<u8>, u64> = HashMap::new();
    if !names.is_empty() {
        let mut numsub = redis::cmd("PUBSUB");
        numsub.arg("NUMSUB");
        for name in &names {
            numsub.arg(name.as_slice());
        }
        let reply: Value = numsub.query_async(m).await.map_err(AppError::query)?;
        let pairs = match reply {
            Value::Map(pairs) => pairs,
            other => pairs(items(other)),
        };
        for (name, count) in pairs {
            counts.insert(bytes(name), u64::try_from(int(&count)).unwrap_or(0));
        }
    }
    let patterns: u64 = redis::cmd("PUBSUB")
        .arg("NUMPAT")
        .query_async(m)
        .await
        .map_err(AppError::query)?;
    Ok(PubsubChannels {
        channels: names
            .into_iter()
            .map(|name| ChannelInfo {
                subscribers: counts.get(&name).copied().unwrap_or(0),
                name: lossy(&name),
            })
            .collect(),
        total,
        patterns,
    })
}

/// Returns how many subscribers received the message.
pub async fn publish(manager: &ConnectionManager, channel: &str, message: &str) -> Result<u64> {
    redis::cmd("PUBLISH")
        .arg(channel)
        .arg(message)
        .query_async(&mut manager.clone())
        .await
        .map_err(AppError::query)
}

// --- Live streams (SUBSCRIBE, MONITOR) ---

/// MONITOR stops at whichever of these comes first.
const MONITOR_LINES: usize = 5000;
const MONITOR_TIME: Duration = Duration::from_secs(30);
/// A subscription keeps the newest messages and stops after this long.
const SUBSCRIBE_KEEP: usize = 1000;
const SUBSCRIBE_TIME: Duration = Duration::from_secs(600);
/// A stream nobody polls for this long stops itself, so a closed webview cannot leave a
/// connection behind.
const STREAM_IDLE: Duration = Duration::from_secs(15);
/// A stopped stream stays readable this long after its last poll, then the next start drops it.
const STREAM_STALE: Duration = Duration::from_secs(60);
const MAX_STREAMS: usize = 8;
/// How often a running stream looks at its stop conditions while no message arrives.
const TICK: Duration = Duration::from_millis(250);
/// One message or MONITOR line is cut to this many bytes.
const LINE_BYTES: usize = 4096;
/// Channels or patterns one subscription takes.
const SUBSCRIBE_NAMES: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamLine {
    pub seq: u64,
    /// Milliseconds since the Unix epoch when it arrived here.
    pub at_ms: u64,
    pub channel: Option<String>,
    /// The pattern subscription that matched, for `PSUBSCRIBE` messages.
    pub pattern: Option<String>,
    /// The payload, or a whole MONITOR line.
    pub text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamStart {
    pub stream: String,
    /// Lines the panel may keep: more arrive only by dropping the oldest (SUBSCRIBE) or never (MONITOR).
    pub max_lines: usize,
    pub max_seconds: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPoll {
    pub lines: Vec<StreamLine>,
    /// Pass back as `since` to get what came after.
    pub next: u64,
    /// Lines between `since` and the oldest kept one, lost to the buffer cap.
    pub dropped: u64,
    /// Why the stream ended, once it has; every line is in this or an earlier poll.
    pub stopped: Option<String>,
}

#[derive(Clone, Copy)]
struct Limits {
    keep: usize,
    max_lines: Option<u64>,
    max_time: Duration,
}

struct Buf {
    lines: VecDeque<StreamLine>,
    next_seq: u64,
    stopped: Option<String>,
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

    fn push(&mut self, keep: usize, mut line: StreamLine) {
        line.seq = self.next_seq;
        self.next_seq += 1;
        self.lines.push_back(line);
        while self.lines.len() > keep {
            self.lines.pop_front();
        }
    }

    fn poll(&mut self, since: u64) -> StreamPoll {
        self.last_poll = Instant::now();
        let oldest = self.lines.front().map_or(self.next_seq, |l| l.seq);
        let skip = usize::try_from(since.saturating_sub(oldest)).unwrap_or(usize::MAX);
        StreamPoll {
            lines: self.lines.iter().skip(skip).cloned().collect(),
            next: self.next_seq.max(since),
            dropped: oldest.saturating_sub(since),
            stopped: self.stopped.clone(),
        }
    }
}

struct Shared {
    buf: Mutex<Buf>,
    stop: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Every running or just-ended stream by id. A global because the session cache belongs to
/// the app state, which streams must not add to.
static STREAMS: LazyLock<Mutex<HashMap<String, Arc<Shared>>>> = LazyLock::new(Default::default);

/// Drops long-stale streams, refuses too many live ones, and adds a new entry.
fn register() -> Result<(String, Arc<Shared>)> {
    let mut streams = lock(&STREAMS);
    streams.retain(|_, s| {
        let buf = lock(&s.buf);
        buf.stopped.is_none() || buf.last_poll.elapsed() < STREAM_STALE
    });
    let live = streams
        .values()
        .filter(|s| lock(&s.buf).stopped.is_none())
        .count();
    if live >= MAX_STREAMS {
        return Err(AppError::Invalid(
            "Too many live streams; stop one first".into(),
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let shared = Arc::new(Shared {
        buf: Mutex::new(Buf::new()),
        stop: AtomicBool::new(false),
        task: Mutex::new(None),
    });
    streams.insert(id.clone(), shared.clone());
    Ok((id, shared))
}

/// The reason to end the stream now, if any.
fn should_stop(shared: &Shared, started: Instant, limits: &Limits) -> Option<String> {
    if shared.stop.load(Ordering::Relaxed) {
        return Some("Stopped".into());
    }
    if started.elapsed() >= limits.max_time {
        return Some(format!(
            "Time limit of {} s reached",
            limits.max_time.as_secs()
        ));
    }
    if lock(&shared.buf).last_poll.elapsed() > STREAM_IDLE {
        return Some("Stopped because nothing was reading it (the panel closed)".into());
    }
    None
}

/// Adds a line; returns the reason to stop when it was the last one allowed.
fn push_line(
    shared: &Shared,
    limits: &Limits,
    channel: Option<String>,
    pattern: Option<String>,
    text: String,
) -> Option<String> {
    let mut buf = lock(&shared.buf);
    buf.push(
        limits.keep,
        StreamLine {
            seq: 0,
            at_ms: now_ms(),
            channel,
            pattern,
            text: truncate_text(text, LINE_BYTES),
        },
    );
    limits
        .max_lines
        .filter(|max| buf.next_seq >= *max)
        .map(|max| format!("Line limit of {max} reached"))
}

fn finish(shared: &Shared, reason: String) {
    let mut buf = lock(&shared.buf);
    if buf.stopped.is_none() {
        buf.stopped = Some(reason);
    }
}

async fn run_monitor(shared: Arc<Shared>, limits: Limits, mut monitor: redis::aio::Monitor) {
    let started = Instant::now();
    let mut stream = std::pin::pin!(monitor.on_message::<Value>());
    let reason = loop {
        if let Some(reason) = should_stop(&shared, started, &limits) {
            break reason;
        }
        match tokio::time::timeout(TICK, stream.next()).await {
            Err(_) => {}
            Ok(None) => break "The server closed the connection".to_string(),
            Ok(Some(value)) => {
                let text = lossy(&bytes(value));
                if let Some(reason) = push_line(&shared, &limits, None, None, text) {
                    break reason;
                }
            }
        }
    };
    finish(&shared, reason);
}

async fn run_subscribe(shared: Arc<Shared>, limits: Limits, mut pubsub: redis::aio::PubSub) {
    let started = Instant::now();
    let mut stream = std::pin::pin!(pubsub.on_message());
    let reason = loop {
        if let Some(reason) = should_stop(&shared, started, &limits) {
            break reason;
        }
        match tokio::time::timeout(TICK, stream.next()).await {
            Err(_) => {}
            Ok(None) => break "The server closed the connection".to_string(),
            Ok(Some(msg)) => {
                let pattern = msg.get_pattern::<Option<String>>().ok().flatten();
                let channel = msg.get_channel_name().to_string();
                let text = lossy(msg.get_payload_bytes());
                if let Some(reason) = push_line(&shared, &limits, Some(channel), pattern, text) {
                    break reason;
                }
            }
        }
    };
    finish(&shared, reason);
}

/// A dedicated connection waits for the first reply; a hung server must not hang the command.
async fn connecting<T>(attempt: impl Future<Output = redis::RedisResult<T>>) -> Result<T> {
    tokio::time::timeout(CONNECT_TIMEOUT, attempt)
        .await
        .map_err(|_| AppError::Connection("Timed out connecting to the server".into()))?
        .map_err(setup_error)
}

fn spawn(
    stream: String,
    shared: Arc<Shared>,
    limits: Limits,
    task: impl Future<Output = ()> + Send + 'static,
) -> StreamStart {
    let start = StreamStart {
        stream,
        max_lines: limits.max_lines.map_or(limits.keep, |m| m as usize),
        max_seconds: limits.max_time.as_secs(),
    };
    *lock(&shared.task) = Some(tokio::spawn(task));
    start
}

/// MONITOR on its own connection; stops itself at 5000 lines or 30 s. RESP2 keeps the feed
/// plain strings.
pub async fn start_monitor(conn: &Connection, password: Option<&str>) -> Result<StreamStart> {
    let client = client(conn, password, ProtocolVersion::RESP2)?;
    let monitor = connecting(client.get_async_monitor()).await?;
    let (stream, shared) = register()?;
    let limits = Limits {
        keep: MONITOR_LINES,
        max_lines: Some(MONITOR_LINES as u64),
        max_time: MONITOR_TIME,
    };
    let task = run_monitor(shared.clone(), limits, monitor);
    Ok(spawn(stream, shared, limits, task))
}

/// SUBSCRIBE to `channels` and PSUBSCRIBE to `patterns` on their own connection.
pub async fn start_subscribe(
    conn: &Connection,
    password: Option<&str>,
    channels: &[String],
    patterns: &[String],
) -> Result<StreamStart> {
    if channels.is_empty() && patterns.is_empty() {
        return Err(AppError::Invalid("Enter a channel or a pattern".into()));
    }
    if channels.len() + patterns.len() > SUBSCRIBE_NAMES {
        return Err(AppError::Invalid(format!(
            "Subscribe to at most {SUBSCRIBE_NAMES} channels and patterns at once"
        )));
    }
    let client = client(conn, password, ProtocolVersion::RESP2)?;
    let mut pubsub = connecting(client.get_async_pubsub()).await?;
    for channel in channels {
        pubsub.subscribe(channel).await.map_err(setup_error)?;
    }
    for pattern in patterns {
        pubsub.psubscribe(pattern).await.map_err(setup_error)?;
    }
    let (stream, shared) = register()?;
    let limits = Limits {
        keep: SUBSCRIBE_KEEP,
        max_lines: None,
        max_time: SUBSCRIBE_TIME,
    };
    let task = run_subscribe(shared.clone(), limits, pubsub);
    Ok(spawn(stream, shared, limits, task))
}

/// Lines after `since` (0 reads everything kept). Reading is what keeps a stream alive.
pub fn poll_stream(stream: &str, since: u64) -> Result<StreamPoll> {
    let shared = lock(&STREAMS).get(stream).cloned();
    let shared =
        shared.ok_or_else(|| AppError::NotFound("That stream has already been stopped".into()))?;
    Ok(lock(&shared.buf).poll(since))
}

/// Ends the stream and waits (briefly) until its task has dropped the dedicated connection.
/// Unknown ids are fine: the stream may have ended and been cleaned up already.
pub async fn stop_stream(stream: &str) {
    let shared = lock(&STREAMS).remove(stream);
    let Some(shared) = shared else { return };
    shared.stop.store(true, Ordering::Relaxed);
    let task = lock(&shared.task).take();
    if let Some(task) = task {
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    }
}

// --- Database ---

pub async fn db_size(manager: &ConnectionManager, db: &str) -> Result<u64> {
    let db = db_index(Some(db))?;
    let (size,): (u64,) = query(&mut manager.clone(), on_db(db).cmd("DBSIZE")).await?;
    Ok(size)
}

/// Empties one database. ASYNC frees the memory in the background, so a huge database does
/// not stall the server; the keys are gone for every client at once either way.
pub async fn flush_db(manager: &ConnectionManager, db: &str) -> Result<()> {
    let db = db_index(Some(db))?;
    query::<Value>(&mut manager.clone(), on_db(db).cmd("FLUSHDB").arg("ASYNC"))
        .await
        .map(drop)
}

// --- SCAN over a key prefix ---

/// Bulk work on a prefix stops after this long and says so.
const BULK_BUDGET: Duration = Duration::from_secs(600);
/// `count_keys` stops counting distinct keys here.
const COUNT_CAP: usize = 1_000_000;
/// Keys `count_keys` returns as examples.
const SAMPLE_KEYS: usize = 20;
/// Keys `memory_keys` asks `MEMORY USAGE` about at most.
const MEMORY_SAMPLE: u64 = 10_000;

/// A glob matching keys that start with `prefix`: `* ? [ ] \` in it are escaped.
pub fn prefix_pattern(prefix: &str) -> String {
    let mut pattern = String::with_capacity(prefix.len() + 1);
    for c in prefix.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('*');
    pattern
}

/// SCAN pages of the keys under a prefix, within `BULK_BUDGET`. A page may be empty and may
/// repeat keys of an earlier one.
struct KeyScan {
    db: u32,
    pattern: String,
    cursor: u64,
    done: bool,
    deadline: Instant,
}

impl KeyScan {
    fn new(db: u32, prefix: &str) -> Self {
        Self {
            db,
            pattern: prefix_pattern(prefix),
            cursor: 0,
            done: false,
            deadline: Instant::now() + BULK_BUDGET,
        }
    }

    /// `None` once the scan is over: it finished (`done`) or ran out of time.
    async fn next(&mut self, m: &mut ConnectionManager) -> Result<Option<Vec<Vec<u8>>>> {
        if self.done || Instant::now() >= self.deadline {
            return Ok(None);
        }
        let ((next, batch),): ((u64, Vec<Vec<u8>>),) = query(
            m,
            on_db(self.db)
                .cmd("SCAN")
                .arg(self.cursor)
                .arg("MATCH")
                .arg(&self.pattern)
                .arg("COUNT")
                .arg(SCAN_COUNT),
        )
        .await?;
        self.cursor = next;
        self.done = next == 0;
        Ok(Some(batch))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCount {
    pub count: u64,
    /// False: counting stopped at the cap or the time limit, so there are at least `count`.
    pub complete: bool,
    /// The first few keys found, for a preview.
    pub sample: Vec<String>,
}

fn key_hash(key: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// Exact number of distinct keys under `prefix` ("" = the whole database).
pub async fn count_keys(manager: &ConnectionManager, db: &str, prefix: &str) -> Result<KeyCount> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let mut scan = KeyScan::new(db, prefix);
    // SCAN may repeat a key; 8 bytes of hash per distinct key is enough to tell.
    let mut seen: HashSet<u64> = HashSet::new();
    let mut sample = Vec::new();
    let mut capped = false;
    'scan: while let Some(batch) = scan.next(m).await? {
        for key in batch {
            if seen.insert(key_hash(&key)) {
                if sample.len() < SAMPLE_KEYS {
                    sample.push(lossy(&key));
                }
                if seen.len() >= COUNT_CAP {
                    capped = true;
                    break 'scan;
                }
            }
        }
    }
    Ok(KeyCount {
        count: seen.len() as u64,
        complete: scan.done && !capped,
        sample,
    })
}

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkReport {
    /// Keys the scan went through.
    pub matched: u64,
    /// Keys deleted, or whose TTL was set or removed.
    pub changed: u64,
    /// False: the time limit stopped the scan; run it again for the rest.
    pub complete: bool,
}

/// `UNLINK`s every key under `prefix`, a SCAN page at a time.
pub async fn delete_keys(
    manager: &ConnectionManager,
    db: &str,
    prefix: &str,
) -> Result<BulkReport> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let mut scan = KeyScan::new(db, prefix);
    let mut report = BulkReport::default();
    while let Some(batch) = scan.next(m).await? {
        if batch.is_empty() {
            continue;
        }
        let mut pipe = on_db(db);
        pipe.cmd("UNLINK");
        for key in &batch {
            pipe.arg(key.as_slice());
        }
        let (removed,): (u64,) = query(m, &pipe).await?;
        report.matched += batch.len() as u64;
        report.changed += removed;
    }
    report.complete = scan.done;
    Ok(report)
}

/// `EXPIRE` every key under `prefix` to `ttl_secs`, or `PERSIST` them when it is `None`.
pub async fn expire_keys(
    manager: &ConnectionManager,
    db: &str,
    prefix: &str,
    ttl_secs: Option<i64>,
) -> Result<BulkReport> {
    if ttl_secs.is_some_and(|s| s <= 0) {
        // A zero or negative TTL would delete the keys.
        return Err(AppError::Invalid(
            "TTL must be positive; remove it to keep the keys forever".into(),
        ));
    }
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let mut scan = KeyScan::new(db, prefix);
    let mut report = BulkReport::default();
    while let Some(batch) = scan.next(m).await? {
        if batch.is_empty() {
            continue;
        }
        let mut pipe = on_db(db);
        for key in &batch {
            match ttl_secs {
                Some(secs) => pipe.cmd("EXPIRE").arg(key.as_slice()).arg(secs),
                None => pipe.cmd("PERSIST").arg(key.as_slice()),
            };
        }
        let changed: Vec<u64> = query(m, &pipe).await?;
        report.matched += batch.len() as u64;
        report.changed += changed.iter().sum::<u64>();
    }
    report.complete = scan.done;
    Ok(report)
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReport {
    /// Keys whose `MEMORY USAGE` is in `bytes`.
    pub keys: u64,
    pub bytes: u64,
    /// False: only the first `MEMORY_SAMPLE` keys (or what fit the time limit) were summed.
    pub complete: bool,
}

pub async fn memory_keys(
    manager: &ConnectionManager,
    db: &str,
    prefix: &str,
) -> Result<MemoryReport> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let mut scan = KeyScan::new(db, prefix);
    let (mut keys, mut total, mut capped) = (0u64, 0u64, false);
    while let Some(mut batch) = scan.next(m).await? {
        let room = usize::try_from(MEMORY_SAMPLE - keys).unwrap_or(usize::MAX);
        if batch.len() > room {
            batch.truncate(room);
            capped = true;
        }
        if !batch.is_empty() {
            let mut pipe = on_db(db);
            for key in &batch {
                pipe.cmd("MEMORY").arg("USAGE").arg(key.as_slice());
            }
            let sizes: Vec<Option<u64>> = query(m, &pipe).await?;
            keys += batch.len() as u64;
            total += sizes.into_iter().flatten().sum::<u64>();
        }
        if capped || keys >= MEMORY_SAMPLE {
            capped = capped || !scan.done;
            break;
        }
    }
    Ok(MemoryReport {
        keys,
        bytes: total,
        complete: scan.done && !capped,
    })
}

// --- Reading a key's value in chunks ---

/// Elements per read of a collection.
const CHUNK: usize = 500;
/// Bytes per read of a string.
const STRING_CHUNK: usize = 1 << 20;
/// `JSON.GET` has no range, so documents above this are refused rather than read whole.
const JSON_CAP: usize = 32 << 20;

#[derive(Debug, Clone, Copy, PartialEq)]
enum ValueKind {
    Str,
    Hash,
    List,
    Set,
    Zset,
    Stream,
    Json,
}

impl ValueKind {
    fn of(type_name: &str) -> Result<Self> {
        Ok(match type_name {
            "string" => Self::Str,
            "hash" => Self::Hash,
            "list" => Self::List,
            "set" => Self::Set,
            "zset" => Self::Zset,
            "stream" => Self::Stream,
            "ReJSON-RL" => Self::Json,
            "none" => return Err(AppError::NotFound("The key no longer exists".into())),
            other => {
                return Err(AppError::Invalid(format!(
                    "{other} keys are not supported here"
                )));
            }
        })
    }
}

type Fields = Vec<(Vec<u8>, Vec<u8>)>;

/// One read of a key's value.
enum Chunk {
    Str(Vec<u8>),
    Pairs(Fields),
    Items(Vec<Vec<u8>>),
    /// Member and score as Redis prints it.
    Scored(Vec<(Vec<u8>, String)>),
    Entries(Vec<(String, Fields)>),
    Json(Vec<u8>),
}

/// Reads a key's value from the server a chunk at a time, so no key is ever held whole.
/// Hashes, sets and sorted sets are scanned with SCAN-family cursors and may repeat elements;
/// writing them back is idempotent.
struct Reader {
    kind: ValueKind,
    key: Vec<u8>,
    /// Bytes read of a string, or the next index of a list or sorted set.
    offset: usize,
    /// A string's length, once known.
    len: Option<usize>,
    cursor: u64,
    last_id: Option<String>,
    done: bool,
}

impl Reader {
    fn new(type_name: &str, key: &[u8]) -> Result<Self> {
        Ok(Self {
            kind: ValueKind::of(type_name)?,
            key: key.to_vec(),
            offset: 0,
            len: None,
            cursor: 0,
            last_id: None,
            done: false,
        })
    }

    /// The next non-empty chunk, or `None` at the end (also for a key that does not exist).
    async fn next(&mut self, m: &mut ConnectionManager, db: u32) -> Result<Option<Chunk>> {
        if self.done {
            return Ok(None);
        }
        let key = self.key.as_slice();
        match self.kind {
            ValueKind::Str => {
                let len = match self.len {
                    Some(len) => len,
                    None => {
                        let (len, exists): (usize, bool) =
                            query(m, on_db(db).cmd("STRLEN").arg(key).cmd("EXISTS").arg(key))
                                .await?;
                        if !exists {
                            self.done = true;
                            return Ok(None);
                        }
                        self.len = Some(len);
                        len
                    }
                };
                let mut data: Vec<u8> = Vec::new();
                if len > 0 {
                    let end = (self.offset + STRING_CHUNK).min(len);
                    (data,) = query(
                        m,
                        on_db(db)
                            .cmd("GETRANGE")
                            .arg(key)
                            .arg(self.offset)
                            .arg(end - 1),
                    )
                    .await?;
                    data.truncate(utf8_safe_len(&data, end >= len));
                }
                self.offset += data.len();
                self.done = self.offset >= len || data.is_empty();
                Ok(Some(Chunk::Str(data)))
            }
            ValueKind::Hash | ValueKind::Set => loop {
                let command = if self.kind == ValueKind::Hash {
                    "HSCAN"
                } else {
                    "SSCAN"
                };
                let ((next, values),): ((u64, Vec<Value>),) = query(
                    m,
                    on_db(db)
                        .cmd(command)
                        .arg(key)
                        .arg(self.cursor)
                        .arg("COUNT")
                        .arg(CHUNK),
                )
                .await?;
                self.cursor = next;
                self.done = next == 0;
                if !values.is_empty() {
                    return Ok(Some(if self.kind == ValueKind::Hash {
                        Chunk::Pairs(
                            pairs(values)
                                .into_iter()
                                .map(|(f, v)| (bytes(f), bytes(v)))
                                .collect(),
                        )
                    } else {
                        Chunk::Items(values.into_iter().map(bytes).collect())
                    }));
                }
                if self.done {
                    return Ok(None);
                }
            },
            ValueKind::List => {
                let (values,): (Vec<Value>,) = query(
                    m,
                    on_db(db)
                        .cmd("LRANGE")
                        .arg(key)
                        .arg(self.offset)
                        .arg(self.offset + CHUNK - 1),
                )
                .await?;
                self.offset += values.len();
                self.done = values.len() < CHUNK;
                Ok((!values.is_empty())
                    .then(|| Chunk::Items(values.into_iter().map(bytes).collect())))
            }
            ValueKind::Zset => {
                let (values,): (Vec<Value>,) = query(
                    m,
                    on_db(db)
                        .cmd("ZRANGE")
                        .arg(key)
                        .arg(self.offset)
                        .arg(self.offset + CHUNK - 1)
                        .arg("WITHSCORES"),
                )
                .await?;
                let members: Vec<(Vec<u8>, String)> = pairs(values)
                    .into_iter()
                    .map(|(member, score)| (bytes(member), lossy(&bytes(score))))
                    .collect();
                self.offset += members.len();
                self.done = members.len() < CHUNK;
                Ok((!members.is_empty()).then_some(Chunk::Scored(members)))
            }
            ValueKind::Stream => {
                // "(" makes the start exclusive (Redis 6.2+).
                let start = self
                    .last_id
                    .as_ref()
                    .map_or_else(|| "-".to_string(), |id| format!("({id}"));
                let (entries,): (Vec<Value>,) = query(
                    m,
                    on_db(db)
                        .cmd("XRANGE")
                        .arg(key)
                        .arg(start)
                        .arg("+")
                        .arg("COUNT")
                        .arg(CHUNK),
                )
                .await?;
                let entries: Vec<(String, Fields)> =
                    entries.into_iter().filter_map(stream_entry).collect();
                self.done = entries.len() < CHUNK;
                if let Some((id, _)) = entries.last() {
                    self.last_id = Some(id.clone());
                }
                Ok((!entries.is_empty()).then_some(Chunk::Entries(entries)))
            }
            ValueKind::Json => {
                self.done = true;
                let (doc,): (Option<Vec<u8>>,) =
                    query(m, on_db(db).cmd("JSON.GET").arg(key)).await?;
                match doc {
                    Some(doc) if doc.len() > JSON_CAP => Err(AppError::Invalid(
                        "JSON documents over 32 MiB are not supported here".into(),
                    )),
                    other => Ok(other.map(Chunk::Json)),
                }
            }
        }
    }
}

/// `[id, [field, value, …]]` (RESP3 may nest the fields as a map).
fn stream_entry(entry: Value) -> Option<(String, Fields)> {
    let mut parts = items(entry).into_iter();
    let id = lossy(&bytes(parts.next()?));
    let fields = match parts.next()? {
        Value::Map(fields) => fields,
        other => pairs(items(other)),
    };
    Some((
        id,
        fields
            .into_iter()
            .map(|(f, v)| (bytes(f), bytes(v)))
            .collect(),
    ))
}

/// How much of a string chunk to keep: all of it, unless it is not the last chunk and ends
/// inside a multi-byte character, which is left for the next chunk so text stays text.
fn utf8_safe_len(data: &[u8], last: bool) -> usize {
    match std::str::from_utf8(data) {
        Err(e) if !last && e.error_len().is_none() && e.valid_up_to() > 0 => e.valid_up_to(),
        _ => data.len(),
    }
}

// --- JSON-lines export and import ---

const FORMAT: &str = "dbique-redis-jsonl";
const FORMAT_VERSION: u64 = 1;
const WRITE_BUFFER: usize = 256 << 10;
/// A key's lines are held back until it is complete, or its text reaches this size; after
/// that a failure aborts the export instead of leaving half a key in the file.
const COMMIT_BYTES: usize = 8 << 20;
/// The importer refuses lines longer than this (a chunk is a few MiB at most).
const MAX_LINE: usize = 64 << 20;
/// Failures (keys skipped or lines refused) before a run gives up.
const MAX_FAILURES: u64 = 100;
const ERROR_SAMPLES: usize = 10;

/// `redis-db<N>[-<prefix>].jsonl` for the save dialog.
pub fn export_file_name(db: &str, prefix: &str) -> String {
    let safe: String = prefix
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let safe = safe.trim_matches('_');
    if safe.is_empty() {
        format!("redis-db{db}.jsonl")
    } else {
        format!("redis-db{db}-{safe}.jsonl")
    }
}

fn to_hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    let nibble = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let bad = || AppError::Invalid("Invalid hex bytes in the file".into());
    if !text.len().is_multiple_of(2) {
        return Err(bad());
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| Ok((nibble(pair[0]).ok_or_else(bad)? << 4) | nibble(pair[1]).ok_or_else(bad)?))
        .collect()
}

/// A JSON string for UTF-8 bytes, `{"hex": "…"}` for anything else.
fn bytes_json(data: &[u8]) -> Json {
    match std::str::from_utf8(data) {
        Ok(text) => Json::String(text.to_string()),
        Err(_) => json!({ "hex": to_hex(data) }),
    }
}

/// Bytes as `bytes_json` wrote them.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Bytes {
    Text(String),
    Hex { hex: String },
}

impl Bytes {
    fn into_vec(self) -> Result<Vec<u8>> {
        match self {
            Self::Text(text) => Ok(text.into_bytes()),
            Self::Hex { hex } => from_hex(&hex),
        }
    }
}

fn fields_json(fields: &Fields) -> Json {
    Json::Array(
        fields
            .iter()
            .map(|(f, v)| json!([bytes_json(f), bytes_json(v)]))
            .collect(),
    )
}

impl Chunk {
    fn to_json(&self) -> Json {
        match self {
            Self::Str(data) => bytes_json(data),
            Self::Pairs(fields) => fields_json(fields),
            Self::Items(items) => Json::Array(items.iter().map(|i| bytes_json(i)).collect()),
            Self::Scored(members) => Json::Array(
                members
                    .iter()
                    .map(|(member, score)| json!([bytes_json(member), score]))
                    .collect(),
            ),
            Self::Entries(entries) => Json::Array(
                entries
                    .iter()
                    .map(|(id, fields)| json!({ "id": id, "fields": fields_json(fields) }))
                    .collect(),
            ),
            Self::Json(doc) => Json::String(lossy(doc)),
        }
    }
}

/// One line of an export: a key's first chunk carries its TTL, later ones `cont`.
fn record(key: &[u8], type_name: &str, ttl_ms: Option<i64>, first: bool, value: Json) -> Json {
    let mut line = serde_json::Map::new();
    line.insert("key".into(), bytes_json(key));
    line.insert("type".into(), type_name.into());
    if first {
        line.insert("ttlMs".into(), ttl_ms.map_or(Json::Null, Json::from));
    } else {
        line.insert("cont".into(), Json::Bool(true));
    }
    line.insert("value".into(), value);
    Json::Object(line)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub path: String,
    /// Keys written to the file.
    pub keys: u64,
    /// Keys left out: unsupported type, gone meanwhile, or unreadable.
    pub skipped: u64,
    /// The first few reasons.
    pub errors: Vec<String>,
    pub bytes: u64,
    /// False: the time limit stopped the scan, so keys may be missing.
    pub complete: bool,
}

impl ExportReport {
    fn skip(&mut self, key: &[u8], why: impl std::fmt::Display) {
        self.skipped += 1;
        if self.errors.len() < ERROR_SAMPLES {
            self.errors.push(format!("{:?}: {why}", lossy(key)));
        }
    }
}

/// Writes the keys under `prefix` ("" = all) of one database to `path`; the file is written
/// beside it and only replaces `path` once complete, so a failed export leaves it untouched.
pub async fn export_keys(
    manager: &ConnectionManager,
    db: &str,
    prefix: &str,
    path: &Path,
) -> Result<ExportReport> {
    let db = db_index(Some(db))?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    // write_export owns the writer, so the file is closed before the rename.
    let outcome = write_export(&mut manager.clone(), db, prefix, w).await;
    let mut report = settle_part(&tmp, path, outcome).await?;
    report.path = path.display().to_string();
    Ok(report)
}

fn write_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the file: {e}"))
}

async fn write_export(
    m: &mut ConnectionManager,
    db: u32,
    prefix: &str,
    mut w: BufWriter<File>,
) -> Result<ExportReport> {
    let mut report = ExportReport::default();
    let header = json!({ "format": FORMAT, "version": FORMAT_VERSION }).to_string();
    w.write_all(format!("{header}\n").as_bytes())
        .await
        .map_err(write_error)?;
    report.bytes = header.len() as u64 + 1;
    let mut scan = KeyScan::new(db, prefix);
    while let Some(mut batch) = scan.next(m).await? {
        // SCAN may repeat a key within and across pages; the neighbours are what repeat.
        batch.sort_unstable();
        batch.dedup();
        if batch.is_empty() {
            continue;
        }
        let mut types = on_db(db);
        let mut ttls = on_db(db);
        for key in &batch {
            types.cmd("TYPE").arg(key.as_slice());
            ttls.cmd("PTTL").arg(key.as_slice());
        }
        let types: Vec<String> = query(m, &types).await?;
        let ttls: Vec<i64> = query(m, &ttls).await?;
        for ((key, type_name), ttl) in batch.iter().zip(types).zip(ttls) {
            let ttl = (ttl >= 0).then_some(ttl);
            match export_key(m, db, key, &type_name, ttl, &mut w, &mut report.bytes).await {
                Ok(written) => report.keys += u64::from(written),
                Err(KeyFailure {
                    error,
                    committed: true,
                }) => {
                    return Err(AppError::Query(format!(
                        "Export stopped inside the key {:?}: {error}",
                        lossy(key)
                    )));
                }
                Err(KeyFailure { error, .. }) => report.skip(key, error),
            }
            if report.skipped >= MAX_FAILURES {
                return Err(AppError::Query(format!(
                    "Export stopped after {MAX_FAILURES} skipped keys; first reason: {}",
                    report.errors.first().map_or("unknown", String::as_str)
                )));
            }
        }
    }
    report.complete = scan.done;
    w.flush().await.map_err(write_error)?;
    Ok(report)
}

struct KeyFailure {
    error: AppError,
    /// Part of the key is already in the file.
    committed: bool,
}

/// Writes one key's lines and says whether the key was there to write (volatile keys expire
/// between the SCAN and the read). The lines are buffered until the key is whole, so a key
/// that fails to read leaves nothing behind unless it is bigger than `COMMIT_BYTES`.
async fn export_key(
    m: &mut ConnectionManager,
    db: u32,
    key: &[u8],
    type_name: &str,
    ttl_ms: Option<i64>,
    w: &mut BufWriter<File>,
    written: &mut u64,
) -> std::result::Result<bool, KeyFailure> {
    if type_name == "none" {
        return Ok(false);
    }
    let mut committed = false;
    let fail = |error: AppError, committed: bool| KeyFailure { error, committed };
    let mut reader = Reader::new(type_name, key).map_err(|e| fail(e, false))?;
    let mut out: Vec<u8> = Vec::new();
    let mut first = true;
    while let Some(chunk) = reader.next(m, db).await.map_err(|e| fail(e, committed))? {
        let line = record(key, type_name, ttl_ms, first, chunk.to_json());
        first = false;
        out.extend_from_slice(line.to_string().as_bytes());
        out.push(b'\n');
        if out.len() >= COMMIT_BYTES {
            w.write_all(&out)
                .await
                .map_err(|e| fail(write_error(e), true))?;
            *written += out.len() as u64;
            out.clear();
            committed = true;
        }
    }
    if first {
        return Ok(false);
    }
    w.write_all(&out)
        .await
        .map_err(|e| fail(write_error(e), committed))?;
    *written += out.len() as u64;
    Ok(true)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub path: String,
    /// Keys the file holds.
    pub keys: u64,
    pub written: u64,
    /// Keys left alone because they exist (skip mode).
    pub existing: u64,
    /// Keys or lines that could not be imported.
    pub failed: u64,
    pub errors: Vec<String>,
    pub bytes: u64,
}

impl ImportReport {
    fn fail(&mut self, line: u64, why: impl std::fmt::Display) {
        self.failed += 1;
        if self.errors.len() < ERROR_SAMPLES {
            self.errors.push(format!("Line {line}: {why}"));
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    key: Bytes,
    #[serde(rename = "type")]
    type_name: String,
    ttl_ms: Option<i64>,
    #[serde(default)]
    cont: bool,
    value: Json,
}

#[derive(Debug, Deserialize)]
struct StreamEntry {
    id: String,
    fields: Vec<(Bytes, Bytes)>,
}

/// The write commands for one line of the file. `first`: the key's first line, which
/// replaces rather than extends a string.
fn write_commands(type_name: &str, key: &[u8], value: Json, first: bool) -> Result<Vec<Cmd>> {
    fn parse<T: serde::de::DeserializeOwned>(type_name: &str, value: Json) -> Result<T> {
        serde_json::from_value(value)
            .map_err(|e| AppError::Invalid(format!("Bad {type_name} value: {e}")))
    }
    fn command(name: &str, key: &[u8]) -> Cmd {
        let mut cmd = Cmd::new();
        cmd.arg(name).arg(key);
        cmd
    }
    fn nonempty<T>(items: Vec<T>) -> Result<Vec<T>> {
        if items.is_empty() {
            Err(AppError::Invalid("The value has no elements".into()))
        } else {
            Ok(items)
        }
    }
    Ok(match type_name {
        "string" => {
            let mut cmd = command(if first { "SET" } else { "APPEND" }, key);
            cmd.arg(parse::<Bytes>(type_name, value)?.into_vec()?.as_slice());
            vec![cmd]
        }
        "hash" => {
            let mut cmd = command("HSET", key);
            for (field, val) in nonempty(parse::<Vec<(Bytes, Bytes)>>(type_name, value)?)? {
                cmd.arg(field.into_vec()?.as_slice())
                    .arg(val.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "list" | "set" => {
            let mut cmd = command(if type_name == "list" { "RPUSH" } else { "SADD" }, key);
            for item in nonempty(parse::<Vec<Bytes>>(type_name, value)?)? {
                cmd.arg(item.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "zset" => {
            let mut cmd = command("ZADD", key);
            for (member, score) in nonempty(parse::<Vec<(Bytes, String)>>(type_name, value)?)? {
                cmd.arg(score).arg(member.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "stream" => nonempty(parse::<Vec<StreamEntry>>(type_name, value)?)?
            .into_iter()
            .map(|entry| {
                let mut cmd = command("XADD", key);
                cmd.arg(entry.id);
                for (field, val) in entry.fields {
                    cmd.arg(field.into_vec()?.as_slice())
                        .arg(val.into_vec()?.as_slice());
                }
                Ok(cmd)
            })
            .collect::<Result<_>>()?,
        "ReJSON-RL" => {
            if !first {
                return Err(AppError::Invalid("A JSON document is a single line".into()));
            }
            let mut cmd = command("JSON.SET", key);
            cmd.arg("$").arg(parse::<String>(type_name, value)?);
            vec![cmd]
        }
        other => {
            return Err(AppError::Invalid(format!("Unsupported type {other:?}")));
        }
    })
}

/// Reads one line (without limits on what it holds, but at most `MAX_LINE` bytes).
/// `false` at the end of the file.
async fn read_line(reader: &mut BufReader<File>, line: &mut Vec<u8>, number: u64) -> Result<bool> {
    line.clear();
    let read = (&mut *reader)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot read the file: {e}")))?;
    if line.len() > MAX_LINE {
        return Err(AppError::Invalid(format!(
            "Line {number} is longer than {} MiB",
            MAX_LINE >> 20
        )));
    }
    Ok(read > 0)
}

/// The key being read from the file.
struct OpenKey {
    key: Vec<u8>,
    type_name: String,
    ttl_ms: Option<i64>,
    /// Left alone: it exists already (skip mode) or a line of it failed.
    skip: bool,
    wrote: bool,
}

/// Applies the TTL of the finished key and counts it.
async fn close_key(
    m: &mut ConnectionManager,
    db: u32,
    open: Option<OpenKey>,
    report: &mut ImportReport,
    line: u64,
) {
    let Some(open) = open.filter(|o| !o.skip && o.wrote) else {
        return;
    };
    if let Some(ms) = open.ttl_ms.filter(|ms| *ms > 0) {
        let ttl =
            query::<Value>(m, on_db(db).cmd("PEXPIRE").arg(open.key.as_slice()).arg(ms)).await;
        if let Err(e) = ttl {
            report.fail(line, format!("TTL of {:?}: {e}", lossy(&open.key)));
        }
    }
    report.written += 1;
}

/// Loads a file `export_keys` wrote into `db`. Keys that exist are left alone, or with
/// `overwrite` replaced. Bad lines and failing keys are counted and the rest goes on.
pub async fn import_keys(
    manager: &ConnectionManager,
    db: &str,
    path: &Path,
    overwrite: bool,
) -> Result<ImportReport> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let file = File::open(path)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot open {}: {e}", path.display())))?;
    let mut report = ImportReport {
        path: path.display().to_string(),
        bytes: file.metadata().await.map_or(0, |meta| meta.len()),
        ..ImportReport::default()
    };
    let mut reader = BufReader::with_capacity(WRITE_BUFFER, file);
    let mut line = Vec::new();
    let (mut number, mut header_seen) = (0u64, false);
    let mut open: Option<OpenKey> = None;
    while read_line(&mut reader, &mut line, number + 1).await? {
        number += 1;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if !header_seen {
            check_header(&line)?;
            header_seen = true;
            continue;
        }
        let record: Record = match serde_json::from_slice(&line) {
            Ok(record) => record,
            Err(e) => {
                report.fail(number, e);
                continue;
            }
        };
        if let Err(e) =
            import_record(m, db, overwrite, record, &mut open, &mut report, number).await
        {
            report.fail(number, e);
        }
        if report.failed >= MAX_FAILURES {
            return Err(AppError::Invalid(format!(
                "Import stopped after {MAX_FAILURES} failures; first: {}",
                report.errors.first().map_or("unknown", String::as_str)
            )));
        }
    }
    if !header_seen {
        return Err(AppError::Invalid("The file is empty".into()));
    }
    close_key(m, db, open.take(), &mut report, number).await;
    Ok(report)
}

fn check_header(line: &[u8]) -> Result<()> {
    let header: Json = serde_json::from_slice(line).unwrap_or(Json::Null);
    if header["format"] == FORMAT && header["version"] == FORMAT_VERSION {
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "Not a DBique Redis export: the first line must be a {FORMAT} version {FORMAT_VERSION} header"
        )))
    }
}

async fn import_record(
    m: &mut ConnectionManager,
    db: u32,
    overwrite: bool,
    record: Record,
    open: &mut Option<OpenKey>,
    report: &mut ImportReport,
    line: u64,
) -> Result<()> {
    let key = record.key.into_vec()?;
    if !record.cont {
        close_key(m, db, open.take(), report, line).await;
        report.keys += 1;
        let (exists,): (bool,) = query(m, on_db(db).cmd("EXISTS").arg(key.as_slice())).await?;
        let skip = exists && !overwrite;
        if skip {
            report.existing += 1;
        }
        *open = Some(OpenKey {
            key: key.clone(),
            type_name: record.type_name.clone(),
            ttl_ms: record.ttl_ms,
            skip,
            wrote: false,
        });
    }
    let Some(current) = open
        .as_mut()
        .filter(|o| o.key == key && o.type_name == record.type_name)
    else {
        return Err(AppError::Invalid(
            "A continuation line does not follow its key".into(),
        ));
    };
    if current.skip {
        return Ok(());
    }
    let first = !current.wrote;
    if let Err(e) = write_chunk(
        m,
        db,
        overwrite,
        &record.type_name,
        &key,
        record.value,
        first,
    )
    .await
    {
        // A key cut in half would be worse than none.
        if current.wrote {
            let _ = query::<Value>(m, on_db(db).cmd("UNLINK").arg(key.as_slice())).await;
        }
        current.wrote = false;
        current.skip = true;
        return Err(e);
    }
    current.wrote = true;
    Ok(())
}

/// One line's data into the database; the first line of a key replaces what was there.
async fn write_chunk(
    m: &mut ConnectionManager,
    db: u32,
    overwrite: bool,
    type_name: &str,
    key: &[u8],
    value: Json,
    first: bool,
) -> Result<()> {
    let mut pipe = on_db(db);
    if first && overwrite {
        // Atomic, so nobody sees the key gone between the delete and its new value.
        pipe.atomic().cmd("UNLINK").arg(key).ignore();
    }
    for cmd in write_commands(type_name, key, value, first)? {
        pipe.add_command(cmd).ignore();
    }
    query::<Value>(m, &pipe).await.map(drop)
}

// --- Single keys ---

fn require_name(name: &str) -> Result<()> {
    if name.is_empty() {
        Err(AppError::Invalid("The new key name is empty".into()))
    } else {
        Ok(())
    }
}

/// `RENAMENX` (refuses a name that exists), or `RENAME` with `overwrite`.
pub async fn rename_key(
    manager: &ConnectionManager,
    db: &str,
    key: &str,
    to: &str,
    overwrite: bool,
) -> Result<()> {
    require_name(to)?;
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let (exists,): (bool,) = query(m, on_db(db).cmd("EXISTS").arg(key)).await?;
    if !exists {
        return Err(missing(key));
    }
    if overwrite {
        return query::<Value>(m, on_db(db).cmd("RENAME").arg(key).arg(to))
            .await
            .map(drop);
    }
    let (renamed,): (bool,) = query(m, on_db(db).cmd("RENAMENX").arg(key).arg(to)).await?;
    if renamed {
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "A key named {to:?} already exists"
        )))
    }
}

/// `COPY key to [DB n] [REPLACE]`.
pub async fn copy_key(
    manager: &ConnectionManager,
    db: &str,
    key: &str,
    to_db: &str,
    to: &str,
    replace: bool,
) -> Result<()> {
    require_name(to)?;
    let db = db_index(Some(db))?;
    let to_index = db_index(Some(to_db))?;
    let mut pipe = on_db(db);
    pipe.cmd("EXISTS").arg(key);
    pipe.cmd("COPY").arg(key).arg(to).arg("DB").arg(to_index);
    if replace {
        pipe.arg("REPLACE");
    }
    let (exists, copied): (bool, bool) = query(&mut manager.clone(), &pipe).await?;
    if !exists {
        Err(missing(key))
    } else if !copied {
        Err(AppError::Invalid(format!(
            "A key named {to:?} already exists in db{to_index}"
        )))
    } else {
        Ok(())
    }
}

/// `MOVE key db`.
pub async fn move_key(manager: &ConnectionManager, db: &str, key: &str, to_db: &str) -> Result<()> {
    let db = db_index(Some(db))?;
    let to_index = db_index(Some(to_db))?;
    if db == to_index {
        return Err(AppError::Invalid("That is the key's own database".into()));
    }
    let (exists, moved): (bool, bool) = query(
        &mut manager.clone(),
        on_db(db)
            .cmd("EXISTS")
            .arg(key)
            .cmd("MOVE")
            .arg(key)
            .arg(to_index),
    )
    .await?;
    if !exists {
        Err(missing(key))
    } else if !moved {
        Err(AppError::Invalid(format!(
            "db{to_index} already has a key named {key:?}"
        )))
    } else {
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyStats {
    /// `MEMORY USAGE`, including overhead.
    pub memory_bytes: Option<u64>,
    /// `OBJECT ENCODING`: listpack, hashtable, skiplist, …
    pub encoding: Option<String>,
    pub refcount: Option<i64>,
    /// `OBJECT IDLETIME`; the server refuses it under an LFU eviction policy.
    pub idle_secs: Option<i64>,
}

/// Every item the server refuses (ACL, eviction policy) comes back `None`.
pub async fn key_stats(manager: &ConnectionManager, db: &str, key: &str) -> Result<KeyStats> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let (encoding,): (Option<String>,) =
        query(m, on_db(db).cmd("OBJECT").arg("ENCODING").arg(key)).await?;
    if encoding.is_none() {
        return Err(missing(key));
    }
    async fn one<T: redis::FromRedisValue>(
        m: &mut ConnectionManager,
        db: u32,
        args: [&str; 3],
    ) -> Result<Option<T>> {
        let mut pipe = on_db(db);
        pipe.cmd(args[0]).arg(args[1]).arg(args[2]);
        Ok(optional(pipe.query_async::<(Option<T>,)>(m).await)?.and_then(|(v,)| v))
    }
    Ok(KeyStats {
        memory_bytes: one(m, db, ["MEMORY", "USAGE", key]).await?,
        encoding,
        refcount: one(m, db, ["OBJECT", "REFCOUNT", key]).await?,
        idle_secs: one(m, db, ["OBJECT", "IDLETIME", key]).await?,
    })
}

/// Keys bigger than this are not copied between servers (the whole `DUMP` payload is in memory).
const COPY_LIMIT: u64 = 256 << 20;

/// `DUMP` on `source`, `RESTORE` on `target` (the same server is fine), keeping the TTL.
pub async fn copy_to(
    source: &ConnectionManager,
    db: &str,
    key: &str,
    target: &ConnectionManager,
    target_db: &str,
    to: &str,
    replace: bool,
) -> Result<()> {
    require_name(to)?;
    let (db, target_db) = (db_index(Some(db))?, db_index(Some(target_db))?);
    let s = &mut source.clone();
    let usage = optional(
        on_db(db)
            .cmd("MEMORY")
            .arg("USAGE")
            .arg(key)
            .query_async::<(Option<u64>,)>(s)
            .await,
    )?;
    if usage
        .and_then(|(bytes,)| bytes)
        .is_some_and(|b| b > COPY_LIMIT)
    {
        return Err(AppError::Invalid(
            "The key is over 256 MiB; export it instead".into(),
        ));
    }
    let (payload, pttl): (Option<Vec<u8>>, i64) =
        query(s, on_db(db).cmd("DUMP").arg(key).cmd("PTTL").arg(key)).await?;
    let payload = payload.ok_or_else(|| missing(key))?;
    let mut pipe = on_db(target_db);
    // 0 = no expiry.
    pipe.cmd("RESTORE")
        .arg(to)
        .arg(pttl.max(0))
        .arg(payload.as_slice());
    if replace {
        pipe.arg("REPLACE");
    }
    match pipe.query_async::<Value>(&mut target.clone()).await {
        Ok(_) => Ok(()),
        // A failing command inside a pipeline arrives as a "Pipeline failure" error, whose
        // text still names the server's error code.
        Err(e) if e.to_string().contains("BUSYKEY") => Err(AppError::Invalid(format!(
            "A key named {to:?} already exists in db{target_db}"
        ))),
        Err(e) => Err(AppError::query(e)),
    }
}

// --- Commands that recreate a key ---

/// Elements and text a recreate command holds at most.
const SCRIPT_BYTES: usize = 256 << 10;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyScript {
    /// One command per line, in the syntax of the app's command tokenizer.
    pub text: String,
    /// The value has more elements than the command holds.
    pub truncated: bool,
}

/// One command argument as the command tokenizer reads it back to the same bytes: bare when
/// it holds only safe characters, else in double quotes with `\" \\ \n \r \t \xHH` escapes
/// (`\xHH` also stands for bytes that are not UTF-8).
pub fn quote_arg(arg: &[u8]) -> String {
    let safe = |b: &u8| b.is_ascii_alphanumeric() || b"_.:/@%+=,$-".contains(b);
    if !arg.is_empty() && arg.iter().all(safe) {
        return lossy(arg);
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut rest = arg;
    while !rest.is_empty() {
        let (good, bad) = match std::str::from_utf8(rest) {
            Ok(_) => (rest, &[][..]),
            Err(e) => {
                let (good, after) = rest.split_at(e.valid_up_to());
                let bad_len = e.error_len().unwrap_or(after.len());
                (good, &after[..bad_len])
            }
        };
        for c in lossy(good).chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c < ' ' || c == '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
        for b in bad {
            out.push_str(&format!("\\x{b:02x}"));
        }
        rest = &rest[good.len() + bad.len()..];
    }
    out.push('"');
    out
}

/// `head` and as many argument groups as fit in `budget` bytes (a group is never split);
/// whether some were left out.
fn variadic(head: &[&[u8]], groups: Vec<Vec<Vec<u8>>>, budget: usize) -> Result<(String, bool)> {
    let mut line = head
        .iter()
        .map(|a| quote_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    let mut taken = 0;
    for group in &groups {
        let quoted: Vec<String> = group.iter().map(|a| quote_arg(a)).collect();
        let added: usize = quoted.iter().map(|a| a.len() + 1).sum();
        if line.len() + added > budget {
            break;
        }
        for arg in quoted {
            line.push(' ');
            line.push_str(&arg);
        }
        taken += 1;
    }
    if taken == 0 {
        return Err(AppError::Invalid(
            "An element is too large for a command; use Export instead".into(),
        ));
    }
    Ok((line, taken < groups.len()))
}

fn script_lines(key: &[u8], kind: ValueKind, chunk: Chunk) -> Result<(Vec<String>, bool)> {
    Ok(match chunk {
        Chunk::Str(data) => {
            let line = [b"SET".as_slice(), key, &data]
                .iter()
                .map(|a| quote_arg(a))
                .collect::<Vec<_>>()
                .join(" ");
            if line.len() > SCRIPT_BYTES {
                return Err(AppError::Invalid(
                    "The string is too large for a command; use Export instead".into(),
                ));
            }
            (vec![line], false)
        }
        Chunk::Json(doc) => (
            vec![
                [b"JSON.SET".as_slice(), key, b"$", &doc]
                    .iter()
                    .map(|a| quote_arg(a))
                    .collect::<Vec<_>>()
                    .join(" "),
            ],
            false,
        ),
        Chunk::Pairs(fields) => {
            let groups = fields.into_iter().map(|(f, v)| vec![f, v]).collect();
            let (line, cut) = variadic(&[b"HSET", key], groups, SCRIPT_BYTES)?;
            (vec![line], cut)
        }
        Chunk::Items(items) => {
            let command: &[u8] = if kind == ValueKind::Set {
                b"SADD"
            } else {
                b"RPUSH"
            };
            let groups = items.into_iter().map(|i| vec![i]).collect();
            let (line, cut) = variadic(&[command, key], groups, SCRIPT_BYTES)?;
            (vec![line], cut)
        }
        Chunk::Scored(members) => {
            let groups = members
                .into_iter()
                .map(|(m, score)| vec![score.into_bytes(), m])
                .collect();
            let (line, cut) = variadic(&[b"ZADD", key], groups, SCRIPT_BYTES)?;
            (vec![line], cut)
        }
        Chunk::Entries(entries) => {
            let (mut lines, mut used, mut cut) = (Vec::new(), 0, false);
            for (id, fields) in entries {
                let mut parts = vec![b"XADD".to_vec(), key.to_vec(), id.into_bytes()];
                for (f, v) in fields {
                    parts.extend([f, v]);
                }
                let line = parts
                    .iter()
                    .map(|a| quote_arg(a))
                    .collect::<Vec<_>>()
                    .join(" ");
                if used + line.len() + 1 > SCRIPT_BYTES {
                    cut = true;
                    break;
                }
                used += line.len() + 1;
                lines.push(line);
            }
            if lines.is_empty() {
                return Err(AppError::Invalid(
                    "An entry is too large for a command; use Export instead".into(),
                ));
            }
            (lines, cut)
        }
    })
}

/// Commands that recreate `key` with its value (the first 500 elements, 256 KiB at most) and
/// TTL. Writes nothing; the text goes to an editor or the clipboard.
pub async fn key_script(manager: &ConnectionManager, db: &str, key: &str) -> Result<KeyScript> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let (type_name, ttl): (String, i64) =
        query(m, on_db(db).cmd("TYPE").arg(key).cmd("PTTL").arg(key)).await?;
    if type_name == "none" {
        return Err(missing(key));
    }
    let mut reader = Reader::new(&type_name, key.as_bytes())?;
    let mut first = reader.next(m, db).await?.ok_or_else(|| missing(key))?;
    // SCAN's COUNT is only a hint: a hash or set batch can hold a few more than CHUNK.
    let over = match &mut first {
        Chunk::Pairs(v) if v.len() > CHUNK => {
            v.truncate(CHUNK);
            true
        }
        Chunk::Items(v) if v.len() > CHUNK => {
            v.truncate(CHUNK);
            true
        }
        _ => false,
    };
    let more = reader.next(m, db).await?.is_some();
    let (mut lines, cut) = script_lines(key.as_bytes(), reader.kind, first)?;
    if ttl > 0 {
        lines.push(format!("PEXPIRE {} {ttl}", quote_arg(key.as_bytes())));
    }
    Ok(KeyScript {
        text: lines.join("\n"),
        truncated: cut || more || over,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::redis::tokenize;

    #[test]
    fn parses_info_sections() {
        let text = "# Server\r\nredis_version:8.0.1\r\nuptime_in_seconds:42\r\n\r\n# Keyspace\r\ndb0:keys=3,expires=1,avg_ttl=0\r\n";
        assert_eq!(
            parse_info(text),
            vec![
                InfoSection {
                    name: "Server".into(),
                    entries: vec![
                        ("redis_version".into(), "8.0.1".into()),
                        ("uptime_in_seconds".into(), "42".into()),
                    ],
                },
                InfoSection {
                    name: "Keyspace".into(),
                    entries: vec![("db0".into(), "keys=3,expires=1,avg_ttl=0".into())],
                },
            ]
        );
        // Values keep their colons (e.g. addresses), and a missing heading still lists.
        let sections = parse_info("master_replid:abc\nslave0:ip=1.2.3.4,port=1:2\n");
        assert_eq!(sections[0].name, "Info");
        assert_eq!(sections[0].entries[1].1, "ip=1.2.3.4,port=1:2");
        assert!(parse_info("").is_empty());
    }

    #[test]
    fn parses_slowlog_replies() {
        let args = |words: &[&str]| {
            Value::Array(
                words
                    .iter()
                    .map(|w| Value::BulkString(w.as_bytes().to_vec()))
                    .collect(),
            )
        };
        let long = "x".repeat(300);
        let reply = Value::Array(vec![
            Value::Array(vec![
                Value::Int(14),
                Value::Int(1_309_448_221),
                Value::Int(15),
                args(&["SET", "key", &long]),
                Value::BulkString(b"127.0.0.1:58217".to_vec()),
                Value::BulkString(b"worker".to_vec()),
            ]),
            // Redis 3 sends no client fields.
            Value::Array(vec![
                Value::Int(13),
                Value::Int(1_309_448_128),
                Value::Int(30),
                args(&["PING"]),
            ]),
        ]);
        let entries = parse_slowlog(reply);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, 14);
        assert_eq!(entries[0].micros, 15);
        assert_eq!(entries[0].client, "127.0.0.1:58217");
        assert_eq!(entries[0].name, "worker");
        assert!(entries[0].command.starts_with("SET key xxx"));
        assert!(entries[0].command.chars().count() <= SLOWLOG_ARG_CHARS + 20);
        assert!(entries[0].command.ends_with('…'));
        assert_eq!(entries[1].command, "PING");
        assert_eq!(entries[1].client, "");
        assert!(parse_slowlog(Value::Nil).is_empty());
    }

    #[test]
    fn parses_client_list_lines() {
        let text = "id=3 addr=127.0.0.1:58 laddr=127.0.0.1:6379 fd=8 name= age=12 idle=5 flags=N db=2 sub=0 cmd=client|list user=default\nid=4 addr=[::1]:5 name=worker age=0 idle=0 flags=P db=0 cmd=subscribe user=app\n\n";
        let clients = parse_clients(text);
        assert_eq!(clients.len(), 2);
        assert_eq!(
            clients[0],
            ClientInfo {
                id: 3,
                addr: "127.0.0.1:58".into(),
                name: String::new(),
                user: "default".into(),
                age_secs: 12,
                idle_secs: 5,
                db: "2".into(),
                cmd: "client|list".into(),
                flags: "N".into(),
            }
        );
        assert_eq!(clients[1].name, "worker");
        assert_eq!(clients[1].addr, "[::1]:5");
    }

    #[test]
    fn escapes_prefixes_for_scan() {
        assert_eq!(prefix_pattern("cache:item:"), "cache:item:*");
        assert_eq!(prefix_pattern(""), "*");
        assert_eq!(prefix_pattern(r"a*b?[c]\d:"), r"a\*b\?\[c\]\\d:*");
    }

    #[test]
    fn names_export_files() {
        assert_eq!(export_file_name("3", ""), "redis-db3.jsonl");
        assert_eq!(
            export_file_name("0", "cache:item:"),
            "redis-db0-cache_item.jsonl"
        );
        assert_eq!(export_file_name("0", "a/b\\c*"), "redis-db0-a_b_c.jsonl");
    }

    /// What the app's command tokenizer reads back must be the original bytes.
    #[test]
    fn quote_arg_round_trips_through_the_tokenizer() {
        let mut cases: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
        cases.extend(
            [
                "",
                "plain",
                "user:1000",
                "has space",
                "tab\there",
                "line\nbreak\r\n",
                r#"quote " and ' and \ backslash"#,
                r"user\*",
                "한글 값",
                "nbsp\u{a0}here",
                "line\u{2028}sep",
                "\u{85}next",
                "\u{feff}bom",
                "-",
                "$",
                "{json: [1, 2], \"k\": \"v\"}",
            ]
            .map(|s| s.as_bytes().to_vec()),
        );
        cases.push(vec![b'a', 0xff, b'b', 0xc3, 0x28, 0xe2, 0x82]);
        cases.push((0..=255u8).collect());
        for case in cases {
            let quoted = quote_arg(&case);
            let tokens = tokenize(&format!("SET {quoted} x")).unwrap();
            assert_eq!(
                tokens,
                vec![b"SET".to_vec(), case.clone(), b"x".to_vec()],
                "{case:?} quoted as {quoted}"
            );
        }
        assert_eq!(quote_arg(b"user:1"), "user:1");
        assert_eq!(quote_arg(b""), "\"\"");
        assert_eq!(quote_arg(b"a b"), "\"a b\"");
        assert_eq!(quote_arg(&[0, 0xff]), "\"\\x00\\xff\"");
    }

    #[test]
    fn variadic_cuts_between_groups() {
        let groups = vec![
            vec![b"f1".to_vec(), b"v1".to_vec()],
            vec![b"f2".to_vec(), b"v2".to_vec()],
            vec![b"f3".to_vec(), b"v3".to_vec()],
        ];
        let (line, cut) = variadic(&[b"HSET", b"h"], groups.clone(), 1000).unwrap();
        assert_eq!(line, "HSET h f1 v1 f2 v2 f3 v3");
        assert!(!cut);
        let (line, cut) = variadic(&[b"HSET", b"h"], groups.clone(), 17).unwrap();
        assert_eq!(line, "HSET h f1 v1");
        assert!(cut);
        // Not even one element fits.
        assert!(variadic(&[b"HSET", b"h"], groups, 6).is_err());
    }

    #[test]
    fn builds_recreate_commands_that_tokenize() {
        let key = "user:1 \"x\"";
        let (lines, cut) = script_lines(
            key.as_bytes(),
            ValueKind::Hash,
            Chunk::Pairs(vec![
                (b"name".to_vec(), "김 민준".as_bytes().to_vec()),
                (b"raw".to_vec(), vec![0, 1, 0xff]),
            ]),
        )
        .unwrap();
        assert!(!cut);
        let tokens = tokenize(&lines[0]).unwrap();
        assert_eq!(
            tokens,
            vec![
                b"HSET".to_vec(),
                key.as_bytes().to_vec(),
                b"name".to_vec(),
                "김 민준".as_bytes().to_vec(),
                b"raw".to_vec(),
                vec![0, 1, 0xff],
            ]
        );
        let (lines, _) = script_lines(
            b"z",
            ValueKind::Zset,
            Chunk::Scored(vec![
                (b"a".to_vec(), "1.5".into()),
                (b"b".to_vec(), "inf".into()),
            ]),
        )
        .unwrap();
        assert_eq!(lines, ["ZADD z 1.5 a inf b"]);
        let (lines, _) = script_lines(
            b"s",
            ValueKind::Stream,
            Chunk::Entries(vec![
                ("1-0".into(), vec![(b"f".to_vec(), b"v w".to_vec())]),
                ("2-0".into(), vec![(b"g".to_vec(), b"x".to_vec())]),
            ]),
        )
        .unwrap();
        assert_eq!(lines, ["XADD s 1-0 f \"v w\"", "XADD s 2-0 g x"]);
        let (lines, _) =
            script_lines(b"j", ValueKind::Json, Chunk::Json(br#"{"a": 1}"#.to_vec())).unwrap();
        assert_eq!(lines, [r#"JSON.SET j $ "{\"a\": 1}""#]);
        let items = || Chunk::Items(vec![b"a b".to_vec(), b"c".to_vec()]);
        let (lines, _) = script_lines(b"l", ValueKind::List, items()).unwrap();
        assert_eq!(lines, [r#"RPUSH l "a b" c"#]);
        let (lines, _) = script_lines(b"s", ValueKind::Set, items()).unwrap();
        assert_eq!(lines, [r#"SADD s "a b" c"#]);
        // A huge string is refused rather than cut: a cut SET would store a wrong value.
        let huge = Chunk::Str(vec![b'x'; SCRIPT_BYTES + 1]);
        assert!(script_lines(b"k", ValueKind::Str, huge).is_err());
    }

    #[test]
    fn encodes_bytes_for_the_file() {
        assert_eq!(bytes_json("héllo".as_bytes()), json!("héllo"));
        assert_eq!(bytes_json(&[0x61, 0xff]), json!({ "hex": "61ff" }));
        assert_eq!(bytes_json(b""), json!(""));
        for data in [
            b"text".to_vec(),
            vec![0, 255, 7],
            "한글".as_bytes().to_vec(),
        ] {
            let back: Bytes = serde_json::from_value(bytes_json(&data)).unwrap();
            assert_eq!(back.into_vec().unwrap(), data);
        }
        assert!(from_hex("abc").is_err());
        assert!(from_hex("zz").is_err());
        assert!(from_hex("é1").is_err());
        assert_eq!(from_hex("00ff7F").unwrap(), [0, 255, 127]);
    }

    #[test]
    fn writes_records_and_reads_them_back_as_commands() {
        let line = record(b"h", "hash", Some(1500), true, json!([["f", "v"]]));
        assert_eq!(
            line.to_string(),
            r#"{"key":"h","type":"hash","ttlMs":1500,"value":[["f","v"]]}"#
        );
        let cont = record(&[0xff], "list", None, false, json!(["a"]));
        assert_eq!(
            cont.to_string(),
            r#"{"key":{"hex":"ff"},"type":"list","cont":true,"value":["a"]}"#
        );
        let parsed: Record = serde_json::from_value(line).unwrap();
        assert_eq!(parsed.ttl_ms, Some(1500));
        assert!(!parsed.cont);
        let parsed: Record = serde_json::from_value(cont).unwrap();
        assert!(parsed.cont && parsed.ttl_ms.is_none());
        assert_eq!(parsed.key.into_vec().unwrap(), [0xff]);

        let args = |cmd: &Cmd| {
            cmd.args_iter()
                .map(|a| match a {
                    redis::Arg::Simple(b) => lossy(b),
                    _ => "<cursor>".into(),
                })
                .collect::<Vec<_>>()
        };
        let first = write_commands("string", b"k", json!("v1"), true).unwrap();
        assert_eq!(args(&first[0]), ["SET", "k", "v1"]);
        let more = write_commands("string", b"k", json!("v2"), false).unwrap();
        assert_eq!(args(&more[0]), ["APPEND", "k", "v2"]);
        let hash = write_commands(
            "hash",
            b"h",
            json!([["a", "1"], [{ "hex": "62" }, "2"]]),
            true,
        )
        .unwrap();
        assert_eq!(args(&hash[0]), ["HSET", "h", "a", "1", "b", "2"]);
        let zset =
            write_commands("zset", b"z", json!([["m", "1.5"], ["n", "-inf"]]), true).unwrap();
        assert_eq!(args(&zset[0]), ["ZADD", "z", "1.5", "m", "-inf", "n"]);
        let stream = write_commands(
            "stream",
            b"s",
            json!([{ "id": "1-0", "fields": [["f", "v"]] }, { "id": "2-0", "fields": [["g", "w"]] }]),
            true,
        )
        .unwrap();
        assert_eq!(stream.len(), 2);
        assert_eq!(args(&stream[1]), ["XADD", "s", "2-0", "g", "w"]);
        let doc = write_commands("ReJSON-RL", b"j", json!("{\"a\":1}"), true).unwrap();
        assert_eq!(args(&doc[0]), ["JSON.SET", "j", "$", "{\"a\":1}"]);

        assert!(write_commands("hash", b"h", json!([]), true).is_err());
        assert!(write_commands("hash", b"h", json!("oops"), true).is_err());
        assert!(write_commands("ReJSON-RL", b"j", json!("{}"), false).is_err());
        assert!(write_commands("MBbloom--", b"b", json!([]), true).is_err());
    }

    #[test]
    fn checks_the_file_header() {
        let ok = json!({ "format": FORMAT, "version": FORMAT_VERSION }).to_string();
        assert!(check_header(ok.as_bytes()).is_ok());
        assert!(check_header(br#"{"format":"other","version":1}"#).is_err());
        assert!(check_header(br#"{"format":"dbique-redis-jsonl","version":2}"#).is_err());
        assert!(check_header(b"not json").is_err());
    }

    #[test]
    fn keeps_split_characters_for_the_next_string_chunk() {
        let text = "가나".as_bytes(); // 3 bytes per character
        assert_eq!(utf8_safe_len(&text[..4], false), 3);
        assert_eq!(utf8_safe_len(&text[..4], true), 4);
        assert_eq!(utf8_safe_len(text, false), 6);
        // Binary data is never trimmed: it is written as hex whole.
        assert_eq!(utf8_safe_len(&[0xff, 0xff, 0xe2], false), 3);
        assert_eq!(utf8_safe_len(b"", false), 0);
    }

    #[test]
    fn cuts_text_at_a_character_boundary() {
        assert_eq!(truncate_text("abc".into(), 3), "abc");
        assert_eq!(truncate_text("abcd".into(), 3), "abc…");
        assert_eq!(truncate_text("한글".into(), 4), "한…");
    }

    fn line(text: &str) -> StreamLine {
        StreamLine {
            seq: 0,
            at_ms: 0,
            channel: None,
            pattern: None,
            text: text.into(),
        }
    }

    #[test]
    fn stream_buffer_drops_the_oldest_and_reports_it() {
        let mut buf = Buf::new();
        for i in 0..5 {
            buf.push(3, line(&i.to_string()));
        }
        let all = buf.poll(0);
        assert_eq!(
            all.lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"]
        );
        assert_eq!(all.lines[0].seq, 2);
        assert_eq!((all.next, all.dropped), (5, 2));

        // Polling from `next` gets only what is new.
        buf.push(3, line("5"));
        let more = buf.poll(all.next);
        assert_eq!(more.lines.len(), 1);
        assert_eq!(more.lines[0].text, "5");
        assert_eq!((more.next, more.dropped), (6, 0));
        let none = buf.poll(more.next);
        assert!(none.lines.is_empty() && none.stopped.is_none());

        // A reader that fell behind is told how much it lost.
        let behind = buf.poll(1);
        assert_eq!((behind.lines.len(), behind.dropped), (3, 2));
    }

    #[test]
    fn streams_stop_at_their_caps() {
        let shared = Shared {
            buf: Mutex::new(Buf::new()),
            stop: AtomicBool::new(false),
            task: Mutex::new(None),
        };
        let limits = Limits {
            keep: 3,
            max_lines: Some(2),
            max_time: Duration::from_secs(30),
        };
        let now = Instant::now();
        assert_eq!(should_stop(&shared, now, &limits), None);
        assert_eq!(push_line(&shared, &limits, None, None, "a".into()), None);
        assert_eq!(
            push_line(&shared, &limits, None, None, "b".into()).as_deref(),
            Some("Line limit of 2 reached")
        );
        // The time cap and the stop request.
        let long_ago = now.checked_sub(Duration::from_secs(31)).unwrap_or(now);
        if long_ago < now {
            let why = should_stop(&shared, long_ago, &limits).unwrap();
            assert!(why.starts_with("Time limit of 30 s"), "{why}");
        }
        shared.stop.store(true, Ordering::Relaxed);
        assert_eq!(
            should_stop(&shared, now, &limits).as_deref(),
            Some("Stopped")
        );
        // Nothing read it for too long: the panel is gone.
        shared.stop.store(false, Ordering::Relaxed);
        lock(&shared.buf).last_poll = now.checked_sub(STREAM_IDLE + TICK).unwrap_or(now);
        if lock(&shared.buf).last_poll < now {
            let why = should_stop(&shared, now, &limits).unwrap();
            assert!(why.contains("nothing was reading"), "{why}");
        }
        // A long payload is cut.
        let big = "x".repeat(LINE_BYTES * 2);
        push_line(&shared, &limits, None, None, big);
        let poll = lock(&shared.buf).poll(0);
        assert_eq!(
            poll.lines.last().unwrap().text.len(),
            LINE_BYTES + '…'.len_utf8()
        );
    }
}
