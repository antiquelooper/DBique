//! Regression tests for fixes found in an audit of the MySQL side, against the MySQL in
//! dev/docker-compose.yml, and against a MariaDB too when DBIQUE_MARIADB=host:port is set.
//! Skipped unless DBIQUE_IT=1. Every test works in its own `it_audit_<name>` and
//! `it_audit_<name>_b` databases and drops them first and last.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dbique_lib::db::mysql::dump::restore::{RestoreOptions, RestoreScan, restore_with, scan};
use dbique_lib::db::mysql::dump::{DumpOptions, dump_with};
use dbique_lib::db::mysql::exec::{Job, Runs, ScriptOptions, cancel, count_rows, run_script};
use dbique_lib::db::mysql::tools::query_export;
use dbique_lib::db::mysql::tools::sync::{self, SchemaDefs, SyncOptions};
use dbique_lib::db::mysql::tools::transfer::{
    ExportFormat, ImportOptions, export_table, import_csv, import_pick,
};
use dbique_lib::db::mysql::tools::{drop_table, rename_table, truncate_table};
use dbique_lib::db::result_export::{ROW_CAP, ResultFormat, part_path};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use mysql_async::prelude::Queryable;
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

/// `host:port` of the MariaDB under test, if any.
fn mariadb() -> Option<(String, u16)> {
    let value = std::env::var("DBIQUE_MARIADB").ok()?;
    let (host, port) = value.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

fn connection(host: &str, port: u16) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Mysql,
        host: host.into(),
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
    }
}

struct Ctx {
    session: Session,
    conn: Connection,
    /// `it_audit_<name>` and `it_audit_<name>_b`.
    db: String,
    other: String,
}

impl Ctx {
    /// The MySQL of the dev compose file, and the MariaDB when there is one; nothing unless
    /// DBIQUE_IT=1.
    async fn servers(name: &str) -> Vec<Self> {
        let mut found = Vec::new();
        if enabled() {
            found.push(Self::on("127.0.0.1", 33306, name).await);
            if let Some((host, port)) = mariadb() {
                found.push(Self::on(&host, port, name).await);
            }
        }
        found
    }

    /// The MariaDB only.
    async fn maria(name: &str) -> Option<Self> {
        let (host, port) = mariadb().filter(|_| enabled())?;
        Some(Self::on(&host, port, name).await)
    }

    async fn on(host: &str, port: u16, name: &str) -> Self {
        let conn = connection(host, port);
        let ctx = Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
            db: format!("it_audit_{name}"),
            other: format!("it_audit_{name}_b"),
        };
        for db in [&ctx.db, &ctx.other] {
            ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
            ctx.sql("mysql", &format!("CREATE DATABASE {db}")).await;
        }
        ctx
    }

    async fn sql(&self, db: &str, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    /// One statement in this test's database.
    async fn run(&self, query: &str) -> QueryResult {
        self.sql(&self.db, query).await
    }

    async fn scalar(&self, db: &str, query: &str) -> Value {
        self.sql(db, query).await.rows[0][0].clone()
    }

    fn pool(&self) -> &mysql_async::Pool {
        self.session.mysql().unwrap()
    }

    /// The rows of `table` in `db` as `HEX()` text per column, to compare bytes exactly.
    async fn rows(&self, db: &str, query: &str) -> Vec<Vec<Value>> {
        self.sql(db, query).await.rows
    }

    /// Statements still running on the server whose text holds `marker`, other than this check.
    async fn running(&self, marker: &str) -> Value {
        self.scalar(
            "mysql",
            &format!(
                "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
                 WHERE INFO LIKE '%{marker}%' AND ID <> CONNECTION_ID()"
            ),
        )
        .await
    }

    async fn done(self) {
        for db in [&self.db, &self.other] {
            self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
        }
        self.session.close().await;
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

// --- Read-only connections ---

const SCRIPT: ScriptOptions = ScriptOptions {
    continue_on_error: false,
    page_size: 100,
    page: 0,
};

/// Runs `statements` as the editor does on a read-only connection to the same server, whose
/// session started READ ONLY like the app's do.
async fn script_read_only(ctx: &Ctx, statements: &[&str]) -> Result<(), AppError> {
    let ro = Connection {
        read_only: true,
        ..ctx.conn.clone()
    };
    let session = Session::connect(&ro, Some(PASSWORD)).await.unwrap();
    let statements: Vec<String> = statements.iter().map(ToString::to_string).collect();
    let result = run_script(
        session.mysql().unwrap(),
        &Runs::default(),
        &ro,
        "audit",
        Some(&ctx.db),
        &statements,
        SCRIPT,
    )
    .await
    .map(|_| ());
    session.close().await;
    result
}

fn assert_refused(result: Result<(), AppError>, what: &str) {
    match result {
        Err(AppError::Invalid(message)) => {
            assert!(message.contains("read-only"), "{what}: {message}");
        }
        other => panic!("{what}: expected a read-only refusal, got {other:?}"),
    }
}

/// Rows of `t` once any statement the server may still be running has finished.
async fn rows_left(ctx: &Ctx) -> Value {
    tokio::time::sleep(Duration::from_millis(500)).await;
    ctx.scalar(&ctx.db, "SELECT COUNT(*) FROM t").await
}

/// The script path runs the statements the editor sends, so a string the classifier skips
/// must end where the server ends it. Changing the SQL mode or the client character set moves
/// that end, and the attack hid a `SET SESSION TRANSACTION READ WRITE; DELETE` in the "string".
#[tokio::test]
async fn a_read_only_script_cannot_hide_a_write_behind_a_changed_string_syntax() {
    for ctx in Ctx::servers("ro_syntax").await {
        ctx.run("CREATE TABLE t (id INT PRIMARY KEY)").await;
        ctx.run("INSERT INTO t VALUES (1), (2), (3)").await;
        let lift = "SET SESSION TRANSACTION READ WRITE; DELETE FROM t; -- '";
        let attacks = [
            // Backslash is no escape any more: `'\'` is a whole string.
            vec![
                "SET sql_mode='NO_BACKSLASH_ESCAPES'".to_string(),
                format!(r"SELECT '\'; {lift}"),
            ],
            // gbk reads the last byte of 中 and the backslash as one character, so the `'` after
            // them is a real quote.
            vec![
                "SET NAMES gbk".to_string(),
                format!(r"SELECT '中\'; {lift}"),
            ],
            // The same SETs with the variable quoted, which is no different to the server.
            vec![
                "SET SESSION `sql_mode`='NO_BACKSLASH_ESCAPES'".to_string(),
                format!(r"SELECT '\'; {lift}"),
            ],
            vec![
                "SET @@session.`character_set_client`=gbk".to_string(),
                format!(r"SELECT '中\'; {lift}"),
            ],
            // `--` before a control character is a comment to the server, so the quote after it
            // is only text there and the `;` after the line break ends the statement.
            vec![format!("SELECT 1 --\u{1} '\n; {lift}")],
        ];
        for attack in &attacks {
            let statements: Vec<&str> = attack.iter().map(String::as_str).collect();
            assert_refused(script_read_only(&ctx, &statements).await, &attack[0]);
        }
        assert_eq!(rows_left(&ctx).await, json!(3));
        // What the connection may do is still open: a harmless SET and a read run.
        script_read_only(&ctx, &["SET NAMES utf8mb4", "SELECT COUNT(*) FROM t"])
            .await
            .unwrap();
        ctx.done().await;
    }
}

/// MariaDB runs the statement after `SET STATEMENT … FOR`, which the classifier took for a
/// plain `SET`.
#[tokio::test]
async fn a_read_only_script_cannot_hide_a_write_behind_set_statement_on_mariadb() {
    let Some(ctx) = Ctx::maria("ro_stmt").await else {
        return;
    };
    ctx.run("CREATE TABLE t (id INT PRIMARY KEY)").await;
    ctx.run("INSERT INTO t VALUES (1), (2), (3)").await;
    let attack = ["SET STATEMENT max_statement_time=1 FOR DELETE FROM t"];
    assert_refused(script_read_only(&ctx, &attack).await, "SET STATEMENT");
    assert_eq!(rows_left(&ctx).await, json!(3));
    script_read_only(&ctx, &["SET STATEMENT max_statement_time=1 FOR SELECT 1"])
        .await
        .unwrap();
    ctx.done().await;
}

/// A quoted variable name is as good as a bare one to the server, so a read-only script cannot
/// change the connection's mode that way either.
#[tokio::test]
async fn a_read_only_script_cannot_lift_the_read_only_mode_with_a_quoted_variable() {
    for ctx in Ctx::servers("ro_quoted").await {
        ctx.run("CREATE TABLE t (id INT PRIMARY KEY)").await;
        ctx.run("INSERT INTO t VALUES (1), (2), (3)").await;
        let attack = ["SET SESSION `transaction_read_only` = 0", "DELETE FROM t"];
        assert_refused(script_read_only(&ctx, &attack).await, "quoted SET");
        assert_eq!(rows_left(&ctx).await, json!(3));
        ctx.done().await;
    }
}

// --- Exports and imports ---

/// A single-table SQL export is loaded with the dump's session settings, so a row whose
/// AUTO_INCREMENT column holds 0 comes back as 0 and not as a new id.
#[tokio::test]
async fn a_table_sql_export_loads_back_an_auto_increment_zero() {
    for ctx in Ctx::servers("export_zero").await {
        for db in [&ctx.db, &ctx.other] {
            ctx.sql(
                db,
                "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(8))",
            )
            .await;
        }
        ctx.run("INSERT INTO t (v) VALUES ('zero'), ('one')").await;
        // UPDATE keeps a 0 where INSERT would turn it into the next id.
        ctx.run("UPDATE t SET id = 0 WHERE v = 'zero'").await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.sql");
        export_table(
            ctx.pool(),
            &ctx.db,
            "t",
            ExportFormat::Sql,
            &path,
            &Job::default(),
        )
        .await
        .unwrap();
        let text = read(&path);
        assert!(text.contains("NO_AUTO_VALUE_ON_ZERO"), "{text}");
        assert!(text.ends_with("SET SQL_MODE=@OLD_SQL_MODE;\n"), "{text}");
        restore_with(
            ctx.pool(),
            &ctx.other,
            &path,
            &RestoreOptions::default(),
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            ctx.sql(&ctx.other, "SELECT id, v FROM t ORDER BY v")
                .await
                .rows,
            [[json!(2), json!("one")], [json!(0), json!("zero")]]
        );
        ctx.done().await;
    }
}

/// The table tools leave the server's own schemas alone, except that the summary tables of
/// performance_schema may be truncated.
#[tokio::test]
async fn the_table_tools_refuse_the_system_schemas() {
    let Some(ctx) = Ctx::servers("system_tools").await.into_iter().next() else {
        return;
    };
    let pool = ctx.pool();
    for (what, result) in [
        ("truncate", truncate_table(pool, "mysql", "user").await),
        ("drop", drop_table(pool, "sys", "sys_config").await),
        (
            "rename",
            rename_table(pool, "information_schema", "tables", "x").await,
        ),
    ] {
        assert!(
            matches!(&result, Err(AppError::Invalid(m)) if m.contains("system schema")),
            "{what}: {result:?}"
        );
    }
    let options = ImportOptions {
        delimiter: ",".into(),
        has_header: true,
        mapping: vec![Some("User".into())],
        empty_as_null: true,
    };
    let result = import_csv(pool, "mysql", "user", "token", &options, &Job::default()).await;
    assert!(
        matches!(&result, Err(AppError::Invalid(m)) if m.contains("system schema")),
        "import: {result:?}"
    );
    truncate_table(
        pool,
        "performance_schema",
        "events_waits_summary_global_by_event_name",
    )
    .await
    .unwrap();
    ctx.done().await;
}

/// A result that is wide rather than long stops at a byte budget, with whole rows.
#[tokio::test]
async fn a_result_of_wide_rows_is_cut_at_the_byte_budget() {
    for ctx in Ctx::servers("wide").await {
        big_table(&ctx).await;
        // 1 MB per row: the 64 MiB budget is crossed by the 68th, far below the row cap.
        let result = ctx
            .run("SELECT REPEAT('a', 1000000) AS s FROM big LIMIT 200")
            .await;
        assert!(result.truncated);
        assert_eq!(result.rows.len(), 68);
        assert!(
            result
                .rows
                .iter()
                .all(|row| row[0].as_str().is_some_and(|s| s.len() == 1_000_000))
        );
        ctx.done().await;
    }
}

/// A pooled connection keeps the schema of its last `USE`; with no database asked for, the
/// result export must read from the connection's own default, as every other tool does.
#[tokio::test]
async fn a_result_export_with_no_database_reads_the_connections_default() {
    for ctx in Ctx::servers("export_none").await {
        for (db, value) in [(&ctx.db, "here"), (&ctx.other, "leftover")] {
            ctx.sql(db, "CREATE TABLE t (v VARCHAR(10))").await;
            ctx.sql(db, &format!("INSERT INTO t VALUES ('{value}')"))
                .await;
        }
        let conn = Connection {
            database: Some(ctx.db.clone()),
            ..ctx.conn.clone()
        };
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        for round in 0..3 {
            // Leaves one pooled connection with `USE <other>`; the pause lets the pool take it back.
            session
                .execute(&conn, "SELECT 1", Some(&ctx.other))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            let path = dir.path().join(format!("{round}.csv"));
            query_export::export_query(
                session.mysql().unwrap(),
                None,
                "SELECT DATABASE() AS d, v FROM t",
                ResultFormat::Csv,
                &path,
                ROW_CAP,
                &Job::default(),
            )
            .await
            .unwrap();
            assert_eq!(read(&path), format!("d,v\n{},here\n", ctx.db), "{round}");
        }
        session.close().await;
        ctx.done().await;
    }
}

/// The columns the binary round trip uses, and a few values that CSV cannot carry as they are:
/// separators, quotes and line breaks, bytes that are no UTF-8, an empty value and NULL.
const BINARY_TABLE: &str = "CREATE TABLE {} (id INT PRIMARY KEY, bin BINARY(4), \
                            vb VARBINARY(32), bl BLOB)";

#[tokio::test]
async fn csv_export_then_import_gives_binary_columns_their_bytes_back() {
    for ctx in Ctx::servers("binary_csv").await {
        for table in ["src", "dst"] {
            ctx.run(&BINARY_TABLE.replace("{}", table)).await;
        }
        ctx.run(
            "INSERT INTO src VALUES \
             (1, X'00FF10AA', X'00', X'DEADBEEF'), \
             (2, X'2C220A0D', X'2C22', X'0A0D2C220A'), \
             (3, X'41424344', X'', X''), \
             (4, NULL, NULL, NULL), \
             (5, X'E4B8ADFF', X'E4B8AD', X'FFFE30')",
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("src.csv");
        export_table(
            ctx.pool(),
            &ctx.db,
            "src",
            ExportFormat::Csv,
            &path,
            &Job::default(),
        )
        .await
        .unwrap();
        let pick = import_pick(ctx.pool(), &ctx.db, "dst", path).await.unwrap();
        let options = ImportOptions {
            delimiter: ",".into(),
            has_header: true,
            mapping: ["id", "bin", "vb", "bl"]
                .map(|c| Some(c.to_string()))
                .to_vec(),
            // An unquoted empty field is the NULL the export wrote; the empty value is quoted.
            empty_as_null: true,
        };
        let imported = import_csv(
            ctx.pool(),
            &ctx.db,
            "dst",
            &pick.token,
            &options,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(imported.rows, 5);
        let hex =
            |table: &str| format!("SELECT id, HEX(bin), HEX(vb), HEX(bl) FROM {table} ORDER BY id");
        let (src, dst) = (
            ctx.rows(&ctx.db, &hex("src")).await,
            ctx.rows(&ctx.db, &hex("dst")).await,
        );
        assert_eq!(
            src[0][1],
            json!("00FF10AA"),
            "the source holds what was put in"
        );
        assert_eq!(dst, src);
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_table_export_keeps_the_digits_of_a_float() {
    for ctx in Ctx::servers("float").await {
        ctx.run("CREATE TABLE f (id INT PRIMARY KEY, f FLOAT, d DOUBLE)")
            .await;
        ctx.run("INSERT INTO f VALUES (1, 123456.79, 0.1), (2, NULL, NULL)")
            .await;
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("f.csv");
        let json_path = dir.path().join("f.json");
        for (format, path) in [(ExportFormat::Csv, &csv), (ExportFormat::Json, &json_path)] {
            export_table(ctx.pool(), &ctx.db, "f", format, path, &Job::default())
                .await
                .unwrap();
        }
        let text = read(&csv);
        let row = text.lines().nth(1).unwrap();
        assert!(!row.contains("123457"), "rounded to 6 digits: {row}");
        let float: f64 = row.split(',').nth(1).unwrap().parse().unwrap();
        assert!((float - 123_456.79).abs() < 0.005, "{row}");
        assert_eq!(row.split(',').nth(2), Some("0.1"), "{row}");

        let rows: Value = serde_json::from_str(&read(&json_path)).unwrap();
        let float = rows[0]["f"].as_f64().unwrap();
        assert!((float - 123_456.79).abs() < 0.005, "{rows}");
        assert_eq!(rows[0]["d"], json!(0.1));
        assert_eq!(rows[1]["f"], Value::Null);
        ctx.done().await;
    }
}

// --- Counting ---

#[tokio::test]
async fn a_count_over_a_join_that_repeats_column_names_gives_the_row_count() {
    for ctx in Ctx::servers("count_join").await {
        for table in ["a", "b"] {
            ctx.run(&format!("CREATE TABLE {table} (id INT, name VARCHAR(10))"))
                .await;
        }
        ctx.run("INSERT INTO a VALUES (1, 'w'), (2, 'x'), (3, 'y'), (4, 'z')")
            .await;
        ctx.run("INSERT INTO b VALUES (2, 'p'), (3, 'q'), (3, 'r'), (9, 's')")
            .await;
        // `SELECT *` has `id` and `name` twice, which a `COUNT(*)` over a derived table refuses
        // with error 1060.
        for (sql, expected) in [
            ("SELECT * FROM a JOIN b ON a.id = b.id", 3),
            ("SELECT * FROM a LEFT JOIN b ON a.id = b.id", 5),
            ("SELECT a.id FROM a JOIN b ON a.id = b.id", 3),
        ] {
            let counted = count_rows(ctx.pool(), Some(&ctx.db), sql).await;
            assert_eq!(counted.unwrap(), expected, "{sql}");
        }
        ctx.done().await;
    }
}

// --- Sync ---

async fn defs(ctx: &Ctx, db: &str, with_create: bool) -> SchemaDefs {
    sync::load::schema_defs(ctx.pool(), db, None, with_create)
        .await
        .unwrap()
}

/// Every item of the plan between A and B applied to B (`ctx.other`).
async fn apply_all(
    ctx: &Ctx,
    a: &SchemaDefs,
    b: &SchemaDefs,
) -> Result<sync::apply::SyncReport, AppError> {
    let options = SyncOptions::default();
    let ids: Vec<String> = sync::plan(a, b, &options)
        .unwrap()
        .items
        .iter()
        .map(|i| i.id.clone())
        .collect();
    sync::apply::apply(
        ctx.pool(),
        &ctx.other,
        a,
        b,
        &options,
        &ids,
        &Job::default(),
    )
    .await
}

async fn table_names(ctx: &Ctx, db: &str) -> Vec<Value> {
    ctx.rows(
        "mysql",
        &format!(
            "SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{db}' \
             ORDER BY TABLE_NAME"
        ),
    )
    .await
    .into_iter()
    .map(|r| r[0].clone())
    .collect()
}

/// The next AUTO_INCREMENT value moves with every insert: rows that land in B between the
/// comparison and the apply must not make the reviewed plan unappliable. Structure still does.
#[tokio::test]
async fn sync_apply_ignores_a_moved_auto_increment_but_not_a_changed_structure() {
    for ctx in Ctx::servers("sync").await {
        let (a, b) = (ctx.db.clone(), ctx.other.clone());
        let table = "CREATE TABLE t (id INT NOT NULL AUTO_INCREMENT, v INT NOT NULL, \
                     PRIMARY KEY (id)) ENGINE=InnoDB";
        let only_a = "CREATE TABLE only_a (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB";
        ctx.sql(&a, table).await;
        ctx.sql(&a, only_a).await;
        ctx.sql(&b, table).await;
        ctx.sql(&b, "INSERT INTO t (v) VALUES (1)").await;

        let (reviewed_a, reviewed_b) = (defs(&ctx, &a, true).await, defs(&ctx, &b, false).await);
        ctx.sql(&b, "INSERT INTO t (v) VALUES (2), (3)").await;
        let report = apply_all(&ctx, &reviewed_a, &reviewed_b).await.unwrap();
        assert_eq!(report.error, None, "{report:?}");
        assert_eq!(table_names(&ctx, &b).await, [json!("only_a"), json!("t")]);
        assert_eq!(ctx.scalar(&b, "SELECT COUNT(*) FROM t").await, json!(3));

        // Another comparison, then B's structure changes (and its counter moves too).
        ctx.sql(&b, "DROP TABLE only_a").await;
        let reviewed_b = defs(&ctx, &b, false).await;
        ctx.sql(&b, "ALTER TABLE t ADD COLUMN extra INT NULL").await;
        ctx.sql(&b, "INSERT INTO t (v) VALUES (4)").await;
        let err = apply_all(&ctx, &reviewed_a, &reviewed_b).await.unwrap_err();
        assert!(
            matches!(&err, AppError::Invalid(m) if m.contains("changed")),
            "{err:?}"
        );
        assert_eq!(table_names(&ctx, &b).await, [json!("t")], "nothing ran");
        ctx.done().await;
    }
}

// --- Restore ---

fn write_file(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// With `ignore_database_statements` a file runs in its target and nowhere else: not other
/// databases' tables, nor accounts and server settings. Statements for the target itself run,
/// qualified or not.
#[tokio::test]
async fn a_restore_ignoring_database_statements_stays_in_its_target() {
    for ctx in Ctx::servers("restore").await {
        let (target, other) = (ctx.db.clone(), ctx.other.clone());
        let user = "it_audit_restore_u";
        let setting = "max_connect_errors";
        let drop_user = format!("DROP USER IF EXISTS '{user}'@'%'");
        ctx.sql("mysql", &drop_user).await;
        ctx.sql(&other, "CREATE TABLE t (id INT)").await;
        ctx.sql(&other, "INSERT INTO t VALUES (1), (2), (3)").await;
        let original = ctx
            .scalar("mysql", &format!("SELECT @@global.{setting}"))
            .await
            .as_u64()
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let file = write_file(
            dir.path(),
            "dump.sql",
            &format!(
                "CREATE TABLE t (id INT);\n\
                 INSERT INTO t VALUES (1);\n\
                 INSERT INTO `{target}`.t VALUES (2);\n\
                 CREATE TABLE `{target}`.t2 (id INT);\n\
                 DELETE FROM {other}.t;\n\
                 INSERT INTO `{other}`.`t` VALUES (99);\n\
                 CREATE USER '{user}'@'%' IDENTIFIED BY 'x';\n\
                 GRANT SELECT ON `{other}`.* TO '{user}'@'%';\n\
                 SET GLOBAL {setting} = {};\n",
                original + 7
            ),
        );
        let report = restore_with(
            ctx.pool(),
            &target,
            &file,
            &RestoreOptions::default(),
            &Job::default(),
        )
        .await;
        // Put the server back before asserting, whatever the file did to it.
        let global = ctx
            .scalar("mysql", &format!("SELECT @@global.{setting}"))
            .await;
        let accounts = ctx
            .scalar(
                "mysql",
                &format!("SELECT COUNT(*) FROM mysql.user WHERE User = '{user}'"),
            )
            .await;
        ctx.sql("mysql", &format!("SET GLOBAL {setting} = {original}"))
            .await;
        ctx.sql("mysql", &drop_user).await;

        let report = report.unwrap();
        assert_eq!(
            (report.statements, report.skipped, report.failed),
            (9, 5, 0),
            "{report:?}"
        );
        assert_eq!(global, json!(original), "SET GLOBAL ran");
        assert_eq!(accounts, json!(0), "CREATE USER ran");
        assert_eq!(
            ctx.scalar(&other, "SELECT COUNT(*) FROM t").await,
            json!(3),
            "the other database was written"
        );
        assert_eq!(
            ctx.rows(&target, "SELECT id FROM t ORDER BY id").await,
            [[json!(1)], [json!(2)]]
        );
        assert_eq!(table_names(&ctx, &target).await, [json!("t"), json!("t2")]);
        ctx.done().await;
    }
}

/// What the dialog (`restorePreview`) lists as skipped for a scan made on the right-clicked
/// database: with Ignore on, table statements naming another database, and into a new database
/// those naming the right-clicked one too. Without Ignore nothing is skipped.
fn dialog_skipped(scan: &RestoreScan, into_new: bool, ignore: bool) -> u64 {
    if !ignore {
        return 0;
    }
    let elsewhere =
        scan.database_statements.total + scan.dropped_other.total + scan.created_other.total;
    if !into_new {
        return elsewhere;
    }
    elsewhere + scan.same_database.total + scan.dropped_same.total + scan.created_same.total
}

/// The dialog shows a scan made for the right-clicked database. What it lists as skipped must
/// be what the restore then skips and leaves alone, in this database and in a new one, with
/// Ignore on and off.
#[tokio::test]
async fn the_restore_scan_lists_exactly_what_a_restore_skips() {
    /// What is left after one restore of the file below.
    struct Case {
        into_new: bool,
        ignore: bool,
        /// Tables of the new database; only looked at when restoring into one.
        new: &'static [&'static str],
        /// Tables of the right-clicked database, and the ids of its `t`.
        db: &'static [&'static str],
        db_t: &'static [u64],
        /// Tables of the other database, and the rows left in its `gone`.
        other: &'static [&'static str],
        gone: usize,
    }
    let cases = [
        Case {
            into_new: false,
            ignore: true,
            new: &[],
            db: &["made", "scratch", "t"],
            db_t: &[2],
            other: &["gone", "old"],
            gone: 1,
        },
        Case {
            into_new: true,
            ignore: true,
            new: &["scratch", "t"],
            db: &["old", "t"],
            db_t: &[],
            other: &["gone", "old"],
            gone: 1,
        },
        Case {
            into_new: false,
            ignore: false,
            new: &[],
            db: &["made", "scratch", "t"],
            db_t: &[2],
            other: &["gone", "made"],
            gone: 0,
        },
        Case {
            into_new: true,
            ignore: false,
            new: &["scratch", "t"],
            db: &["made", "t"],
            db_t: &[2],
            other: &["gone", "made"],
            gone: 0,
        },
    ];
    let names = |names: &[&str]| names.iter().map(|n| json!(n)).collect::<Vec<_>>();
    for ctx in Ctx::servers("restore_scan").await {
        let (db, other) = (ctx.db.clone(), ctx.other.clone());
        let new = format!("{db}_new");
        let dir = tempfile::tempdir().unwrap();
        let file = write_file(
            dir.path(),
            "dump.sql",
            &format!(
                "CREATE TABLE IF NOT EXISTS t (id INT);\n\
                 INSERT INTO `{db}`.t VALUES (1);\n\
                 UPDATE `{db}`.t SET id = 2;\n\
                 DELETE FROM {other}.gone;\n\
                 DELETE FROM {other}.gone WHERE id = 99;\n\
                 DELETE FROM {other}.gone WHERE id = 98;\n\
                 DROP TABLE IF EXISTS `{db}`.old;\n\
                 DROP TABLE IF EXISTS scratch2, {other}.old;\n\
                 CREATE TABLE IF NOT EXISTS `{db}`.made (id INT);\n\
                 CREATE TABLE IF NOT EXISTS {other}.made (id INT);\n\
                 DROP TABLE IF EXISTS scratch;\n\
                 CREATE TABLE IF NOT EXISTS scratch (id INT);\n"
            ),
        );
        let scanned = scan(&file, &db).await.unwrap();
        assert_eq!(scanned.statements, 12);
        assert_eq!(
            scanned.same_database.names,
            [format!("INSERT {db}.t"), format!("UPDATE {db}.t")]
        );
        // A run on one table is listed once and counted per statement, as the restore skips it.
        assert_eq!(
            scanned.database_statements.names,
            [format!("DELETE {other}.gone")]
        );
        assert_eq!(scanned.database_statements.total, 3);
        assert_eq!(scanned.dropped.names, ["scratch"]);
        assert_eq!(scanned.dropped_same.names, [format!("{db}.old")]);
        // One entry per statement, however many tables it names.
        assert_eq!(
            scanned.dropped_other.names,
            [format!("scratch2, {other}.old")]
        );
        assert_eq!(scanned.created.names, ["t", "scratch"]);
        assert_eq!(scanned.created_same.names, [format!("{db}.made")]);
        assert_eq!(scanned.created_other.names, [format!("{other}.made")]);

        for case in &cases {
            let label = format!("into new: {}, ignore: {}", case.into_new, case.ignore);
            ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {new}"))
                .await;
            for d in [&db, &other] {
                ctx.sql(d, "DROP TABLE IF EXISTS t, old, made, gone, scratch")
                    .await;
                ctx.sql(d, "CREATE TABLE old (id INT)").await;
            }
            ctx.sql(&db, "CREATE TABLE t (id INT)").await;
            ctx.sql(&other, "CREATE TABLE gone (id INT)").await;
            ctx.sql(&other, "INSERT INTO gone VALUES (1)").await;

            let options = RestoreOptions {
                new_database: case.into_new.then(|| new.clone()),
                ignore_database_statements: case.ignore,
                continue_on_errors: false,
            };
            let report = restore_with(ctx.pool(), &db, &file, &options, &Job::default())
                .await
                .unwrap();
            assert_eq!(report.statements, 12, "{label}");
            assert_eq!(
                report.skipped,
                dialog_skipped(&scanned, case.into_new, case.ignore),
                "{label}"
            );
            if case.into_new {
                assert_eq!(table_names(&ctx, &new).await, names(case.new), "{label}");
            }
            assert_eq!(table_names(&ctx, &db).await, names(case.db), "{label}");
            assert_eq!(
                ctx.rows(&db, "SELECT id FROM t").await,
                case.db_t
                    .iter()
                    .map(|id| vec![json!(id)])
                    .collect::<Vec<_>>(),
                "{label}"
            );
            assert_eq!(
                table_names(&ctx, &other).await,
                names(case.other),
                "{label}"
            );
            assert_eq!(
                ctx.rows(&other, "SELECT id FROM gone").await.len(),
                case.gone,
                "{label}"
            );
        }
        ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {new}"))
            .await;
        ctx.done().await;
    }
}

// --- Capped reads ---

/// A table of 4096 rows, so that `big a CROSS JOIN big b` has 16.7 million: far more than a
/// capped read takes, and long enough for a statement left running to be seen.
async fn big_table(ctx: &Ctx) {
    ctx.run("CREATE TABLE big (id INT)").await;
    ctx.run("INSERT INTO big VALUES (1)").await;
    for _ in 0..12 {
        ctx.run("INSERT INTO big SELECT id FROM big").await;
    }
    assert_eq!(
        ctx.scalar(&ctx.db, "SELECT COUNT(*) FROM big").await,
        json!(4096)
    );
}

fn endless(marker: &str) -> String {
    format!("SELECT /* {marker} */ a.id, b.id FROM big a CROSS JOIN big b")
}

/// Reading only the first rows of a huge result must stop the statement on the server, not
/// leave it sending rows nobody wants until the pool has drained them.
#[tokio::test]
async fn a_read_that_hits_the_row_cap_leaves_no_statement_running() {
    for ctx in Ctx::servers("cap_read").await {
        big_table(&ctx).await;
        let marker = format!("{}_marker", ctx.db);
        let started = Instant::now();
        let result = ctx.run(&endless(&marker)).await;
        assert!(result.truncated);
        assert_eq!(result.rows.len(), 1000);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(ctx.running(&marker).await, json!(0), "still running");
        // The connection that was cut short is fine for the next statement.
        assert_eq!(ctx.run("SELECT 1").await.rows, [[json!(1)]]);
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_result_export_that_hits_its_cap_leaves_no_statement_running() {
    for ctx in Ctx::servers("cap_export").await {
        big_table(&ctx).await;
        let marker = format!("{}_marker", ctx.db);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rows.csv");
        let started = Instant::now();
        let report = query_export::export_query(
            ctx.pool(),
            Some(&ctx.db),
            &endless(&marker),
            ResultFormat::Csv,
            &path,
            50,
            &Job::default(),
        )
        .await
        .unwrap();
        assert!(report.capped);
        assert_eq!(report.rows, 50);
        assert_eq!(read(&path).lines().count(), 51, "header and 50 rows");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(ctx.running(&marker).await, json!(0), "still running");
        ctx.done().await;
    }
}

// --- Cancel ---

/// Waits until a statement of this test (one whose text holds `marker`) is in `state`.
async fn until(ctx: &Ctx, state: &str, marker: &str) {
    let check = format!(
        "SELECT COUNT(*) FROM information_schema.PROCESSLIST \
         WHERE STATE = '{state}' AND INFO LIKE '%{marker}%' AND ID <> CONNECTION_ID()"
    );
    let started = Instant::now();
    while ctx.scalar("mysql", &check).await == json!(0) {
        assert!(started.elapsed() < Duration::from_secs(20), "never {state}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `path` still holds what it held before the cancelled job, and no part file is left.
fn untouched(path: &Path) {
    assert_eq!(read(path), "earlier");
    assert!(!part_path(path).exists());
}

const WAITING_FOR_LOCK: &str = "Waiting for table metadata lock";

#[tokio::test]
async fn a_dump_cancelled_while_it_reads_keeps_the_earlier_file() {
    for ctx in Ctx::servers("cancel_dump").await {
        ctx.run("CREATE TABLE a_first (id INT)").await;
        ctx.run("INSERT INTO a_first VALUES (1)").await;
        ctx.run("CREATE TABLE z_held (id INT)").await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        std::fs::write(&path, "earlier").unwrap();
        // Another session's write lock makes the dump wait on the second table, file already open.
        let mut holder = ctx.pool().get_conn().await.unwrap();
        holder
            .query_drop(format!("LOCK TABLES {}.z_held WRITE", ctx.db))
            .await
            .unwrap();
        let runs = Runs::default();
        let job = runs.start("dump");
        let stop = async {
            until(&ctx, WAITING_FOR_LOCK, "z_held").await;
            assert!(cancel(&runs, "dump").await.unwrap());
        };
        let options = DumpOptions::default();
        let (dumped, ()) =
            tokio::join!(dump_with(ctx.pool(), &ctx.db, &path, &options, &job), stop);
        holder.query_drop("UNLOCK TABLES").await.unwrap();
        drop(holder);
        let err = dumped.unwrap_err();
        assert!(
            matches!(&err, AppError::Query(m) if m == "Cancelled. The file was not written."),
            "{err}"
        );
        untouched(&path);
        ctx.done().await;
    }
}

#[tokio::test]
async fn an_import_cancelled_while_a_batch_runs_inserts_nothing() {
    for ctx in Ctx::servers("cancel_import").await {
        ctx.run("CREATE TABLE slow_in (id INT)").await;
        // The first row sleeps, so the import is still on its first batch when the cancel comes.
        ctx.run(
            "CREATE TRIGGER slow_in_wait BEFORE INSERT ON slow_in FOR EACH ROW \
             BEGIN IF NEW.id = 1 THEN SET @it_wait = SLEEP(30); END IF; END",
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("in.csv");
        // More rows than one batch: the next batch sees the cancel if the killed one still lands.
        let rows: String = (1..=1200).map(|i| format!("{i}\n")).collect();
        std::fs::write(&path, format!("id\n{rows}")).unwrap();
        let pick = import_pick(ctx.pool(), &ctx.db, "slow_in", path)
            .await
            .unwrap();
        let options = ImportOptions {
            delimiter: ",".into(),
            has_header: true,
            mapping: vec![Some("id".into())],
            empty_as_null: false,
        };
        let runs = Runs::default();
        let job = runs.start("import");
        let started = Instant::now();
        let stop = async {
            // Inside a trigger the process list shows the trigger's statement.
            until(&ctx, "User sleep", "@it_wait").await;
            assert!(cancel(&runs, "import").await.unwrap());
        };
        let (imported, ()) = tokio::join!(
            import_csv(ctx.pool(), &ctx.db, "slow_in", &pick.token, &options, &job),
            stop
        );
        let err = imported.unwrap_err();
        assert!(
            matches!(&err, AppError::Query(m) if m == "Cancelled. Nothing was imported."),
            "{err}"
        );
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(
            ctx.scalar(&ctx.db, "SELECT COUNT(*) FROM slow_in").await,
            json!(0)
        );
        ctx.done().await;
    }
}

/// Cancel pressed while the save dialog was open: the export never starts.
#[tokio::test]
async fn an_export_cancelled_before_it_starts_writes_nothing() {
    for ctx in Ctx::servers("cancel_export").await {
        ctx.run("CREATE TABLE t (id INT)").await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.csv");
        std::fs::write(&path, "earlier").unwrap();
        let runs = Runs::default();
        let job = runs.start("export");
        assert!(cancel(&runs, "export").await.unwrap());
        let err = export_table(ctx.pool(), &ctx.db, "t", ExportFormat::Csv, &path, &job)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Query(m) if m == "Cancelled"),
            "{err}"
        );
        untouched(&path);
        ctx.done().await;
    }
}

#[tokio::test]
async fn a_sync_cancelled_while_a_statement_waits_stops_there() {
    for ctx in Ctx::servers("cancel_sync").await {
        let (a, b) = (ctx.db.clone(), ctx.other.clone());
        let held = "CREATE TABLE sync_held (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB";
        ctx.sql(&b, held).await;
        ctx.sql(&a, &held.replace("PRIMARY", "v INT NULL, PRIMARY"))
            .await;
        ctx.sql(
            &a,
            "CREATE TABLE sync_new (id INT NOT NULL, PRIMARY KEY (id)) ENGINE=InnoDB",
        )
        .await;
        let (da, dbb) = (defs(&ctx, &a, true).await, defs(&ctx, &b, false).await);
        // An open transaction that read the table holds its metadata lock, so the ALTER waits.
        let mut holder = ctx.pool().get_conn().await.unwrap();
        holder.query_drop("START TRANSACTION").await.unwrap();
        holder
            .query_drop(format!("SELECT * FROM {b}.sync_held"))
            .await
            .unwrap();
        let options = SyncOptions::default();
        let ids: Vec<String> = sync::plan(&da, &dbb, &options)
            .unwrap()
            .items
            .iter()
            .map(|i| i.id.clone())
            .collect();
        let runs = Runs::default();
        let job = runs.start("sync");
        let stop = async {
            until(&ctx, WAITING_FOR_LOCK, "sync_held").await;
            assert!(cancel(&runs, "sync").await.unwrap());
        };
        let (report, ()) = tokio::join!(
            sync::apply::apply(ctx.pool(), &b, &da, &dbb, &options, &ids, &job),
            stop
        );
        holder.query_drop("COMMIT").await.unwrap();
        drop(holder);
        let report = report.unwrap();
        assert_eq!(report.error.as_deref(), Some("Cancelled"), "{report:?}");
        assert_eq!(report.done, 0, "the ALTER runs first and was stopped");
        assert_eq!(table_names(&ctx, &b).await, [json!("sync_held")]);
        ctx.done().await;
    }
}
