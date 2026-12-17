//! Files a SQLite connection attaches every time it opens: read in a run and listed in the tree,
//! the table and database tools on an attached schema, a missing file, a read-only connection and
//! names that are not UTF-8. Temporary files; no server needed.

use std::path::{Path, PathBuf};

use dbique_lib::db::mysql::exec::{Job, Runs, ScriptOptions, Status};
use dbique_lib::db::mysql::tools::transfer::ExportFormat;
use dbique_lib::db::postgres::tools::table::Generate;
use dbique_lib::db::sqlite::exec::run_script;
use dbique_lib::db::sqlite::tools::database::{
    backup, database_info, integrity_check, optimize, vacuum,
};
use dbique_lib::db::sqlite::tools::table::{
    count_rows, drop_table, empty_table, generate, rename_table, table_details,
};
use dbique_lib::db::sqlite::tools::transfer::export_table;
use dbique_lib::db::sqlite::{Db, connect, list_objects, schema_names, schema_summary};
use dbique_lib::error::AppError;
use dbique_lib::store::{Attached, Connection, Kind};
use serde_json::json;

fn conn(file: &Path, attached: &[(&Path, &str)], read_only: bool) -> Connection {
    Connection {
        id: String::new(),
        name: "it-sqlite-attach".into(),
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
        attached: attached
            .iter()
            .map(|(file, schema)| Attached {
                file: file.display().to_string(),
                schema: (*schema).into(),
            })
            .collect(),
        ssh: None,
    }
}

fn make(dir: &Path, name: &str, sql: &str) -> PathBuf {
    let file = dir.join(name);
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    file
}

/// `main` with a table `t` of one row; `logs` with its own `t` of two rows, `events` and a view.
fn files(dir: &Path) -> (PathBuf, PathBuf) {
    let main = make(
        dir,
        "shop.db",
        "CREATE TABLE t (x); INSERT INTO t VALUES (1);",
    );
    let logs = make(
        dir,
        "logs.db",
        "CREATE TABLE t (x); INSERT INTO t VALUES (2), (3);
         CREATE TABLE events (id INTEGER PRIMARY KEY, what TEXT);
         INSERT INTO events (what) VALUES ('a'), ('b'), ('c');
         CREATE VIEW recent AS SELECT * FROM events;",
    );
    (main, logs)
}

fn count(file: &Path, sql: &str) -> i64 {
    rusqlite::Connection::open(file)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

async fn opened(main: &Path, logs: &Path, read_only: bool) -> Db {
    connect(&conn(main, &[(logs, "logs")], read_only))
        .await
        .unwrap()
}

#[tokio::test]
async fn attached_tables_are_read_in_a_run_and_listed_in_the_tree() {
    let dir = tempfile::tempdir().unwrap();
    let (main, logs) = files(dir.path());
    let c = conn(&main, &[(&logs, "logs")], false);
    let db = connect(&c).await.unwrap();

    let top: Vec<_> = list_objects(&db, &[])
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.path)
        .collect();
    assert_eq!(top, [["main"], ["logs"]]);
    let tables = list_objects(&db, &["logs".into()]).await.unwrap();
    let names: Vec<_> = tables
        .iter()
        .map(|n| (n.path.clone(), n.meta.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            (vec!["logs".to_string(), "events".into()], None),
            (vec!["logs".into(), "recent".into()], Some("view")),
            (vec!["logs".into(), "t".into()], None),
        ]
    );
    assert!(list_objects(&db, &["other".into()]).await.is_err());

    let script = run_script(
        &db,
        &Runs::default(),
        &c,
        "r",
        vec![
            "SELECT count(*) FROM logs.events".into(),
            "SELECT count(*) FROM main.t".into(),
            "SELECT count(*) FROM logs.t".into(),
        ],
        ScriptOptions {
            continue_on_error: false,
            page_size: 100,
            page: 0,
        },
    )
    .await
    .unwrap();
    let counts: Vec<_> = script
        .outcomes
        .iter()
        .map(|o| {
            assert_eq!(o.status, Status::Ok, "{:?}", o.error);
            o.result.as_ref().unwrap().rows[0][0].clone()
        })
        .collect();
    assert_eq!(counts, [json!(3), json!(1), json!(2)]);

    // Completion: `logs.` lists that file's tables, and the AI sees them as `logs.table`.
    let names = schema_names(&db, "logs").await.unwrap();
    let events = names.tables.iter().find(|t| t.name == "events").unwrap();
    assert_eq!(events.columns.len(), 2);
    let summary = schema_summary(&db).await.unwrap();
    assert!(
        summary.contains("\nlogs.events(id INTEGER, what TEXT)"),
        "{summary}"
    );
    assert!(summary.starts_with("t(x)"), "{summary}");
}

#[tokio::test]
async fn table_tools_act_on_the_attached_schema() {
    let dir = tempfile::tempdir().unwrap();
    let (main, logs) = files(dir.path());
    let db = opened(&main, &logs, false).await;

    // The same name in two files: each tool reaches the one of its schema.
    assert_eq!(count_rows(&db, "main", "t").await.unwrap(), 1);
    assert_eq!(count_rows(&db, "logs", "t").await.unwrap(), 2);
    let details = table_details(&db, "logs", "events").await.unwrap();
    assert_eq!(details.columns.len(), 2);
    assert!(details.ddl.starts_with("CREATE TABLE events"));
    assert_eq!(
        table_details(&db, "logs", "recent").await.unwrap().kind,
        "view"
    );
    assert!(table_details(&db, "main", "events").await.is_err());
    assert_eq!(
        generate(&db, "logs", "t", Generate::Select).await.unwrap(),
        "SELECT\n  \"x\"\nFROM \"logs\".\"t\"\nLIMIT 100;\n"
    );
    assert_eq!(
        generate(&db, "main", "t", Generate::Select).await.unwrap(),
        "SELECT\n  \"x\"\nFROM \"t\"\nLIMIT 100;\n"
    );

    let csv = dir.path().join("t.csv");
    let report = export_table(&db, "logs", "t", ExportFormat::Csv, &csv, &Job::default())
        .await
        .unwrap();
    assert_eq!(report.rows, 2);
    assert_eq!(std::fs::read_to_string(&csv).unwrap(), "x\n2\n3\n");

    empty_table(&db, "logs", "t").await.unwrap();
    assert_eq!(count(&logs, "SELECT count(*) FROM t"), 0);
    assert_eq!(count(&main, "SELECT count(*) FROM t"), 1);
    rename_table(&db, "logs", "events", "happenings")
        .await
        .unwrap();
    drop_table(&db, "logs", "recent").await.unwrap();
    let left = |file: &Path| {
        let c = rusqlite::Connection::open(file).unwrap();
        let mut stmt = c
            .prepare("SELECT name FROM sqlite_schema WHERE type IN ('table', 'view') ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(left(&logs), ["happenings", "t"]);
    assert_eq!(left(&main), ["t"]);
}

#[tokio::test]
async fn database_tools_act_on_the_attached_file() {
    let dir = tempfile::tempdir().unwrap();
    let (main, logs) = files(dir.path());
    let db = opened(&main, &logs, false).await;

    let info = database_info(&db, "logs").await.unwrap();
    assert_eq!(info.path, logs.display().to_string());
    assert_eq!(info.file_bytes, std::fs::metadata(&logs).unwrap().len());
    assert_eq!((info.tables, info.views), (2, 1));
    assert_eq!(database_info(&db, "main").await.unwrap().tables, 1);
    assert!(database_info(&db, "nope").await.is_err());

    assert_eq!(
        integrity_check(&db, "logs", &Job::default()).await.unwrap(),
        ["ok"]
    );
    vacuum(&db, "logs", &Job::default()).await.unwrap();
    optimize(&db, "logs", &Job::default()).await.unwrap();

    // The backup is a copy of the attached file, not of `main`.
    let copy = dir.path().join("logs-backup.db");
    backup(&db, "logs", &copy, &Job::default()).await.unwrap();
    assert_eq!(count(&copy, "SELECT count(*) FROM events"), 3);
    assert_eq!(count(&copy, "SELECT count(*) FROM t"), 2);
    // Neither file of the connection can be the target.
    for target in [&main, &logs] {
        let before = std::fs::read(target).unwrap();
        let err = backup(&db, "logs", target, &Job::default())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)), "{err:?}");
        assert_eq!(std::fs::read(target).unwrap(), before);
    }
}

#[tokio::test]
async fn a_missing_attached_file_is_a_connection_error_and_is_not_created() {
    let dir = tempfile::tempdir().unwrap();
    let (main, _) = files(dir.path());
    let missing = dir.path().join("missing.db");
    for read_only in [false, true] {
        let c = conn(&main, &[(&missing, "gone")], read_only);
        let Err(AppError::Connection(message)) = connect(&c).await else {
            panic!("a missing attached file must not connect");
        };
        assert!(message.contains("missing.db"), "{message}");
        assert!(!missing.exists(), "no empty database is left behind");
    }
}

#[tokio::test]
async fn a_read_only_connection_cannot_write_to_the_attached_file() {
    let dir = tempfile::tempdir().unwrap();
    let (main, logs) = files(dir.path());
    let db = opened(&main, &logs, true).await;
    let before = std::fs::read(&logs).unwrap();
    // Past the statement check, SQLite itself refuses.
    let err = db
        .open()
        .unwrap()
        .execute("INSERT INTO logs.t VALUES (9)", [])
        .unwrap_err();
    assert!(err.to_string().contains("readonly"), "{err}");
    assert!(empty_table(&db, "logs", "t").await.is_err());
    assert!(drop_table(&db, "logs", "events").await.is_err());
    assert_eq!(std::fs::read(&logs).unwrap(), before);
    // Reading still works.
    assert_eq!(count_rows(&db, "logs", "events").await.unwrap(), 3);
}

#[tokio::test]
async fn an_attached_file_with_names_that_are_not_utf8_is_refused_without_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let (main, _) = files(dir.path());
    let bad = make(
        dir.path(),
        "bad.db",
        "CREATE TABLE t (a);
         PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET sql = 'CREATE TABLE t (' || CAST(x'ff' AS TEXT) || ')';",
    );
    let Err(AppError::Connection(message)) = connect(&conn(&main, &[(&bad, "bad")], false)).await
    else {
        panic!("a schema that is not UTF-8 must not connect");
    };
    assert!(
        message.contains("bad.db") && message.contains("UTF-8"),
        "{message}"
    );
}
