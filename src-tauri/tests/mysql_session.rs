//! A MySQL query tab's kept session: what carries over between runs, the transaction state the
//! server reports, Commit and Rollback, pages, Count and export on it, Stop, ending it, a lost
//! connection, and read-only connections. Runs against the MySQL in dev/docker-compose.yml (or
//! `DBIQUE_MYSQL=host:port`) with DBIQUE_IT=1, and against a MariaDB with
//! DBIQUE_MARIADB=host:port; both when both are set. Every test works in its own
//! `it_mysql_session_<name>` database and drops it first and last.

use std::time::{Duration, Instant};

use dbique_lib::db::mysql::Db;
use dbique_lib::db::mysql::exec::{Runs, ScriptOptions, ScriptResult, Status, cancel, run_with};
use dbique_lib::db::mysql::exec::{count_rows_with, run_script};
use dbique_lib::db::mysql::tools::query_export::export_query_with;
use dbique_lib::db::postgres::exec::Ran;
use dbique_lib::db::postgres::session::Setup;
use dbique_lib::db::result_export::{ROW_CAP, ResultFormat};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::{AppError, Result};
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
const OPTIONS: ScriptOptions = ScriptOptions {
    continue_on_error: false,
    page_size: 100,
    page: 0,
};

fn address(variable: &str) -> Option<(String, u16)> {
    let value = std::env::var(variable).ok()?;
    let (host, port) = value.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

fn servers() -> Vec<(String, u16)> {
    let mysql = std::env::var("DBIQUE_IT")
        .is_ok_and(|v| v == "1")
        .then(|| address("DBIQUE_MYSQL").unwrap_or(("127.0.0.1".into(), 33306)));
    mysql.into_iter().chain(address("DBIQUE_MARIADB")).collect()
}

fn conn((host, port): &(String, u16), read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-mysql-session".into(),
        folder_id: None,
        kind: Kind::Mysql,
        host: host.clone(),
        port: *port,
        username: Some("root".into()),
        database: Some("mysql".into()),
        tls: false,
        tls_ca_file: None,
        tls_skip_verify: false,
        srv: false,
        production: false,
        read_only,
        auth_database: None,
        file: None,
        ssh: None,
    }
}

fn keep(tab: &str, resumed: bool) -> Setup {
    Setup {
        schema: None,
        keep: Some(tab.into()),
        resumed,
    }
}

/// A session with an empty database of the test's own, holding `t (id INT PRIMARY KEY)`.
struct Ctx {
    session: Session,
    conn: Connection,
    db: String,
    runs: Runs,
}

impl Ctx {
    /// One for each server under test.
    async fn all(name: &str, read_only: bool) -> Vec<Self> {
        let mut all = Vec::new();
        for server in servers() {
            let db = format!("it_mysql_session_{name}");
            let setup = conn(&server, false);
            let session = Session::connect(&setup, Some(PASSWORD)).await.unwrap();
            for sql in [
                format!("DROP DATABASE IF EXISTS {db}"),
                format!("CREATE DATABASE {db}"),
                format!("CREATE TABLE {db}.t (id INT PRIMARY KEY)"),
            ] {
                session.execute(&setup, &sql, None).await.unwrap();
            }
            session.close().await;
            let conn = conn(&server, read_only);
            all.push(Self {
                session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
                conn,
                db,
                runs: Runs::default(),
            });
        }
        all
    }

    fn mysql(&self) -> &Db {
        self.session.mysql_db().unwrap()
    }

    async fn try_run(
        &self,
        id: &str,
        database: &str,
        statements: &[&str],
        options: ScriptOptions,
        setup: &Setup,
    ) -> Result<Ran> {
        let statements: Vec<String> = statements.iter().map(ToString::to_string).collect();
        run_with(
            self.mysql(),
            &self.runs,
            &self.conn,
            id,
            Some(database),
            &statements,
            options,
            setup,
        )
        .await
    }

    /// A run on the session kept for tab `tab`.
    async fn kept(&self, tab: &str, statements: &[&str]) -> Ran {
        self.try_run("run", &self.db, statements, OPTIONS, &keep(tab, true))
            .await
            .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
    }

    /// `kept` for the first run of a tab, which has no session to lose yet.
    async fn first_kept(&self, tab: &str, statements: &[&str]) -> Ran {
        self.try_run("run", &self.db, statements, OPTIONS, &keep(tab, false))
            .await
            .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
    }

    /// The first value of the first row of `sql`, on a pooled connection.
    async fn value(&self, sql: &str) -> Value {
        let ran = self
            .try_run("value", &self.db, &[sql], OPTIONS, &Setup::default())
            .await
            .unwrap();
        first(&ran.script, 0)
    }

    async fn count(&self, tab: &str, sql: &str) -> Result<u64> {
        count_rows_with(self.mysql(), Some(&self.db), sql, &keep(tab, true)).await
    }

    /// Presses Stop on run `id` once it had time to start.
    async fn stop(&self, id: &str) -> bool {
        tokio::time::sleep(Duration::from_millis(500)).await;
        cancel(&self.runs, id).await.unwrap()
    }

    async fn done(self) {
        self.session.close().await;
        let writable = Connection {
            read_only: false,
            ..self.conn
        };
        let cleanup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
        let drop = format!("DROP DATABASE IF EXISTS {}", self.db);
        cleanup.execute(&writable, &drop, None).await.unwrap();
        cleanup.close().await;
    }
}

fn result(r: &ScriptResult, i: usize) -> &QueryResult {
    r.outcomes[i]
        .result
        .as_ref()
        .unwrap_or_else(|| panic!("statement {i}: {:?}", r.outcomes[i].error))
}

fn first(r: &ScriptResult, i: usize) -> Value {
    result(r, i).rows[0][0].clone()
}

fn statuses(r: &ScriptResult) -> Vec<Status> {
    r.outcomes.iter().map(|o| o.status).collect()
}

#[tokio::test]
async fn variables_settings_temporary_tables_and_prepared_statements_carry_over() {
    for ctx in Ctx::all("carry", false).await {
        let ran = ctx
            .first_kept(
                "a",
                &[
                    "SET @x = 7",
                    "SET SESSION group_concat_max_len = 12345",
                    "CREATE TEMPORARY TABLE scratch AS SELECT 1 AS n UNION SELECT 2",
                    "PREPARE p FROM 'SELECT 3 AS three'",
                ],
            )
            .await;
        assert!(!ran.transaction && !ran.lost && !ran.ended);
        let ran = ctx
            .kept(
                "a",
                &[
                    "SELECT @x",
                    "SELECT @@group_concat_max_len",
                    "SELECT COUNT(*) FROM scratch",
                    "EXECUTE p",
                ],
            )
            .await;
        let values: Vec<_> = (0..4).map(|i| first(&ran.script, i)).collect();
        assert_eq!(values, [json!(7), json!(12345), json!(2), json!(3)]);
        assert!(!ran.lost);

        // Another tab, and a tab that keeps nothing, have connections of their own.
        let other = ctx.first_kept("b", &["SELECT @x"]).await;
        assert_eq!(first(&other.script, 0), Value::Null);
        assert_eq!(ctx.value("SELECT @x").await, Value::Null);
        // What the pool lends is reset as before, whatever a run left on it.
        for _ in 0..3 {
            let left = ctx
                .try_run(
                    "run",
                    &ctx.db,
                    &["SELECT @y", "SET @y = 1"],
                    OPTIONS,
                    &Setup::default(),
                )
                .await
                .unwrap();
            assert_eq!(first(&left.script, 0), Value::Null);
        }
        ctx.done().await;
    }
}

#[tokio::test]
async fn warnings_of_one_run_are_there_for_the_next() {
    for ctx in Ctx::all("warnings", false).await {
        ctx.first_kept(
            "a",
            &[
                "INSERT INTO t VALUES (1)",
                "INSERT IGNORE INTO t VALUES (1)",
            ],
        )
        .await;
        let ran = ctx.kept("a", &["SHOW WARNINGS"]).await;
        assert_eq!(result(&ran.script, 0).rows[0][1], json!(1062));
        ctx.done().await;
    }
}

#[tokio::test]
async fn the_transaction_state_is_the_servers() {
    for ctx in Ctx::all("state", false).await {
        let open = async |statements: &[&str]| {
            let ran = ctx.kept("a", statements).await;
            assert!(!ran.ended, "{statements:?}");
            ran.transaction
        };
        ctx.first_kept("a", &["SELECT 1"]).await;
        assert!(open(&["BEGIN"]).await);
        assert!(open(&["INSERT INTO t VALUES (1)"]).await);
        // An error leaves it open, and says nothing about it itself.
        assert!(open(&["SELECT nope"]).await);
        // DDL commits it.
        assert!(!open(&["CREATE TABLE u (id INT)"]).await);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(1));
        // Also DDL that then fails.
        assert!(
            !open(&[
                "BEGIN",
                "INSERT INTO t VALUES (2)",
                "CREATE TABLE u (id INT)"
            ])
            .await
        );
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(2));

        assert!(open(&["START TRANSACTION", "COMMIT AND CHAIN"]).await);
        assert!(!open(&["ROLLBACK"]).await);

        // Without autocommit the first statement that touches a table opens one.
        assert!(!open(&["SET autocommit = 0"]).await);
        assert!(!open(&["SELECT 1"]).await);
        assert!(open(&["SELECT * FROM t"]).await);
        assert!(!open(&["COMMIT"]).await);
        assert!(open(&["INSERT INTO t VALUES (3)"]).await);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(2));
        // Rollback in the header ends this one too.
        assert!(!ctx.mysql().finish_kept("a", false).await.unwrap());
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(2));
        assert!(open(&["INSERT INTO t VALUES (3)", "SELECT 1"]).await);
        assert!(!open(&["SET autocommit = 1"]).await);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(3));
        ctx.done().await;
    }
}

#[tokio::test]
async fn commit_and_rollback_end_the_open_transaction() {
    for ctx in Ctx::all("finish", false).await {
        let ran = ctx
            .first_kept("a", &["BEGIN", "INSERT INTO t VALUES (1)"])
            .await;
        assert!(ran.transaction && !ran.script.rolled_back);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(0));
        assert!(!ctx.mysql().finish_kept("a", true).await.unwrap());
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(1));

        ctx.kept("a", &["BEGIN", "INSERT INTO t VALUES (2)"]).await;
        assert!(!ctx.mysql().finish_kept("a", false).await.unwrap());
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(1));
        // It was the session's own: the rest of it stays.
        ctx.kept("a", &["SET @x = 5", "SET SESSION completion_type = 1"])
            .await;
        // `completion_type` would chain a new transaction (or close the connection).
        ctx.kept("a", &["BEGIN", "INSERT INTO t VALUES (3)"]).await;
        assert!(!ctx.mysql().finish_kept("a", true).await.unwrap());
        let ran = ctx.kept("a", &["SELECT @x"]).await;
        assert_eq!(first(&ran.script, 0), json!(5));
        assert!(!ran.transaction && !ran.lost);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(2));

        // A Commit the server refuses rolls back, by closing the connection when nothing else does.
        ctx.kept("a", &["XA START 'it'", "INSERT INTO t VALUES (4)"])
            .await;
        let e = ctx.mysql().finish_kept("a", true).await.unwrap_err();
        assert!(e.to_string().contains("rolled back"), "{e}");
        assert!(ctx.kept("a", &["SELECT 1"]).await.lost);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(2));

        // Nothing kept: a Rollback has nothing to do, but a Commit did not commit.
        assert!(!ctx.mysql().finish_kept("none", false).await.unwrap());
        assert!(ctx.mysql().finish_kept("none", true).await.is_err());
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_deadlock_shows_that_the_transaction_was_rolled_back() {
    for ctx in Ctx::all("deadlock", false).await {
        ctx.first_kept("a", &["INSERT INTO t VALUES (1), (2)"])
            .await;
        ctx.first_kept("b", &["SELECT 1"]).await;
        let lock = |id: u8| format!("SELECT * FROM t WHERE id = {id} FOR UPDATE");
        ctx.kept("a", &["BEGIN", &lock(1)]).await;
        ctx.kept("b", &["BEGIN", &lock(2)]).await;
        let (l1, l2) = (lock(1), lock(2));
        let (a, b) = tokio::join!(async { ctx.kept("a", &[&l2]).await }, async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            ctx.kept("b", &[&l1]).await
        });
        let (lost, won) = if a.script.outcomes[0].status == Status::Error {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(statuses(&lost.script), [Status::Error]);
        assert!(!lost.transaction && lost.script.rolled_back && !lost.ended);
        assert!(won.transaction && !won.script.rolled_back);
        ctx.done().await;
    }
}

#[tokio::test]
async fn pages_count_and_export_read_the_kept_session() {
    for ctx in Ctx::all("read", false).await {
        let rows: Vec<_> = (1..=250).map(|i| format!("({i})")).collect();
        let insert = format!("INSERT INTO t VALUES {}", rows.join(","));
        ctx.first_kept(
            "a",
            &["CREATE TEMPORARY TABLE scratch (n INT)", "BEGIN", &insert],
        )
        .await;
        ctx.kept("a", &["INSERT INTO scratch SELECT id FROM t"])
            .await;
        // Uncommitted rows, and a table only this connection has.
        for table in ["SELECT * FROM t", "SELECT n FROM scratch ORDER BY n"] {
            let page = ScriptOptions { page: 2, ..OPTIONS };
            let ran = ctx
                .try_run("page", &ctx.db, &[table], page, &keep("a", true))
                .await
                .unwrap();
            assert_eq!(result(&ran.script, 0).rows.len(), 50, "{table}");
            assert_eq!(first(&ran.script, 0), json!(201));
            assert!(ran.transaction);
            assert_eq!(ctx.count("a", table).await.unwrap(), 250);

            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("r.csv");
            let job = ctx.runs.start("export");
            let report = export_query_with(
                ctx.mysql(),
                Some(&ctx.db),
                table,
                ResultFormat::Csv,
                &path,
                ROW_CAP,
                &job,
                &keep("a", true),
            )
            .await
            .unwrap();
            assert_eq!(report.rows, 250);
        }
        // A count the wrapper cannot do (a repeated column name), and one that fails.
        let join = "SELECT * FROM t a JOIN t b ON a.id = b.id";
        assert_eq!(ctx.count("a", join).await.unwrap(), 250);
        assert!(ctx.count("a", "SELECT * FROM missing").await.is_err());
        let ran = ctx.kept("a", &["SELECT COUNT(*) FROM t"]).await;
        assert!(ran.transaction && !ran.lost);
        assert_eq!(first(&ran.script, 0), json!(250));
        ctx.mysql().finish_kept("a", false).await.unwrap();

        // Without autocommit reading opens a transaction: the count ends the one it opened.
        ctx.kept("a", &["SET autocommit = 0"]).await;
        assert_eq!(ctx.count("a", "SELECT * FROM t").await.unwrap(), 0);
        assert!(!ctx.kept("a", &["SELECT 1"]).await.transaction);
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_count_that_runs_out_of_time_leaves_the_session_as_it_was() {
    for ctx in Ctx::all("timeout", false).await {
        let limits = "SELECT CONCAT_WS(',', @@autocommit, @@session.lock_wait_timeout, @x)";
        let ran = ctx
            .first_kept(
                "a",
                &["SET @x = 1", limits, "BEGIN", "INSERT INTO t VALUES (1)"],
            )
            .await;
        let before = first(&ran.script, 1);
        // The repeated name makes it count the rows as they come, one each second.
        let slow = "SELECT a.id, b.id, SLEEP(1) FROM t a JOIN t b JOIN \
             (SELECT TABLE_NAME FROM information_schema.TABLES LIMIT 60) c";
        let e = ctx.count("a", slow).await.unwrap_err();
        assert!(e.to_string().contains("30 s"), "{e}");
        let ran = ctx.kept("a", &["SELECT COUNT(*) FROM t", limits]).await;
        assert!(ran.transaction && !ran.lost);
        assert_eq!(first(&ran.script, 0), json!(1));
        assert_eq!(first(&ran.script, 1), before);
        ctx.done().await;
    }
}

#[tokio::test]
async fn stop_ends_the_statement_and_not_the_session() {
    for ctx in Ctx::all("stop", false).await {
        ctx.first_kept("a", &["SET @x = 1", "BEGIN", "INSERT INTO t VALUES (1)"])
            .await;
        let started = Instant::now();
        // Reads until it is stopped.
        let slow = "SELECT COUNT(*) FROM t WHERE SLEEP(20) = 0 OR id = 0";
        let run = async { ctx.kept("a", &[slow, "SELECT 2"]).await };
        let (ran, stopped) = tokio::join!(run, ctx.stop("run"));
        assert!(stopped && started.elapsed() < Duration::from_secs(10));
        assert!(ran.script.cancelled && ran.script.outcomes.len() == 1);
        assert!(ran.transaction && !ran.lost && !ran.ended);
        let ran = ctx
            .kept("a", &["SELECT @x", "SELECT COUNT(*) FROM t"])
            .await;
        assert_eq!(first(&ran.script, 0), json!(1));
        assert_eq!(first(&ran.script, 1), json!(1));

        // A Stop that comes as its statement ends hits neither that run's successor nor the
        // transaction, whichever way it falls.
        let mut late = 0;
        for i in 0..60u64 {
            let (ran, _) = tokio::join!(ctx.kept("a", &["DO SLEEP(0.02)"]), async {
                tokio::time::sleep(Duration::from_millis(10 + i % 30)).await;
                cancel(&ctx.runs, "run").await.unwrap()
            });
            late += usize::from(ran.script.outcomes[0].status == Status::Ok);
            let next = ctx
                .try_run(
                    "next",
                    &ctx.db,
                    &["SELECT COUNT(*) + SLEEP(0.005) FROM t"],
                    OPTIONS,
                    &keep("a", true),
                )
                .await
                .unwrap();
            assert_eq!(statuses(&next.script), [Status::Ok], "round {i}");
            assert_eq!(first(&next.script, 0), json!(1), "round {i}");
            assert!(next.transaction && !next.lost);
        }
        assert!(late > 0, "no Stop came late");

        // One pressed while a count still holds the connection does not end the count.
        let counting = "SELECT a.id, b.id, SLEEP(2) FROM t a JOIN t b";
        let count = async { ctx.count("a", counting).await.unwrap() };
        let run = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            ctx.try_run("wait", &ctx.db, &["SELECT 1"], OPTIONS, &keep("a", true))
                .await
                .unwrap()
        };
        let (counted, waited, _) = tokio::join!(count, run, ctx.stop("wait"));
        assert_eq!(counted, 1);
        assert!(waited.script.cancelled && waited.script.outcomes.is_empty());
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_locking_read_past_the_row_cap_locks_every_row() {
    for ctx in Ctx::all("locks", false).await {
        let rows: Vec<_> = (1..=3000).map(|i| format!("({i})")).collect();
        let insert = format!("INSERT INTO t VALUES {}", rows.join(","));
        let ran = ctx
            .first_kept("a", &[&insert, "BEGIN", "SELECT * FROM t FOR UPDATE"])
            .await;
        assert!(result(&ran.script, 2).truncated && ran.transaction);
        let last = ctx
            .first_kept(
                "b",
                &[
                    "SET SESSION innodb_lock_wait_timeout = 1",
                    "UPDATE t SET id = 5000 WHERE id = 3000",
                ],
            )
            .await;
        assert_eq!(statuses(&last.script), [Status::Ok, Status::Error]);
        ctx.done().await;
    }
}

#[tokio::test]
async fn ending_a_session_rolls_back_and_frees_its_locks() {
    for ctx in Ctx::all("end", false).await {
        let taken = [
            "SET SESSION innodb_lock_wait_timeout = 1",
            "INSERT INTO t VALUES (1)",
        ];
        for how in ["end", "close"] {
            ctx.first_kept("a", &["BEGIN", "INSERT INTO t VALUES (1)"])
                .await;
            let ran = ctx.first_kept("b", &taken).await;
            assert_eq!(statuses(&ran.script), [Status::Ok, Status::Error]);
            if how == "end" {
                ctx.mysql().end_kept("a");
            } else {
                // What disconnecting and saving the connection do.
                ctx.mysql().close();
            }
            let started = Instant::now();
            while statuses(&ctx.first_kept("c", &taken).await.script)[1] != Status::Ok {
                assert!(started.elapsed() < Duration::from_secs(8), "{how}: locked");
            }
            ctx.first_kept("c", &["DELETE FROM t"]).await;
            assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(0));
        }
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_dropped_connection_is_reported_lost_and_nothing_runs_twice() {
    for ctx in Ctx::all("lost", false).await {
        let begin = async || {
            let ran = ctx
                .kept(
                    "a",
                    &[
                        "SELECT CONNECTION_ID()",
                        "SET @x = 1",
                        "BEGIN",
                        "INSERT INTO t VALUES (1)",
                    ],
                )
                .await;
            first(&ran.script, 0)
        };
        let kill = async |id: Value| {
            ctx.try_run(
                "kill",
                &ctx.db,
                &[&format!("KILL {id}")],
                OPTIONS,
                &Setup::default(),
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
        };
        ctx.first_kept("a", &["SELECT 1"]).await;
        kill(begin().await).await;
        let ran = ctx
            .kept("a", &["SELECT @x", "INSERT INTO t VALUES (10)"])
            .await;
        assert!(ran.lost && !ran.ended && !ran.transaction);
        assert_eq!(first(&ran.script, 0), Value::Null);
        assert_eq!(ctx.value("SELECT GROUP_CONCAT(id) FROM t").await, "10");
        // Said once.
        assert!(!ctx.kept("a", &["SELECT 1"]).await.lost);

        // Count and Commit say so instead of answering from a new connection, and the next run
        // still does.
        kill(begin().await).await;
        let e = ctx.count("a", "SELECT * FROM t").await.unwrap_err();
        assert!(
            matches!(&e, AppError::Connection(m) if m.contains("lost")),
            "{e}"
        );
        assert!(ctx.mysql().finish_kept("a", true).await.is_err());
        assert!(ctx.kept("a", &["SELECT 1"]).await.lost);
        kill(begin().await).await;
        assert!(ctx.mysql().finish_kept("a", true).await.is_err());
        assert!(ctx.kept("a", &["SELECT 1"]).await.lost);
        assert_eq!(ctx.value("SELECT GROUP_CONCAT(id) FROM t").await, "10");

        // It drops while a statement runs: that one fails, and is not run again.
        let id = begin().await;
        let (ran, ()) = tokio::join!(
            ctx.kept("a", &["INSERT INTO t SELECT 20 + SLEEP(3)"]),
            async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                kill(id).await;
            }
        );
        assert_eq!(statuses(&ran.script), [Status::Error]);
        assert!(ran.lost && ran.ended && !ran.transaction);
        assert_eq!(ctx.value("SELECT GROUP_CONCAT(id) FROM t").await, "10");

        // The server's own timeout.
        ctx.first_kept("a", &["SET SESSION wait_timeout = 1"]).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(ctx.kept("a", &["SELECT 1"]).await.lost);

        // The connection's session was closed under the tab.
        ctx.mysql().close();
        assert!(ctx.kept("a", &["SELECT 1"]).await.lost);
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_kept_session_follows_the_tabs_database() {
    for ctx in Ctx::all("follow", false).await {
        let at = async |database: &str, statements: &[&str]| {
            ctx.try_run("run", database, statements, OPTIONS, &keep("a", false))
                .await
                .unwrap()
        };
        let which = "SELECT DATABASE()";
        let ran = at(&ctx.db, &["SET @x = 1", "BEGIN", which]).await;
        assert_eq!(first(&ran.script, 2), json!(ctx.db));
        // `USE` moves the rest of its run; the tab then runs there.
        let ran = at(&ctx.db, &["USE mysql", which]).await;
        assert_eq!(first(&ran.script, 1), json!("mysql"));
        assert_eq!(first(&at("mysql", &[which]).await.script, 0), "mysql");
        // The tab's chip, a page or a count of a result from another database, and back.
        let ran = at(&ctx.db, &[which, "SELECT @x"]).await;
        assert_eq!(first(&ran.script, 0), json!(ctx.db));
        assert_eq!(first(&ran.script, 1), json!(1));
        assert!(ran.transaction, "moving ends no transaction");
        let counted = count_rows_with(
            ctx.mysql(),
            Some("information_schema"),
            "SELECT * FROM (SELECT DATABASE() AS d) q WHERE d = 'information_schema'",
            &keep("a", true),
        )
        .await
        .unwrap();
        assert_eq!(counted, 1);
        // A stopped or failed script may have moved on or not: the next run says where it is.
        at(&ctx.db, &["USE mysql", "SELECT nope"]).await;
        assert_eq!(first(&at(&ctx.db, &[which]).await.script, 0), json!(ctx.db));

        // A database that is gone fails the run and leaves the session.
        let gone = ctx
            .try_run("run", "it_no_such_db", &[which], OPTIONS, &keep("a", true))
            .await;
        assert!(gone.is_err());
        let ran = at(&ctx.db, &["SELECT @x", which]).await;
        assert_eq!(first(&ran.script, 0), json!(1));
        assert_eq!(first(&ran.script, 1), json!(ctx.db));
        ctx.done().await;
    }
}

#[tokio::test]
async fn columns_of_a_temporary_table_do_not_point_at_the_table_it_hides() {
    for ctx in Ctx::all("hides", false).await {
        let table = |ran: &Ran| {
            let sources = result(&ran.script, 0).sources.as_ref().unwrap();
            sources[0].table.clone()
        };
        let ran = ctx.first_kept("a", &["SELECT * FROM t"]).await;
        assert_eq!(table(&ran).as_deref(), Some("t"));
        ctx.kept("a", &["CREATE TEMPORARY TABLE t (id INT PRIMARY KEY)"])
            .await;
        assert_eq!(table(&ctx.kept("a", &["SELECT * FROM t"]).await), None);
        ctx.kept("a", &["DROP TEMPORARY TABLE t"]).await;
        let ran = ctx.kept("a", &["SELECT * FROM t"]).await;
        assert_eq!(table(&ran).as_deref(), Some("t"));
        ctx.done().await;
    }
}

#[tokio::test]
async fn read_only_connections_refuse_writes_on_a_kept_session_too() {
    for ctx in Ctx::all("readonly", true).await {
        let refused = ctx
            .try_run(
                "run",
                &ctx.db,
                &["INSERT INTO t VALUES (1)"],
                OPTIONS,
                &keep("a", false),
            )
            .await;
        assert!(refused.is_err());
        // The kept connection starts read-only like the pooled ones, also inside a transaction.
        let ran = ctx
            .first_kept(
                "a",
                &["BEGIN", "SELECT * FROM t", "SELECT * FROM t FOR UPDATE"],
            )
            .await;
        assert!(ran.transaction);
        let variable = "SHOW SESSION VARIABLES WHERE Variable_name IN \
             ('transaction_read_only', 'tx_read_only')";
        let ran = ctx.kept("a", &[variable]).await;
        for row in &result(&ran.script, 0).rows {
            assert_eq!(row[1], json!("ON"));
        }
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_tab_that_keeps_nothing_still_leaves_nothing_open() {
    for ctx in Ctx::all("off", false).await {
        let statements = ["BEGIN".to_string(), "INSERT INTO t VALUES (1)".into()];
        let script = run_script(
            ctx.mysql(),
            &ctx.runs,
            &ctx.conn,
            "run",
            Some(&ctx.db),
            &statements,
            OPTIONS,
        )
        .await
        .unwrap();
        assert_eq!(statuses(&script), [Status::Ok, Status::Ok]);
        let ran = ctx
            .try_run(
                "run",
                &ctx.db,
                &["BEGIN", "INSERT INTO t VALUES (1)"],
                OPTIONS,
                &Setup::default(),
            )
            .await
            .unwrap();
        assert!(!ran.transaction && !ran.lost && !ran.ended && !ran.script.rolled_back);
        assert_eq!(ctx.value("SELECT COUNT(*) FROM t").await, json!(0));
        ctx.done().await;
    }
}
