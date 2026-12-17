//! A SQLite query tab's kept session on database files in a temporary directory: what carries
//! over between runs, Commit and Rollback, pages, Count and export on it, ending it, Stop inside
//! its transaction, read-only connections and a session closed under the tab. No server needed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dbique_lib::db::mysql::exec::{Job, Runs, ScriptOptions, ScriptResult, Status};
use dbique_lib::db::postgres::exec::Ran;
use dbique_lib::db::postgres::session::Setup;
use dbique_lib::db::result_export::{ROW_CAP, ResultFormat};
use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::exec::{cancel, count_rows_with, run_with};
use dbique_lib::db::sqlite::tools::transfer::export_query;
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};
use tempfile::TempDir;

const OPTIONS: ScriptOptions = ScriptOptions {
    continue_on_error: false,
    page_size: 100,
    page: 0,
};

/// Never ends, so only `Stop` ends a statement that reads it.
const ENDLESS: &str = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) \
     SELECT count(*) FROM c";

fn conn(file: &Path, read_only: bool) -> Connection {
    Connection {
        id: "c".into(),
        name: "it-sqlite-session".into(),
        folder_id: None,
        kind: Kind::Sqlite,
        host: String::new(),
        port: 0,
        username: None,
        database: None,
        tls: false,
        tls_ca_file: None,
        tls_skip_verify: false,
        srv: false,
        production: false,
        read_only,
        auth_database: None,
        file: Some(file.display().to_string()),
        attached: Vec::new(),
        ssh: None,
    }
}

/// A database file that `sql` set up, and a session on it.
struct Ctx {
    dir: TempDir,
    path: PathBuf,
    conn: Connection,
    db: Db,
    runs: Runs,
}

impl Ctx {
    fn new(sql: &str, read_only: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let conn = conn(&path, read_only);
        Self {
            db: Db::new(&conn).unwrap(),
            dir,
            path,
            conn,
            runs: Runs::default(),
        }
    }

    async fn try_run(
        &self,
        statements: &[&str],
        options: ScriptOptions,
        setup: &Setup,
    ) -> dbique_lib::error::Result<Ran> {
        let statements = statements.iter().map(ToString::to_string).collect();
        run_with(
            &self.db, &self.runs, &self.conn, "run", statements, options, setup,
        )
        .await
    }

    /// A run on the session kept for tab `tab`.
    async fn kept(&self, tab: &str, statements: &[&str]) -> Ran {
        self.try_run(statements, OPTIONS, &keep(tab, false))
            .await
            .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
    }

    /// A run on a connection of its own.
    async fn plain(&self, statements: &[&str]) -> Ran {
        self.try_run(statements, OPTIONS, &Setup::default())
            .await
            .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
    }

    /// The first value of the first row of `sql`, on a connection of its own.
    async fn value(&self, sql: &str) -> Value {
        first(&self.plain(&[sql]).await.script, 0)
    }

    /// A connection of another program that never waits for a lock.
    fn other(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(&self.path).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        c
    }
}

#[tokio::test]
async fn a_kept_session_opens_with_the_connections_attached_files() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.db");
    let logs = dir.path().join("logs.db");
    rusqlite::Connection::open(&main).unwrap();
    rusqlite::Connection::open(&logs)
        .unwrap()
        .execute_batch("CREATE TABLE l (n); INSERT INTO l VALUES (5)")
        .unwrap();
    let mut conn = conn(&main, false);
    conn.attached = vec![dbique_lib::store::Attached {
        file: logs.display().to_string(),
        schema: "logs".into(),
    }];
    let (db, runs) = (Db::new(&conn).unwrap(), Runs::default());
    let ran = run_with(
        &db,
        &runs,
        &conn,
        "run",
        vec!["SELECT n FROM logs.l".into()],
        OPTIONS,
        &keep("a", false),
    )
    .await
    .unwrap();
    assert_eq!(first(&ran.script, 0), json!(5));
}

fn keep(tab: &str, resumed: bool) -> Setup {
    Setup {
        schema: None,
        keep: Some(tab.into()),
        resumed,
    }
}

fn first(r: &ScriptResult, i: usize) -> Value {
    let outcome = &r.outcomes[i];
    let result = outcome
        .result
        .as_ref()
        .unwrap_or_else(|| panic!("statement {i}: {:?}", outcome.error));
    result.rows[0][0].clone()
}

#[tokio::test]
async fn a_kept_session_keeps_a_temp_table_a_pragma_an_attached_file_and_a_transaction() {
    let ctx = Ctx::new("CREATE TABLE t (id INTEGER PRIMARY KEY)", false);
    let other = ctx.dir.path().join("o.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE o (n); INSERT INTO o VALUES (7)")
        .unwrap();
    let attach = format!("ATTACH '{}' AS other", other.display());
    let ran = ctx
        .kept(
            "a",
            &[
                "CREATE TEMP TABLE scratch AS SELECT 1 AS n",
                "PRAGMA foreign_keys = OFF",
                &attach,
                "BEGIN",
                "INSERT INTO t VALUES (1)",
            ],
        )
        .await;
    assert!(ran.transaction && !ran.lost && !ran.ended && !ran.script.rolled_back);

    let ran = ctx
        .kept(
            "a",
            &[
                "SELECT n FROM scratch",
                "PRAGMA foreign_keys",
                "SELECT n FROM other.o",
                "SELECT count(*) FROM t",
            ],
        )
        .await;
    let values: Vec<Value> = (0..4).map(|i| first(&ran.script, i)).collect();
    assert_eq!(values, [json!(1), json!(0), json!(7), json!(1)]);
    assert!(ran.transaction);
    // Another tab has none of it, and does not see the uncommitted row.
    let ran = ctx.plain(&["SELECT n FROM scratch"]).await;
    assert_eq!(ran.script.outcomes[0].status, Status::Error);
    assert_eq!(ctx.value("PRAGMA foreign_keys").await, json!(1));
    assert_eq!(ctx.value("SELECT count(*) FROM t").await, json!(0));

    assert!(!ctx.db.finish_kept("a", true).await.unwrap());
    assert_eq!(ctx.value("SELECT count(*) FROM t").await, json!(1));

    let ran = ctx.kept("a", &["BEGIN", "DELETE FROM t"]).await;
    assert!(ran.transaction);
    assert!(!ctx.db.finish_kept("a", false).await.unwrap());
    assert_eq!(ctx.value("SELECT count(*) FROM t").await, json!(1));
    // With no transaction open, both have nothing to do; the temporary table stays.
    assert!(!ctx.db.finish_kept("a", true).await.unwrap());
    assert!(!ctx.db.finish_kept("a", false).await.unwrap());
    let ran = ctx.kept("a", &["SELECT n FROM scratch"]).await;
    assert_eq!(first(&ran.script, 0), json!(1));
}

#[tokio::test]
async fn pages_count_and_export_read_the_kept_connection() {
    let ctx = Ctx::new("CREATE TABLE t (id INTEGER PRIMARY KEY)", false);
    ctx.kept(
        "a",
        &[
            "CREATE TEMP TABLE r AS WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c \
             WHERE x < 250) SELECT x FROM c",
            "BEGIN",
            "INSERT INTO t VALUES (1), (2)",
        ],
    )
    .await;
    let page = ScriptOptions { page: 1, ..OPTIONS };
    let ran = ctx
        .try_run(&["SELECT x FROM r ORDER BY x"], page, &keep("a", true))
        .await
        .unwrap();
    let rows = &ran.script.outcomes[0].result.as_ref().unwrap().rows;
    assert_eq!((rows.len(), rows[0][0].clone()), (100, json!(101)));
    assert!(ran.transaction);

    let n = count_rows_with(&ctx.db, "SELECT * FROM r", &keep("a", true))
        .await
        .unwrap();
    assert_eq!(n, 250);
    // Counting reads what the transaction wrote, and leaves it open.
    let n = count_rows_with(&ctx.db, "SELECT * FROM t", &keep("a", true))
        .await
        .unwrap();
    assert_eq!(n, 2);
    assert!(ctx.kept("a", &["SELECT 1"]).await.transaction);
    // Another connection has no such table.
    assert!(
        count_rows_with(&ctx.db, "SELECT * FROM r", &Setup::default())
            .await
            .is_err()
    );

    let path = ctx.dir.path().join("r.csv");
    let report = export_query(
        &ctx.db,
        "SELECT x FROM r WHERE x <= 3 ORDER BY x",
        ResultFormat::Csv,
        &path,
        ROW_CAP,
        &Job::default(),
        &keep("a", true),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 3);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "x\n1\n2\n3\n");
}

#[tokio::test]
async fn ending_rolls_back_and_releases_the_write_lock() {
    let ctx = Ctx::new("CREATE TABLE t (id INTEGER PRIMARY KEY)", false);
    for tab in ["a", "b"] {
        let ran = ctx
            .kept(tab, &["BEGIN", "INSERT INTO t DEFAULT VALUES"])
            .await;
        assert!(ran.transaction);
        let locked = ctx.other().execute("INSERT INTO t DEFAULT VALUES", []);
        assert!(locked.is_err(), "the open transaction holds the write lock");
        if tab == "a" {
            ctx.db.end_kept("a");
        } else {
            // Closing the connection's session closes what every tab keeps.
            ctx.db.close();
        }
        ctx.other()
            .execute("INSERT INTO t DEFAULT VALUES", [])
            .unwrap();
    }
    // Both kept inserts were rolled back; the two of the other program stayed.
    assert_eq!(ctx.value("SELECT count(*) FROM t").await, json!(2));
    // Nothing to end, nothing to commit.
    ctx.db.end_kept("a");
    assert!(ctx.db.finish_kept("a", true).await.is_err());
    assert!(!ctx.db.finish_kept("a", false).await.unwrap());
}

#[tokio::test]
async fn a_commit_that_does_not_commit_is_an_error_and_rolls_back() {
    let ctx = Ctx::new(
        "CREATE TABLE p (id INTEGER PRIMARY KEY);
         CREATE TABLE ch (p REFERENCES p DEFERRABLE INITIALLY DEFERRED)",
        false,
    );
    let ran = ctx.kept("a", &["BEGIN", "INSERT INTO ch VALUES (9)"]).await;
    assert!(ran.transaction);
    let e = ctx.db.finish_kept("a", true).await.unwrap_err();
    assert!(e.to_string().contains("rolled back"), "{e}");
    assert!(!ctx.kept("a", &["SELECT 1"]).await.transaction);
    assert_eq!(ctx.value("SELECT count(*) FROM ch").await, json!(0));
}

#[tokio::test]
async fn stop_inside_a_transaction_reports_the_state_it_left() {
    let ctx = Ctx::new("CREATE TABLE t (n)", false);
    ctx.kept("a", &["BEGIN", "INSERT INTO t VALUES (1)"]).await;
    let stop = || async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(cancel(&ctx.runs, "run"));
    };

    // A stopped read leaves the transaction open.
    let (ran, ()) = tokio::join!(ctx.kept("a", &[ENDLESS, "SELECT 2"]), stop());
    assert!(ran.script.cancelled);
    assert_eq!(ran.script.outcomes.len(), 1);
    assert_eq!(ran.script.outcomes[0].status, Status::Cancelled);
    assert!(ran.transaction && !ran.script.rolled_back && !ran.lost && !ran.ended);

    // A stopped write takes the whole transaction back with it, and the run says so.
    let sql = format!("INSERT INTO t {ENDLESS}");
    let write = [sql.as_str()];
    let (ran, ()) = tokio::join!(ctx.kept("a", &write), stop());
    assert!(ran.script.cancelled);
    assert!(!ran.transaction && ran.script.rolled_back);
    assert_eq!(ctx.value("SELECT count(*) FROM t").await, json!(0));
    // The connection goes on: a later run neither stops nor lost anything.
    let ran = ctx.kept("a", &["SELECT 3"]).await;
    assert_eq!(first(&ran.script, 0), json!(3));
    assert!(!ran.lost);
}

#[tokio::test]
async fn read_only_refuses_writes_on_a_kept_session_too() {
    let ctx = Ctx::new("CREATE TABLE t (n); INSERT INTO t VALUES (1)", true);
    let refused = ctx
        .try_run(
            &["BEGIN", "INSERT INTO t VALUES (2)"],
            OPTIONS,
            &keep("a", false),
        )
        .await;
    assert!(matches!(refused, Err(AppError::Invalid(_))), "{refused:?}");
    let ran = ctx.kept("a", &["BEGIN", "SELECT count(*) FROM t"]).await;
    assert_eq!(first(&ran.script, 1), json!(1));
    assert!(ran.transaction);
    assert!(!ctx.db.finish_kept("a", true).await.unwrap());
}

#[tokio::test]
async fn a_kept_session_closed_under_the_tab_is_reported_lost() {
    let ctx = Ctx::new("CREATE TABLE t (n)", false);
    ctx.kept("a", &["CREATE TEMP TABLE scratch AS SELECT 1 AS n"])
        .await;
    // The connection's session is closed under the tab (disconnect, an edit).
    ctx.db.close();
    // A tab that never opened one just opens it.
    let n = count_rows_with(&ctx.db, "SELECT 1", &keep("fresh", false))
        .await
        .unwrap();
    assert_eq!(n, 1);
    // One that used it is told by its run, which is on the new connection.
    let ran = ctx
        .try_run(&["SELECT n FROM scratch"], OPTIONS, &keep("a", true))
        .await
        .unwrap();
    assert!(ran.lost && !ran.ended);
    assert_eq!(ran.script.outcomes[0].status, Status::Error);
    // Said once: the connection after it is the tab's.
    let ran = ctx
        .try_run(&["SELECT 1"], OPTIONS, &keep("a", true))
        .await
        .unwrap();
    assert!(!ran.lost);
    // A count is not answered from a new connection.
    ctx.db.close();
    let e = count_rows_with(&ctx.db, "SELECT * FROM scratch", &keep("a", true))
        .await
        .unwrap_err();
    assert!(matches!(e, AppError::Connection(_)), "{e}");
    let n = count_rows_with(&ctx.db, "SELECT 1", &keep("a", true))
        .await
        .unwrap();
    assert_eq!(n, 1);
    // A Commit with the connection gone did not commit.
    ctx.db.close();
    assert!(matches!(
        ctx.db.finish_kept("a", true).await,
        Err(AppError::Connection(_))
    ));
}
