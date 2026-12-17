//! Redis tools behind the context menus: server panels, bulk work on key prefixes and key
//! copies. Live streams (SUBSCRIBE, MONITOR) live in `streams`, JSON-lines export and import in
//! `transfer`. Keys travel as bytes here; the tree only knows their lossy UTF-8 names.

pub mod streams;
pub mod transfer;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use redis::Value;
use redis::aio::ConnectionManager;
use serde::Serialize;

use super::{SCAN_COUNT, db_index, key_hash, missing, on_db, optional, pairs, query};
use crate::error::{AppError, Result};

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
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
/// Bytes of each string an export reads for a whole SCAN page at once (`Reader::prime`): small
/// enough that a page of 1000 stays a few MiB, and most strings fit.
const STRING_HEAD: usize = 16 << 10;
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
    /// A string's first bytes, read together with its length: the first chunk.
    head: Option<Vec<u8>>,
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
            head: None,
            cursor: 0,
            last_id: None,
            done: false,
        })
    }

    /// Starts a string with the reply of `STRLEN`, `EXISTS` and a `GETRANGE` from 0, which an
    /// export asks for a whole page of keys in one round trip.
    fn prime(&mut self, len: usize, exists: bool, head: Vec<u8>) {
        if exists {
            self.len = Some(len);
            self.head = Some(head);
        } else {
            self.done = true;
        }
    }

    /// The next non-empty chunk, or `None` at the end (also for a key that does not exist).
    async fn next(&mut self, m: &mut ConnectionManager, db: u32) -> Result<Option<Chunk>> {
        if self.done {
            return Ok(None);
        }
        if self.kind == ValueKind::Str && self.len.is_none() {
            let key = self.key.as_slice();
            let (len, exists, head) = query(
                m,
                on_db(db)
                    .cmd("STRLEN")
                    .arg(key)
                    .cmd("EXISTS")
                    .arg(key)
                    .cmd("GETRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(STRING_CHUNK - 1),
            )
            .await?;
            self.prime(len, exists, head);
        }
        let key = self.key.as_slice();
        match self.kind {
            ValueKind::Str => {
                let Some(len) = self.len else {
                    return Ok(None);
                };
                let mut data: Vec<u8> = Vec::new();
                if len > 0 {
                    data = match self.head.take() {
                        Some(head) => head,
                        None => {
                            let end = (self.offset + STRING_CHUNK).min(len);
                            query::<(Vec<u8>,)>(
                                m,
                                on_db(db)
                                    .cmd("GETRANGE")
                                    .arg(key)
                                    .arg(self.offset)
                                    .arg(end - 1),
                            )
                            .await?
                            .0
                        }
                    };
                    data.truncate(utf8_safe_len(&data, self.offset + data.len() >= len));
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
        // A newer server writes a DUMP format an older one cannot read.
        Err(e) if e.to_string().contains("DUMP payload version") => Err(AppError::Invalid(
            "The target server cannot read this key: it is probably an older Redis version than the source. Nothing was copied".into(),
        )),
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
}
