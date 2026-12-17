//! Running the editor's SQL on a SQLite file: a script of statements on one connection, one page
//! of a statement's rows, counting them, and stopping a run. The frontend cuts the editor text
//! into statements; a statement that still holds several is refused, never split here.

use std::time::{Duration, Instant};

use rusqlite::types::ValueRef;
use rusqlite::{ErrorCode, Rows};
use serde_json::Value;

use super::session::on_kept;
use super::{Db, query_error, sources, value};
use crate::db::mysql::exec::{Job, Runs, ScriptOptions, ScriptResult, StatementOutcome, Status};
use crate::db::postgres::exec::Ran;
use crate::db::postgres::session::Setup;
use crate::db::{
    Paging, QueryResult, RESULT_BYTE_LIMIT, ROW_LIMIT, TotalKind, elapsed_ms, protect,
};
use crate::error::{AppError, Result};
use crate::store::{Connection, Kind};

/// `Count` gives up after this long.
const COUNT_TIMEOUT: Duration = Duration::from_secs(30);
const SHELL_COMMAND: &str = "Commands that start with a dot (.tables, .schema) belong to the \
     sqlite3 shell, not to SQL. Use SQL instead: SELECT name FROM sqlite_schema WHERE type = \
     'table' lists the tables, PRAGMA table_info(<table>) the columns of one, and SELECT sql FROM \
     sqlite_schema shows how they were created.";

/// A statement that failed, and whether an interrupt (`Stop`) was what ended it.
pub(crate) struct Failure {
    pub(crate) error: AppError,
    interrupted: bool,
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        Self {
            interrupted: e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted),
            error: query_error(e),
        }
    }
}

/// Runs `statements` on a connection of their own, registered under `request_id` so `cancel`
/// can stop them. A read-only connection refuses a script with any write before the file opens.
pub async fn run_script(
    db: &Db,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    statements: Vec<String>,
    options: ScriptOptions,
) -> Result<ScriptResult> {
    let setup = Setup::default();
    let ran = run_with(db, runs, conn, request_id, statements, options, &setup).await?;
    Ok(ran.script)
}

/// `run_script` for a tab: on the connection kept for it when it keeps its session. That
/// connection stays open, and a transaction the script leaves open stays open
/// (`Ran::transaction`, read from the connection, so one that `Stop` rolled back is not).
pub async fn run_with(
    db: &Db,
    runs: &Runs,
    conn: &Connection,
    request_id: &str,
    statements: Vec<String>,
    options: ScriptOptions,
    setup: &Setup,
) -> Result<Ran> {
    if conn.read_only
        && statements
            .iter()
            .any(|s| protect::is_write(Kind::Sqlite, s))
    {
        return Err(protect::refused(conn));
    }
    // Registered before the file opens, so a `Stop` pressed early is not lost.
    let registered = runs.start(request_id);
    let job = (*registered).clone();
    let Some(tab) = &setup.keep else {
        let script = db
            .with(move |c| {
                job.on_sqlite(c);
                Ok(run_statements(c, &job, &statements, options))
            })
            .await?;
        return Ok(Ran {
            script,
            transaction: false,
            lost: false,
            ended: false,
        });
    };
    let (kept, lost) = db.kept(tab, setup.resumed).await?;
    let (script, transaction) = on_kept(kept, move |c| {
        job.on_sqlite(c);
        let script = run_open(c, &job, &statements, options);
        Ok((script, !c.is_autocommit()))
    })
    .await?;
    Ok(Ran {
        script,
        transaction,
        lost,
        ended: false,
    })
}

/// Runs `statements` in order on `c`, stopping at the first failure unless `continue_on_error`,
/// and at `Stop` whatever it says. Failures of single statements are outcomes. The script leaves
/// no transaction open: one still open at its end is rolled back, and the result says so.
pub fn run_statements(
    c: &rusqlite::Connection,
    job: &Job,
    statements: &[String],
    options: ScriptOptions,
) -> ScriptResult {
    let mut script = run_open(c, job, statements, options);
    if !c.is_autocommit() {
        // Closing the connection would roll it back as well; doing it here is what lets the run
        // say so instead of dropping the changes silently.
        let _ = c.execute_batch("ROLLBACK");
        script.rolled_back = true;
    }
    script
}

/// `run_statements`, leaving a transaction the script opened open. `rolled_back`: a failed or
/// stopped statement took the open transaction back with it.
fn run_open(
    c: &rusqlite::Connection,
    job: &Job,
    statements: &[String],
    options: ScriptOptions,
) -> ScriptResult {
    // One extra row tells whether another page exists, and the whole stays within the row cap.
    let size = options.page_size.clamp(1, ROW_LIMIT - 1);
    let mut outcomes = Vec::with_capacity(statements.len());
    let mut kept = 0;
    let mut rolled_back = false;
    for sql in statements {
        if job.cancelled() {
            break;
        }
        let in_transaction = !c.is_autocommit();
        let started = Instant::now();
        let ran = run_statement(c, sql, Some((options.page, size)));
        let elapsed_ms = elapsed_ms(started);
        let (outcome, go_on) = match ran {
            Ok(result) => (StatementOutcome::ok(result, elapsed_ms, &mut kept), true),
            Err(Failure { error, interrupted }) => {
                // Some failures (an interrupted write among them) take the whole transaction
                // they happen in back with them.
                rolled_back |= in_transaction && c.is_autocommit();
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
    ScriptResult {
        outcomes,
        cancelled: job.cancelled(),
        rolled_back,
    }
}

/// Whether `sql` holds `word` in any case; cheap enough to ask of every statement.
fn contains_word(sql: &str, word: &str) -> bool {
    sql.as_bytes()
        .windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

/// Detaches an attached file whose schema has names that are not UTF-8: rusqlite panics on
/// such a result column name, and the release build aborts on a panic.
fn check_attached(c: &rusqlite::Connection) -> Result<()> {
    let names: Vec<String> = c
        .prepare("SELECT name FROM pragma_database_list WHERE name NOT IN ('main', 'temp')")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .map_err(query_error)?;
    for name in names {
        if let Err(e) = super::utf8_schema(c, &name) {
            let _ = c.execute_batch(&format!("DETACH \"{}\"", name.replace('"', "\"\"")));
            return Err(AppError::Query(format!("{name}: {e}. It was detached")));
        }
    }
    Ok(())
}

/// One statement: as page `(page, size)` of its rows when `paging` is given and it only reads,
/// else whole up to the row cap. A page is fetched by running the statement again and stepping
/// past the rows of the pages before it, so the statement's own text (its `LIMIT`, its order)
/// is never rewritten.
pub(crate) fn run_statement(
    c: &rusqlite::Connection,
    sql: &str,
    paging: Option<(usize, usize)>,
) -> std::result::Result<QueryResult, Failure> {
    if sql.trim_start().starts_with('.') {
        return Err(Failure {
            error: AppError::Query(SHELL_COMMAND.into()),
            interrupted: false,
        });
    }
    let mut stmt = c.prepare(sql)?;
    if stmt.column_count() == 0 {
        let before = c.total_changes();
        stmt.raw_execute()?;
        if contains_word(sql, "attach") {
            check_attached(c).map_err(|error| Failure {
                error,
                interrupted: false,
            })?;
        }
        // `changes()` keeps the count of the last INSERT, UPDATE or DELETE, so a statement that
        // changed no row (CREATE, BEGIN) would report an earlier one's.
        let affected = if c.total_changes() == before {
            0
        } else {
            c.changes()
        };
        return Ok(QueryResult {
            affected: Some(affected),
            ..QueryResult::default()
        });
    }
    // Names are UTF-8: opening checks `main`, and `check_attached` every file a script attaches.
    let columns: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let width = columns.len();
    let sources = sources(&stmt);
    // Running a write again for a page (`INSERT … RETURNING`) would write again.
    let paging = paging.filter(|_| stmt.readonly() || stmt.is_explain() > 0);
    let mut result = QueryResult {
        columns,
        sources: Some(sources),
        ..QueryResult::default()
    };
    let mut rows = stmt.raw_query();
    match paging {
        None => {
            let (rows, more, _) = read_rows(&mut rows, 0, ROW_LIMIT, width)?;
            result.rows = rows;
            result.truncated = more;
        }
        Some((page, size)) => {
            let before = page.saturating_mul(size);
            let (rows, has_more, over_budget) = read_rows(&mut rows, before, size, width)?;
            result.truncated = over_budget;
            // The last page knows the total (an empty page far past the end does not).
            let total = (!has_more && (page == 0 || !rows.is_empty()))
                .then(|| (before + rows.len()) as u64);
            result.rows = rows;
            result.paging = Some(Paging {
                page,
                page_size: size,
                has_more: has_more && !over_budget,
                total,
                total_kind: TotalKind::Exact,
            });
        }
    }
    Ok(result)
}

/// Steps past `skip` rows, then reads up to `take`, or until the text and blobs taken pass
/// `RESULT_BYTE_LIMIT` (a row is taken whole). Whether another row came after them, and whether
/// the byte budget is what stopped it.
fn read_rows(
    rows: &mut Rows<'_>,
    skip: usize,
    take: usize,
    width: usize,
) -> rusqlite::Result<(Vec<Vec<Value>>, bool, bool)> {
    for _ in 0..skip {
        if rows.next()?.is_none() {
            return Ok((Vec::new(), false, false));
        }
    }
    let mut out = Vec::new();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        if out.len() == take || bytes >= RESULT_BYTE_LIMIT {
            return Ok((out, true, bytes >= RESULT_BYTE_LIMIT));
        }
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            let cell = row.get_ref(i)?;
            if let ValueRef::Text(b) | ValueRef::Blob(b) = cell {
                bytes += b.len();
            }
            cells.push(value(cell));
        }
        out.push(cells);
    }
    Ok((out, false, false))
}

/// Stops the run `request_id`: interrupts its statement, and no further one starts. `false`:
/// nothing runs under that id (it just finished). A `Stop` in the instant before a statement
/// starts can miss it (SQLite forgets an interrupt once nothing runs), and pressing it again works.
pub fn cancel(runs: &Runs, request_id: &str) -> bool {
    let Some(job) = runs.job(request_id) else {
        return false;
    };
    job.stop();
    true
}

/// How many rows a SELECT, WITH or VALUES statement returns in all, by `SELECT COUNT(*)` over
/// it, given up after 30 s.
pub async fn count_rows(db: &Db, sql: &str) -> Result<u64> {
    count_rows_with(db, sql, &Setup::default()).await
}

/// `count_rows` for a tab: on the connection kept for it when it keeps its session.
pub async fn count_rows_with(db: &Db, sql: &str, setup: &Setup) -> Result<u64> {
    let countable = matches!(
        protect::sqlite_statements(sql).as_slice(),
        [words] if matches!(words.first().map(String::as_str), Some("select" | "with" | "values"))
    );
    if !countable {
        return Err(AppError::Invalid(
            "Only a SELECT, WITH or VALUES statement can be counted".into(),
        ));
    }
    // On a line of its own, the closing parenthesis survives a trailing `--` comment.
    let query = format!(
        "SELECT COUNT(*) FROM (\n{}\n)",
        sql.trim_end().trim_end_matches(';')
    );
    let job = Job::default();
    let timer = {
        let job = job.clone();
        tokio::spawn(async move {
            tokio::time::sleep(COUNT_TIMEOUT).await;
            job.stop();
        })
    };
    let counting = job.clone();
    let counted = db
        .with_tab(setup, move |c| {
            counting.on_sqlite(c);
            c.query_row(&query, [], |row| row.get::<_, i64>(0))
                .map_err(query_error)
        })
        .await;
    timer.abort();
    match counted {
        Ok(n) => u64::try_from(n).map_err(AppError::internal),
        Err(_) if job.cancelled() => Err(AppError::Query("Counting took longer than 30 s".into())),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::db::mysql::ColumnKind;
    use crate::db::sqlite::tests::{file_db, setup};

    const OPTIONS: ScriptOptions = ScriptOptions {
        continue_on_error: false,
        page_size: 100,
        page: 0,
    };

    fn run(c: &rusqlite::Connection, statements: &[&str], options: ScriptOptions) -> ScriptResult {
        let statements: Vec<String> = statements.iter().map(|s| s.to_string()).collect();
        run_statements(c, &Job::default(), &statements, options)
    }

    fn rows(outcome: &StatementOutcome) -> &[Vec<Value>] {
        &outcome.result.as_ref().unwrap().rows
    }

    fn error(outcome: &StatementOutcome) -> String {
        assert_eq!(outcome.status, Status::Error);
        outcome.error.as_ref().unwrap().to_string()
    }

    #[test]
    fn a_script_runs_in_order_on_one_connection_and_stops_at_the_first_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        let c = db.open().unwrap();
        let script = run(
            &c,
            &[
                "CREATE TEMP TABLE tmp (x INTEGER)",
                "INSERT INTO tmp VALUES (1), (2)",
                "SELECT x FROM tmp ORDER BY x",
                "SELEC 1",
                "SELECT 2",
            ],
            OPTIONS,
        );
        let statuses: Vec<_> = script.outcomes.iter().map(|o| o.status).collect();
        assert_eq!(
            statuses,
            [Status::Ok, Status::Ok, Status::Ok, Status::Error]
        );
        assert_eq!(
            script.outcomes[0].result.as_ref().unwrap().affected,
            Some(0)
        );
        assert_eq!(
            script.outcomes[1].result.as_ref().unwrap().affected,
            Some(2)
        );
        assert_eq!(rows(&script.outcomes[2]), [[json!(1)], [json!(2)]]);
        assert!(error(&script.outcomes[3]).contains("syntax error"));
        assert!(!script.cancelled && !script.rolled_back);

        let go_on = ScriptOptions {
            continue_on_error: true,
            ..OPTIONS
        };
        let script = run(&c, &["SELEC 1", "SELECT 2"], go_on);
        assert_eq!(script.outcomes.len(), 2);
        assert_eq!(rows(&script.outcomes[1]), [[json!(2)]]);
    }

    #[test]
    fn a_transaction_left_open_is_rolled_back_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        setup(&db, "CREATE TABLE t (x INTEGER)");
        let c = db.open().unwrap();
        let script = run(&c, &["BEGIN", "INSERT INTO t VALUES (1)"], OPTIONS);
        assert!(script.rolled_back);
        assert!(c.is_autocommit());
        let script = run(
            &c,
            &["BEGIN", "INSERT INTO t VALUES (2)", "COMMIT"],
            OPTIONS,
        );
        assert!(!script.rolled_back);
        let script = run(&db.open().unwrap(), &["SELECT x FROM t"], OPTIONS);
        assert_eq!(rows(&script.outcomes[0]), [[json!(2)]]);
    }

    #[test]
    fn values_follow_the_storage_class_of_each_cell() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        setup(
            &db,
            "CREATE TABLE s (id INTEGER PRIMARY KEY, big INTEGER, r REAL, t TEXT, b BLOB, mixed);
             INSERT INTO s VALUES
               (1, 9007199254740993, 2.5, '한글', x'DEADBEEF', 42),
               (2, -9007199254740993, -0.5, '', x'', 'text'),
               (3, 9007199254740992, NULL, NULL, NULL, x'01'),
               (4, NULL, NULL, NULL, NULL, 1.5),
               (5, NULL, NULL, NULL, NULL, NULL);",
        );
        let c = db.open().unwrap();
        let script = run(
            &c,
            &[
                "SELECT big, r, t, b, mixed FROM s ORDER BY id",
                "SELECT s.id, s.t AS label, 1 + 1 AS two, 1e999 AS inf FROM s AS s WHERE id = 1",
            ],
            OPTIONS,
        );
        assert_eq!(
            rows(&script.outcomes[0]),
            [
                vec![
                    json!("9007199254740993"),
                    json!(2.5),
                    json!("한글"),
                    json!("0xdeadbeef"),
                    json!(42)
                ],
                vec![
                    json!("-9007199254740993"),
                    json!(-0.5),
                    json!(""),
                    json!("0x"),
                    json!("text")
                ],
                vec![
                    json!(9007199254740992_i64),
                    json!(null),
                    json!(null),
                    json!(null),
                    json!("0x01")
                ],
                vec![
                    json!(null),
                    json!(null),
                    json!(null),
                    json!(null),
                    json!(1.5)
                ],
                vec![json!(null); 5],
            ]
        );
        let result = script.outcomes[1].result.as_ref().unwrap();
        assert_eq!(result.columns, ["id", "label", "two", "inf"]);
        assert_eq!(
            result.rows,
            [[json!(1), json!("한글"), json!(2), json!("inf")]]
        );
        let sources = result.sources.as_ref().unwrap();
        assert_eq!(sources[0].db.as_deref(), Some("main"));
        assert_eq!(sources[0].table.as_deref(), Some("s"));
        assert_eq!(sources[0].alias, None);
        assert_eq!(sources[0].kind, ColumnKind::Number);
        assert_eq!(sources[1].column.as_deref(), Some("t"));
        assert_eq!(sources[1].kind, ColumnKind::Text);
        assert!(sources[2].table.is_none() && sources[2].column.is_none());
    }

    #[test]
    fn reads_come_a_page_at_a_time_and_writes_never_run_twice() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        setup(&db, "CREATE TABLE r (id INTEGER PRIMARY KEY)");
        let c = db.open().unwrap();
        let write = run(
            &c,
            &[
                "WITH RECURSIVE s(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM s WHERE x < 1500) \
               INSERT INTO r (id) SELECT x FROM s RETURNING id",
            ],
            OPTIONS,
        );
        let result = write.outcomes[0].result.as_ref().unwrap();
        assert!(result.paging.is_none());
        assert!(result.truncated);
        assert_eq!(result.rows.len(), ROW_LIMIT);

        let page = |page| {
            let options = ScriptOptions {
                page_size: 600,
                page,
                ..OPTIONS
            };
            run(
                &c,
                &["SELECT id FROM r ORDER BY id DESC LIMIT 1400"],
                options,
            )
            .outcomes
            .remove(0)
            .result
            .unwrap()
        };
        let first = page(0);
        assert_eq!(first.rows[0], [json!(1500)]);
        let paging = first.paging.unwrap();
        assert!(paging.has_more && paging.total.is_none());
        let last = page(2);
        assert_eq!(last.rows.len(), 200, "the statement's own LIMIT holds");
        assert_eq!(last.rows[0], [json!(300)]);
        assert_eq!(last.paging.unwrap().total, Some(1400));
        // EXPLAIN only describes, so it pages like a read.
        let plan = run(&c, &["EXPLAIN QUERY PLAN SELECT * FROM r"], OPTIONS);
        assert!(plan.outcomes[0].result.as_ref().unwrap().paging.is_some());
    }

    #[test]
    fn results_stop_at_the_byte_budget_with_whole_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        let c = db.open().unwrap();
        // 100 rows of 1,000,000 bytes of text and 10,000 of blob: the budget runs out inside
        // row 67, which is kept (counting the text alone, it would be row 68).
        const TEXT: usize = 1_000_000;
        const BLOB: usize = 10_000;
        let whole = RESULT_BYTE_LIMIT.div_ceil(TEXT + BLOB);
        let series =
            "WITH RECURSIVE s(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM s WHERE x < 100)";
        let cells = format!("hex(zeroblob({})), zeroblob({BLOB})", TEXT / 2);
        let read = format!("{series} SELECT {cells} FROM s");
        let write = format!("{series} INSERT INTO big SELECT {cells} FROM s RETURNING t, b");
        let script = run(
            &c,
            &[&read, "CREATE TEMP TABLE big (t TEXT, b BLOB)", &write],
            OPTIONS,
        );
        let whole_rows = |q: &QueryResult| {
            q.rows.len() == whole
                && q.rows.iter().all(|r| {
                    r[0].as_str().unwrap().len() == TEXT
                        && r[1].as_str().unwrap().len() == 2 + 2 * BLOB
                })
        };

        // A page the budget cut short: no next page reaches the rows past it.
        let read = script.outcomes[0].result.as_ref().unwrap();
        assert!(
            whole_rows(read) && read.truncated,
            "{} rows",
            read.rows.len()
        );
        let paging = read.paging.as_ref().unwrap();
        assert!(!paging.has_more && paging.total.is_none());

        let write = script.outcomes[2].result.as_ref().unwrap();
        assert!(
            whole_rows(write) && write.truncated && write.paging.is_none(),
            "{} rows",
            write.rows.len()
        );
        let written = run(&c, &["SELECT count(*) FROM big"], OPTIONS);
        assert_eq!(rows(&written.outcomes[0]), [[json!(100)]]);
    }

    #[tokio::test]
    async fn counts_the_rows_of_a_read_statement() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), true);
        setup(
            &db,
            "CREATE TABLE r (id INTEGER PRIMARY KEY);
             INSERT INTO r VALUES (1), (2), (3), (4);",
        );
        assert_eq!(
            count_rows(&db, "SELECT * FROM r WHERE id > 1;")
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            count_rows(&db, "WITH c AS (SELECT id FROM r) SELECT * FROM c -- all")
                .await
                .unwrap(),
            4
        );
        assert_eq!(count_rows(&db, "VALUES (1), (2)").await.unwrap(), 2);
        for refused in [
            "DELETE FROM r",
            "SELECT 1; SELECT 2",
            "PRAGMA table_info(r)",
        ] {
            assert!(
                matches!(count_rows(&db, refused).await, Err(AppError::Invalid(_))),
                "{refused}"
            );
        }
    }

    #[test]
    fn stop_interrupts_the_running_statement_and_skips_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        let c = db.open().unwrap();
        let runs = Runs::default();
        let statements = [
            "WITH RECURSIVE s(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM s WHERE x < 1e12) \
             SELECT count(*) FROM s"
                .to_string(),
            "SELECT 1".to_string(),
        ];
        let script = std::thread::scope(|scope| {
            let registered = runs.start("run");
            let job = (*registered).clone();
            job.on_sqlite(&c);
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                assert!(cancel(&runs, "run"));
            });
            let continue_anyway = ScriptOptions {
                continue_on_error: true,
                ..OPTIONS
            };
            run_statements(&c, &job, &statements, continue_anyway)
        });
        assert!(script.cancelled);
        assert_eq!(script.outcomes.len(), 1);
        assert_eq!(script.outcomes[0].status, Status::Cancelled);
        assert!(script.outcomes[0].error.is_none());
        assert!(!cancel(&runs, "run"), "a finished run is gone");
    }

    #[test]
    fn shell_commands_and_joined_statements_are_refused_unrun() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        setup(&db, "CREATE TABLE t (x INTEGER)");
        let c = db.open().unwrap();
        let go_on = ScriptOptions {
            continue_on_error: true,
            ..OPTIONS
        };
        let script = run(
            &c,
            &[
                ".tables",
                "INSERT INTO t VALUES (1); DELETE FROM t",
                "-- nothing",
            ],
            go_on,
        );
        assert!(error(&script.outcomes[0]).contains("SELECT name FROM sqlite_schema"));
        assert!(error(&script.outcomes[1]).contains("more than one statement"));
        assert!(error(&script.outcomes[2]).contains("comment"));
        let count = run(&c, &["SELECT count(*) FROM t"], OPTIONS);
        assert_eq!(rows(&count.outcomes[0]), [[json!(0)]]);
    }

    #[test]
    fn a_trigger_body_with_semicolons_is_one_statement() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), false);
        setup(
            &db,
            "CREATE TABLE t (x INTEGER); CREATE TABLE log (x INTEGER, n INTEGER);",
        );
        let c = db.open().unwrap();
        let script = run(
            &c,
            &[
                "CREATE TRIGGER t_log AFTER INSERT ON t BEGIN\n  \
                   INSERT INTO log VALUES (new.x, 0);\n  \
                   UPDATE log SET n = n + 1;\nEND;",
                "INSERT INTO t VALUES (7)",
                "SELECT x, n FROM log",
            ],
            OPTIONS,
        );
        assert_eq!(script.outcomes.len(), 3, "{:?}", script.outcomes[0].error);
        assert_eq!(
            script.outcomes[1].result.as_ref().unwrap().affected,
            Some(1)
        );
        assert_eq!(rows(&script.outcomes[2]), [[json!(7), json!(1)]]);
    }

    #[tokio::test]
    async fn a_read_only_connection_is_refused_writes_by_the_app_and_by_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), true);
        let other = dir.path().join("other.db");
        std::fs::File::create(&other).unwrap();
        setup(&db, "CREATE TABLE t (x INTEGER)");

        let conn = crate::db::sqlite::tests::connection(&dir.path().join("test.db"), true);
        let refused = run_script(
            &db,
            &Runs::default(),
            &conn,
            "r",
            vec!["SELECT 1".into(), "DELETE FROM t".into()],
            OPTIONS,
        )
        .await;
        assert!(matches!(refused, Err(AppError::Invalid(_))));

        // What the statement check lets through, SQLite refuses itself, in attached files too.
        let c = db.open().unwrap();
        let attach = format!("ATTACH '{}' AS other", other.display());
        let script = run(
            &c,
            &["DELETE FROM t", &attach, "CREATE TABLE other.u (x)"],
            ScriptOptions {
                continue_on_error: true,
                ..OPTIONS
            },
        );
        assert!(error(&script.outcomes[0]).contains("readonly"));
        assert_eq!(script.outcomes[1].status, Status::Ok);
        assert!(error(&script.outcomes[2]).contains("readonly"));
    }

    #[test]
    fn an_attached_file_with_names_that_are_not_utf8_is_refused_instead_of_crashing() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), true);
        let bad = dir.path().join("bad.db");
        let raw = rusqlite::Connection::open(&bad).unwrap();
        raw.execute_batch(
            "CREATE TABLE t (a);
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE TABLE t (' || CAST(x'ff' AS TEXT) || ')';",
        )
        .unwrap();
        drop(raw);
        let c = db.open().unwrap();
        let attach = format!("-- the bad file\nattach '{}' AS other", bad.display());
        let script = run(
            &c,
            &[&attach, "SELECT * FROM other.t"],
            ScriptOptions {
                continue_on_error: true,
                ..OPTIONS
            },
        );
        assert!(error(&script.outcomes[0]).contains("UTF-8"));
        // Detached again, so nothing reads its names.
        assert!(error(&script.outcomes[1]).contains("no such table"));
    }
}
