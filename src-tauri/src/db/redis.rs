pub mod cli;
pub mod mem;
mod tls;
pub mod tools;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::str::FromStr;
use std::time::{Duration, Instant};

use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::{
    Cmd, ConnectionAddr, FromRedisValue, IntoConnectionInfo, Pipeline, ProtocolVersion,
    RedisConnectionInfo, RedisError, RedisResult, ServerError, TlsCertificates, Value,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use self::tls::Relay;
use super::{
    CONNECT_TIMEOUT, ObjectKind, ObjectNode, QueryResult, ROW_LIMIT, bytes_value, float_value,
    int_value, tls_ca_pem,
};
use crate::error::{AppError, Result};
use crate::store::Connection;

/// Long enough for slow commands; the driver default (500 ms) is meant for caches, not a console.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// Keys listed per database at most.
pub const KEY_LIMIT: usize = 5000;
/// The key tree, and a key's filtered page, stop scanning after this long, however few matches
/// they found.
pub const LIST_BUDGET: Duration = Duration::from_secs(10);
/// Keys the server examines per SCAN round trip.
pub(super) const SCAN_COUNT: usize = 1000;
/// The server default, assumed when `CONFIG GET databases` is refused.
const DEFAULT_DATABASES: u32 = 16;
/// String and JSON values are cut at this many bytes for display, and longer strings are not editable.
pub const VALUE_CAP: usize = 1 << 20;
/// JSON.GET has no byte range, so a document whose server memory is past this is not read at all.
const JSON_READ_CAP: usize = 64 << 20;

pub async fn connect(conn: &Connection, password: Option<&str>) -> Result<ConnectionManager> {
    // RESP3 so hashes come back as maps and can be shown as key/value rows.
    let (client, relay) = client(conn, password, ProtocolVersion::RESP3).await?;
    let mut config = ConnectionManagerConfig::new()
        .set_number_of_retries(1)
        .set_connection_timeout(Some(CONNECT_TIMEOUT))
        .set_response_timeout(Some(RESPONSE_TIMEOUT));
    if let Some(relay) = relay {
        // The manager reconnects through the relay, so the relay must live as long as the
        // manager, which is how long the manager keeps its push sender. Pushes stay ignored.
        config = config.set_push_sender(move |_: redis::PushInfo| {
            let _keep = &relay;
            Ok::<(), ()>(())
        });
    }
    let manager = ConnectionManager::new_with_config(client, config)
        .await
        .map_err(AppError::connection)?;
    ping(&manager).await?;
    Ok(manager)
}

pub(super) async fn ping(manager: &ConnectionManager) -> Result<()> {
    // The manager is a cheap handle onto one shared connection; commands need it mutable.
    redis::cmd("PING")
        .query_async::<Value>(&mut manager.clone())
        .await
        .map(drop)
        .map_err(AppError::connection)
}

/// A client for `conn`, and the relay its connections go through behind an SSH tunnel (see
/// `Relay`), which must stay alive while the client connects. Streaming tools (MONITOR,
/// SUBSCRIBE) open their own dedicated connections from it instead of sharing the session's
/// multiplexed one.
pub async fn client(
    conn: &Connection,
    password: Option<&str>,
    protocol: ProtocolVersion,
) -> Result<(redis::Client, Option<Relay>)> {
    let relay = Relay::start(conn).await?;
    let addr = match &relay {
        // The relay does the TLS; the driver talks plain Redis to it.
        Some(relay) => ConnectionAddr::Tcp("127.0.0.1".into(), relay.port),
        None if conn.tls => ConnectionAddr::TcpTls {
            host: conn.host.clone(),
            port: conn.port,
            insecure: conn.tls_skip_verify,
            tls_params: None,
        },
        None => ConnectionAddr::Tcp(conn.host.clone(), conn.port),
    };
    let mut settings = RedisConnectionInfo::default().set_protocol(protocol);
    if let Some(username) = &conn.username {
        settings = settings.set_username(username);
    }
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        settings = settings.set_password(password);
    }
    let info = addr
        .into_connection_info()
        .map_err(AppError::connection)?
        .set_redis_settings(settings);
    let ca = if relay.is_some() {
        None
    } else {
        tls_ca_pem(conn)?
    };
    let client = match ca {
        // Replaces the OS roots: only this CA is trusted.
        Some(ca) => redis::Client::build_with_tls(
            info,
            TlsCertificates {
                client_tls: None,
                root_cert: Some(ca),
            },
        ),
        None => redis::Client::open(info),
    }
    .map_err(AppError::connection)?;
    Ok((client, relay))
}

/// `[]` lists the databases with key counts; `[db]` lists that database's keys with their
/// types (see `list_keys`).
pub async fn list_objects(
    manager: &ConnectionManager,
    default_db: Option<&str>,
    path: &[String],
    filter: Option<&str>,
) -> Result<Vec<ObjectNode>> {
    let mut manager = manager.clone();
    match path {
        [] => list_databases(&mut manager, db_index(default_db)?).await,
        [db] => Ok(list_keys(&manager, db, filter, LIST_BUDGET).await?.keys),
        _ => Err(AppError::Invalid("Redis keys have no children".into())),
    }
}

/// Every configured database, any other that has keys, and the connection default.
async fn list_databases(
    manager: &mut ConnectionManager,
    default_db: u32,
) -> Result<Vec<ObjectNode>> {
    let config: Option<HashMap<String, String>> = optional(
        redis::cmd("CONFIG")
            .arg("GET")
            .arg("databases")
            .query_async(manager)
            .await,
    )?;
    let configured = config
        .and_then(|c| c.get("databases")?.parse::<u32>().ok())
        .unwrap_or(DEFAULT_DATABASES)
        .min(ROW_LIMIT as u32);
    let info: Option<String> = optional(
        redis::cmd("INFO")
            .arg("keyspace")
            .query_async(manager)
            .await,
    )?;
    let mut dbs: BTreeMap<u32, u64> = (0..configured).map(|i| (i, 0)).collect();
    dbs.entry(default_db).or_insert(0);
    if let Some(info) = &info {
        dbs.extend(keyspace_counts(info));
    }
    Ok(dbs
        .into_iter()
        .map(|(index, keys)| ObjectNode {
            name: format!("db{index}"),
            path: vec![index.to_string()],
            kind: ObjectKind::Database,
            leaf: false,
            meta: info.as_ref().map(|_| keys.to_string()),
        })
        .collect())
}

/// Why a key listing holds fewer keys than the database has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Truncation {
    /// More than `KEY_LIMIT` keys match.
    Limit,
    /// The time budget ran out before the scan reached the end.
    Time,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyList {
    pub keys: Vec<ObjectNode>,
    /// `None`: every key that matches is listed.
    pub truncated: Option<Truncation>,
    /// The cap `Truncation::Limit` refers to, so the UI need not keep its own copy.
    pub limit: usize,
}

/// The keys of database `db` that match `filter`, with their types, via SCAN (never KEYS): at
/// most `KEY_LIMIT`, and the scan stops after `budget`. Fails when nothing matched in that time.
pub async fn list_keys(
    manager: &ConnectionManager,
    db: &str,
    filter: Option<&str>,
    budget: Duration,
) -> Result<KeyList> {
    let db = db_index(Some(db))?;
    let manager = &mut manager.clone();
    let pattern = scan_pattern(filter);
    // SCAN may return a key more than once; the set drops repeats and keeps the order.
    let mut keys: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut cursor: u64 = 0;
    let deadline = Instant::now() + budget;
    loop {
        let ((next, batch),): ((u64, Vec<Vec<u8>>),) = on_db(db)
            .cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(SCAN_COUNT)
            .query_async(manager)
            .await
            .map_err(AppError::query)?;
        keys.extend(batch);
        cursor = next;
        if cursor == 0 || keys.len() > KEY_LIMIT {
            break;
        }
        // A sparse pattern in a huge keyspace can take very many rounds to find anything.
        if Instant::now() >= deadline {
            if keys.is_empty() {
                return Err(AppError::Query(format!(
                    "No key matched in the first {} s of scanning this database; the search was \
                     stopped",
                    budget.as_secs()
                )));
            }
            break;
        }
    }
    // The limit is crossed by one key, so it is certain; else a cursor not back at 0 means the
    // budget stopped the scan.
    let truncated = if keys.len() > KEY_LIMIT {
        Some(Truncation::Limit)
    } else if cursor != 0 {
        Some(Truncation::Time)
    } else {
        None
    };
    let keys: Vec<Vec<u8>> = keys.into_iter().take(KEY_LIMIT).collect();
    if keys.is_empty() {
        return Ok(KeyList {
            keys: Vec::new(),
            truncated,
            limit: KEY_LIMIT,
        });
    }
    let mut types = on_db(db);
    for key in &keys {
        types.cmd("TYPE").arg(key.as_slice());
    }
    let types: Vec<String> = types.query_async(manager).await.map_err(AppError::query)?;
    let db = db.to_string();
    let keys = keys
        .into_iter()
        .zip(types)
        .map(|(key, kind)| {
            let name = key_name(&key);
            ObjectNode {
                path: vec![db.clone(), name.clone()],
                name,
                kind: ObjectKind::Key,
                leaf: true,
                meta: Some(kind),
            }
        })
        .collect();
    Ok(KeyList {
        keys,
        truncated,
        limit: KEY_LIMIT,
    })
}

/// Tells repeated keys apart in 8 bytes each; used where SCAN may return one twice.
pub(super) fn key_hash(key: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// A key's name for display: the text when it is UTF-8, else `redis-cli`'s escaped form
/// (`\xac\xed…`), which keeps different binary keys apart and reads back in the CLI. The key
/// APIs take names as text, so a key shown this way is reached only from the CLI (`missing`).
fn key_name(key: &[u8]) -> String {
    match std::str::from_utf8(key) {
        Ok(name) => name.to_string(),
        Err(_) => cli::repr_body(key),
    }
}

/// A filter with glob characters is used as is; anything else matches as a substring.
fn scan_pattern(filter: Option<&str>) -> String {
    match filter {
        None => "*".into(),
        Some(f) if f.contains(['*', '?', '[']) => f.into(),
        // A backslash would escape the next glob character, so it is escaped itself.
        Some(f) => format!("*{}*", f.replace('\\', r"\\")),
    }
}

/// `(index, keys)` from `INFO keyspace` lines like `db0:keys=318,expires=2,avg_ttl=0`.
fn keyspace_counts(info: &str) -> impl Iterator<Item = (u32, u64)> + '_ {
    info.lines().filter_map(|line| {
        let (index, stats) = line.strip_prefix("db")?.split_once(':')?;
        let keys = stats.split(',').find_map(|s| s.strip_prefix("keys="))?;
        Some((index.parse().ok()?, keys.parse().ok()?))
    })
}

/// Keys `key_patterns` examines at most.
const KEY_SAMPLE_LIMIT: usize = 1000;

/// A key shape and how many sampled keys have it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyPattern {
    pub pattern: String,
    pub count: usize,
    /// `TYPE` of the sampled keys, sorted; several means the pattern mixes types.
    pub types: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySample {
    /// The database that was sampled.
    pub db: u32,
    /// Most common first.
    pub patterns: Vec<KeyPattern>,
    /// Keys examined.
    pub sampled: usize,
    /// Every key of the database was examined, so the counts are exact.
    pub complete: bool,
}

/// `(index, keys)` of every database that has keys, from `INFO keyspace`.
pub async fn keyspace(manager: &ConnectionManager) -> Result<Vec<(u32, u64)>> {
    let info: String = redis::cmd("INFO")
        .arg("keyspace")
        .query_async(&mut manager.clone())
        .await
        .map_err(AppError::query)?;
    Ok(keyspace_counts(&info).collect())
}

/// Groups up to `KEY_SAMPLE_LIMIT` keys (SCAN, never KEYS) by `key_pattern`. Key names and
/// values never leave this function, only the patterns and each pattern's `TYPE`s.
pub async fn key_patterns(manager: &ConnectionManager, db: Option<&str>) -> Result<KeySample> {
    let db = db_index(db)?;
    let mut manager = manager.clone();
    let mut keys: Vec<Vec<u8>> = Vec::new();
    let mut cursor: u64 = 0;
    loop {
        let ((next, batch),): ((u64, Vec<Vec<u8>>),) = on_db(db)
            .cmd("SCAN")
            .arg(cursor)
            .arg("COUNT")
            .arg(SCAN_COUNT)
            .query_async(&mut manager)
            .await
            .map_err(AppError::query)?;
        keys.extend(batch);
        cursor = next;
        if cursor == 0 || keys.len() >= KEY_SAMPLE_LIMIT {
            break;
        }
    }
    // SCAN may return a key more than once.
    keys.sort_unstable();
    keys.dedup();
    let complete = cursor == 0 && keys.len() <= KEY_SAMPLE_LIMIT;
    keys.truncate(KEY_SAMPLE_LIMIT);
    if keys.is_empty() {
        return Ok(KeySample {
            db,
            patterns: Vec::new(),
            sampled: 0,
            complete,
        });
    }
    let mut types = on_db(db);
    for key in &keys {
        types.cmd("TYPE").arg(key.as_slice());
    }
    let types: Vec<String> = types
        .query_async(&mut manager)
        .await
        .map_err(AppError::query)?;

    let patterns = group_patterns(
        keys.iter()
            .map(|k| String::from_utf8_lossy(k).into_owned())
            .zip(types),
    );
    Ok(KeySample {
        db,
        patterns,
        sampled: keys.len(),
        complete,
    })
}

/// A short word of letters, `_` and `-`: the only kind of segment a pattern can show.
fn is_word(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'-')
}

/// Where each word after a key's first segment has been seen, by position: the distinct
/// prefixes (the key up to the word) it followed.
type Prefixes<'a> = HashMap<(usize, &'a str), HashSet<&'a str>>;

fn prefixes<'a>(keys: impl IntoIterator<Item = &'a str>) -> Prefixes<'a> {
    let mut seen = Prefixes::new();
    for key in keys {
        let mut start = 0;
        for (i, segment) in key.split(':').enumerate() {
            if i > 0 && is_word(segment) {
                seen.entry((i, segment))
                    .or_default()
                    .insert(&key[..start - 1]);
            }
            start += segment.len() + 1;
        }
    }
    seen
}

/// A key's shape: its `:`-separated segments, each shown only when it is structure and `*`
/// otherwise, so ids, numbers, emails, hashes and names never reach the pattern.
/// - The first segment is the namespace: shown when it is a word.
/// - A later word is shown only when it followed at least two different prefixes (`user` in
///   `tenant:a:user:1` and `tenant:b:user:1`). One that followed a single prefix could be a
///   name or a tenant (`alice` in `user:alice:cart`).
/// - The last segment is always `*`: it is what tells one key from its siblings
///   (`app:version`, `session:abcdef`).
///
/// shortcut: a namespace that sits under one prefix only (`otp:user:1`) is hidden too, and a
/// first segment that is a name (`alice:cart`) shows once two keys share it; upgrade when
/// patterns need to keep more structure.
fn key_pattern<'a>(key: &'a str, seen: &Prefixes<'a>) -> String {
    let segments: Vec<&str> = key.split(':').collect();
    let last = segments.len() - 1;
    segments
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let structure = if i == 0 {
                is_word(s)
            } else {
                seen.get(&(i, *s))
                    .is_some_and(|prefixes| prefixes.len() > 1)
            };
            if i < last && structure { s } else { "*" }
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// Keys and their types grouped by `key_pattern`, most keys first. A pattern only one key has
/// would still name that key's prefix (`john:*` for `john:smith`), so it folds into the all-`*`
/// shape of the same length (`*:*`).
fn group_patterns(keys: impl IntoIterator<Item = (String, String)>) -> Vec<KeyPattern> {
    type Groups = BTreeMap<String, (usize, BTreeSet<String>)>;
    let keys: Vec<(String, String)> = keys.into_iter().collect();
    let seen = prefixes(keys.iter().map(|(key, _)| key.as_str()));
    let mut groups = Groups::new();
    for (key, kind) in &keys {
        let (count, kinds) = groups.entry(key_pattern(key, &seen)).or_default();
        *count += 1;
        kinds.insert(kind.clone());
    }
    let mut folded = Groups::new();
    for (pattern, (count, kinds)) in groups {
        let pattern = if count < 2 {
            pattern
                .split(':')
                .map(|_| "*")
                .collect::<Vec<_>>()
                .join(":")
        } else {
            pattern
        };
        let (total, all) = folded.entry(pattern).or_default();
        *total += count;
        all.extend(kinds);
    }
    let mut patterns: Vec<KeyPattern> = folded
        .into_iter()
        .map(|(pattern, (count, types))| KeyPattern {
            pattern,
            count,
            types: types.into_iter().collect(),
        })
        .collect();
    // Stable, so equal counts stay in pattern order.
    patterns.sort_by_key(|p| std::cmp::Reverse(p.count));
    patterns
}

/// Restricted ACL users may be refused CONFIG or INFO; that only costs the extras.
/// Transport failures still surface.
pub(super) fn optional<T>(result: RedisResult<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.is_io_error() || e.is_timeout() || e.is_connection_dropped() => {
            Err(AppError::query(e))
        }
        Err(_) => Ok(None),
    }
}

pub async fn execute(
    manager: &ConnectionManager,
    query: &str,
    db: Option<&str>,
) -> Result<QueryResult> {
    let db = db_index(db)?;
    let tokens = tokenize(query)?;
    if tokens.is_empty() {
        return Err(AppError::Invalid("Enter a Redis command".into()));
    }
    // Streaming and connection-state commands would break the connection every tab shares.
    cli::refuse(&tokens)?;
    let manager = &mut manager.clone();
    // `KEYS` and whole-collection reads are not sent as typed: the reply is held whole in memory.
    let bounded = cli::bounded(manager, db, &tokens).await?;
    let mut cmd = Cmd::new();
    for token in bounded.as_deref().unwrap_or(&tokens) {
        cmd.arg(token.as_slice());
    }
    let (reply,): (Value,) = on_db(db)
        .add_command(cmd)
        .query_async(manager)
        .await
        .map_err(AppError::query)?;
    Ok(to_result(reply))
}

/// Header of the key detail view.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    /// `TYPE`: string, hash, list, set, zset, stream, ReJSON-RL, …
    #[serde(rename = "type")]
    pub kind: String,
    /// `PTTL`: -1 when the key does not expire.
    pub ttl_ms: i64,
    /// Elements, or bytes for a string; `None` for JSON and module types.
    pub size: Option<u64>,
}

/// One row of a key's value.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyItem {
    /// Hash field, list index or stream entry id; `None` for (sorted) set members and whole values.
    pub key: Option<String>,
    /// Hash or list value, (sorted) set member, a stream entry's fields as a JSON object,
    /// or a whole string/JSON value.
    pub value: String,
    /// Sorted sets only, as Redis prints it.
    pub score: Option<String>,
    /// `key` or `value` is not valid UTF-8 and was decoded lossily, so it cannot be edited.
    pub binary: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyPage {
    pub items: Vec<KeyItem>,
    /// Pass back for the next page: a SCAN cursor, a list/sorted-set offset or the last stream id.
    pub cursor: String,
    pub done: bool,
    /// Strings and JSON only: the value was cut at `VALUE_CAP` bytes.
    pub truncated: bool,
}

/// One change to a key. Values travel as command arguments, never spliced into command text.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum KeyEdit {
    /// Adds a field (refused if it exists); with `old_field`, replaces that field's value and name.
    HashSet {
        field: String,
        value: String,
        old_field: Option<String>,
    },
    HashDel {
        field: String,
    },
    ListPush {
        value: String,
        head: bool,
    },
    /// `old` is the element shown at `index`; a mismatch means the list changed meanwhile.
    ListSet {
        index: i64,
        old: String,
        value: String,
    },
    ListRem {
        index: i64,
        value: String,
    },
    /// Adds a member (refused if it exists); with `old_member`, replaces that member.
    SetAdd {
        member: String,
        old_member: Option<String>,
    },
    SetRem {
        member: String,
    },
    /// Like `SetAdd`; keeping `old_member` only changes its score.
    ZsetAdd {
        member: String,
        score: String,
        old_member: Option<String>,
    },
    ZsetRem {
        member: String,
    },
    /// `id` defaults to `*` (assigned by the server).
    StreamAdd {
        id: Option<String>,
        fields: Vec<(String, String)>,
    },
    StreamDel {
        id: String,
    },
    /// Keeps the TTL.
    StringSet {
        value: String,
    },
    JsonSet {
        value: String,
    },
    Expire {
        ttl_ms: i64,
    },
    Persist,
    Delete,
}

pub async fn key_info(manager: &ConnectionManager, db: &str, key: &str) -> Result<KeyInfo> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let (kind, ttl_ms): (String, i64) =
        query(m, on_db(db).cmd("TYPE").arg(key).cmd("PTTL").arg(key)).await?;
    let size_command = match kind.as_str() {
        "none" => return Err(missing(key)),
        "string" => "STRLEN",
        "hash" => "HLEN",
        "list" => "LLEN",
        "set" => "SCARD",
        "zset" => "ZCARD",
        "stream" => "XLEN",
        _ => {
            return Ok(KeyInfo {
                kind,
                ttl_ms,
                size: None,
            });
        }
    };
    let (size,): (u64,) = query(m, on_db(db).cmd(size_command).arg(key)).await?;
    Ok(KeyInfo {
        kind,
        ttl_ms,
        size: Some(size),
    })
}

/// About `count` elements from `cursor` ("0" starts over). Hashes, sets and filtered sorted sets
/// use the SCAN family with `filter` as MATCH (see `scan_pattern`); lists, sorted sets (in score
/// order) and streams use ranges. Strings and JSON come whole, cut at `VALUE_CAP`.
pub async fn key_page(
    manager: &ConnectionManager,
    db: &str,
    key: &str,
    cursor: &str,
    count: usize,
    filter: Option<&str>,
) -> Result<KeyPage> {
    let db = db_index(Some(db))?;
    let count = count.clamp(1, ROW_LIMIT);
    let pattern = filter
        .filter(|f| !f.is_empty())
        .map(|f| scan_pattern(Some(f)));
    let pattern = pattern.as_deref();
    let m = &mut manager.clone();
    let (kind,): (String,) = query(m, on_db(db).cmd("TYPE").arg(key)).await?;
    match kind.as_str() {
        "none" => Err(missing(key)),
        "hash" => {
            let (values, next) = scan(m, db, "HSCAN", key, cursor, count, pattern).await?;
            let items = pairs(values)
                .into_iter()
                .map(|(f, v)| item(Some(f), v, None));
            Ok(scanned(items.collect(), next))
        }
        "set" => {
            let (values, next) = scan(m, db, "SSCAN", key, cursor, count, pattern).await?;
            let items = values.into_iter().map(|v| item(None, v, None));
            Ok(scanned(items.collect(), next))
        }
        "zset" if pattern.is_some() => {
            let (values, next) = scan(m, db, "ZSCAN", key, cursor, count, pattern).await?;
            let items = pairs(values)
                .into_iter()
                .map(|(v, s)| item(None, v, Some(s)));
            Ok(scanned(items.collect(), next))
        }
        "zset" => {
            let start: usize = parse_cursor(cursor)?;
            let (values,): (Vec<Value>,) = query(
                m,
                on_db(db)
                    .cmd("ZRANGE")
                    .arg(key)
                    .arg(start)
                    .arg(start + count - 1)
                    .arg("WITHSCORES"),
            )
            .await?;
            let items = pairs(values)
                .into_iter()
                .map(|(v, s)| item(None, v, Some(s)));
            Ok(ranged(items.collect(), start, count))
        }
        "list" => {
            let start: usize = parse_cursor(cursor)?;
            let (values,): (Vec<Value>,) = query(
                m,
                on_db(db)
                    .cmd("LRANGE")
                    .arg(key)
                    .arg(start)
                    .arg(start + count - 1),
            )
            .await?;
            let items = values.into_iter().zip(start..).map(|(v, index)| KeyItem {
                key: Some(index.to_string()),
                ..item(None, v, None)
            });
            Ok(ranged(items.collect(), start, count))
        }
        "stream" => {
            // "(" makes the start exclusive (Redis 6.2+), so the cursor is the last id seen.
            let start = if cursor == "0" {
                "-".to_string()
            } else {
                format!("({cursor}")
            };
            let (entries,): (Vec<Value>,) = query(
                m,
                on_db(db)
                    .cmd("XRANGE")
                    .arg(key)
                    .arg(start)
                    .arg("+")
                    .arg("COUNT")
                    .arg(count),
            )
            .await?;
            let items: Vec<KeyItem> = entries.into_iter().map(stream_entry).collect();
            Ok(KeyPage {
                cursor: items.last().and_then(|i| i.key.clone()).unwrap_or_default(),
                done: items.len() < count,
                items,
                truncated: false,
            })
        }
        "string" => {
            let (len, bytes): (usize, Vec<u8>) = query(
                m,
                on_db(db)
                    .cmd("STRLEN")
                    .arg(key)
                    .cmd("GETRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(VALUE_CAP - 1),
            )
            .await?;
            Ok(whole(bytes, len > VALUE_CAP))
        }
        "ReJSON-RL" => {
            let (size,): (usize,) =
                query(m, on_db(db).cmd("JSON.DEBUG").arg("MEMORY").arg(key)).await?;
            if size > JSON_READ_CAP {
                return Err(AppError::Invalid(format!(
                    "This JSON document takes {} MB on the server, too large to show here; \
                     read a part of it with JSON.GET <key> <path> in the query tab",
                    size >> 20
                )));
            }
            let (mut bytes,): (Vec<u8>,) = query(m, on_db(db).cmd("JSON.GET").arg(key)).await?;
            let cut = bytes.len() > VALUE_CAP;
            bytes.truncate(VALUE_CAP);
            Ok(whole(bytes, cut))
        }
        other => Err(AppError::Invalid(format!(
            "{other} keys cannot be shown here; use a command in the query tab"
        ))),
    }
}

pub async fn edit_key(
    manager: &ConnectionManager,
    db: &str,
    key: &str,
    edit: KeyEdit,
) -> Result<()> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    match edit {
        KeyEdit::HashSet {
            field,
            value,
            old_field: None,
        } => add(m, db, &["HSETNX", key, &field, &value]).await,
        KeyEdit::HashSet {
            field,
            value,
            old_field: Some(old),
        } => {
            let (current, taken): (Option<Vec<u8>>, bool) = query(
                m,
                on_db(db)
                    .cmd("HGET")
                    .arg(key)
                    .arg(&old)
                    .cmd("HEXISTS")
                    .arg(key)
                    .arg(&field),
            )
            .await?;
            editable(current, &old)?;
            let mut pipe = on_db(db);
            pipe.atomic()
                .cmd("HSET")
                .arg(key)
                .arg(&field)
                .arg(&value)
                .ignore();
            if field != old {
                if taken {
                    return Err(exists(&field));
                }
                pipe.cmd("HDEL").arg(key).arg(&old).ignore();
            }
            query(m, &pipe).await
        }
        KeyEdit::HashDel { field } => removed(
            query(m, on_db(db).cmd("HDEL").arg(key).arg(&field)).await?,
            &field,
        ),
        KeyEdit::ListPush { value, head } => {
            add(m, db, &[if head { "LPUSH" } else { "RPUSH" }, key, &value]).await
        }
        KeyEdit::ListSet { index, old, value } => {
            same_element(m, db, key, index, &old).await?;
            query(
                m,
                on_db(db)
                    .cmd("LSET")
                    .arg(key)
                    .arg(index)
                    .arg(value)
                    .ignore(),
            )
            .await
        }
        KeyEdit::ListRem { index, value } => {
            same_element(m, db, key, index, &value).await?;
            // LREM removes by value; a unique marker pins it to this index despite duplicates.
            let marker = format!("dbique:removed:{}", uuid::Uuid::new_v4());
            query(
                m,
                on_db(db)
                    .atomic()
                    .cmd("LSET")
                    .arg(key)
                    .arg(index)
                    .arg(&marker)
                    .ignore()
                    .cmd("LREM")
                    .arg(key)
                    .arg(1)
                    .arg(&marker)
                    .ignore(),
            )
            .await
        }
        KeyEdit::SetAdd {
            member,
            old_member: None,
        } => add(m, db, &["SADD", key, &member]).await,
        KeyEdit::SetAdd {
            member,
            old_member: Some(old),
        } => {
            let (present, taken): (bool, bool) = query(
                m,
                on_db(db)
                    .cmd("SISMEMBER")
                    .arg(key)
                    .arg(&old)
                    .cmd("SISMEMBER")
                    .arg(key)
                    .arg(&member),
            )
            .await?;
            if !present {
                return Err(gone(&old));
            }
            if member == old {
                return Ok(());
            }
            if taken {
                return Err(exists(&member));
            }
            query(
                m,
                on_db(db)
                    .atomic()
                    .cmd("SREM")
                    .arg(key)
                    .arg(&old)
                    .ignore()
                    .cmd("SADD")
                    .arg(key)
                    .arg(&member)
                    .ignore(),
            )
            .await
        }
        KeyEdit::SetRem { member } => removed(
            query(m, on_db(db).cmd("SREM").arg(key).arg(&member)).await?,
            &member,
        ),
        KeyEdit::ZsetAdd {
            member,
            score,
            old_member: None,
        } => {
            check_score(&score)?;
            add(m, db, &["ZADD", key, "NX", &score, &member]).await
        }
        KeyEdit::ZsetAdd {
            member,
            score,
            old_member: Some(old),
        } => {
            // A bad score fails ZADD only at EXEC, after ZREM already dropped the old member.
            check_score(&score)?;
            if member == old {
                let (present,): (Option<Value>,) =
                    query(m, on_db(db).cmd("ZSCORE").arg(key).arg(&old)).await?;
                if present.is_none() {
                    return Err(gone(&old));
                }
                let mut pipe = on_db(db);
                pipe.cmd("ZADD").arg(key).arg("XX").arg(&score).arg(&member);
                return query(m, pipe.ignore()).await;
            }
            // One script, so a member another client adds meanwhile is neither overwritten nor
            // left with the old one already removed (the shared connection cannot WATCH).
            let (status,): (i64,) = query(
                m,
                on_db(db)
                    .cmd("EVAL")
                    .arg(RENAME_MEMBER)
                    .arg(1)
                    .arg(key)
                    .arg(&old)
                    .arg(&member)
                    .arg(&score),
            )
            .await?;
            match status {
                1 => Err(gone(&old)),
                2 => Err(exists(&member)),
                _ => Ok(()),
            }
        }
        KeyEdit::ZsetRem { member } => removed(
            query(m, on_db(db).cmd("ZREM").arg(key).arg(&member)).await?,
            &member,
        ),
        KeyEdit::StreamAdd { id, fields } => add(m, db, &xadd_args(key, &id, &fields)?).await,
        KeyEdit::StreamDel { id } => removed(
            query(m, on_db(db).cmd("XDEL").arg(key).arg(&id)).await?,
            &id,
        ),
        KeyEdit::StringSet { value } => {
            let (len, current): (usize, Vec<u8>) = query(
                m,
                on_db(db)
                    .cmd("STRLEN")
                    .arg(key)
                    .cmd("GETRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(VALUE_CAP - 1),
            )
            .await?;
            if len > VALUE_CAP {
                return Err(AppError::Invalid(
                    "Strings over 1 MiB cannot be edited here".into(),
                ));
            }
            if std::str::from_utf8(&current).is_err() {
                return Err(binary());
            }
            let (reply,): (Value,) = query(
                m,
                on_db(db)
                    .cmd("SET")
                    .arg(key)
                    .arg(value)
                    .arg("XX")
                    .arg("KEEPTTL"),
            )
            .await?;
            existed(reply, key)
        }
        KeyEdit::JsonSet { value } => {
            json_text(&value)?;
            let (reply,): (Value,) = query(
                m,
                on_db(db)
                    .cmd("JSON.SET")
                    .arg(key)
                    .arg("$")
                    .arg(value)
                    .arg("XX"),
            )
            .await?;
            existed(reply, key)
        }
        KeyEdit::Expire { ttl_ms } => {
            // A zero or negative TTL would delete the key.
            if ttl_ms <= 0 {
                return Err(AppError::Invalid(
                    "TTL must be positive; remove it to keep the key forever".into(),
                ));
            }
            let (set,): (bool,) = query(m, on_db(db).cmd("PEXPIRE").arg(key).arg(ttl_ms)).await?;
            if set { Ok(()) } else { Err(missing(key)) }
        }
        KeyEdit::Persist => {
            let (exists, _): (bool, Value) =
                query(m, on_db(db).cmd("EXISTS").arg(key).cmd("PERSIST").arg(key)).await?;
            if exists { Ok(()) } else { Err(missing(key)) }
        }
        KeyEdit::Delete => {
            let (count,): (u64,) = query(m, on_db(db).cmd("UNLINK").arg(key)).await?;
            if count == 0 {
                Err(missing(key))
            } else {
                Ok(())
            }
        }
    }
}

/// A TTL above this is refused: the server rejects huge expiries only after the value was
/// queued, and a refusal must leave nothing behind.
const MAX_TTL_MS: i64 = 100 * 366 * 24 * 3600 * 1000;

/// Creates `key` from `items` and an optional TTL in one `MULTI`. The items are adding edits
/// of one kind (rows of a hash, list, set or sorted set, written by a single command) or one
/// whole string/JSON/stream-entry value. Refuses names that exist.
pub async fn create_key_items(
    manager: &ConnectionManager,
    db: &str,
    key: &str,
    items: &[KeyEdit],
    ttl_ms: Option<i64>,
) -> Result<()> {
    let db = db_index(Some(db))?;
    if ttl_ms.is_some_and(|ms| !(1..=MAX_TTL_MS).contains(&ms)) {
        return Err(AppError::Invalid(
            "TTL must be positive, and at most 100 years".into(),
        ));
    }
    let args = new_key_args(key, items)?;
    let m = &mut manager.clone();
    let (taken,): (bool,) = query(m, on_db(db).cmd("EXISTS").arg(key)).await?;
    if taken {
        return Err(AppError::Invalid(format!(
            "A key named {key:?} already exists"
        )));
    }
    // shortcut: EXISTS and the write are two round trips (WATCH is unsafe on the shared
    // connection), so a key another client creates in between is written into; fine for a GUI.
    let mut pipe = on_db(db);
    pipe.atomic().add_command(command(&args)).ignore();
    if let Some(ms) = ttl_ms {
        pipe.cmd("PEXPIRE").arg(key).arg(ms).ignore();
    }
    query(m, &pipe).await
}

/// The one command that writes all of a new key's `items`. Every row goes into the same
/// HSET/RPUSH/SADD/ZADD, so the server applies all of them or none; a repeated hash field or
/// sorted-set member takes its last value.
fn new_key_args<'a>(key: &'a str, items: &'a [KeyEdit]) -> Result<Vec<&'a str>> {
    match items {
        [] => return Err(AppError::Invalid("A new key needs a first value".into())),
        [KeyEdit::StringSet { value }] => return Ok(vec!["SET", key, value]),
        [KeyEdit::JsonSet { value }] => {
            json_text(value)?;
            return Ok(vec!["JSON.SET", key, "$", value]);
        }
        [KeyEdit::StreamAdd { id, fields }] => return xadd_args(key, id, fields),
        _ => {}
    }
    let mut args = vec!["", key];
    let mut name = "";
    for item in items {
        let this = match item {
            KeyEdit::HashSet {
                field,
                value,
                old_field: None,
            } => {
                args.extend([field.as_str(), value]);
                "HSET"
            }
            KeyEdit::ListPush { value, .. } => {
                args.push(value);
                "RPUSH"
            }
            KeyEdit::SetAdd {
                member,
                old_member: None,
            } => {
                args.push(member);
                "SADD"
            }
            KeyEdit::ZsetAdd {
                member,
                score,
                old_member: None,
            } => {
                check_score(score)?;
                args.extend([score.as_str(), member]);
                "ZADD"
            }
            _ => {
                return Err(AppError::Invalid(
                    "A new key takes one string or JSON value, one stream entry, or rows of one kind"
                        .into(),
                ));
            }
        };
        if !name.is_empty() && name != this {
            return Err(AppError::Invalid(
                "A new key's rows must all be of one kind".into(),
            ));
        }
        name = this;
    }
    args[0] = name;
    Ok(args)
}

pub(super) async fn query<T: FromRedisValue>(
    manager: &mut ConnectionManager,
    pipe: &Pipeline,
) -> Result<T> {
    pipe.query_async(manager).await.map_err(redis_error)
}

/// `CODE details`, as `redis-cli` prints a server error.
pub(super) fn server_error(e: &ServerError) -> String {
    format!("{} {}", e.code(), e.details().unwrap_or(""))
        .trim_end()
        .to_string()
}

/// A server error reads like `redis-cli`'s: `WRONGTYPE Operation against …`, not the pipeline's
/// `Pipeline failure: [(Index 1, error: ResponseError: …)]` wrapper. Other failures (connection,
/// timeout) keep the driver's text.
pub(super) fn redis_error(e: RedisError) -> AppError {
    if let Some(errors) = e.clone().into_server_errors()
        && let Some((_, first)) = errors.first()
    {
        return AppError::Query(server_error(first));
    }
    AppError::query(e)
}

fn command(args: &[&str]) -> Cmd {
    let mut cmd = Cmd::new();
    for arg in args {
        cmd.arg(*arg);
    }
    cmd
}

/// HSETNX, SADD and ZADD NX reply 0 when the element is already there.
async fn add(m: &mut ConnectionManager, db: u32, args: &[&str]) -> Result<()> {
    let (reply,): (Value,) = query(m, on_db(db).add_command(command(args))).await?;
    if reply == Value::Int(0) {
        return Err(AppError::Invalid(
            "That field or member already exists; edit it instead".into(),
        ));
    }
    Ok(())
}

fn xadd_args<'a>(
    key: &'a str,
    id: &'a Option<String>,
    fields: &'a [(String, String)],
) -> Result<Vec<&'a str>> {
    if fields.is_empty() {
        return Err(AppError::Invalid(
            "A stream entry needs at least one field".into(),
        ));
    }
    let id = id.as_deref().map(str::trim).filter(|i| !i.is_empty());
    let mut args = vec!["XADD", key, id.unwrap_or("*")];
    for (field, value) in fields {
        args.extend([field.as_str(), value.as_str()]);
    }
    Ok(args)
}

/// Calls the SCAN-family `command` until `count` entries arrived, the scan ended or `LIST_BUDGET`
/// ran out: with MATCH, a call can return few or none, and a rare pattern in a huge collection
/// takes very many calls. Returns the reply's elements (a field and its value, or a member and
/// its score, are two) and the next cursor, 0 when done.
async fn scan(
    m: &mut ConnectionManager,
    db: u32,
    command: &str,
    key: &str,
    cursor: &str,
    count: usize,
    pattern: Option<&str>,
) -> Result<(Vec<Value>, u64)> {
    // COUNT counts entries, but HSCAN and ZSCAN reply with two elements for each.
    let wanted = if command == "SSCAN" { count } else { count * 2 };
    let mut cursor: u64 = parse_cursor(cursor)?;
    let deadline = Instant::now() + LIST_BUDGET;
    let mut out = Vec::new();
    loop {
        let mut pipe = on_db(db);
        pipe.cmd(command).arg(key).arg(cursor);
        if let Some(pattern) = pattern {
            pipe.arg("MATCH").arg(pattern);
        }
        pipe.arg("COUNT").arg(count);
        let ((next, batch),): ((u64, Vec<Value>),) = query(m, &pipe).await?;
        out.extend(batch);
        cursor = next;
        // Out of time, the cursor lets Load more go on from here.
        if cursor == 0 || out.len() >= wanted || Instant::now() >= deadline {
            return Ok((out, cursor));
        }
    }
}

fn parse_cursor<T: FromStr>(cursor: &str) -> Result<T> {
    cursor
        .parse()
        .map_err(|_| AppError::Invalid(format!("Invalid cursor {cursor:?}")))
}

fn scanned(items: Vec<KeyItem>, next: u64) -> KeyPage {
    KeyPage {
        items,
        cursor: next.to_string(),
        done: next == 0,
        truncated: false,
    }
}

fn ranged(items: Vec<KeyItem>, start: usize, count: usize) -> KeyPage {
    KeyPage {
        cursor: (start + items.len()).to_string(),
        done: items.len() < count,
        items,
        truncated: false,
    }
}

fn whole(bytes: Vec<u8>, truncated: bool) -> KeyPage {
    let (value, binary) = decode(bytes, truncated);
    KeyPage {
        items: vec![KeyItem {
            key: None,
            value,
            score: None,
            binary,
        }],
        cursor: "0".into(),
        done: true,
        truncated,
    }
}

/// `[a, b, a, b]`, or RESP3's `[[a, b], [a, b]]` (ZRANGE WITHSCORES), as pairs.
pub(super) fn pairs(values: Vec<Value>) -> Vec<(Value, Value)> {
    let mut out = Vec::with_capacity(values.len());
    let mut values = values.into_iter();
    while let Some(value) = values.next() {
        let pair = match value {
            Value::Array(pair) => {
                let mut pair = pair.into_iter();
                pair.next().zip(pair.next())
            }
            first => values.next().map(|second| (first, second)),
        };
        out.extend(pair);
    }
    out
}

fn item(key: Option<Value>, value: Value, score: Option<Value>) -> KeyItem {
    let (key, key_binary) = key.map_or((None, false), |k| {
        let (k, binary) = text(k);
        (Some(k), binary)
    });
    let (value, binary) = text(value);
    KeyItem {
        key,
        value,
        score: score.map(|s| text(s).0),
        binary: binary || key_binary,
    }
}

/// `[id, [field, value, …]]` with the fields as a JSON object.
fn stream_entry(entry: Value) -> KeyItem {
    let mut parts = match entry {
        Value::Array(parts) => parts,
        _ => Vec::new(),
    }
    .into_iter();
    let (id, mut binary) = parts.next().map_or((String::new(), false), text);
    let fields = match parts.next() {
        Some(Value::Array(values)) => pairs(values),
        Some(Value::Map(fields)) => fields,
        _ => Vec::new(),
    };
    let mut object = serde_json::Map::with_capacity(fields.len());
    for (field, value) in fields {
        let (field, field_binary) = text(field);
        let (value, value_binary) = text(value);
        binary |= field_binary || value_binary;
        object.insert(field, Json::String(value));
    }
    KeyItem {
        key: Some(id),
        value: Json::Object(object).to_string(),
        score: None,
        binary,
    }
}

/// Display text of a reply element, and whether it was not valid UTF-8 (shown lossily).
fn text(value: Value) -> (String, bool) {
    match value {
        Value::BulkString(bytes) => decode(bytes, false),
        Value::SimpleString(s) => (s, false),
        // Redis-style "1500" rather than JSON's "1500.0".
        Value::Double(f) => (f.to_string(), false),
        other => (to_json(other, &mut false).to_string(), false),
    }
}

/// Lossy UTF-8, and whether anything had to be replaced. `cut`: the bytes stop at a size cap,
/// so a character split there is dropped rather than taken for binary data.
fn decode(bytes: Vec<u8>, cut: bool) -> (String, bool) {
    match String::from_utf8(bytes) {
        Ok(s) => (s, false),
        Err(e) if cut && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            decode(bytes, false)
        }
        Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
    }
}

fn json_text(value: &str) -> Result<()> {
    serde_json::from_str::<serde::de::IgnoredAny>(value)
        .map(drop)
        .map_err(|e| AppError::Invalid(format!("Invalid JSON: {e}")))
}

/// The element being edited must still exist and be valid UTF-8; otherwise the user edited a
/// lossy copy and saving it would corrupt the value.
fn editable(current: Option<Vec<u8>>, name: &str) -> Result<()> {
    match current {
        None => Err(gone(name)),
        Some(bytes) if std::str::from_utf8(&bytes).is_err() => Err(binary()),
        Some(_) => Ok(()),
    }
}

/// List edits address an index, so the element there must still be the one the user saw.
async fn same_element(
    m: &mut ConnectionManager,
    db: u32,
    key: &str,
    index: i64,
    expected: &str,
) -> Result<()> {
    let (current,): (Option<Vec<u8>>,) =
        query(m, on_db(db).cmd("LINDEX").arg(key).arg(index)).await?;
    match current {
        Some(bytes) if bytes == expected.as_bytes() => Ok(()),
        Some(bytes) if std::str::from_utf8(&bytes).is_err() => Err(binary()),
        _ => Err(AppError::Invalid(
            "The list changed since it was loaded; refresh and try again".into(),
        )),
    }
}

/// `SET … XX` and `JSON.SET … XX` reply nil when the key is gone.
fn existed(reply: Value, key: &str) -> Result<()> {
    if reply == Value::Nil {
        Err(missing(key))
    } else {
        Ok(())
    }
}

/// Takes the one-command pipeline reply of HDEL, SREM, ZREM or XDEL.
fn removed((count,): (u64,), name: &str) -> Result<()> {
    if count == 0 { Err(gone(name)) } else { Ok(()) }
}

pub(super) fn missing(key: &str) -> AppError {
    // A name `key_name` escaped is not the key's bytes, so the server never has it. It always
    // holds a byte of 0x80 or more. shortcut: guessed from the text, so a UTF-8 key literally
    // named like `\xac` looks escaped too; carry a flag from the listing if that ever matters.
    let escaped = key.as_bytes().windows(4).any(|w| {
        w[..2] == *b"\\x" && matches!(w[2], b'8' | b'9' | b'a'..=b'f') && w[3].is_ascii_hexdigit()
    });
    if escaped {
        return AppError::NotFound(format!(
            "Key \"{key}\" does not exist. A name shown with \\xHH escapes is not valid UTF-8 \
             and can only be used in the Redis CLI, inside double quotes: TYPE \"{key}\""
        ));
    }
    AppError::NotFound(format!("Key {key:?} does not exist"))
}

/// Renames a sorted-set member with its score: 1 when the old member is gone, 2 when the new
/// one exists, 0 when renamed.
const RENAME_MEMBER: &str = "\
if not redis.call('ZSCORE', KEYS[1], ARGV[1]) then return 1 end \
if redis.call('ZSCORE', KEYS[1], ARGV[2]) then return 2 end \
redis.call('ZREM', KEYS[1], ARGV[1]) \
redis.call('ZADD', KEYS[1], ARGV[3], ARGV[2]) \
return 0";

fn gone(name: &str) -> AppError {
    AppError::NotFound(format!(
        "{name:?} no longer exists; refresh to see the current value"
    ))
}

fn exists(name: &str) -> AppError {
    AppError::Invalid(format!("{name:?} already exists"))
}

/// Rust parses more than the server takes. Redis (`strtod` plus a range check) refuses NaN, text
/// that overflows to infinity (`1e999`; the words `inf` and `-inf` are fine) and text that
/// underflows to zero (`1e-999`). ZADD fails on these only when it runs, after a rename's ZREM did.
fn check_score(score: &str) -> Result<()> {
    let accepted = score.parse::<f64>().is_ok_and(|s| {
        let word = score.trim_start_matches(['+', '-']).starts_with(['i', 'I']);
        let nonzero = score
            .split(['e', 'E'])
            .next()
            .is_some_and(|mantissa| mantissa.contains(|c: char| matches!(c, '1'..='9')));
        !s.is_nan() && (!s.is_infinite() || word) && (s != 0.0 || !nonzero)
    });
    if accepted {
        Ok(())
    } else {
        Err(AppError::Invalid(format!("{score:?} is not a valid score")))
    }
}

fn binary() -> AppError {
    AppError::Invalid(
        "The stored value is not valid UTF-8 (binary data), so it cannot be edited here".into(),
    )
}

/// The multiplexed connection is shared, so every request is a pipeline that starts with
/// its own SELECT; nothing else can run on the connection in between.
pub(super) fn on_db(db: u32) -> Pipeline {
    let mut pipe = redis::pipe();
    pipe.cmd("SELECT").arg(db).ignore();
    pipe
}

pub(super) fn db_index(db: Option<&str>) -> Result<u32> {
    db.map_or(Ok(0), |d| {
        d.parse::<u32>()
            .map_err(|_| AppError::Invalid(format!("Redis database must be a number, got {d:?}")))
    })
}

/// Splits a command line like redis-cli: whitespace separates arguments; double quotes
/// support `\n \r \t \b \a \\ \" \xHH`; single quotes support `\'`. Unquoted backslashes
/// stay literal so glob patterns like `user\*` pass through.
pub fn tokenize(line: &str) -> Result<Vec<Vec<u8>>> {
    let mut tokens = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut in_token = false;
    let mut chars = line.chars().peekable();
    let mut buf = [0u8; 4];
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '"' => {
                in_token = true;
                loop {
                    match chars.next() {
                        None => return Err(AppError::Invalid("Unterminated double quote".into())),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            None => {
                                return Err(AppError::Invalid("Unterminated double quote".into()));
                            }
                            Some('n') => current.push(b'\n'),
                            Some('r') => current.push(b'\r'),
                            Some('t') => current.push(b'\t'),
                            Some('b') => current.push(0x08),
                            Some('a') => current.push(0x07),
                            Some('x') => {
                                let hex: String = chars.by_ref().take(2).collect();
                                let byte =
                                    u8::from_str_radix(&hex, 16).ok().filter(|_| hex.len() == 2);
                                match byte {
                                    Some(b) => current.push(b),
                                    None => {
                                        return Err(AppError::Invalid(format!(
                                            "Invalid escape \\x{hex}"
                                        )));
                                    }
                                }
                            }
                            Some(other) => {
                                current.extend_from_slice(other.encode_utf8(&mut buf).as_bytes())
                            }
                        },
                        Some(other) => {
                            current.extend_from_slice(other.encode_utf8(&mut buf).as_bytes())
                        }
                    }
                }
            }
            '\'' => {
                in_token = true;
                loop {
                    match chars.next() {
                        None => return Err(AppError::Invalid("Unterminated single quote".into())),
                        Some('\'') => break,
                        Some('\\') if chars.peek() == Some(&'\'') => {
                            chars.next();
                            current.push(b'\'');
                        }
                        Some(other) => {
                            current.extend_from_slice(other.encode_utf8(&mut buf).as_bytes())
                        }
                    }
                }
            }
            other => {
                in_token = true;
                current.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

/// What a command line does to keys and to the tab's database, read off its tokens without
/// asking the server.
#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    /// `SELECT n`: the database the tab moves to.
    pub select: Option<String>,
    /// The first key argument (lossy UTF-8); none for commands without one and for `DEL`/`UNLINK`.
    pub key: Option<String>,
    /// The `TYPE` the command leaves `key` as, for commands that can create it.
    pub creates: Option<&'static str>,
    /// The keys `DEL` and `UNLINK` remove.
    pub removes: Vec<String>,
    /// The command changes keys in ways this does not describe (`RENAME`, `FLUSHDB`, …), so
    /// the tree should refetch them.
    pub refresh: bool,
}

/// Reads `line` like `execute` does; the server is not involved.
pub fn command_info(line: &str) -> Result<CommandInfo> {
    let tokens = tokenize(line)?;
    let mut info = CommandInfo::default();
    let Some((name, args)) = tokens.split_first() else {
        return Ok(info);
    };
    let name = String::from_utf8_lossy(name).to_ascii_uppercase();
    let text = |a: &Vec<u8>| String::from_utf8_lossy(a).into_owned();
    match name.as_str() {
        "SELECT" => {
            info.select = args
                .first()
                .and_then(|a| text(a).parse::<u32>().ok())
                .map(|n| n.to_string());
        }
        "DEL" | "UNLINK" => info.removes = args.iter().map(text).collect(),
        "RENAME" | "RENAMENX" | "MOVE" | "COPY" | "RESTORE" | "FLUSHDB" | "FLUSHALL" | "SWAPDB" => {
            info.refresh = true;
        }
        _ => {
            if let Some((at, creates)) = key_position(&name) {
                info.key = args.get(at).map(text);
                info.creates = creates.filter(|_| info.key.is_some());
            }
        }
    }
    Ok(info)
}

/// Where a command's first key is (0-based among its arguments), and the `TYPE` it creates
/// the key as. A table of the common commands, not the whole command set.
fn key_position(name: &str) -> Option<(usize, Option<&'static str>)> {
    let creates = |kind: &'static str| Some((0, Some(kind)));
    match name {
        "SET" | "SETEX" | "PSETEX" | "SETNX" | "APPEND" | "GETSET" | "SETRANGE" | "SETBIT"
        | "INCR" | "DECR" | "INCRBY" | "DECRBY" | "INCRBYFLOAT" | "MSET" | "MSETNX" | "PFADD" => {
            creates("string")
        }
        "HSET" | "HMSET" | "HSETNX" | "HINCRBY" | "HINCRBYFLOAT" => creates("hash"),
        "LPUSH" | "RPUSH" => creates("list"),
        "SADD" => creates("set"),
        "ZADD" | "ZINCRBY" | "GEOADD" => creates("zset"),
        "XADD" => creates("stream"),
        "JSON.SET" => creates("ReJSON-RL"),
        // The first argument is a subcommand, the key comes after it.
        "OBJECT" | "XINFO" | "XGROUP" | "MEMORY" => Some((1, None)),
        "GET" | "GETDEL" | "GETEX" | "GETRANGE" | "SUBSTR" | "STRLEN" | "GETBIT" | "BITCOUNT"
        | "BITPOS" | "BITFIELD" | "MGET" | "EXISTS" | "TYPE" | "TTL" | "PTTL" | "EXPIRE"
        | "PEXPIRE" | "EXPIREAT" | "PEXPIREAT" | "EXPIRETIME" | "PEXPIRETIME" | "PERSIST"
        | "TOUCH" | "DUMP" | "SORT" | "SORT_RO" | "HGET" | "HGETALL" | "HDEL" | "HEXISTS"
        | "HLEN" | "HKEYS" | "HVALS" | "HMGET" | "HSCAN" | "HSTRLEN" | "HRANDFIELD" | "LPOP"
        | "RPOP" | "LRANGE" | "LLEN" | "LINDEX" | "LSET" | "LREM" | "LTRIM" | "LINSERT"
        | "LPOS" | "LPUSHX" | "RPUSHX" | "LMOVE" | "RPOPLPUSH" | "BLPOP" | "BRPOP" | "SREM"
        | "SMEMBERS" | "SISMEMBER" | "SMISMEMBER" | "SCARD" | "SPOP" | "SRANDMEMBER" | "SSCAN"
        | "SMOVE" | "ZREM" | "ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE"
        | "ZRANGEBYLEX" | "ZSCORE" | "ZMSCORE" | "ZCARD" | "ZCOUNT" | "ZLEXCOUNT" | "ZRANK"
        | "ZREVRANK" | "ZPOPMIN" | "ZPOPMAX" | "ZSCAN" | "ZREMRANGEBYRANK" | "ZREMRANGEBYSCORE"
        | "ZREMRANGEBYLEX" | "ZRANDMEMBER" | "GEOPOS" | "GEODIST" | "GEOHASH" | "GEOSEARCH"
        | "XLEN" | "XRANGE" | "XREVRANGE" | "XDEL" | "XTRIM" | "XACK" | "XCLAIM" | "XPENDING"
        | "XAUTOCLAIM" | "PFCOUNT" => Some((0, None)),
        _ if name.starts_with("JSON.") => Some((0, None)),
        _ => None,
    }
}

/// Scalars become one `value` cell; arrays and sets one row per element; maps key/value rows.
/// Only the rows kept are converted.
fn to_result(reply: Value) -> QueryResult {
    let mut cut = false;
    let (columns, truncated, rows): (Vec<&str>, bool, Vec<Vec<Json>>) = match reply {
        Value::Attribute { data, .. } => return to_result(*data),
        Value::Map(pairs) => (
            vec!["key", "value"],
            pairs.len() > ROW_LIMIT,
            pairs
                .into_iter()
                .take(ROW_LIMIT)
                .map(|(k, v)| vec![to_json(k, &mut cut), to_json(v, &mut cut)])
                .collect(),
        ),
        Value::Array(items) | Value::Set(items) | Value::Push { data: items, .. } => (
            vec!["value"],
            items.len() > ROW_LIMIT,
            items
                .into_iter()
                .take(ROW_LIMIT)
                .map(|v| vec![to_json(v, &mut cut)])
                .collect(),
        ),
        scalar => (vec!["value"], false, vec![vec![to_json(scalar, &mut cut)]]),
    };
    QueryResult {
        columns: columns.into_iter().map(String::from).collect(),
        rows,
        truncated: truncated || cut,
        ..QueryResult::default()
    }
}

/// Where a value shown in a reply is cut: at `VALUE_CAP` bytes, moved back to a character
/// boundary, as a cut inside a character would make valid text look binary.
pub(super) fn shown_len(bytes: &[u8]) -> usize {
    let mut end = bytes.len().min(VALUE_CAP);
    if end < bytes.len() {
        while end > 0 && bytes[end] & 0xC0 == 0x80 {
            end -= 1;
        }
    }
    end
}

/// A string cell, cut at `VALUE_CAP` bytes and marked with "…" so a huge value never reaches the
/// webview whole.
fn cell(bytes: &[u8]) -> Json {
    let end = shown_len(bytes);
    match bytes_value(&bytes[..end]) {
        Json::String(mut text) if end < bytes.len() => {
            text.push('…');
            Json::String(text)
        }
        other => other,
    }
}

/// `value` as JSON. A collection, at any depth, is cut at `ROW_LIMIT` elements (`cut`).
fn to_json(value: Value, cut: &mut bool) -> Json {
    match value {
        Value::Nil => Json::Null,
        Value::Int(i) => int_value(i.into()),
        Value::BulkString(bytes) => cell(&bytes),
        Value::SimpleString(s) => Json::String(s),
        Value::Okay => Json::String("OK".into()),
        Value::Double(f) => float_value(f),
        Value::Boolean(b) => Json::Bool(b),
        Value::VerbatimString { text, .. } => cell(text.as_bytes()),
        // Without the num-bigint feature the driver hands over the decimal digits as bytes.
        Value::BigNumber(digits) => bytes_value(&digits),
        Value::Array(items) | Value::Set(items) | Value::Push { data: items, .. } => {
            *cut |= items.len() > ROW_LIMIT;
            Json::Array(
                items
                    .into_iter()
                    .take(ROW_LIMIT)
                    .map(|v| to_json(v, cut))
                    .collect(),
            )
        }
        Value::Map(pairs) => {
            *cut |= pairs.len() > ROW_LIMIT;
            Json::Object(
                pairs
                    .into_iter()
                    .take(ROW_LIMIT)
                    .map(|(k, v)| {
                        let key = match to_json(k, cut) {
                            Json::String(s) => s,
                            other => other.to_string(),
                        };
                        (key, to_json(v, cut))
                    })
                    .collect(),
            )
        }
        Value::Attribute { data, .. } => to_json(*data, cut),
        Value::ServerError(e) => Json::String(e.to_string()),
        // `Value` is non-exhaustive; show future reply types rather than failing.
        other => Json::String(format!("{other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strs(line: &str) -> Vec<String> {
        tokenize(line)
            .unwrap()
            .into_iter()
            .map(|t| String::from_utf8(t).unwrap())
            .collect()
    }

    #[test]
    fn builds_scan_patterns() {
        assert_eq!(scan_pattern(None), "*");
        assert_eq!(scan_pattern(Some("user:*")), "user:*");
        assert_eq!(scan_pattern(Some("user:[12]")), "user:[12]");
        assert_eq!(scan_pattern(Some("item")), "*item*");
        assert_eq!(scan_pattern(Some(r"a\b")), r"*a\\b*");
    }

    #[test]
    fn parses_keyspace_counts() {
        let info = "# Keyspace\r\ndb0:keys=318,expires=2,avg_ttl=0,subexpiry=0\r\n\
                    db12:keys=2,expires=0,avg_ttl=0\r\n";
        assert_eq!(
            keyspace_counts(info).collect::<Vec<_>>(),
            [(0, 318), (12, 2)]
        );
        assert_eq!(keyspace_counts("# Keyspace\r\n").count(), 0);
    }

    #[test]
    fn tokenizes_quotes_and_escapes() {
        assert_eq!(strs("  GET   user:1 "), ["GET", "user:1"]);
        assert_eq!(
            strs(r#"SET "a key" "line\nnext""#),
            ["SET", "a key", "line\nnext"]
        );
        assert_eq!(
            strs(r#"SET k 'it\'s "fine"'"#),
            ["SET", "k", r#"it's "fine""#]
        );
        assert_eq!(strs(r#"SET k "q\"\\""#), ["SET", "k", r#"q"\"#]);
        assert_eq!(strs(r#"SET k """#), ["SET", "k", ""]);
        assert_eq!(
            strs(r"SCAN 0 MATCH user\*"),
            ["SCAN", "0", "MATCH", r"user\*"]
        );
        assert_eq!(strs("SET 한글 값"), ["SET", "한글", "값"]);
        assert_eq!(
            tokenize(r#"SET k "\xff\x00""#).unwrap()[2],
            vec![0xff, 0x00]
        );
        assert!(tokenize("").unwrap().is_empty());
    }

    #[test]
    fn rejects_broken_quotes_and_escapes() {
        assert!(matches!(
            tokenize(r#"GET "open"#),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(tokenize("GET 'open"), Err(AppError::Invalid(_))));
        assert!(matches!(
            tokenize(r#"GET "\xZZ""#),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn binary_key_names_read_like_redis_cli() {
        assert_eq!(key_name("user:한".as_bytes()), "user:한");
        assert_eq!(key_name(br#"a\b"c"#), r#"a\b"c"#);
        let java = b"\xac\xed\x00\x05t\x00\x04user\"\\";
        let name = key_name(java);
        assert_eq!(name, r#"\xac\xed\x00\x05t\x00\x04user\"\\"#);
        // The way the "does not exist" error says to reach it gives back the key's bytes.
        let AppError::NotFound(message) = missing(&name) else {
            panic!()
        };
        let command = format!("TYPE \"{name}\"");
        assert!(message.contains(&command), "{message}");
        assert_eq!(tokenize(&command).unwrap()[1], java);
        assert!(matches!(missing("k"), AppError::NotFound(m) if m == r#"Key "k" does not exist"#));
    }

    #[test]
    fn shapes_replies_into_rows() {
        let scalar = to_result(Value::BulkString(b"hello".to_vec()));
        assert_eq!(scalar.columns, ["value"]);
        assert_eq!(scalar.rows, [[json!("hello")]]);

        let nil = to_result(Value::Nil);
        assert_eq!(nil.rows, [[json!(null)]]);

        let map = to_result(Value::Map(vec![
            (
                Value::BulkString(b"f1".to_vec()),
                Value::BulkString(b"v1".to_vec()),
            ),
            (Value::BulkString(b"f2".to_vec()), Value::Int(1 << 60)),
        ]));
        assert_eq!(map.columns, ["key", "value"]);
        assert_eq!(
            map.rows,
            [
                [json!("f1"), json!("v1")],
                [json!("f2"), json!("1152921504606846976")]
            ]
        );

        let list = to_result(Value::Array(vec![
            Value::Int(1),
            Value::BulkString(vec![0xff]),
        ]));
        assert_eq!(list.columns, ["value"]);
        assert_eq!(list.rows, [[json!(1)], [json!("0xff")]]);

        let big = to_result(Value::Array(vec![Value::Int(0); ROW_LIMIT + 1]));
        assert!(big.truncated);
        assert_eq!(big.rows.len(), ROW_LIMIT);
        let exact = to_result(Value::Set(vec![Value::Int(0); ROW_LIMIT]));
        assert!(!exact.truncated);

        // A huge string is cut at a character boundary and says so; one at the cap is whole.
        let long = "가".repeat(VALUE_CAP);
        let cut = to_result(Value::BulkString(long.clone().into_bytes()));
        let shown = cut.rows[0][0].as_str().unwrap();
        assert!(shown.ends_with('…') && shown.len() <= VALUE_CAP + '…'.len_utf8());
        assert!(long.starts_with(shown.trim_end_matches('…')));
        let whole = "a".repeat(VALUE_CAP);
        assert_eq!(
            to_result(Value::BulkString(whole.clone().into_bytes())).rows,
            [[json!(whole)]]
        );
    }

    #[test]
    fn decodes_values_and_flags_binary() {
        assert_eq!(decode("값".into(), false), ("값".into(), false));
        assert_eq!(decode(vec![b'a', 0xff], false), ("a\u{fffd}".into(), true));
        // A character split by the size cap is dropped, not taken for binary data.
        let cut = "a값".as_bytes()[..2].to_vec();
        assert_eq!(decode(cut.clone(), true), ("a".into(), false));
        assert!(decode(cut, false).1);
    }

    #[test]
    fn pairs_flat_and_nested_replies() {
        let s = |v: &str| Value::BulkString(v.into());
        let flat = pairs(vec![s("f1"), s("v1"), s("f2"), s("v2")]);
        let nested = pairs(vec![
            Value::Array(vec![s("f1"), s("v1")]),
            Value::Array(vec![s("f2"), s("v2")]),
        ]);
        assert_eq!(flat, [(s("f1"), s("v1")), (s("f2"), s("v2"))]);
        assert_eq!(flat, nested);
        let zset = item(None, s("m"), Some(Value::Double(1500.0)));
        assert_eq!(zset.score.as_deref(), Some("1500"));
    }

    #[test]
    fn reads_edits_in_the_frontend_shape() {
        let edit = |v| serde_json::from_value::<KeyEdit>(v).unwrap();
        assert!(matches!(
            edit(json!({ "op": "hashSet", "field": "f", "value": "v", "oldField": "o" })),
            KeyEdit::HashSet { old_field: Some(o), .. } if o == "o"
        ));
        assert!(matches!(
            edit(json!({ "op": "zsetAdd", "member": "m", "score": "1" })),
            KeyEdit::ZsetAdd {
                old_member: None,
                ..
            }
        ));
        assert!(matches!(
            edit(json!({ "op": "streamAdd", "id": null, "fields": [["a", "1"]] })),
            KeyEdit::StreamAdd { fields, .. } if fields == [("a".to_string(), "1".to_string())]
        ));
        assert!(matches!(
            edit(json!({ "op": "expire", "ttlMs": 5000 })),
            KeyEdit::Expire { ttl_ms: 5000 }
        ));
        assert!(matches!(edit(json!({ "op": "persist" })), KeyEdit::Persist));
    }

    #[test]
    fn collapses_keys_into_patterns() {
        let shapes = |keys: &[&str]| -> Vec<String> {
            let seen = prefixes(keys.iter().copied());
            keys.iter().map(|k| key_pattern(k, &seen)).collect()
        };
        assert_eq!(
            shapes(&[
                "user:1",
                "session:ab12cd",
                "a@b.com:cart",
                "app:config",
                "hll:daily-users",
                "product:W-001",
                "app:배너",
                "a::b",
                "plain",
                "",
            ]),
            [
                "user:*",
                "session:*",
                "*:*",
                "app:*",
                "hll:*",
                "product:*",
                "app:*",
                "a:*:*",
                "*",
                "*"
            ]
        );
        // `user` follows several prefixes at its position, so it is structure; the id is not.
        assert_eq!(
            shapes(&[
                "otp:user:482913",
                "login:user:7",
                "tenant:a:user:1",
                "tenant:b:user:1"
            ]),
            [
                "otp:user:*",
                "login:user:*",
                "tenant:*:user:*",
                "tenant:*:user:*"
            ]
        );
        let max = "a".repeat(32);
        let long = format!("{max}a");
        assert_eq!(
            shapes(&[&format!("{max}:x"), &format!("{long}:x")]),
            [format!("{max}:*"), "*:*".into()]
        );
    }

    #[test]
    fn no_pattern_names_a_single_key() {
        let keys = [
            ("app:version", "string"),
            ("dbtest", "string"),
            ("john:smith", "string"),
            ("user:1", "hash"),
            ("user:2", "hash"),
            ("app:cfg:a", "string"),
            ("app:cfg:b", "string"),
            ("web:cfg:a", "string"),
            ("web:cfg:b", "string"),
        ];
        let patterns = group_patterns(keys.map(|(k, t)| (k.to_string(), t.to_string())));
        let shown: Vec<(&str, usize)> = patterns
            .iter()
            .map(|p| (p.pattern.as_str(), p.count))
            .collect();
        assert_eq!(
            shown,
            [
                ("*:*", 2),
                ("app:cfg:*", 2),
                ("user:*", 2),
                ("web:cfg:*", 2),
                ("*", 1)
            ]
        );
        for p in &patterns {
            for word in ["version", "dbtest", "john", "smith"] {
                assert!(!p.pattern.contains(word), "{p:?}");
            }
        }
    }

    #[test]
    fn names_after_the_namespace_are_hidden_unless_they_recur() {
        // `alice` and `bob` each follow only `user`; `cart` follows both of them.
        let keys = [
            "user:alice:profile",
            "user:alice:prefs",
            "user:bob:profile",
            "user:alice:cart:1",
            "user:bob:cart:2",
        ];
        let patterns = group_patterns(keys.map(|k| (k.to_string(), "hash".to_string())));
        let shown: Vec<(&str, usize)> = patterns
            .iter()
            .map(|p| (p.pattern.as_str(), p.count))
            .collect();
        assert_eq!(shown, [("user:*:*", 3), ("user:*:cart:*", 2)]);
        for p in &patterns {
            for word in ["alice", "bob", "profile", "prefs"] {
                assert!(!p.pattern.contains(word), "{p:?}");
            }
        }
    }

    #[test]
    fn command_info_finds_keys() {
        let info = |line| command_info(line).unwrap();
        let first = |line| {
            let i = info(line);
            (i.key, i.creates)
        };
        assert_eq!(first("GET user:1"), (Some("user:1".into()), None));
        assert_eq!(first("get user:1"), (Some("user:1".into()), None));
        // The key is the first argument after the command, quotes and all.
        assert_eq!(
            first(r#"SET "my key" v"#),
            (Some("my key".into()), Some("string"))
        );
        assert_eq!(first("HSET h f v"), (Some("h".into()), Some("hash")));
        assert_eq!(first("RPUSH l a b"), (Some("l".into()), Some("list")));
        assert_eq!(first("SADD s a"), (Some("s".into()), Some("set")));
        assert_eq!(first("ZADD z 1 a"), (Some("z".into()), Some("zset")));
        assert_eq!(first("XADD x * a 1"), (Some("x".into()), Some("stream")));
        assert_eq!(
            first("JSON.SET j $ {}"),
            (Some("j".into()), Some("ReJSON-RL"))
        );
        assert_eq!(first("JSON.GET j"), (Some("j".into()), None));
        assert_eq!(first("EXPIRE k 10"), (Some("k".into()), None));
        assert_eq!(first("TTL k"), (Some("k".into()), None));
        // Subcommands come first.
        assert_eq!(first("OBJECT ENCODING k"), (Some("k".into()), None));
        assert_eq!(first("XINFO STREAM x"), (Some("x".into()), None));
        assert_eq!(first("MEMORY USAGE k"), (Some("k".into()), None));
        // No key to find.
        assert_eq!(first("SET"), (None, None));
        assert_eq!(first("MEMORY STATS"), (None, None));
        assert_eq!(first("PING"), (None, None));
        assert_eq!(first("   "), (None, None));
        assert_eq!(info("GET").key, None);

        let del = info("DEL a b:c");
        assert_eq!(
            (del.key, del.removes),
            (None, vec!["a".into(), "b:c".into()])
        );
        assert_eq!(info("unlink a").removes, ["a"]);
        assert!(info("RENAME a b").refresh);
        assert!(info("FLUSHDB").refresh);
        assert!(!info("SET a 1").refresh);
        // Scripts are mostly reads; refetching every key per call would cost more than it helps.
        assert!(!info(r#"EVAL "return 1" 0"#).refresh);
        assert!(matches!(
            command_info("GET \"open"),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn command_info_reads_select() {
        let select = |line| command_info(line).unwrap().select;
        assert_eq!(select("SELECT 3"), Some("3".into()));
        assert_eq!(select("select 03"), Some("3".into()));
        assert_eq!(select("SELECT x"), None);
        assert_eq!(select("SELECT -1"), None);
        assert_eq!(select("SELECT"), None);
        assert_eq!(select("GET 3"), None);
    }

    #[test]
    fn merges_new_key_items() {
        let edit = |v| serde_json::from_value::<KeyEdit>(v).unwrap();
        let hash = |f: &str, v: &str| edit(json!({ "op": "hashSet", "field": f, "value": v }));
        let list = |v: &str| edit(json!({ "op": "listPush", "value": v, "head": false }));
        let set = |m: &str| edit(json!({ "op": "setAdd", "member": m }));
        let zset = |m: &str, s: &str| edit(json!({ "op": "zsetAdd", "member": m, "score": s }));
        let args = new_key_args;

        // Every row goes into one command, in order.
        assert_eq!(
            args("h", &[hash("a", "1"), hash("b", "2"), hash("a", "3")]).unwrap(),
            ["HSET", "h", "a", "1", "b", "2", "a", "3"]
        );
        assert_eq!(
            args("l", &[list("x"), list("y")]).unwrap(),
            ["RPUSH", "l", "x", "y"]
        );
        assert_eq!(
            args("s", &[set("a"), set("b")]).unwrap(),
            ["SADD", "s", "a", "b"]
        );
        assert_eq!(
            args(
                "z",
                &[zset("a", "1"), zset("b", "-inf"), zset("c", "1.5e3")]
            )
            .unwrap(),
            ["ZADD", "z", "1", "a", "-inf", "b", "1.5e3", "c"]
        );
        // Whole values stand alone.
        let string = edit(json!({ "op": "stringSet", "value": "v" }));
        assert_eq!(
            args("k", std::slice::from_ref(&string)).unwrap(),
            ["SET", "k", "v"]
        );
        let entry =
            edit(json!({ "op": "streamAdd", "id": null, "fields": [["a", "1"], ["b", "2"]] }));
        assert_eq!(
            args("x", std::slice::from_ref(&entry)).unwrap(),
            ["XADD", "x", "*", "a", "1", "b", "2"]
        );

        // Nothing is written for anything else.
        let invalid = |r: Result<Vec<&str>>| matches!(r, Err(AppError::Invalid(_)));
        assert!(invalid(args("k", &[])));
        assert!(invalid(args("k", &[hash("a", "1"), list("x")])));
        let again = edit(json!({ "op": "stringSet", "value": "w" }));
        assert!(invalid(args("k", &[string, again])));
        assert!(invalid(args("k", &[hash("a", "1"), entry])));
        assert!(invalid(args("z", &[zset("a", "1"), zset("b", "nan")])));
        assert!(invalid(args("z", &[zset("a", "")])));
        assert!(invalid(args("z", &[zset("a", " 1")])));
        assert!(invalid(args("k", &[edit(json!({ "op": "persist" }))])));
        assert!(invalid(args(
            "k",
            &[edit(
                json!({ "op": "hashSet", "field": "f", "value": "v", "oldField": "f" })
            )]
        )));
        assert!(invalid(args(
            "j",
            &[edit(json!({ "op": "jsonSet", "value": "{" }))]
        )));
    }

    #[test]
    fn checks_scores() {
        for ok in [
            "1", "-2.5", "inf", "+inf", "-inf", "0", "0e999", "1e308", "4.9e-324",
        ] {
            assert!(check_score(ok).is_ok(), "{ok}");
        }
        // Rust parses the last four as infinity or zero; the server refuses them.
        for bad in [
            "1,5", "abc", "nan", "", "1e999", "-1e999", "1e-999", "1e-324",
        ] {
            assert!(check_score(bad).is_err(), "{bad}");
        }
    }
}
