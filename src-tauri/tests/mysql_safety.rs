//! Session settings and failure paths that keep the app's own SQL safe, against the MySQL in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Every test works in its own
//! `it_safety_*` database and drops it first and last.

use std::time::Duration;

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::sql_mode_setup;
use dbique_lib::db::mysql::tools::sql::quote_str;
use dbique_lib::db::mysql::tools::transfer::{ImportOptions, import_csv, import_pick};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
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
    }
}

struct Ctx {
    session: Session,
    conn: Connection,
}

impl Ctx {
    async fn new() -> Option<Self> {
        if !enabled() {
            return None;
        }
        let conn = conn();
        Some(Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
        })
    }

    fn pool(&self) -> &mysql_async::Pool {
        self.session.mysql().unwrap()
    }

    /// One statement, run with `db` selected.
    async fn sql(&self, db: &str, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    async fn scalar(&self, db: &str, query: &str) -> Value {
        self.sql(db, query).await.rows[0][0].clone()
    }

    async fn fresh(&self, db: &str) {
        self.drop_db(db).await;
        self.sql("mysql", &format!("CREATE DATABASE {db}")).await;
    }

    async fn drop_db(&self, db: &str) {
        self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
            .await;
    }
}

/// The first column of the first row, read in `c`'s own session.
async fn text(c: &mut Conn, query: &str) -> String {
    // A `Row` always converts; the column is checked below.
    #[allow(clippy::disallowed_methods)]
    let row: Option<Row> = c
        .query_first(query)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"));
    row.unwrap().get_opt(0).unwrap().unwrap()
}

#[tokio::test]
async fn sessions_drop_the_sql_modes_that_change_quoting() {
    let Some(ctx) = Ctx::new().await else { return };
    let mut c = ctx.pool().get_conn().await.unwrap();
    let value = r#"it's \ "x""#;
    for (set, left) in [
        ("NO_BACKSLASH_ESCAPES,ANSI_QUOTES", ""),
        (
            "STRICT_ALL_TABLES,NO_BACKSLASH_ESCAPES",
            "STRICT_ALL_TABLES",
        ),
        // `@@sql_mode` lists ANSI beside its parts; set back as it is, ANSI_QUOTES would return.
        (
            "ANSI",
            "REAL_AS_FLOAT,PIPES_AS_CONCAT,IGNORE_SPACE,ONLY_FULL_GROUP_BY",
        ),
    ] {
        c.query_drop(format!("SET SESSION sql_mode = '{set}'"))
            .await
            .unwrap();
        c.query_drop(sql_mode_setup()).await.unwrap();
        assert_eq!(
            text(&mut c, "SELECT @@SESSION.sql_mode").await,
            left,
            "{set}"
        );
        // With NO_BACKSLASH_ESCAPES left on, the `\'` would end the string early.
        let select = format!("SELECT {}", quote_str(value));
        assert_eq!(text(&mut c, &select).await, value, "{set}");
    }
}

/// Waits until a statement on `db` waits for a row lock.
async fn wait_for_lock_wait(ctx: &Ctx, db: &str) {
    let query = format!(
        "SELECT COUNT(*) FROM information_schema.INNODB_TRX \
         WHERE trx_state = 'LOCK WAIT' AND trx_query LIKE 'INSERT INTO `{db}`.%'"
    );
    // InnoDB refreshes INNODB_TRX only when it was last read over 100 ms ago, and every read
    // counts: polling faster would keep reading the snapshot taken before the import started.
    for _ in 0..50 {
        if ctx.scalar("mysql", &query).await != json!(0) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("the import never waited for the lock");
}

#[tokio::test]
async fn a_deadlocked_import_fails_and_leaves_no_rows() {
    let Some(ctx) = Ctx::new().await else { return };
    let db = "it_safety_deadlock";
    ctx.fresh(db).await;
    ctx.sql(db, "CREATE TABLE t (id INT PRIMARY KEY) ENGINE=InnoDB")
        .await;
    let pool = ctx.pool();

    // Another session holds id 5 in a transaction made heavy with 2000 rows: InnoDB rolls back
    // the lighter side of a deadlock, so the import is the one that loses.
    let mut other = pool.get_conn().await.unwrap();
    let heavy: Vec<String> = (100_000..102_000).map(|id| format!("({id})")).collect();
    for query in [
        "BEGIN".to_string(),
        format!("INSERT INTO {db}.t VALUES {}", heavy.join(", ")),
        format!("INSERT INTO {db}.t VALUES (5)"),
    ] {
        other.query_drop(query).await.unwrap();
    }

    // One batch: it inserts 1, then waits for the other session's 5.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ids.csv");
    std::fs::write(&path, "1\n5\n").unwrap();
    let pick = import_pick(pool, db, "t", path).await.unwrap();
    let options = ImportOptions {
        delimiter: ",".into(),
        has_header: false,
        mapping: vec![Some("id".into())],
        empty_as_null: false,
    };
    let job = Job::default();
    let import = import_csv(pool, db, "t", &pick.token, &options, &job);
    let close_the_cycle = async {
        wait_for_lock_wait(&ctx, db).await;
        // Needs the import's 1 while the import waits for this session's 5.
        other
            .query_drop(format!("INSERT INTO {db}.t VALUES (1)"))
            .await
            .unwrap();
        other.query_drop("ROLLBACK").await.unwrap();
    };
    let (imported, ()) = tokio::join!(import, close_the_cycle);

    let e = imported.unwrap_err();
    assert!(
        matches!(&e, AppError::Query(m) if m.contains("Deadlock")),
        "{e:?}"
    );
    assert_eq!(
        ctx.scalar(db, "SELECT COUNT(*) FROM t").await,
        json!(0),
        "no imported row is left committed"
    );

    ctx.drop_db(db).await;
}
