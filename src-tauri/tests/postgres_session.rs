//! PostgreSQL notices, a tab's default schema and a tab's kept session, against the `postgres`
//! service in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.
//!
//! Writing tests work in database `dbique`, each in its own schema `it_pg_session_<name>`,
//! dropped first and last.

use std::time::{Duration, Instant};

use dbique_lib::db::mysql::exec::{Runs, ScriptOptions, ScriptResult, Status};
use dbique_lib::db::postgres::Db;
use dbique_lib::db::postgres::exec::{Ran, cancel, count_rows_with, run_with};
use dbique_lib::db::postgres::session::Setup;
use dbique_lib::db::postgres::tools::transfer::export_query;
use dbique_lib::db::result_export::ResultFormat;
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
const DATABASE: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-session".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port: 35432,
        username: Some("postgres".into()),
        database: Some(DATABASE.into()),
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

const OPTIONS: ScriptOptions = ScriptOptions {
    continue_on_error: false,
    page_size: 100,
    page: 0,
};

/// A session on database `dbique` with the empty schema `it_pg_session_<name>` to write in.
struct Ctx {
    session: Session,
    conn: Connection,
    schema: String,
    runs: Runs,
}

impl Ctx {
    async fn new(name: &str, read_only: bool) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let writable = conn(false);
        let setup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
        let schema = format!("it_pg_session_{name}");
        for sql in [
            format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            format!("CREATE SCHEMA {schema}"),
        ] {
            setup.execute(&writable, &sql, None).await.unwrap();
        }
        setup.close().await;
        let conn = conn(read_only);
        Some(Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
            schema,
            runs: Runs::default(),
        })
    }

    fn pg(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    /// A pooled run, with the schema first in `search_path` when given.
    async fn run(&self, statements: &[&str], schema: Option<&str>) -> Ran {
        self.with(
            statements,
            OPTIONS,
            &Setup {
                schema: schema.map(Into::into),
                keep: None,
                ..Default::default()
            },
        )
        .await
    }

    /// A run on the session kept for tab `tab`.
    async fn kept(&self, tab: &str, statements: &[&str], schema: Option<&str>) -> Ran {
        self.with(
            statements,
            OPTIONS,
            &Setup {
                schema: schema.map(Into::into),
                keep: Some(tab.into()),
                ..Default::default()
            },
        )
        .await
    }

    async fn with(&self, statements: &[&str], options: ScriptOptions, setup: &Setup) -> Ran {
        self.try_with(DATABASE, statements, options, setup)
            .await
            .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
    }

    async fn try_with(
        &self,
        database: &str,
        statements: &[&str],
        options: ScriptOptions,
        setup: &Setup,
    ) -> dbique_lib::error::Result<Ran> {
        let statements: Vec<String> = statements.iter().map(ToString::to_string).collect();
        run_with(
            self.pg(),
            &self.runs,
            &self.conn,
            "run",
            Some(database),
            &statements,
            options,
            setup,
        )
        .await
    }

    async fn done(self) {
        let writable = conn(false);
        let cleanup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
        let drop = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        cleanup.execute(&writable, &drop, None).await.unwrap();
        cleanup.close().await;
        self.session.close().await;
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

/// `(severity, message)` of the notices statement `i` raised.
fn notices(r: &ScriptResult, i: usize) -> Vec<(String, String)> {
    r.outcomes[i]
        .notices
        .iter()
        .map(|n| (n.severity.clone(), n.message.clone()))
        .collect()
}

fn pair(severity: &str, message: &str) -> (String, String) {
    (severity.into(), message.into())
}

#[tokio::test]
async fn notices_come_back_with_the_statement_that_raised_them() {
    let Some(ctx) = Ctx::new("notices", false).await else {
        return;
    };
    let ran = ctx
        .with(
            &[
                "DO $$ BEGIN RAISE NOTICE 'hello %', 1; RAISE WARNING 'careful'; END $$",
                "SELECT 1",
                "DO $$ BEGIN RAISE NOTICE 'before'; RAISE EXCEPTION 'boom'; END $$",
            ],
            ScriptOptions {
                continue_on_error: true,
                ..OPTIONS
            },
            &Setup::default(),
        )
        .await;
    let script = &ran.script;
    assert_eq!(
        notices(script, 0),
        [pair("NOTICE", "hello 1"), pair("WARNING", "careful")]
    );
    assert!(notices(script, 1).is_empty());
    assert_eq!(script.outcomes[2].status, Status::Error);
    assert_eq!(notices(script, 2), [pair("NOTICE", "before")]);

    // DETAIL and HINT go with the message.
    let ran = ctx
        .run(
            &["DO $$ BEGIN RAISE NOTICE 'one' USING DETAIL = 'why', HINT = 'how'; END $$"],
            None,
        )
        .await;
    assert_eq!(
        notices(&ran.script, 0),
        [pair("NOTICE", "one\nDETAIL: why\nHINT: how")]
    );

    // The reset a connection goes through on its way back says nothing in the next script.
    let ran = ctx.run(&["SELECT 1", "SELECT 2"], None).await;
    assert!(notices(&ran.script, 0).is_empty() && notices(&ran.script, 1).is_empty());

    // At most 100 per statement.
    let ran = ctx
        .run(
            &["DO $$ BEGIN FOR i IN 1..150 LOOP RAISE NOTICE 'n%', i; END LOOP; END $$"],
            None,
        )
        .await;
    let all = notices(&ran.script, 0);
    assert_eq!(all.len(), 100);
    assert_eq!(all[99], pair("NOTICE", "n100"));
    // The rest is counted, for the log to say so; the count starts over with the next statement.
    assert_eq!(ran.script.outcomes[0].notices_dropped, 50);
    let ran = ctx.run(&["SELECT 1"], None).await;
    assert_eq!(ran.script.outcomes[0].notices_dropped, 0);

    // A long message is cut, on a character.
    let ran = ctx
        .run(
            &["DO $$ BEGIN RAISE NOTICE '%', repeat('é', 5000); END $$"],
            None,
        )
        .await;
    let long = &notices(&ran.script, 0)[0].1;
    assert!(
        long.len() <= 4096 + '…'.len_utf8() && long.ends_with('…'),
        "{}",
        long.len()
    );
    ctx.done().await;
}

#[tokio::test]
async fn a_schema_goes_first_in_the_search_path_for_the_run() {
    let Some(ctx) = Ctx::new("schema", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(
        &[
            &format!("CREATE TABLE {s}.pick (id int)"),
            &format!("INSERT INTO {s}.pick VALUES (7)"),
            &format!("CREATE SCHEMA \"{s} Odd\""),
            &format!("CREATE TABLE \"{s} Odd\".odd (id int)"),
        ],
        None,
    )
    .await;

    let ran = ctx.run(&["SELECT id FROM pick"], Some(s)).await;
    assert_eq!(first(&ran.script, 0), json!(7));
    // The server's own path stays behind it.
    let ran = ctx
        .run(&["SELECT current_setting('search_path')"], Some(s))
        .await;
    let path = first(&ran.script, 0);
    assert!(
        path.as_str().unwrap().starts_with(&format!("{s}, "))
            && path.as_str().unwrap().contains("public"),
        "{path}"
    );
    // A schema with a space and capitals is quoted.
    let ran = ctx
        .run(&["SELECT count(*) FROM odd"], Some(&format!("{s} Odd")))
        .await;
    assert_eq!(first(&ran.script, 0), json!(0));

    // Only that run: the connection went back reset.
    let ran = ctx
        .with(&["SELECT id FROM pick"], OPTIONS, &Setup::default())
        .await;
    assert_eq!(ran.script.outcomes[0].status, Status::Error);

    // Counting and paging use it too.
    let setup = Setup {
        schema: Some(s.clone()),
        keep: None,
        ..Default::default()
    };
    let n = count_rows_with(ctx.pg(), Some(DATABASE), "SELECT * FROM pick", &setup)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let ran = ctx
        .with(
            &["SELECT id FROM pick"],
            ScriptOptions {
                page_size: 1,
                page: 0,
                ..OPTIONS
            },
            &setup,
        )
        .await;
    assert_eq!(first(&ran.script, 0), json!(7));
    ctx.done().await;
}

#[tokio::test]
async fn exporting_a_result_reads_the_schema_the_tab_ran_with() {
    let Some(ctx) = Ctx::new("export", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(
        &[
            &format!("CREATE TABLE {s}.pick (id int)"),
            &format!("INSERT INTO {s}.pick VALUES (7), (8)"),
        ],
        None,
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pick.csv");
    let job = ctx.runs.start("export");
    let query = "SELECT id FROM pick ORDER BY id";
    let (pg, csv) = (ctx.pg(), ResultFormat::Csv);
    let report = export_query(pg, Some(DATABASE), Some(s), query, csv, &path, 100, &job)
        .await
        .unwrap();
    assert_eq!(report.rows, 2);
    assert_eq!(
        std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n"),
        "id\n7\n8\n"
    );
    // Without it the bare name is not found, as in a tab with no schema.
    let bare = export_query(pg, Some(DATABASE), None, query, csv, &path, 100, &job).await;
    assert!(bare.is_err());
    drop(job);
    ctx.done().await;
}

#[tokio::test]
async fn a_kept_session_keeps_a_temp_table_a_setting_and_a_transaction() {
    let Some(ctx) = Ctx::new("kept", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(&[&format!("CREATE TABLE {s}.t (id int)")], None)
        .await;

    // A temporary table and a SET carry over to the next run.
    let ran = ctx
        .kept(
            "a",
            &[
                "CREATE TEMP TABLE scratch AS SELECT 1 AS n",
                "SET application_name = 'kept-a'",
            ],
            None,
        )
        .await;
    assert!(!ran.transaction && !ran.lost && !ran.script.rolled_back);
    let ran = ctx
        .kept(
            "a",
            &["SELECT n FROM scratch", "SHOW application_name"],
            None,
        )
        .await;
    assert_eq!(first(&ran.script, 0), json!(1));
    assert_eq!(first(&ran.script, 1), json!("kept-a"));
    // Another tab, and an unkept run, get their own connections.
    let other = ctx
        .with(
            &["SELECT to_regclass('pg_temp.scratch') IS NULL"],
            OPTIONS,
            &Setup {
                schema: None,
                keep: Some("b".into()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(first(&other.script, 0), json!(true));

    // A transaction stays open between runs, and the header can tell.
    let ran = ctx
        .kept(
            "a",
            &["BEGIN", &format!("INSERT INTO {s}.t VALUES (1)")],
            None,
        )
        .await;
    assert!(ran.transaction && !ran.script.rolled_back);
    let ran = ctx
        .kept("a", &[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&ran.script, 0), json!(1));
    assert!(ran.transaction);
    // Nobody else sees it, and counting inside it does not end it.
    let seen = ctx
        .run(&[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&seen.script, 0), json!(0));
    let setup = Setup {
        schema: None,
        keep: Some("a".into()),
        ..Default::default()
    };
    let counted = count_rows_with(
        ctx.pg(),
        Some(DATABASE),
        &format!("SELECT * FROM {s}.t"),
        &setup,
    )
    .await
    .unwrap();
    assert_eq!(counted, 1);
    let ran = ctx.kept("a", &["SELECT 1"], None).await;
    assert!(ran.transaction);

    // Commit ends it and keeps the row.
    assert!(!ctx.pg().finish_kept("a", true).await.unwrap());
    let seen = ctx
        .run(&[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&seen.script, 0), json!(1));

    // Rollback ends it and drops the row.
    ctx.kept(
        "a",
        &["BEGIN", &format!("INSERT INTO {s}.t VALUES (2)")],
        None,
    )
    .await;
    assert!(!ctx.pg().finish_kept("a", false).await.unwrap());
    let ran = ctx
        .kept("a", &[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&ran.script, 0), json!(1));
    assert!(!ran.transaction);
    ctx.done().await;
}

#[tokio::test]
async fn an_error_in_a_kept_transaction_leaves_it_open_until_rolled_back() {
    let Some(ctx) = Ctx::new("aborted", false).await else {
        return;
    };
    let ran = ctx.kept("a", &["BEGIN", "SELECT 1/0"], None).await;
    assert_eq!(ran.script.outcomes[1].status, Status::Error);
    assert!(ran.transaction);
    // The aborted transaction refuses anything, and a count over it does not make it worse.
    let ran = ctx.kept("a", &["SELECT 1"], None).await;
    assert_eq!(ran.script.outcomes[0].status, Status::Error);
    assert!(ran.transaction);
    assert!(!ctx.pg().finish_kept("a", false).await.unwrap());
    let ran = ctx.kept("a", &["SELECT 1"], None).await;
    assert_eq!(first(&ran.script, 0), json!(1));
    assert!(!ran.transaction);

    // A count that fails (a timeout) leaves the user's open transaction as it was.
    ctx.kept("a", &["BEGIN", "CREATE TEMP TABLE kept_t (n int)"], None)
        .await;
    let setup = Setup {
        schema: None,
        keep: Some("a".into()),
        ..Default::default()
    };
    assert!(
        count_rows_with(
            ctx.pg(),
            Some(DATABASE),
            "SELECT * FROM missing_table",
            &setup
        )
        .await
        .is_err()
    );
    let ran = ctx.kept("a", &["SELECT count(*) FROM kept_t"], None).await;
    assert_eq!(first(&ran.script, 0), json!(0));
    assert!(ran.transaction);
    ctx.done().await;
}

#[tokio::test]
async fn ending_a_kept_session_rolls_back_what_it_had_open() {
    let Some(ctx) = Ctx::new("end", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(&[&format!("CREATE TABLE {s}.t (id int)")], None)
        .await;
    let lock = format!("LOCK TABLE {s}.t IN ACCESS EXCLUSIVE MODE NOWAIT");
    ctx.kept(
        "a",
        &["BEGIN", &format!("INSERT INTO {s}.t VALUES (1)")],
        None,
    )
    .await;
    // The open transaction holds the table.
    let ran = ctx.run(&["BEGIN", &lock], None).await;
    assert_eq!(ran.script.outcomes[1].status, Status::Error);

    ctx.pg().end_kept("a");
    let started = Instant::now();
    loop {
        let ran = ctx.run(&["BEGIN", &lock], None).await;
        if ran.script.outcomes[1].status == Status::Ok {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the transaction was never rolled back"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let seen = ctx
        .run(&[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&seen.script, 0), json!(0));
    // Ending one that is not there is nothing; a Rollback has nothing to do, but a Commit did
    // not commit.
    ctx.pg().end_kept("a");
    assert!(!ctx.pg().finish_kept("a", false).await.unwrap());
    assert!(ctx.pg().finish_kept("a", true).await.is_err());
    ctx.done().await;
}

#[tokio::test]
async fn a_commit_that_did_not_commit_is_an_error() {
    let Some(ctx) = Ctx::new("commit", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(&[&format!("CREATE TABLE {s}.t (id int)")], None)
        .await;
    // An error aborted the transaction: PostgreSQL would answer COMMIT with ROLLBACK.
    ctx.kept(
        "a",
        &[
            "BEGIN",
            &format!("INSERT INTO {s}.t VALUES (1)"),
            "SELECT 1/0",
        ],
        None,
    )
    .await;
    let e = ctx.pg().finish_kept("a", true).await.unwrap_err();
    assert!(e.to_string().contains("rolled back"), "{e}");
    let ran = ctx
        .kept("a", &[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&ran.script, 0), json!(0));
    assert!(!ran.transaction, "the failed Commit ended it");

    // The server refuses it (a deferred constraint): the transaction is rolled back too.
    ctx.run(
        &[&format!(
            "CREATE TABLE {s}.d (id int UNIQUE DEFERRABLE INITIALLY DEFERRED)"
        )],
        None,
    )
    .await;
    ctx.kept(
        "a",
        &["BEGIN", &format!("INSERT INTO {s}.d VALUES (1), (1)")],
        None,
    )
    .await;
    assert!(ctx.pg().finish_kept("a", true).await.is_err());
    let ran = ctx.kept("a", &["SELECT 1"], None).await;
    assert!(!ran.transaction);

    // The connection is gone (the server closed it): nothing was committed.
    ctx.kept(
        "a",
        &["BEGIN", &format!("INSERT INTO {s}.t VALUES (2)")],
        None,
    )
    .await;
    let ran = ctx.kept("a", &["SELECT pg_backend_pid()"], None).await;
    let pid = first(&ran.script, 0);
    ctx.run(&[&format!("SELECT pg_terminate_backend({pid})")], None)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(ctx.pg().finish_kept("a", true).await.is_err());
    let seen = ctx
        .run(&[&format!("SELECT count(*) FROM {s}.t")], None)
        .await;
    assert_eq!(first(&seen.script, 0), json!(0));
    ctx.done().await;
}

#[tokio::test]
async fn a_page_or_count_that_finds_the_kept_session_gone_says_so() {
    let Some(ctx) = Ctx::new("resumed", false).await else {
        return;
    };
    let resumed = |schema: Option<&str>| Setup {
        schema: schema.map(Into::into),
        keep: Some("a".into()),
        resumed: true,
    };
    ctx.kept("a", &["CREATE TEMP TABLE scratch AS SELECT 1 AS n"], None)
        .await;
    // The session is dropped under the tab (a connection edit, a dead tunnel).
    ctx.pg().close();
    // A tab that never opened one just opens it.
    let n = count_rows_with(
        ctx.pg(),
        Some(DATABASE),
        "SELECT 1",
        &Setup {
            keep: Some("fresh".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(n, 1);
    // One that used it is told by its page, which is on the new connection.
    let ran = ctx
        .with(&["SELECT n FROM scratch"], OPTIONS, &resumed(None))
        .await;
    assert!(ran.lost && !ran.ended);
    assert_eq!(ran.script.outcomes[0].status, Status::Error);
    // Said once: the connection after it is the tab's.
    let ran = ctx.with(&["SELECT 1"], OPTIONS, &resumed(None)).await;
    assert!(!ran.lost);
    // And by its count, which is not answered from the new connection.
    ctx.pg().close();
    let e = count_rows_with(
        ctx.pg(),
        Some(DATABASE),
        "SELECT * FROM scratch",
        &resumed(None),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("lost"), "{e}");
    let n = count_rows_with(ctx.pg(), Some(DATABASE), "SELECT 1", &resumed(None))
        .await
        .unwrap();
    assert_eq!(n, 1);
    ctx.done().await;
}

#[tokio::test]
async fn stop_ends_a_kept_session_instead_of_trusting_the_connection() {
    let Some(ctx) = Ctx::new("stop", false).await else {
        return;
    };
    ctx.kept("a", &["CREATE TEMP TABLE scratch AS SELECT 1 AS n"], None)
        .await;
    let started = Instant::now();
    let (ran, stopped) = tokio::join!(
        ctx.kept("a", &["SELECT pg_sleep(10)", "SELECT 2"], None),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(ctx.pg(), &ctx.runs, "run").await.unwrap()
        }
    );
    assert!(stopped);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(ran.script.cancelled && ran.lost && ran.ended && !ran.transaction);
    // What the connection carried went with it; a later run is on a new one.
    let ran = ctx
        .kept(
            "a",
            &["SELECT to_regclass('pg_temp.scratch') IS NULL"],
            None,
        )
        .await;
    assert_eq!(first(&ran.script, 0), json!(true));
    assert!(!ran.lost);
    ctx.done().await;
}

#[tokio::test]
async fn discard_on_a_kept_session_leaves_it_usable_and_its_schema_applied_again() {
    let Some(ctx) = Ctx::new("discard", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(
        &[
            &format!("CREATE TABLE {s}.pick (id int)"),
            &format!("INSERT INTO {s}.pick VALUES (5)"),
            &format!("CREATE TYPE {s}.mood AS ENUM ('ok', 'sad')"),
        ],
        None,
    )
    .await;
    ctx.kept("a", &[&format!("SELECT 'ok'::{s}.mood")], Some(s))
        .await;
    // DISCARD ALL drops the driver's own prepared statements and the search path: the
    // connection ends, and the next run opens one that works.
    let ran = ctx.kept("a", &["DISCARD ALL"], Some(s)).await;
    assert_eq!(ran.script.outcomes[0].status, Status::Ok);
    assert!(ran.ended && !ran.lost);
    // A statement of the user's own that is only deallocated leaves it be.
    let ran = ctx
        .kept("a", &["PREPARE p AS SELECT 1", "DEALLOCATE p"], Some(s))
        .await;
    assert!(!ran.ended);
    let ran = ctx
        .kept(
            "a",
            &["SELECT id FROM pick", &format!("SELECT 'sad'::{s}.mood")],
            Some(s),
        )
        .await;
    assert_eq!(first(&ran.script, 0), json!(5));
    assert_eq!(first(&ran.script, 1), json!("sad"));
    assert!(!ran.lost);
    ctx.done().await;
}

#[tokio::test]
async fn a_schema_given_inside_a_transaction_is_given_again_after_it_ends() {
    let Some(ctx) = Ctx::new("txnschema", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(
        &[
            &format!("CREATE TABLE {s}.pick (id int)"),
            &format!("INSERT INTO {s}.pick VALUES (5)"),
        ],
        None,
    )
    .await;
    ctx.kept("a", &["BEGIN"], None).await;
    // The tab picked its schema while the transaction was open.
    let ran = ctx.kept("a", &["SELECT id FROM pick"], Some(s)).await;
    assert_eq!(first(&ran.script, 0), json!(5));
    // A rollback takes the setting with it; the next run puts it back.
    assert!(!ctx.pg().finish_kept("a", false).await.unwrap());
    let ran = ctx.kept("a", &["SELECT id FROM pick"], Some(s)).await;
    assert_eq!(first(&ran.script, 0), json!(5));
    ctx.done().await;
}

#[tokio::test]
async fn closing_the_session_closes_the_kept_connections() {
    let Some(ctx) = Ctx::new("close", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(&[&format!("CREATE TABLE {s}.t (id int)")], None)
        .await;
    ctx.kept(
        "a",
        &["BEGIN", &format!("INSERT INTO {s}.t VALUES (1)")],
        None,
    )
    .await;
    // What disconnecting does.
    ctx.pg().close();
    let lock = format!("LOCK TABLE {s}.t IN ACCESS EXCLUSIVE MODE NOWAIT");
    let started = Instant::now();
    loop {
        let ran = ctx.run(&["BEGIN", &lock], None).await;
        if ran.script.outcomes[1].status == Status::Ok {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the transaction was never rolled back"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    ctx.done().await;
}

#[tokio::test]
async fn a_kept_session_follows_the_schema_and_notices_work_on_it() {
    let Some(ctx) = Ctx::new("follow", false).await else {
        return;
    };
    let s = &ctx.schema;
    ctx.run(
        &[
            &format!("CREATE TABLE {s}.pick (id int)"),
            &format!("INSERT INTO {s}.pick VALUES (5)"),
        ],
        None,
    )
    .await;
    let ran = ctx.kept("a", &["SELECT id FROM pick"], Some(s)).await;
    assert_eq!(first(&ran.script, 0), json!(5));
    // The path stays while the pick does, so a run's own SET is not undone by the next run.
    ctx.kept("a", &["SET search_path = pg_catalog"], Some(s))
        .await;
    let ran = ctx.kept("a", &["SHOW search_path"], Some(s)).await;
    assert_eq!(first(&ran.script, 0), json!("pg_catalog"));
    // Another pick, or none, sets it again.
    let ran = ctx.kept("a", &["SHOW search_path"], None).await;
    assert!(first(&ran.script, 0).as_str().unwrap().contains("public"));

    let ran = ctx
        .kept(
            "a",
            &["DO $$ BEGIN RAISE NOTICE 'kept'; END $$", "SELECT 1"],
            None,
        )
        .await;
    assert_eq!(notices(&ran.script, 0), [pair("NOTICE", "kept")]);
    assert!(notices(&ran.script, 1).is_empty());
    ctx.done().await;
}

#[tokio::test]
async fn a_lost_connection_is_replaced_and_said_so() {
    let Some(ctx) = Ctx::new("lost", false).await else {
        return;
    };
    ctx.kept("a", &["CREATE TEMP TABLE scratch (n int)"], None)
        .await;
    let ran = ctx.kept("a", &["SELECT pg_backend_pid()"], None).await;
    let pid = first(&ran.script, 0);
    // Another connection ends it, as a restarted server or a firewall would.
    ctx.run(&[&format!("SELECT pg_terminate_backend({pid})")], None)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ran = ctx
        .kept(
            "a",
            &["SELECT to_regclass('pg_temp.scratch') IS NULL"],
            None,
        )
        .await;
    assert!(ran.lost);
    assert_eq!(first(&ran.script, 0), json!(true));
    // Later runs are on the new one without a word.
    let ran = ctx.kept("a", &["SELECT 1"], None).await;
    assert!(!ran.lost);

    // Another database is another connection, which is no loss to report.
    ctx.kept("a", &["CREATE TEMP TABLE scratch (n int)"], None)
        .await;
    let ran = ctx
        .try_with(
            "shop",
            &["SELECT current_database()"],
            OPTIONS,
            &Setup {
                schema: None,
                keep: Some("a".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(first(&ran.script, 0), json!("shop"));
    assert!(!ran.lost);
    ctx.done().await;
}

#[tokio::test]
async fn read_only_connections_refuse_writes_on_a_kept_session_too() {
    let Some(ctx) = Ctx::new("readonly", true).await else {
        return;
    };
    let s = &ctx.schema;
    let refused = ctx
        .try_with(
            DATABASE,
            &[&format!("CREATE TABLE {s}.nope (id int)")],
            OPTIONS,
            &Setup {
                schema: None,
                keep: Some("a".into()),
                ..Default::default()
            },
        )
        .await;
    assert!(refused.is_err());
    // The kept connection starts read-only like the pooled ones.
    let ran = ctx
        .kept("a", &["BEGIN", "SHOW transaction_read_only"], None)
        .await;
    assert_eq!(first(&ran.script, 1), json!("on"));
    ctx.pg().finish_kept("a", false).await.unwrap();
    ctx.done().await;
}
