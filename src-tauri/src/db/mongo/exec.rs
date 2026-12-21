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
//! after `$unwind` an `_id` no longer names one document. Nor is a view or a time-series
//! collection, which have no `_id` index to sort by.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use mongodb::bson::{Bson, Document, doc};
use mongodb::error::ErrorKind;
use mongodb::{Client, Database};

use super::shell::{self, Statement};
use super::{canonical, check_write_reply, default_batch_size, docs_to_result, kill_cursor};
use crate::db::mysql::exec::{ScriptOptions, ScriptResult, StatementOutcome, Status};
use crate::db::{MongoMeta, Paging, QueryResult, RESULT_BYTE_LIMIT, ROW_LIMIT, TotalKind, protect};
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
const COMMENTED: [&str; 9] = [
    "find",
    "aggregate",
    "count",
    "distinct",
    "insert",
    "update",
    "delete",
    "createIndexes",
    "explain",
];
/// The key the request id has in a `comment` that also holds the user's own.
const TAG_KEY: &str = "dbique";
/// Pipeline stages whose output order means something, so no sort is added after them.
const ORDERED_STAGES: [&str; 10] = [
    "$sort",
    "$sortByCount",
    "$setWindowFields",
    "$fill",
    "$densify",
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

/// What a run shares with `cancel`: its request id, which its commands carry as `comment`, and
/// its "stop" flag. `Job::default()` has no request id, so nothing cancels it and its commands
/// carry no comment.
#[derive(Default, Clone)]
pub struct Job {
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    /// The request id for `tag_command`; none for a job nothing can cancel.
    pub fn tag(&self) -> Option<&str> {
        (!self.id.is_empty()).then_some(self.id.as_str())
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Ends a long job between documents or batches once `cancel` was asked.
    pub fn check(&self) -> Result<()> {
        if self.cancelled() {
            return Err(AppError::Query("Cancelled".into()));
        }
        Ok(())
    }

    /// `outcome`, except that after `cancel` a failure reads "Cancelled": the operation `killOp`
    /// stopped fails as "interrupted", which says less.
    pub fn finish<T>(&self, outcome: Result<T>) -> Result<T> {
        match outcome {
            Err(_) if self.cancelled() => Err(AppError::Query("Cancelled".into())),
            other => other,
        }
    }
}

/// A run in flight, with the client it runs on, so `cancel` reaches that server even after a
/// saved edit pointed the connection's session at another one.
#[derive(Clone)]
struct Run {
    job: Job,
    client: Client,
}

/// The runs in flight by request id: editor scripts and the file tools (export, import, copy).
#[derive(Default)]
pub struct Runs(Mutex<HashMap<String, Run>>);

impl Runs {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Run>> {
        // The map stays consistent whatever a panicking holder did, so poisoning is ignored.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a run before it starts (or asks for a file), so a `Stop` pressed early is not
    /// lost.
    pub fn start<'a>(&'a self, id: &str, client: &Client) -> Registered<'a> {
        let job = Job {
            id: id.to_string(),
            cancelled: Arc::default(),
        };
        let run = Run {
            job: job.clone(),
            client: client.clone(),
        };
        self.map().insert(id.to_string(), run);
        Registered { runs: self, job }
    }
}

/// A run registered under its request id until dropped.
pub struct Registered<'a> {
    runs: &'a Runs,
    job: Job,
}

impl Deref for Registered<'_> {
    type Target = Job;

    fn deref(&self) -> &Job {
        &self.job
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let mut map = self.runs.map();
        // A newer run may have reused the id.
        if map
            .get(&self.job.id)
            .is_some_and(|run| Arc::ptr_eq(&run.job.cancelled, &self.job.cancelled))
        {
            map.remove(&self.job.id);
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
    let job = runs.start(request_id, client);
    // One extra document tells whether another page exists, and a page stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut db = db.map(str::to_string);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    for text in statements {
        if job.cancelled() {
            break;
        }
        let started = Instant::now();
        let ran = run_text(client, conn, &mut db, text, request_id, options.page, size).await;
        let elapsed_ms = crate::db::elapsed_ms(started);
        let (outcome, go_on) = match ran {
            Ok(result) => (StatementOutcome::ok(result, elapsed_ms, &mut kept), true),
            Err(Failed { error, interrupted }) => {
                let interrupted = interrupted && job.cancelled();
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
                    notices: Vec::new(),
                    notices_dropped: 0,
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
        cancelled: job.cancelled(),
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
    QueryResult {
        mongo: Some(MongoMeta {
            database: database.to_string(),
            command: None,
            select: None,
        }),
        ..docs_to_result(docs)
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
    {
        tag_command(&mut tagged, tag);
    }
    // What the tools get to read is the user's command, not the page the server was asked for.
    let source = matches!(name.as_str(), "find" | "aggregate").then(|| canonical(command.clone()));
    let meta = MongoMeta {
        database: db.to_string(),
        command: source,
        select: None,
    };
    let paged = match paging {
        Some((page, size)) => {
            let mut query = page_command(&tagged, page, size, true);
            if query.is_some() {
                // Look the collection up only when a default `_id` sort was added.
                let plain = page_command(&tagged, page, size, false);
                if plain != query && !sorts_by_id(&database, &name, &tagged).await {
                    query = plain;
                }
            }
            query.map(|query| (query, page, size))
        }
        None => None,
    };
    let mut result = match paged {
        Some((query, page, size)) => run_page(&database, command, query, page, size, tag).await?,
        None => run_unpaged(&database, &name, tagged).await?,
    };
    result.mongo = Some(meta);
    Ok(result)
}

/// Puts the request id into the command's `comment`, which is how `cancel` finds its operation.
/// A comment of the user's own stays, next to the id in a document: dropping the id would make
/// the command impossible to stop.
pub(super) fn tag_command(command: &mut Document, tag: &str) {
    let comment = match command.get("comment") {
        None => Bson::String(tag.into()),
        Some(own) => Bson::Document(doc! { TAG_KEY: tag, "comment": own.clone() }),
    };
    command.insert("comment", comment);
}

/// Whether the pages of a `find`/`aggregate` on this collection may be sorted by `_id`. A view
/// has no index of its own (the sort would run over its whole pipeline for every page) and a
/// time-series collection has no `_id` index, so those pages keep the server's order. A lookup
/// that fails, for lack of the privilege say, assumes a plain collection.
async fn sorts_by_id(database: &Database, name: &str, command: &Document) -> bool {
    if !matches!(name, "find" | "aggregate") {
        return true;
    }
    let Ok(collection) = command.get_str(name) else {
        return true;
    };
    let Ok(mut reply) = database
        .run_command(
            doc! { "listCollections": 1, "filter": { "name": collection }, "nameOnly": true },
        )
        .await
    else {
        return true;
    };
    let specs = reply
        .get_document_mut("cursor")
        .map(|c| take_batch(c, "firstBatch"))
        .unwrap_or_default();
    !specs
        .first()
        .is_some_and(|spec| matches!(spec.get_str("type"), Ok("view" | "timeseries")))
}

/// Whether an `explain` reply says its query was killed. `explain` runs the query for
/// `executionStats`, and one that `killOp` stopped still answers `ok`, with the failure in the
/// statistics (of a `find`, or of the `$cursor` stage of an `aggregate`).
fn explain_interrupted(reply: &Document) -> bool {
    let error_code = |stats: &Document| {
        stats
            .get_document("executionStats")
            .ok()
            .and_then(|s| s.get_i32("errorCode").ok())
    };
    let code = error_code(reply).or_else(|| {
        reply
            .get_array("stages")
            .ok()?
            .iter()
            .find_map(|stage| error_code(stage.as_document()?.get_document("$cursor").ok()?))
    });
    code.is_some_and(|c| INTERRUPTED_CODES.contains(&c))
}

/// The command as it is, up to the row cap: any command that is not a `find`/`aggregate` page.
/// It reads one reply, which the server keeps within 16 MiB, so the byte budget cannot run out.
async fn run_unpaged(database: &Database, name: &str, mut command: Document) -> Ran<QueryResult> {
    default_batch_size(name, &mut command);
    let mut reply = database.run_command(command).await?;
    check_write_reply(&reply)?;
    if explain_interrupted(&reply) {
        return Err(Failed {
            error: AppError::Query("The operation was interrupted".into()),
            interrupted: true,
        });
    }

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
        return Ok(QueryResult {
            truncated,
            ..docs_to_result(docs)
        });
    }

    let affected = match name {
        "insert" | "update" | "delete" => {
            reply.get_i32("n").ok().and_then(|n| u64::try_from(n).ok())
        }
        _ => None,
    };
    Ok(QueryResult {
        affected,
        ..docs_to_result(vec![reply])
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
/// `aggregate` gets `$skip` and `$limit` stages after its pipeline. `by_id`: a query without an
/// order of its own may be sorted by `_id` (see `sorts_by_id`).
pub(crate) fn page_command(
    command: &Document,
    page: usize,
    size: usize,
    by_id: bool,
) -> Option<PageQuery> {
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
            if by_id && needs_default_sort(&command) {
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
            if by_id && needs_default_pipeline_sort(&command, &pipeline) {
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
    tag: Option<&str>,
) -> Ran<QueryResult> {
    let (mut docs, over_budget) = if query.ask == 0 {
        (Vec::new(), false)
    } else {
        fetch(database, query.command, query.ask).await?
    };
    // The budget leaving out only the extra document asked for still shows a whole page. One
    // that cut the page short has documents no later page reaches, as with the SQL engines.
    let cut = over_budget && docs.len() < size;
    let has_more = (docs.len() > size || over_budget) && !cut;
    docs.truncate(size);
    let shown = docs.len() as u64;
    let end = query.offset + shown;
    // The last page knows the total (an empty page far past the end does not); the first page
    // of a `find` asks the server, later pages keep what the first one found.
    let (total, total_kind) = if cut {
        (None, TotalKind::Exact)
    } else if !has_more {
        ((page == 0 || shown > 0).then_some(end), TotalKind::Exact)
    } else if page == 0 {
        match count_find(database, user_command, end, tag).await {
            Some((total, kind)) => (Some(total), kind),
            None => (None, TotalKind::Exact),
        }
    } else {
        (None, TotalKind::Exact)
    };
    Ok(QueryResult {
        truncated: cut,
        paging: Some(Paging {
            page,
            page_size: size,
            has_more,
            total,
            total_kind,
        }),
        ..docs_to_result(docs)
    })
}

/// The first batch of `command` and, while it is short of `want` (a batch holds at most 16 MiB),
/// more batches, until the documents taken pass `RESULT_BYTE_LIMIT`; the cursor is closed
/// afterwards. `true`: the budget left documents out.
async fn fetch(database: &Database, command: Document, want: usize) -> Ran<(Vec<Document>, bool)> {
    let mut reply = database.run_command(command).await?;
    let Ok(cursor) = reply.get_document_mut("cursor") else {
        return Err(AppError::Query("The server returned no cursor".into()).into());
    };
    let mut id = cursor.get_i64("id").unwrap_or(0);
    let ns = cursor.get_str("ns").unwrap_or_default().to_string();
    let mut docs = Vec::new();
    let mut bytes = 0;
    let mut over_budget = take_within(
        &mut docs,
        &mut bytes,
        take_batch(cursor, "firstBatch"),
        want,
        RESULT_BYTE_LIMIT,
    );
    while !over_budget && docs.len() < want && id != 0 {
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
        over_budget = take_within(
            &mut docs,
            &mut bytes,
            take_batch(cursor, "nextBatch"),
            want,
            RESULT_BYTE_LIMIT,
        );
    }
    if id != 0 {
        kill_cursor(database, &ns, id).await;
    }
    Ok((docs, over_budget))
}

/// Moves documents of `batch` to `docs` up to `want`, or until those taken hold `limit` bytes
/// (counted in `bytes`). A document is taken whole: the budget is checked before the next one.
/// `true`: the budget left a document out.
fn take_within(
    docs: &mut Vec<Document>,
    bytes: &mut usize,
    batch: Vec<Document>,
    want: usize,
    limit: usize,
) -> bool {
    for doc in batch {
        if docs.len() == want {
            break;
        }
        if *bytes >= limit {
            return true;
        }
        *bytes += doc.values().map(value_bytes).sum::<usize>();
        docs.push(doc);
    }
    false
}

/// The text and binary bytes a value holds, which is what the SQL engines count of their cells.
fn value_bytes(value: &Bson) -> usize {
    match value {
        Bson::String(s) | Bson::Symbol(s) | Bson::JavaScriptCode(s) => s.len(),
        Bson::Binary(b) => b.bytes.len(),
        Bson::RegularExpression(r) => r.pattern.len() + r.options.len(),
        Bson::JavaScriptCodeWithScope(c) => {
            c.code.len() + c.scope.values().map(value_bytes).sum::<usize>()
        }
        Bson::Document(d) => d.values().map(value_bytes).sum(),
        Bson::Array(a) => a.iter().map(value_bytes).sum(),
        _ => 0,
    }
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
/// fails for another reason gives no total: the page is what matters. Both carry `tag` like the
/// page does, so `Stop` reaches them, and both are bounded: on a view or a time-series
/// collection even the unfiltered count reads the documents.
async fn count_find(
    database: &Database,
    command: &Document,
    seen: u64,
    tag: Option<&str>,
) -> Option<(u64, TotalKind)> {
    let collection = command.get_str("find").ok()?;
    let filter = command
        .get_document("filter")
        .ok()
        .filter(|f| !f.is_empty());
    let skip = command.get("skip").and_then(whole).filter(|n| *n > 0);
    let limit = command.get("limit").and_then(whole).filter(|n| *n > 0);
    let estimate = filter.is_none() && skip.is_none() && limit.is_none();
    let mut count = if estimate {
        doc! { "count": collection }
    } else {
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
        let mut count = doc! { "aggregate": collection, "pipeline": pipeline, "cursor": {} };
        for key in ["hint", "collation"] {
            if let Some(value) = command.get(key) {
                count.insert(key, value.clone());
            }
        }
        count
    };
    count.insert("maxTimeMS", COUNT_TIMEOUT_MS);
    if let Some(tag) = tag {
        tag_command(&mut count, tag);
    }
    match database.run_command(count).await {
        Ok(reply) if estimate => {
            let n = reply.get("n").and_then(whole)?;
            Some(((n.max(0) as u64).max(seen), TotalKind::Estimate))
        }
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

/// Stops what `request_id` runs: ends the script (or file job) at the next statement, document
/// or batch and kills the operation, found by the `comment` it was tagged with, on the client
/// the run started on. `false`: nothing runs under that id (it just finished). Works on a
/// read-only connection: it only stops what the user ran.
pub async fn cancel(runs: &Runs, request_id: &str) -> Result<bool> {
    let Some(Run { job, client }) = runs.map().get(request_id).cloned() else {
        return Ok(false);
    };
    job.cancelled.store(true, Ordering::SeqCst);
    let admin = client.database("admin");
    let mut reply = admin
        .run_command(doc! {
            "aggregate": 1,
            "pipeline": [
                { "$currentOp": {} },
                // The second form is a comment of the user's own, which holds the id as `TAG_KEY`.
                { "$match": { "$or": [
                    { "command.comment": request_id },
                    { "command.comment.dbique": request_id },
                ] } },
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
        page_command(&command, page, size, true).expect("a paged command")
    }

    #[test]
    fn documents_are_taken_whole_until_the_byte_budget_runs_out() {
        // 15 bytes each: 10 of text, 5 of binary in a nested document; numbers count nothing.
        let batch = |ids: std::ops::Range<i32>| -> Vec<Document> {
            ids.map(|i| {
                let bin = mongodb::bson::Binary {
                    subtype: mongodb::bson::spec::BinarySubtype::Generic,
                    bytes: vec![0; 5],
                };
                doc! { "_id": i, "s": "x".repeat(10), "n": { "b": bin, "f": 1.5 } }
            })
            .collect()
        };
        let ids = |docs: &[Document]| {
            docs.iter()
                .map(|d| d.get_i32("_id").unwrap())
                .collect::<Vec<_>>()
        };

        // The budget of 40 runs out inside the third document, which is kept.
        let (mut docs, mut bytes) = (Vec::new(), 0);
        assert!(take_within(&mut docs, &mut bytes, batch(0..5), 10, 40));
        assert_eq!((ids(&docs), bytes), (vec![0, 1, 2], 45));

        // Enough documents first: the budget left nothing out.
        let (mut docs, mut bytes) = (Vec::new(), 0);
        assert!(!take_within(&mut docs, &mut bytes, batch(0..5), 2, 40));
        assert_eq!(ids(&docs), [0, 1]);
        let (mut docs, mut bytes) = (Vec::new(), 0);
        assert!(!take_within(&mut docs, &mut bytes, batch(0..3), 10, 40));
        assert_eq!(ids(&docs), [0, 1, 2]);

        // The count goes on over the batches of a cursor.
        let (mut docs, mut bytes) = (Vec::new(), 0);
        assert!(!take_within(&mut docs, &mut bytes, batch(0..2), 10, 40));
        assert!(take_within(&mut docs, &mut bytes, batch(2..4), 10, 40));
        assert_eq!(ids(&docs), [0, 1, 2]);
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
        // These put the documents in an order of their own (count, window, or fill order).
        for name in [
            "$sort",
            "$sortByCount",
            "$setWindowFields",
            "$fill",
            "$densify",
        ] {
            assert!(ORDERED_STAGES.contains(&name), "{name}");
            assert!(!sorted(vec![doc! { name: {} }]), "{name}");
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
            assert_eq!(page_command(&command, 0, 10, true), None, "{command}");
        }
    }

    #[test]
    fn pages_of_a_view_or_time_series_keep_the_servers_order() {
        let find = |c: Document| page_command(&c, 0, 10, false).unwrap().command;
        assert!(!find(doc! { "find": "v" }).contains_key("sort"));
        assert_eq!(
            find(doc! { "find": "v", "sort": { "ts": -1 } }).get_document("sort"),
            Ok(&doc! { "ts": -1 })
        );
        let aggregate = page_command(
            &doc! { "aggregate": "v", "pipeline": [{ "$match": {} }], "cursor": {} },
            1,
            10,
            false,
        )
        .unwrap();
        assert_eq!(
            aggregate.command.get_array("pipeline").unwrap(),
            &vec![
                Bson::Document(doc! { "$match": {} }),
                Bson::Document(doc! { "$skip": 10_i64 }),
                Bson::Document(doc! { "$limit": 11_i64 }),
            ]
        );
    }

    #[test]
    fn only_long_running_commands_carry_the_request_id() {
        assert!(COMMENTED.contains(&"find") && COMMENTED.contains(&"aggregate"));
        assert!(COMMENTED.contains(&"explain"));
        assert!(!COMMENTED.contains(&"ping") && !COMMENTED.contains(&"listCollections"));
    }

    #[test]
    fn an_explain_whose_query_was_killed_counts_as_interrupted() {
        let killed = doc! { "executionSuccess": false, "errorCode": 11601 };
        assert!(explain_interrupted(
            &doc! { "executionStats": killed.clone() }
        ));
        assert!(explain_interrupted(&doc! { "stages": [
            { "$cursor": { "executionStats": killed } },
            { "$group": {} },
        ] }));
        // A query that failed for another reason, or none, is not.
        let other = doc! { "executionSuccess": false, "errorCode": 2 };
        assert!(!explain_interrupted(&doc! { "executionStats": other }));
        assert!(!explain_interrupted(
            &doc! { "executionStats": { "executionSuccess": true } }
        ));
        assert!(!explain_interrupted(&doc! { "n": 1 }));
    }

    #[test]
    fn a_comment_of_the_users_keeps_the_request_id_beside_it() {
        let mut plain = doc! { "find": "c" };
        tag_command(&mut plain, "r1");
        assert_eq!(plain.get_str("comment"), Ok("r1"));

        let mut own = doc! { "find": "c", "comment": "nightly report", "limit": 1 };
        tag_command(&mut own, "r1");
        assert_eq!(
            own.get_document("comment"),
            Ok(&doc! { "dbique": "r1", "comment": "nightly report" })
        );
        // The command keeps its name first and its other options.
        assert_eq!(own.keys().next().map(String::as_str), Some("find"));
        assert_eq!(own.get_i32("limit"), Ok(1));
    }
}
