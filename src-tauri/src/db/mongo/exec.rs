//! Running the editor's MongoDB text (-06, -07): a script of statements, one page of
//! a `find` or `aggregate`, the total of its documents, and stopping it. The frontend cuts the
//! editor text into statements; each one is read by `shell` into a command document and
//! runs through `runCommand`.
//!
//! A page is fetched by running the command again with `skip`/`limit` (an `aggregate` gets
//! `$skip`/`$limit` stages), not from a cursor, so pages are independent and the first one is
//! cheap. A query without an order of its own is sorted by `_id` so the pages neither overlap nor
//! skip documents while nothing changes. A pipeline that reshapes documents is not: the server
//! cannot move that sort before such a stage, so every page would run the whole pipeline, and
//! after `$unwind` an `_id` no longer names one document.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use mongodb::bson::{Bson, Document, doc};
use mongodb::error::ErrorKind;
use mongodb::{Client, Database};

use super::shell::{self, Statement};
use super::{canonical, check_write_reply, default_batch_size, docs_to_table, kill_cursor};
use crate::db::mysql::exec::{
    MAX_RESULT_SETS, ScriptOptions, ScriptResult, StatementOutcome, Status,
};
use crate::db::{MongoMeta, Paging, QueryResult, ROW_LIMIT, TotalKind, protect};
use crate::error::{AppError, Result};
use crate::store::Connection;

/// A count with a filter gives up after this long, and the total shows as `N+`.
const COUNT_TIMEOUT_MS: i64 = 5000;
/// `MaxTimeMSExpired`.
const TIME_LIMIT_CODE: i32 = 50;
/// `Interrupted` and `InterruptedAtShutdown`: what `killOp` makes an operation fail with.
const INTERRUPTED_CODES: [i32; 2] = [11601, 11600];
/// Commands the request id goes into as `comment`, so `cancel` can find their operation. Only
/// commands that take one on every supported server; the writes can only be stopped between
/// statements.
const COMMENTED: [&str; 8] = [
    "find",
    "aggregate",
    "count",
    "distinct",
    "insert",
    "update",
    "delete",
    "createIndexes",
];
/// Pipeline stages whose output order means something, so no sort is added after them.
const ORDERED_STAGES: [&str; 6] = [
    "$sort",
    "$geoNear",
    "$search",
    "$vectorSearch",
    "$sample",
    "$documents",
];
/// Stages the server cannot move a `$sort: {_id: 1}` in front of (so it would sort the whole
/// output for every page), or after which `_id` may repeat or be gone.
const RESHAPING_STAGES: [&str; 8] = [
    "$unwind",
    "$project",
    "$addFields",
    "$set",
    "$unset",
    "$replaceRoot",
    "$replaceWith",
    "$unionWith",
];

/// The runs in flight by request id (their "stop" flags), so `cancel` can find them.
#[derive(Default)]
pub struct Runs(Mutex<HashMap<String, Arc<AtomicBool>>>);

impl Runs {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        // The map stays consistent whatever a panicking holder did, so poisoning is ignored.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a run before it starts, so a `Stop` pressed early is not lost.
    fn start<'a>(&'a self, id: &'a str) -> Registered<'a> {
        let cancelled = Arc::new(AtomicBool::new(false));
        self.map().insert(id.to_string(), cancelled.clone());
        Registered {
            runs: self,
            id,
            cancelled,
        }
    }
}

struct Registered<'a> {
    runs: &'a Runs,
    id: &'a str,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let mut map = self.runs.map();
        // A newer run may have reused the id.
        if map
            .get(self.id)
            .is_some_and(|flag| Arc::ptr_eq(flag, &self.cancelled))
        {
            map.remove(self.id);
        }
    }
}

/// A statement that failed, and whether `Stop` was what ended it.
pub(super) struct Failed {
    pub(super) error: AppError,
    interrupted: bool,
}

impl From<AppError> for Failed {
    fn from(error: AppError) -> Self {
        Self {
            error,
            interrupted: false,
        }
    }
}

impl From<mongodb::error::Error> for Failed {
    fn from(e: mongodb::error::Error) -> Self {
        Self {
            interrupted: error_code(&e).is_some_and(|c| INTERRUPTED_CODES.contains(&c)),
            error: AppError::mongo(e),
        }
    }
}

pub(super) type Ran<T> = std::result::Result<T, Failed>;

pub(super) fn error_code(e: &mongodb::error::Error) -> Option<i32> {
    match e.kind.as_ref() {
        ErrorKind::Command(c) => Some(c.code),
        _ => None,
    }
}

/// Runs `statements` in order, stopping at the first failure unless `continue_on_error`. A
/// statement that fails is an outcome; the call fails only when nothing can run. `use <db>`
/// moves the following statements to that database. A read-only connection refuses a write
/// statement here, before it reaches the server.
pub async fn run_script(
    client: &Client,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    db: Option<&str>,
    statements: &[String],
    options: ScriptOptions,
) -> Result<ScriptResult> {
    let registered = runs.start(request_id);
    let cancelled = &registered.cancelled;
    // One extra document tells whether another page exists, and a page stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut db = db.map(str::to_string);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    for text in statements {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let started = Instant::now();
        let ran = run_text(client, conn, &mut db, text, request_id, options.page, size).await;
        let elapsed_ms = crate::db::elapsed_ms(started);
        let (outcome, go_on) = match ran {
            Ok(mut result) => {
                result.elapsed_ms = elapsed_ms;
                let rows = result.rows.len();
                let dropped = !result.columns.is_empty() && kept >= MAX_RESULT_SETS;
                if dropped {
                    result.rows.clear();
                    result.documents = None;
                } else if !result.columns.is_empty() {
                    kept += 1;
                }
                let outcome = StatementOutcome {
                    status: Status::Ok,
                    elapsed_ms,
                    result: Some(result),
                    rows,
                    dropped,
                    error: None,
                };
                (outcome, true)
            }
            Err(Failed { error, interrupted }) => {
                let interrupted = interrupted && cancelled.load(Ordering::SeqCst);
                let outcome = StatementOutcome {
                    status: if interrupted {
                        Status::Cancelled
                    } else {
                        Status::Error
                    },
                    elapsed_ms,
                    result: None,
                    rows: 0,
                    dropped: false,
                    error: (!interrupted).then_some(error),
                };
                (outcome, options.continue_on_error && !interrupted)
            }
        };
        outcomes.push(outcome);
        if !go_on {
            break;
        }
    }
    Ok(ScriptResult {
        outcomes,
        cancelled: cancelled.load(Ordering::SeqCst),
        rolled_back: false,
    })
}

/// One statement's text: read it, check it may run, run it as page `page` of `size`.
async fn run_text(
    client: &Client,
    conn: &Connection,
    db: &mut Option<String>,
    text: &str,
    request_id: &str,
    page: usize,
    size: usize,
) -> Ran<QueryResult> {
    let statement = shell::parse(text)?;
    if conn.read_only && protect::mongo_statement_writes(&statement) {
        return Err(protect::refused(conn).into());
    }
    if let Statement::Use(name) = &statement {
        *db = Some(name.clone());
    }
    run_statement(
        client,
        db.as_deref(),
        &statement,
        Some(request_id),
        Some((page, size)),
    )
    .await
}

/// Runs one statement. `paging` is `(page, size)` for a `find`/`aggregate` that comes back as a
/// page; `None` runs everything up to the row cap. `tag` goes into the command as its `comment`,
/// which is how `cancel` finds the operation.
pub(super) async fn run_statement(
    client: &Client,
    db: Option<&str>,
    statement: &Statement,
    tag: Option<&str>,
    paging: Option<(usize, usize)>,
) -> Ran<QueryResult> {
    let need_db = || {
        db.ok_or_else(|| {
            AppError::Invalid("Select a database to run the MongoDB command on".into())
        })
    };
    match statement {
        Statement::Use(name) => Ok(QueryResult {
            mongo: Some(MongoMeta {
                database: name.clone(),
                command: None,
                select: Some(name.clone()),
            }),
            ..QueryResult::default()
        }),
        Statement::DbName => {
            let name = need_db()?;
            Ok(documents_result(vec![doc! { "value": name }], name))
        }
        Statement::ShowDatabases => {
            let reply = client
                .database("admin")
                .run_command(doc! { "listDatabases": 1, "authorizedDatabases": true })
                .await?;
            let docs: Vec<Document> = reply
                .get_array("databases")
                .map(|list| {
                    list.iter()
                        .filter_map(|d| d.as_document().cloned())
                        .collect()
                })
                .unwrap_or_default();
            Ok(documents_result(docs, "admin"))
        }
        Statement::Command(command) => run_command(client, need_db()?, command, tag, paging).await,
    }
}

/// A result of plain documents, which is all `show dbs` and `db.getName()` return.
fn documents_result(docs: Vec<Document>, database: &str) -> QueryResult {
    let documents = docs.iter().map(canonical).collect();
    let (columns, rows) = docs_to_table(docs);
    QueryResult {
        columns,
        rows,
        documents: Some(documents),
        mongo: Some(MongoMeta {
            database: database.to_string(),
            command: None,
            select: None,
        }),
        ..QueryResult::default()
    }
}

async fn run_command(
    client: &Client,
    db: &str,
    command: &Document,
    tag: Option<&str>,
    paging: Option<(usize, usize)>,
) -> Ran<QueryResult> {
    let database = client.database(db);
    let name = command.keys().next().cloned().unwrap_or_default();
    let mut tagged = command.clone();
    if let Some(tag) = tag
        && COMMENTED.contains(&name.as_str())
        && !tagged.contains_key("comment")
    {
        tagged.insert("comment", tag);
    }
    // What the tools get to read is the user's command, not the page the server was asked for.
    let source = matches!(name.as_str(), "find" | "aggregate").then(|| canonical(command));
    let meta = MongoMeta {
        database: db.to_string(),
        command: source,
        select: None,
    };
    let paged = paging.and_then(|(page, size)| {
        page_command(&tagged, page, size).map(|query| (query, page, size))
    });
    let mut result = match paged {
        Some((query, page, size)) => run_page(&database, command, query, page, size).await?,
        None => run_unpaged(&database, &name, tagged).await?,
    };
    result.mongo = Some(meta);
    Ok(result)
}

/// The command as it is, up to the row cap: any command that is not a `find`/`aggregate` page.
async fn run_unpaged(database: &Database, name: &str, mut command: Document) -> Ran<QueryResult> {
    default_batch_size(name, &mut command);
    let mut reply = database.run_command(command).await?;
    check_write_reply(&reply)?;

    if let Ok(cursor) = reply.get_document_mut("cursor")
        && let Some(Bson::Array(batch)) = cursor.remove("firstBatch")
    {
        let cursor_id = cursor.get_i64("id").unwrap_or(0);
        if cursor_id != 0 {
            kill_cursor(
                database,
                cursor.get_str("ns").unwrap_or_default(),
                cursor_id,
            )
            .await;
        }
        let truncated = cursor_id != 0 || batch.len() > ROW_LIMIT;
        let docs: Vec<Document> = batch
            .into_iter()
            .take(ROW_LIMIT)
            .map(|d| match d {
                Bson::Document(d) => d,
                other => doc! { "value": other },
            })
            .collect();
        let documents = docs.iter().map(canonical).collect();
        let (columns, rows) = docs_to_table(docs);
        return Ok(QueryResult {
            columns,
            rows,
            truncated,
            documents: Some(documents),
            ..QueryResult::default()
        });
    }

    let affected = match name {
        "insert" | "update" | "delete" => {
            reply.get_i32("n").ok().and_then(|n| u64::try_from(n).ok())
        }
        _ => None,
    };
    let documents = Some(vec![canonical(&reply)]);
    let (columns, rows) = docs_to_table([reply]);
    Ok(QueryResult {
        columns,
        rows,
        affected,
        documents,
        ..QueryResult::default()
    })
}

// ---- Pages ----

/// A `find`/`aggregate` turned into the request for one page.
#[derive(Debug, PartialEq)]
pub(crate) struct PageQuery {
    /// The command to send.
    pub command: Document,
    /// Documents asked for: a page and one more (to know whether there is a next page), fewer
    /// when the query's own `limit` ends first. 0: the page lies beyond that limit, nothing to ask.
    pub ask: usize,
    /// Documents of the query's result that come before this page.
    pub offset: u64,
}

fn whole(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(n) => Some(i64::from(*n)),
        Bson::Int64(n) => Some(*n),
        Bson::Double(d) if d.fract() == 0.0 => Some(*d as i64),
        _ => None,
    }
}

/// Page `page` of `size` documents of `command`, or `None` when the command is not paged: not a
/// `find`/`aggregate`, an `explain`ed aggregate, or a pipeline that writes (`$out`, `$merge`).
///
/// A `find` keeps its own `skip` and `limit`: the pages are slices of what it would return. An
/// `aggregate` gets `$skip` and `$limit` stages after its pipeline.
pub(crate) fn page_command(command: &Document, page: usize, size: usize) -> Option<PageQuery> {
    let offset = page.saturating_mul(size) as u64;
    let want = size as u64 + 1;
    let mut command = command.clone();
    match command.keys().next().map(String::as_str)? {
        "find" => {
            let skip = command.get("skip").and_then(whole).filter(|n| *n > 0);
            let limit = command.get("limit").and_then(whole).filter(|n| *n > 0);
            let ask = match limit {
                Some(limit) => (limit as u64).saturating_sub(offset).min(want),
                None => want,
            };
            if needs_default_sort(&command) {
                command.insert("sort", doc! { "_id": 1 });
            }
            let start = skip.unwrap_or(0) as u64 + offset;
            if start > 0 {
                command.insert("skip", start as i64);
            } else {
                command.remove("skip");
            }
            command.insert("limit", ask as i64);
            command.insert("batchSize", ask as i64);
            Some(PageQuery {
                command,
                ask: ask as usize,
                offset,
            })
        }
        "aggregate" => {
            if command.contains_key("explain") {
                return None;
            }
            let mut pipeline = command.get_array("pipeline").ok()?.clone();
            if protect::pipeline_writes(&pipeline) {
                return None;
            }
            if needs_default_pipeline_sort(&command, &pipeline) {
                pipeline.push(Bson::Document(doc! { "$sort": { "_id": 1 } }));
            }
            if offset > 0 {
                pipeline.push(Bson::Document(doc! { "$skip": offset as i64 }));
            }
            pipeline.push(Bson::Document(doc! { "$limit": want as i64 }));
            command.insert("pipeline", pipeline);
            let mut cursor = command.get_document("cursor").cloned().unwrap_or_default();
            cursor.insert("batchSize", want as i64);
            command.insert("cursor", cursor);
            Some(PageQuery {
                command,
                ask: want as usize,
                offset,
            })
        }
        _ => None,
    }
}

/// The name of a pipeline stage: its first key.
fn stage_name(stage: &Bson) -> Option<&str> {
    stage
        .as_document()
        .and_then(|d| d.keys().next())
        .map(String::as_str)
}

/// Whether a paged `find` gets `{_id: 1}` as its sort. Each page is a query of its own, and
/// without an order the server may return the documents differently each time, so pages could
/// overlap or miss some. A sort of the user's own is kept exactly as given so an index can serve
/// it; on a field with ties the pages may overlap at the ties, but that is the order asked for.
/// Nothing is added where the order already means something: nearest first for
/// `$near`/`$nearSphere`, storage order for a `$natural` hint.
fn needs_default_sort(find: &Document) -> bool {
    let sorted = match find.get("sort") {
        Some(Bson::Document(sort)) => !sort.is_empty(),
        other => other.is_some(),
    };
    !sorted && !natural_hint(find) && !find.get("filter").is_some_and(uses_near)
}

/// Whether a paged `aggregate` gets `$sort: {_id: 1}` as its last stage, as a `find` does (see
/// `needs_default_sort`). A pipeline that orders its output keeps its order as written, and one
/// that reshapes documents keeps its own (see `RESHAPING_STAGES`).
fn needs_default_pipeline_sort(command: &Document, pipeline: &[Bson]) -> bool {
    !natural_hint(command)
        && !pipeline.iter().any(|s| {
            stage_name(s)
                .is_some_and(|n| ORDERED_STAGES.contains(&n) || RESHAPING_STAGES.contains(&n))
        })
}

/// Whether the command is hinted to storage order.
fn natural_hint(command: &Document) -> bool {
    command
        .get_document("hint")
        .is_ok_and(|hint| hint.contains_key("$natural"))
}

/// Whether a filter uses `$near` or `$nearSphere`, at any depth.
fn uses_near(filter: &Bson) -> bool {
    match filter {
        Bson::Document(d) => d
            .iter()
            .any(|(k, v)| k == "$near" || k == "$nearSphere" || uses_near(v)),
        Bson::Array(items) => items.iter().any(uses_near),
        _ => false,
    }
}

async fn run_page(
    database: &Database,
    user_command: &Document,
    query: PageQuery,
    page: usize,
    size: usize,
) -> Ran<QueryResult> {
    let mut docs = if query.ask == 0 {
        Vec::new()
    } else {
        fetch(database, query.command, query.ask).await?
    };
    let has_more = docs.len() > size;
    docs.truncate(size);
    let shown = docs.len() as u64;
    let end = query.offset + shown;
    // The last page knows the total (an empty page far past the end does not); the first page
    // of a `find` asks the server, later pages keep what the first one found.
    let (total, total_kind) = if !has_more {
        ((page == 0 || shown > 0).then_some(end), TotalKind::Exact)
    } else if page == 0 {
        match count_find(database, user_command, end).await {
            Some((total, kind)) => (Some(total), kind),
            None => (None, TotalKind::Exact),
        }
    } else {
        (None, TotalKind::Exact)
    };
    let documents = docs.iter().map(canonical).collect();
    let (columns, rows) = docs_to_table(docs);
    Ok(QueryResult {
        columns,
        rows,
        documents: Some(documents),
        paging: Some(Paging {
            page,
            page_size: size,
            has_more,
            total,
            total_kind,
        }),
        ..QueryResult::default()
    })
}

/// The first batch of `command` and, while it is short of `want` (a batch holds at most 16 MiB),
/// more batches; the cursor is closed afterwards.
async fn fetch(database: &Database, command: Document, want: usize) -> Ran<Vec<Document>> {
    let mut reply = database.run_command(command).await?;
    let Ok(cursor) = reply.get_document_mut("cursor") else {
        return Err(AppError::Query("The server returned no cursor".into()).into());
    };
    let mut id = cursor.get_i64("id").unwrap_or(0);
    let ns = cursor.get_str("ns").unwrap_or_default().to_string();
    let mut docs = take_batch(cursor, "firstBatch");
    while docs.len() < want && id != 0 {
        let Some((_, collection)) = ns.split_once('.') else {
            break;
        };
        let mut more = database
            .run_command(doc! {
                "getMore": id,
                "collection": collection,
                "batchSize": (want - docs.len()) as i64,
            })
            .await?;
        let Ok(cursor) = more.get_document_mut("cursor") else {
            break;
        };
        id = cursor.get_i64("id").unwrap_or(0);
        docs.extend(take_batch(cursor, "nextBatch"));
    }
    if id != 0 {
        kill_cursor(database, &ns, id).await;
    }
    docs.truncate(want);
    Ok(docs)
}

fn take_batch(cursor: &mut Document, key: &str) -> Vec<Document> {
    match cursor.remove(key) {
        Some(Bson::Array(batch)) => batch
            .into_iter()
            .map(|d| match d {
                Bson::Document(d) => d,
                other => doc! { "value": other },
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ---- Totals ----

/// How many documents a `find` returns in all, given that at least `seen` exist.
/// Without a filter, `skip` or `limit` the collection's metadata answers at once (`~N`); with
/// them the documents are counted, for at most 5 s (`N+` when that is not enough). A count that
/// fails for another reason gives no total: the page is what matters.
async fn count_find(
    database: &Database,
    command: &Document,
    seen: u64,
) -> Option<(u64, TotalKind)> {
    let collection = command.get_str("find").ok()?;
    let filter = command
        .get_document("filter")
        .ok()
        .filter(|f| !f.is_empty());
    let skip = command.get("skip").and_then(whole).filter(|n| *n > 0);
    let limit = command.get("limit").and_then(whole).filter(|n| *n > 0);
    if filter.is_none() && skip.is_none() && limit.is_none() {
        let reply = database
            .run_command(doc! { "count": collection })
            .await
            .ok()?;
        let n = reply.get("n").and_then(whole)?;
        return Some(((n.max(0) as u64).max(seen), TotalKind::Estimate));
    }
    // What `countDocuments` runs: it counts the documents rather than trusting the metadata.
    let mut pipeline = vec![Bson::Document(
        doc! { "$match": filter.cloned().unwrap_or_default() },
    )];
    if let Some(skip) = skip {
        pipeline.push(Bson::Document(doc! { "$skip": skip }));
    }
    if let Some(limit) = limit {
        pipeline.push(Bson::Document(doc! { "$limit": limit }));
    }
    pipeline.push(Bson::Document(
        doc! { "$group": { "_id": 1, "n": { "$sum": 1 } } },
    ));
    let mut count = doc! {
        "aggregate": collection,
        "pipeline": pipeline,
        "cursor": {},
        "maxTimeMS": COUNT_TIMEOUT_MS,
    };
    for key in ["hint", "collation"] {
        if let Some(value) = command.get(key) {
            count.insert(key, value.clone());
        }
    }
    match database.run_command(count).await {
        Ok(reply) => {
            let n = reply
                .get_document("cursor")
                .ok()
                .and_then(|c| c.get_array("firstBatch").ok())
                .and_then(|batch| batch.first())
                .and_then(Bson::as_document)
                .and_then(|d| d.get("n"))
                .and_then(whole)
                .unwrap_or(0);
            Some(((n.max(0) as u64).max(seen), TotalKind::Exact))
        }
        Err(e) if error_code(&e) == Some(TIME_LIMIT_CODE) => Some((seen, TotalKind::AtLeast)),
        Err(_) => None,
    }
}

// ---- Stopping ----

/// Stops what `request_id` runs: ends the script after the current statement and kills the
/// statement's operation, found by the `comment` it was tagged with. `false`: nothing runs under
/// that id (it just finished). Works on a read-only connection: it only stops what the user ran.
pub async fn cancel(client: &Client, runs: &Runs, request_id: &str) -> Result<bool> {
    let Some(flag) = runs.map().get(request_id).cloned() else {
        return Ok(false);
    };
    flag.store(true, Ordering::SeqCst);
    let admin = client.database("admin");
    let mut reply = admin
        .run_command(doc! {
            "aggregate": 1,
            "pipeline": [
                { "$currentOp": {} },
                { "$match": { "command.comment": request_id } },
                { "$project": { "opid": 1 } },
            ],
            "cursor": {},
            "maxTimeMS": COUNT_TIMEOUT_MS,
        })
        .await
        .map_err(AppError::mongo)?;
    let ops = reply
        .get_document_mut("cursor")
        .map(|c| take_batch(c, "firstBatch"))
        .unwrap_or_default();
    for op in ops {
        if let Some(id) = op.get("opid") {
            admin
                .run_command(doc! { "killOp": 1, "op": id.clone() })
                .await
                .map_err(AppError::mongo)?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(command: Document, page: usize, size: usize) -> PageQuery {
        page_command(&command, page, size).expect("a paged command")
    }

    #[test]
    fn find_pages_ask_for_one_more_document_in_a_stable_order() {
        let q = page(doc! { "find": "c", "filter": { "a": 1 } }, 0, 100);
        assert_eq!(q.ask, 101);
        assert_eq!(q.offset, 0);
        assert_eq!(
            q.command,
            doc! {
                "find": "c", "filter": { "a": 1 },
                "sort": { "_id": 1 }, "limit": 101_i64, "batchSize": 101_i64,
            }
        );
        let q = page(doc! { "find": "c", "filter": {} }, 3, 50);
        assert_eq!(q.offset, 150);
        assert_eq!(q.command.get_i64("skip"), Ok(150));
        assert_eq!(q.command.get_i64("limit"), Ok(51));
    }

    #[test]
    fn only_a_find_without_an_order_of_its_own_gets_the_id_order() {
        let sort = |find: Document| page(find, 0, 10).command.get_document("sort").ok().cloned();
        // The user's sort runs as given, so an index on it can serve the page.
        assert_eq!(
            sort(doc! { "find": "c", "sort": { "ts": -1 } }),
            Some(doc! { "ts": -1 })
        );
        assert_eq!(
            sort(doc! { "find": "c", "sort": { "$natural": -1 } }),
            Some(doc! { "$natural": -1 })
        );
        assert_eq!(sort(doc! { "find": "c" }), Some(doc! { "_id": 1 }));
        assert_eq!(
            sort(doc! { "find": "c", "sort": {} }),
            Some(doc! { "_id": 1 })
        );
        // Nearest first and storage order are orders already.
        assert_eq!(
            sort(doc! { "find": "c", "filter": { "loc": { "$near": [0, 0] } } }),
            None
        );
        assert_eq!(
            sort(doc! { "find": "c", "filter": { "$and": [
                { "a": 1 },
                { "loc": { "$nearSphere": { "$geometry": { "type": "Point", "coordinates": [0, 0] } } } },
            ] } }),
            None
        );
        assert_eq!(sort(doc! { "find": "c", "hint": { "$natural": 1 } }), None);
    }

    #[test]
    fn a_find_pages_within_its_own_skip_and_limit() {
        // limit 250, pages of 100: 100, 100, 50 — and the last page asks for no more than 50.
        let find = doc! { "find": "c", "skip": 7, "limit": 250 };
        let q = page(find.clone(), 0, 100);
        assert_eq!((q.ask, q.command.get_i64("skip")), (101, Ok(7)));
        let q = page(find.clone(), 2, 100);
        assert_eq!((q.ask, q.offset), (50, 200));
        assert_eq!(q.command.get_i64("skip"), Ok(207));
        assert_eq!(q.command.get_i64("limit"), Ok(50));
        // A limit that ends on a page boundary has no next page; beyond it there is nothing to ask.
        assert_eq!(page(doc! { "find": "c", "limit": 100 }, 0, 100).ask, 100);
        assert_eq!(page(doc! { "find": "c", "limit": 100 }, 1, 100).ask, 0);
        // limit 0 means no limit, skip 0 is not sent.
        let q = page(doc! { "find": "c", "limit": 0, "skip": 0 }, 0, 10);
        assert_eq!(q.ask, 11);
        assert!(!q.command.contains_key("skip"));
    }

    #[test]
    fn aggregate_pages_append_skip_and_limit_stages() {
        let q = page(
            doc! { "aggregate": "c", "pipeline": [{ "$match": { "a": 1 } }], "cursor": {} },
            2,
            50,
        );
        assert_eq!(q.ask, 51);
        assert_eq!(
            q.command.get_array("pipeline").unwrap(),
            &vec![
                Bson::Document(doc! { "$match": { "a": 1 } }),
                Bson::Document(doc! { "$sort": { "_id": 1 } }),
                Bson::Document(doc! { "$skip": 100_i64 }),
                Bson::Document(doc! { "$limit": 51_i64 }),
            ]
        );
        assert_eq!(
            q.command
                .get_document("cursor")
                .unwrap()
                .get_i64("batchSize"),
            Ok(51)
        );
        // A trailing $sort is the user's order, kept as it is.
        let q = page(
            doc! { "aggregate": "c", "pipeline": [{ "$sort": { "n": -1 } }], "cursor": {} },
            0,
            10,
        );
        assert_eq!(
            q.command.get_array("pipeline").unwrap(),
            &vec![
                Bson::Document(doc! { "$sort": { "n": -1 } }),
                Bson::Document(doc! { "$limit": 11_i64 }),
            ]
        );
        let q = page(
            doc! { "aggregate": "c", "pipeline": [{ "$sort": { "n": -1 } }, { "$limit": 5 }], "cursor": {} },
            0,
            10,
        );
        assert_eq!(q.command.get_array("pipeline").unwrap().len(), 3);
        // Stages with a meaningful order, and a `$natural` hint, are not re-sorted.
        let q = page(
            doc! { "aggregate": "c", "pipeline": [{ "$geoNear": {} }], "cursor": {} },
            0,
            10,
        );
        assert_eq!(q.command.get_array("pipeline").unwrap().len(), 2);
        let q = page(
            doc! { "aggregate": "c", "pipeline": [{ "$match": {} }], "hint": { "$natural": 1 }, "cursor": {} },
            0,
            10,
        );
        assert_eq!(q.command.get_array("pipeline").unwrap().len(), 2);
    }

    #[test]
    fn only_pipelines_the_server_can_sort_cheaply_by_id_get_the_default_sort() {
        let sorted = |pipeline: Vec<Document>| {
            let pipeline: Vec<Bson> = pipeline.into_iter().map(Bson::Document).collect();
            needs_default_pipeline_sort(&doc! { "aggregate": "c" }, &pipeline)
        };
        // The server moves the sort before these, or they read everything anyway.
        for stage in [
            doc! { "$match": { "a": 1 } },
            doc! { "$lookup": { "from": "u", "localField": "u", "foreignField": "_id", "as": "u" } },
            doc! { "$graphLookup": {} },
            doc! { "$group": { "_id": "$a" } },
        ] {
            assert!(sorted(vec![stage.clone()]), "{stage}");
        }
        // These reshape documents: the sort would rerun the whole pipeline for every page.
        for name in RESHAPING_STAGES {
            assert!(
                !sorted(vec![doc! { "$match": {} }, doc! { name: {} }]),
                "{name}"
            );
        }
        assert!(!sorted(vec![
            doc! { "$lookup": { "from": "u", "localField": "u", "foreignField": "_id", "as": "u" } },
            doc! { "$unwind": "$u" },
        ]));
    }

    #[test]
    fn what_cannot_be_paged_runs_as_it_is() {
        for command in [
            doc! { "count": "c" },
            doc! { "insert": "c", "documents": [] },
            doc! { "listIndexes": "c" },
            doc! { "aggregate": "c", "pipeline": [{ "$out": "copy" }], "cursor": {} },
            doc! { "aggregate": "c", "pipeline": [{ "$match": {} }, { "$merge": "copy" }], "cursor": {} },
            doc! { "aggregate": "c", "pipeline": [], "explain": true },
            doc! { "explain": { "find": "c" }, "verbosity": "queryPlanner" },
        ] {
            assert_eq!(page_command(&command, 0, 10), None, "{command}");
        }
    }

    #[test]
    fn only_long_running_commands_carry_the_request_id() {
        assert!(COMMENTED.contains(&"find") && COMMENTED.contains(&"aggregate"));
        assert!(!COMMENTED.contains(&"ping") && !COMMENTED.contains(&"listCollections"));
    }
}
