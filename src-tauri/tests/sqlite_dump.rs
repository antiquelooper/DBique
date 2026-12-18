//! SQLite dump and restore on temporary files: a dump restores into an empty file with the same
//! schema, rows and AUTOINCREMENT counters; a file in the sqlite3 shell's `.dump` shape restores;
//! a failing statement, a cancel and a read-only connection leave the target as it was; the scan
//! says what a file would do without running it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dbique_lib::db::mysql::dump::DumpContent;
use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::tools::dump::restore::{restore_with, scan};
use dbique_lib::db::sqlite::tools::dump::{DumpOptions, dump, tables};
use dbique_lib::store::{Attached, Connection, Kind};

fn conn(file: &Path, read_only: bool) -> Connection {
    Connection {
        id: String::new(),
        name: "it-sqlite-dump".into(),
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
        attached: Vec::new(),
        ssh: None,
    }
}

/// A database file at `file` made by `sql`, and a connection to it.
fn database(file: &Path, sql: &str, read_only: bool) -> Db {
    rusqlite::Connection::open(file)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    Db::new(&conn(file, read_only)).unwrap()
}

/// An empty database file in `dir`, the way **New…** leaves one.
fn empty(dir: &Path, name: &str) -> (PathBuf, Db) {
    let file = dir.join(name);
    std::fs::File::create(&file).unwrap();
    let db = Db::new(&conn(&file, false)).unwrap();
    (file, db)
}

fn options(content: DumpContent, tables: Option<&[&str]>) -> DumpOptions {
    DumpOptions {
        content,
        tables: tables.map(|t| t.iter().map(ToString::to_string).collect()),
    }
}

/// Every object of the schema as SQLite keeps it, without the pages it sits on.
fn schema(file: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open(file).unwrap();
    let mut stmt = c
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name")
        .unwrap();
    stmt.query_map([], |r| {
        Ok(format!(
            "{} {} on {}: {:?}",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?
        ))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

/// Every row of `tables` (every table when `None`, SQLite's own ones included), in table order,
/// with each value's storage class.
fn rows(file: &Path, tables: Option<&[&str]>) -> Vec<String> {
    let c = rusqlite::Connection::open(file).unwrap();
    let names: Vec<String> = match tables {
        Some(t) => t.iter().map(ToString::to_string).collect(),
        None => c
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap(),
    };
    let mut out = Vec::new();
    for t in names {
        let mut stmt = c
            .prepare(&format!("SELECT * FROM \"{}\"", t.replace('"', "\"\"")))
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

/// Tables of every kind, keys that point at a table made after them, indexes, views on views,
/// triggers (one fires on the rows below, one is on a view) and values at their edges.
const SHOP: &str = "
    CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT UNIQUE);
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        customer INTEGER NOT NULL REFERENCES customers (id) ON DELETE CASCADE,
        total REAL,
        note TEXT,
        data BLOB,
        doubled REAL GENERATED ALWAYS AS (total * 2) VIRTUAL
    );
    CREATE TABLE tags (name TEXT PRIMARY KEY, weight INT) WITHOUT ROWID;
    CREATE TABLE items (id INTEGER PRIMARY KEY, qty INTEGER NOT NULL, price REAL, label TEXT,
                        raw BLOB, anything ANY) STRICT;
    CREATE TABLE \"odd \"\"name\"\"\" ([select] TEXT, `group` INT);
    CREATE TABLE plain (a, b);
    CREATE TABLE child (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES parent (id));
    CREATE TABLE parent (id INTEGER PRIMARY KEY);
    CREATE TABLE audit (what TEXT);
    CREATE INDEX orders_big ON orders (total) WHERE total > 100;
    CREATE INDEX customers_lower ON customers (lower(name));
    CREATE VIEW big_orders AS SELECT * FROM orders WHERE total > 100;
    CREATE VIEW big_names AS SELECT c.name FROM big_orders o JOIN customers c ON c.id = o.customer;
    CREATE TRIGGER orders_audit AFTER INSERT ON orders BEGIN
        INSERT INTO audit VALUES ('order ' || new.id ||
            CASE WHEN new.total > 100 THEN ' big;' ELSE ' small' END);
    END;
    CREATE TRIGGER big_names_insert INSTEAD OF INSERT ON big_names BEGIN SELECT 1; END;
    INSERT INTO customers VALUES (1, 'Ann', 'ann@example.com'),
        (2, 'it''s; -- not a comment /*', NULL), (3, '한글
줄바꿈', '');
    INSERT INTO orders (customer, total, note, data) VALUES (1, 0.1, NULL, X''),
        (2, 1e308, 'a;b', X'00ff27'), (1, 5e-324, 'tab	and \\ backslash', NULL),
        (3, 123.456, 'END;', X'deadbeef');
    -- The counter stays at 4 while the highest key left is 3.
    DELETE FROM orders WHERE id = 4;
    INSERT INTO tags VALUES ('b', 2), ('a', 1);
    INSERT INTO items VALUES (1, 5, 2.5, 'x', X'01', 1.5),
        (2, -9223372036854775808, -1e308, NULL, NULL, 'text'), (3, 9223372036854775807, 3.0, '', X'', X'00');
    INSERT INTO \"odd \"\"name\"\"\" VALUES ('s', 1);
    INSERT INTO plain VALUES (-0.0, 0.1), (NULL, NULL), (1e-7, 1.0);
    INSERT INTO parent VALUES (1), (2);
    INSERT INTO child VALUES (1, 2), (2, 1);
";

#[tokio::test]
async fn a_dump_restores_into_an_empty_file_with_the_same_schema_rows_and_counters() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("shop.db");
    // Dumping only reads, so a read-only connection can.
    let db = database(&source, SHOP, true);
    let file = dir.path().join("shop.sql");
    let report = dump(
        &db,
        &file,
        &options(DumpContent::Both, None),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.tables, report.views, report.triggers, report.rows),
        (9, 2, 2, 23)
    );
    assert_eq!(report.path, file.display().to_string());
    assert_eq!(report.bytes, std::fs::metadata(&file).unwrap().len());
    assert_eq!(
        leftovers(dir.path(), &[&source, &file]),
        Vec::<String>::new()
    );

    // The shape of `.dump`.
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with(
            "PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n\
             CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT UNIQUE);\n\
             INSERT INTO \"customers\" VALUES(1,'Ann','ann@example.com');\n"
        ),
        "{text}"
    );
    assert!(text.ends_with("COMMIT;\n"), "{text}");
    for line in [
        "INSERT INTO \"orders\" VALUES(1,1,0.1,NULL,X'');\n",
        "INSERT INTO \"orders\" VALUES(2,2,1e308,'a;b',X'00ff27');\n",
        "INSERT INTO \"plain\"(rowid,\"a\",\"b\") VALUES(1,-0.0,0.1);\n",
        "INSERT INTO \"items\" VALUES(2,-9223372036854775808,-1e308,NULL,NULL,'text');\n",
        "INSERT INTO \"odd \"\"name\"\"\"(rowid,\"select\",\"group\") VALUES(1,'s',1);\n",
        "DELETE FROM sqlite_sequence WHERE name = 'orders';\n\
         INSERT INTO sqlite_sequence VALUES('orders',4);\n",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
    let at = |needle: &str| text.find(needle).unwrap();
    // Rows before the indexes, views and triggers; a view after the view it reads.
    assert!(at("INSERT INTO \"audit\"") < at("CREATE INDEX orders_big"));
    assert!(at("CREATE INDEX customers_lower") < at("CREATE VIEW big_orders"));
    assert!(at("CREATE VIEW big_orders") < at("CREATE VIEW big_names"));
    assert!(at("CREATE VIEW big_names") < at("CREATE TRIGGER orders_audit"));

    let (target, target_db) = empty(dir.path(), "copy.db");
    let restored = restore_with(&target_db, &file, &Job::default())
        .await
        .unwrap();
    // `BEGIN TRANSACTION` and `COMMIT` are not run: the restore is one transaction already.
    // The header, 9 tables with 23 rows, a counter, 2 indexes, 2 views, 2 triggers, `COMMIT`.
    assert_eq!(
        (restored.statements, restored.skipped, restored.failed),
        (43, 2, 0)
    );
    assert_eq!(schema(&target), schema(&source));
    // The trigger did not fire while the rows loaded, and the counter is the source's.
    assert_eq!(rows(&target, None), rows(&source, None));
    let seq: i64 = rusqlite::Connection::open(&target)
        .unwrap()
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'orders'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seq, 4);
    assert_eq!(
        rows(&target, Some(&["plain"]))[0],
        "plain: Real(-0.0) | Real(0.1)"
    );
}

#[tokio::test]
async fn selected_tables_and_structure_or_data_alone_dump_what_they_say() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("shop.db");
    let db = database(&source, SHOP, false);

    // A table brings its indexes, triggers and counter, but no views.
    let one = dir.path().join("orders.sql");
    let report = dump(
        &db,
        &one,
        &options(DumpContent::Both, Some(&["orders"])),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.tables, report.views, report.triggers, report.rows),
        (1, 0, 1, 3)
    );
    let text = std::fs::read_to_string(&one).unwrap();
    for (needle, there) in [
        ("CREATE TABLE orders", true),
        ("CREATE INDEX orders_big", true),
        ("CREATE TRIGGER orders_audit", true),
        ("INSERT INTO sqlite_sequence VALUES('orders',4)", true),
        ("CREATE TABLE customers", false),
        ("INSERT INTO \"customers\"", false),
        ("CREATE VIEW", false),
    ] {
        assert_eq!(text.contains(needle), there, "{needle} in {text}");
    }

    // Structure alone, then the rows alone of two tables, into the same file.
    let structure = dir.path().join("structure.sql");
    let report = dump(
        &db,
        &structure,
        &options(DumpContent::Structure, None),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 0);
    let text = std::fs::read_to_string(&structure).unwrap();
    assert!(!text.contains("INSERT INTO \"") && !text.contains("sqlite_sequence"));
    let data = dir.path().join("data.sql");
    dump(
        &db,
        &data,
        &options(DumpContent::Data, Some(&["tags", "customers"])),
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&data).unwrap();
    assert!(!text.contains("CREATE"), "{text}");
    let (target, target_db) = empty(dir.path(), "copy.db");
    restore_with(&target_db, &structure, &Job::default())
        .await
        .unwrap();
    assert_eq!(schema(&target), schema(&source));
    assert_eq!(rows(&target, None), Vec::<String>::new());
    restore_with(&target_db, &data, &Job::default())
        .await
        .unwrap();
    let both: &[&str] = &["tags", "customers"];
    assert_eq!(rows(&target, Some(both)), rows(&source, Some(both)));

    // A table that is gone is named, and no file is made.
    let gone = dir.path().join("gone.sql");
    let error = dump(
        &db,
        &gone,
        &options(DumpContent::Both, Some(&["orders", "nope"])),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Table nope does not exist; choose the tables again"
    );
    assert!(!gone.exists());
}

#[tokio::test]
async fn a_full_text_table_restores_without_its_shadow_tables() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("docs.db");
    let db = database(
        &source,
        "CREATE VIRTUAL TABLE docs USING fts5(title, body);
         INSERT INTO docs VALUES ('a', 'hello world'), ('b', 'other words');",
        false,
    );
    let file = dir.path().join("docs.sql");
    let report = dump(
        &db,
        &file,
        &options(DumpContent::Both, None),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.tables, report.rows), (1, 2));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("docs_"));
    // The dialog offers what the dump writes, not the tables behind the full-text one.
    assert_eq!(tables(&db).await.unwrap(), ["docs"]);
    let (target, target_db) = empty(dir.path(), "copy.db");
    restore_with(&target_db, &file, &Job::default())
        .await
        .unwrap();
    assert_eq!(schema(&target), schema(&source));
    let found: String = rusqlite::Connection::open(&target)
        .unwrap()
        .query_row("SELECT title FROM docs WHERE docs MATCH 'hello'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(found, "a");
}

/// Where no column holds the rowid, the dump writes it, as `.dump --preserve-rowids` does: rows
/// with gaps between them, a column that takes the name `rowid`, an `INTEGER PRIMARY KEY DESC`
/// (not the rowid) and a full-text table come back with the same numbers.
#[tokio::test]
async fn rows_restore_with_their_rowids() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("ids.db");
    let db = database(
        &source,
        "CREATE TABLE gaps (a TEXT);
         INSERT INTO gaps (rowid, a) VALUES (3, 'x'), (10, 'y'), (42, 'z');
         CREATE TABLE shadowed (rowid TEXT);
         INSERT INTO shadowed (_rowid_, rowid) VALUES (7, 'r'), (99, 's');
         CREATE TABLE descending (id INTEGER PRIMARY KEY DESC, a TEXT);
         INSERT INTO descending (rowid, id, a) VALUES (50, 1, 'p'), (60, 2, 'q');
         CREATE TABLE keyed (id INTEGER PRIMARY KEY, a TEXT);
         INSERT INTO keyed VALUES (5, 'k');
         CREATE VIRTUAL TABLE docs USING fts5(body);
         INSERT INTO docs (rowid, body) VALUES (8, 'hello'), (21, 'world');",
        false,
    );
    let file = dir.path().join("ids.sql");
    dump(
        &db,
        &file,
        &options(DumpContent::Both, None),
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    // A table whose INTEGER PRIMARY KEY is the rowid keeps the `.dump` shape.
    assert!(
        text.contains("INSERT INTO \"keyed\" VALUES(5,'k');\n"),
        "{text}"
    );
    let (target, target_db) = empty(dir.path(), "copy.db");
    restore_with(&target_db, &file, &Job::default())
        .await
        .unwrap();
    let ids = |file: &Path| -> Vec<String> {
        let c = rusqlite::Connection::open(file).unwrap();
        [
            "SELECT rowid || ':' || a FROM gaps",
            "SELECT _rowid_ || ':' || rowid FROM shadowed",
            "SELECT rowid || ':' || id || ':' || a FROM descending",
            "SELECT rowid || ':' || a FROM keyed",
            "SELECT rowid || ':' || body FROM docs WHERE docs MATCH 'hello OR world'",
        ]
        .iter()
        .flat_map(|sql| {
            let mut stmt = c.prepare(&format!("{sql} ORDER BY 1")).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        })
        .collect()
    };
    assert_eq!(
        ids(&target),
        [
            "10:y", "3:x", "42:z", "7:r", "99:s", "50:1:p", "60:2:q", "5:k", "21:world", "8:hello"
        ]
    );
    assert_eq!(ids(&target), ids(&source));
}

/// A file as the sqlite3 shell's `.dump` writes it: rows that break foreign keys and a table
/// loaded before the one it refers to (the shell turns the keys off first), newlines as
/// `replace(…)`, reals with 20 digits, infinity as `9.0e+999`, statistics, and the counters
/// emptied and written again.
const SHELL_DUMP: &str = r#"PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE t1(a INTEGER PRIMARY KEY, b TEXT, c REAL, d BLOB);
INSERT INTO t1 VALUES(1,'hello',0.10000000000000000555,X'0102ff');
INSERT INTO t1 VALUES(2,replace('line1\nline2','\n',char(10)),1.0000000000000000109e+308,NULL);
INSERT INTO t1 VALUES(3,'it''s',-9.0e+999,X'');
CREATE TABLE IF NOT EXISTS "order items"(id INTEGER PRIMARY KEY AUTOINCREMENT, t1 INTEGER REFERENCES t1(a), note TEXT);
INSERT INTO "order items" VALUES(1,1,'first');
INSERT INTO "order items" VALUES(5,9,'refers to a missing row');
CREATE TABLE child(id INTEGER PRIMARY KEY, parent INTEGER REFERENCES parent(id));
INSERT INTO child VALUES(1,1);
CREATE TABLE parent(id INTEGER PRIMARY KEY);
INSERT INTO parent VALUES(1);
ANALYZE sqlite_schema;
INSERT INTO sqlite_stat1 VALUES('t1','t1_b','3 1');
DELETE FROM sqlite_sequence;
INSERT INTO sqlite_sequence VALUES('order items',7);
CREATE INDEX t1_b ON t1(b);
CREATE VIEW v AS SELECT a, b FROM t1;
CREATE TRIGGER t1_ai AFTER INSERT ON t1 BEGIN
  INSERT INTO "order items"(t1, note) VALUES (new.a, 'auto; ' || CASE WHEN new.a > 1 THEN 'big' ELSE 'small' END);
END;
COMMIT;
"#;

/// `.dump` of the sqlite3 shell 3.55 for a full-text table: the table as a row of `sqlite_schema`
/// under `PRAGMA writable_schema`, then its shadow tables and their rows.
const SHELL_VIRTUAL: &str = r#"/* WARNING: Script requires that SQLITE_DBCONFIG_DEFENSIVE be disabled */
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE plain(a);
INSERT INTO plain VALUES(1);
PRAGMA writable_schema=ON;
INSERT INTO sqlite_schema(type,name,tbl_name,rootpage,sql)VALUES('table','docs','docs',0,'CREATE VIRTUAL TABLE docs USING fts5(body)');
CREATE TABLE IF NOT EXISTS 'docs_data'(id INTEGER PRIMARY KEY, block BLOB);
INSERT INTO docs_data VALUES(1,x'0203');
INSERT INTO docs_data VALUES(10,x'000000000101010001010101');
INSERT INTO docs_data VALUES(137438953473,x'00000022063068656c6c6f08020201056f746865721502020105776f726c64080203040a0a');
CREATE TABLE IF NOT EXISTS 'docs_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;
INSERT INTO docs_idx VALUES(1,x'',2);
CREATE TABLE IF NOT EXISTS 'docs_content'(id INTEGER PRIMARY KEY, c0);
INSERT INTO docs_content VALUES(8,'hello world');
INSERT INTO docs_content VALUES(21,'other');
CREATE TABLE IF NOT EXISTS 'docs_docsize'(id INTEGER PRIMARY KEY, sz BLOB);
INSERT INTO docs_docsize VALUES(8,x'02');
INSERT INTO docs_docsize VALUES(21,x'01');
CREATE TABLE IF NOT EXISTS 'docs_config'(k PRIMARY KEY, v) WITHOUT ROWID;
INSERT INTO docs_config VALUES('version',4);
PRAGMA writable_schema=OFF;
COMMIT;
"#;

#[tokio::test]
async fn a_shell_dump_with_a_full_text_table_restores() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shell.sql");
    std::fs::write(&file, SHELL_VIRTUAL).unwrap();
    let found = scan(&file).unwrap();
    assert_eq!(
        found.outside.names,
        [
            "BEGIN",
            "PRAGMA writable_schema",
            "PRAGMA writable_schema",
            "COMMIT"
        ]
    );
    assert!(
        found.created.names.contains(&"TABLE docs".to_string()),
        "{:?}",
        found.created
    );

    // Into a file that already has a full-text table of its own, which stays as it was.
    let (target, db) = empty(dir.path(), "copy.db");
    rusqlite::Connection::open(&target)
        .unwrap()
        .execute_batch(
            "CREATE VIRTUAL TABLE mine USING fts5(x); INSERT INTO mine VALUES ('kept words');",
        )
        .unwrap();
    let report = restore_with(&db, &file, &Job::default()).await.unwrap();
    assert_eq!((report.skipped, report.failed), (4, 0));
    let c = rusqlite::Connection::open(&target).unwrap();
    let hits = |sql: &str| -> Vec<String> {
        c.prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(
        hits(
            "SELECT rowid || ':' || body FROM docs WHERE docs MATCH 'hello OR other' ORDER BY rowid"
        ),
        ["8:hello world", "21:other"]
    );
    assert_eq!(
        hits("SELECT x FROM mine WHERE mine MATCH 'kept'"),
        ["kept words"]
    );
    c.execute_batch(
        "INSERT INTO docs(docs) VALUES ('integrity-check');
         INSERT INTO mine(mine) VALUES ('integrity-check');",
    )
    .unwrap();
    assert_eq!(hits("SELECT CAST(a AS TEXT) FROM plain"), ["1"]);
    assert_eq!(hits("PRAGMA integrity_check"), ["ok"],);
}

/// A file that rolls its own transaction back, or never commits it, does not want what it
/// loads: the scan says so, and a restore changes nothing.
#[tokio::test]
async fn a_file_that_rolls_back_or_never_commits_is_not_restored() {
    let dir = tempfile::tempdir().unwrap();
    for (name, sql, why) in [
        (
            "rollback.sql",
            "BEGIN;\nCREATE TABLE t(a);\nINSERT INTO t VALUES(1);\nROLLBACK; -- due to errors\n",
            "Statement 4 is the file's own ROLLBACK",
        ),
        (
            "cut.sql",
            "BEGIN TRANSACTION;\nCREATE TABLE t(a);\nINSERT INTO t VALUES(1);\n",
            "The file's BEGIN (statement 1) has no COMMIT",
        ),
    ] {
        let file = dir.path().join(name);
        std::fs::write(&file, sql).unwrap();
        let error = scan(&file).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        let (target, db) = empty(dir.path(), &format!("{name}.db"));
        let error = restore_with(&db, &file, &Job::default())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(why) && error.contains("Nothing was changed."),
            "{error}"
        );
        assert_eq!(schema(&target), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_file_in_the_sqlite3_shell_dump_shape_restores() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shell.sql");
    // With the byte order mark editors on Windows add.
    std::fs::write(&file, format!("\u{feff}{SHELL_DUMP}")).unwrap();
    let (target, db) = empty(dir.path(), "copy.db");
    let report = restore_with(&db, &file, &Job::default()).await.unwrap();
    assert_eq!((report.statements, report.skipped), (21, 2));

    let c = rusqlite::Connection::open(&target).unwrap();
    let t1: Vec<(i64, String, f64, Option<Vec<u8>>)> = c
        .prepare("SELECT a, b, c, d FROM t1 ORDER BY a")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        t1,
        [
            (1, "hello".into(), 0.1, Some(vec![1, 2, 255])),
            (2, "line1\nline2".into(), 1e308, None),
            (3, "it's".into(), f64::NEG_INFINITY, Some(Vec::new())),
        ]
    );
    let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM \"order items\""), 2);
    assert_eq!(
        count("SELECT count(*) FROM child JOIN parent ON parent.id = child.parent"),
        1
    );
    assert_eq!(
        count("SELECT seq FROM sqlite_sequence WHERE name = 'order items'"),
        7
    );
    assert_eq!(count("SELECT count(*) FROM sqlite_sequence"), 1);
    assert_eq!(count("SELECT count(*) FROM sqlite_stat1"), 1);
    assert_eq!(count("SELECT count(*) FROM v"), 3);

    // The trigger came after the rows; it works now, and counts on from the restored counter.
    c.execute_batch("INSERT INTO t1 (a, b) VALUES (10, 'x')")
        .unwrap();
    let (id, note): (i64, String) = c
        .query_row(
            "SELECT id, note FROM \"order items\" ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((id, note.as_str()), (8, "auto; big"));
}

const SMALL: &str = "
    CREATE TABLE tags (name TEXT PRIMARY KEY, weight INT);
    INSERT INTO tags VALUES ('a', 1), ('b', 2);
";

#[tokio::test]
async fn a_failing_statement_leaves_the_database_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("small.db");
    let db = database(&target, SMALL, false);
    let (schema_before, rows_before) = (schema(&target), rows(&target, None));
    let file = dir.path().join("bad.sql");
    std::fs::write(
        &file,
        "CREATE TABLE added (x);\nINSERT INTO added VALUES (1);\nDELETE FROM tags;\n\
         INSERT INTO tags VALUES ('a', 9);\nINSERT INTO tags VALUES ('a', 9);\nCREATE TABLE never (x);\n",
    )
    .unwrap();
    let error = restore_with(&db, &file, &Job::default()).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Statement 5 failed: UNIQUE constraint failed: tags.name\n\
         INSERT INTO tags VALUES ('a', 9)\nNothing was changed."
    );
    assert_eq!(schema(&target), schema_before);
    assert_eq!(rows(&target, None), rows_before);
    assert_eq!(
        leftovers(dir.path(), &[&target, &file]),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn an_attached_database_is_neither_dumped_nor_written_by_a_restore() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs.db");
    rusqlite::Connection::open(&logs)
        .unwrap()
        .execute_batch(
            "CREATE TABLE entries (id INTEGER PRIMARY KEY, line TEXT);
             INSERT INTO entries VALUES (1, 'kept');",
        )
        .unwrap();
    let target = dir.path().join("small.db");
    database(&target, SMALL, false);
    let mut with_logs = conn(&target, false);
    with_logs.attached = vec![Attached {
        file: logs.display().to_string(),
        schema: "logs".into(),
    }];
    let db = Db::new(&with_logs).unwrap();
    let logs_before = rows(&logs, None);

    assert_eq!(tables(&db).await.unwrap(), ["tags"]);
    let file = dir.path().join("small.sql");
    let report = dump(
        &db,
        &file,
        &options(DumpContent::Both, None),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.tables, report.rows), (1, 2));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("entries"));

    // `main` has no `entries`: the name must not reach the attached file's table.
    let load = dir.path().join("load.sql");
    std::fs::write(&load, "INSERT INTO entries VALUES (2, 'from the file');\n").unwrap();
    let error = restore_with(&db, &load, &Job::default()).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Statement 1 failed: no such table: entries\n\
         INSERT INTO entries VALUES (2, 'from the file')\nNothing was changed."
    );
    assert_eq!(rows(&logs, None), logs_before);
}

#[tokio::test]
async fn a_cancelled_restore_leaves_the_database_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("small.db");
    let db = database(&target, SMALL, false);
    let (schema_before, rows_before) = (schema(&target), rows(&target, None));
    let file = dir.path().join("endless.sql");
    // Writes, then a statement that runs until it is stopped.
    std::fs::write(
        &file,
        "CREATE TABLE added (x);\nDELETE FROM tags;\n\
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n;\n",
    )
    .unwrap();
    let job = Job::default();
    let task = tokio::spawn({
        let (db, file, job) = (db.clone(), file.clone(), job.clone());
        async move { restore_with(&db, &file, &job).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    // A stop in the instant before a statement starts can miss it; the next one does not.
    while !task.is_finished() {
        job.stop();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "Cancelled. Nothing was changed.");
    assert_eq!(schema(&target), schema_before);
    assert_eq!(rows(&target, None), rows_before);
    assert_eq!(
        leftovers(dir.path(), &[&target, &file]),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_read_only_connection_cannot_restore() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("small.db");
    let db = database(&target, SMALL, true);
    let (schema_before, rows_before) = (schema(&target), rows(&target, None));
    let file = dir.path().join("load.sql");
    std::fs::write(
        &file,
        "CREATE TABLE added (x);\nINSERT INTO tags VALUES ('c', 3);\n",
    )
    .unwrap();
    let error = restore_with(&db, &file, &Job::default()).await.unwrap_err();
    assert!(error.to_string().contains("readonly"), "{error}");
    assert_eq!(schema(&target), schema_before);
    assert_eq!(rows(&target, None), rows_before);
}

#[test]
fn the_scan_says_what_a_file_would_do_without_running_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mixed.sql");
    let sql = "-- A comment; with a semicolon\n\
        PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n\
        CREATE TABLE a (x);\nCREATE INDEX a_x ON a (x);\n\
        INSERT INTO a VALUES (1);\nINSERT INTO \"a\" VALUES (2);\n\
        DROP TABLE IF EXISTS old;\nDELETE FROM b;\n\
        DELETE FROM c WHERE x = 1;\nUPDATE c SET x = 2;\nPRAGMA user_version = 2;\n\
        ATTACH 'other.db' AS other;\nVACUUM;\n\
        CREATE TRIGGER t AFTER INSERT ON a BEGIN DELETE FROM b; END;\nCOMMIT;\n";
    std::fs::write(&file, sql).unwrap();
    let scan = scan(&file).unwrap();
    assert_eq!(scan.file_name, "mixed.sql");
    assert_eq!(scan.bytes, u64::try_from(sql.len()).unwrap());
    assert_eq!(scan.statements, 15);
    assert_eq!(scan.created.names, ["TABLE a", "INDEX a_x", "TRIGGER t"]);
    assert_eq!(scan.dropped.names, ["DROP TABLE old", "DELETE FROM b"]);
    // Two INSERTs into one table list it once.
    assert_eq!(
        (scan.loaded.total, scan.loaded.names.clone()),
        (1, vec!["a".to_string()])
    );
    assert_eq!(
        scan.changed.names,
        ["DELETE FROM c", "UPDATE c", "PRAGMA user_version"]
    );
    assert_eq!(
        scan.outside.names,
        ["BEGIN", "ATTACH other", "VACUUM", "COMMIT"]
    );
}
