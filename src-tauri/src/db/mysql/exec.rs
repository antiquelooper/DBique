//! Running the editor's SQL: a script of statements on one
//! connection, one page of a statement's rows, counting its rows, and cancelling it. The frontend
//! cuts the editor text into statements; nothing here splits a script.

use std::collections::HashMap;
use std::ops::Deref;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use mysql_async::{Conn, Error as MyError, Pool, prelude::Queryable};
use serde::{Deserialize, Serialize};

use super::session::{in_transaction, transaction_flag};
use super::{
    Db, get_conn, is_legacy_mariadb, kill_query, quote_ident, run_on, timed_select, use_db,
};
use crate::db::postgres::exec::Ran;
use crate::db::postgres::session::Setup;
use crate::db::{Paging, QueryResult, ROW_LIMIT, TotalKind, elapsed_ms, protect};
use crate::error::{AppError, Result};
use crate::store::{Connection, Kind as Engine};

/// Result sets one script keeps; the rows of later ones are dropped and only its log shows them.
pub const MAX_RESULT_SETS: usize = 20;
/// The server's "query execution was interrupted", which `KILL QUERY` makes a statement fail with.
const ER_QUERY_INTERRUPTED: u16 = 1317;
/// The server's "duplicate column name", which a derived table (the `COUNT(*)` wrapper) refuses.
const ER_DUP_FIELDNAME: u16 = 1060;
/// Failures that take the whole open transaction back: a deadlock, and a lock wait timeout on a
/// server with `innodb_rollback_on_timeout`.
const ROLLS_BACK: [u16; 2] = [1213, 1205];
/// Server-side limit for `Count`, so a count over a huge table gives up instead of hanging.
const COUNT_TIMEOUT_MS: u32 = 30_000;

/// The executions in flight by request id, so `cancel` can find the connection to `KILL QUERY`
/// (MySQL), interrupt (SQLite) or send a cancel request for (PostgreSQL): editor scripts, and the
/// long jobs (dump, restore, CSV import, exports, schema sync).
#[derive(Default)]
pub struct Runs(Mutex<HashMap<String, Job>>);

/// What a run shares with `cancel`. `Job::default()` has no request id, so nothing cancels it.
#[derive(Default, Clone)]
pub struct Job(Arc<Running>);

#[derive(Default)]
struct Running {
    /// Server connection id once the run holds its connection; 0 before.
    conn_id: AtomicU32,
    /// MySQL: the pool that connection came from. `KILL QUERY` goes through it, not through the
    /// connection's current session, which a saved edit may have pointed at another server.
    pool: OnceLock<Pool>,
    /// SQLite: the run's connection once it is open.
    interrupt: OnceLock<rusqlite::InterruptHandle>,
    /// PostgreSQL: what asks the server to cancel the statement on the run's connection.
    cancel_request: OnceLock<tokio_postgres::CancelToken>,
    /// Set by `cancel`; checked between statements so a `Stop` that lands between two
    /// statements (when `KILL QUERY` finds nothing to kill) still ends the script.
    cancelled: AtomicBool,
    /// MySQL: held while `cancel` sends its `KILL QUERY`, and true once the run is over, after
    /// which it sends none.
    over: tokio::sync::Mutex<bool>,
}

impl Job {
    /// Notes the connection the run's statements go to and the pool it came from, for
    /// `cancel`'s `KILL QUERY`.
    pub fn on(&self, pool: &Pool, c: &Conn) {
        // A job runs on one pool; a second call keeps the first.
        let _ = self.0.pool.set(pool.clone());
        self.0.conn_id.store(c.id(), Ordering::SeqCst);
    }

    /// Waits for a `KILL QUERY` on its way and lets no later one out, so none can hit the next
    /// statement on a connection that outlives the run.
    pub(super) async fn over(&self) {
        *self.0.over.lock().await = true;
    }

    /// Notes the SQLite connection the run's statements go to, for `stop`'s interrupt.
    pub fn on_sqlite(&self, c: &rusqlite::Connection) {
        // A job opens one connection; a second call keeps the first.
        let _ = self.0.interrupt.set(c.get_interrupt_handle());
    }

    /// Notes the PostgreSQL connection the run's statements go to, for `postgres_cancel`.
    pub fn on_postgres(&self, c: &tokio_postgres::Client) {
        let _ = self.0.cancel_request.set(c.cancel_token());
    }

    /// What asks the server to cancel the run's statement, once the run holds its connection.
    pub fn postgres_cancel(&self) -> Option<tokio_postgres::CancelToken> {
        self.0.cancel_request.get().cloned()
    }

    /// Ends a SQLite run: flags it and interrupts the statement running on its connection, which
    /// then fails as interrupted. A closed connection ignores the interrupt.
    pub fn stop(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(handle) = self.0.interrupt.get() {
            handle.interrupt();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Ends a long job between statements, batches or rows once `cancel` was asked.
    pub fn check(&self) -> Result<()> {
        if self.cancelled() {
            return Err(AppError::Query("Cancelled".into()));
        }
        Ok(())
    }

    /// `outcome`, except that after `cancel` a failure reads "Cancelled. {note}": the statement
    /// `KILL QUERY` stopped fails as "interrupted", which says less than what the job left behind.
    pub fn finish<T>(&self, outcome: Result<T>, note: &str) -> Result<T> {
        match outcome {
            Err(_) if self.cancelled() => Err(AppError::Query(format!("Cancelled. {note}"))),
            other => other,
        }
    }
}

impl Runs {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Job>> {
        // The map stays consistent whatever a panicking holder did, so poisoning is ignored.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a run before it connects (or asks for a file), so a `Stop` pressed early is not
    /// lost.
    pub fn start<'a>(&'a self, id: &'a str) -> Registered<'a> {
        let job = Job::default();
        self.map().insert(id.to_string(), job.clone());
        Registered {
            runs: self,
            id,
            job,
        }
    }

    /// The run registered under `id`, if one is.
    pub fn job(&self, id: &str) -> Option<Job> {
        self.map().get(id).cloned()
    }
}

/// A run registered under its request id until dropped.
pub struct Registered<'a> {
    runs: &'a Runs,
    id: &'a str,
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
            .get(self.id)
            .is_some_and(|r| Arc::ptr_eq(&r.0, &self.job.0))
        {
            map.remove(self.id);
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptOptions {
    /// After a failed statement go on with the next one instead of stopping.
    pub continue_on_error: bool,
    /// Rows per page of a row-returning statement.
    pub page_size: usize,
    /// 0-based page of every statement; a script runs with 0, a single statement may ask for more.
    pub page: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Error,
    Cancelled,
}

/// A message the server sent beside a statement's result: PostgreSQL's NOTICE, WARNING, INFO ….
#[derive(Debug, Serialize)]
pub struct Notice {
    /// The server's word for it (`NOTICE`, `WARNING`, …), in the server's language.
    pub severity: String,
    /// The message, with its DETAIL and HINT lines when it has them.
    pub message: String,
}

/// What one statement of a script did.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementOutcome {
    pub status: Status,
    pub elapsed_ms: u64,
    /// `Ok` only. Past `MAX_RESULT_SETS` the rows are dropped (`dropped`), the columns stay.
    pub result: Option<QueryResult>,
    /// Rows the statement returned, for the log.
    pub rows: usize,
    pub dropped: bool,
    /// `Error` only.
    pub error: Option<AppError>,
    /// PostgreSQL: what the server reported while it ran (also when it failed), at most 100.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    /// PostgreSQL: how many more notices it reported past those kept.
    #[serde(skip_serializing_if = "is_zero")]
    pub notices_dropped: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl StatementOutcome {
    /// A statement that ran. Past `MAX_RESULT_SETS` result sets (counted in `kept`) the rows and
    /// whatever mirrors them (`sources`, `documents`) are dropped.
    pub fn ok(mut result: QueryResult, elapsed_ms: u64, kept: &mut usize) -> Self {
        result.elapsed_ms = elapsed_ms;
        let rows = result.row_count();
        let dropped = !result.columns.is_empty() && *kept >= MAX_RESULT_SETS;
        if dropped {
            result.rows.clear();
            result.sources = None;
            result.documents = None;
        } else if !result.columns.is_empty() {
            *kept += 1;
        }
        Self {
            status: Status::Ok,
            elapsed_ms,
            result: Some(result),
            rows,
            dropped,
            error: None,
            notices: Vec::new(),
            notices_dropped: 0,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptResult {
    /// The statements that ran, in order. Fewer than asked when the script stopped early.
    pub outcomes: Vec<StatementOutcome>,
    /// `Stop` was pressed.
    pub cancelled: bool,
    /// SQLite, PostgreSQL: a transaction the script opened was rolled back, at its end (left
    /// open, also one an error aborted) or by a statement that failed or was stopped inside it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rolled_back: bool,
}

/// Runs `statements` in order on one connection (so `SET @x` and temporary tables carry over),
/// stopping at the first failure unless `continue_on_error`. Failures of single statements are
/// outcomes; only not getting a connection (or the database) fails the whole call. On a
/// read-only connection a script with any write runs nothing at all.
pub async fn run_script(
    pool: &Pool,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    db: Option<&str>,
    statements: &[String],
    options: ScriptOptions,
) -> Result<ScriptResult> {
    refuse_writes(conn, statements)?;
    let job = runs.start(request_id);
    let mut c = get_conn(pool).await?;
    job.on(pool, &c);
    use_db(&mut c, db).await?;
    let (outcomes, _) = run_all(pool, &mut c, &job, statements, options, None).await;
    Ok(ScriptResult {
        outcomes,
        cancelled: job.cancelled(),
        rolled_back: false,
    })
}

fn refuse_writes(conn: &Connection, statements: &[String]) -> Result<()> {
    if conn.read_only
        && statements
            .iter()
            .any(|s| protect::is_write(Engine::Mysql, s))
    {
        return Err(protect::refused(conn));
    }
    Ok(())
}

/// `run_script` for a tab: on the connection kept for it when it keeps its session. That
/// connection is not reset, and a transaction the script leaves open stays open
/// (`Ran::transaction`, as the server reports it). `Stop` ends the statement, not the session.
#[allow(clippy::too_many_arguments)]
pub async fn run_with(
    db: &Db,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    database: Option<&str>,
    statements: &[String],
    options: ScriptOptions,
    setup: &Setup,
) -> Result<Ran> {
    let Some(tab) = &setup.keep else {
        let script = run_script(db, runs, conn, request_id, database, statements, options).await?;
        return Ok(Ran {
            script,
            transaction: false,
            lost: false,
            ended: false,
        });
    };
    refuse_writes(conn, statements)?;
    let job = runs.start(request_id);
    let slot = db.slot(tab);
    // Held to the end: the runs, pages, counts and exports of a tab never overlap.
    let mut slot = slot.lock().await;
    let (kept, lost) = db.open(&mut slot, setup.resumed).await?;
    if let Err(e) = kept.use_db(database).await {
        // Nothing ran, so the loss is still to be told.
        if lost {
            *slot = None;
        }
        return Err(e);
    }
    // Only now: a `Stop` while another of the tab's calls held the connection must not hit that.
    job.on(db, &kept.conn);
    kept.temporary |= statements
        .iter()
        .any(|s| names(s, &["temporary", "call", "execute"]));
    let temporary = Some(kept.temporary);
    let (outcomes, rolled_back) =
        run_all(db, &mut kept.conn, &job, statements, options, temporary).await;
    if statements
        .iter()
        .any(|s| names(s, &["use", "database", "schema"]))
    {
        kept.database = None;
    }
    // Before `over`, so `Stop` still ends a statement whose rows are being read away.
    let mut alive = kept.look().await;
    job.over().await;
    let cancelled = job.cancelled();
    if alive && cancelled {
        // Takes a kill that came after the statement had ended.
        alive = kept.look().await;
    }
    let transaction = kept.transaction;
    if !alive {
        *slot = None;
    }
    Ok(Ran {
        script: ScriptResult {
            outcomes,
            cancelled,
            rolled_back,
        },
        transaction,
        lost: lost || !alive,
        ended: !alive,
    })
}

/// Whether one of `words` is a word of `sql`, outside strings and comments. What an executable
/// comment holds is not looked into: it counts as any word.
fn names(sql: &str, words: &[&str]) -> bool {
    sql.contains("/*!")
        || sql.contains("/*M!")
        || tokenize(sql).iter().any(|t| {
            t.kind == Kind::Word
                && words
                    .iter()
                    .any(|w| sql[t.start..t.end].eq_ignore_ascii_case(w))
        })
}

/// A temporary table hides a table of the same name, but only on its own connection. Edits and
/// menus work on another one, so columns that come from it lose their origin instead of pointing
/// at the hidden table.
async fn drop_temporary_sources(c: &mut Conn, result: &mut QueryResult) {
    let mut seen: HashMap<(String, String), bool> = HashMap::new();
    for source in result.sources.iter_mut().flatten() {
        let (Some(db), Some(table)) = (&source.db, &source.table) else {
            continue;
        };
        let key = (db.clone(), table.clone());
        let temporary = match seen.get(&key) {
            Some(known) => *known,
            None => {
                let sql = format!(
                    "SHOW CREATE TABLE {}.{}",
                    quote_ident(db),
                    quote_ident(table)
                );
                // One that cannot be told is taken for temporary: editing is off, nothing worse.
                let temporary = match run_on(None, c, &sql, 1).await {
                    Ok(shown) => shown
                        .rows
                        .first()
                        .and_then(|row| row.get(1)?.as_str())
                        .is_none_or(|ddl| ddl.starts_with("CREATE TEMPORARY")),
                    Err(_) => true,
                };
                seen.insert(key, temporary);
                temporary
            }
        };
        if temporary {
            (source.db, source.table, source.alias, source.column) = (None, None, None, None);
        }
    }
}

/// The statements in order on one connection, until the first failure (unless
/// `continue_on_error`) or `Stop`. `kept_session`: the connection is a tab's own, and whether it
/// may hold temporary tables. `true`: a failed statement took the transaction open on it back.
async fn run_all(
    pool: &Pool,
    c: &mut Conn,
    job: &Job,
    statements: &[String],
    options: ScriptOptions,
    kept_session: Option<bool>,
) -> (Vec<StatementOutcome>, bool) {
    // One extra row tells whether another page exists, and the whole stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    let mut rolled_back = false;
    for sql in statements {
        if job.cancelled() {
            break;
        }
        let in_txn = transaction_flag(c);
        // Killing a locking read past the row cap would leave the rest of its rows unlocked in
        // a transaction that goes on.
        let locks = kept_session.is_some() && names(sql, &["update", "share"]);
        let started = Instant::now();
        let mut ran = run_page(pool, c, sql, options.page, size, locks).await;
        let elapsed_ms = elapsed_ms(started);
        let stopping = job.cancelled();
        match &mut ran {
            Ok(result) if kept_session == Some(true) => drop_temporary_sources(c, result).await,
            // The error says nothing of the transaction, so the server is asked.
            Err(MyError::Server(e)) if kept_session.is_some() => {
                let open = in_transaction(c).await;
                rolled_back |= in_txn && open == Some(false) && ROLLS_BACK.contains(&e.code);
            }
            _ => {}
        }
        let (outcome, go_on) = match ran {
            Ok(result) if stopping && slept_through_kill(&result) => (
                StatementOutcome {
                    status: Status::Cancelled,
                    elapsed_ms,
                    result: None,
                    rows: 0,
                    dropped: false,
                    error: None,
                    notices: Vec::new(),
                    notices_dropped: 0,
                },
                false,
            ),
            Ok(result) => (StatementOutcome::ok(result, elapsed_ms, &mut kept), true),
            Err(e) => {
                let interrupted =
                    stopping && matches!(&e, MyError::Server(s) if s.code == ER_QUERY_INTERRUPTED);
                // An ordinary failure leaves the connection usable; anything else (the server went
                // away) would fail every following statement the same way.
                let go_on = options.continue_on_error && matches!(e, MyError::Server(_));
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
                    error: (!interrupted).then(|| AppError::query(e)),
                    notices: Vec::new(),
                    notices_dropped: 0,
                };
                (outcome, go_on && !interrupted)
            }
        };
        outcomes.push(outcome);
        if !go_on {
            break;
        }
    }
    (outcomes, rolled_back)
}

/// `SELECT SLEEP(n)` that `KILL QUERY` cut short does not fail: the server returns the row `1`
/// (otherwise `SLEEP` returns 0). Only that exact shape is taken for a stopped statement, so a
/// finished statement is never reported as stopped.
fn slept_through_kill(result: &QueryResult) -> bool {
    matches!(result.columns.as_slice(), [name] if name.to_ascii_lowercase().starts_with("sleep("))
        && result.rows == [[serde_json::json!(1)]]
}

/// One statement, as page `page` of `size` rows when it is a plain SELECT (`page_sql`), else
/// whole up to the row cap (`to_end`: past it the statement is not killed but runs to its end).
async fn run_page(
    pool: &Pool,
    c: &mut Conn,
    sql: &str,
    page: usize,
    size: usize,
    to_end: bool,
) -> std::result::Result<QueryResult, MyError> {
    let Some(paged) = page_sql(sql, page, size) else {
        return run_on((!to_end).then_some(pool), c, sql, ROW_LIMIT).await;
    };
    let mut result = run_on(Some(pool), c, &paged, size + 1).await?;
    let has_more = result.rows.len() > size;
    result.rows.truncate(size);
    // The query asks for at most `size + 1` rows, so `truncated` is left only by the byte
    // budget: the page is cut short and its end is not the end of the result.
    let before = page.saturating_mul(size);
    // The last page knows the total (an empty page far past the end does not).
    let total = (!has_more && !result.truncated && (page == 0 || !result.rows.is_empty()))
        .then(|| (before + result.rows.len()) as u64);
    result.paging = Some(Paging {
        page,
        page_size: size,
        has_more,
        total,
        total_kind: TotalKind::Exact,
    });
    Ok(result)
}

/// Stops what `request_id` is running: `KILL QUERY` from a second connection, which ends the
/// statement with error 1317 and leaves the first connection usable. `false`: nothing runs
/// under that id (it just finished). A `Stop` that lands between two statements only sets the
/// flag the script checks; one that lands in the instant before a statement starts can miss
/// it, and pressing `Stop` again works.
pub async fn cancel(runs: &Runs, request_id: &str) -> Result<bool> {
    let Some(Job(running)) = runs.map().get(request_id).cloned() else {
        return Ok(false);
    };
    running.cancelled.store(true, Ordering::SeqCst);
    let over = running.over.lock().await;
    if *over {
        return Ok(false);
    }
    let id = running.conn_id.load(Ordering::SeqCst);
    if let (Some(pool), true) = (running.pool.get(), id != 0) {
        kill_query(pool, id).await?;
    }
    Ok(true)
}

/// How many rows `sql` returns in all, by `SELECT COUNT(*)` over it, within 30 s.
pub async fn count_rows(pool: &Pool, db: Option<&str>, sql: &str) -> Result<u64> {
    let mut c = get_conn(pool).await?;
    use_db(&mut c, db).await?;
    count_on(pool, &mut c, sql).await
}

/// `count_rows` for a tab: on the connection kept for it when it keeps its session, which the
/// count leaves as it was.
pub async fn count_rows_with(
    db: &Db,
    database: Option<&str>,
    sql: &str,
    setup: &Setup,
) -> Result<u64> {
    let Some(tab) = &setup.keep else {
        return count_rows(db, database, sql).await;
    };
    let slot = db.slot(tab);
    let mut slot = slot.lock().await;
    let kept = db.open_to_read(&mut slot, setup.resumed).await?;
    let open = kept.transaction;
    kept.use_db(database).await?;
    let counted = count_on(db, &mut kept.conn, sql).await;
    kept.restore(open).await;
    counted
}

/// The time limit belongs to the count's statement alone, so the session keeps none of it.
async fn count_on(pool: &Pool, c: &mut Conn, sql: &str) -> Result<u64> {
    let query = count_sql(sql, is_legacy_mariadb(c).await?)
        .ok_or_else(|| AppError::Invalid("Only a plain SELECT statement can be counted".into()))?;
    match run_on(Some(pool), c, &query, ROW_LIMIT).await {
        Ok(result) => result
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| AppError::internal("The server returned no count")),
        Err(MyError::Server(e)) if e.code == ER_DUP_FIELDNAME => count_streamed(pool, c, sql).await,
        Err(e) => Err(AppError::query(e)),
    }
}

/// Counts the rows of `sql` as they stream, for a statement `COUNT(*)` cannot wrap: `SELECT *`
/// over a join repeats a column name, which a derived table does not allow. The rows are not
/// kept. The same 30 s limit as the wrapper's; past it the statement is killed.
async fn count_streamed(pool: &Pool, c: &mut Conn, sql: &str) -> Result<u64> {
    let id = c.id();
    let mut counting = pin!(async {
        let mut result = c.query_iter(sql).await?;
        let mut rows = 0;
        while result.next().await?.is_some() {
            rows += 1;
        }
        Ok::<u64, MyError>(rows)
    });
    let limit = Duration::from_millis(COUNT_TIMEOUT_MS.into());
    match tokio::time::timeout(limit, counting.as_mut()).await {
        Ok(rows) => rows.map_err(AppError::query),
        Err(_) => {
            // `c` is still ours here, so the kill cannot hit a later user of the connection.
            // Seen to its end: given up halfway, the driver takes the connection for broken.
            if kill_query(pool, id).await.is_ok() {
                let _ = counting.await;
            }
            Err(AppError::query("Counting took longer than 30 s"))
        }
    }
}

// --- Paging: rewriting a statement into one page of its rows ---

/// `sql` as page `page` (0-based) of `size` rows, or `None` when it cannot be paged and runs as
/// it is. One row more than a page is asked for, so the caller sees whether another page exists.
///
/// A plain SELECT (also `WITH … SELECT`, `TABLE`, `VALUES`, unions) without its own top-level
/// `LIMIT` gets `LIMIT size+1 OFFSET page*size` appended. One that ends in a literal
/// `LIMIT n [OFFSET m]` / `LIMIT m, n` has that clause rewritten in place to the page's slice of
/// it, so the user's limit still bounds the rows and the result columns keep their origin
/// (`sources`), which a `SELECT * FROM (…) AS _q` wrapper would hide. Everything else is not
/// paged: other statements (`SHOW`, `EXPLAIN`, `CALL`, writes), `INTO`, `FOR UPDATE`/`SHARE`,
/// `LOCK IN SHARE MODE` (a clause appended after them would be a syntax error or change what
/// locks), a `LIMIT` that is not literal numbers, and text with several statements.
pub fn page_sql(sql: &str, page: usize, size: usize) -> Option<String> {
    let a = analyze(sql)?;
    let start = u64::try_from(page.saturating_mul(size)).unwrap_or(u64::MAX);
    let ask = u64::try_from(size).unwrap_or(u64::MAX).saturating_add(1);
    Some(match a.limit {
        // The newline keeps a trailing `-- comment` from swallowing the clause.
        None => format!("{}\nLIMIT {ask} OFFSET {start}", &sql[..a.body_end]),
        Some(l) => {
            let take = l.count.saturating_sub(start).min(ask);
            format!(
                "{}LIMIT {take} OFFSET {}",
                &sql[..l.start],
                l.offset.saturating_add(start)
            )
        }
    })
}

/// `SELECT COUNT(*)` over a pageable statement (see `page_sql`), with the server-side timeout.
pub fn count_sql(sql: &str, legacy_mariadb: bool) -> Option<String> {
    let a = analyze(sql)?;
    Some(timed_select(
        &format!("COUNT(*) FROM (\n{}\n) AS _q", &sql[..a.body_end]),
        COUNT_TIMEOUT_MS,
        legacy_mariadb,
    ))
}

struct Analysis {
    /// End of the last token before a trailing `;`: where a clause can be appended.
    body_end: usize,
    limit: Option<LimitClause>,
}

/// A top-level `LIMIT` that ends the statement, in numbers.
struct LimitClause {
    /// Where the `LIMIT` keyword starts; the clause runs to the end of the statement.
    start: usize,
    count: u64,
    offset: u64,
}

/// `None` when the statement is not something `page_sql` and `count_sql` handle.
fn analyze(sql: &str) -> Option<Analysis> {
    let mut toks = tokenize(sql);
    if toks.last().is_some_and(|t| t.kind == Kind::Sym(b';')) {
        toks.pop();
    }
    if toks.iter().any(|t| t.kind == Kind::Sym(b';')) {
        return None;
    }
    let body_end = toks.last()?.end;
    let word = |t: &Token| (t.kind == Kind::Word).then(|| &sql[t.start..t.end]);
    let is = |w: &str, keyword: &str| w.eq_ignore_ascii_case(keyword);
    // The words outside parentheses carry the statement's shape.
    let top: Vec<&str> = toks
        .iter()
        .filter(|t| t.depth == 0)
        .filter_map(word)
        .collect();
    let lead = word(toks.iter().find(|t| t.kind != Kind::Sym(b'('))?)?;
    let reads = ["select", "table", "values"].iter().any(|k| is(lead, k))
        || (is(lead, "with")
            && top.iter().any(|w| is(w, "select"))
            && !top.iter().any(|w| is(w, "update") || is(w, "delete")));
    if !reads {
        return None;
    }
    for (i, w) in top.iter().enumerate() {
        let locks = is(w, "for")
            && top
                .get(i + 1)
                .is_some_and(|n| is(n, "update") || is(n, "share"));
        if locks || is(w, "into") || is(w, "lock") || is(w, "procedure") {
            return None;
        }
    }
    let limit = match toks
        .iter()
        .rposition(|t| t.depth == 0 && word(t).is_some_and(|w| is(w, "limit")))
    {
        None => None,
        Some(i) => {
            let num = |k: usize| {
                let t = toks.get(k)?;
                (t.kind == Kind::Num)
                    .then(|| sql[t.start..t.end].parse::<u64>().ok())
                    .flatten()
            };
            let first = num(i + 1)?;
            let (count, offset, used) = match toks.get(i + 2) {
                None => (first, 0, 1),
                Some(t) if t.kind == Kind::Sym(b',') => (num(i + 3)?, first, 3),
                Some(t) if word(t).is_some_and(|w| is(w, "offset")) => (first, num(i + 3)?, 3),
                Some(_) => return None,
            };
            // Anything after the numbers (a second clause) is not a shape this handles.
            if toks.len() != i + 1 + used {
                return None;
            }
            Some(LimitClause {
                start: toks[i].start,
                count,
                offset,
            })
        }
    };
    Some(Analysis { body_end, limit })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    /// Digits only.
    Num,
    /// A string or quoted identifier.
    Quoted,
    Sym(u8),
}

#[derive(Debug, Clone, Copy)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    /// Parentheses open around it; a `(` and its `)` both sit at the outer level.
    depth: usize,
}

/// Cuts SQL into tokens, skipping whitespace and comments (`/*+ hints */` included: nothing
/// here needs them). Not a parser: just enough to find top-level keywords.
fn tokenize(sql: &str) -> Vec<Token> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut depth) = (0, 0usize);
    let line_end = |from: usize| {
        b[from..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(b.len(), |p| from + p)
    };
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < b.len() {
        let c = b[i];
        let start = i;
        match c {
            _ if c.is_ascii_whitespace() => i += 1,
            b'#' => i = line_end(i),
            b'-' if b.get(i + 1) == Some(&b'-')
                && b.get(i + 2)
                    .is_none_or(|n| n.is_ascii_whitespace() || n.is_ascii_control()) =>
            {
                i = line_end(i);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            }
            b'\'' | b'"' | b'`' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' && c != b'`' {
                        i += 2;
                    } else if b[i] == c {
                        i += 1;
                        // A doubled quote stays inside the literal.
                        if b.get(i) != Some(&c) {
                            break;
                        }
                        i += 1;
                    } else {
                        i += 1;
                    }
                }
                i = i.min(b.len());
                out.push(Token {
                    kind: Kind::Quoted,
                    start,
                    end: i,
                    depth,
                });
            }
            b'(' => {
                out.push(Token {
                    kind: Kind::Sym(c),
                    start,
                    end: i + 1,
                    depth,
                });
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                out.push(Token {
                    kind: Kind::Sym(c),
                    start,
                    end: i + 1,
                    depth,
                });
                i += 1;
            }
            _ if is_word(c) => {
                while i < b.len() && is_word(b[i]) {
                    i += 1;
                }
                let digits = b[start..i].iter().all(u8::is_ascii_digit);
                out.push(Token {
                    kind: if digits { Kind::Num } else { Kind::Word },
                    start,
                    end: i,
                    depth,
                });
            }
            _ => {
                out.push(Token {
                    kind: Kind::Sym(c),
                    start,
                    end: i + 1,
                    depth,
                });
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(sql: &str, page: usize, size: usize) -> String {
        page_sql(sql, page, size).unwrap_or_else(|| panic!("not pageable: {sql}"))
    }

    #[test]
    fn names_a_word_of_the_code_and_not_of_strings_comments_or_longer_words() {
        for sql in [
            "USE shop",
            "select 1; use `a`",
            "/*!50000 USE shop */",
            "/*M! x */",
        ] {
            assert!(names(sql, &["use"]), "{sql}");
        }
        for sql in ["INSERT INTO users VALUES ('use')", "SELECT `use` -- use"] {
            assert!(!names(sql, &["use"]), "{sql}");
        }
    }

    #[test]
    fn appends_limit_to_a_plain_select() {
        assert_eq!(
            page("SELECT * FROM t ORDER BY id;", 0, 100),
            "SELECT * FROM t ORDER BY id\nLIMIT 101 OFFSET 0"
        );
        assert_eq!(
            page("select a from t where b = 'x;y'", 2, 50),
            "select a from t where b = 'x;y'\nLIMIT 51 OFFSET 100"
        );
        // A trailing comment must not swallow the clause, and goes away with it.
        assert_eq!(
            page("SELECT 1 -- why\n;  -- bye", 0, 10),
            "SELECT 1\nLIMIT 11 OFFSET 0"
        );
        assert_eq!(
            page("WITH x AS (SELECT 1 LIMIT 5) SELECT * FROM x", 1, 10),
            "WITH x AS (SELECT 1 LIMIT 5) SELECT * FROM x\nLIMIT 11 OFFSET 10"
        );
        assert_eq!(
            page("(SELECT 1) UNION (SELECT 2 LIMIT 1)", 0, 10),
            "(SELECT 1) UNION (SELECT 2 LIMIT 1)\nLIMIT 11 OFFSET 0"
        );
        assert_eq!(page("TABLE t", 0, 10), "TABLE t\nLIMIT 11 OFFSET 0");
        // LIMIT inside a subquery or a string is not the statement's own.
        assert_eq!(
            page(
                "SELECT * FROM (SELECT * FROM t LIMIT 5) q WHERE note = 'limit 3'",
                0,
                10
            ),
            "SELECT * FROM (SELECT * FROM t LIMIT 5) q WHERE note = 'limit 3'\nLIMIT 11 OFFSET 0"
        );
    }

    #[test]
    fn rewrites_the_statements_own_limit_in_place() {
        // LIMIT 250 over pages of 100: 100, 100, then the last 50, then nothing.
        let sql = "SELECT * FROM t ORDER BY id LIMIT 250";
        assert_eq!(
            page(sql, 0, 100),
            "SELECT * FROM t ORDER BY id LIMIT 101 OFFSET 0"
        );
        assert_eq!(
            page(sql, 1, 100),
            "SELECT * FROM t ORDER BY id LIMIT 101 OFFSET 100"
        );
        assert_eq!(
            page(sql, 2, 100),
            "SELECT * FROM t ORDER BY id LIMIT 50 OFFSET 200"
        );
        assert_eq!(
            page(sql, 3, 100),
            "SELECT * FROM t ORDER BY id LIMIT 0 OFFSET 300"
        );
        // Both spellings of an offset start from it; its page 1 holds the last 10 of 20.
        assert_eq!(
            page("SELECT 1 FROM t LIMIT 20 OFFSET 5;", 0, 10),
            "SELECT 1 FROM t LIMIT 11 OFFSET 5"
        );
        assert_eq!(
            page("SELECT 1 FROM t LIMIT 20 OFFSET 5;", 1, 10),
            "SELECT 1 FROM t LIMIT 10 OFFSET 15"
        );
        assert_eq!(
            page("select 1 from t limit 5, 20", 1, 10),
            "select 1 from t LIMIT 10 OFFSET 15"
        );
        // The statement keeps its own union and ORDER BY.
        assert_eq!(
            page("(SELECT 1) UNION (SELECT 2) ORDER BY 1 LIMIT 3", 0, 2),
            "(SELECT 1) UNION (SELECT 2) ORDER BY 1 LIMIT 3 OFFSET 0"
        );
    }

    #[test]
    fn leaves_other_statements_alone() {
        for sql in [
            "SHOW TABLES",
            "EXPLAIN SELECT 1",
            "DESCRIBE t",
            "CALL p()",
            "INSERT INTO t SELECT * FROM u",
            "UPDATE t SET a = 1",
            "WITH x AS (SELECT 1) DELETE FROM t",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "SELECT a INTO @v FROM t",
            "SELECT * FROM t WHERE id = 1 FOR UPDATE",
            "SELECT * FROM t LOCK IN SHARE MODE",
            "SELECT * FROM t LIMIT 5 FOR SHARE",
            "SELECT * FROM t LIMIT @n",
            "SELECT * FROM t LIMIT 5, 10, 2",
            "SELECT 1; SELECT 2",
            "SELECT 1;;",
            "",
            "  -- only a comment",
            ";",
        ] {
            assert_eq!(page_sql(sql, 0, 100), None, "{sql}");
            assert_eq!(count_sql(sql, false), None, "{sql}");
        }
    }

    #[test]
    fn counts_through_a_derived_table() {
        assert_eq!(
            count_sql("SELECT * FROM t WHERE a = 1; -- done", false).as_deref(),
            Some(
                "SELECT /*+ MAX_EXECUTION_TIME(30000) */ COUNT(*) FROM (\nSELECT * FROM t WHERE a = 1\n) AS _q"
            )
        );
        // MariaDB before 12 ignores the hint and gets its own limit.
        assert_eq!(
            count_sql("SELECT * FROM t", true).as_deref(),
            Some(
                "SET STATEMENT max_statement_time=30 FOR SELECT COUNT(*) FROM (\nSELECT * FROM t\n) AS _q"
            )
        );
        // A LIMIT of its own bounds the count, so it stays.
        assert!(
            count_sql("SELECT * FROM t LIMIT 10", false)
                .unwrap()
                .contains("LIMIT 10\n) AS _q")
        );
    }

    #[test]
    fn quotes_comments_and_unicode_do_not_confuse_the_scan() {
        // The quote in the identifier, the escaped quote and the `limit` in the comment are all inert.
        let sql =
            "SELECT `it's`, 'a\\'b', \"한글\" FROM t /* limit 9 */ # limit 8\nWHERE x = 'y''z'";
        assert_eq!(page(sql, 0, 5), format!("{sql}\nLIMIT 6 OFFSET 0"));
    }
}
