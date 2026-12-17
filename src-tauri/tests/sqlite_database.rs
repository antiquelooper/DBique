//! SQLite database tools on temporary files: database info, integrity check, vacuum, optimize
//! and backup (with a cancelled and a failed one), on read-write and read-only connections.

use std::path::{Path, PathBuf};

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::tools::database::{
    backup, database_info, integrity_check, optimize, vacuum,
};
use dbique_lib::store::{Connection, Kind};

fn conn(file: &Path, read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-sqlite-database".into(),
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
        ssh: None,
    }
}

/// A database file in `dir` made by `sql`, and a connection to it.
fn database(dir: &Path, sql: &str, read_only: bool) -> (PathBuf, Db) {
    let file = dir.join("shop.db");
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    let db = Db::new(&conn(&file, read_only)).unwrap();
    (file, db)
}

const SHOP: &str = "
    PRAGMA user_version = 7;
    CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT UNIQUE, price REAL, data BLOB);
    CREATE INDEX items_price ON items (price);
    CREATE VIEW cheap AS SELECT * FROM items WHERE price < 10;
    CREATE TABLE log (at TEXT);
    CREATE TRIGGER items_log AFTER INSERT ON items BEGIN INSERT INTO log VALUES ('x'); END;
    INSERT INTO items (name, price, data) VALUES ('한글', 2.5, X'00ff'), ('it''s', NULL, NULL);
";

/// Every row of every table, in order, as text: what two files must agree on.
fn contents(file: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open(file).unwrap();
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut out = Vec::new();
    for t in tables {
        let mut stmt = c
            .prepare(&format!("SELECT * FROM \"{t}\" ORDER BY rowid"))
            .unwrap();
        let width = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let cells: Vec<String> = (0..width)
                .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                .collect();
            out.push(format!("{t}: {}", cells.join(" | ")));
        }
    }
    out.push(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
            .to_string(),
    );
    out
}

/// What the folder holds besides `keep`: a part file or a journal left behind would show here.
fn leftovers(dir: &Path, keep: &[&Path]) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| !keep.contains(&p.as_path()))
        .map(|p| p.display().to_string())
        .collect()
}

fn freelist(db_file: &Path) -> i64 {
    rusqlite::Connection::open(db_file)
        .unwrap()
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .unwrap()
}

/// A database with many free pages: rows written, then deleted.
fn with_free_pages(dir: &Path, read_only: bool) -> (PathBuf, Db) {
    database(
        dir,
        "CREATE TABLE big (x TEXT);
         WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 2000)
         INSERT INTO big SELECT printf('%.500d', n) FROM s;
         DELETE FROM big;",
        read_only,
    )
}

#[tokio::test]
async fn info_reports_the_file_its_settings_and_its_objects() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(dir.path(), SHOP, true);
    let info = database_info(&db, "main").await.unwrap();
    assert_eq!(info.path, file.display().to_string());
    assert_eq!(info.file_bytes, std::fs::metadata(&file).unwrap().len());
    assert_eq!(
        info.file_bytes,
        u64::try_from(info.page_size * info.page_count).unwrap()
    );
    assert_eq!(info.sqlite_version, rusqlite::version());
    assert_eq!(info.freelist_count, 0);
    assert_eq!(info.journal_mode, "delete");
    assert_eq!(info.encoding, "UTF-8");
    assert_eq!(info.user_version, 7);
    assert_eq!(info.auto_vacuum, "none");
    // The UNIQUE column's automatic index is SQLite's own, like `sqlite_sequence`.
    assert_eq!(
        (info.tables, info.views, info.indexes, info.triggers),
        (2, 1, 1, 1)
    );
}

#[tokio::test]
async fn integrity_check_says_ok_and_reads_only() {
    let dir = tempfile::tempdir().unwrap();
    let (_, db) = database(dir.path(), SHOP, true);
    assert_eq!(
        integrity_check(&db, "main", &Job::default()).await.unwrap(),
        ["ok"]
    );
}

#[tokio::test]
async fn vacuum_gives_back_the_free_pages_and_a_cancelled_one_does_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = with_free_pages(dir.path(), false);
    let before = database_info(&db, "main").await.unwrap();
    assert!(before.freelist_count > 100, "{}", before.freelist_count);

    let cancelled = Job::default();
    cancelled.stop();
    let err = vacuum(&db, "main", &cancelled).await.unwrap_err();
    assert_eq!(err.to_string(), "Cancelled");
    assert_eq!(freelist(&file), before.freelist_count);

    vacuum(&db, "main", &Job::default()).await.unwrap();
    let after = database_info(&db, "main").await.unwrap();
    assert_eq!(after.freelist_count, 0);
    assert!(after.file_bytes < before.file_bytes);
}

#[tokio::test]
async fn optimize_analyzes_the_tables_that_need_it() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(
        dir.path(),
        "CREATE TABLE t (a INTEGER, b TEXT);
         CREATE INDEX t_a ON t (a);
         WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 1000)
         INSERT INTO t SELECT n % 10, 'x' FROM s;",
        false,
    );
    optimize(&db, "main", &Job::default()).await.unwrap();
    let analyzed: i64 = rusqlite::Connection::open(&file)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_stat1 WHERE tbl = 't'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(analyzed > 0);
}

#[tokio::test]
async fn a_read_only_connection_refuses_vacuum_and_optimize() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = with_free_pages(dir.path(), true);
    let free = freelist(&file);
    assert!(vacuum(&db, "main", &Job::default()).await.is_err());
    assert_eq!(freelist(&file), free);
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch("CREATE INDEX big_x ON big (x); INSERT INTO big VALUES ('a'), ('b');")
        .unwrap();
    assert!(optimize(&db, "main", &Job::default()).await.is_err());
}

#[tokio::test]
async fn backup_copies_the_contents_and_replaces_a_file_only_when_done() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(dir.path(), SHOP, false);
    let copy = dir.path().join("copy.db");

    let report = backup(&db, "main", &copy, &Job::default()).await.unwrap();
    assert_eq!(report.path, copy.display().to_string());
    assert_eq!(report.bytes, std::fs::metadata(&copy).unwrap().len());
    assert_eq!(contents(&copy), contents(&file));
    assert_eq!(leftovers(dir.path(), &[&file, &copy]), Vec::<String>::new());

    // A second backup replaces the first copy with the database as it is now.
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch("INSERT INTO items (name) VALUES ('new')")
        .unwrap();
    assert_ne!(contents(&copy), contents(&file));
    backup(&db, "main", &copy, &Job::default()).await.unwrap();
    assert_eq!(contents(&copy), contents(&file));
    assert_eq!(leftovers(dir.path(), &[&file, &copy]), Vec::<String>::new());
}

#[tokio::test]
async fn a_cancelled_or_failed_backup_leaves_the_old_file_and_no_part_file() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(dir.path(), SHOP, false);
    let target = dir.path().join("old.db");
    std::fs::write(&target, b"the old backup").unwrap();

    let cancelled = Job::default();
    cancelled.stop();
    let err = backup(&db, "main", &target, &cancelled).await.unwrap_err();
    assert_eq!(err.to_string(), "Cancelled. The file was not written.");
    assert_eq!(std::fs::read(&target).unwrap(), b"the old backup");
    assert_eq!(
        leftovers(dir.path(), &[&file, &target]),
        Vec::<String>::new()
    );

    // Damaged pages of rows fail the copy halfway, after the part file was created.
    let broken_dir = tempfile::tempdir().unwrap();
    let (broken, broken_db) = database(
        broken_dir.path(),
        "PRAGMA page_size = 4096;
         CREATE TABLE big (x TEXT);
         WITH RECURSIVE s(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 200)
         INSERT INTO big SELECT printf('%.500d', n) FROM s;",
        false,
    );
    let mut bytes = std::fs::read(&broken).unwrap();
    // Pages 3 and 4; page 1 holds the schema and page 2 the table's root.
    bytes[2 * 4096..4 * 4096].fill(0xff);
    std::fs::write(&broken, bytes).unwrap();
    let broken_target = broken_dir.path().join("old.db");
    std::fs::write(&broken_target, b"the old backup").unwrap();
    let err = backup(&broken_db, "main", &broken_target, &Job::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("malformed"), "{err}");
    assert_eq!(std::fs::read(&broken_target).unwrap(), b"the old backup");
    assert_eq!(
        leftovers(broken_dir.path(), &[&broken, &broken_target]),
        Vec::<String>::new()
    );
    assert_ne!(
        integrity_check(&broken_db, "main", &Job::default())
            .await
            .ok(),
        Some(vec!["ok".to_string()])
    );
}

#[tokio::test]
async fn backup_works_on_a_read_only_connection_but_never_over_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(dir.path(), SHOP, true);
    let copy = dir.path().join("copy.db");
    backup(&db, "main", &copy, &Job::default()).await.unwrap();
    assert_eq!(contents(&copy), contents(&file));

    let before = std::fs::read(&file).unwrap();
    let err = backup(&db, "main", &file, &Job::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("cannot replace"), "{err}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[tokio::test]
async fn backup_refuses_a_target_with_a_leftover_wal_or_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (file, db) = database(dir.path(), SHOP, false);

    // Another program has the target open in WAL mode with rows not yet checkpointed: SQLite
    // would replay its -wal over a fresh copy.
    let target = dir.path().join("target.db");
    let other = rusqlite::Connection::open(&target).unwrap();
    other
        .execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE theirs (x); INSERT INTO theirs VALUES (1);",
        )
        .unwrap();
    let mut wal = target.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    let (before, wal_before) = (
        std::fs::read(&target).unwrap(),
        std::fs::read(&wal).unwrap(),
    );
    assert!(!wal_before.is_empty());
    let err = backup(&db, "main", &target, &Job::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not closed cleanly"), "{err}");
    assert_eq!(std::fs::read(&target).unwrap(), before);
    assert_eq!(std::fs::read(&wal).unwrap(), wal_before);
    let mut shm = target.as_os_str().to_owned();
    shm.push("-shm");
    let shm = PathBuf::from(shm);
    assert_eq!(
        leftovers(dir.path(), &[&file, &target, &wal, &shm]),
        Vec::<String>::new()
    );
    drop(other);

    // A rollback journal a crash left, beside a file that does not exist yet.
    let fresh = dir.path().join("fresh.db");
    let journal = dir.path().join("fresh.db-journal");
    std::fs::write(&journal, b"a journal").unwrap();
    let err = backup(&db, "main", &fresh, &Job::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("-journal"), "{err}");
    assert!(!fresh.exists());
    assert!(
        leftovers(dir.path(), &[])
            .iter()
            .all(|p| !p.ends_with(".dbique-part")),
        "{:?}",
        leftovers(dir.path(), &[])
    );
    assert_eq!(std::fs::read(&journal).unwrap(), b"a journal");
}
