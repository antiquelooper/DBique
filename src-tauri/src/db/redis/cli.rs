//! What the Redis CLI sends for a command line. The reply keeps its
//! RESP type so the transcript can print it like `redis-cli`, whole-collection reads become
//! pages of 100 so a huge key never lands in the webview at once, and the commands that would
//! wreck the connection every tab shares are refused.

use std::collections::HashSet;
use std::fmt::Write;
use std::time::{Duration, Instant};

use redis::aio::ConnectionManager;
use redis::{Cmd, FromRedisValue, Value};
use serde::Serialize;

use super::{db_index, on_db, pairs, redis_error, server_error, shown_len, tokenize};
use crate::db::ROW_LIMIT;
use crate::error::{AppError, Result};

/// Elements of a collection one page asks the server for.
const PAGE: usize = 100;
/// Slots one SCAN round of a translated `KEYS` examines.
const KEYS_COUNT: usize = 1000;
/// A translated `KEYS` page stops after this long, however few keys it found: its cursor goes on.
const KEYS_BUDGET: Duration = Duration::from_secs(2);
/// Elements a read that has no pages (`HKEYS`, `SUNION`, …) may return before it is refused: the
/// driver holds the whole reply in memory, and only then is it cut at `ROW_LIMIT`.
const WHOLE_READ_CAP: i64 = 100_000;

/// A reply with its RESP type, in the shape the transcript prints (`redis-cli` style).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Reply {
    Nil,
    /// Decimal text: JS numbers lose integers beyond 2^53.
    Int {
        v: String,
    },
    Double {
        v: String,
    },
    Bool {
        v: bool,
    },
    Big {
        v: String,
    },
    /// A simple string (`OK`, `PONG`): printed without quotes.
    Status {
        v: String,
    },
    /// A bulk string. `bin`: the bytes were not UTF-8, so `v` is already `redis-cli`'s escaped
    /// form (`\x80`). `cut`: the string had this many bytes and `v` holds the first `VALUE_CAP`.
    Bulk {
        v: String,
        bin: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        cut: Option<usize>,
    },
    /// An error inside a reply (one failed command of `EXEC`).
    Error {
        v: String,
    },
    Array {
        v: Vec<Reply>,
    },
    Set {
        v: Vec<Reply>,
    },
    Map {
        v: Vec<(Reply, Reply)>,
    },
}

/// How the pages of one command combine when "Load more" fetches the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Join {
    /// The page stands alone: a `SCAN` the user typed, whose reply carries its own cursor.
    Alone,
    /// The next page's elements follow this page's (`LRANGE`, `ZRANGE` windows).
    Append,
    /// Like `Append`, minus elements already shown: SCAN may return one twice.
    Union,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliOutput {
    pub reply: Reply,
    /// What was sent when that differs from the typed line (a translated page, or a SCAN that
    /// continued from a cursor), as a command line.
    pub executed: Option<String>,
    /// Pass back with the same line for the next page; none when there is no more.
    pub more: Option<String>,
    pub join: Join,
    /// The top-level collection was cut at `ROW_LIMIT` elements.
    pub truncated: bool,
    pub elapsed_ms: u64,
}

/// Commands the CLI refuses. Pub/Sub and MONITOR stream until stopped and have panels with their
/// own connections; the rest would block, or change the state of, the multiplexed connection
/// every tab shares (a `MULTI` left open queues other tabs' commands).
pub fn refuse(tokens: &[Vec<u8>]) -> Result<()> {
    let Some(name) = tokens.first() else {
        return Ok(());
    };
    let name = String::from_utf8_lossy(name).to_ascii_uppercase();
    let has = |word: &str| {
        tokens[1..]
            .iter()
            .any(|a| a.eq_ignore_ascii_case(word.as_bytes()))
    };
    match name.as_str() {
        "MONITOR" | "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "UNSUBSCRIBE" | "PUNSUBSCRIBE"
        | "SUNSUBSCRIBE" => Err(AppError::Invalid(format!(
            "{name} streams until it is stopped, so it runs in its own panel: open Monitor or \
             Pub/Sub from the connection menu"
        ))),
        // Logging in again changes the user for every tab on the shared connection, and a
        // wrong password left it out of step; credentials belong in the connection settings.
        "AUTH" => Err(AppError::Invalid(
            "AUTH would change the user of the connection DBique shares between tabs: set the \
             user and password in the connection settings instead"
                .into(),
        )),
        "MULTI" | "EXEC" | "DISCARD" | "WATCH" | "UNWATCH" | "HELLO" | "RESET" | "QUIT"
        | "BLPOP" | "BRPOP" | "BLMOVE" | "BRPOPLPUSH" | "BLMPOP" | "BZPOPMIN" | "BZPOPMAX"
        | "BZMPOP" | "WAIT" | "WAITAOF" | "SYNC" | "PSYNC" => Err(shared(&name)),
        "CLIENT" if has("REPLY") => Err(shared(&name)),
        "XREAD" | "XREADGROUP" if has("BLOCK") => Err(shared(&name)),
        _ => Ok(()),
    }
}

fn shared(name: &str) -> AppError {
    AppError::Invalid(format!(
        "{name} would block or change the state of the connection DBique shares between tabs, \
         so the CLI does not run it"
    ))
}

/// Runs one command line. Whole-collection reads come back as one page of 100 (`more` is the
/// cursor of the next); anything else runs as typed and is cut at `ROW_LIMIT` elements.
pub async fn run(
    manager: &ConnectionManager,
    line: &str,
    db: Option<&str>,
    cursor: Option<&str>,
) -> Result<CliOutput> {
    let started = Instant::now();
    let db = db_index(db)?;
    let tokens = tokenize(line)?;
    if tokens.is_empty() {
        return Err(AppError::Invalid("Enter a Redis command".into()));
    }
    refuse(&tokens)?;
    let m = &mut manager.clone();
    let mut out = match plan(&tokens) {
        Plan::Plain => plain(m, db, &tokens).await?,
        Plan::Scan { at } => scan_as_typed(m, db, tokens, at, cursor).await?,
        Plan::Members { hash } => members(m, db, &tokens[1], hash, cursor).await?,
        Plan::Keys => keys(m, db, &tokens[1], cursor).await?,
        Plan::Range {
            command,
            len,
            start,
            stop,
        } => range(m, db, &tokens, (command, len), (start, stop), cursor).await?,
    };
    out.elapsed_ms = crate::db::elapsed_ms(started);
    Ok(out)
}

/// How a command line is run.
#[derive(Debug, PartialEq)]
enum Plan {
    /// As typed.
    Plain,
    /// `SCAN`, `HSCAN`, `SSCAN` or `ZSCAN` as typed; `at` is the index of the cursor argument.
    Scan { at: usize },
    /// `HGETALL` or `SMEMBERS` as `HSCAN` or `SSCAN` pages.
    Members { hash: bool },
    /// `KEYS pattern` as `SCAN … MATCH`: the server never blocks on the whole keyspace.
    Keys,
    /// `LRANGE`, `ZRANGE` or `ZREVRANGE` over a range that may hold more than a page: windows
    /// of 100 by rank. `len` is the command that counts the elements.
    Range {
        command: &'static str,
        len: &'static str,
        start: i64,
        stop: i64,
    },
}

fn int(token: &[u8]) -> Option<i64> {
    std::str::from_utf8(token).ok()?.parse().ok()
}

/// A cursor the server could have handed out.
fn is_cursor(token: &[u8]) -> bool {
    std::str::from_utf8(token).is_ok_and(|t| t.parse::<u64>().is_ok())
}

/// A range of ranks that can hold more than a page. Ranges that count from the end (`-1`) of a
/// collection of unknown length are assumed to.
fn needs_windows(start: i64, stop: i64) -> bool {
    if (start >= 0) == (stop >= 0) {
        stop.saturating_sub(start).saturating_add(1) > PAGE as i64
    } else {
        true
    }
}

fn plan(tokens: &[Vec<u8>]) -> Plan {
    let Some(name) = tokens.first() else {
        return Plan::Plain;
    };
    let name = String::from_utf8_lossy(name).to_ascii_uppercase();
    let args = &tokens[1..];
    let is = |t: &[u8], word: &str| t.eq_ignore_ascii_case(word.as_bytes());
    match (name.as_str(), args.len()) {
        ("HGETALL", 1) => Plan::Members { hash: true },
        ("SMEMBERS", 1) => Plan::Members { hash: false },
        ("KEYS", 1) => Plan::Keys,
        ("SCAN", n) if n >= 1 && is_cursor(&args[0]) => Plan::Scan { at: 1 },
        ("HSCAN" | "SSCAN" | "ZSCAN", n) if n >= 2 && is_cursor(&args[1]) => Plan::Scan { at: 2 },
        ("LRANGE", 3) => match (int(&args[1]), int(&args[2])) {
            (Some(start), Some(stop)) if needs_windows(start, stop) => Plan::Range {
                command: "LRANGE",
                len: "LLEN",
                start,
                stop,
            },
            _ => Plan::Plain,
        },
        // Rank ranges only: BYSCORE, BYLEX and LIMIT have no rank to window by.
        ("ZRANGE" | "ZREVRANGE", n) if n >= 3 => {
            let rev = name == "ZREVRANGE";
            let tail_ok = args[3..]
                .iter()
                .all(|t| is(t, "WITHSCORES") || (!rev && is(t, "REV")));
            match (int(&args[1]), int(&args[2])) {
                (Some(start), Some(stop)) if tail_ok && needs_windows(start, stop) => Plan::Range {
                    command: if rev { "ZREVRANGE" } else { "ZRANGE" },
                    len: "ZCARD",
                    start,
                    stop,
                },
                _ => Plan::Plain,
            }
        }
        _ => Plan::Plain,
    }
}

/// Which of a command's key cardinalities bounds its reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fold {
    /// The first key (`HKEYS`, `SDIFF`).
    First,
    /// The smallest (`SINTER`).
    Min,
    /// The total (`SUNION`).
    Sum,
}

impl Fold {
    fn apply(self, sizes: &[i64]) -> i64 {
        let mut sizes = sizes.iter().copied();
        match self {
            Self::First => sizes.next(),
            Self::Min => sizes.min(),
            Self::Sum => Some(sizes.fold(0, i64::saturating_add)),
        }
        .unwrap_or(0)
    }
}

/// How a command that has no pages of its own is kept from returning a huge reply.
#[derive(Debug, PartialEq)]
enum Bound {
    /// As typed.
    None,
    /// With a `LIMIT` / `COUNT` of at most `ROW_LIMIT + 1`: the extra element is what makes
    /// the reply count as cut.
    Sent(Vec<Vec<u8>>),
    /// The reply holds as many elements as these keys' `len` command counts, `fold`ed.
    Sized { len: &'static str, fold: Fold },
}

/// `tokens` with the `word` clause from `tokens[4..]` capped (`at`: tokens from the keyword to its
/// count), or added when it is missing. A count already within `ROW_LIMIT` stays as typed.
fn capped(tokens: &[Vec<u8>], word: &str, at: usize) -> Bound {
    let limit = (ROW_LIMIT + 1).to_string().into_bytes();
    let mut sent = tokens.to_vec();
    match tokens[4..]
        .iter()
        .position(|t| t.eq_ignore_ascii_case(word.as_bytes()))
    {
        Some(p) => {
            // A missing count is the server's to reject.
            let Some(count) = sent.get_mut(4 + p + at) else {
                return Bound::None;
            };
            if int(count).is_some_and(|c| (0..=ROW_LIMIT as i64).contains(&c)) {
                return Bound::None;
            }
            *count = limit;
        }
        None => {
            sent.push(word.into());
            if at == 2 {
                sent.push(b"0".into());
            }
            sent.push(limit);
        }
    }
    Bound::Sent(sent)
}

/// Bounds the commands that can return a whole collection when they run as typed: those `plan`
/// leaves as typed in the CLI, and every command of `execute`, which has no pages (`HGETALL`, a
/// wide `LRANGE`). `KEYS` is refused: the CLI pages it as `SCAN`, anywhere else it would block
/// the server.
fn restrict(tokens: &[Vec<u8>]) -> Result<Bound> {
    let Some(name) = tokens.first() else {
        return Ok(Bound::None);
    };
    let name = String::from_utf8_lossy(name).to_ascii_uppercase();
    let args = &tokens[1..];
    let by_score_or_lex =
        |t: &Vec<u8>| t.eq_ignore_ascii_case(b"BYSCORE") || t.eq_ignore_ascii_case(b"BYLEX");
    let sized = |len, fold| Ok(Bound::Sized { len, fold });
    // A rank range whose typed bounds do not cap the reply: counted from both ends, or longer
    // than the cap itself. The CLI windows rank ranges before this (`plan`).
    let wide = || {
        matches!((int(&args[1]), int(&args[2])),
            (Some(start), Some(stop))
                if (start >= 0) != (stop >= 0) || stop.saturating_sub(start) >= WHOLE_READ_CAP)
    };
    match (name.as_str(), args.len()) {
        ("KEYS", _) => Err(AppError::Invalid(
            "KEYS blocks the server while it walks the whole keyspace: use SCAN 0 MATCH <pattern> \
             COUNT 100 instead"
                .into(),
        )),
        ("HKEYS" | "HVALS" | "HGETALL", 1) => sized("HLEN", Fold::First),
        ("SMEMBERS", 1) => sized("SCARD", Fold::First),
        ("SUNION", n) if n >= 1 => sized("SCARD", Fold::Sum),
        ("SINTER", n) if n >= 1 => sized("SCARD", Fold::Min),
        ("SDIFF", n) if n >= 1 => sized("SCARD", Fold::First),
        ("ZRANGEBYSCORE" | "ZREVRANGEBYSCORE" | "ZRANGEBYLEX" | "ZREVRANGEBYLEX", 3..) => {
            Ok(capped(tokens, "LIMIT", 2))
        }
        // Rank ranges are windowed by `plan`; only these have no rank to window by.
        ("ZRANGE", 4..) if args[3..].iter().any(by_score_or_lex) => Ok(capped(tokens, "LIMIT", 2)),
        ("LRANGE", 3) if wide() => sized("LLEN", Fold::First),
        ("ZRANGE" | "ZREVRANGE", 3..) if wide() => sized("ZCARD", Fold::First),
        ("XRANGE" | "XREVRANGE", 3..) => Ok(capped(tokens, "COUNT", 1)),
        _ => Ok(Bound::None),
    }
}

/// Refuses a reply of more than `WHOLE_READ_CAP` elements.
fn check_size(elements: i64) -> Result<()> {
    if elements > WHOLE_READ_CAP {
        return Err(AppError::Invalid(format!(
            "The reply would hold up to {elements} elements, all read into memory at once: page \
             through them with HSCAN, SSCAN or ZSCAN, or ask for a smaller range"
        )));
    }
    Ok(())
}

/// What a command without pages is sent as when the reply has to be bounded: `None` runs it as
/// typed. A command that returns a whole collection is refused when the collection is huge.
pub(super) async fn bounded(
    m: &mut ConnectionManager,
    db: u32,
    tokens: &[Vec<u8>],
) -> Result<Option<Vec<Vec<u8>>>> {
    match restrict(tokens)? {
        Bound::None => Ok(None),
        Bound::Sent(sent) => Ok(Some(sent)),
        Bound::Sized { len, fold } => {
            // `First` needs only the first key, and the other arguments may not be keys at all
            // (`LRANGE key 0 -1`).
            let keys = if fold == Fold::First {
                &tokens[1..2]
            } else {
                &tokens[1..]
            };
            let mut sizes = Vec::with_capacity(keys.len());
            for key in keys {
                sizes.push(ask::<i64>(m, db, cmd(len, &[key.as_slice()])).await?);
            }
            check_size(fold.apply(&sizes))?;
            Ok(None)
        }
    }
}

// --- replies ---

/// `redis-cli`'s quoted form of `bytes`, without the quotes: UTF-8 stays readable, control
/// characters and invalid bytes are escaped.
pub(super) fn repr_body(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{7}' => out.push_str("\\a"),
                '\u{8}' => out.push_str("\\b"),
                c if (c as u32) < 0x20 || c == '\u{7f}' => {
                    let _ = write!(out, "\\x{:02x}", c as u32);
                }
                c => out.push(c),
            }
        }
        for b in chunk.invalid() {
            let _ = write!(out, "\\x{b:02x}");
        }
    }
    out
}

/// One argument as the tokenizer reads it back: bare when it can be, else double-quoted.
fn arg_text(arg: &[u8]) -> String {
    let bare = !arg.is_empty()
        && arg
            .iter()
            .all(|c| c.is_ascii_graphic() && !matches!(c, b'"' | b'\'' | b'\\'));
    if bare {
        String::from_utf8_lossy(arg).into_owned()
    } else {
        format!("\"{}\"", repr_body(arg))
    }
}

fn line_text(args: &[Vec<u8>]) -> String {
    let words: Vec<String> = args.iter().map(|a| arg_text(a)).collect();
    words.join(" ")
}

fn bulk(bytes: &[u8]) -> Reply {
    let end = shown_len(bytes);
    let (shown, cut) = (&bytes[..end], (end < bytes.len()).then_some(bytes.len()));
    match std::str::from_utf8(shown) {
        Ok(text) => Reply::Bulk {
            v: text.to_string(),
            bin: false,
            cut,
        },
        Err(_) => Reply::Bulk {
            v: repr_body(shown),
            bin: true,
            cut,
        },
    }
}

/// The elements of a collection, the top-level one cut at `ROW_LIMIT`.
fn elements(items: Vec<Value>, top: bool, truncated: &mut bool) -> Vec<Reply> {
    let cut = top && items.len() > ROW_LIMIT;
    *truncated |= cut;
    items
        .into_iter()
        .take(if cut { ROW_LIMIT } else { usize::MAX })
        .map(|item| reply(item, false, truncated))
        .collect()
}

/// `value` as a reply. A collection at the top is cut at `ROW_LIMIT` elements (`truncated`).
fn reply(value: Value, top: bool, truncated: &mut bool) -> Reply {
    match value {
        Value::Nil => Reply::Nil,
        Value::Int(i) => Reply::Int { v: i.to_string() },
        Value::BulkString(bytes) => bulk(&bytes),
        Value::SimpleString(s) => Reply::Status { v: s },
        Value::Okay => Reply::Status { v: "OK".into() },
        Value::Double(f) => Reply::Double { v: f.to_string() },
        Value::Boolean(b) => Reply::Bool { v: b },
        Value::VerbatimString { text, .. } => bulk(text.as_bytes()),
        Value::BigNumber(digits) => Reply::Big {
            v: String::from_utf8_lossy(&digits).into_owned(),
        },
        Value::Array(items) | Value::Push { data: items, .. } => Reply::Array {
            v: elements(items, top, truncated),
        },
        Value::Set(items) => Reply::Set {
            v: elements(items, top, truncated),
        },
        Value::Map(entries) => {
            let cut = top && entries.len() > ROW_LIMIT;
            *truncated |= cut;
            let keep = if cut { ROW_LIMIT } else { entries.len() };
            let mut out = Vec::with_capacity(keep);
            for (k, v) in entries.into_iter().take(keep) {
                out.push((reply(k, false, truncated), reply(v, false, truncated)));
            }
            Reply::Map { v: out }
        }
        Value::Attribute { data, .. } => reply(*data, top, truncated),
        Value::ServerError(e) => Reply::Error {
            v: server_error(&e),
        },
        // `Value` is non-exhaustive; print future reply types rather than failing.
        other => Reply::Status {
            v: format!("{other:?}"),
        },
    }
}

fn output(reply: Reply) -> CliOutput {
    CliOutput {
        reply,
        executed: None,
        more: None,
        join: Join::Alone,
        truncated: false,
        elapsed_ms: 0,
    }
}

// --- execution ---

/// One command on `db`, in the pipeline that selects the database first.
async fn ask<T: FromRedisValue>(m: &mut ConnectionManager, db: u32, cmd: Cmd) -> Result<T> {
    let (reply,): (T,) = on_db(db)
        .add_command(cmd)
        .query_async(m)
        .await
        .map_err(redis_error)?;
    Ok(reply)
}

fn cmd(name: &str, args: &[&[u8]]) -> Cmd {
    let mut cmd = Cmd::new();
    cmd.arg(name);
    for arg in args {
        cmd.arg(*arg);
    }
    cmd
}

async fn plain(m: &mut ConnectionManager, db: u32, tokens: &[Vec<u8>]) -> Result<CliOutput> {
    let sent = bounded(m, db, tokens).await?;
    let mut command = Cmd::new();
    for token in sent.as_deref().unwrap_or(tokens) {
        command.arg(token.as_slice());
    }
    let value: Value = ask(m, db, command).await?;
    let mut truncated = false;
    let reply = reply(value, true, &mut truncated);
    Ok(CliOutput {
        executed: sent.as_deref().map(line_text),
        truncated,
        ..output(reply)
    })
}

fn parse_cursor<T: std::str::FromStr>(cursor: Option<&str>, zero: T) -> Result<T> {
    cursor.map_or(Ok(zero), |c| {
        c.parse()
            .map_err(|_| AppError::Invalid(format!("Invalid cursor {c:?}")))
    })
}

/// A SCAN-family call: the next cursor and the batch.
async fn scan_call(m: &mut ConnectionManager, db: u32, command: Cmd) -> Result<(u64, Vec<Value>)> {
    ask(m, db, command).await
}

/// `SCAN`, `HSCAN`, `SSCAN`, `ZSCAN` as typed. The reply carries its own cursor; "Load more"
/// runs the same line from the cursor the last page ended at.
async fn scan_as_typed(
    m: &mut ConnectionManager,
    db: u32,
    mut tokens: Vec<Vec<u8>>,
    at: usize,
    cursor: Option<&str>,
) -> Result<CliOutput> {
    let executed = cursor.map(|c| {
        tokens[at] = c.as_bytes().to_vec();
        line_text(&tokens)
    });
    let mut command = Cmd::new();
    for token in &tokens {
        command.arg(token.as_slice());
    }
    let value: Value = ask(m, db, command).await?;
    let more = match &value {
        Value::Array(parts) => match parts.first() {
            Some(Value::BulkString(c)) if c.as_slice() != b"0" => {
                Some(String::from_utf8_lossy(c).into_owned())
            }
            _ => None,
        },
        _ => None,
    };
    let mut truncated = false;
    let shown = match value {
        // [cursor, items]: the items are the page, so they are what gets cut.
        Value::Array(parts) => match <[Value; 2]>::try_from(parts) {
            Ok([cursor, items]) => Reply::Array {
                v: vec![
                    reply(cursor, false, &mut truncated),
                    reply(items, true, &mut truncated),
                ],
            },
            Err(parts) => reply(Value::Array(parts), true, &mut truncated),
        },
        other => reply(other, true, &mut truncated),
    };
    Ok(CliOutput {
        executed,
        more,
        truncated,
        ..output(shown)
    })
}

fn dedupe_key(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::BulkString(b) => Some(b.clone()),
        Value::SimpleString(s) => Some(s.as_bytes().to_vec()),
        _ => None,
    }
}

/// `HGETALL` / `SMEMBERS`: `HSCAN` / `SSCAN` rounds until a page of 100 is in hand or the scan
/// ends. A small hash comes back whole in the first round.
async fn members(
    m: &mut ConnectionManager,
    db: u32,
    key: &[u8],
    hash: bool,
    cursor: Option<&str>,
) -> Result<CliOutput> {
    let command = if hash { "HSCAN" } else { "SSCAN" };
    let first: u64 = parse_cursor(cursor, 0)?;
    let mut at = first;
    let mut rounds = 0;
    let mut seen = HashSet::new();
    let mut found: Vec<(Value, Option<Value>)> = Vec::new();
    loop {
        let count = PAGE.to_string();
        let at_text = at.to_string();
        let args: [&[u8]; 4] = [key, at_text.as_bytes(), b"COUNT", count.as_bytes()];
        let (next, batch) = scan_call(m, db, cmd(command, &args)).await?;
        rounds += 1;
        at = next;
        if hash {
            for (field, value) in pairs(batch) {
                if dedupe_key(&field).is_none_or(|k| seen.insert(k)) {
                    found.push((field, Some(value)));
                }
            }
        } else {
            for member in batch {
                if dedupe_key(&member).is_none_or(|k| seen.insert(k)) {
                    found.push((member, None));
                }
            }
        }
        if at == 0 || found.len() >= PAGE {
            break;
        }
    }
    let mut truncated = false;
    let reply = if hash {
        Reply::Map {
            v: found
                .into_iter()
                .map(|(f, v)| {
                    (
                        reply(f, false, &mut truncated),
                        reply(v.unwrap_or(Value::Nil), false, &mut truncated),
                    )
                })
                .collect(),
        }
    } else {
        Reply::Set {
            v: found
                .into_iter()
                .map(|(m, _)| reply(m, false, &mut truncated))
                .collect(),
        }
    };
    let mut executed = format!("{command} {} {first} COUNT {PAGE}", arg_text(key));
    if rounds > 1 {
        executed.push_str(" …");
    }
    Ok(CliOutput {
        executed: Some(executed),
        more: (at != 0).then(|| at.to_string()),
        join: Join::Union,
        ..output(reply)
    })
}

/// `KEYS pattern` as `SCAN cursor MATCH pattern COUNT 1000` rounds, until 100 keys are in hand,
/// the scan ends, or the time budget is spent (a sparse pattern in a huge keyspace).
async fn keys(
    m: &mut ConnectionManager,
    db: u32,
    pattern: &[u8],
    cursor: Option<&str>,
) -> Result<CliOutput> {
    let first: u64 = parse_cursor(cursor, 0)?;
    let started = Instant::now();
    let mut at = first;
    let mut rounds = 0;
    let mut seen = HashSet::new();
    let mut found: Vec<Reply> = Vec::new();
    loop {
        let count = KEYS_COUNT.to_string();
        let at_text = at.to_string();
        let args: [&[u8]; 5] = [
            at_text.as_bytes(),
            b"MATCH",
            pattern,
            b"COUNT",
            count.as_bytes(),
        ];
        let (next, batch) = scan_call(m, db, cmd("SCAN", &args)).await?;
        rounds += 1;
        at = next;
        for key in batch {
            if let Value::BulkString(bytes) = &key
                && seen.insert(bytes.clone())
            {
                found.push(bulk(bytes));
            }
        }
        if at == 0 || found.len() >= PAGE || started.elapsed() > KEYS_BUDGET {
            break;
        }
    }
    let mut executed = format!(
        "SCAN {first} MATCH {} COUNT {KEYS_COUNT}",
        arg_text(pattern)
    );
    if rounds > 1 {
        executed.push_str(" …");
    }
    Ok(CliOutput {
        executed: Some(executed),
        more: (at != 0).then(|| at.to_string()),
        join: Join::Union,
        ..output(Reply::Array { v: found })
    })
}

/// The inclusive window `[first, last]` of ranks a range covers in a collection of `len`
/// elements (negative ranks count from the end), empty when `first > last`.
fn bounds(start: i64, stop: i64, len: i64) -> (i64, i64) {
    let rank = |i: i64| if i < 0 { len.saturating_add(i) } else { i };
    (rank(start).max(0), rank(stop).min(len - 1))
}

/// `LRANGE` / `ZRANGE` as windows of 100 ranks. The cursor is the next rank. The length is asked
/// on every page, so a collection that changes in between shifts the windows, as any paging by
/// rank does.
async fn range(
    m: &mut ConnectionManager,
    db: u32,
    tokens: &[Vec<u8>],
    (command, len): (&'static str, &'static str),
    (start, stop): (i64, i64),
    cursor: Option<&str>,
) -> Result<CliOutput> {
    let key = tokens[1].as_slice();
    let total: i64 = ask(m, db, cmd(len, &[key])).await?;
    let (first, last) = bounds(start, stop, total);
    let from = parse_cursor(cursor, first)?.max(first);
    if from > last {
        return Ok(CliOutput {
            join: Join::Append,
            ..output(Reply::Array { v: Vec::new() })
        });
    }
    let to = last.min(from.saturating_add(PAGE as i64 - 1));
    let (from_text, to_text) = (from.to_string(), to.to_string());
    let mut sent: Vec<Vec<u8>> = vec![
        command.into(),
        key.to_vec(),
        from_text.into(),
        to_text.into(),
    ];
    sent.extend(tokens[4..].iter().cloned());
    let mut command = Cmd::new();
    for token in &sent {
        command.arg(token.as_slice());
    }
    let value: Value = ask(m, db, command).await?;
    let mut truncated = false;
    Ok(CliOutput {
        executed: Some(line_text(&sent)),
        more: (to < last).then(|| (to + 1).to_string()),
        join: Join::Append,
        ..output(reply(value, true, &mut truncated))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::redis::VALUE_CAP;

    fn tokens(line: &str) -> Vec<Vec<u8>> {
        tokenize(line).unwrap()
    }

    fn plan_of(line: &str) -> Plan {
        plan(&tokens(line))
    }

    fn range_of(command: &'static str, len: &'static str, start: i64, stop: i64) -> Plan {
        Plan::Range {
            command,
            len,
            start,
            stop,
        }
    }

    #[test]
    fn whole_collection_reads_become_pages() {
        assert_eq!(plan_of("hgetall user:1"), Plan::Members { hash: true });
        assert_eq!(plan_of("SMEMBERS s"), Plan::Members { hash: false });
        assert_eq!(plan_of("KEYS user:*"), Plan::Keys);
        // Extra arguments are the server's to reject.
        assert_eq!(plan_of("HGETALL a b"), Plan::Plain);
        assert_eq!(plan_of("KEYS"), Plan::Plain);
    }

    #[test]
    fn ranges_page_only_when_they_can_exceed_a_page() {
        assert_eq!(plan_of("LRANGE l 0 -1"), range_of("LRANGE", "LLEN", 0, -1));
        assert_eq!(plan_of("LRANGE l 0 99"), Plan::Plain);
        assert_eq!(
            plan_of("LRANGE l 0 100"),
            range_of("LRANGE", "LLEN", 0, 100)
        );
        assert_eq!(plan_of("LRANGE l 50 149"), Plan::Plain);
        assert_eq!(plan_of("LRANGE l 5 3"), Plan::Plain);
        // Both from the end: the count is known.
        assert_eq!(plan_of("LRANGE l -50 -1"), Plan::Plain);
        assert_eq!(
            plan_of("LRANGE l -500 -1"),
            range_of("LRANGE", "LLEN", -500, -1)
        );
        assert_eq!(
            plan_of("LRANGE l 10 -1"),
            range_of("LRANGE", "LLEN", 10, -1)
        );
        assert_eq!(plan_of("LRANGE l a b"), Plan::Plain);
        assert_eq!(
            plan_of("zrange z 0 -1 WITHSCORES"),
            range_of("ZRANGE", "ZCARD", 0, -1)
        );
        assert_eq!(
            plan_of("ZRANGE z 0 -1 REV withscores"),
            range_of("ZRANGE", "ZCARD", 0, -1)
        );
        assert_eq!(
            plan_of("ZREVRANGE z 0 -1 WITHSCORES"),
            range_of("ZREVRANGE", "ZCARD", 0, -1)
        );
        assert_eq!(plan_of("ZREVRANGE z 0 -1 REV"), Plan::Plain);
        // A range by score or lex has no rank to window by.
        assert_eq!(plan_of("ZRANGE z 0 -1 BYSCORE"), Plan::Plain);
        assert_eq!(plan_of("ZRANGE z (1 5 BYSCORE LIMIT 0 10"), Plan::Plain);
        assert_eq!(plan_of("ZRANGE z 0 50"), Plan::Plain);
    }

    #[test]
    fn scan_commands_keep_their_cursor_and_run_as_typed() {
        assert_eq!(plan_of("SCAN 0"), Plan::Scan { at: 1 });
        assert_eq!(plan_of("scan 17 MATCH a* COUNT 5"), Plan::Scan { at: 1 });
        assert_eq!(plan_of("HSCAN h 0 COUNT 10"), Plan::Scan { at: 2 });
        assert_eq!(plan_of("SSCAN s 4"), Plan::Scan { at: 2 });
        assert_eq!(plan_of("ZSCAN z 0"), Plan::Scan { at: 2 });
        assert_eq!(plan_of("SCAN abc"), Plan::Plain);
        assert_eq!(plan_of("GET k"), Plan::Plain);
        assert_eq!(plan_of("SET a 1"), Plan::Plain);
    }

    #[test]
    fn windows_cover_the_range_in_pages_of_a_hundred() {
        assert_eq!(bounds(0, -1, 250), (0, 249));
        assert_eq!(bounds(10, 1000, 250), (10, 249));
        assert_eq!(bounds(-5, -1, 250), (245, 249));
        assert_eq!(bounds(-500, -1, 250), (0, 249));
        // Empty: the key is missing, or the range lies past the end.
        assert_eq!(bounds(0, -1, 0), (0, -1));
        assert_eq!(bounds(300, 400, 250), (300, 249));
        assert_eq!(bounds(5, -300, 250), (5, -50));
    }

    #[test]
    fn needs_windows_counts_ranks() {
        assert!(!needs_windows(0, 99));
        assert!(needs_windows(0, 100));
        assert!(!needs_windows(-100, -1));
        assert!(needs_windows(-101, -1));
        assert!(needs_windows(0, -1));
        assert!(needs_windows(3, -3));
        assert!(!needs_windows(i64::MAX, 0));
    }

    #[test]
    fn refuses_what_would_wreck_the_shared_connection() {
        for line in [
            "MONITOR",
            "subscribe news",
            "PSUBSCRIBE n*",
            "SSUBSCRIBE c",
            "UNSUBSCRIBE",
        ] {
            let e = refuse(&tokens(line)).unwrap_err().to_string();
            assert!(e.contains("own panel"), "{line}: {e}");
        }
        for line in [
            "MULTI",
            "exec",
            "WATCH k",
            "HELLO 2",
            "BLPOP q 0",
            "BZPOPMIN z 0",
            "CLIENT REPLY OFF",
            "XREAD BLOCK 0 STREAMS s $",
            "XREADGROUP GROUP g c COUNT 1 block 10 STREAMS s >",
            "AUTH wrong",
            "auth user pw",
            "SYNC",
            "psync ? -1",
        ] {
            let e = refuse(&tokens(line)).unwrap_err().to_string();
            assert!(e.contains("shares between tabs"), "{line}: {e}");
        }
        for line in [
            "GET k",
            "CLIENT LIST",
            "CLIENT SETNAME x",
            "XREAD COUNT 2 STREAMS s 0",
            "SELECT 3",
            "PUBLISH c m",
        ] {
            assert!(refuse(&tokens(line)).is_ok(), "{line}");
        }
    }

    #[test]
    fn quotes_text_like_redis_cli() {
        assert_eq!(repr_body(b"plain"), "plain");
        assert_eq!(repr_body(b"a\"b\\c"), "a\\\"b\\\\c");
        assert_eq!(
            repr_body(b"l1\nl2\r\t\x07\x08\x01\x7f"),
            "l1\\nl2\\r\\t\\a\\b\\x01\\x7f"
        );
        // UTF-8 stays readable; stray bytes are escaped.
        assert_eq!(repr_body("김민준".as_bytes()), "김민준");
        assert_eq!(repr_body(&[b'a', 0xff, 0xfe, b'b']), "a\\xff\\xfeb");
    }

    #[test]
    fn executed_forms_read_back_through_the_tokenizer() {
        for arg in [
            "user:1",
            "with space",
            "quote\"s",
            "single'q",
            "back\\slash",
            "line\nbreak",
            "tab\there",
            "한글 키",
            "",
        ] {
            let text = arg_text(arg.as_bytes());
            let back = tokenize(&text).unwrap();
            assert_eq!(back, vec![arg.as_bytes().to_vec()], "{arg:?} -> {text}");
        }
        let raw = vec![b'k', 0xff, 0x00];
        assert_eq!(tokenize(&arg_text(&raw)).unwrap(), vec![raw]);
        assert_eq!(arg_text(b"user:1"), "user:1");
        assert_eq!(
            line_text(&tokens("LRANGE \"my list\" 0 99")),
            "LRANGE \"my list\" 0 99"
        );
    }

    #[test]
    fn replies_keep_their_resp_type() {
        let mut cut = false;
        let mut r = |v| reply(v, true, &mut cut);
        assert_eq!(r(Value::Nil), Reply::Nil);
        assert_eq!(r(Value::Int(-3)), Reply::Int { v: "-3".into() });
        assert_eq!(r(Value::Okay), Reply::Status { v: "OK".into() });
        assert_eq!(r(Value::Double(1.5)), Reply::Double { v: "1.5".into() });
        assert_eq!(
            r(Value::BulkString(b"hi".to_vec())),
            Reply::Bulk {
                v: "hi".into(),
                bin: false,
                cut: None
            }
        );
        assert_eq!(
            r(Value::BulkString(vec![0xff])),
            Reply::Bulk {
                v: "\\xff".into(),
                bin: true,
                cut: None
            }
        );
        assert_eq!(
            r(Value::Map(vec![(Value::Int(1), Value::Boolean(true))])),
            Reply::Map {
                v: vec![(Reply::Int { v: "1".into() }, Reply::Bool { v: true })]
            }
        );
        assert_eq!(
            r(Value::Array(vec![Value::Set(vec![Value::Nil])])),
            Reply::Array {
                v: vec![Reply::Set {
                    v: vec![Reply::Nil]
                }]
            }
        );
    }

    #[test]
    fn long_replies_are_cut_and_say_so() {
        let mut truncated = false;
        let items = (0..ROW_LIMIT as i64 + 5).map(Value::Int).collect();
        match reply(Value::Array(items), true, &mut truncated) {
            Reply::Array { v } => assert_eq!(v.len(), ROW_LIMIT),
            other => panic!("{other:?}"),
        }
        assert!(truncated);
        // Nested lists are not the page's elements: left whole.
        let mut truncated = false;
        let inner = Value::Array((0..ROW_LIMIT as i64 + 5).map(Value::Int).collect());
        match reply(Value::Array(vec![inner]), true, &mut truncated) {
            Reply::Array { v } => match &v[0] {
                Reply::Array { v } => assert_eq!(v.len(), ROW_LIMIT + 5),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        assert!(!truncated);
        // A huge string is cut on a character boundary and says how long it was.
        let text = "가".repeat(VALUE_CAP);
        match bulk(text.as_bytes()) {
            Reply::Bulk { v, bin, cut } => {
                assert!(!bin);
                assert!(v.len() <= VALUE_CAP && v.chars().all(|c| c == '가'));
                assert_eq!(cut, Some(text.len()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn serializes_for_the_frontend() {
        let json = serde_json::to_value(Reply::Array {
            v: vec![
                Reply::Nil,
                Reply::Bulk {
                    v: "a".into(),
                    bin: false,
                    cut: None,
                },
                Reply::Map {
                    v: vec![(
                        Reply::Int { v: "1".into() },
                        Reply::Status { v: "OK".into() },
                    )],
                },
            ],
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"t": "array", "v": [
                {"t": "nil"},
                {"t": "bulk", "v": "a", "bin": false},
                {"t": "map", "v": [[{"t": "int", "v": "1"}, {"t": "status", "v": "OK"}]]},
            ]})
        );
    }

    fn restricted(line: &str) -> Result<Bound> {
        restrict(&tokens(line))
    }

    fn sent(line: &str) -> String {
        match restricted(line).unwrap() {
            Bound::Sent(sent) => line_text(&sent),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keys_is_refused_outside_the_cli_pages() {
        for line in ["KEYS *", "keys", "KEYS a b"] {
            assert!(
                matches!(restricted(line), Err(AppError::Invalid(m)) if m.contains("SCAN")),
                "{line}"
            );
        }
    }

    #[test]
    fn range_reads_without_pages_are_limited() {
        let more = ROW_LIMIT + 1;
        assert_eq!(
            sent("ZRANGEBYSCORE z -inf +inf"),
            format!("ZRANGEBYSCORE z -inf +inf LIMIT 0 {more}")
        );
        assert_eq!(
            sent("zrevrangebyscore z +inf -inf WITHSCORES"),
            format!("zrevrangebyscore z +inf -inf WITHSCORES LIMIT 0 {more}")
        );
        assert_eq!(
            sent("ZRANGE z - + BYLEX"),
            format!("ZRANGE z - + BYLEX LIMIT 0 {more}")
        );
        assert_eq!(
            sent("ZRANGE z 0 100 BYSCORE REV WITHSCORES"),
            format!("ZRANGE z 0 100 BYSCORE REV WITHSCORES LIMIT 0 {more}")
        );
        assert_eq!(sent("XRANGE s - +"), format!("XRANGE s - + COUNT {more}"));
        assert_eq!(
            sent("XREVRANGE s + - count 5000"),
            format!("XREVRANGE s + - count {more}")
        );
        // A limit the user chose that is a small page of its own stays.
        assert_eq!(
            restricted("ZRANGEBYSCORE z 0 9 LIMIT 5 10").unwrap(),
            Bound::None
        );
        assert_eq!(restricted("XRANGE s - + COUNT 10").unwrap(), Bound::None);
        // No count is the server's error; a limit past the cap, or "all", is cut down.
        assert_eq!(
            restricted("ZRANGEBYSCORE z 0 9 LIMIT 0").unwrap(),
            Bound::None
        );
        assert_eq!(
            sent("ZRANGEBYSCORE z 0 9 LIMIT 0 -1"),
            format!("ZRANGEBYSCORE z 0 9 LIMIT 0 {more}")
        );
        // A rank range within a page is left alone, and so is a command that is not a range read.
        assert_eq!(restricted("ZRANGE z 0 10").unwrap(), Bound::None);
        assert_eq!(restricted("GET XRANGE").unwrap(), Bound::None);
    }

    #[test]
    fn whole_collection_reads_are_sized_first() {
        let sized = |len, fold| Bound::Sized { len, fold };
        assert_eq!(restricted("HKEYS h").unwrap(), sized("HLEN", Fold::First));
        assert_eq!(restricted("hvals h").unwrap(), sized("HLEN", Fold::First));
        assert_eq!(restricted("SUNION a b").unwrap(), sized("SCARD", Fold::Sum));
        assert_eq!(restricted("SINTER a b").unwrap(), sized("SCARD", Fold::Min));
        assert_eq!(
            restricted("SDIFF a b").unwrap(),
            sized("SCARD", Fold::First)
        );
        // Wrong arity is the server's to reject.
        assert_eq!(restricted("HKEYS").unwrap(), Bound::None);
        assert_eq!(restricted("SUNION").unwrap(), Bound::None);
        // `execute` has no pages: whole reads and wide rank ranges are sized by their one key.
        assert_eq!(restricted("HGETALL h").unwrap(), sized("HLEN", Fold::First));
        assert_eq!(
            restricted("smembers s").unwrap(),
            sized("SCARD", Fold::First)
        );
        assert_eq!(
            restricted("LRANGE l 0 -1").unwrap(),
            sized("LLEN", Fold::First)
        );
        assert_eq!(
            restricted("ZRANGE z 0 -1 WITHSCORES").unwrap(),
            sized("ZCARD", Fold::First)
        );
        assert_eq!(
            restricted("ZREVRANGE z 0 100000").unwrap(),
            sized("ZCARD", Fold::First)
        );
        assert_eq!(restricted("ZREVRANGE z 0 500").unwrap(), Bound::None);
        assert_eq!(restricted("LRANGE l 0 99").unwrap(), Bound::None);
        assert_eq!(restricted("LRANGE l a b").unwrap(), Bound::None);
        assert_eq!(restricted("HGETALL a b").unwrap(), Bound::None);

        assert_eq!(Fold::Sum.apply(&[40_000, 70_000]), 110_000);
        assert_eq!(Fold::Min.apply(&[9, 3, 5]), 3);
        assert_eq!(Fold::First.apply(&[9, 3]), 9);
        assert_eq!(Fold::Sum.apply(&[i64::MAX, 1]), i64::MAX);
        assert!(check_size(WHOLE_READ_CAP).is_ok());
        assert!(matches!(
            check_size(WHOLE_READ_CAP + 1),
            Err(AppError::Invalid(m)) if m.contains("HSCAN")
        ));
    }
}
