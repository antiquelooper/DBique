//! The query history store and `schema_names` (completion names).
//!
//! The history tests need no database: they work in a temporary config folder. The
//! `schema_names` test runs against the MySQL in dev/docker-compose.yml and is skipped unless
//! DBIQUE_IT=1; it works in its own `it_hist_names` database.

use dbique_lib::db::mysql::schema_names;
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::history::{self, Entry, MAX_ENTRIES};
use dbique_lib::store::{Connection, Kind, Store};

const PASSWORD: &str = "dbique";

fn it_enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(production: bool) -> Connection {
    Connection {
        id: String::new(),
        name: "it-history".into(),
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
        production,
        read_only: false,
        ssh: None,
        auth_database: None,
    }
}

fn entry(n: usize) -> Entry {
    Entry {
        at: n as i64,
        db: Some("shop".into()),
        statement: format!("SELECT {n}"),
        duration_ms: 5,
        ok: true,
        error: None,
        rows: Some(1),
        affected: None,
    }
}

/// A store in a temporary folder holding one saved connection.
fn store(production: bool) -> (tempfile::TempDir, Store, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::load(dir.path().to_path_buf()).unwrap();
    let saved = store.save_connection(conn(production)).unwrap();
    (dir, store, saved)
}

#[test]
fn records_statements_newest_first_with_every_field() {
    let (dir, _store, c) = store(false);
    let mut failed = entry(2);
    failed.ok = false;
    failed.error = Some("Unknown column 'x'\nsecond line".into());
    failed.rows = None;
    assert!(history::record(dir.path(), &c, vec![entry(1), failed]).unwrap());
    assert!(history::record(dir.path(), &c, vec![entry(3)]).unwrap());

    let list = history::list(dir.path(), &c.id).unwrap();
    let statements: Vec<_> = list.iter().map(|e| e.statement.as_str()).collect();
    assert_eq!(statements, ["SELECT 3", "SELECT 2", "SELECT 1"]);
    assert_eq!(list[1].error.as_deref(), Some("Unknown column 'x'"));
    assert!(!list[1].ok);
    assert_eq!(list[2], entry(1));
    // One JSON line per statement, in the connection's own file.
    let text = std::fs::read_to_string(dir.path().join("history").join(format!("{}.jsonl", c.id)))
        .unwrap();
    assert_eq!(text.lines().count(), 3);
}

#[test]
fn blank_statements_are_not_recorded() {
    let (dir, _store, c) = store(false);
    let mut blank = entry(1);
    blank.statement = "  \n".into();
    assert!(!history::record(dir.path(), &c, vec![blank]).unwrap());
    assert!(history::list(dir.path(), &c.id).unwrap().is_empty());
}

#[test]
fn statements_with_passwords_are_not_recorded() {
    let (dir, _store, c) = store(false);
    let mut secret = entry(1);
    secret.statement = "CREATE USER 'a'@'%' IDENTIFIED BY 'hunter2'".into();
    assert!(!history::record(dir.path(), &c, vec![secret]).unwrap());
    assert!(history::record(dir.path(), &c, vec![entry(2)]).unwrap());
    let path = dir.path().join("history").join(format!("{}.jsonl", c.id));
    assert!(!std::fs::read_to_string(path).unwrap().contains("hunter2"));
}

#[test]
fn keeps_only_the_newest_thousand() {
    let (dir, _store, c) = store(false);
    // 1100 statements over several calls, so the file reaches the trim threshold.
    for start in (0..1100).step_by(100) {
        let batch = (start..start + 100).map(entry).collect();
        history::record(dir.path(), &c, batch).unwrap();
    }
    let list = history::list(dir.path(), &c.id).unwrap();
    assert_eq!(list.len(), MAX_ENTRIES);
    assert_eq!(list[0].statement, "SELECT 1099");
    assert_eq!(list[MAX_ENTRIES - 1].statement, "SELECT 100");
    // The file itself is trimmed too, and no temporary file is left behind.
    let path = dir.path().join("history").join(format!("{}.jsonl", c.id));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().lines().count(),
        MAX_ENTRIES
    );
    assert!(
        !dir.path()
            .join("history")
            .join(format!("{}.jsonl.tmp", c.id))
            .exists()
    );
}

#[test]
fn production_is_off_by_default_and_the_choice_wins() {
    let (dir, _store, prod) = store(true);
    assert!(!history::record(dir.path(), &prod, vec![entry(1)]).unwrap());
    assert!(history::list(dir.path(), &prod.id).unwrap().is_empty());

    history::set_preference(dir.path(), &prod.id, Some(true)).unwrap();
    assert!(history::record(dir.path(), &prod, vec![entry(2)]).unwrap());
    assert_eq!(history::list(dir.path(), &prod.id).unwrap().len(), 1);

    // Back to the default: Production records nothing again; the old statements stay.
    history::set_preference(dir.path(), &prod.id, None).unwrap();
    assert!(!history::record(dir.path(), &prod, vec![entry(3)]).unwrap());
    assert_eq!(history::list(dir.path(), &prod.id).unwrap().len(), 1);

    // A normal connection records by default and can be turned off.
    let (dir, _store, normal) = store(false);
    assert!(history::record(dir.path(), &normal, vec![entry(1)]).unwrap());
    history::set_preference(dir.path(), &normal.id, Some(false)).unwrap();
    assert!(!history::record(dir.path(), &normal, vec![entry(2)]).unwrap());
    assert_eq!(history::list(dir.path(), &normal.id).unwrap().len(), 1);
}

#[test]
fn clear_removes_the_statements_but_not_the_choice() {
    let (dir, _store, c) = store(false);
    history::set_preference(dir.path(), &c.id, Some(false)).unwrap();
    history::set_preference(dir.path(), &c.id, Some(true)).unwrap();
    history::record(dir.path(), &c, vec![entry(1)]).unwrap();
    history::clear(dir.path(), &c.id).unwrap();
    assert!(history::list(dir.path(), &c.id).unwrap().is_empty());
    assert_eq!(history::preference(dir.path(), &c.id).unwrap(), Some(true));
    // Clearing an empty history is fine.
    history::clear(dir.path(), &c.id).unwrap();
}

#[test]
fn deleting_the_connection_deletes_its_history_and_only_its_own() {
    let (dir, mut store, c) = store(false);
    let other = store.save_connection(conn(false)).unwrap();
    for each in [&c, &other] {
        history::set_preference(dir.path(), &each.id, Some(true)).unwrap();
        history::record(dir.path(), each, vec![entry(1)]).unwrap();
    }

    store.delete_connection(&c.id).unwrap();
    assert!(
        !dir.path()
            .join("history")
            .join(format!("{}.jsonl", c.id))
            .exists()
    );
    assert_eq!(history::preference(dir.path(), &c.id).unwrap(), None);
    assert_eq!(history::list(dir.path(), &other.id).unwrap().len(), 1);
    assert_eq!(
        history::preference(dir.path(), &other.id).unwrap(),
        Some(true)
    );
}

#[test]
fn a_line_cut_short_by_a_crash_is_skipped() {
    let (dir, _store, c) = store(false);
    history::record(dir.path(), &c, vec![entry(1)]).unwrap();
    let path = dir.path().join("history").join(format!("{}.jsonl", c.id));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{\"at\":2,\"db\":\"sh");
    std::fs::write(&path, text).unwrap();
    assert_eq!(history::list(dir.path(), &c.id).unwrap().len(), 1);
}

#[test]
fn an_id_that_is_not_a_connection_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(history::list(dir.path(), "../connections").is_err());
    assert!(history::clear(dir.path(), "a/b").is_err());
}

async fn sql_on(session: &Session, c: &Connection, sql: &str) -> QueryResult {
    session
        .execute(c, sql, Some("mysql"))
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

#[tokio::test]
async fn schema_names_lists_tables_views_and_column_types() {
    if !it_enabled() {
        return;
    }
    let c = conn(false);
    let session = Session::connect(&c, Some(PASSWORD)).await.unwrap();
    let run = |sql: &'static str| sql_on(&session, &c, sql);
    run("DROP DATABASE IF EXISTS it_hist_names").await;
    run("CREATE DATABASE it_hist_names").await;
    run("CREATE TABLE it_hist_names.users (id INT PRIMARY KEY, name VARCHAR(50) NOT NULL)").await;
    run("CREATE TABLE it_hist_names.bare (id INT)").await;
    run("CREATE VIEW it_hist_names.names AS SELECT name FROM it_hist_names.users").await;

    let names = schema_names::mysql(session.mysql().unwrap(), "it_hist_names").await;
    run("DROP DATABASE IF EXISTS it_hist_names").await;
    let names = names.unwrap();

    assert!(!names.truncated);
    let by_name = |n: &str| names.tables.iter().find(|t| t.name == n).unwrap();
    let users = by_name("users");
    assert_eq!(users.kind, "table");
    let columns: Vec<_> = users
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.column_type.as_str()))
        .collect();
    assert_eq!(columns, [("id", "int"), ("name", "varchar(50)")]);
    assert_eq!(by_name("names").kind, "view");
    assert_eq!(by_name("bare").columns.len(), 1);
    // Tables come in name order.
    let order: Vec<_> = names.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(order, ["bare", "names", "users"]);
}
