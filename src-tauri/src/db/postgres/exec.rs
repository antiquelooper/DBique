//! Running the editor's SQL on PostgreSQL: a script of statements on one borrowed connection, one
//! page of a statement's rows, counting them, and cancelling a run. The frontend cuts the editor
//! text into statements; a statement that still holds several is refused, never split here.

use std::pin::pin;
use std::time::Instant;

use futures_util::StreamExt;
use serde::Serialize;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;
use tokio_postgres::{Client, SimpleQueryMessage};

use super::session::{LOST, Setup, apply_schema};
use super::tools::sources::column_sources;
use super::{Db, Notices, cell, error_text, pg_error, query_error};
use crate::db::mysql::exec::{Job, Runs, ScriptOptions, ScriptResult, StatementOutcome, Status};
use crate::db::protect::{self, PgTokenKind};
use crate::db::{Paging, QueryResult, RESULT_BYTE_LIMIT, ROW_LIMIT, TotalKind, elapsed_ms};
use crate::error::{AppError, Result};
use crate::store::{Connection, Kind};

/// Server-side limit for `Count`, so a count over a huge table gives up instead of hanging.
const COUNT_TIMEOUT_MS: u32 = 30_000;
const PSQL_COMMAND: &str = "Commands that start with a backslash (\\dt, \\d, \\l) belong to \
     psql, not to SQL. Use SQL instead: SELECT table_schema, table_name FROM \
     information_schema.tables lists the tables, SELECT column_name, data_type FROM \
     information_schema.columns WHERE table_name = '<table>' the columns of one, and SELECT \
     datname FROM pg_database the databases.";
const PSQL_CONNECT: &str = "\\c switches databases in psql. Here a query tab runs in the \
     database it shows: pick another one in the tab's database picker.";
const COPY_STREAM: &str = "COPY … FROM STDIN and COPY … TO STDOUT stream rows through psql, \
     which DBique does not do. Use INSERT … VALUES to add rows, or SELECT them and export the \
     result.";

/// A statement that failed, and whether the server cancelled it (`Stop`, or a timeout the
/// script set).
pub(crate) struct Failure {
    pub(crate) error: AppError,
    cancelled: bool,
}

impl Failure {
    fn new(e: &tokio_postgres::Error, sql: &str) -> Self {
        Self {
            cancelled: e.code() == Some(&SqlState::QUERY_CANCELED),
            error: query_error(e, sql),
        }
    }
}

/// Runs `statements` in order on one connection to `database` (so a transaction, `SET` and
/// temporary tables carry over), registered under `request_id` so `cancel` can stop them, and
/// stops at the first failure unless `continue_on_error`. Failures of single statements are
/// outcomes; only not getting a connection fails the whole call. On a read-only connection a
/// script with any write runs nothing at all. The script leaves no transaction open: one still
/// open at its end is rolled back, and the result says so. A stopped script's connection, and
/// one whose script discarded prepared statements, is closed instead of going back to the pool.
pub async fn run_script(
    db: &Db,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    database: Option<&str>,
    statements: &[String],
    options: ScriptOptions,
) -> Result<ScriptResult> {
    let setup = Setup::default();
    let ran = run_with(
        db, runs, conn, request_id, database, statements, options, &setup,
    )
    .await?;
    Ok(ran.script)
}

/// A script's result, and what the tab's kept session adds to it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ran {
    #[serde(flatten)]
    pub script: ScriptResult,
    /// Kept session: a transaction is open on it afterwards, also one an error aborted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub transaction: bool,
    /// Kept session: the connection kept before is gone (lost, or closed because `Stop` ended
    /// the run), so its transaction, settings and temporary tables are too. The next run, or
    /// this one when it found the connection missing, is on a new one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lost: bool,
    /// Kept session: the connection was closed after this run (`Stop`, or `DISCARD ALL`, which
    /// leaves the driver's own prepared statements gone), so none is open until the next run.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
}

/// `run_script` for a tab: with its default schema first in `search_path`, and on the
/// connection kept for it when it keeps its session. That connection is not reset, and a
/// transaction the script leaves open stays open (`Ran::transaction`).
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
    if conn.read_only
        && statements
            .iter()
            .any(|s| protect::is_write(Kind::Postgres, s))
    {
        return Err(protect::refused(conn));
    }
    // Registered before connecting, so a `Stop` pressed early is not lost.
    let job = runs.start(request_id);
    let name = db.database(database);
    if let Some(tab) = &setup.keep {
        let (kept, mut lost) = db.kept(tab, Some(name), setup.resumed).await?;
        // Held to the end: the runs, pages and counts of a tab never overlap.
        let mut applied = kept.schema.lock().await;
        let c = &kept.link.client;
        job.on_postgres(c);
        kept.use_schema(&mut applied, setup.schema.as_deref())
            .await?;
        let (outcomes, _) = run_all(c, &kept.link.notices, name, &job, statements, options).await;
        // DISCARD ALL and DEALLOCATE ALL also dropped the statements the driver prepared for
        // itself and still uses, which leaves the connection unusable: it ends, and what the
        // user asked for (settings, temporary tables) goes with it.
        let reset = statements
            .iter()
            .take(outcomes.len())
            .any(|s| resets_session(s));
        let cancelled = job.cancelled();
        let stopped = Job::clone(&job);
        // Unregistered first, so no `Stop` finds the run from now on.
        drop(job);
        // A cancel request already on its way would hit the next statement, the probe below
        // included, and a `Stop` that came after cannot be told from it: the connection ends,
        // which also rolls back what it had open.
        let stop = cancelled || stopped.cancelled();
        lost |= stop;
        let ended = stop || reset;
        let transaction = if ended {
            db.end_kept(tab);
            false
        } else {
            txn_state(c).await != Txn::None
        };
        return Ok(Ran {
            script: ScriptResult {
                outcomes,
                cancelled,
                rolled_back: false,
            },
            transaction,
            lost,
            ended,
        });
    }
    let c = db.get(database).await?;
    job.on_postgres(&c);
    if let Some(schema) = &setup.schema {
        apply_schema(&c, Some(schema)).await.map_err(pg_error)?;
    }
    let (outcomes, reusable) = run_all(&c, c.notices(), name, &job, statements, options).await;
    let cancelled = job.cancelled();
    let stopped = Job::clone(&job);
    // Unregistered first, so no `Stop` arrives from now on.
    drop(job);
    let rolled_back = end_transaction(&c).await;
    // A cancel request already on its way would hit the next borrower's statement.
    if reusable && !stopped.cancelled() {
        c.release();
    }
    Ok(Ran {
        script: ScriptResult {
            outcomes,
            cancelled,
            rolled_back,
        },
        transaction: false,
        lost: false,
        ended: false,
    })
}

/// The statements in order on one connection, until the first failure (unless
/// `continue_on_error`) or `Stop`; each with the notices it raised. `false`: DISCARD or
/// DEALLOCATE also dropped the statements the driver prepared for itself and goes on using, so
/// the connection is not fit for the next borrower.
async fn run_all(
    c: &Client,
    notices: &Notices,
    database: &str,
    job: &Job,
    statements: &[String],
    options: ScriptOptions,
) -> (Vec<StatementOutcome>, bool) {
    // One extra row tells whether another page exists, and the whole stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    let mut reusable = true;
    for sql in statements {
        if job.cancelled() {
            break;
        }
        reusable &= !drops_prepared(sql);
        // What the server said before the statement is not its.
        notices.take();
        let started = Instant::now();
        let ran = run_statement(c, database, job, sql, Some((options.page, size))).await;
        let elapsed_ms = elapsed_ms(started);
        let (mut outcome, go_on) = match ran {
            Ok(result) => (StatementOutcome::ok(result, elapsed_ms, &mut kept), true),
            Err(Failure { error, cancelled }) => {
                let cancelled = cancelled && job.cancelled();
                let outcome = StatementOutcome {
                    status: if cancelled {
                        Status::Cancelled
                    } else {
                        Status::Error
                    },
                    elapsed_ms,
                    result: None,
                    rows: 0,
                    dropped: false,
                    error: (!cancelled).then_some(error),
                    notices: Vec::new(),
                    notices_dropped: 0,
                };
                // A lost connection would fail every following statement the same way.
                let go_on = options.continue_on_error && !cancelled && !c.is_closed();
                (outcome, go_on)
            }
        };
        (outcome.notices, outcome.notices_dropped) = notices.take();
        outcomes.push(outcome);
        if !go_on {
            break;
        }
    }
    (outcomes, reusable)
}

/// Whether a connection is in a transaction block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Txn {
    None,
    Open,
    /// An error aborted it: it refuses anything but ending it.
    Aborted,
}

/// The transaction state of `c`. Outside a transaction block each statement is a transaction of
/// its own, which starts with it; inside one, the transaction started earlier.
pub(super) async fn txn_state(c: &Client) -> Txn {
    match c
        .simple_query("SELECT transaction_timestamp() <> statement_timestamp()")
        .await
    {
        Ok(messages)
            if messages.iter().any(|m| {
                matches!(m, SimpleQueryMessage::Row(row) if row.try_get(0).ok().flatten() == Some("t"))
            }) =>
        {
            Txn::Open
        }
        Ok(_) => Txn::None,
        Err(e) if e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => Txn::Aborted,
        Err(_) => Txn::None,
    }
}

/// Rolls back a transaction the script left open, also one an error aborted. `false` when none
/// was open.
async fn end_transaction(c: &Client) -> bool {
    txn_state(c).await != Txn::None && c.batch_execute("ROLLBACK").await.is_ok()
}

/// `DISCARD ALL` or `DEALLOCATE ALL`: they drop every prepared statement, the driver's own too.
fn resets_session(sql: &str) -> bool {
    protect::postgres_statements(sql, false)
        .iter()
        .any(|words| {
            matches!(protect::postgres_verb(words), "discard" | "deallocate")
                && words.iter().skip(1).any(|w| w == "all")
        })
}

fn drops_prepared(sql: &str) -> bool {
    protect::postgres_statements(sql, false)
        .iter()
        .any(|words| matches!(protect::postgres_verb(words), "discard" | "deallocate"))
}

/// One statement: as page `(page, size)` of its rows when `paging` is given and it only reads,
/// else whole up to the row cap, though read to its end, since an error (a deferred
/// constraint's, at commit) may come after the rows. It is prepared first, which refuses text
/// holding several statements before any runs and names the result's columns and their types;
/// the rows then come in PostgreSQL's text form, which every type has (extension types too),
/// and become JSON by those types. A page is the statement wrapped in
/// `SELECT * FROM (…) LIMIT … OFFSET …`, so its own text (its `LIMIT`, its order) is never
/// rewritten. `database` is the one `c` is connected to, for where the columns come from.
pub(crate) async fn run_statement(
    c: &Client,
    database: &str,
    job: &Job,
    sql: &str,
    paging: Option<(usize, usize)>,
) -> std::result::Result<QueryResult, Failure> {
    if let Some(refusal) = refusal(sql) {
        return Err(Failure {
            error: AppError::Query(refusal.into()),
            cancelled: false,
        });
    }
    let prepared = c.prepare(sql).await.map_err(|e| Failure::new(&e, sql))?;
    let types: Vec<Type> = prepared
        .columns()
        .iter()
        .map(|c| c.type_().clone())
        .collect();
    let columns: Vec<String> = prepared
        .columns()
        .iter()
        .map(|c| c.name().to_owned())
        .collect();
    let sources = if columns.is_empty() {
        None
    } else {
        column_sources(c, database, prepared.columns()).await
    };
    drop(prepared);
    if job.cancelled() {
        return Err(Failure {
            error: AppError::Query("Cancelled".into()),
            cancelled: true,
        });
    }
    // Running a write again for a page (`INSERT … RETURNING`) would write again.
    let paging = paging.filter(|_| !columns.is_empty() && pageable(sql));
    let paged;
    let (text, take) = match paging {
        Some((page, size)) => {
            paged = page_sql(sql, page, size);
            (paged.as_str(), size)
        }
        None => (sql, ROW_LIMIT),
    };
    let mut stream = pin!(
        c.simple_query_raw(text)
            .await
            .map_err(|e| Failure::new(&e, text))?
    );
    let mut rows = Vec::new();
    let mut more = false;
    // Cell text taken so far; a row is taken whole, so the budget is checked before the next.
    let mut bytes = 0;
    let mut over_budget = false;
    let mut affected = 0;
    while let Some(message) = stream.next().await {
        match message.map_err(|e| Failure::new(&e, text))? {
            SimpleQueryMessage::Row(_) if rows.len() == take || bytes >= RESULT_BYTE_LIMIT => {
                more = true;
                over_budget = bytes >= RESULT_BYTE_LIMIT;
                // A page asked for one row more than it shows, so nothing else follows. Other
                // statements are read to the end (an error can come after the rows), keeping no
                // more rows.
                if paging.is_some() {
                    break;
                }
            }
            SimpleQueryMessage::Row(row) => {
                let mut cells = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let value = row.try_get(i).map_err(|e| Failure::new(&e, text))?;
                    bytes += value.map_or(0, str::len);
                    cells.push(cell(types.get(i), value));
                }
                rows.push(cells);
            }
            SimpleQueryMessage::CommandComplete(n) => affected = n,
            _ => {}
        }
    }
    let mut result = QueryResult {
        columns,
        sources,
        ..QueryResult::default()
    };
    if result.columns.is_empty() {
        result.affected = Some(affected);
        return Ok(result);
    }
    result.rows = rows;
    result.truncated = over_budget;
    match paging {
        None => result.truncated |= more,
        Some((page, size)) => {
            let before = page.saturating_mul(size);
            // The last page knows the total (an empty page far past the end does not).
            let total = (!more && (page == 0 || !result.rows.is_empty()))
                .then(|| (before + result.rows.len()) as u64);
            result.paging = Some(Paging {
                page,
                page_size: size,
                // A page the byte budget cut short has rows no later page reaches.
                has_more: more && !over_budget,
                total,
                total_kind: TotalKind::Exact,
            });
        }
    }
    Ok(result)
}

/// What only psql can do, refused with what to do instead before it reaches the server.
fn refusal(sql: &str) -> Option<&'static str> {
    if let Some(command) = sql.trim_start().strip_prefix('\\') {
        let name: String = command
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        return Some(if matches!(name.as_str(), "c" | "connect") {
            PSQL_CONNECT
        } else {
            PSQL_COMMAND
        });
    }
    protect::postgres_statements(sql, false)
        .iter()
        .any(|words| {
            protect::postgres_verb(words) == "copy"
                && words.iter().any(|w| w == "stdin" || w == "stdout")
        })
        .then_some(COPY_STREAM)
}

/// Stops the run `request_id`: no further statement starts, and the server is asked to cancel
/// the running one (through the SSH tunnel when there is one), which then fails as cancelled.
/// `false`: nothing runs under that id (it just finished).
pub async fn cancel(db: &Db, runs: &Runs, request_id: &str) -> Result<bool> {
    let Some(job) = runs.job(request_id) else {
        return Ok(false);
    };
    job.stop();
    if let Some(token) = job.postgres_cancel() {
        token
            .cancel_query(db.tls())
            .await
            .map_err(|e| AppError::Connection(error_text(&e, None)))?;
    }
    Ok(true)
}

/// How many rows one read statement returns in all, by `SELECT count(*)` over it, given up by
/// the server after 30 s.
pub async fn count_rows(db: &Db, database: Option<&str>, sql: &str) -> Result<u64> {
    count_rows_with(db, database, sql, &Setup::default()).await
}

/// `count_rows` for a tab: with its default schema first in `search_path`, and on the
/// connection kept for it when it keeps its session.
pub async fn count_rows_with(
    db: &Db,
    database: Option<&str>,
    sql: &str,
    setup: &Setup,
) -> Result<u64> {
    if !pageable(sql) {
        return Err(AppError::Invalid(
            "Only one SELECT, WITH … SELECT, VALUES or TABLE statement can be counted".into(),
        ));
    }
    let query = count_sql(sql);
    let counted = if let Some(tab) = &setup.keep {
        let (kept, lost) = db.kept(tab, database, setup.resumed).await?;
        if lost {
            return Err(AppError::Connection(LOST.into()));
        }
        let mut applied = kept.schema.lock().await;
        kept.use_schema(&mut applied, setup.schema.as_deref())
            .await?;
        count_on(&kept.link.client, &query).await
    } else {
        let c = db.get(database).await?;
        let counted = async {
            if let Some(schema) = &setup.schema {
                apply_schema(&c, Some(schema)).await?;
            }
            count_on(&c, &query).await
        }
        .await;
        c.release();
        counted
    };
    match counted {
        Ok(n) => u64::try_from(n).map_err(AppError::internal),
        Err(e) if e.code() == Some(&SqlState::QUERY_CANCELED) => {
            Err(AppError::Query("Counting took longer than 30 s".into()))
        }
        Err(e) => Err(query_error(&e, &query)),
    }
}

/// `query` with a statement timeout, in a transaction (or a savepoint of the one the connection
/// has open) that always ends by rolling back: the timeout goes with it, and a failure leaves
/// the user's transaction as it was instead of aborting it.
async fn count_on(c: &Client, query: &str) -> std::result::Result<i64, tokio_postgres::Error> {
    // An aborted transaction refuses the savepoint too, which leaves it as it is.
    let (begin, end) = if txn_state(c).await != Txn::None {
        (
            "SAVEPOINT dbique_count",
            "ROLLBACK TO SAVEPOINT dbique_count; RELEASE SAVEPOINT dbique_count",
        )
    } else {
        ("BEGIN", "ROLLBACK")
    };
    let counted = async {
        c.batch_execute(&format!(
            "{begin}; SET LOCAL statement_timeout = {COUNT_TIMEOUT_MS}"
        ))
        .await?;
        c.query_one(query, &[]).await?.try_get::<_, i64>(0)
    }
    .await;
    // Its own failure (a dead connection) says nothing the count's does not.
    let _ = c.batch_execute(end).await;
    counted
}

// --- Paging: wrapping a read statement ---

/// One statement that only reads rows: SELECT, WITH … SELECT, VALUES or TABLE. Only these are
/// paged, counted and explained for tools; a page runs the statement again.
pub(crate) fn pageable(sql: &str) -> bool {
    matches!(
        protect::postgres_statements(sql, false).as_slice(),
        [words] if matches!(protect::postgres_verb(words), "select" | "with" | "values" | "table")
    ) && !protect::is_write(Kind::Postgres, sql)
}

/// `sql` up to its last token, without a trailing `;`, comment or whitespace, so a clause can
/// follow it.
pub(crate) fn body(sql: &str) -> &str {
    let end = protect::postgres_tokens(sql, false)
        .iter()
        .rev()
        .find(|t| t.kind != PgTokenKind::Semicolon)
        .map_or(0, |t| t.end);
    &sql[..end]
}

/// Page `page` (0-based) of `size` rows, and one more row that tells whether another page exists.
/// The statement goes on lines of its own, so a `--` comment in it cannot swallow the wrapper.
pub fn page_sql(sql: &str, page: usize, size: usize) -> String {
    format!(
        "SELECT * FROM (\n{}\n) AS _page LIMIT {} OFFSET {}",
        body(sql),
        size.saturating_add(1),
        page.saturating_mul(size)
    )
}

pub fn count_sql(sql: &str) -> String {
    format!("SELECT count(*) FROM (\n{}\n) AS _count", body(sql))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_wrap_the_statement_without_its_end() {
        assert_eq!(
            page_sql(
                "SELECT * FROM t ORDER BY id LIMIT 10;  -- the first ten\n",
                2,
                3
            ),
            "SELECT * FROM (\nSELECT * FROM t ORDER BY id LIMIT 10\n) AS _page LIMIT 4 OFFSET 6"
        );
        assert_eq!(
            count_sql("VALUES (1), (2) /* two */ ;"),
            "SELECT count(*) FROM (\nVALUES (1), (2)\n) AS _count"
        );
        // A comment inside stays; the newline before `)` ends it.
        assert_eq!(
            count_sql("SELECT 1 -- one\n, 2 -- two"),
            "SELECT count(*) FROM (\nSELECT 1 -- one\n, 2\n) AS _count"
        );
        assert_eq!(body("SELECT ';' ; ; "), "SELECT ';'");
        assert_eq!(body("SELECT $$a;$$;"), "SELECT $$a;$$");
    }

    #[test]
    fn only_single_reads_are_paged() {
        for read in [
            "SELECT * FROM t",
            "select 1;",
            "(SELECT 1) UNION (SELECT 2)",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "VALUES (1)",
            "TABLE t",
        ] {
            assert!(pageable(read), "{read}");
        }
        for other in [
            "SELECT 1; SELECT 2",
            "INSERT INTO t VALUES (1) RETURNING *",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "SELECT * FROM t FOR UPDATE",
            "SELECT * INTO t2 FROM t",
            "SHOW search_path",
            "EXPLAIN SELECT 1",
            "",
        ] {
            assert!(!pageable(other), "{other}");
        }
    }

    #[test]
    fn psql_commands_and_copy_streams_are_refused_with_what_to_do() {
        assert_eq!(refusal("  \\dt"), Some(PSQL_COMMAND));
        assert_eq!(refusal("\\d+ users"), Some(PSQL_COMMAND));
        assert_eq!(refusal("\\c shop"), Some(PSQL_CONNECT));
        assert_eq!(refusal("\\connect shop"), Some(PSQL_CONNECT));
        assert_eq!(refusal("COPY t FROM STDIN"), Some(COPY_STREAM));
        assert_eq!(
            refusal("copy (select 1) to stdout with csv"),
            Some(COPY_STREAM)
        );
        assert_eq!(refusal("COPY t TO '/tmp/stdout'"), None);
        assert_eq!(refusal("SELECT 'stdin', 1 AS stdout"), None);
    }
}
