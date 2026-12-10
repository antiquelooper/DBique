//! Running the editor's SQL on PostgreSQL: a script of statements on one borrowed connection, one
//! page of a statement's rows, counting them, and cancelling a run. The frontend cuts the editor
//! text into statements; a statement that still holds several is refused, never split here.

use std::pin::pin;
use std::time::Instant;

use futures_util::StreamExt;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;
use tokio_postgres::{Client, SimpleQueryMessage};

use super::{Db, cell, error_text, query_error};
use crate::db::mysql::exec::{
    Job, MAX_RESULT_SETS, Runs, ScriptOptions, ScriptResult, StatementOutcome, Status,
};
use crate::db::protect::{self, PgTokenKind};
use crate::db::{Paging, QueryResult, ROW_LIMIT, TotalKind, elapsed_ms};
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
    if conn.read_only
        && statements
            .iter()
            .any(|s| protect::is_write(Kind::Postgres, s))
    {
        return Err(protect::refused(conn));
    }
    // Registered before connecting, so a `Stop` pressed early is not lost.
    let job = runs.start(request_id);
    let c = db.get(database).await?;
    job.on_postgres(&c);
    // One extra row tells whether another page exists, and the whole stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    // DISCARD and DEALLOCATE also drop the statements the driver prepared for itself and
    // goes on using, so the connection is not fit for the next borrower.
    let mut reusable = true;
    for sql in statements {
        if job.cancelled() {
            break;
        }
        reusable &= !drops_prepared(sql);
        let started = Instant::now();
        let ran = run_statement(&c, &job, sql, Some((options.page, size))).await;
        let elapsed_ms = elapsed_ms(started);
        let (outcome, go_on) = match ran {
            Ok(mut result) => {
                result.elapsed_ms = elapsed_ms;
                let rows = result.rows.len();
                let dropped = !result.columns.is_empty() && kept >= MAX_RESULT_SETS;
                if dropped {
                    result.rows.clear();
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
                };
                // A lost connection would fail every following statement the same way.
                let go_on = options.continue_on_error && !cancelled && !c.is_closed();
                (outcome, go_on)
            }
        };
        outcomes.push(outcome);
        if !go_on {
            break;
        }
    }
    let cancelled = job.cancelled();
    let stopped = Job::clone(&job);
    // Unregistered first, so no `Stop` arrives from now on.
    drop(job);
    let rolled_back = end_transaction(&c).await;
    // A cancel request already on its way would hit the next borrower's statement.
    if reusable && !stopped.cancelled() {
        c.release();
    }
    Ok(ScriptResult {
        outcomes,
        cancelled,
        rolled_back,
    })
}

/// Rolls back a transaction the script left open, also one an error aborted, which refuses
/// anything else. `false` when none was open. Outside a transaction block each statement is a
/// transaction of its own, which starts with it; inside one, the transaction started earlier.
async fn end_transaction(c: &Client) -> bool {
    let open = match c
        .simple_query("SELECT transaction_timestamp() <> statement_timestamp()")
        .await
    {
        Ok(messages) => messages.iter().any(|m| {
            matches!(m, SimpleQueryMessage::Row(row) if row.try_get(0).ok().flatten() == Some("t"))
        }),
        Err(e) => e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION),
    };
    open && c.batch_execute("ROLLBACK").await.is_ok()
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
/// rewritten.
pub(crate) async fn run_statement(
    c: &Client,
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
    let mut affected = 0;
    while let Some(message) = stream.next().await {
        match message.map_err(|e| Failure::new(&e, text))? {
            SimpleQueryMessage::Row(_) if rows.len() == take => {
                more = true;
                // A page asked for one row more than it shows, so nothing else follows.
                if paging.is_some() {
                    break;
                }
            }
            SimpleQueryMessage::Row(row) => rows.push(
                (0..row.len())
                    .map(|i| {
                        let value = row.try_get(i).map_err(|e| Failure::new(&e, text))?;
                        Ok(cell(types.get(i), value))
                    })
                    .collect::<std::result::Result<_, Failure>>()?,
            ),
            SimpleQueryMessage::CommandComplete(n) => affected = n,
            _ => {}
        }
    }
    let mut result = QueryResult {
        columns,
        ..QueryResult::default()
    };
    if result.columns.is_empty() {
        result.affected = Some(affected);
        return Ok(result);
    }
    result.rows = rows;
    match paging {
        None => result.truncated = more,
        Some((page, size)) => {
            let before = page.saturating_mul(size);
            // The last page knows the total (an empty page far past the end does not).
            let total = (!more && (page == 0 || !result.rows.is_empty()))
                .then(|| (before + result.rows.len()) as u64);
            result.paging = Some(Paging {
                page,
                page_size: size,
                has_more: more,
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
    if !pageable(sql) {
        return Err(AppError::Invalid(
            "Only one SELECT, WITH … SELECT, VALUES or TABLE statement can be counted".into(),
        ));
    }
    let query = count_sql(sql);
    let c = db.get(database).await?;
    let counted = async {
        // The reset puts the timeout back when the connection returns.
        c.batch_execute(&format!("SET statement_timeout = {COUNT_TIMEOUT_MS}"))
            .await?;
        c.query_one(&query, &[]).await?.try_get::<_, i64>(0)
    }
    .await;
    c.release();
    match counted {
        Ok(n) => u64::try_from(n).map_err(AppError::internal),
        Err(e) if e.code() == Some(&SqlState::QUERY_CANCELED) => {
            Err(AppError::Query("Counting took longer than 30 s".into()))
        }
        Err(e) => Err(query_error(&e, &query)),
    }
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
