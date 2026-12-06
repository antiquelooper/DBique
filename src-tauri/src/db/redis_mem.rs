//! Redis memory analysis: a sampled SCAN over one database that measures each key
//! (`TYPE`, `MEMORY USAGE`, element count) and sums the result by key type and by `:` prefix.
//! It runs as a background job the panel starts, polls and stops, so a big database never
//! blocks the UI, and it only issues SCAN-family and read-only commands.
//!
//! SCAN visits keys in hash-table order, which is unrelated to their names, so the first N keys
//! it returns are a fair sample of the database. Totals of a sample are exact for the sampled
//! keys only; `estimated_bytes` extrapolates them to `db_size`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use redis::Value;
use redis::aio::ConnectionManager;
use serde::Serialize;

use super::redis::{SCAN_COUNT, db_index, on_db, optional, query};
use super::redis_tools::parse_info;
use crate::error::{AppError, Result};

/// Largest sample a run may ask for.
pub const MAX_SAMPLE: u64 = 100_000;
/// Biggest keys listed.
pub const TOP_KEYS: usize = 50;
/// Prefix depths reported: 1 = `a:`, 2 = `a:b:`, 3 = `a:b:c:`.
pub const MAX_DEPTH: usize = 3;
/// Prefix rows kept per depth (the biggest ones); the rest only count towards the totals.
const PREFIX_LIMIT: usize = 500;
/// `MEMORY USAGE … SAMPLES` nested values looked at per key: the server default, written out.
const USAGE_SAMPLES: u32 = 5;
/// A scan stops after this long and reports what it has.
const SCAN_BUDGET: Duration = Duration::from_secs(300);
/// A job nobody polls for this long stops itself, so a closed webview cannot leave it running.
const IDLE: Duration = Duration::from_secs(15);
/// A finished job stays readable this long after it ended, then the next start drops it.
const STALE: Duration = Duration::from_secs(60);
const MAX_JOBS: usize = 4;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicked holder cannot leave these plain values inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// --- Aggregation (pure) ---

/// The prefix of `key` made of its first `depth` `:`-separated folders, with the trailing `:`;
/// a key with fewer folders keeps all of its own, and one without any has the prefix "".
/// `a:b:c` at depth 1 is `a:`, at 2 `a:b:`, at 3 `a:b:`.
pub fn prefix_of(key: &str, depth: usize) -> &str {
    let mut end = 0;
    for (n, (i, _)) in key.match_indices(':').enumerate() {
        if n >= depth {
            break;
        }
        end = i + 1;
    }
    &key[..end]
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemKey {
    /// Lossy UTF-8, like the tree's names.
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub bytes: u64,
    /// Entries (hash fields, list items, …) or string length; `None` for types without a count.
    pub elements: Option<u64>,
    /// Remaining time to live; `None` when the key does not expire.
    pub ttl_ms: Option<i64>,
    #[serde(skip)]
    raw: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub name: String,
    pub keys: u64,
    pub bytes: u64,
}

/// Biggest first; equal sizes by name so the order is stable.
fn by_size(a: &Group, b: &Group) -> std::cmp::Ordering {
    b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name))
}

#[derive(Default)]
struct Tally {
    keys: u64,
    bytes: u64,
}

impl Tally {
    fn add(&mut self, bytes: u64) {
        self.keys += 1;
        self.bytes += bytes;
    }
}

fn tally(map: &mut HashMap<String, Tally>, name: &str, bytes: u64) {
    // Looks up by &str first so only a new name allocates.
    match map.get_mut(name) {
        Some(t) => t.add(bytes),
        None => {
            let mut t = Tally::default();
            t.add(bytes);
            map.insert(name.to_owned(), t);
        }
    }
}

fn groups(map: HashMap<String, Tally>, limit: usize) -> (Vec<Group>, bool) {
    let mut rows: Vec<Group> = map
        .into_iter()
        .map(|(name, t)| Group {
            name,
            keys: t.keys,
            bytes: t.bytes,
        })
        .collect();
    rows.sort_by(by_size);
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    (rows, truncated)
}

#[derive(Default)]
pub struct Aggregator {
    top: Vec<MemKey>,
    types: HashMap<String, Tally>,
    prefixes: [HashMap<String, Tally>; MAX_DEPTH],
    pub sampled: u64,
    pub bytes: u64,
}

pub struct Summary {
    pub top: Vec<MemKey>,
    pub types: Vec<Group>,
    /// Index 0 is depth 1.
    pub prefixes: Vec<Vec<Group>>,
    /// Some depth had more prefixes than `PREFIX_LIMIT`.
    pub prefixes_truncated: bool,
}

fn key_order(a: &MemKey, b: &MemKey) -> std::cmp::Ordering {
    b.bytes.cmp(&a.bytes).then_with(|| a.key.cmp(&b.key))
}

impl Aggregator {
    pub fn add(&mut self, key: &[u8], kind: &str, bytes: u64, elements: Option<u64>) {
        let name = String::from_utf8_lossy(key);
        self.sampled += 1;
        self.bytes += bytes;
        tally(&mut self.types, kind, bytes);
        for (i, map) in self.prefixes.iter_mut().enumerate() {
            tally(map, prefix_of(&name, i + 1), bytes);
        }
        self.top.push(MemKey {
            key: name.into_owned(),
            kind: kind.to_owned(),
            bytes,
            elements,
            ttl_ms: None,
            raw: key.to_vec(),
        });
        // Trimming only now and then keeps the cost per key constant.
        if self.top.len() >= TOP_KEYS * 4 {
            self.top.sort_by(key_order);
            self.top.truncate(TOP_KEYS);
        }
    }

    pub fn finish(mut self) -> Summary {
        self.top.sort_by(key_order);
        self.top.truncate(TOP_KEYS);
        let mut truncated = false;
        let prefixes = self
            .prefixes
            .into_iter()
            .map(|map| {
                let (rows, cut) = groups(map, PREFIX_LIMIT);
                truncated |= cut;
                rows
            })
            .collect();
        Summary {
            top: self.top,
            types: groups(self.types, usize::MAX).0,
            prefixes,
            prefixes_truncated: truncated,
        }
    }
}

// --- Scan ---

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// Distinct keys taken into the sample so far.
    pub scanned: u64,
    /// `MEMORY USAGE` of those keys.
    pub bytes: u64,
    /// `DBSIZE` when the scan began.
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemReport {
    pub db_size: u64,
    /// Keys measured (keys that expired during the scan are not).
    pub sampled: u64,
    pub bytes: u64,
    /// The SCAN went through the whole database.
    pub complete: bool,
    /// The user stopped it (or nobody was reading); the figures cover what was scanned.
    pub cancelled: bool,
    /// `bytes` scaled to `db_size`; equals `bytes` for a complete scan.
    pub estimated_bytes: u64,
    /// `used_memory` of the whole server (all databases), from `INFO memory`.
    pub used_memory: Option<u64>,
    pub top: Vec<MemKey>,
    pub types: Vec<Group>,
    /// Index 0 is depth 1.
    pub prefixes: Vec<Vec<Group>>,
    pub prefixes_truncated: bool,
}

fn key_hash(key: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// The command that counts a key's entries, by `TYPE` name.
fn length_command(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "string" => "STRLEN",
        "hash" => "HLEN",
        "list" => "LLEN",
        "set" => "SCARD",
        "zset" => "ZCARD",
        "stream" => "XLEN",
        _ => return None,
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::SimpleString(s) => s.clone(),
        Value::BulkString(b) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

fn count(value: &Value) -> Option<u64> {
    match value {
        Value::Int(i) => u64::try_from(*i).ok(),
        _ => None,
    }
}

pub fn check_sample(max_keys: u64) -> Result<()> {
    if (1..=MAX_SAMPLE).contains(&max_keys) {
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "The sample size must be between 1 and {MAX_SAMPLE}"
        )))
    }
}

/// Scans `db` until `max_keys` distinct keys are measured, the database ends, the time budget
/// runs out, or `keep_going` (called after every batch) says no. Keys go through the server in
/// SCAN pages of 1000 with two pipelines each: `TYPE` + `MEMORY USAGE`, then the entry counts.
pub async fn scan_sample(
    manager: &ConnectionManager,
    db: &str,
    max_keys: u64,
    mut keep_going: impl FnMut(&Progress) -> bool,
) -> Result<MemReport> {
    check_sample(max_keys)?;
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let (db_size,): (u64,) = query(m, on_db(db).cmd("DBSIZE")).await?;
    let deadline = Instant::now() + SCAN_BUDGET;
    let mut agg = Aggregator::default();
    // SCAN may repeat a key; 8 bytes of hash per distinct key is enough to tell.
    let mut seen: HashSet<u64> = HashSet::new();
    let (mut cursor, mut finished, mut capped, mut cancelled) = (0u64, false, false, false);

    while !finished && Instant::now() < deadline {
        let ((next, batch),): ((u64, Vec<Vec<u8>>),) = query(
            m,
            on_db(db)
                .cmd("SCAN")
                .arg(cursor)
                .arg("COUNT")
                .arg(SCAN_COUNT),
        )
        .await?;
        cursor = next;
        finished = next == 0;

        let mut fresh: Vec<Vec<u8>> = Vec::with_capacity(batch.len());
        for key in batch {
            if seen.len() as u64 >= max_keys {
                capped = true;
                break;
            }
            if seen.insert(key_hash(&key)) {
                fresh.push(key);
            }
        }
        measure(m, db, fresh, &mut agg).await?;

        let progress = Progress {
            scanned: seen.len() as u64,
            bytes: agg.bytes,
            total: db_size,
        };
        if seen.len() as u64 >= max_keys {
            capped |= !finished;
            break;
        }
        if !keep_going(&progress) {
            cancelled = true;
            break;
        }
    }

    let (sampled, bytes) = (agg.sampled, agg.bytes);
    let mut summary = agg.finish();
    fill_ttls(m, db, &mut summary.top).await?;
    let complete = finished && !capped && !cancelled;
    let estimated_bytes = if complete || sampled == 0 {
        bytes
    } else {
        u64::try_from(u128::from(bytes) * u128::from(db_size.max(sampled)) / u128::from(sampled))
            .unwrap_or(u64::MAX)
    };
    Ok(MemReport {
        db_size,
        sampled,
        bytes,
        complete,
        cancelled,
        estimated_bytes,
        used_memory: used_memory(m).await,
        top: summary.top,
        types: summary.types,
        prefixes: summary.prefixes,
        prefixes_truncated: summary.prefixes_truncated,
    })
}

/// Adds the keys of one SCAN page to `agg`. A key that vanished meanwhile (`MEMORY USAGE` is
/// nil) is left out.
async fn measure(
    m: &mut ConnectionManager,
    db: u32,
    keys: Vec<Vec<u8>>,
    agg: &mut Aggregator,
) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let mut pipe = on_db(db);
    for key in &keys {
        pipe.cmd("TYPE").arg(key.as_slice());
        pipe.cmd("MEMORY")
            .arg("USAGE")
            .arg(key.as_slice())
            .arg("SAMPLES")
            .arg(USAGE_SAMPLES);
    }
    let replies: Vec<Value> = query(m, &pipe).await?;
    // (key, type, bytes) of the keys that still exist.
    let mut rows: Vec<(Vec<u8>, String, u64)> = Vec::with_capacity(keys.len());
    for (key, pair) in keys.into_iter().zip(replies.chunks(2)) {
        if let [kind, usage] = pair
            && let Some(bytes) = count(usage)
        {
            rows.push((key, text(kind), bytes));
        }
    }

    let mut pipe = on_db(db);
    let mut asked = Vec::new();
    for (i, (key, kind, _)) in rows.iter().enumerate() {
        if let Some(cmd) = length_command(kind) {
            pipe.cmd(cmd).arg(key.as_slice());
            asked.push(i);
        }
    }
    let mut elements = vec![None; rows.len()];
    if !asked.is_empty() {
        // A key that changed type since the first pipeline fails the whole one with WRONGTYPE;
        // that batch then goes without counts instead of failing the analysis.
        let lengths: Option<Vec<Value>> = optional(pipe.query_async(m).await)?;
        for (i, value) in asked.into_iter().zip(lengths.unwrap_or_default()) {
            elements[i] = count(&value);
        }
    }
    for ((key, kind, bytes), elements) in rows.into_iter().zip(elements) {
        agg.add(&key, &kind, bytes, elements);
    }
    Ok(())
}

async fn fill_ttls(m: &mut ConnectionManager, db: u32, top: &mut [MemKey]) -> Result<()> {
    if top.is_empty() {
        return Ok(());
    }
    let mut pipe = on_db(db);
    for k in top.iter() {
        pipe.cmd("PTTL").arg(k.raw.as_slice());
    }
    let ttls: Vec<i64> = query(m, &pipe).await?;
    for (k, ttl) in top.iter_mut().zip(ttls) {
        // -1: no expiry, -2: the key is gone since the scan.
        k.ttl_ms = (ttl >= 0).then_some(ttl);
    }
    Ok(())
}

/// `used_memory` of the server; `None` when `INFO` is refused.
async fn used_memory(m: &mut ConnectionManager) -> Option<u64> {
    let text: String = optional(redis::cmd("INFO").arg("memory").query_async(m).await).ok()??;
    parse_info(&text)
        .into_iter()
        .flat_map(|s| s.entries)
        .find(|(k, _)| k == "used_memory")
        .and_then(|(_, v)| v.parse().ok())
}

// --- Background jobs ---

struct State {
    progress: Progress,
    /// The report, or the message of the error that ended the scan.
    outcome: Option<std::result::Result<MemReport, String>>,
    finished: Option<Instant>,
}

struct Job {
    stop: AtomicBool,
    last_poll: Mutex<Instant>,
    state: Mutex<State>,
}

/// Every running or recently ended job by id. A global because the session cache belongs to the
/// app state, which jobs must not add to (like the live streams of `redis_tools`).
static JOBS: LazyLock<Mutex<HashMap<String, Arc<Job>>>> = LazyLock::new(Default::default);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemStart {
    pub job: String,
    pub total: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemPoll {
    #[serde(flatten)]
    pub progress: Progress,
    pub running: bool,
    pub error: Option<String>,
    pub report: Option<MemReport>,
}

fn register() -> Result<(String, Arc<Job>)> {
    let mut jobs = lock(&JOBS);
    jobs.retain(|_, j| lock(&j.state).finished.is_none_or(|t| t.elapsed() < STALE));
    if jobs
        .values()
        .filter(|j| lock(&j.state).finished.is_none())
        .count()
        >= MAX_JOBS
    {
        return Err(AppError::Invalid(
            "Too many memory analyses are running; stop one first".into(),
        ));
    }
    let job = Arc::new(Job {
        stop: AtomicBool::new(false),
        last_poll: Mutex::new(Instant::now()),
        state: Mutex::new(State {
            progress: Progress::default(),
            outcome: None,
            finished: None,
        }),
    });
    let id = uuid::Uuid::new_v4().to_string();
    jobs.insert(id.clone(), job.clone());
    Ok((id, job))
}

/// Starts a scan of `db` in the background; read it with `poll`, end it with `stop`.
pub async fn start(manager: &ConnectionManager, db: &str, max_keys: u64) -> Result<MemStart> {
    check_sample(max_keys)?;
    let db_number = db_index(Some(db))?;
    let (total,): (u64,) = query(&mut manager.clone(), on_db(db_number).cmd("DBSIZE")).await?;
    let (id, job) = register()?;
    let (manager, db) = (manager.clone(), db.to_owned());
    tokio::spawn(async move {
        let result = scan_sample(&manager, &db, max_keys, |p| {
            lock(&job.state).progress = p.clone();
            !job.stop.load(Ordering::Relaxed) && lock(&job.last_poll).elapsed() < IDLE
        })
        .await;
        let mut state = lock(&job.state);
        if let Ok(r) = &result {
            // The last page may not have reported (the sample cap ends the loop first).
            state.progress = Progress {
                scanned: r.sampled,
                bytes: r.bytes,
                total: r.db_size,
            };
        }
        state.outcome = Some(result.map_err(|e| e.to_string()));
        state.finished = Some(Instant::now());
    });
    Ok(MemStart { job: id, total })
}

/// Progress of a job, with the report once it ended. Reading is what keeps it alive.
pub fn poll(job: &str) -> Result<MemPoll> {
    let job = lock(&JOBS)
        .get(job)
        .cloned()
        .ok_or_else(|| AppError::NotFound("This memory analysis is gone; start it again".into()))?;
    *lock(&job.last_poll) = Instant::now();
    let state = lock(&job.state);
    let (error, report) = match &state.outcome {
        Some(Ok(r)) => (None, Some(r.clone())),
        Some(Err(e)) => (Some(e.clone()), None),
        None => (None, None),
    };
    Ok(MemPoll {
        progress: state.progress.clone(),
        running: state.outcome.is_none(),
        error,
        report,
    })
}

/// Asks the scan to end after its current page; `poll` then returns what it found so far. An
/// unknown id is fine: the job may have been cleaned up already.
pub fn stop(job: &str) {
    if let Some(job) = lock(&JOBS).get(job) {
        job.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_by_depth() {
        let key = "a:b:c:d";
        assert_eq!(prefix_of(key, 1), "a:");
        assert_eq!(prefix_of(key, 2), "a:b:");
        assert_eq!(prefix_of(key, 3), "a:b:c:");
        // Folders only: the last segment is the key's own name.
        assert_eq!(prefix_of("a:b:c", 3), "a:b:");
        assert_eq!(prefix_of("a:b", 3), "a:");
        assert_eq!(prefix_of("plain", 1), "");
        assert_eq!(prefix_of("", 2), "");
        assert_eq!(prefix_of(":x", 1), ":");
        assert_eq!(prefix_of("a::b", 2), "a::");
        // Multi-byte names are cut on a character boundary.
        assert_eq!(prefix_of("세션:사용자:1", 1), "세션:");
    }

    fn sample() -> Aggregator {
        let mut agg = Aggregator::default();
        agg.add(b"user:1:profile", "hash", 300, Some(4));
        agg.add(b"user:2:profile", "hash", 500, Some(6));
        agg.add(b"user:1:sessions", "list", 100, Some(2));
        agg.add(b"cache:page", "string", 1000, Some(900));
        agg.add(b"counter", "string", 50, Some(2));
        agg
    }

    #[test]
    fn sums_by_prefix_and_type() {
        let s = sample().finish();
        let row = |name: &str, keys, bytes| Group {
            name: name.into(),
            keys,
            bytes,
        };
        // Biggest first; keys without a folder are the "" group.
        assert_eq!(
            s.prefixes[0],
            [row("cache:", 1, 1000), row("user:", 3, 900), row("", 1, 50)]
        );
        assert_eq!(
            s.prefixes[1],
            [
                row("cache:", 1, 1000),
                row("user:2:", 1, 500),
                row("user:1:", 2, 400),
                row("", 1, 50),
            ]
        );
        // Depth 3 has no deeper folders here, so it equals depth 2.
        assert_eq!(s.prefixes[2], s.prefixes[1]);
        assert_eq!(
            s.types,
            [
                row("string", 2, 1050),
                row("hash", 2, 800),
                row("list", 1, 100)
            ]
        );
    }

    #[test]
    fn totals_agree_at_every_depth() {
        let s = sample().finish();
        for depth in &s.prefixes {
            assert_eq!(depth.iter().map(|g| g.keys).sum::<u64>(), 5);
            assert_eq!(depth.iter().map(|g| g.bytes).sum::<u64>(), 1950);
        }
    }

    #[test]
    fn keeps_the_biggest_keys_in_order() {
        let mut agg = Aggregator::default();
        // More than the trimming threshold, so a trim happens along the way.
        for i in 0..(TOP_KEYS as u64 * 10) {
            agg.add(format!("k:{i:04}").as_bytes(), "string", i % 97, None);
        }
        let s = agg.finish();
        assert_eq!(s.top.len(), TOP_KEYS);
        assert!(s.top.windows(2).all(|w| w[0].bytes >= w[1].bytes));
        assert_eq!(s.top[0].bytes, 96);
        // Equal sizes list by name.
        assert!(s.top[0].key < s.top[1].key);
    }

    #[test]
    fn limits_prefix_rows() {
        let mut agg = Aggregator::default();
        for i in 0..(PREFIX_LIMIT + 10) {
            agg.add(format!("p{i}:x").as_bytes(), "string", 1, None);
        }
        let s = agg.finish();
        assert_eq!(s.prefixes[0].len(), PREFIX_LIMIT);
        assert!(s.prefixes_truncated);
        assert_eq!(s.types[0].keys, PREFIX_LIMIT as u64 + 10);
    }

    #[test]
    fn rejects_bad_sample_sizes() {
        assert!(check_sample(0).is_err());
        assert!(check_sample(MAX_SAMPLE + 1).is_err());
        assert!(check_sample(MAX_SAMPLE).is_ok());
    }
}
