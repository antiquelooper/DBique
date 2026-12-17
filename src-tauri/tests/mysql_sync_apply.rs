//! Applying a MySQL schema sync (A → B, run on B) against the MySQL in dev/docker-compose.yml (or
//! `DBIQUE_MYSQL=host:port`, like its MySQL 5.7). Skipped unless DBIQUE_IT=1. Every test works in
//! its own pair of `it_mysql_sync_apply_<name>_a` / `_b` databases and drops them first and last.

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::tools::sync::apply::SyncReport;
use dbique_lib::db::mysql::tools::sync::{self, SchemaDefs, SyncOptions};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::Value;

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

/// `DBIQUE_MYSQL=host:port`, else the MySQL 8.4 of dev/docker-compose.yml.
fn server() -> (String, u16) {
    std::env::var("DBIQUE_MYSQL")
        .ok()
        .and_then(|v| {
            let (host, port) = v.rsplit_once(':')?;
            Some((host.to_string(), port.parse().ok()?))
        })
        .unwrap_or_else(|| ("127.0.0.1".into(), 33306))
}

struct Ctx {
    session: Session,
    conn: Connection,
    a: String,
    b: String,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let (host, port) = server();
        let conn = Connection {
            attached: Vec::new(),
            id: String::new(),
            name: "it".into(),
            folder_id: None,
            kind: Kind::Mysql,
            host,
            port,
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
            a: format!("it_mysql_sync_apply_{name}_a"),
            b: format!("it_mysql_sync_apply_{name}_b"),
        };
        for db in [&ctx.a, &ctx.b] {
            ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
            // The server's default utf8mb4 collation: 0900_ai_ci on 8.x, general_ci on 5.7.
            ctx.sql(
                "mysql",
                &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4"),
            )
            .await;
        }
        Some(ctx)
    }

    fn pool(&self) -> &mysql_async::Pool {
        self.session.mysql().unwrap()
    }

    async fn sql(&self, db: &str, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    async fn many(&self, db: &str, statements: &[&str]) {
        for statement in statements {
            self.sql(db, statement).await;
        }
    }

    async fn rows(&self, db: &str, query: &str) -> Vec<Vec<Value>> {
        self.sql(db, query).await.rows
    }

    async fn defs(&self, db: &str, with_create: bool) -> SchemaDefs {
        sync::load::schema_defs(self.pool(), db, None, with_create)
            .await
            .unwrap_or_else(|e| panic!("{db}: {e}"))
    }

    /// Every item of the plan between A and B, destructive ones too, applied to B.
    async fn apply_all(&self, a: &SchemaDefs, b: &SchemaDefs) -> Result<SyncReport, AppError> {
        let options = SyncOptions::default();
        let ids: Vec<String> = sync::plan(a, b, &options)
            .unwrap()
            .items
            .iter()
            .map(|i| i.id.clone())
            .collect();
        sync::apply::apply(self.pool(), &self.b, a, b, &options, &ids, &Job::default()).await
    }

    async fn table_names(&self, db: &str) -> Vec<String> {
        self.rows(
            "mysql",
            &format!(
                "SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{db}' \
                 ORDER BY TABLE_NAME"
            ),
        )
        .await
        .into_iter()
        .map(|r| r[0].as_str().unwrap().to_string())
        .collect()
    }

    async fn done(self) {
        for db in [&self.a, &self.b] {
            self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
        }
        self.session.close().await;
    }
}

#[tokio::test]
async fn mysql_sync_apply_makes_b_like_a() {
    let Some(ctx) = Ctx::new("like").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE parent (id INT NOT NULL AUTO_INCREMENT, code VARCHAR(30) NOT NULL, \
             PRIMARY KEY (id), UNIQUE KEY uq_code (code)) ENGINE=InnoDB",
            "CREATE TABLE child (id INT NOT NULL AUTO_INCREMENT, parent_id INT NOT NULL, \
             label VARCHAR(100) NOT NULL DEFAULT 'x', PRIMARY KEY (id), KEY idx_parent (parent_id), \
             CONSTRAINT fk_child_parent FOREIGN KEY (parent_id) REFERENCES parent (id)) ENGINE=InnoDB",
            "CREATE VIEW v_parent AS SELECT id, code FROM parent",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            // Differs: no uq_code, narrower code, no label.
            "CREATE TABLE parent (id INT NOT NULL AUTO_INCREMENT, code VARCHAR(10) NOT NULL, \
             PRIMARY KEY (id)) ENGINE=InnoDB",
            "INSERT INTO parent (code) VALUES ('keep')",
            // Only in B: dropped.
            "CREATE TABLE leftover (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
        ],
    )
    .await;

    let a = ctx.defs(&ctx.a, true).await;
    let b = ctx.defs(&ctx.b, false).await;
    let report = ctx.apply_all(&a, &b).await.unwrap();
    assert_eq!(report.error, None, "{report:?}");
    assert_eq!(report.done, report.statements.len());
    assert!(report.done >= 4, "{:?}", report.statements);

    assert_eq!(
        ctx.table_names(&ctx.b).await,
        ["child", "parent", "v_parent"]
    );
    // The data of what stayed is still there.
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT code FROM parent").await,
        [[Value::from("keep")]]
    );
    // Nothing is left to do.
    let a = ctx.defs(&ctx.a, true).await;
    let b = ctx.defs(&ctx.b, false).await;
    assert!(
        sync::plan(&a, &b, &SyncOptions::default())
            .unwrap()
            .items
            .is_empty()
    );
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_apply_refuses_when_b_changed_since_the_plan() {
    let Some(ctx) = Ctx::new("stale").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE only_a (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE TABLE both_sides (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
        ],
    )
    .await;
    ctx.sql(
        &ctx.b,
        "CREATE TABLE both_sides (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
    )
    .await;
    let a = ctx.defs(&ctx.a, true).await;
    let b = ctx.defs(&ctx.b, false).await;
    // Someone changes B after the comparison was read.
    ctx.sql(&ctx.b, "ALTER TABLE both_sides ADD COLUMN extra INT NULL")
        .await;

    let err = ctx.apply_all(&a, &b).await.unwrap_err();
    assert!(
        matches!(&err, AppError::Invalid(m) if m.contains("changed")),
        "{err:?}"
    );
    // Nothing ran.
    assert_eq!(ctx.table_names(&ctx.b).await, ["both_sides"]);

    // Read again, the same plan applies.
    let b = ctx.defs(&ctx.b, false).await;
    let report = ctx.apply_all(&a, &b).await.unwrap();
    assert_eq!(report.error, None);
    assert_eq!(ctx.table_names(&ctx.b).await, ["both_sides", "only_a"]);
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_apply_stops_at_the_first_failure_and_says_how_far_it_got() {
    let Some(ctx) = Ctx::new("fail").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            // ALTERs run in table name order, before the CREATE TABLE statements.
            "CREATE TABLE a_alt (id INT NOT NULL, note TEXT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE TABLE dup (id INT NOT NULL, code VARCHAR(10) NOT NULL, PRIMARY KEY (id), \
             UNIQUE KEY uq_code (code)) ENGINE=InnoDB",
            "CREATE TABLE z_after (id INT NOT NULL, note TEXT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE TABLE z_new (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE a_alt (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            // The same code twice: the unique index cannot be added.
            "CREATE TABLE dup (id INT NOT NULL, code VARCHAR(10) NOT NULL, PRIMARY KEY (id)) \
             ENGINE=InnoDB",
            "INSERT INTO dup VALUES (1, 'same'), (2, 'same')",
            "CREATE TABLE z_after (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
        ],
    )
    .await;

    let a = ctx.defs(&ctx.a, true).await;
    let b = ctx.defs(&ctx.b, false).await;
    let report = ctx.apply_all(&a, &b).await.unwrap();

    assert_eq!(report.statements.len(), 4, "{:?}", report.statements);
    assert_eq!(report.done, 1);
    assert!(
        report.statements[0].starts_with("ALTER TABLE") && report.statements[0].contains("`a_alt`")
    );
    let failed = &report.statements[report.done];
    assert!(
        failed.starts_with("ALTER TABLE") && failed.contains("`dup`"),
        "{failed}"
    );
    let error = report.error.as_deref().unwrap();
    assert!(error.contains("Duplicate"), "{error}");
    // What ran stays; what came after did not run.
    assert_eq!(ctx.table_names(&ctx.b).await, ["a_alt", "dup", "z_after"]);
    let columns = |table: &str| {
        format!(
            "SELECT COLUMN_NAME FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = '{}' AND TABLE_NAME = '{table}' ORDER BY ORDINAL_POSITION",
            ctx.b
        )
    };
    assert_eq!(
        ctx.rows("mysql", &columns("a_alt")).await,
        [[Value::from("id")], [Value::from("note")]]
    );
    assert_eq!(
        ctx.rows("mysql", &columns("z_after")).await,
        [[Value::from("id")]]
    );
    ctx.done().await;
}
