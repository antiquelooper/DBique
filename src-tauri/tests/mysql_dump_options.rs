//! Dump and restore options against the MySQL in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Every test works in its own `it_dopt_*`
//! databases and drops them first and last.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use dbique_lib::db::mysql::dump::restore::{RestoreOptions, restore_with, scan};
use dbique_lib::db::mysql::dump::{
    self as mysql_dump, DumpContent, DumpOptions, DumpReport, InsertMode,
};
use dbique_lib::db::mysql::exec::{self, Job, Runs};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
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
    dir: tempfile::TempDir,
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
            dir: tempfile::tempdir().unwrap(),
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

    async fn drop_db(&self, db: &str) {
        self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
            .await;
    }

    async fn fresh(&self, db: &str) {
        self.drop_db(db).await;
        self.sql(
            "mysql",
            &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci"),
        )
        .await;
    }

    async fn scalar(&self, db: &str, query: &str) -> Value {
        self.sql(db, query).await.rows[0][0].clone()
    }

    async fn count(&self, db: &str, table: &str) -> Value {
        self.scalar(db, &format!("SELECT COUNT(*) FROM {table}"))
            .await
    }

    async fn tables(&self, db: &str) -> Vec<String> {
        self.sql(
            "mysql",
            &format!(
                "SELECT TABLE_NAME FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = '{db}' AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME"
            ),
        )
        .await
        .rows
        .into_iter()
        .map(|row| row[0].as_str().unwrap().to_string())
        .collect()
    }

    async fn database_exists(&self, db: &str) -> bool {
        self.scalar(
            "mysql",
            &format!("SELECT COUNT(*) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '{db}'"),
        )
        .await
            == json!(1)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Dumps `db` and returns the report and the text.
    async fn dump(&self, db: &str, options: &DumpOptions) -> (DumpReport, String, PathBuf) {
        let path = self.file(&format!("{db}.sql"));
        let report = mysql_dump::dump_with(self.pool(), db, &path, options, &Job::default())
            .await
            .unwrap_or_else(|e| panic!("dump {db}: {e}"));
        (report, std::fs::read_to_string(&path).unwrap(), path)
    }
}

/// Three tables with rows, a view, a function, a procedure, two triggers and a disabled event.
async fn seed(ctx: &Ctx, db: &str) {
    ctx.fresh(db).await;
    for query in [
        "CREATE TABLE users (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(50) NOT NULL, score INT NOT NULL DEFAULT 0)",
        "CREATE TABLE orders (id INT AUTO_INCREMENT PRIMARY KEY, user_id INT NOT NULL, total INT NOT NULL)",
        "CREATE TABLE audit (id INT AUTO_INCREMENT PRIMARY KEY, note VARCHAR(100))",
        "INSERT INTO users (id, name, score) VALUES (1, 'new1', 10), (2, 'two', 20)",
        "INSERT INTO orders (user_id, total) VALUES (1, 5), (1, 7), (2, 9)",
        // The counter moves past the rows, so a structure-only dump must not carry it.
        "INSERT INTO audit (note) VALUES ('a'), ('b'), ('c')",
        "DELETE FROM audit",
        "CREATE VIEW v_users AS SELECT id, name FROM users",
        "CREATE FUNCTION double_it(x INT) RETURNS INT DETERMINISTIC RETURN x * 2",
        "CREATE PROCEDURE add_user(IN n VARCHAR(50)) BEGIN INSERT INTO users (name, score) VALUES (n, 1); END",
        "CREATE TRIGGER users_ai AFTER INSERT ON users FOR EACH ROW INSERT INTO audit (note) VALUES (CONCAT('user ', NEW.name))",
        "CREATE TRIGGER orders_bi BEFORE INSERT ON orders FOR EACH ROW SET NEW.total = NEW.total + 0",
        "CREATE EVENT ev_cleanup ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM audit WHERE id < 0",
    ] {
        ctx.sql(db, query).await;
    }
}

fn with(content: DumpContent) -> DumpOptions {
    DumpOptions {
        content,
        ..DumpOptions::default()
    }
}

#[tokio::test]
async fn structure_only_makes_empty_tables() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_s_src", "it_dopt_s_dst");
    seed(&ctx, src).await;
    ctx.fresh(dst).await;

    let (report, text, path) = ctx.dump(src, &with(DumpContent::Structure)).await;
    assert_eq!((report.tables, report.views, report.rows), (3, 1, 0));
    // The trigger bodies insert too, but not as a row list.
    assert!(!text.contains("VALUES\n"), "no rows");
    assert!(
        !text.contains("AUTO_INCREMENT="),
        "an empty table starts at 1: {text}"
    );
    assert!(text.contains("DROP TABLE IF EXISTS `users`;"));
    assert!(text.contains("CREATE TABLE `users`"));
    assert!(text.contains("VIEW `v_users`"));

    mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(ctx.tables(dst).await, ["audit", "orders", "users"]);
    for table in ["users", "orders", "audit"] {
        assert_eq!(ctx.count(dst, table).await, json!(0), "{table}");
    }
    // The trigger came along: an insert gets id 1 and fires it.
    ctx.sql(dst, "INSERT INTO users (name) VALUES ('first')")
        .await;
    assert_eq!(ctx.scalar(dst, "SELECT MAX(id) FROM users").await, json!(1));
    assert_eq!(ctx.count(dst, "audit").await, json!(1));

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn data_only_loads_into_an_existing_schema() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_d_src", "it_dopt_d_dst");
    seed(&ctx, src).await;
    // The same schema, empty, and a row the dump must leave alone.
    ctx.fresh(dst).await;
    for table in ["users", "orders", "audit"] {
        ctx.sql(dst, &format!("CREATE TABLE {table} LIKE {src}.{table}"))
            .await;
    }
    ctx.sql(dst, "INSERT INTO audit (note) VALUES ('keep me')")
        .await;

    let (report, text, path) = ctx.dump(src, &with(DumpContent::Data)).await;
    assert_eq!((report.tables, report.views, report.rows), (3, 0, 5));
    assert_eq!((report.triggers, report.routines, report.events), (0, 0, 0));
    for forbidden in ["DROP", "CREATE", "VIEW", "TRIGGER", "DELIMITER"] {
        assert!(!text.contains(forbidden), "{forbidden} in a data-only dump");
    }
    assert!(text.contains("INSERT INTO `users`"));

    let restored = mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(restored.failed, 0);
    assert_eq!(ctx.count(dst, "users").await, json!(2));
    assert_eq!(ctx.count(dst, "orders").await, json!(3));
    assert_eq!(
        ctx.scalar(dst, "SELECT note FROM audit").await,
        json!("keep me"),
        "the existing row stays, and no trigger fired for the loaded rows"
    );

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn insert_ignore_keeps_and_replace_overwrites_conflicting_rows() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_i_src", "it_dopt_i_dst");
    seed(&ctx, src).await;
    ctx.fresh(dst).await;
    ctx.sql(dst, &format!("CREATE TABLE users LIKE {src}.users"))
        .await;
    let reset = || async {
        ctx.sql(dst, "DELETE FROM users").await;
        ctx.sql(
            dst,
            "INSERT INTO users (id, name, score) VALUES (1, 'old', 0), (3, 'three', 30)",
        )
        .await;
    };
    let options = |insert| DumpOptions {
        content: DumpContent::Data,
        tables: Some(vec!["users".into()]),
        insert,
        ..DumpOptions::default()
    };
    let names = || async {
        let rows = ctx.sql(dst, "SELECT id, name FROM users ORDER BY id").await;
        rows.rows.into_iter().map(Value::Array).collect::<Vec<_>>()
    };

    // Plain INSERT: the clash with id 1 fails the file.
    reset().await;
    let (_, text, path) = ctx.dump(src, &options(InsertMode::Insert)).await;
    assert!(text.contains("INSERT INTO `users`") && !text.contains("IGNORE"));
    let err = mysql_dump::restore(ctx.pool(), dst, &path)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::Query(m) if m.contains("Statement") && m.contains("Duplicate")),
        "{err}"
    );
    assert_eq!(names().await, [json!([1, "old"]), json!([3, "three"])]);

    // INSERT IGNORE: the existing row wins, the new one is added.
    reset().await;
    let (_, text, path) = ctx.dump(src, &options(InsertMode::Ignore)).await;
    assert!(text.contains("INSERT IGNORE INTO `users`"));
    mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(
        names().await,
        [json!([1, "old"]), json!([2, "two"]), json!([3, "three"])]
    );

    // REPLACE: the dumped row wins.
    reset().await;
    let (_, text, path) = ctx.dump(src, &options(InsertMode::Replace)).await;
    assert!(text.contains("REPLACE INTO `users`") && !text.contains("INSERT"));
    mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(
        names().await,
        [json!([1, "new1"]), json!([2, "two"]), json!([3, "three"])]
    );

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn selected_tables_only_and_a_missing_one_leaves_the_file_alone() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_t_src", "it_dopt_t_dst");
    seed(&ctx, src).await;
    ctx.fresh(dst).await;

    let options = DumpOptions {
        tables: Some(vec!["users".into()]),
        ..DumpOptions::default()
    };
    let (report, text, path) = ctx.dump(src, &options).await;
    // One table, its trigger and the database-wide routines; no views.
    assert_eq!(
        (
            report.tables,
            report.views,
            report.triggers,
            report.routines
        ),
        (1, 0, 1, 2)
    );
    assert_eq!(report.rows, 2);
    assert!(text.contains("CREATE TABLE `users`") && text.contains("INSERT INTO `users`"));
    assert!(!text.contains("`orders`") && !text.contains("`audit`"));
    assert!(!text.contains("VIEW"));
    assert!(text.contains("TRIGGER `users_ai`") && !text.contains("orders_bi"));
    assert!(text.contains("FUNCTION `double_it`") && text.contains("PROCEDURE `add_user`"));

    // The trigger's body writes to `audit`, which is not in this dump, so it only needs the
    // table to exist when it fires, not when it is created.
    mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(ctx.tables(dst).await, ["users"]);

    // A table that is gone, or no table at all: refused before the file is touched.
    let keep = ctx.file("keep.sql");
    std::fs::write(&keep, "keep").unwrap();
    for tables in [vec!["users".to_string(), "gone".to_string()], Vec::new()] {
        let options = DumpOptions {
            tables: Some(tables),
            ..DumpOptions::default()
        };
        let err = mysql_dump::dump_with(ctx.pool(), src, &keep, &options, &Job::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::NotFound(_) | AppError::Invalid(_)),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&keep).unwrap(), "keep");
    }

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn triggers_routines_and_events_round_trip_and_work() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_r_src", "it_dopt_r_dst");
    seed(&ctx, src).await;
    ctx.fresh(dst).await;

    // Events are off by default.
    let (report, text, _) = ctx.dump(src, &DumpOptions::default()).await;
    assert_eq!((report.triggers, report.routines, report.events), (2, 2, 0));
    assert!(!text.contains("CREATE EVENT"));

    let options = DumpOptions {
        events: true,
        ..DumpOptions::default()
    };
    let (report, text, path) = ctx.dump(src, &options).await;
    assert_eq!((report.triggers, report.routines, report.events), (2, 2, 1));
    assert!(!text.contains("DEFINER="), "no definer anywhere: {text}");
    assert!(text.contains("DELIMITER ;;") && text.contains("DELIMITER ;\n"));
    for drop in [
        "DROP TRIGGER IF EXISTS `users_ai`;;",
        "DROP FUNCTION IF EXISTS `double_it`;;",
        "DROP PROCEDURE IF EXISTS `add_user`;;",
        "DROP EVENT IF EXISTS `ev_cleanup`;;",
    ] {
        assert!(text.contains(drop), "{drop}");
    }
    let at = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    assert!(
        at("INSERT INTO `users`") < at("CREATE TRIGGER"),
        "triggers after the rows"
    );
    assert!(
        at("CREATE FUNCTION") < at("VIEW `v_users`"),
        "routines before views"
    );
    assert!(at("VIEW `v_users`") < at("CREATE TRIGGER"));
    assert!(
        at("CREATE TRIGGER") < at("CREATE EVENT"),
        "events come last"
    );

    // What `restore` will say about the file, before it runs anything.
    let scanned = scan(&path, dst).await.unwrap();
    assert_eq!(scanned.dropped.names, ["audit", "orders", "users"]);
    assert_eq!(scanned.created.names, ["audit", "orders", "users"]);
    assert_eq!(scanned.database_statements.total, 0);
    for routine in [
        "TRIGGER users_ai",
        "TRIGGER orders_bi",
        "FUNCTION double_it",
        "PROCEDURE add_user",
        "EVENT ev_cleanup",
    ] {
        assert!(
            scanned.routines.names.iter().any(|n| n == routine),
            "{routine} in {:?}",
            scanned.routines.names
        );
    }

    let restored = mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(restored.failed, 0);
    assert_eq!(restored.statements, scanned.statements);
    // Loading the file again replaces everything, drops included.
    let again = mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(again.statements, scanned.statements);

    // They work, and write into `dst`, not into the source.
    assert_eq!(
        ctx.scalar(dst, "SELECT double_it(21)").await,
        json!(42),
        "function"
    );
    ctx.sql(dst, "CALL add_user('zed')").await;
    assert_eq!(
        ctx.scalar(dst, "SELECT name FROM users WHERE score = 1")
            .await,
        json!("zed"),
        "procedure"
    );
    assert_eq!(
        ctx.scalar(dst, "SELECT note FROM audit").await,
        json!("user zed"),
        "trigger"
    );
    assert_eq!(ctx.count(src, "audit").await, json!(0), "source untouched");
    assert_eq!(
        ctx.scalar(
            "mysql",
            &format!("SELECT STATUS FROM information_schema.EVENTS WHERE EVENT_SCHEMA = '{dst}'")
        )
        .await,
        json!("DISABLED"),
        "event keeps its state"
    );
    // The stored sql_mode is the source's, not the dump session's NO_AUTO_VALUE_ON_ZERO.
    let modes = |db: &str| {
        format!(
            "SELECT GROUP_CONCAT(CONCAT(ROUTINE_NAME, '=', SQL_MODE) ORDER BY ROUTINE_NAME) \
             FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = '{db}'"
        )
    };
    let wanted = ctx.scalar("mysql", &modes(src)).await;
    assert_eq!(ctx.scalar("mysql", &modes(dst)).await, wanted);
    assert_ne!(wanted, json!("add_user=NO_AUTO_VALUE_ON_ZERO"));

    // Each kind can be left out, and so can the drops.
    let bare = DumpOptions {
        triggers: false,
        routines: false,
        events: false,
        drop_objects: false,
        ..DumpOptions::default()
    };
    let (report, text, _) = ctx.dump(src, &bare).await;
    assert_eq!((report.triggers, report.routines, report.events), (0, 0, 0));
    for absent in [
        "TRIGGER",
        "FUNCTION",
        "PROCEDURE",
        "EVENT",
        "DROP",
        "DELIMITER",
    ] {
        assert!(!text.contains(absent), "{absent} in {text}");
    }
    assert!(text.contains("CREATE TABLE `users`") && text.contains("VIEW `v_users`"));

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn the_plan_lists_tables_and_counts_objects() {
    let Some(ctx) = Ctx::new().await else { return };
    let src = "it_dopt_p_src";
    seed(&ctx, src).await;
    let plan = mysql_dump::dump_plan(ctx.pool(), src).await.unwrap();
    let names: Vec<&str> = plan.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["audit", "orders", "users"]);
    // `rows` is InnoDB's estimate, which lags behind a fresh insert; only the size is certain.
    let users = plan.tables.iter().find(|t| t.name == "users").unwrap();
    assert!(users.bytes > 0);
    assert_eq!(
        (plan.views, plan.triggers, plan.routines, plan.events),
        (1, 2, 2, 1)
    );
    assert!(
        mysql_dump::dump_plan(ctx.pool(), "it_dopt_no_such_db")
            .await
            .is_err()
    );
    ctx.drop_db(src).await;
}

#[tokio::test]
async fn restores_into_a_new_database_and_refuses_one_that_exists() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, new) = ("it_dopt_n_src", "it_dopt_n_new");
    seed(&ctx, src).await;
    ctx.drop_db(new).await;
    let (_, _, path) = ctx.dump(src, &DumpOptions::default()).await;

    let into_new = RestoreOptions {
        new_database: Some(new.into()),
        ..RestoreOptions::default()
    };
    let report = restore_with(ctx.pool(), src, &path, &into_new, &Job::default())
        .await
        .unwrap();
    assert_eq!(report.database, new);
    assert_eq!(ctx.tables(new).await, ["audit", "orders", "users"]);
    assert_eq!(ctx.count(new, "users").await, json!(2));
    assert_eq!(ctx.count(src, "users").await, json!(2), "source untouched");
    assert_eq!(ctx.count(src, "orders").await, json!(3));

    // The name is taken now: nothing runs, so the new database keeps what it has.
    ctx.sql(new, "DELETE FROM users").await;
    let err = restore_with(ctx.pool(), src, &path, &into_new, &Job::default())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Query(_)), "{err}");
    assert_eq!(ctx.count(new, "users").await, json!(0));

    // A file that cannot be opened creates nothing.
    let never = RestoreOptions {
        new_database: Some("it_dopt_n_never".into()),
        ..RestoreOptions::default()
    };
    ctx.drop_db("it_dopt_n_never").await;
    let err = restore_with(
        ctx.pool(),
        src,
        &ctx.file("missing.sql"),
        &never,
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::Invalid(_)), "{err}");
    assert!(!ctx.database_exists("it_dopt_n_never").await);
    // A blank name is refused too.
    let blank = RestoreOptions {
        new_database: Some("  ".into()),
        ..RestoreOptions::default()
    };
    assert!(
        restore_with(ctx.pool(), src, &path, &blank, &Job::default())
            .await
            .is_err()
    );

    ctx.drop_db(src).await;
    ctx.drop_db(new).await;
}

#[tokio::test]
async fn use_and_database_statements_are_skipped_unless_asked_for() {
    let Some(ctx) = Ctx::new().await else { return };
    let (dst, other, victim, made) = (
        "it_dopt_u_dst",
        "it_dopt_u_other",
        "it_dopt_u_victim",
        "it_dopt_u_made",
    );
    for db in [dst, other, victim, made] {
        ctx.fresh(db).await;
    }
    ctx.sql(other, "CREATE TABLE keep (a INT)").await;
    ctx.sql(other, "INSERT INTO keep VALUES (1)").await;
    ctx.drop_db(made).await;
    let file = ctx.file("sneaky.sql");
    std::fs::write(
        &file,
        format!(
            "-- USE {other};\n\
             USE `{other}`;\n\
             DROP TABLE IF EXISTS keep;\n\
             CREATE TABLE made_here (a VARCHAR(40));\n\
             /*!40000 DROP DATABASE IF EXISTS `{victim}`*/;\n\
             CREATE DATABASE /*!32312 IF NOT EXISTS*/ `{made}`;\n\
             ALTER DATABASE {other} CHARACTER SET latin1;\n\
             /*!50001 CREATE ALGORITHM=UNDEFINED */\n\
             /*!50013 DEFINER=CURRENT_USER SQL SECURITY DEFINER */\n\
             /*!50001 VIEW `{other}`.`v` AS select 1 AS `a` */;\n\
             CREATE DEFINER=CURRENT_USER PROCEDURE `{other}`.`p`() SELECT 1;\n\
             INSERT INTO made_here VALUES ('USE {other};');\n"
        ),
    )
    .unwrap();
    let objects = format!(
        "SELECT (SELECT COUNT(*) FROM information_schema.VIEWS WHERE TABLE_SCHEMA = '{other}') \
         + (SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = '{other}')"
    );

    let scanned = scan(&file, dst).await.unwrap();
    assert_eq!(scanned.statements, 9);
    assert_eq!(
        scanned.database_statements.names,
        [
            format!("USE {other}"),
            format!("DROP DATABASE {victim}"),
            format!("CREATE DATABASE {made}"),
            format!("ALTER DATABASE {other}"),
            format!("CREATE VIEW {other}.v"),
            format!("CREATE PROCEDURE {other}.p"),
        ]
    );
    assert_eq!(scanned.routines.total, 0);

    let report = mysql_dump::restore(ctx.pool(), dst, &file).await.unwrap();
    assert_eq!(
        (report.statements, report.skipped, report.failed),
        (9, 6, 0)
    );
    assert_eq!(ctx.count(other, "keep").await, json!(1), "not dropped");
    assert_eq!(
        ctx.scalar("mysql", &objects).await,
        json!(0),
        "no view or procedure made in {other}"
    );
    assert!(ctx.database_exists(victim).await, "not dropped");
    assert!(!ctx.database_exists(made).await, "not created");
    assert_eq!(
        ctx.scalar(
            "mysql",
            &format!(
                "SELECT DEFAULT_CHARACTER_SET_NAME FROM information_schema.SCHEMATA \
                 WHERE SCHEMA_NAME = '{other}'"
            )
        )
        .await,
        json!("utf8mb4"),
        "not altered"
    );
    assert_eq!(ctx.tables(dst).await, ["made_here"]);
    assert_eq!(
        ctx.scalar(dst, "SELECT a FROM made_here").await,
        json!(format!("USE {other};")),
        "a string that looks like a statement is data"
    );

    // Off: the file is obeyed, wherever it leads.
    let obey = RestoreOptions {
        ignore_database_statements: false,
        ..RestoreOptions::default()
    };
    ctx.sql(dst, "DROP TABLE made_here").await;
    let report = restore_with(ctx.pool(), dst, &file, &obey, &Job::default())
        .await
        .unwrap();
    assert_eq!((report.skipped, report.failed), (0, 0));
    assert_eq!(report.database, dst);
    assert!(!ctx.database_exists(victim).await, "dropped on request");
    assert!(ctx.database_exists(made).await, "created on request");
    assert_eq!(ctx.tables(other).await, ["made_here"], "keep was dropped");
    assert_eq!(
        ctx.scalar("mysql", &objects).await,
        json!(2),
        "made on request"
    );
    assert!(
        ctx.tables(dst).await.is_empty(),
        "everything went to {other}"
    );

    for db in [dst, other, victim, made] {
        ctx.drop_db(db).await;
    }
}

#[tokio::test]
async fn the_database_header_makes_a_dump_load_by_itself() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_h_src", "it_dopt_h_dst");
    seed(&ctx, src).await;
    ctx.fresh(dst).await;

    let options = DumpOptions {
        create_database: true,
        ..DumpOptions::default()
    };
    let (_, text, path) = ctx.dump(src, &options).await;
    assert!(text.contains(&format!("CREATE DATABASE IF NOT EXISTS `{src}`")));
    assert!(text.contains(&format!("USE `{src}`;")));
    assert!(text.contains("utf8mb4"), "the database's character set");
    assert!(
        text.find("USE `").unwrap() < text.find("CREATE TABLE").unwrap(),
        "the header comes before the tables"
    );

    // Ignoring the header: the tables land where the user chose.
    let report = mysql_dump::restore(ctx.pool(), dst, &path).await.unwrap();
    assert_eq!(report.skipped, 2);
    assert_eq!(ctx.tables(dst).await, ["audit", "orders", "users"]);

    // Obeying it: the source database is made again from nothing.
    ctx.drop_db(src).await;
    let obey = RestoreOptions {
        ignore_database_statements: false,
        ..RestoreOptions::default()
    };
    restore_with(ctx.pool(), dst, &path, &obey, &Job::default())
        .await
        .unwrap();
    assert_eq!(ctx.count(src, "users").await, json!(2));

    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn continue_on_errors_runs_to_the_end_and_lists_the_failures() {
    let Some(ctx) = Ctx::new().await else { return };
    let dst = "it_dopt_c_dst";
    ctx.fresh(dst).await;
    let file = ctx.file("mixed.sql");
    std::fs::write(
        &file,
        "CREATE TABLE ok1 (a INT);\n\
         INSERT INTO nope VALUES (1);\n\
         INSERT INTO ok1 VALUES (1);\n\
         CREATE TABLE ok1 (a INT);\n\
         INSERT INTO ok1 VALUES (2);\n",
    )
    .unwrap();

    // Stopping is the default, and what ran before the failure stays.
    let err = mysql_dump::restore(ctx.pool(), dst, &file)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::Query(m) if m.contains("Statement 2 failed") && m.contains("INSERT INTO nope")),
        "{err}"
    );
    assert_eq!(ctx.count(dst, "ok1").await, json!(0));
    ctx.sql(dst, "DROP TABLE ok1").await;

    let carry_on = RestoreOptions {
        continue_on_errors: true,
        ..RestoreOptions::default()
    };
    let report = restore_with(ctx.pool(), dst, &file, &carry_on, &Job::default())
        .await
        .unwrap();
    assert_eq!(
        (report.statements, report.skipped, report.failed),
        (5, 0, 2)
    );
    let numbers: Vec<u64> = report.failures.iter().map(|f| f.number).collect();
    assert_eq!(numbers, [2, 4]);
    assert!(report.failures[0].message.contains("nope"));
    assert!(
        report.failures[0]
            .message
            .contains("INSERT INTO nope VALUES (1)")
    );
    assert!(report.failures[1].message.contains("ok1"));
    assert_eq!(ctx.count(dst, "ok1").await, json!(2), "the rest ran");

    // The list is capped; the count is not.
    let many = ctx.file("many.sql");
    std::fs::write(&many, "SELECT * FROM nope;\n".repeat(150)).unwrap();
    let report = restore_with(ctx.pool(), dst, &many, &carry_on, &Job::default())
        .await
        .unwrap();
    assert_eq!((report.statements, report.failed), (150, 150));
    assert_eq!(report.failures.len(), 100);
    assert_eq!(report.failures[99].number, 100);

    // Skipped statements are numbered too, so the number is the position in the file.
    let numbered = ctx.file("numbered.sql");
    std::fs::write(&numbered, "USE `it_dopt_c_other`;\nSELECT * FROM nope;\n").unwrap();
    let err = mysql_dump::restore(ctx.pool(), dst, &numbered)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::Query(m) if m.contains("Statement 2 failed")),
        "{err}"
    );

    // A dead connection is not a refused statement: even carrying on stops there.
    let killed = ctx.file("killed.sql");
    std::fs::write(
        &killed,
        "SELECT 1;\n\
         SET @kill = CONCAT('KILL ', CONNECTION_ID());\n\
         PREPARE k FROM @kill;\n\
         EXECUTE k;\n\
         SELECT 2;\n\
         SELECT 3;\n",
    )
    .unwrap();
    let err = restore_with(ctx.pool(), dst, &killed, &carry_on, &Job::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::Query(m) if m.contains("Statement ")),
        "{err}"
    );

    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn raw_binary_bytes_in_a_dump_round_trip() {
    let Some(ctx) = Ctx::new().await else { return };
    let dst = "it_dopt_b_dst";
    ctx.fresh(dst).await;
    // What mysqldump writes for a binary column without --hex-blob: the bytes as they are.
    let file = ctx.file("raw.sql");
    std::fs::write(
        &file,
        b"CREATE TABLE bin (b VARBINARY(8));\nINSERT INTO bin VALUES (_binary'a\xFFb');\n",
    )
    .unwrap();

    let report = mysql_dump::restore(ctx.pool(), dst, &file).await.unwrap();
    assert_eq!((report.statements, report.failed), (2, 0));
    assert_eq!(
        ctx.scalar(dst, "SELECT HEX(b) FROM bin").await,
        json!("61FF62")
    );

    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn timestamps_are_dumped_in_utc_and_restore_to_the_same_instant() {
    let Some(ctx) = Ctx::new().await else { return };
    let (src, dst) = ("it_dopt_tz_src", "it_dopt_tz_dst");
    ctx.fresh(src).await;
    ctx.fresh(dst).await;
    ctx.sql(src, "CREATE TABLE ts (at TIMESTAMP NULL)").await;
    // 2023-11-14 22:13:20 UTC, whatever zone the session is in.
    ctx.sql(src, "INSERT INTO ts VALUES (FROM_UNIXTIME(1700000000))")
        .await;
    // Sessions that start at +02:00, as on a server set to that zone; dump and restore both.
    let plus_two = mysql_async::Pool::new(
        mysql_async::OptsBuilder::default()
            .ip_or_hostname(ctx.conn.host.clone())
            .tcp_port(ctx.conn.port)
            .user(ctx.conn.username.clone())
            .pass(Some(PASSWORD))
            .prefer_socket(false)
            .setup(vec!["SET SESSION time_zone = '+02:00'"]),
    );

    let path = ctx.file("tz.sql");
    mysql_dump::dump(&plus_two, src, &path).await.unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("'2023-11-14 22:13:20'"), "{text}");
    mysql_dump::restore(&plus_two, dst, &path).await.unwrap();
    assert_eq!(
        ctx.scalar(dst, "SELECT UNIX_TIMESTAMP(at) FROM ts").await,
        json!(1_700_000_000)
    );

    plus_two.disconnect().await.unwrap();
    ctx.drop_db(src).await;
    ctx.drop_db(dst).await;
}

#[tokio::test]
async fn restore_stops_when_cancelled_and_says_where() {
    let Some(ctx) = Ctx::new().await else {
        return;
    };
    let dst = "it_dopt_cancel";
    ctx.fresh(dst).await;
    let file = ctx.file("slow.sql");
    std::fs::write(
        &file,
        "CREATE TABLE t (id INT);\n\
         INSERT INTO t VALUES (1);\n\
         SELECT SLEEP(30) AS it_dopt_cancel;\n\
         INSERT INTO t VALUES (2);\n",
    )
    .unwrap();
    let runs = Runs::default();
    let job = runs.start("restore");
    let started = Instant::now();
    let stop = async {
        // Once the restore sleeps in statement 3, so the cancel finds it running.
        let running = "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
                       WHERE INFO = 'SELECT SLEEP(30) AS it_dopt_cancel'";
        while ctx.scalar("mysql", running).await == json!(0) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(exec::cancel(&runs, "restore").await.unwrap());
    };
    let options = RestoreOptions::default();
    let (restored, ()) = tokio::join!(restore_with(ctx.pool(), dst, &file, &options, &job), stop);
    let err = restored.unwrap_err();
    // `KILL QUERY` ends the sleep (it returns 1 rather than failing); the next statement sees the cancel.
    assert!(
        matches!(&err, AppError::Query(m) if m.starts_with("Cancelled at statement 4 ")),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(ctx.count(dst, "t").await, json!(1));

    ctx.drop_db(dst).await;
}
