//! MySQL table compare and sync SQL (A → B) against the MySQL in
//! dev/docker-compose.yml (or `DBIQUE_MYSQL=host:port`, like its MySQL 5.7). Skipped unless
//! DBIQUE_IT=1. Every test works in its own pair of `it_mysql_sync_<name>_a` / `_b` databases and
//! drops them first and last. The generated script is run on B, then A and B must read the same.

use dbique_lib::db::mysql::dump::restore::{RestoreOptions, restore_with};
use dbique_lib::db::mysql::dump::schema_ddl;
use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::tools::alter;
use dbique_lib::db::mysql::tools::sync::{self, ColumnPair, SchemaDefs, SyncOptions, SyncPlan};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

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
    dir: tempfile::TempDir,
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
            a: format!("it_mysql_sync_{name}_a"),
            b: format!("it_mysql_sync_{name}_b"),
            dir: tempfile::tempdir().unwrap(),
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

    async fn defs(&self, db: &str, only: Option<&[&str]>, with_create: bool) -> SchemaDefs {
        let only: Option<Vec<String>> = only.map(|o| o.iter().map(|n| n.to_string()).collect());
        sync::load::schema_defs(self.pool(), db, only.as_deref(), with_create)
            .await
            .unwrap_or_else(|e| panic!("{db}: {e}"))
    }

    /// A and B as the sync reads them, and the plan between them.
    async fn plan(&self, options: &SyncOptions) -> (SchemaDefs, SchemaDefs, SyncPlan) {
        let (x, y) = match &options.pair {
            Some((x, y)) => (Some([x.as_str()]), Some([y.as_str()])),
            None => (None, None),
        };
        let a = self.defs(&self.a, x.as_ref().map(|s| &s[..]), true).await;
        let b = self.defs(&self.b, y.as_ref().map(|s| &s[..]), false).await;
        let plan = sync::plan(&a, &b, options).unwrap();
        (a, b, plan)
    }

    /// Runs `script` as one file on one connection, with `db` as the current database. `USE`
    /// statements in it count: a view body is read in the current database.
    async fn run(&self, db: &str, script: &str) {
        let path = self.dir.path().join("sync.sql");
        std::fs::write(&path, script).unwrap();
        let options = RestoreOptions {
            ignore_database_statements: false,
            ..RestoreOptions::default()
        };
        restore_with(self.pool(), db, &path, &options, &Job::default())
            .await
            .unwrap_or_else(|e| panic!("{e}\n{script}"));
    }

    /// A and B hold the same tables, keys, foreign keys and views, down to the `CREATE` text.
    async fn assert_same(&self) {
        let a = self.defs(&self.a, None, false).await;
        let b = self.defs(&self.b, None, false).await;
        let names =
            |d: &SchemaDefs| -> Vec<String> { d.tables.iter().map(|t| t.name.clone()).collect() };
        assert_eq!(names(&a), names(&b));
        for (x, y) in a.tables.iter().zip(&b.tables) {
            assert!(
                x.def.same_structure(&y.def),
                "{} differs:\n{:#?}\n{:#?}",
                x.name,
                x.def,
                y.def
            );
            assert_eq!(x.foreign_keys, y.foreign_keys, "{}", x.name);
        }
        let views = |d: &SchemaDefs| -> Vec<(String, String)> {
            d.views
                .iter()
                .map(|v| {
                    (
                        v.name.clone(),
                        v.create_sql.replace(&format!("`{}`", d.database), "`db`"),
                    )
                })
                .collect()
        };
        assert_eq!(views(&a), views(&b));
        let text_a = schema_ddl(self.pool(), &self.a, None).await.unwrap().ddl;
        let text_b = schema_ddl(self.pool(), &self.b, None).await.unwrap().ddl;
        assert_eq!(text_a, text_b.replace(&self.b, &self.a));
        // Nothing is left to do.
        let (_, _, plan) = self.plan(&SyncOptions::default()).await;
        assert!(plan.items.is_empty(), "{:?}", plan.items);
        assert_eq!(plan.script(&[]), "-- Already identical: nothing to sync.");
    }

    async fn done(self) {
        for db in [&self.a, &self.b] {
            self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
        }
        self.session.close().await;
    }
}

fn ids(plan: &SyncPlan) -> Vec<String> {
    plan.items.iter().map(|i| i.id.clone()).collect()
}

fn script_of(plan: &SyncPlan, keep: impl Fn(&sync::SyncItem) -> bool) -> String {
    let chosen: Vec<String> = plan
        .items
        .iter()
        .filter(|i| keep(i))
        .map(|i| i.id.clone())
        .collect();
    plan.script(&chosen)
}

#[tokio::test]
async fn mysql_sync_makes_b_like_a_and_leaves_unchecked_items_alone() {
    let Some(ctx) = Ctx::new("db").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE parent (id INT UNSIGNED NOT NULL AUTO_INCREMENT, code VARCHAR(30) NOT NULL, \
             PRIMARY KEY (id), UNIQUE KEY uq_code (code)) ENGINE=InnoDB COMMENT='parents'",
            "CREATE TABLE child (id INT NOT NULL AUTO_INCREMENT, parent_id INT UNSIGNED NOT NULL, \
             label VARCHAR(100) NOT NULL DEFAULT 'x', note TEXT NULL, PRIMARY KEY (id), \
             KEY idx_parent (parent_id), CONSTRAINT fk_child_parent FOREIGN KEY (parent_id) \
             REFERENCES parent (id) ON DELETE CASCADE) ENGINE=InnoDB",
            // Created after zz_last although its name comes first.
            "CREATE TABLE zz_last (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE TABLE a_first (id INT NOT NULL, last_id INT NOT NULL, PRIMARY KEY (id), \
             KEY idx_last (last_id), CONSTRAINT fk_first_last FOREIGN KEY (last_id) \
             REFERENCES zz_last (id)) ENGINE=InnoDB",
            "CREATE VIEW v_child AS SELECT id, label FROM child",
            "CREATE VIEW v_both AS SELECT id FROM parent",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE parent (id INT UNSIGNED NOT NULL AUTO_INCREMENT, code VARCHAR(20) NOT NULL, \
             PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE TABLE child (id INT NOT NULL AUTO_INCREMENT, parent_id INT UNSIGNED NOT NULL, \
             label VARCHAR(50) NOT NULL DEFAULT 'y', obsolete INT NULL, PRIMARY KEY (id), \
             KEY idx_parent (parent_id), CONSTRAINT fk_child_parent FOREIGN KEY (parent_id) \
             REFERENCES parent (id) ON DELETE RESTRICT) ENGINE=InnoDB",
            "CREATE TABLE only_b (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
            "CREATE VIEW v_both AS SELECT id, code FROM parent",
            "CREATE VIEW v_gone AS SELECT id FROM only_b",
            "INSERT INTO parent (code) VALUES ('p1'), ('p2')",
            "INSERT INTO child (parent_id, label) VALUES (1, 'kept'), (2, 'also kept')",
        ],
    )
    .await;

    let (_, _, plan) = ctx.plan(&SyncOptions::default()).await;
    let destructive: Vec<&str> = plan
        .items
        .iter()
        .filter(|i| i.destructive)
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(
        destructive,
        [
            "alter:child:DROP COLUMN `obsolete`",
            "drop:only_b",
            "drop-view:v_gone"
        ]
    );
    let all = ids(&plan);
    for wanted in [
        "create:a_first",
        "create:zz_last",
        "create-view:v_child",
        "replace-view:v_both",
        "fk:child:change:fk_child_parent",
    ] {
        assert!(all.iter().any(|i| i == wanted), "{wanted} in {all:?}");
    }
    assert!(
        plan.items
            .iter()
            .any(|i| i.label.starts_with("ADD CONSTRAINT `uq_code` UNIQUE INDEX"))
    );

    // What the dialog starts with: nothing destructive. It runs with another database current
    // (the statements name B), so a `REFERENCES zz_last` inside a CREATE TABLE has to resolve
    // against the table's own database.
    let safe = script_of(&plan, |i| !i.destructive);
    ctx.run("mysql", &safe).await;
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT label FROM child ORDER BY id")
            .await,
        [[json!("kept")], [json!("also kept")]]
    );
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT COUNT(*) FROM only_b").await,
        [[json!(0)]],
        "the unchecked DROP TABLE did not run"
    );
    let (_, _, rest) = ctx.plan(&SyncOptions::default()).await;
    assert_eq!(
        ids(&rest),
        [
            "alter:child:DROP COLUMN `obsolete`",
            "drop:only_b",
            "drop-view:v_gone"
        ]
    );

    // Then the rest.
    ctx.run(&ctx.b, &script_of(&rest, |_| true)).await;
    ctx.assert_same().await;
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_a_rename_pairing_keeps_the_data() {
    let Some(ctx) = Ctx::new("rename").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE t (id INT NOT NULL, full_name VARCHAR(50) NOT NULL DEFAULT '', \
           score INT NOT NULL DEFAULT 0, PRIMARY KEY (id), KEY idx_name (full_name))",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE t (id INT NOT NULL, name VARCHAR(50) NOT NULL DEFAULT '', \
             score INT NOT NULL DEFAULT 0, PRIMARY KEY (id), KEY idx_name (name))",
            "INSERT INTO t (id, name, score) VALUES (1, 'ann', 10), (2, 'bob', 20)",
        ],
    )
    .await;

    // Unpaired, the column is dropped and a new one added: the data would go.
    let (_, _, unpaired) = ctx.plan(&SyncOptions::default()).await;
    assert!(
        unpaired
            .items
            .iter()
            .any(|i| i.label == "DROP COLUMN `name`" && i.destructive)
    );
    assert_eq!(unpaired.renames.len(), 1);
    assert_eq!(unpaired.renames[0].only_a[0].name, "full_name");
    assert_eq!(unpaired.renames[0].only_b[0].name, "name");

    let options = SyncOptions {
        pair: None,
        renames: vec![ColumnPair {
            table: "t".into(),
            from: "name".into(),
            to: "full_name".into(),
        }],
    };
    let (_, _, paired) = ctx.plan(&options).await;
    assert!(
        paired.items.iter().all(|i| !i.destructive),
        "{:?}",
        ids(&paired)
    );
    ctx.run(&ctx.b, &script_of(&paired, |_| true)).await;
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT id, full_name, score FROM t ORDER BY id")
            .await,
        [
            [json!(1), json!("ann"), json!(10)],
            [json!(2), json!("bob"), json!(20)]
        ]
    );
    ctx.assert_same().await;
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_table_compare_pairs_two_tables_whatever_they_are_called() {
    let Some(ctx) = Ctx::new("pair").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE users (id INT NOT NULL AUTO_INCREMENT, boss INT NULL, email VARCHAR(100) NOT NULL, \
             PRIMARY KEY (id), KEY idx_boss (boss), CONSTRAINT fk_boss FOREIGN KEY (boss) \
             REFERENCES users (id) ON DELETE SET NULL) ENGINE=InnoDB",
            "CREATE TABLE other (id INT NOT NULL, PRIMARY KEY (id))",
            "CREATE VIEW va AS SELECT id FROM other",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE users_v2 (id INT NOT NULL AUTO_INCREMENT, boss INT NULL, \
             PRIMARY KEY (id), KEY idx_boss (boss)) ENGINE=InnoDB",
            "INSERT INTO users_v2 (id, boss) VALUES (1, NULL), (2, 1)",
            "CREATE TABLE other (id INT NOT NULL, PRIMARY KEY (id))",
            "INSERT INTO other (id) VALUES (1), (2)",
            "CREATE VIEW vb AS SELECT id AS i FROM other",
        ],
    )
    .await;

    let options = SyncOptions {
        pair: Some(("users".into(), "users_v2".into())),
        renames: Vec::new(),
    };
    let (a, b, plan) = ctx.plan(&options).await;
    // Only these two tables were read.
    assert_eq!(a.tables.len(), 1);
    assert!(a.views.is_empty() && b.views.is_empty());
    assert!(plan.items.iter().all(|i| i.table == "users_v2"));
    let script = script_of(&plan, |_| true);
    assert!(
        script.contains("ALTER TABLE `it_mysql_sync_pair_b`.`users_v2`"),
        "{script}"
    );
    ctx.run(&ctx.b, &script).await;
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT id, boss, email FROM users_v2 ORDER BY id")
            .await,
        [
            [json!(1), Value::Null, json!("")],
            [json!(2), json!(1), json!("")]
        ]
    );
    // Same columns and keys; the self-reference points at each table's own name.
    let (a, b, again) = ctx.plan(&options).await;
    assert!(again.items.is_empty(), "{:?}", ids(&again));
    assert!(a.tables[0].def.same_structure(&b.tables[0].def));
    assert_eq!(b.tables[0].foreign_keys[0].ref_table, "users_v2");

    // Two views.
    let views = SyncOptions {
        pair: Some(("va".into(), "vb".into())),
        renames: Vec::new(),
    };
    let (_, _, plan) = ctx.plan(&views).await;
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT id FROM vb ORDER BY id")
            .await
            .len(),
        2
    );
    assert!(ctx.plan(&views).await.2.items.is_empty());

    // A table and a view, or a missing name, is no pair.
    let mixed = SyncOptions {
        pair: Some(("users".into(), "vb".into())),
        renames: Vec::new(),
    };
    let (a_all, b_all) = (
        ctx.defs(&ctx.a, None, true).await,
        ctx.defs(&ctx.b, None, true).await,
    );
    assert!(matches!(
        sync::plan(&a_all, &b_all, &mixed),
        Err(AppError::Invalid(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_rebuilds_foreign_keys_around_a_type_change() {
    let Some(ctx) = Ctx::new("types").await else {
        return;
    };
    let tables = |ty: &str| {
        vec![
            format!("CREATE TABLE parent (id {ty} NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB"),
            format!(
                "CREATE TABLE child (id INT NOT NULL AUTO_INCREMENT, pid {ty} NOT NULL, \
                 PRIMARY KEY (id), KEY idx_pid (pid), CONSTRAINT fk_cp FOREIGN KEY (pid) \
                 REFERENCES parent (id)) ENGINE=InnoDB"
            ),
            // A second key that points at parent.id.
            format!(
                "CREATE TABLE other (id INT NOT NULL, ref_id {ty} NOT NULL, PRIMARY KEY (id), \
                 KEY idx_ref (ref_id), CONSTRAINT fk_other FOREIGN KEY (ref_id) \
                 REFERENCES parent (id)) ENGINE=InnoDB"
            ),
        ]
    };
    for (db, ty) in [(&ctx.a, "BIGINT"), (&ctx.b, "INT")] {
        for statement in tables(ty) {
            ctx.sql(db, &statement).await;
        }
    }
    ctx.many(
        &ctx.b,
        &[
            "INSERT INTO parent (id) VALUES (1), (2)",
            "INSERT INTO child (pid) VALUES (1), (2)",
            "INSERT INTO other (id, ref_id) VALUES (1, 2)",
        ],
    )
    .await;

    let (_, _, plan) = ctx.plan(&SyncOptions::default()).await;
    assert!(
        plan.items.iter().all(|i| !i.destructive),
        "{:?}",
        ids(&plan)
    );
    assert!(ids(&plan).iter().any(|i| i == "fk:child:change:fk_cp"));
    assert!(ids(&plan).iter().any(|i| i == "fk:other:change:fk_other"));
    // Every key is let go before the columns change, and back after.
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    assert_eq!(
        ctx.rows(&ctx.b, "SELECT COUNT(*) FROM child").await,
        [[json!(2)]]
    );
    ctx.assert_same().await;
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_creates_tables_that_point_at_each_other() {
    let Some(ctx) = Ctx::new("cycle").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE x (id INT NOT NULL, y_id INT NULL, PRIMARY KEY (id), KEY idx_y (y_id)) ENGINE=InnoDB",
            "CREATE TABLE y (id INT NOT NULL, x_id INT NULL, PRIMARY KEY (id), KEY idx_x (x_id), \
             CONSTRAINT fk_y FOREIGN KEY (x_id) REFERENCES x (id)) ENGINE=InnoDB",
            "ALTER TABLE x ADD CONSTRAINT fk_x FOREIGN KEY (y_id) REFERENCES y (id)",
            // A table that points at itself is no cycle.
            "CREATE TABLE tree (id INT NOT NULL, up INT NULL, PRIMARY KEY (id), KEY idx_up (up), \
             CONSTRAINT fk_up FOREIGN KEY (up) REFERENCES tree (id)) ENGINE=InnoDB",
        ],
    )
    .await;
    let (_, _, plan) = ctx.plan(&SyncOptions::default()).await;
    let script = script_of(&plan, |_| true);
    assert!(script.contains("SET FOREIGN_KEY_CHECKS = 0;") && script.contains("form a cycle"));
    ctx.run(&ctx.b, &script).await;
    // The checks are back on for whoever uses the connection next: a fresh one has them on.
    ctx.assert_same().await;
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_creates_a_table_whose_key_points_at_a_column_it_adds() {
    let Some(ctx) = Ctx::new("addref").await else {
        return;
    };
    ctx.many(
        &ctx.b,
        &["CREATE TABLE customers (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB"],
    )
    .await;
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE customers (id INT NOT NULL, code VARCHAR(10) NOT NULL, \
             PRIMARY KEY (id), UNIQUE KEY uq_code (code)) ENGINE=InnoDB",
            "CREATE TABLE orders (id INT NOT NULL, code VARCHAR(10) NULL, PRIMARY KEY (id), \
             KEY idx_code (code), CONSTRAINT fk_code FOREIGN KEY (code) REFERENCES customers (code)) \
             ENGINE=InnoDB",
        ],
    )
    .await;
    let (_, _, plan) = ctx.plan(&SyncOptions::default()).await;
    // The new table's inline key needs customers.code, which the same run adds.
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    ctx.assert_same().await;
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_leaves_tables_it_cannot_model_alone_and_reads_only_what_is_asked() {
    let Some(ctx) = Ctx::new("defs").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            // A primary key on a prefix cannot be edited, so it cannot be synced.
            "CREATE TABLE odd (name VARCHAR(50) NOT NULL, PRIMARY KEY (name(10)))",
            "CREATE TABLE fine (id INT NOT NULL AUTO_INCREMENT, PRIMARY KEY (id)) AUTO_INCREMENT=40",
            "CREATE VIEW v AS SELECT id FROM fine",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &["CREATE TABLE odd (name VARCHAR(50) NOT NULL, PRIMARY KEY (name(10)))"],
    )
    .await;

    let a = ctx.defs(&ctx.a, None, true).await;
    assert_eq!(a.skipped.len(), 1);
    assert_eq!(a.skipped[0].name, "odd");
    assert_eq!(a.tables.len(), 1);
    // Without the counter, which is data.
    assert!(!a.tables[0].create_sql.contains("AUTO_INCREMENT=40"));
    assert!(a.tables[0].create_sql.starts_with("CREATE TABLE `fine`"));
    let (_, _, plan) = ctx.plan(&SyncOptions::default()).await;
    assert_eq!(ids(&plan), ["create:fine", "create-view:v"]);
    assert!(plan.notes.iter().any(|n| n.contains("odd")));

    // Only what is asked: no CREATE text without `with_create`, and views by name too.
    let fine = ctx.defs(&ctx.a, Some(&["fine"]), false).await;
    assert!(fine.views.is_empty() && fine.tables[0].create_sql.is_empty());
    let view = ctx.defs(&ctx.a, Some(&["v"]), false).await;
    assert!(view.tables.is_empty() && view.views[0].name == "v");
    assert!(!view.views[0].create_sql.contains("DEFINER="));
    let missing =
        sync::load::schema_defs(ctx.pool(), &ctx.a, Some(&["nope".to_string()]), false).await;
    assert!(matches!(missing, Err(AppError::NotFound(_))));
    let system = sync::load::schema_defs(ctx.pool(), "mysql", None, false).await;
    assert!(matches!(system, Err(AppError::Invalid(_))));

    // The DDL text of one table or view.
    let text = schema_ddl(ctx.pool(), &ctx.a, Some("fine"))
        .await
        .unwrap()
        .ddl;
    assert!(text.starts_with("CREATE TABLE `fine`") && !text.contains("CREATE VIEW"));
    assert!(!text.contains("AUTO_INCREMENT=40"));
    let text = schema_ddl(ctx.pool(), &ctx.a, Some("v")).await.unwrap().ddl;
    assert!(text.contains("VIEW `v`") && !text.contains("DEFINER="));
    assert!(matches!(
        schema_ddl(ctx.pool(), &ctx.a, Some("nope")).await,
        Err(AppError::NotFound(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn mysql_sync_carries_column_srids() {
    let Some(ctx) = Ctx::new("srid").await else {
        return;
    };
    let create =
        "CREATE TABLE place (id INT NOT NULL, at POINT NOT NULL SRID 4326, PRIMARY KEY (id))";
    // Column SRIDs are MySQL 8.0+; 5.7 says it keeps none, and the sync leaves them out there.
    if ctx
        .session
        .execute(&ctx.conn, create, Some(&ctx.a))
        .await
        .is_err()
    {
        assert!(!ctx.defs(&ctx.b, None, false).await.srids);
        ctx.done().await;
        return;
    }
    ctx.many(
        &ctx.b,
        &["CREATE TABLE place (id INT NOT NULL, at POINT NOT NULL, PRIMARY KEY (id))"],
    )
    .await;
    let (a, _, plan) = ctx.plan(&SyncOptions::default()).await;
    assert!(a.srids);
    assert_eq!(a.tables[0].def.columns[1].srid, Some(4326));
    assert_eq!(ids(&plan).len(), 1, "{:?}", plan.items);
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    ctx.assert_same().await;
    // A rename writes the whole column and keeps it.
    ctx.sql(
        &ctx.b,
        "ALTER TABLE place CHANGE COLUMN at loc POINT NOT NULL SRID 4326",
    )
    .await;
    let options = SyncOptions {
        renames: vec![ColumnPair {
            table: "place".into(),
            from: "loc".into(),
            to: "at".into(),
        }],
        ..SyncOptions::default()
    };
    let (_, _, plan) = ctx.plan(&options).await;
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    ctx.assert_same().await;
    ctx.done().await;
}

/// MySQL 5.7 (and MariaDB before 10.8) take `DESC` in an index but store the part ascending. A
/// sync from a server that keeps it makes the index ascending there with a note, so the next
/// compare finds nothing; the structure editor refuses the part instead of applying it forever.
#[tokio::test]
async fn mysql_sync_and_the_editor_leave_desc_out_where_the_server_cannot_keep_it() {
    let Some(ctx) = Ctx::new("desc").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &["CREATE TABLE t (id INT NOT NULL, x INT NOT NULL, PRIMARY KEY (id), KEY ix (x DESC))"],
    )
    .await;
    ctx.many(
        &ctx.b,
        &["CREATE TABLE t (id INT NOT NULL, x INT NOT NULL, PRIMARY KEY (id))"],
    )
    .await;
    // A as a server that keeps DESC reads it (MySQL 8.0+ reads it so itself).
    let source = async || {
        let mut a = ctx.defs(&ctx.a, None, true).await;
        a.tables[0].def.indexes[0].columns[0].desc = true;
        a
    };
    let b = ctx.defs(&ctx.b, None, false).await;
    let keeps = b.desc_indexes;
    let plan = sync::plan(&source().await, &b, &SyncOptions::default()).unwrap();
    let add = if keeps {
        "alter:t:ADD INDEX `ix` (`x` DESC)"
    } else {
        "alter:t:ADD INDEX `ix` (`x`)"
    };
    assert_eq!(ids(&plan), [add]);
    assert_eq!(
        plan.notes.iter().any(|n| n.contains("ascending")),
        !keeps,
        "{:?}",
        plan.notes
    );
    ctx.run(&ctx.b, &script_of(&plan, |_| true)).await;
    let b = ctx.defs(&ctx.b, None, false).await;
    let again = sync::plan(&source().await, &b, &SyncOptions::default()).unwrap();
    assert!(again.items.is_empty(), "{:?}", again.items);
    ctx.assert_same().await;

    let live = alter::load::table_def(ctx.pool(), &ctx.b, "t")
        .await
        .unwrap();
    let mut desired = live.clone();
    desired.indexes[0].name = "iy".into();
    desired.indexes[0].columns[0].desc = true;
    let applied = alter::apply::apply(ctx.pool(), &ctx.b, "t", &live, &desired).await;
    if keeps {
        applied.unwrap();
        let read = alter::load::table_def(ctx.pool(), &ctx.b, "t")
            .await
            .unwrap();
        assert!(alter::diff(&read, &desired).unwrap().is_empty());
    } else {
        assert!(
            matches!(&applied, Err(AppError::Invalid(m)) if m.contains("DESC")),
            "{applied:?}"
        );
    }
    ctx.done().await;
}

/// Every pooled connection talks utf8mb4, also after the pool resets it: MySQL 5.7's reset falls
/// back to the server's `latin1`, which stored `한글` double-encoded.
#[tokio::test]
async fn mysql_text_survives_every_pooled_connection() {
    let Some(ctx) = Ctx::new("charset").await else {
        return;
    };
    ctx.sql(&ctx.a, "CREATE TABLE t (id INT PRIMARY KEY, s VARCHAR(20))")
        .await;
    for id in 0..6 {
        let names = ctx
            .rows(
                &ctx.a,
                "SELECT @@character_set_client, @@character_set_connection, @@character_set_results",
            )
            .await;
        assert_eq!(names, vec![vec![json!("utf8mb4"); 3]], "query {id}");
        ctx.sql(&ctx.a, &format!("INSERT INTO t VALUES ({id}, '한글')"))
            .await;
    }
    let stored = ctx.rows(&ctx.a, "SELECT DISTINCT HEX(s), s FROM t").await;
    assert_eq!(stored, vec![vec![json!("ED959CEAB880"), json!("한글")]]);
    ctx.done().await;
}
