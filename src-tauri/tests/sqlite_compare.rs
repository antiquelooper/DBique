//! SQLite schema compare and sync on temporary database files: the plan lists every kind of
//! difference and leaves what destroys unchecked; applying every item makes B's schema A's while
//! B's rows stay in the columns both have, and the script text does the same; a B changed since
//! the compare, and a read-only B, are refused; a failed apply leaves B's file byte for byte as it
//! was; syncing an attached database leaves `main` untouched. No server needed.

use std::path::{Path, PathBuf};

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::tools::sync::apply::apply;
use dbique_lib::db::sqlite::tools::sync::load::{ddl, schema_model};
use dbique_lib::db::sqlite::tools::sync::{SchemaModel, SyncPlan, plan, script};
use dbique_lib::store::{Attached, Connection, Kind};
use rusqlite::types::Value as V;

fn conn(file: &Path, read_only: bool, attached: Vec<Attached>) -> Connection {
    Connection {
        id: String::new(),
        name: "it-sqlite-compare".into(),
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
        attached,
        ssh: None,
    }
}

fn db(path: &Path) -> Db {
    Db::new(&conn(path, false, Vec::new())).unwrap()
}

const A: &str = "
    CREATE TABLE parent (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL COLLATE NOCASE,
      UNIQUE (name)
    );
    CREATE TABLE child (
      id INTEGER PRIMARY KEY,
      parent_id INTEGER REFERENCES parent (id) ON DELETE CASCADE,
      qty INTEGER NOT NULL DEFAULT 1 CHECK (qty > 0),
      note TEXT,
      total INTEGER GENERATED ALWAYS AS (qty * 10) VIRTUAL
    ) STRICT;
    CREATE INDEX child_qty ON child (qty DESC) WHERE qty > 1;
    CREATE INDEX child_note ON child (lower(note));
    CREATE TABLE fresh (k TEXT PRIMARY KEY, v BLOB) WITHOUT ROWID;
    CREATE VIEW child_names AS SELECT c.id, p.name FROM child c JOIN parent p ON p.id = c.parent_id;
    CREATE TRIGGER child_ai AFTER INSERT ON child
      BEGIN UPDATE parent SET name = name WHERE id = new.parent_id; END;";

const B: &str = "
    CREATE TABLE parent (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, extra TEXT);
    CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER, qty TEXT, note TEXT, old TEXT);
    CREATE INDEX child_old ON child (old);
    CREATE TABLE legacy (x);
    CREATE VIEW child_names AS SELECT id FROM child;
    CREATE VIEW legacy_v AS SELECT x FROM legacy;
    CREATE TRIGGER legacy_ai AFTER INSERT ON legacy BEGIN SELECT 1; END;
    INSERT INTO parent (name, extra) VALUES ('a', 'e1'), ('b', 'e2'), ('c', NULL);
    DELETE FROM parent WHERE id = 3;
    INSERT INTO child VALUES (1, 1, '2', 'x', 'o1'), (2, 2, '5', 'y', 'o2');
    INSERT INTO legacy VALUES (1);";

fn create(path: &Path, sql: &str) -> PathBuf {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    path.to_path_buf()
}

fn rows(c: &rusqlite::Connection, sql: &str) -> Vec<Vec<V>> {
    let mut stmt = c.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |row| (0..n).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// A database's `sqlite_schema` as SQLite reads it: names and keywords in lowercase, without
/// quotes or spaces. SQLite's own counters are data.
fn schema_of(c: &rusqlite::Connection, schema: &str) -> Vec<(String, String, String, String)> {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '"')
            .collect::<String>()
    };
    let mut stmt = c
        .prepare(&format!(
            "SELECT type, name, tbl_name, coalesce(sql, '') FROM \"{schema}\".sqlite_schema \
             WHERE name <> 'sqlite_sequence' ORDER BY type, lower(name)"
        ))
        .unwrap();
    stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?.to_lowercase(),
            row.get::<_, String>(2)?.to_lowercase(),
            norm(&row.get::<_, String>(3)?),
        ))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

fn file_schema(path: &Path) -> Vec<(String, String, String, String)> {
    schema_of(&rusqlite::Connection::open(path).unwrap(), "main")
}

fn every(p: &SyncPlan) -> Vec<String> {
    p.items.iter().map(|i| i.id.clone()).collect()
}

fn labels(p: &SyncPlan, destructive: bool) -> Vec<String> {
    p.items
        .iter()
        .filter(|i| i.destructive == destructive)
        .map(|i| i.label.clone())
        .collect()
}

async fn models(a: &Db, b: &Db, schema: &str) -> (SchemaModel, SchemaModel) {
    (
        schema_model(a, "main").await.unwrap(),
        schema_model(b, schema).await.unwrap(),
    )
}

#[tokio::test]
async fn compare_lists_each_kind_of_difference_and_leaves_what_destroys_unchecked() {
    let dir = tempfile::tempdir().unwrap();
    let a = db(&create(&dir.path().join("a.db"), A));
    let b = db(&create(&dir.path().join("b.db"), B));
    let (ma, mb) = models(&a, &b, "main").await;
    let p = plan(&ma, &mb).unwrap();
    assert_eq!(
        labels(&p, false),
        [
            "ADD COLUMN total INTEGER GENERATED ALWAYS AS (qty * 10) VIRTUAL",
            "ALTER COLUMN parent_id INTEGER REFERENCES parent (id) ON DELETE CASCADE",
            "TABLE OPTIONS STRICT",
            "CREATE INDEX \"child_note\"",
            "CREATE INDEX \"child_qty\"",
            "CREATE TABLE \"fresh\"",
            "ALTER COLUMN name TEXT NOT NULL COLLATE NOCASE",
            "ADD UNIQUE (name)",
            "RECREATE VIEW \"child_names\"",
            "CREATE TRIGGER \"child_ai\"",
        ]
    );
    assert_eq!(
        labels(&p, true),
        [
            "DROP COLUMN \"old\"",
            "ALTER COLUMN qty INTEGER NOT NULL DEFAULT 1 CHECK (qty > 0)",
            "DROP INDEX \"child_old\"",
            "DROP TABLE \"legacy\"",
            "DROP COLUMN \"extra\"",
            "DROP VIEW \"legacy_v\"",
            "DROP TRIGGER \"legacy_ai\"",
        ]
    );
    // The comparison tab shows both sides column by column.
    let text = ddl(&b, "main").await.unwrap();
    assert!(
        text.ddl
            .contains("CREATE TABLE child (\n  id INTEGER PRIMARY KEY,\n  parent_id INTEGER,"),
        "{}",
        text.ddl
    );
    assert_eq!((text.shown, text.total), (6, 6));
}

#[tokio::test]
async fn applying_every_item_makes_b_like_a_and_keeps_b_rows() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = create(&dir.path().join("a.db"), A);
    let b_path = create(&dir.path().join("b.db"), B);
    let copy = dir.path().join("copy.db");
    std::fs::copy(&b_path, &copy).unwrap();
    let (a, b) = (db(&a_path), db(&b_path));
    let (ma, mb) = models(&a, &b, "main").await;
    let p = plan(&ma, &mb).unwrap();
    let sql = script(&ma, &mb, &every(&p)).unwrap();

    let report = apply(&b, &ma, &mb, &every(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:?}", report.statements);
    assert!(!report.stale);
    assert_eq!(report.done, report.statements.len());
    assert_eq!(file_schema(&b_path), file_schema(&a_path));
    let (ma, mb) = models(&a, &b, "main").await;
    assert!(plan(&ma, &mb).unwrap().items.is_empty());

    let c = rusqlite::Connection::open(&b_path).unwrap();
    let text = |s: &str| V::Text(s.into());
    assert_eq!(
        rows(&c, "SELECT id, name FROM parent ORDER BY id"),
        [
            vec![V::Integer(1), text("a")],
            vec![V::Integer(2), text("b")]
        ]
    );
    // The AUTOINCREMENT counter is B's: the rebuild carried it over.
    assert_eq!(
        rows(&c, "SELECT seq FROM sqlite_sequence WHERE name = 'parent'"),
        [vec![V::Integer(3)]]
    );
    assert_eq!(
        rows(
            &c,
            "SELECT id, parent_id, qty, note, total FROM child ORDER BY id"
        ),
        [
            vec![
                V::Integer(1),
                V::Integer(1),
                V::Integer(2),
                text("x"),
                V::Integer(20)
            ],
            vec![
                V::Integer(2),
                V::Integer(2),
                V::Integer(5),
                text("y"),
                V::Integer(50)
            ],
        ]
    );
    assert_eq!(
        rows(&c, "SELECT name FROM child_names ORDER BY id"),
        [vec![text("a")], vec![text("b")]]
    );
    assert_eq!(rows(&c, "PRAGMA integrity_check"), [vec![text("ok")]]);

    // The script the review shows does the same when run as it is.
    rusqlite::Connection::open(&copy)
        .unwrap()
        .execute_batch(&sql)
        .unwrap();
    assert_eq!(file_schema(&copy), file_schema(&a_path));
}

#[tokio::test]
async fn a_b_changed_since_the_compare_and_a_read_only_b_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = create(&dir.path().join("a.db"), A);
    let b_path = create(&dir.path().join("b.db"), B);
    let (a, b) = (db(&a_path), db(&b_path));
    let (ma, mb) = models(&a, &b, "main").await;
    let selected = every(&plan(&ma, &mb).unwrap());

    let read_only = Db::new(&conn(&b_path, true, Vec::new())).unwrap();
    let before = std::fs::read(&b_path).unwrap();
    // SQLite itself refuses the first write, and the transaction rolls back.
    let error = match apply(&read_only, &ma, &mb, &selected, &Job::default()).await {
        Ok(report) => report.error.unwrap_or_default(),
        Err(e) => e.to_string(),
    };
    assert!(error.contains("readonly"), "{error}");
    assert_eq!(std::fs::read(&b_path).unwrap(), before);

    rusqlite::Connection::open(&b_path)
        .unwrap()
        .execute_batch("ALTER TABLE legacy ADD COLUMN y TEXT")
        .unwrap();
    let before = std::fs::read(&b_path).unwrap();
    let report = apply(&b, &ma, &mb, &selected, &Job::default())
        .await
        .unwrap();
    assert!(report.stale);
    assert_eq!(report.done, 0);
    assert_eq!(std::fs::read(&b_path).unwrap(), before);
}

#[tokio::test]
async fn a_failed_apply_leaves_b_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = create(&dir.path().join("a.db"), A);
    // A NULL in a column A makes NOT NULL without a default fails the copy of the rebuild.
    let b_path = create(
        &dir.path().join("b.db"),
        &format!("{B} UPDATE child SET qty = NULL WHERE id = 2;"),
    );
    let (a, b) = (db(&a_path), db(&b_path));
    let (ma, mb) = models(&a, &b, "main").await;
    let p = plan(&ma, &mb).unwrap();
    let before = std::fs::read(&b_path).unwrap();
    let report = apply(&b, &ma, &mb, &every(&p), &Job::default())
        .await
        .unwrap();
    let error = report.error.as_deref().unwrap_or_default();
    assert!(error.contains("NOT NULL"), "{error}");
    assert!(report.done > 0, "statements ran before the one that failed");
    assert!(report.statements[report.done].starts_with("INSERT INTO"));
    assert_eq!(std::fs::read(&b_path).unwrap(), before);
}

/// A rebuilt table without an INTEGER PRIMARY KEY keeps each row's rowid; a table that becomes
/// WITHOUT ROWID has none to keep and still syncs.
#[tokio::test]
async fn a_rebuild_keeps_each_rows_rowid() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = create(
        &dir.path().join("a.db"),
        "CREATE TABLE plain (b TEXT, a TEXT);
         CREATE TABLE keyed (k TEXT PRIMARY KEY, v INT) WITHOUT ROWID;",
    );
    let b_path = create(
        &dir.path().join("b.db"),
        "CREATE TABLE plain (a TEXT, b INT);
         INSERT INTO plain (rowid, a, b) VALUES (3, 'x', 1), (10, 'y', 2), (42, 'z', 3);
         CREATE TABLE keyed (k TEXT PRIMARY KEY, v INT);
         INSERT INTO keyed (rowid, k, v) VALUES (5, 'p', 1);",
    );
    let (a, b) = (db(&a_path), db(&b_path));
    let (ma, mb) = models(&a, &b, "main").await;
    let p = plan(&ma, &mb).unwrap();
    let report = apply(&b, &ma, &mb, &every(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None);
    assert_eq!(file_schema(&b_path), file_schema(&a_path));
    let c = rusqlite::Connection::open(&b_path).unwrap();
    assert_eq!(
        rows(&c, "SELECT rowid, a, b FROM plain ORDER BY rowid"),
        [
            [V::Integer(3), V::Text("x".into()), V::Text("1".into())],
            [V::Integer(10), V::Text("y".into()), V::Text("2".into())],
            [V::Integer(42), V::Text("z".into()), V::Text("3".into())],
        ]
    );
    assert_eq!(
        rows(&c, "SELECT k, v FROM keyed"),
        [[V::Text("p".into()), V::Integer(1)]]
    );
}

#[tokio::test]
async fn syncing_an_attached_database_leaves_main_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = create(&dir.path().join("a.db"), A);
    // `main` has B's names too: an unqualified statement would land there.
    let main_path = create(&dir.path().join("main.db"), B);
    let aux_path = create(&dir.path().join("aux.db"), B);
    let with_aux = Db::new(&conn(
        &main_path,
        false,
        vec![Attached {
            file: aux_path.display().to_string(),
            schema: "aux".into(),
        }],
    ))
    .unwrap();
    let a = db(&a_path);
    let (ma, mb) = models(&a, &with_aux, "aux").await;
    let p = plan(&ma, &mb).unwrap();
    let main_before = std::fs::read(&main_path).unwrap();

    let report = apply(&with_aux, &ma, &mb, &every(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:?}", report.statements);
    assert_eq!(std::fs::read(&main_path).unwrap(), main_before);
    assert_eq!(file_schema(&aux_path), file_schema(&a_path));
    assert_eq!(
        rows(
            &rusqlite::Connection::open(&aux_path).unwrap(),
            "SELECT id, qty FROM child ORDER BY id"
        ),
        [
            vec![V::Integer(1), V::Integer(2)],
            vec![V::Integer(2), V::Integer(5)]
        ]
    );
    // A main and an attached database of one connection compare too.
    let (main, aux) = (
        schema_model(&with_aux, "main").await.unwrap(),
        schema_model(&with_aux, "aux").await.unwrap(),
    );
    assert!(!plan(&main, &aux).unwrap().items.is_empty());
}

#[tokio::test]
async fn applying_what_is_checked_at_first_leaves_only_what_destroys() {
    let dir = tempfile::tempdir().unwrap();
    let a = db(&create(&dir.path().join("a.db"), A));
    let b_path = create(&dir.path().join("b.db"), B);
    let b = db(&b_path);
    let (ma, mb) = models(&a, &b, "main").await;
    let p = plan(&ma, &mb).unwrap();
    let checked: Vec<String> = p
        .items
        .iter()
        .filter(|i| !i.destructive)
        .map(|i| i.id.clone())
        .collect();
    let report = apply(&b, &ma, &mb, &checked, &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:?}", report.statements);
    let (ma, mb) = models(&a, &b, "main").await;
    let left = plan(&ma, &mb).unwrap();
    assert_eq!(labels(&left, false), Vec::<String>::new());
    assert_eq!(labels(&left, true), labels(&p, true));
    // What is not dropped keeps its data.
    let c = rusqlite::Connection::open(&b_path).unwrap();
    assert_eq!(
        rows(&c, "SELECT id, qty, old, total FROM child ORDER BY id"),
        [
            vec![
                V::Integer(1),
                V::Text("2".into()),
                V::Text("o1".into()),
                V::Integer(20)
            ],
            vec![
                V::Integer(2),
                V::Text("5".into()),
                V::Text("o2".into()),
                V::Integer(50)
            ],
        ]
    );
}
