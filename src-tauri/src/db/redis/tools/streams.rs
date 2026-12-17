//! Live streams: MONITOR and SUBSCRIBE/PSUBSCRIBE, each on its own connection. The panel
//! polls for new lines; a stream stops itself at its line or time cap, or when nobody polls it.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use redis::{ProtocolVersion, RedisError, Value};
use serde::Serialize;

use super::{bytes, lossy, truncate_text};
use crate::db::redis::client;
use crate::db::{CONNECT_TIMEOUT, lock};
use crate::error::{AppError, Result};
use crate::store::Connection;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Redis errors that mean the transport broke, not that the server refused the command.
fn setup_error(e: RedisError) -> AppError {
    if e.is_io_error() || e.is_timeout() || e.is_connection_dropped() {
        AppError::connection(e)
    } else {
        AppError::query(e)
    }
}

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

/// Why a stream ended. A code, not text: the panel words it in the reader's language.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StopReason {
    /// Asked to stop, or its connection was closed.
    Stopped,
    TimeLimit {
        seconds: u64,
    },
    LineLimit {
        lines: u64,
    },
    /// Nobody was polling it: the panel closed.
    Idle,
    ServerClosed,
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
    pub stopped: Option<StopReason>,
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
    /// The connection it was started on, so closing that connection's session can end it.
    conn_id: String,
    buf: Mutex<Buf>,
    stop: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Every running or just-ended stream by id. A global because the session cache belongs to
/// the app state, which streams must not add to.
static STREAMS: LazyLock<Mutex<HashMap<String, Arc<Shared>>>> = LazyLock::new(Default::default);

/// Drops long-stale streams, refuses too many live ones, and adds a new entry.
fn register(conn_id: &str) -> Result<(String, Arc<Shared>)> {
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
        conn_id: conn_id.to_string(),
        buf: Mutex::new(Buf::new()),
        stop: AtomicBool::new(false),
        task: Mutex::new(None),
    });
    streams.insert(id.clone(), shared.clone());
    Ok((id, shared))
}

/// The reason to end the stream now, if any.
fn should_stop(shared: &Shared, started: Instant, limits: &Limits) -> Option<StopReason> {
    if shared.stop.load(Ordering::Relaxed) {
        return Some(StopReason::Stopped);
    }
    if started.elapsed() >= limits.max_time {
        return Some(StopReason::TimeLimit {
            seconds: limits.max_time.as_secs(),
        });
    }
    if lock(&shared.buf).last_poll.elapsed() > STREAM_IDLE {
        return Some(StopReason::Idle);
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
) -> Option<StopReason> {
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
        .map(|lines| StopReason::LineLimit { lines })
}

fn finish(shared: &Shared, reason: StopReason) {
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
            Ok(None) => break StopReason::ServerClosed,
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
            Ok(None) => break StopReason::ServerClosed,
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
    // The relay only has to outlive the connect: the connection it carries then runs on its own.
    let (client, _relay) = client(conn, password, ProtocolVersion::RESP2).await?;
    let monitor = connecting(client.get_async_monitor()).await?;
    let (stream, shared) = register(&conn.id)?;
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
    // The relay only has to outlive the connect: the connection it carries then runs on its own.
    let (client, _relay) = client(conn, password, ProtocolVersion::RESP2).await?;
    let mut pubsub = connecting(client.get_async_pubsub()).await?;
    for channel in channels {
        pubsub.subscribe(channel).await.map_err(setup_error)?;
    }
    for pattern in patterns {
        pubsub.psubscribe(pattern).await.map_err(setup_error)?;
    }
    let (stream, shared) = register(&conn.id)?;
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

/// Ends every stream of `conn_id`; each says "Stopped" to its panel's next poll.
pub fn stop_conn_streams(conn_id: &str) {
    for shared in lock(&STREAMS).values() {
        if shared.conn_id == conn_id {
            shared.stop.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            conn_id: "c".into(),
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
            push_line(&shared, &limits, None, None, "b".into()),
            Some(StopReason::LineLimit { lines: 2 })
        );
        // The time cap and the stop request.
        let long_ago = now.checked_sub(Duration::from_secs(31)).unwrap_or(now);
        if long_ago < now {
            assert_eq!(
                should_stop(&shared, long_ago, &limits),
                Some(StopReason::TimeLimit { seconds: 30 })
            );
        }
        shared.stop.store(true, Ordering::Relaxed);
        assert_eq!(
            should_stop(&shared, now, &limits),
            Some(StopReason::Stopped)
        );
        // Nothing read it for too long: the panel is gone.
        shared.stop.store(false, Ordering::Relaxed);
        lock(&shared.buf).last_poll = now.checked_sub(STREAM_IDLE + TICK).unwrap_or(now);
        if lock(&shared.buf).last_poll < now {
            assert_eq!(should_stop(&shared, now, &limits), Some(StopReason::Idle));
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
