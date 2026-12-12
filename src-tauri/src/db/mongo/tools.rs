//! MongoDB tools behind the context menus: server and database administration, index and schema
//! inspection, validation rules, and collection copies. File import and export
//! live in `transfer`, applying the edits of a result in `edit`.

mod edit;
pub mod query_export;
mod transfer;
mod users;

use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Database};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub use self::edit::{DocumentEdit, EditReport, apply_edits, parse_document};
pub use self::transfer::{
    ExportFormat, ImportFormat, ImportReport, TransferReport, export_collection, export_database,
    import_file,
};
pub use self::users::{NewUser, create_user, create_user_preview, custom_roles};
use super::exec::{self, Job};
use super::{FieldInfo, bson_to_json, check_write_reply, sample_fields};
use crate::db::ROW_LIMIT;
use crate::error::{AppError, Result};

/// Databases the server owns; dropping them would break authentication or replication.
const SYSTEM_DATABASES: [&str; 3] = ["admin", "local", "config"];
/// Characters of a `currentOp` command shown in the table.
const COMMAND_CHARS: usize = 300;
/// Documents the schema panel samples by default and at most.
pub const SCHEMA_SAMPLE: u32 = 1000;
const SCHEMA_SAMPLE_MAX: u32 = 10_000;
/// Distinct field paths the schema panel lists at most.
const SCHEMA_PATH_LIMIT: usize = 2000;

pub fn validate_database_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.len() > 63
        || name.contains([
            '/', '\\', '.', ' ', '"', '$', '*', '<', '>', ':', '|', '?', '\0',
        ]);
    if bad {
        return Err(AppError::Invalid(format!(
            "\"{name}\" is not a valid database name: use at most 63 bytes and none of \
             space / \\ . \" $ * < > : | ?"
        )));
    }
    Ok(())
}

pub fn validate_collection_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 200 || name.contains(['$', '\0']) {
        return Err(AppError::Invalid(format!(
            "\"{name}\" is not a valid collection name: use at most 200 bytes and no $"
        )));
    }
    refuse_system(name)
}

async fn run(database: &Database, command: Document) -> Result<Document> {
    let reply = database
        .run_command(command)
        .await
        .map_err(AppError::mongo)?;
    check_write_reply(&reply)?;
    Ok(reply)
}

/// Parses an Extended JSON object typed by the user.
fn parse_object(text: &str, what: &str) -> Result<Document> {
    let json: Json = serde_json::from_str(text)
        .map_err(|e| AppError::Invalid(format!("{what} is not valid JSON: {e}")))?;
    match Bson::try_from(json).map_err(AppError::invalid)? {
        Bson::Document(doc) => Ok(doc),
        _ => Err(AppError::Invalid(format!("{what} must be a JSON object"))),
    }
}

fn number(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(i) => Some(i64::from(*i)),
        Bson::Int64(i) => Some(*i),
        Bson::Double(d) if d.is_finite() => Some(*d as i64),
        _ => None,
    }
}

fn float(value: &Bson) -> Option<f64> {
    match value {
        Bson::Int32(i) => Some(f64::from(*i)),
        Bson::Int64(i) => Some(*i as f64),
        Bson::Double(d) if d.is_finite() => Some(*d),
        _ => None,
    }
}

fn text(doc: &Document, key: &str) -> String {
    doc.get_str(key).unwrap_or_default().to_string()
}

fn flag(doc: &Document, key: &str) -> bool {
    doc.get_bool(key).unwrap_or(false)
}

fn json_doc(doc: &Document) -> Json {
    bson_to_json(Bson::Document(doc.clone()))
}

/// The documents of a command reply's `cursor.firstBatch`.
fn first_batch(reply: &Document) -> Vec<&Document> {
    reply
        .get_document("cursor")
        .and_then(|c| c.get_array("firstBatch"))
        .map(|batch| batch.iter().filter_map(Bson::as_document).collect())
        .unwrap_or_default()
}

// ---- Server status ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub version: String,
    /// `mongod` or `mongos`.
    pub process: String,
    pub host: String,
    pub uptime_secs: i64,
    pub storage_engine: Option<String>,
    /// Name/value pairs in display order; a counter the server does not report is left out.
    /// `current`, `available`, `active`.
    pub connections: Vec<(String, i64)>,
    /// Counters since the server started: the panel turns two samples into rates.
    pub opcounters: Vec<(String, i64)>,
    /// Megabytes: `resident`.
    pub memory: Vec<(String, i64)>,
    /// Bytes since the server started: `bytesIn`, `bytesOut`.
    pub network: Vec<(String, i64)>,
    /// Time and operation counts since the server started per kind (`reads`, `writes`,
    /// `commands`): two samples give the average latency in between.
    pub op_latencies: Vec<OpLatency>,
    /// Operations waiting for a lock: `readers`, `writers`.
    pub queued: Vec<(String, i64)>,
    /// Clients running operations: `readers`, `writers`.
    pub active_clients: Vec<(String, i64)>,
    /// WiredTiger only.
    pub cache: Option<CacheStatus>,
    /// Replica set members only.
    pub repl: Option<ReplStatus>,
}

#[derive(Debug, Serialize)]
pub struct OpLatency {
    pub name: String,
    /// Total microseconds of all operations of this kind.
    pub micros: i64,
    pub ops: i64,
}

/// WiredTiger cache, bytes.
#[derive(Debug, Serialize)]
pub struct CacheStatus {
    pub used: i64,
    pub max: i64,
    pub dirty: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplStatus {
    pub set: String,
    /// The queried member's state: `PRIMARY`, `SECONDARY`, ...
    pub state: String,
    pub members: i64,
    /// Seconds the slowest secondary is behind the primary; none without a primary.
    pub max_lag_secs: Option<i64>,
}

pub async fn server_status(client: &Client) -> Result<ServerStatus> {
    let admin = client.database("admin");
    let status = run(&admin, doc! { "serverStatus": 1 }).await?;
    // Only a replica set member has a `repl` section; asking a standalone would just fail.
    let repl = if status.get_document("repl").is_ok() {
        run(&admin, doc! { "replSetGetStatus": 1 })
            .await
            .ok()
            .and_then(|reply| repl_from(&reply))
    } else {
        None
    };
    Ok(status_from(&status, repl))
}

fn pick(doc: &Document, section: &str, keys: &[&str]) -> Vec<(String, i64)> {
    let Ok(section) = doc.get_document(section) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|key| Some((key.to_string(), number(section.get(key)?)?)))
        .collect()
}

fn status_from(status: &Document, repl: Option<ReplStatus>) -> ServerStatus {
    let lock = status.get_document("globalLock").ok();
    let from_lock = |section: &str| {
        lock.map(|l| pick(l, section, &["readers", "writers"]))
            .unwrap_or_default()
    };
    ServerStatus {
        version: text(status, "version"),
        process: text(status, "process"),
        host: text(status, "host"),
        uptime_secs: status.get("uptime").and_then(number).unwrap_or(0),
        storage_engine: status
            .get_document("storageEngine")
            .ok()
            .map(|e| text(e, "name"))
            .filter(|name| !name.is_empty()),
        connections: pick(status, "connections", &["current", "available", "active"]),
        opcounters: pick(
            status,
            "opcounters",
            &["insert", "query", "update", "delete", "getmore", "command"],
        ),
        memory: pick(status, "mem", &["resident"]),
        network: pick(status, "network", &["bytesIn", "bytesOut"]),
        op_latencies: ["reads", "writes", "commands"]
            .into_iter()
            .filter_map(|name| {
                let section = status.get_document("opLatencies").ok()?;
                let kind = section.get_document(name).ok()?;
                Some(OpLatency {
                    name: name.to_string(),
                    micros: number(kind.get("latency")?)?,
                    ops: number(kind.get("ops")?)?,
                })
            })
            .collect(),
        queued: from_lock("currentQueue"),
        active_clients: from_lock("activeClients"),
        cache: cache_from(status),
        repl,
    }
}

fn cache_from(status: &Document) -> Option<CacheStatus> {
    let cache = status
        .get_document("wiredTiger")
        .ok()?
        .get_document("cache")
        .ok()?;
    let bytes = |key: &str| number(cache.get(key)?);
    Some(CacheStatus {
        used: bytes("bytes currently in the cache")?,
        max: bytes("maximum bytes configured")?,
        dirty: bytes("tracked dirty bytes in the cache")?,
    })
}

/// `replSetGetStatus` as the panel's replica set card. Lag is the primary's last applied
/// operation time minus each secondary's.
fn repl_from(reply: &Document) -> Option<ReplStatus> {
    let members: Vec<&Document> = reply
        .get_array("members")
        .ok()?
        .iter()
        .filter_map(Bson::as_document)
        .collect();
    let me = members.iter().find(|m| flag(m, "self"))?;
    let optime = |m: &Document| {
        m.get_datetime("optimeDate")
            .ok()
            .map(|d| d.timestamp_millis())
    };
    let primary = members
        .iter()
        .find(|m| m.get_str("stateStr") == Ok("PRIMARY"))
        .and_then(|m| optime(m));
    let max_lag_secs = primary.and_then(|primary| {
        members
            .iter()
            .filter(|m| m.get_str("stateStr") == Ok("SECONDARY"))
            .filter_map(|m| optime(m))
            .map(|at| (primary - at).max(0) / 1000)
            .max()
    });
    Some(ReplStatus {
        set: text(reply, "set"),
        state: text(me, "stateStr"),
        members: members.len() as i64,
        max_lag_secs,
    })
}

/// What the server panel's header says about the machine.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    pub os: Option<String>,
    pub cores: Option<i64>,
    pub memory_mb: Option<i64>,
}

/// `hostInfo` needs its own privilege and never changes while the server runs, so it is asked
/// for once, apart from the status; none when the user may not run it.
pub async fn host_info(client: &Client) -> Option<HostInfo> {
    let info = run(&client.database("admin"), doc! { "hostInfo": 1 })
        .await
        .ok()?;
    Some(host_info_from(&info))
}

fn host_info_from(info: &Document) -> HostInfo {
    let system = info.get_document("system").ok();
    let os = info.get_document("os").ok().map(|o| {
        format!("{} {}", text(o, "name"), text(o, "version"))
            .trim()
            .to_string()
    });
    HostInfo {
        os: os.filter(|os| !os.is_empty()),
        cores: system.and_then(|s| s.get("numCores")).and_then(number),
        memory_mb: system.and_then(|s| s.get("memSizeMB")).and_then(number),
    }
}

// ---- Current operations ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpInfo {
    /// A number on a single server; a string like `shard:123` behind mongos.
    pub opid: Json,
    pub op: String,
    pub ns: String,
    pub active: bool,
    pub secs_running: Option<i64>,
    pub client: Option<String>,
    pub desc: Option<String>,
    pub app_name: Option<String>,
    pub waiting_for_lock: bool,
    pub plan_summary: Option<String>,
    /// The command as compact Extended JSON, cut for the table.
    pub command: Option<String>,
    /// The whole operation as indented Extended JSON, for copying.
    pub raw: String,
}

#[derive(Debug, Serialize)]
pub struct CurrentOps {
    pub ops: Vec<OpInfo>,
    pub truncated: bool,
}

/// `all` adds idle connections, idle sessions and system operations.
pub async fn current_ops(client: &Client, all: bool) -> Result<CurrentOps> {
    let mut command = doc! { "currentOp": 1 };
    if all {
        command.insert("$all", true);
    }
    let reply = run(&client.database("admin"), command).await?;
    let inprog = reply.get_array("inprog").map_err(AppError::query)?;
    let mut ops: Vec<OpInfo> = inprog
        .iter()
        .filter_map(Bson::as_document)
        .filter(|op| !is_own_op(op))
        .map(op_info)
        .collect();
    let truncated = ops.len() > ROW_LIMIT;
    ops.truncate(ROW_LIMIT);
    Ok(CurrentOps { ops, truncated })
}

/// The `currentOp` command that produced the list is always in it.
fn is_own_op(op: &Document) -> bool {
    op.get_document("command")
        .is_ok_and(|command| command.contains_key("currentOp"))
}

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn op_info(op: &Document) -> OpInfo {
    let opt = |key: &str| {
        op.get_str(key)
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    OpInfo {
        opid: op
            .get("opid")
            .map_or(Json::Null, |id| bson_to_json(id.clone())),
        op: text(op, "op"),
        ns: text(op, "ns"),
        active: flag(op, "active"),
        secs_running: op.get("secs_running").and_then(number).or_else(|| {
            op.get("microsecs_running")
                .and_then(number)
                .map(|us| us / 1_000_000)
        }),
        client: opt("client").or_else(|| opt("client_s")),
        desc: opt("desc"),
        app_name: opt("appName"),
        waiting_for_lock: flag(op, "waitingForLock"),
        plan_summary: opt("planSummary"),
        command: op
            .get_document("command")
            .ok()
            .map(|c| shorten(&json_doc(c).to_string(), COMMAND_CHARS)),
        raw: format!("{:#}", json_doc(op)),
    }
}

/// `op` is an `opid` from `current_ops`: a number or a string.
pub async fn kill_op(client: &Client, op: Json) -> Result<()> {
    let id = match Bson::try_from(op).map_err(AppError::invalid)? {
        id @ (Bson::Int32(_) | Bson::Int64(_) | Bson::String(_)) => id,
        _ => {
            return Err(AppError::Invalid(
                "An operation id is a number or a string".into(),
            ));
        }
    };
    run(&client.database("admin"), doc! { "killOp": 1, "op": id }).await?;
    Ok(())
}

// ---- Users ----

#[derive(Debug, Serialize, Deserialize)]
pub struct RoleRef {
    pub role: String,
    pub db: String,
}

#[derive(Debug, Serialize)]
pub struct MongoUser {
    pub user: String,
    pub db: String,
    pub roles: Vec<RoleRef>,
    pub mechanisms: Vec<String>,
}

/// Users defined in `db`. Credentials are never requested, so no hashes leave the server.
pub async fn users(client: &Client, db: &str) -> Result<Vec<MongoUser>> {
    let reply = run(&client.database(db), doc! { "usersInfo": 1 }).await?;
    let users = reply.get_array("users").map_err(AppError::query)?;
    Ok(users
        .iter()
        .filter_map(Bson::as_document)
        .filter_map(user_from)
        .collect())
}

fn user_from(user: &Document) -> Option<MongoUser> {
    let strings = |key: &str| -> Vec<String> {
        user.get_array(key)
            .map(|a| {
                a.iter()
                    .filter_map(Bson::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(MongoUser {
        user: user.get_str("user").ok()?.to_string(),
        db: text(user, "db"),
        roles: user
            .get_array("roles")
            .map(|roles| {
                roles
                    .iter()
                    .filter_map(Bson::as_document)
                    .map(|r| RoleRef {
                        role: text(r, "role"),
                        db: text(r, "db"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        mechanisms: strings("mechanisms"),
    })
}

// ---- Databases and collections ----

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionOptions {
    /// Bytes; makes the collection capped.
    pub capped_size: Option<u64>,
    /// Documents a capped collection holds at most.
    pub capped_max: Option<u64>,
    /// Extended JSON object; blank for none.
    pub validator: Option<String>,
}

pub fn create_command(name: &str, options: &CollectionOptions) -> Result<Document> {
    validate_collection_name(name)?;
    let mut command = doc! { "create": name };
    let to_i64 = |n: u64| i64::try_from(n).map_err(AppError::invalid);
    match (options.capped_size, options.capped_max) {
        (Some(0), _) => {
            return Err(AppError::Invalid("A capped size must be above zero".into()));
        }
        (Some(size), max) => {
            command.insert("capped", true);
            command.insert("size", to_i64(size)?);
            if let Some(max) = max {
                command.insert("max", to_i64(max)?);
            }
        }
        (None, Some(_)) => {
            return Err(AppError::Invalid(
                "A maximum document count needs a capped size".into(),
            ));
        }
        (None, None) => {}
    }
    if let Some(validator) = options
        .validator
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        command.insert("validator", parse_object(validator, "The validator")?);
    }
    Ok(command)
}

pub async fn create_collection(
    client: &Client,
    db: &str,
    name: &str,
    options: &CollectionOptions,
) -> Result<()> {
    let command = create_command(name, options)?;
    run(&client.database(db), command).await?;
    Ok(())
}

/// MongoDB makes a database when its first collection is created.
pub async fn create_database(client: &Client, db: &str, collection: &str) -> Result<()> {
    validate_database_name(db)?;
    create_collection(client, db, collection, &CollectionOptions::default()).await
}

pub async fn drop_database(client: &Client, db: &str) -> Result<()> {
    if SYSTEM_DATABASES.contains(&db) {
        return Err(AppError::Invalid(format!(
            "{db} is a system database and cannot be dropped here"
        )));
    }
    client.database(db).drop().await.map_err(AppError::mongo)
}

/// Dropping accepts any other name (even with a `$` or a long one); `system.*` is refused as
/// `admin.system.users` would take every user with it.
fn refuse_system(name: &str) -> Result<()> {
    if name.starts_with("system.") {
        return Err(AppError::Invalid(
            "Collection names starting with \"system.\" are reserved".into(),
        ));
    }
    Ok(())
}

pub async fn drop_collection(client: &Client, db: &str, collection: &str) -> Result<()> {
    refuse_system(collection)?;
    client
        .database(db)
        .collection::<Document>(collection)
        .drop()
        .await
        .map_err(AppError::mongo)
}

/// `delete` of every document, which unlike a drop keeps the indexes, validator and options.
fn empty_command(collection: &str) -> Document {
    doc! { "delete": collection, "deletes": [{ "q": {}, "limit": 0 }] }
}

/// Deletes every document and returns how many there were. `system.*` is refused: emptying
/// `admin.system.users` would delete every user.
pub async fn empty_collection(client: &Client, db: &str, collection: &str) -> Result<u64> {
    validate_collection_name(collection)?;
    let reply = run(&client.database(db), empty_command(collection)).await?;
    Ok(reply
        .get("n")
        .and_then(number)
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or(0))
}

/// Fails when `to` exists. Runs on `admin`, as `renameCollection` requires.
pub async fn rename_collection(client: &Client, db: &str, from: &str, to: &str) -> Result<()> {
    validate_collection_name(to)?;
    run(
        &client.database("admin"),
        doc! { "renameCollection": format!("{db}.{from}"), "to": format!("{db}.{to}") },
    )
    .await?;
    Ok(())
}

// ---- Stats ----

/// Ordered name/value pairs as the server names them; sizes are bytes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub entries: Vec<(String, f64)>,
    /// Collection stats only: bytes per index.
    pub index_sizes: Vec<(String, f64)>,
    /// Collection stats only.
    pub capped: bool,
}

fn pick_floats(doc: &Document, keys: &[&str]) -> Vec<(String, f64)> {
    keys.iter()
        .filter_map(|key| Some((key.to_string(), float(doc.get(key)?)?)))
        .collect()
}

pub async fn db_stats(client: &Client, db: &str) -> Result<Stats> {
    let reply = run(&client.database(db), doc! { "dbStats": 1 }).await?;
    Ok(Stats {
        entries: pick_floats(
            &reply,
            &[
                "collections",
                "views",
                "objects",
                "avgObjSize",
                "dataSize",
                "storageSize",
                "indexes",
                "indexSize",
                "totalSize",
            ],
        ),
        index_sizes: Vec::new(),
        capped: false,
    })
}

/// `$collStats` storage section of one collection (the first shard's when sharded).
async fn storage_stats(database: &Database, collection: &str) -> Result<Document> {
    let mut cursor = database
        .collection::<Document>(collection)
        .aggregate([doc! { "$collStats": { "storageStats": {} } }])
        .await
        .map_err(AppError::mongo)?;
    if !cursor.advance().await.map_err(AppError::mongo)? {
        return Err(AppError::NotFound(format!(
            "No statistics for {collection}"
        )));
    }
    let stats: Document = cursor.deserialize_current().map_err(AppError::mongo)?;
    stats
        .get_document("storageStats")
        .cloned()
        .map_err(AppError::query)
}

pub async fn collection_stats(client: &Client, db: &str, collection: &str) -> Result<Stats> {
    let stats = storage_stats(&client.database(db), collection).await?;
    Ok(Stats {
        entries: pick_floats(
            &stats,
            &[
                "count",
                "size",
                "avgObjSize",
                "storageSize",
                "freeStorageSize",
                "nindexes",
                "totalIndexSize",
                "totalSize",
            ],
        ),
        index_sizes: stats
            .get_document("indexSizes")
            .map(|sizes| {
                sizes
                    .iter()
                    .filter_map(|(name, size)| Some((name.clone(), float(size)?)))
                    .collect()
            })
            .unwrap_or_default(),
        capped: flag(&stats, "capped"),
    })
}

// ---- Indexes ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDetail {
    pub name: String,
    /// The key spec in order, e.g. `{"userId": 1, "createdAt": -1}`.
    pub keys: Json,
    pub unique: bool,
    pub sparse: bool,
    pub hidden: bool,
    pub ttl_seconds: Option<i64>,
    pub partial_filter: Option<Json>,
    pub size_bytes: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexSpec {
    /// Extended JSON object: field → 1, -1 or an index type like "text".
    pub keys: String,
    /// Blank derives the name MongoDB shell uses (`email_1`).
    pub name: Option<String>,
    pub unique: bool,
    pub sparse: bool,
    pub ttl_seconds: Option<i64>,
    pub partial_filter: Option<String>,
}

/// An index count is capped by the server (64), so one batch holds them all.
async fn index_specs(database: &Database, collection: &str) -> Result<Vec<Document>> {
    let reply = run(database, doc! { "listIndexes": collection }).await?;
    Ok(first_batch(&reply).into_iter().cloned().collect())
}

pub async fn list_indexes(client: &Client, db: &str, collection: &str) -> Result<Vec<IndexDetail>> {
    let database = client.database(db);
    let specs = index_specs(&database, collection).await?;
    // Sizes are a nicety: a view or a missing privilege must not hide the indexes.
    let stats = storage_stats(&database, collection).await.ok();
    let sizes = stats
        .as_ref()
        .and_then(|s| s.get_document("indexSizes").ok());
    Ok(specs
        .iter()
        .filter_map(|spec| index_detail(spec, sizes))
        .collect())
}

fn index_detail(spec: &Document, sizes: Option<&Document>) -> Option<IndexDetail> {
    let name = spec.get_str("name").ok()?;
    Some(IndexDetail {
        name: name.to_string(),
        keys: json_doc(spec.get_document("key").ok()?),
        unique: flag(spec, "unique") || name == "_id_",
        sparse: flag(spec, "sparse"),
        hidden: flag(spec, "hidden"),
        ttl_seconds: spec.get("expireAfterSeconds").and_then(number),
        partial_filter: spec
            .get_document("partialFilterExpression")
            .ok()
            .map(json_doc),
        size_bytes: sizes.and_then(|s| s.get(name)).and_then(number),
    })
}

/// The name part of one index key: 1 or -1 for an ordered index, or a type such as "text".
fn direction_text(value: &Bson) -> Option<String> {
    let ordered = |n: f64| (n == 1.0 || n == -1.0).then(|| format!("{n:.0}"));
    match value {
        Bson::Int32(i) => ordered(f64::from(*i)),
        Bson::Int64(i) => ordered(*i as f64),
        Bson::Double(d) => ordered(*d),
        Bson::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// The `createIndexes` command for `spec`, and the name the index gets.
pub fn index_command(collection: &str, spec: &IndexSpec) -> Result<(String, Document)> {
    let keys = parse_object(&spec.keys, "The index keys")?;
    if keys.is_empty() {
        return Err(AppError::Invalid("An index needs at least one key".into()));
    }
    let mut parts = Vec::new();
    for (field, direction) in &keys {
        let part = direction_text(direction).ok_or_else(|| {
            AppError::Invalid(format!(
                "Index key {field} must be 1, -1 or a type like \"text\" or \"2dsphere\""
            ))
        })?;
        parts.push(format!("{field}_{part}"));
    }
    let name = spec
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(|| parts.join("_"), str::to_string);
    let mut index = doc! { "key": keys, "name": &name };
    if spec.unique {
        index.insert("unique", true);
    }
    if spec.sparse {
        index.insert("sparse", true);
    }
    if let Some(seconds) = spec.ttl_seconds {
        if seconds < 0 {
            return Err(AppError::Invalid("A TTL cannot be negative".into()));
        }
        index.insert("expireAfterSeconds", seconds);
    }
    if let Some(filter) = spec
        .partial_filter
        .as_deref()
        .filter(|f| !f.trim().is_empty())
    {
        index.insert(
            "partialFilterExpression",
            parse_object(filter, "The partial filter")?,
        );
    }
    Ok((
        name,
        doc! { "createIndexes": collection, "indexes": [index] },
    ))
}

/// Returns the new index's name.
pub async fn create_index(
    client: &Client,
    db: &str,
    collection: &str,
    spec: &IndexSpec,
) -> Result<String> {
    let (name, command) = index_command(collection, spec)?;
    run(&client.database(db), command).await?;
    Ok(name)
}

pub async fn drop_index(client: &Client, db: &str, collection: &str, name: &str) -> Result<()> {
    if name == "_id_" {
        return Err(AppError::Invalid("The _id index cannot be dropped".into()));
    }
    run(
        &client.database(db),
        doc! { "dropIndexes": collection, "index": name },
    )
    .await?;
    Ok(())
}

// ---- Schema ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaAnalysis {
    /// Documents inspected; a path's share is its `docs` over this.
    pub sampled: usize,
    pub fields: Vec<FieldInfo>,
    /// More distinct paths than the list holds.
    pub truncated: bool,
}

/// Field paths and BSON types of a random sample. Values never leave the sampling loop.
pub async fn schema_analysis(
    client: &Client,
    db: &str,
    collection: &str,
    sample: Option<u32>,
) -> Result<SchemaAnalysis> {
    let size = sample.unwrap_or(SCHEMA_SAMPLE).clamp(1, SCHEMA_SAMPLE_MAX);
    let collection = client.database(db).collection::<Document>(collection);
    let (sampled, fields) = sample_fields(
        &collection,
        i32::try_from(size).map_err(AppError::invalid)?,
        SCHEMA_PATH_LIMIT,
    )
    .await?;
    Ok(SchemaAnalysis {
        sampled,
        fields: fields.items,
        truncated: fields.truncated,
    })
}

// ---- Validation rules ----

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    /// Indented Extended JSON; `{}` means no validator.
    pub validator: String,
    /// `off`, `moderate` or `strict`.
    pub level: String,
    /// `error` or `warn`.
    pub action: String,
}

/// The `listCollections` entry of one collection, if it exists.
async fn collection_spec(database: &Database, name: &str) -> Result<Option<Document>> {
    let reply = run(
        database,
        doc! { "listCollections": 1, "filter": { "name": name } },
    )
    .await?;
    Ok(first_batch(&reply).into_iter().next().cloned())
}

pub async fn get_validation(client: &Client, db: &str, collection: &str) -> Result<Validation> {
    let spec = collection_spec(&client.database(db), collection)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("{collection} does not exist")))?;
    let options = spec.get_document("options").cloned().unwrap_or_default();
    let validator = options
        .get_document("validator")
        .cloned()
        .unwrap_or_default();
    Ok(Validation {
        validator: format!("{:#}", json_doc(&validator)),
        level: options
            .get_str("validationLevel")
            .unwrap_or("strict")
            .into(),
        action: options
            .get_str("validationAction")
            .unwrap_or("error")
            .into(),
    })
}

pub fn collmod_command(collection: &str, validation: &Validation) -> Result<Document> {
    if !["off", "moderate", "strict"].contains(&validation.level.as_str()) {
        return Err(AppError::Invalid(
            "The validation level is off, moderate or strict".into(),
        ));
    }
    if !["error", "warn"].contains(&validation.action.as_str()) {
        return Err(AppError::Invalid(
            "The validation action is error or warn".into(),
        ));
    }
    let validator = match validation.validator.trim() {
        "" => Document::new(),
        text => parse_object(text, "The validator")?,
    };
    Ok(doc! {
        "collMod": collection,
        "validator": validator,
        "validationLevel": &validation.level,
        "validationAction": &validation.action,
    })
}

pub async fn set_validation(
    client: &Client,
    db: &str,
    collection: &str,
    validation: &Validation,
) -> Result<()> {
    let command = collmod_command(collection, validation)?;
    run(&client.database(db), command).await?;
    Ok(())
}

// ---- Duplicate ----

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateReport {
    pub documents: u64,
    pub indexes: usize,
}

/// Copies documents, indexes and create-time options (capped size, validator, collation) of a
/// collection into a new one. The copy runs on the server (`$merge`), so no document passes
/// through the app. A failed or cancelled copy removes the half-made target.
pub async fn duplicate_collection(
    client: &Client,
    db: &str,
    from: &str,
    to: &str,
    job: &Job,
) -> Result<DuplicateReport> {
    validate_collection_name(to)?;
    let database = client.database(db);
    let source = collection_spec(&database, from)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("{from} does not exist")))?;
    if source.get_str("type") == Ok("view") {
        return Err(AppError::Invalid("A view cannot be duplicated".into()));
    }
    if source.get_str("type") == Ok("timeseries") {
        return Err(AppError::Invalid(
            "A time-series collection cannot be duplicated".into(),
        ));
    }
    if collection_spec(&database, to).await?.is_some() {
        return Err(AppError::Invalid(format!("{to} already exists")));
    }
    let mut create = doc! { "create": to };
    if let Ok(options) = source.get_document("options") {
        create.extend(options.clone());
    }
    run(&database, create).await?;
    match job.finish(copy_into(&database, from, to, job).await) {
        Ok(report) => Ok(report),
        Err(e) => {
            // Best effort: the original error is the one worth reporting.
            let _ = database.collection::<Document>(to).drop().await;
            Err(e)
        }
    }
}

async fn copy_into(
    database: &Database,
    from: &str,
    to: &str,
    job: &Job,
) -> Result<DuplicateReport> {
    job.check()?;
    // Each step carries the request id, so `cancel` can kill the one the server is running.
    let tagged = |mut command: Document| {
        if let Some(tag) = job.tag() {
            exec::tag_command(&mut command, tag);
        }
        command
    };
    let merge = |when_matched: &str, bypass: bool| {
        tagged(doc! {
            "aggregate": from,
            "pipeline": [{ "$merge": {
                "into": to, "on": "_id", "whenMatched": when_matched, "whenNotMatched": "insert",
            } }],
            "cursor": {},
            "bypassDocumentValidation": bypass,
        })
    };
    // Bypassing validation needs more than readWrite, so it is asked for only when the copied
    // validator refuses documents the source already holds.
    let reply = match database.run_command(merge("fail", false)).await {
        // "replace" takes over the documents the first attempt already inserted.
        Err(e) if exec::error_code(&e) == Some(121) => database
            .run_command(merge("replace", true))
            .await
            .map_err(|e| match exec::error_code(&e) {
                Some(13) => AppError::Invalid(format!(
                    "Some documents in {from} do not pass its validator; copying them needs the \
                     bypassDocumentValidation privilege (the dbAdmin role)"
                )),
                _ => AppError::mongo(e),
            })?,
        other => other.map_err(AppError::mongo)?,
    };
    check_write_reply(&reply)?;
    job.check()?;
    let indexes: Vec<Document> = index_specs(database, from)
        .await?
        .into_iter()
        .filter(|spec| spec.get_str("name") != Ok("_id_"))
        .map(|mut spec| {
            // Server-assigned bookkeeping that createIndexes rejects or ignores.
            spec.remove("v");
            spec.remove("ns");
            spec
        })
        .collect();
    if !indexes.is_empty() {
        run(
            database,
            tagged(doc! { "createIndexes": to, "indexes": indexes.clone() }),
        )
        .await?;
    }
    let documents = database
        .collection::<Document>(to)
        .estimated_document_count()
        .await
        .map_err(AppError::mongo)?;
    Ok(DuplicateReport {
        documents,
        indexes: indexes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked() {
        assert!(validate_database_name("shop").is_ok());
        for bad in ["", "a b", "a.b", "a/b", "a$", "x".repeat(64).as_str()] {
            assert!(validate_database_name(bad).is_err(), "{bad:?}");
        }
        assert!(validate_collection_name("order.items").is_ok());
        for bad in ["", "a$b", "system.users"] {
            assert!(validate_collection_name(bad).is_err(), "{bad:?}");
        }
        assert!(refuse_system("system.users").is_err());
        assert!(refuse_system("a$b").is_ok());
    }

    #[test]
    fn write_replies_with_errors_fail() {
        assert!(check_write_reply(&doc! { "ok": 1, "n": 1 }).is_ok());
        let duplicate = doc! { "ok": 1, "n": 0, "writeErrors": [
            { "index": 0, "code": 11000, "errmsg": "E11000 duplicate key" },
            { "index": 1, "code": 11000, "errmsg": "second" },
        ] };
        let AppError::Query(message) = check_write_reply(&duplicate).unwrap_err() else {
            panic!("not a query error");
        };
        assert_eq!(message, "E11000 duplicate key (2 write errors)");
        let concern = doc! { "ok": 1, "writeConcernError": { "code": 64, "errmsg": "waiting for replication timed out" } };
        assert!(check_write_reply(&concern).is_err());
    }

    #[test]
    fn create_command_builds_capped_and_validated_collections() {
        let plain = create_command("c", &CollectionOptions::default()).unwrap();
        assert_eq!(plain, doc! { "create": "c" });

        let capped = create_command(
            "c",
            &CollectionOptions {
                capped_size: Some(1 << 20),
                capped_max: Some(100),
                validator: Some(r#"{"$jsonSchema": {"required": ["a"]}}"#.into()),
            },
        )
        .unwrap();
        assert_eq!(
            capped,
            doc! {
                "create": "c", "capped": true, "size": 1_048_576_i64, "max": 100_i64,
                "validator": { "$jsonSchema": { "required": ["a"] } },
            }
        );
        // The command name stays the first key.
        assert_eq!(capped.keys().next().unwrap(), "create");

        for bad in [
            CollectionOptions {
                capped_size: Some(0),
                ..Default::default()
            },
            CollectionOptions {
                capped_max: Some(5),
                ..Default::default()
            },
            CollectionOptions {
                validator: Some("[1]".into()),
                ..Default::default()
            },
        ] {
            assert!(create_command("c", &bad).is_err());
        }
        // A blank validator box means none.
        let blank = CollectionOptions {
            validator: Some("  ".into()),
            ..Default::default()
        };
        assert_eq!(create_command("c", &blank).unwrap(), doc! { "create": "c" });
    }

    #[test]
    fn emptying_deletes_every_document_and_refuses_system_collections() {
        let command = empty_command("c");
        assert_eq!(command.keys().next().unwrap(), "delete");
        assert_eq!(
            command,
            doc! { "delete": "c", "deletes": [{ "q": {}, "limit": 0 }] }
        );
        // No client is needed: the name is checked before the server is asked.
        let reason = validate_collection_name("system.users")
            .unwrap_err()
            .to_string();
        assert!(reason.contains("reserved"), "{reason}");
    }

    fn spec(keys: &str) -> IndexSpec {
        IndexSpec {
            keys: keys.into(),
            name: None,
            unique: false,
            sparse: false,
            ttl_seconds: None,
            partial_filter: None,
        }
    }

    #[test]
    fn index_command_names_and_options() {
        let (name, command) = index_command("users", &spec(r#"{"userId": 1, "at": -1}"#)).unwrap();
        assert_eq!(name, "userId_1_at_-1");
        assert_eq!(
            command,
            doc! {
                "createIndexes": "users",
                "indexes": [{ "key": { "userId": 1, "at": -1 }, "name": "userId_1_at_-1" }],
            }
        );

        let full = IndexSpec {
            name: Some(" by_email ".into()),
            unique: true,
            sparse: true,
            ttl_seconds: Some(3600),
            partial_filter: Some(r#"{"active": true}"#.into()),
            ..spec(r#"{"email": 1}"#)
        };
        let (name, command) = index_command("users", &full).unwrap();
        assert_eq!(name, "by_email");
        let index = &command.get_array("indexes").unwrap()[0];
        let index = index.as_document().unwrap();
        assert_eq!(index.get_bool("unique"), Ok(true));
        assert_eq!(index.get_bool("sparse"), Ok(true));
        assert_eq!(index.get_i64("expireAfterSeconds"), Ok(3600));
        assert_eq!(
            index.get_document("partialFilterExpression").unwrap(),
            &doc! { "active": true }
        );

        // Text, geo and hashed indexes name their type.
        let (name, _) = index_command("c", &spec(r#"{"bio": "text"}"#)).unwrap();
        assert_eq!(name, "bio_text");
        for bad in [
            "{}",
            "[1]",
            r#"{"a": true}"#,
            r#"{"a": ""}"#,
            r#"{"a": 2}"#,
            r#"{"a": 0}"#,
            r#"{"a": -1.5}"#,
            "nope",
        ] {
            assert!(index_command("c", &spec(bad)).is_err(), "{bad}");
        }
        let negative = IndexSpec {
            ttl_seconds: Some(-1),
            ..spec(r#"{"a": 1}"#)
        };
        assert!(index_command("c", &negative).is_err());
    }

    #[test]
    fn index_details_read_the_listing() {
        let spec = doc! {
            "v": 2, "key": { "email": 1 }, "name": "email_1", "unique": true,
            "expireAfterSeconds": 60, "partialFilterExpression": { "a": { "$gt": 1 } },
        };
        let sizes = doc! { "email_1": 4096, "_id_": 8192 };
        let detail = index_detail(&spec, Some(&sizes)).unwrap();
        assert_eq!(detail.keys, serde_json::json!({ "email": 1 }));
        assert!(detail.unique && !detail.sparse);
        assert_eq!(detail.ttl_seconds, Some(60));
        assert_eq!(detail.size_bytes, Some(4096));
        assert!(detail.partial_filter.is_some());

        // The _id index is always unique even though the server omits the flag.
        let id = doc! { "v": 2, "key": { "_id": 1 }, "name": "_id_" };
        assert!(index_detail(&id, None).unwrap().unique);
    }

    #[test]
    fn collmod_validates_level_and_action() {
        let validation = Validation {
            validator: r#"{"$jsonSchema": {"bsonType": "object"}}"#.into(),
            level: "moderate".into(),
            action: "warn".into(),
        };
        let command = collmod_command("c", &validation).unwrap();
        assert_eq!(command.keys().next().unwrap(), "collMod");
        assert_eq!(command.get_str("validationLevel"), Ok("moderate"));
        assert_eq!(command.get_str("validationAction"), Ok("warn"));

        let cleared = Validation {
            validator: " ".into(),
            ..validation
        };
        let command = collmod_command("c", &cleared).unwrap();
        assert!(command.get_document("validator").unwrap().is_empty());

        for (level, action) in [("loud", "warn"), ("off", "explode")] {
            let bad = Validation {
                validator: "{}".into(),
                level: level.into(),
                action: action.into(),
            };
            assert!(collmod_command("c", &bad).is_err());
        }
    }

    #[test]
    fn status_picks_known_counters() {
        let status = doc! {
            "version": "8.0.1", "process": "mongod", "host": "h:27017", "uptime": 12.5,
            "storageEngine": { "name": "wiredTiger" },
            "connections": { "current": 3, "available": 800_i64, "totalCreated": 9, "unknown": 1 },
            "opcounters": { "insert": 1, "query": 2 },
            "mem": { "resident": 100, "virtual": 2000 },
            "network": { "bytesIn": 10_i64, "bytesOut": 20_i64, "numRequests": 5 },
            "opLatencies": {
                "reads": { "latency": 3_000_i64, "ops": 2_i64 },
                "writes": { "latency": 500_i64, "ops": 1_i64 },
            },
            "globalLock": {
                "currentQueue": { "total": 3, "readers": 1, "writers": 2 },
                "activeClients": { "total": 4, "readers": 3, "writers": 1 },
            },
            "wiredTiger": { "cache": {
                "bytes currently in the cache": 1_000_i64,
                "maximum bytes configured": 4_000_i64,
                "tracked dirty bytes in the cache": 100_i64,
            } },
        };
        let out = status_from(&status, None);
        assert_eq!(out.version, "8.0.1");
        assert_eq!(out.uptime_secs, 12);
        assert_eq!(out.storage_engine.as_deref(), Some("wiredTiger"));
        // totalCreated and virtual memory are not shown, so they are not sent.
        assert_eq!(
            out.connections,
            [("current".to_string(), 3), ("available".to_string(), 800)]
        );
        assert_eq!(out.opcounters.len(), 2);
        assert_eq!(out.memory, [("resident".to_string(), 100)]);
        assert_eq!(
            out.network,
            [("bytesIn".to_string(), 10), ("bytesOut".to_string(), 20)]
        );
        // A kind the server does not report (transactions, here) is left out.
        let latencies: Vec<_> = out
            .op_latencies
            .iter()
            .map(|l| (&*l.name, l.micros, l.ops))
            .collect();
        assert_eq!(latencies, [("reads", 3_000, 2), ("writes", 500, 1)]);
        assert_eq!(
            out.queued,
            [("readers".to_string(), 1), ("writers".to_string(), 2)]
        );
        assert_eq!(
            out.active_clients,
            [("readers".to_string(), 3), ("writers".to_string(), 1)]
        );
        let cache = out.cache.unwrap();
        assert_eq!((cache.used, cache.max, cache.dirty), (1_000, 4_000, 100));
        assert!(out.repl.is_none());

        // Without the sections (mongos, other storage engines) the panel's cards just have no rows.
        let bare = status_from(&doc! { "version": "8.0.1" }, None);
        assert!(bare.cache.is_none() && bare.queued.is_empty() && bare.op_latencies.is_empty());
    }

    #[test]
    fn host_info_is_formatted_for_the_header() {
        let info = doc! {
            "system": { "hostname": "box", "cpuArch": "x86_64", "numCores": 8, "memSizeMB": 16000 },
            "os": { "name": "Ubuntu", "version": "24.04" },
        };
        let out = host_info_from(&info);
        assert_eq!(out.os.as_deref(), Some("Ubuntu 24.04"));
        assert_eq!((out.cores, out.memory_mb), (Some(8), Some(16_000)));
        let none = host_info_from(&doc! {});
        assert!(none.os.is_none() && none.cores.is_none() && none.memory_mb.is_none());
    }

    #[test]
    fn replica_set_lag_is_primary_minus_slowest_secondary() {
        use mongodb::bson::DateTime;
        let member = |name: &str, state: &str, secs: i64, me: bool| {
            let mut m = doc! {
                "name": name, "stateStr": state,
                "optimeDate": DateTime::from_millis(secs * 1000),
            };
            if me {
                m.insert("self", true);
            }
            m
        };
        let reply = doc! {
            "set": "rs0",
            "members": [
                member("a:1", "PRIMARY", 1_000, false),
                member("b:1", "SECONDARY", 998, true),
                member("c:1", "SECONDARY", 990, false),
                member("d:1", "ARBITER", 0, false),
            ],
        };
        let out = repl_from(&reply).unwrap();
        assert_eq!((out.set.as_str(), out.state.as_str()), ("rs0", "SECONDARY"));
        assert_eq!((out.members, out.max_lag_secs), (4, Some(10)));

        // No primary (an election): the members are listed, the lag is not known.
        let reply = doc! {
            "set": "rs0",
            "members": [member("b:1", "SECONDARY", 998, true), member("c:1", "SECONDARY", 990, false)],
        };
        assert_eq!(repl_from(&reply).unwrap().max_lag_secs, None);
        // A reply that does not say which member answered has nothing to show.
        assert!(repl_from(&doc! { "set": "rs0", "members": [] }).is_none());
    }

    #[test]
    fn current_op_rows_hide_nothing_the_server_sent() {
        let op = doc! {
            "opid": 4242, "op": "query", "ns": "shop.orders", "active": true,
            "microsecs_running": 3_500_000_i64, "client": "127.0.0.1:5000",
            "command": { "find": "orders", "filter": { "x": "y".repeat(400) } },
        };
        let info = op_info(&op);
        assert_eq!(info.opid, serde_json::json!(4242));
        assert_eq!(info.secs_running, Some(3));
        assert!(info.command.as_deref().unwrap().ends_with('…'));
        assert!(info.raw.contains("\"opid\": 4242"));
        assert!(!is_own_op(&op));
        assert!(is_own_op(
            &doc! { "command": { "currentOp": 1, "$all": false } }
        ));
        // Behind mongos ids are strings.
        assert_eq!(op_info(&doc! { "opid": "shardA:77" }).opid, "shardA:77");
    }

    #[test]
    fn users_are_listed_without_credentials() {
        let user = doc! {
            "user": "app", "db": "shop", "credentials": { "SCRAM-SHA-256": { "storedKey": "secret" } },
            "roles": [{ "role": "readWrite", "db": "shop" }], "mechanisms": ["SCRAM-SHA-256"],
        };
        let out = user_from(&user).unwrap();
        assert_eq!(out.roles[0].role, "readWrite");
        assert_eq!(out.mechanisms, ["SCRAM-SHA-256"]);
        assert!(!format!("{out:?}").contains("secret"));
    }

    #[test]
    fn long_text_is_cut_on_a_char_boundary() {
        assert_eq!(shorten("abc", 3), "abc");
        assert_eq!(shorten("가나다라", 2), "가나…");
    }
}
