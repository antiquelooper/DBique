pub mod exec;
pub mod shell;
pub mod tools;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Bson, Document, doc};
use mongodb::options::{ClientOptions, Credential, Socks5Proxy, Tls, TlsOptions};
use mongodb::{Client, Collection, Database};
use serde::Serialize;
use serde_json::Value as Json;

use super::{
    CONNECT_TIMEOUT, Capped, FIELD_LIMIT, LIST_LIMIT, ObjectKind, ObjectNode, QueryResult,
    ROW_LIMIT, int_value, single_level, tls_ca_pem,
};
use crate::error::{AppError, Result};
use crate::store::Connection;
use shell::Statement;

/// Collections sampled for the AI prompt at most.
const SCHEMA_COLLECTION_LIMIT: usize = 100;
/// Documents sampled per collection to infer its fields.
const SAMPLE_SIZE: i32 = 100;

/// `proxy` is the port of an SSH tunnel's SOCKS5 listener on 127.0.0.1 (`Tunnel::open_socks`):
/// the driver then dials `conn`'s own host through it, and TLS checks the certificate against it.
pub async fn connect(
    conn: &Connection,
    password: Option<&str>,
    proxy: Option<u16>,
) -> Result<Client> {
    // Credentials are set on the options, never in the URI, so parse errors cannot echo them.
    let uri = if conn.srv {
        format!("mongodb+srv://{}/", conn.host)
    } else {
        format!("mongodb://{}:{}/", conn.host, conn.port)
    };
    let mut opts = ClientOptions::parse(uri)
        .await
        .map_err(AppError::mongo_connection)?;
    // The database the user was created in; `admin` unless the connection says otherwise.
    let source = conn
        .auth_database
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or("admin");
    if let Some(username) = &conn.username {
        opts.credential = Some(
            Credential::builder()
                .username(username.clone())
                .password(password.map(str::to_string))
                .source(source.to_string())
                .build(),
        );
    }
    if conn.tls {
        // The driver reads the file itself; reading it here first only reports a bad one early.
        let ca = tls_ca_pem(conn)?.and(conn.tls_ca_file.as_ref());
        // Under rustls this also stops the host name check: the driver has no separate switch.
        opts.tls = Some(Tls::Enabled(
            TlsOptions::builder()
                .ca_file_path(ca.map(std::path::PathBuf::from))
                .allow_invalid_certificates(conn.tls_skip_verify.then_some(true))
                .build(),
        ));
    }
    opts.app_name = Some("DBique".into());
    if let Some(port) = proxy {
        opts.socks5_proxy = Some(Socks5Proxy::builder().host("127.0.0.1").port(port).build());
    }
    // Behind an SSH tunnel only the tunnel's address is reachable, not the members the server
    // would name when asked about its replica set.
    if conn.ssh.is_some() {
        opts.direct_connection = Some(true);
    }
    opts.connect_timeout = Some(CONNECT_TIMEOUT);
    opts.server_selection_timeout = Some(CONNECT_TIMEOUT);
    let client = Client::with_options(opts).map_err(AppError::mongo_connection)?;
    ping(&client).await?;
    Ok(client)
}

/// Bounded by the client's server selection timeout, so a stopped server fails it in seconds.
pub(super) async fn ping(client: &Client) -> Result<()> {
    client
        .database("admin")
        .run_command(doc! { "ping": 1 })
        .await
        .map(drop)
        .map_err(AppError::mongo_connection)
}

pub async fn list_objects(client: &Client, path: &[String]) -> Result<Vec<ObjectNode>> {
    Ok(match single_level(path)? {
        None => client
            .list_database_names()
            .authorized_databases(true)
            .await
            .map_err(AppError::mongo)?
            .into_iter()
            .map(|name| ObjectNode {
                path: vec![name.clone()],
                name,
                kind: ObjectKind::Database,
                leaf: false,
                meta: None,
            })
            .collect(),
        Some(db) => {
            let mut names = client
                .database(db)
                .list_collection_names()
                .await
                .map_err(AppError::mongo)?;
            names.sort();
            names
                .into_iter()
                .map(|name| ObjectNode {
                    path: vec![db.to_string(), name.clone()],
                    name,
                    kind: ObjectKind::Collection,
                    leaf: true,
                    meta: None,
                })
                .collect()
        }
    })
}

/// Runs one statement, in the shell's syntax or as a JSON command document, whole up to the row
/// cap. Only the integration tests call this; the app goes through `exec::run_script`.
pub async fn execute(client: &Client, query: &str, db: Option<&str>) -> Result<QueryResult> {
    let statement = shell::parse(query)?;
    exec::run_statement(client, db, &statement, None, None)
        .await
        .map_err(|failed| failed.error)
}

/// Collection names plus the top-level field names of one sampled document each.
pub async fn schema_summary(client: &Client, db: Option<&str>) -> Result<String> {
    let Some(db) = db else {
        let names = client
            .list_database_names()
            .authorized_databases(true)
            .await
            .map_err(AppError::mongo)?;
        return Ok(format!("Databases: {}\n", names.join(", ")));
    };
    let database = client.database(db);
    let mut names = database
        .list_collection_names()
        .await
        .map_err(AppError::mongo)?;
    names.sort();
    let mut out = String::new();
    for name in names.into_iter().take(SCHEMA_COLLECTION_LIMIT) {
        // Field names only; the sampled values never leave this function.
        let fields = database
            .collection::<Document>(&name)
            .find_one(doc! {})
            .await
            .ok()
            .flatten()
            .map(|d| d.keys().cloned().collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        out.push_str(&format!("{name}: {fields}\n"));
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldInfo {
    /// Dot path from the document root; `[]` marks array elements, e.g. `items[].sku`.
    pub path: String,
    /// Sampled documents that have this path.
    pub docs: usize,
    /// BSON type names with the number of sampled documents that had that type at this path,
    /// most common first.
    pub types: Vec<(&'static str, usize)>,
}

#[derive(Debug)]
pub struct IndexInfo {
    pub name: String,
    /// Key spec as MongoDB prints it, e.g. `{ "userId": 1, "createdAt": -1 }`.
    pub keys: String,
    pub unique: bool,
}

#[derive(Debug)]
pub struct CollectionDescription {
    /// Documents the field statistics are based on.
    pub sampled: usize,
    pub fields: Capped<FieldInfo>,
    pub indexes: Vec<IndexInfo>,
}

pub async fn list_databases(client: &Client) -> Result<Vec<String>> {
    let mut names = client
        .list_database_names()
        .authorized_databases(true)
        .await
        .map_err(AppError::mongo)?;
    names.sort();
    Ok(names)
}

pub async fn list_collections(client: &Client, db: &str) -> Result<Capped<String>> {
    let mut names = client
        .database(db)
        .list_collection_names()
        .await
        .map_err(AppError::mongo)?;
    names.sort();
    Ok(Capped::new(names, LIST_LIMIT))
}

/// Field paths with BSON types from a random sample of documents, plus the indexes.
/// Sampled values are dropped as they are read and never leave this module.
pub async fn describe_collection(
    client: &Client,
    db: &str,
    collection: &str,
) -> Result<CollectionDescription> {
    let collection = client.database(db).collection::<Document>(collection);
    let (sampled, fields) = sample_fields(&collection, SAMPLE_SIZE, FIELD_LIMIT).await?;
    Ok(CollectionDescription {
        sampled,
        fields,
        indexes: list_index_info(&collection).await?,
    })
}

/// Field paths (at most `limit`) of up to `sample` random documents, with the number of
/// documents inspected. Values are dropped as they are read.
pub async fn sample_fields(
    collection: &Collection<Document>,
    sample: i32,
    limit: usize,
) -> Result<(usize, Capped<FieldInfo>)> {
    let mut tally = FieldTally::new(limit);
    let mut cursor = collection
        .aggregate([doc! { "$sample": { "size": sample } }])
        .allow_disk_use(true)
        .await
        .map_err(AppError::mongo)?;
    while cursor.advance().await.map_err(AppError::mongo)? {
        tally.add(&cursor.deserialize_current().map_err(AppError::mongo)?);
    }
    let sampled = tally.sampled;
    Ok((sampled, tally.finish()))
}

pub async fn list_index_info(collection: &Collection<Document>) -> Result<Vec<IndexInfo>> {
    let mut cursor = collection.list_indexes().await.map_err(AppError::mongo)?;
    let mut indexes = Vec::new();
    while cursor.advance().await.map_err(AppError::mongo)? {
        let model = cursor.deserialize_current().map_err(AppError::mongo)?;
        let options = model.options.unwrap_or_default();
        indexes.push(IndexInfo {
            name: options.name.unwrap_or_default(),
            keys: model.keys.to_string(),
            unique: options.unique == Some(true),
        });
    }
    Ok(indexes)
}

/// Counts, per field path and BSON type, how many sampled documents have it. Only names and
/// type names are kept, never values.
struct FieldTally {
    /// Distinct paths kept at most; later ones are dropped.
    limit: usize,
    sampled: usize,
    paths: BTreeMap<String, PathTally>,
    truncated: bool,
}

#[derive(Default)]
struct PathTally {
    docs: usize,
    types: BTreeMap<&'static str, usize>,
}

type Seen = BTreeMap<String, BTreeSet<&'static str>>;

impl FieldTally {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            sampled: 0,
            paths: BTreeMap::new(),
            truncated: false,
        }
    }

    fn add(&mut self, doc: &Document) {
        self.sampled += 1;
        // Collected per document first so a path repeated inside an array counts once.
        let mut seen = Seen::new();
        collect_fields(&mut seen, "", doc);
        for (path, types) in seen {
            // Past the cap, paths first met later are dropped (the kept ones are the
            // alphabetically first of the first documents), which keeps memory bounded.
            if self.paths.len() >= self.limit && !self.paths.contains_key(&path) {
                self.truncated = true;
                continue;
            }
            let tally = self.paths.entry(path).or_default();
            tally.docs += 1;
            for ty in types {
                *tally.types.entry(ty).or_default() += 1;
            }
        }
    }

    fn finish(self) -> Capped<FieldInfo> {
        let items = self
            .paths
            .into_iter()
            .map(|(path, tally)| {
                let mut types: Vec<_> = tally.types.into_iter().collect();
                // Stable, so equal counts stay in name order.
                types.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
                FieldInfo {
                    path,
                    docs: tally.docs,
                    types,
                }
            })
            .collect();
        Capped {
            items,
            truncated: self.truncated,
        }
    }
}

fn collect_fields(seen: &mut Seen, prefix: &str, doc: &Document) {
    for (key, value) in doc {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        collect_value(seen, &path, value);
    }
}

fn collect_value(seen: &mut Seen, path: &str, value: &Bson) {
    let ty = type_name(value);
    match seen.get_mut(path) {
        Some(types) => {
            types.insert(ty);
        }
        None => {
            seen.insert(path.to_owned(), BTreeSet::from([ty]));
        }
    }
    match value {
        Bson::Document(doc) => collect_fields(seen, path, doc),
        Bson::Array(items) => {
            let element = format!("{path}[]");
            for item in items {
                collect_value(seen, &element, item);
            }
        }
        _ => {}
    }
}

/// The names `$type` accepts, with UUID binaries told apart because ids are often UUIDs.
fn type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) => "javascript",
        Bson::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(b) if b.subtype == BinarySubtype::Uuid => "uuid",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::Undefined => "undefined",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

/// The command document of a statement written in the shell's syntax or as JSON. Statements that
/// are not one command (`use`, `show dbs`, `db.getName()`) are refused.
pub(crate) fn parse_command(query: &str) -> Result<Document> {
    match shell::parse(query)? {
        Statement::Command(command) => Ok(command),
        _ => Err(AppError::Invalid(
            "This statement is not a database command; use a find, aggregate or another command"
                .into(),
        )),
    }
}

/// The server's default first batch is 101 documents; ask for up to the row limit instead.
pub(crate) fn default_batch_size(name: &str, command: &mut Document) {
    let limit = ROW_LIMIT as i32;
    match name {
        "find" if !command.contains_key("batchSize") => {
            command.insert("batchSize", limit);
        }
        "aggregate" => {
            if !command.contains_key("cursor") {
                command.insert("cursor", doc! {});
            }
            if let Ok(cursor) = command.get_document_mut("cursor")
                && !cursor.contains_key("batchSize")
            {
                cursor.insert("batchSize", limit);
            }
        }
        _ => {}
    }
}

/// Frees the server-side cursor we will not iterate; failures only cost a server timeout.
pub(super) async fn kill_cursor(database: &Database, ns: &str, id: i64) {
    if let Some((_, collection)) = ns.split_once('.') {
        let _ = database
            .run_command(doc! { "killCursors": collection, "cursors": [id] })
            .await;
    }
}

/// A result of `docs`: each as canonical Extended JSON in `documents`, and `columns` the union of
/// their top-level keys in first-seen order. `rows` stays empty: the table is built from the
/// documents where it is read (`table_rows`, and the frontend's `mongoRows`), so a result crosses
/// IPC in one form.
pub(super) fn docs_to_result(docs: Vec<Document>) -> QueryResult {
    let mut columns = Vec::new();
    let mut seen = HashSet::new();
    for key in docs.iter().flat_map(Document::keys) {
        if seen.insert(key.as_str()) {
            columns.push(key.clone());
        }
    }
    QueryResult {
        columns,
        documents: Some(docs.into_iter().map(canonical).collect()),
        ..QueryResult::default()
    }
}

/// The flat table of a result's canonical `documents`: per column, the field as `bson_to_json`
/// gives it; a missing field is null.
pub fn table_rows(columns: &[String], documents: &[Json]) -> Vec<Vec<Json>> {
    documents
        .iter()
        .map(|doc| {
            columns
                .iter()
                .map(|c| doc.get(c).map_or(Json::Null, table_cell))
                .collect()
        })
        .collect()
}

/// A canonical field back through BSON, so the cell is exactly what the stored value gives.
fn table_cell(value: &Json) -> Json {
    Bson::try_from(value.clone()).map_or_else(|_| value.clone(), bson_to_json)
}

/// Canonical Extended JSON keeps every BSON type ($numberLong, $date, $binary…) distinguishable.
/// `insert`/`update`/`delete`/`findAndModify` report per-document failures and unmet write
/// concerns inside an `ok: 1` reply, which the driver does not turn into an error.
pub(crate) fn check_write_reply(reply: &Document) -> Result<()> {
    if let Ok(errors) = reply.get_array("writeErrors")
        && let Some(Bson::Document(first)) = errors.first()
    {
        let message = first.get_str("errmsg").unwrap_or("Write failed");
        return Err(AppError::Query(match errors.len() {
            1 => message.to_string(),
            n => format!("{message} ({n} write errors)"),
        }));
    }
    if let Ok(concern) = reply.get_document("writeConcernError") {
        let message = concern.get_str("errmsg").unwrap_or("Write concern not met");
        return Err(AppError::Query(message.to_string()));
    }
    Ok(())
}

pub(crate) fn canonical(doc: Document) -> Json {
    Bson::Document(doc).into_canonical_extjson()
}

/// Relaxed Extended JSON, except Int64 beyond 2^53 becomes a string like every other engine.
pub(crate) fn bson_to_json(value: Bson) -> Json {
    match value {
        Bson::Int64(i) => int_value(i.into()),
        Bson::Document(d) => {
            Json::Object(d.into_iter().map(|(k, v)| (k, bson_to_json(v))).collect())
        }
        Bson::Array(a) => Json::Array(a.into_iter().map(bson_to_json).collect()),
        other => other.into_relaxed_extjson(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::oid::ObjectId;
    use serde_json::json;

    #[test]
    fn columns_are_union_of_keys_in_first_seen_order() {
        let docs = vec![
            doc! { "_id": 1, "name": "a" },
            doc! { "_id": 2, "extra": true, "name": "b" },
            doc! { "big": 9_007_199_254_740_993_i64, "nested": { "z": 1, "a": 2 } },
        ];
        let result = docs_to_result(docs);
        assert!(result.rows.is_empty());
        let columns = result.columns;
        let rows = table_rows(&columns, result.documents.as_deref().unwrap());
        assert_eq!(columns, ["_id", "name", "extra", "big", "nested"]);
        assert_eq!(
            rows[0],
            [json!(1), json!("a"), json!(null), json!(null), json!(null)]
        );
        assert_eq!(
            rows[1],
            [json!(2), json!("b"), json!(true), json!(null), json!(null)]
        );
        assert_eq!(rows[2][3], json!("9007199254740993"));
        // Nested field order is preserved.
        assert_eq!(
            serde_json::to_string(&rows[2][4]).unwrap(),
            r#"{"z":1,"a":2}"#
        );
    }

    #[test]
    fn table_cells_of_canonical_documents_are_the_stored_values() {
        use mongodb::bson::{DateTime, Regex, Timestamp};
        let mut doc = sample();
        doc.extend(doc! {
            "small": 5_i64,
            "negBig": -9_007_199_254_740_993_i64,
            "edge": 9_007_199_254_740_992_i64,
            "whole": 2.0,
            "negZero": -0.0,
            "nan": f64::NAN,
            "inf": f64::NEG_INFINITY,
            "tiny": 5e-324,
            "before1970": DateTime::from_millis(-1),
            "after9999": DateTime::from_millis(253_402_300_800_000),
            "millis": DateTime::from_millis(1_704_164_645_120),
            "dec": Bson::Decimal128("1.50".parse().unwrap()),
            "ts": Timestamp { time: 7, increment: 3 },
            "re": Regex { pattern: "^a".into(), options: "mi".into() },
            "code": Bson::JavaScriptCode("x()".into()),
            "sym": Bson::Symbol("s".into()),
            "undef": Bson::Undefined,
            "min": Bson::MinKey,
            "max": Bson::MaxKey,
            "deep": [{ "n": 9_007_199_254_740_993_i64, "at": DateTime::from_millis(0) }],
        });
        let expected: Vec<Json> = doc.values().map(|v| bson_to_json(v.clone())).collect();
        let result = docs_to_result(vec![doc]);
        let rows = table_rows(&result.columns, result.documents.as_deref().unwrap());
        assert_eq!(rows, [expected]);
    }

    #[test]
    fn parses_extended_json_commands_in_order() {
        let cmd = parse_command(
            r#"{"find": "users", "filter": {"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}}}"#,
        )
        .unwrap();
        assert_eq!(cmd.keys().next().unwrap(), "find");
        assert!(matches!(
            cmd.get_document("filter").unwrap().get("_id"),
            Some(Bson::ObjectId(_))
        ));
        assert!(matches!(parse_command("[1]"), Err(AppError::Invalid(_))));
        // The shell's syntax gives the same command.
        assert_eq!(
            parse_command("db.users.find({name: 'a'})").unwrap(),
            parse_command(r#"{"find": "users", "filter": {"name": "a"}}"#).unwrap()
        );
        // Not a command: no database command to run.
        assert!(matches!(
            parse_command("use shop"),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            parse_command("not a query"),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn defaults_batch_size_without_overriding_user_choice() {
        let mut find = doc! { "find": "c" };
        default_batch_size("find", &mut find);
        assert_eq!(find.get_i32("batchSize").unwrap(), 1000);

        let mut agg = doc! { "aggregate": "c", "pipeline": [], "cursor": { "batchSize": 5 } };
        default_batch_size("aggregate", &mut agg);
        assert_eq!(
            agg.get_document("cursor")
                .unwrap()
                .get_i32("batchSize")
                .unwrap(),
            5
        );

        let mut agg = doc! { "aggregate": "c", "pipeline": [] };
        default_batch_size("aggregate", &mut agg);
        assert_eq!(
            agg.get_document("cursor")
                .unwrap()
                .get_i32("batchSize")
                .unwrap(),
            1000
        );
    }

    #[test]
    fn infers_paths_and_types_without_values() {
        let mut tally = FieldTally::new(FIELD_LIMIT);
        tally.add(&doc! {
            "_id": 1,
            "email": "secret@example.com",
            "profile": { "level": 3, "tags": ["vip", "beta"] },
            "items": [{ "sku": "W-1" }, { "sku": "W-2" }],
        });
        tally.add(&doc! {
            "_id": 2,
            "email": Bson::Null,
            "profile": { "level": 4.5 },
        });
        let fields = tally.finish();
        let got: Vec<_> = fields
            .items
            .iter()
            .map(|f| (f.path.as_str(), f.types.as_slice()))
            .collect();
        assert_eq!(
            got,
            [
                ("_id", &[("int", 2)][..]),
                ("email", &[("null", 1), ("string", 1)]),
                // Both elements of `tags` and `items` count as one document each.
                ("items", &[("array", 1)]),
                ("items[]", &[("object", 1)]),
                ("items[].sku", &[("string", 1)]),
                ("profile", &[("object", 2)]),
                ("profile.level", &[("double", 1), ("int", 1)]),
                ("profile.tags", &[("array", 1)]),
                ("profile.tags[]", &[("string", 1)]),
            ]
        );
        // `docs` counts documents that have the path, whatever the type mix.
        let docs: Vec<_> = fields.items.iter().map(|f| f.docs).collect();
        assert_eq!(docs, [2, 2, 1, 1, 1, 2, 2, 1, 1]);
        let dump = format!("{fields:?}");
        for value in ["secret@example.com", "vip", "W-1"] {
            assert!(!dump.contains(value), "{value} leaked");
        }
    }

    #[test]
    fn caps_distinct_paths() {
        let mut wide = Document::new();
        for i in 0..FIELD_LIMIT + 50 {
            wide.insert(format!("f{i:03}"), i as i32);
        }
        let mut tally = FieldTally::new(FIELD_LIMIT);
        tally.add(&wide);
        let fields = tally.finish();
        assert_eq!(fields.items.len(), FIELD_LIMIT);
        assert!(fields.truncated);
    }
    /// Texts the menus generate (src/components/menus/mongoQuery.ts, in the shell's syntax; the
    /// edit preview's `update`, `replace` and `del` are JSON), pasted from its output for one
    /// document. Each must parse as a command and mean what its menu item says; if the builders
    /// change, regenerate these.
    const GENERATED: &[(&str, &str)] = &[
        (
            "filter",
            r##"db.users.find({ "profile.level": 3 }).limit(100)"##,
        ),
        (
            "ne",
            r##"db.users.find({ name: { $ne: "Ann \"A\" Lee" } }).limit(100)"##,
        ),
        (
            "exists",
            r##"db.users.find({ "tags.0": { $exists: true } }).limit(100)"##,
        ),
        (
            "type",
            r##"db.users.find({ age: { $type: "int" } }).limit(100)"##,
        ),
        (
            "follow",
            r##"db.accounts.find({ _id: ObjectId("65a1b2c3d4e5f60718293a4b") }).limit(100)"##,
        ),
        (
            "sortFind",
            r##"db.users.find({ a: 1 }).sort({ age: -1 }).limit(100)"##,
        ),
        (
            "sortAgg",
            r##"db.users.aggregate([{ $match: { a: 1 } }, { $sort: { age: 1 } }])"##,
        ),
        (
            "byId",
            r##"db.users.find({ _id: ObjectId("65a1b2c3d4e5f60718293a4b") })"##,
        ),
        (
            "update",
            r##"{
  "update": "users",
  "updates": [
    {
      "q": {"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}},
      "u": {
        "$set": {
          "name": "Ann \"A\" Lee",
          "age": {"$numberInt": "31"},
          "big": {"$numberLong": "9007199254740993"},
          "score": {"$numberDouble": "1.5"},
          "at": {"$date": {"$numberLong": "1704164645000"}},
          "tags": ["x", "y"],
          "profile": {"level": {"$numberInt": "3"}, "ok": true, "none": null},
          "raw": {"$binary": {"base64": "AQID", "subType": "00"}}
        }
      }
    }
  ]
}"##,
        ),
        (
            "replace",
            r##"{
  "update": "users",
  "updates": [
    {
      "q": {"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}},
      "u": {
        "_id": {"$oid": "65a1b2c3d4e5f60718293a4b"},
        "name": "Ann \"A\" Lee",
        "age": {"$numberInt": "31"},
        "big": {"$numberLong": "9007199254740993"},
        "score": {"$numberDouble": "1.5"},
        "at": {"$date": {"$numberLong": "1704164645000"}},
        "tags": ["x", "y"],
        "profile": {"level": {"$numberInt": "3"}, "ok": true, "none": null},
        "raw": {"$binary": {"base64": "AQID", "subType": "00"}}
      }
    }
  ]
}"##,
        ),
        (
            "del",
            r##"{
  "delete": "users",
  "deletes": [{"q": {"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}}, "limit": 1}]
}"##,
        ),
        (
            "insert",
            r##"db.users.insertOne({
  name: "Ann \"A\" Lee",
  age: 31,
  big: NumberLong("9007199254740993"),
  score: 1.5,
  at: ISODate("2024-01-02T03:04:05.000Z"),
  tags: ["x", "y"],
  profile: { level: 3, ok: true, none: null },
  raw: BinData(0, "AQID")
})"##,
        ),
        (
            "tFind",
            r##"db.users.find({}, {}).sort({ _id: -1 }).limit(100)"##,
        ),
        (
            "tAgg",
            r##"db.users.aggregate([
  { $match: {} },
  { $group: { _id: "$field", count: { $sum: 1 } } },
  { $sort: { count: -1 } }
])"##,
        ),
        ("tIns", r##"db.users.insertOne({ field: "value" })"##),
        (
            "tUpd",
            r##"db.users.updateMany({ field: "value" }, { $set: { field: "new value" } })"##,
        ),
        ("tDel", r##"db.users.deleteMany({ field: "value" })"##),
    ];

    fn generated(name: &str) -> Document {
        let (_, text) = GENERATED.iter().find(|(n, _)| *n == name).unwrap();
        parse_command(text).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn sample() -> Document {
        doc! {
            "_id": ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap(),
            "name": "Ann \"A\" Lee",
            "age": 31,
            "big": 9_007_199_254_740_993_i64,
            "score": 1.5,
            "at": mongodb::bson::DateTime::from_millis(1_704_164_645_000),
            "tags": ["x", "y"],
            "profile": { "level": 3, "ok": true, "none": Bson::Null },
            "raw": Bson::Binary(mongodb::bson::Binary {
                subtype: BinarySubtype::Generic,
                bytes: vec![1, 2, 3],
            }),
        }
    }

    fn without_id(mut doc: Document) -> Document {
        doc.remove("_id");
        doc
    }

    #[test]
    fn the_sample_is_the_canonical_form_the_menus_were_given() {
        // The pasted queries embed this document as the result view shows it.
        assert_eq!(
            canonical(sample()),
            json!({
                "_id": { "$oid": "65a1b2c3d4e5f60718293a4b" },
                "name": "Ann \"A\" Lee",
                "age": { "$numberInt": "31" },
                "big": { "$numberLong": "9007199254740993" },
                "score": { "$numberDouble": "1.5" },
                "at": { "$date": { "$numberLong": "1704164645000" } },
                "tags": ["x", "y"],
                "profile": { "level": { "$numberInt": "3" }, "ok": true, "none": null },
                "raw": { "$binary": { "base64": "AQID", "subType": "00" } },
            })
        );
    }

    #[test]
    fn generated_commands_keep_the_command_name_first() {
        for (name, text) in GENERATED {
            let command = parse_command(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            let first = command.keys().next().unwrap().as_str();
            assert!(
                ["find", "aggregate", "update", "delete", "insert"].contains(&first),
                "{name}: {first}"
            );
        }
    }

    #[test]
    fn generated_filters_use_the_values_as_shown() {
        let filter = |name: &str| generated(name).get_document("filter").unwrap().clone();
        assert_eq!(filter("filter"), doc! { "profile.level": 3 });
        assert_eq!(filter("ne"), doc! { "name": { "$ne": "Ann \"A\" Lee" } });
        assert_eq!(filter("exists"), doc! { "tags.0": { "$exists": true } });
        assert_eq!(filter("type"), doc! { "age": { "$type": "int" } });
        assert_eq!(
            filter("follow"),
            doc! { "_id": ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap() }
        );
        let by_id = generated("byId");
        assert_eq!(by_id.get_str("find"), Ok("users"));
        assert_eq!(by_id.get_document("filter").unwrap(), &filter("follow"));
        assert_eq!(generated("filter").get_i32("limit"), Ok(100));

        let sorted = generated("sortFind");
        assert_eq!(sorted.get_document("sort").unwrap(), &doc! { "age": -1 });
        assert_eq!(sorted.get_document("filter").unwrap(), &doc! { "a": 1 });
        let agg = generated("sortAgg");
        let pipeline = agg.get_array("pipeline").unwrap();
        assert_eq!(pipeline[1], Bson::Document(doc! { "$sort": { "age": 1 } }));
        assert!(agg.get_document("cursor").unwrap().is_empty());
    }

    #[test]
    fn generated_writes_target_one_document_by_id_with_every_type_intact() {
        let id = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        let first = |name: &str, key: &str| {
            generated(name).get_array(key).unwrap()[0]
                .as_document()
                .unwrap()
                .clone()
        };

        let update = first("update", "updates");
        assert_eq!(update.get_document("q").unwrap(), &doc! { "_id": id });
        let set = update
            .get_document("u")
            .unwrap()
            .get_document("$set")
            .unwrap();
        assert_eq!(set, &without_id(sample()));

        let replace = first("replace", "updates");
        assert_eq!(replace.get_document("q").unwrap(), &doc! { "_id": id });
        assert_eq!(replace.get_document("u").unwrap(), &sample());

        let delete = first("del", "deletes");
        assert_eq!(delete.get_document("q").unwrap(), &doc! { "_id": id });
        assert_eq!(delete.get_i32("limit"), Ok(1));

        let insert = generated("insert");
        assert_eq!(
            insert.get_array("documents").unwrap()[0]
                .as_document()
                .unwrap(),
            &without_id(sample())
        );
    }

    #[test]
    fn generated_templates_parse_and_write_nothing_when_run_unedited() {
        let find = generated("tFind");
        assert_eq!(find.get_document("sort").unwrap(), &doc! { "_id": -1 });
        assert!(generated("tAgg").get_array("pipeline").unwrap().len() == 3);
        assert!(generated("tIns").get_array("documents").is_ok());
        // The filters match a field named "field" holding "value", not everything.
        let update = generated("tUpd");
        let q = update.get_array("updates").unwrap()[0]
            .as_document()
            .unwrap()
            .get_document("q")
            .unwrap()
            .clone();
        assert_eq!(q, doc! { "field": "value" });
        let delete = generated("tDel");
        let q = delete.get_array("deletes").unwrap()[0]
            .as_document()
            .unwrap()
            .get_document("q")
            .unwrap()
            .clone();
        assert_eq!(q, doc! { "field": "value" });
    }
}
