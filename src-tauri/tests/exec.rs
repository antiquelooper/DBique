//! MySQL scripts, cancelling, and paging with counts against the MySQL
//! in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Every test works in its own
//! `it_exec_<name>` database and drops it first and last.

use std::time::{Duration, Instant};

use dbique_lib::db::mysql::exec::{
    MAX_RESULT_SETS, Runs, ScriptOptions, ScriptResult, Status, cancel, count_rows, run_script,
};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::json;

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

struct Ctx {
    session: Session,
    conn: Connection,
    db: String,
    runs: Runs,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let conn = Connection {
            id: String::new(),
            name: "it".into(),
            folder_id: None,
            kind: Kind::Mysql,
            host: "127.0.0.1".into(),
            port: 33306,
            username: Some("root".into()),
            database: Some("mysql".into()),
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: false,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        };
        let ctx = Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
            db: format!("it_exec_{name}"),
            runs: Runs::default(),
        };
        ctx.sql(&format!("DROP DATABASE IF EXISTS {}", ctx.db))
            .await;
        ctx.sql(&format!("CREATE DATABASE {}", ctx.db)).await;
        Some(ctx)
    }

    async fn sql(&self, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, Some(&self.db_or_mysql(query)))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    /// The database itself cannot be the target of its own `CREATE`/`DROP`.
    fn db_or_mysql(&self, query: &str) -> String {
        if query.contains("DATABASE") {
            "mysql".into()
        } else {
            self.db.clone()
        }
    }

    async fn script(&self, id: &str, statements: &[&str], options: ScriptOptions) -> ScriptResult {
        let statements: Vec<String> = statements.iter().map(ToString::to_string).collect();
        run_script(
            self.session.mysql().unwrap(),
            &self.runs,
            &self.conn,
            id,
            Some(&self.db),
            &statements,
            options,
        )
        .await
        .unwrap()
    }

    async fn done(self) {
        self.sql(&format!("DROP DATABASE IF EXISTS {}", self.db))
            .await;
        self.session.close().await;
    }
}

fn options(page_size: usize, page: usize, continue_on_error: bool) -> ScriptOptions {
    ScriptOptions {
        continue_on_error,
        page_size,
        page,
    }
}

fn statuses(r: &ScriptResult) -> Vec<Status> {
    r.outcomes.iter().map(|o| o.status).collect()
}

fn ids(r: &QueryResult) -> Vec<i64> {
    r.rows.iter().map(|row| row[0].as_i64().unwrap()).collect()
}

#[tokio::test]
async fn script_runs_statements_in_order_on_one_connection() {
    let Some(ctx) = Ctx::new("script").await else {
        return;
    };
    let r = ctx
        .script(
            "script",
            &[
                "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20))",
                "INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c')",
                // Session state carries over because the whole script shares a connection.
                "SET @n = 2",
                "SELECT id, name FROM t WHERE id >= @n ORDER BY id",
                "UPDATE t SET name = 'z' WHERE id = 1",
                "SELECT COUNT(*) AS n FROM t",
                "SHOW TABLES",
            ],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), vec![Status::Ok; 7]);
    assert!(!r.cancelled);
    let ok = |i: usize| r.outcomes[i].result.as_ref().unwrap();
    assert_eq!(ok(0).affected, Some(0));
    assert_eq!(ok(1).affected, Some(3));
    assert_eq!(ids(ok(3)), [2, 3]);
    assert_eq!(ok(4).affected, Some(1));
    assert_eq!(ok(5).rows, [[json!(3)]]);
    assert_eq!(ok(6).rows, [[json!("t")]]);
    // A row-returning SELECT came as a page; SHOW and writes did not.
    assert_eq!(ok(3).paging.as_ref().unwrap().total, Some(2));
    assert!(ok(4).paging.is_none() && ok(6).paging.is_none());
    assert_eq!(r.outcomes[3].rows, 2);
    ctx.done().await;
}

/// the editor's script path refuses writes on a read-only connection before the
/// server sees anything, including `START TRANSACTION READ WRITE`, which would lift the
/// session's READ ONLY default for one transaction.
#[tokio::test]
async fn a_read_only_connection_runs_no_script_that_writes() {
    let Some(ctx) = Ctx::new("readonly").await else {
        return;
    };
    ctx.sql("CREATE TABLE t (id INT PRIMARY KEY)").await;
    let ro = Connection {
        read_only: true,
        ..ctx.conn.clone()
    };
    let scripts: [&[&str]; 3] = [
        &[
            "START TRANSACTION READ WRITE",
            "INSERT INTO t VALUES (1)",
            "COMMIT",
        ],
        &["SET TRANSACTION READ WRITE"],
        &["SELECT 1", "INSERT INTO t VALUES (2)"],
    ];
    for script in scripts {
        let statements: Vec<String> = script.iter().map(ToString::to_string).collect();
        let r = run_script(
            ctx.session.mysql().unwrap(),
            &ctx.runs,
            &ro,
            "ro",
            Some(&ctx.db),
            &statements,
            options(100, 0, false),
        )
        .await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{script:?}: {r:?}");
    }
    let reads = vec!["SELECT COUNT(*) AS n FROM t".to_string()];
    let r = run_script(
        ctx.session.mysql().unwrap(),
        &ctx.runs,
        &ro,
        "ro-read",
        Some(&ctx.db),
        &reads,
        options(100, 0, false),
    )
    .await
    .unwrap();
    assert_eq!(r.outcomes[0].result.as_ref().unwrap().rows, [[json!(0)]]);
    ctx.done().await;
}

#[tokio::test]
async fn script_stops_at_the_first_error_unless_told_to_continue() {
    let Some(ctx) = Ctx::new("errors").await else {
        return;
    };
    let statements = [
        "CREATE TABLE t (id INT PRIMARY KEY)",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO t VALUES (2)",
        "SELECT * FROM nope",
        "SELECT id FROM t ORDER BY id",
    ];
    let stopped = ctx
        .script("stop", &statements, options(100, 0, false))
        .await;
    assert_eq!(
        statuses(&stopped),
        [Status::Ok, Status::Ok, Status::Error],
        "stops at the duplicate key"
    );
    let err = stopped.outcomes[2].error.as_ref().unwrap();
    assert!(
        matches!(err, AppError::Query(m) if m.contains("Duplicate")),
        "{err:?}"
    );
    assert!(stopped.outcomes[2].result.is_none());

    // The table of the first script is still there: start this one clean.
    let mut again = vec!["DROP TABLE IF EXISTS t"];
    again.extend(statements);
    let went_on = ctx.script("go", &again, options(100, 0, true)).await;
    assert_eq!(
        statuses(&went_on),
        [
            Status::Ok,
            Status::Ok,
            Status::Ok,
            Status::Error,
            Status::Ok,
            Status::Error,
            Status::Ok
        ]
    );
    // The statements after the failures ran: id 2 went in, and the last SELECT saw both rows.
    assert_eq!(ids(went_on.outcomes[6].result.as_ref().unwrap()), [1, 2]);
    ctx.done().await;
}

#[tokio::test]
async fn script_keeps_a_capped_number_of_result_sets() {
    let Some(ctx) = Ctx::new("cap").await else {
        return;
    };
    let queries: Vec<String> = (0..MAX_RESULT_SETS + 3)
        .map(|n| format!("SELECT {n} AS n"))
        .collect();
    let refs: Vec<&str> = queries.iter().map(String::as_str).collect();
    let r = ctx.script("cap", &refs, options(100, 0, false)).await;
    assert_eq!(r.outcomes.len(), MAX_RESULT_SETS + 3);
    let dropped: Vec<bool> = r.outcomes.iter().map(|o| o.dropped).collect();
    assert_eq!(dropped.iter().filter(|d| **d).count(), 3);
    assert!(dropped[MAX_RESULT_SETS..].iter().all(|d| *d));
    // A dropped one still says how many rows it had, but carries none.
    let last = r.outcomes.last().unwrap();
    assert_eq!(last.rows, 1);
    assert!(last.result.as_ref().unwrap().rows.is_empty());
    ctx.done().await;
}

#[tokio::test]
async fn pages_do_not_overlap_and_know_when_more_exist() {
    let Some(ctx) = Ctx::new("page").await else {
        return;
    };
    ctx.sql("CREATE TABLE big (id INT PRIMARY KEY, label VARCHAR(10))")
        .await;
    ctx.sql(
        "INSERT INTO big SELECT n, CONCAT('r', n) FROM \
         (WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 1000) SELECT n FROM s) q",
    )
    .await;

    let query = "SELECT id, label FROM big ORDER BY id;";
    let mut seen = Vec::new();
    for page in 0..10 {
        let r = ctx.script("p", &[query], options(100, page, false)).await;
        let result = r.outcomes[0].result.as_ref().unwrap();
        let paging = result.paging.as_ref().unwrap();
        assert_eq!((paging.page, paging.page_size), (page, 100));
        assert_eq!(result.rows.len(), 100, "page {page}");
        assert_eq!(paging.has_more, page < 9, "page {page}");
        // The last page, and only it, knows the total.
        assert_eq!(paging.total, (page == 9).then_some(1000));
        assert!(!result.truncated);
        // The result keeps pointing at the base table, which result editing needs.
        let source = &result.sources.as_ref().unwrap()[0];
        assert_eq!(source.table.as_deref(), Some("big"));
        assert_eq!(source.db.as_deref(), Some(ctx.db.as_str()));
        seen.extend(ids(result));
    }
    assert_eq!(seen, (1..=1000).collect::<Vec<i64>>());

    // Past the end: no rows, no more pages, and no pretend total.
    let past = ctx.script("p", &[query], options(100, 25, false)).await;
    let past = past.outcomes[0].result.as_ref().unwrap();
    assert!(past.rows.is_empty());
    let paging = past.paging.as_ref().unwrap();
    assert!(!paging.has_more && paging.total.is_none());
    assert_eq!(past.columns, ["id", "label"]);

    // A page size that does not divide the rows.
    let r = ctx.script("p", &[query], options(300, 3, false)).await;
    let last = r.outcomes[0].result.as_ref().unwrap();
    assert_eq!(ids(last), (901..=1000).collect::<Vec<i64>>());
    assert_eq!(last.paging.as_ref().unwrap().total, Some(1000));

    // The statement's own LIMIT bounds the pages: 250 rows in pages of 100.
    let limited = "SELECT id FROM big ORDER BY id LIMIT 250";
    let sizes: Vec<(usize, bool)> = {
        let mut out = Vec::new();
        for page in 0..4 {
            let r = ctx.script("l", &[limited], options(100, page, false)).await;
            let result = r.outcomes[0].result.as_ref().unwrap();
            out.push((result.rows.len(), result.paging.as_ref().unwrap().has_more));
        }
        out
    };
    assert_eq!(sizes, [(100, true), (100, true), (50, false), (0, false)]);
    let third = ctx.script("l", &[limited], options(100, 2, false)).await;
    assert_eq!(
        ids(third.outcomes[0].result.as_ref().unwrap()),
        (201..=250).collect::<Vec<i64>>()
    );
    // LIMIT with an offset starts at it.
    let offset = ctx
        .script(
            "o",
            &["SELECT id FROM big ORDER BY id LIMIT 10, 30"],
            options(20, 1, false),
        )
        .await;
    let offset = offset.outcomes[0].result.as_ref().unwrap();
    assert_eq!(ids(offset), (31..=40).collect::<Vec<i64>>());
    assert!(!offset.paging.as_ref().unwrap().has_more);

    // Statements that cannot be paged run whole, up to the row cap.
    let show = ctx
        .script(
            "s",
            &[
                "SELECT id FROM big ORDER BY id FOR SHARE",
                "SHOW COLUMNS FROM big",
            ],
            options(100, 0, false),
        )
        .await;
    let share = show.outcomes[0].result.as_ref().unwrap();
    assert!(share.paging.is_none());
    assert_eq!(share.rows.len(), 1000);
    assert!(show.outcomes[1].result.as_ref().unwrap().paging.is_none());
    ctx.done().await;
}

#[tokio::test]
async fn counting_rows_of_a_statement() {
    let Some(ctx) = Ctx::new("count").await else {
        return;
    };
    ctx.sql("CREATE TABLE c (id INT PRIMARY KEY, g INT)").await;
    ctx.sql("INSERT INTO c VALUES (1,1),(2,1),(3,2),(4,2),(5,3)")
        .await;
    let pool = ctx.session.mysql().unwrap();
    let db = ctx.db.as_str();
    let count = |q: &'static str| async move { count_rows(pool, Some(db), q).await };
    assert_eq!(count("SELECT * FROM c;").await.unwrap(), 5);
    assert_eq!(
        count("SELECT g FROM c GROUP BY g -- by group")
            .await
            .unwrap(),
        3
    );
    assert_eq!(count("SELECT * FROM c LIMIT 2").await.unwrap(), 2);
    assert_eq!(
        count("WITH x AS (SELECT * FROM c WHERE g = 2) SELECT * FROM x")
            .await
            .unwrap(),
        2
    );
    assert!(matches!(
        count("SHOW TABLES").await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        count("SELECT * FROM nope").await,
        Err(AppError::Query(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn cancel_stops_a_running_statement_and_the_connection_stays_usable() {
    let Some(ctx) = Ctx::new("cancel").await else {
        return;
    };
    let started = Instant::now();
    let (ran, stopped) = tokio::join!(
        ctx.script(
            "slow",
            &["SELECT SLEEP(10)", "SELECT 2"],
            options(100, 0, false)
        ),
        async {
            // Give the statement time to start, then stop it from outside.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let pool = ctx.session.mysql().unwrap();
            cancel(pool, &ctx.runs, "slow").await.unwrap()
        }
    );
    assert!(stopped);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(ran.cancelled);
    // The stopped statement says so, and the next one never ran.
    assert_eq!(statuses(&ran), [Status::Cancelled]);
    assert!(ran.outcomes[0].error.is_none());

    // The same pool (and a script of its own) works afterwards.
    let after = ctx
        .script("after", &["SELECT 1 AS one"], options(100, 0, false))
        .await;
    assert_eq!(statuses(&after), [Status::Ok]);
    assert!(!after.cancelled);

    // Stopping what is not running is not an error; the id is free once the run is over.
    let pool = ctx.session.mysql().unwrap();
    assert!(!cancel(pool, &ctx.runs, "slow").await.unwrap());

    // A statement that fails instead of returning 1 when killed (it reads a table) is `Cancelled` too.
    ctx.sql("CREATE TABLE s (id INT)").await;
    ctx.sql("INSERT INTO s VALUES (1), (2)").await;
    let started = Instant::now();
    let (ran, _) = tokio::join!(
        ctx.script(
            "slow2",
            &["SELECT SLEEP(10) FROM s", "SELECT 2"],
            options(100, 0, true)
        ),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(ctx.session.mysql().unwrap(), &ctx.runs, "slow2")
                .await
                .unwrap()
        }
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    // Even with "continue on errors" a stopped script ends.
    assert_eq!(statuses(&ran), [Status::Cancelled]);
    ctx.done().await;
}
