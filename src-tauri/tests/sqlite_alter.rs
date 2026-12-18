//! SQLite table structure edits on temporary database files: the rebuild keeps rows, CHECK,
//! STRICT, AUTOINCREMENT and its counter, generated columns, indexes, triggers, views and the
//! foreign keys of other tables; direct changes; a failing change leaves the file as it was; a
//! definition changed since it was read, and a read-only connection, are refused; a created table
//! reads back as it was described; all of it on an attached database too, leaving `main` as it
//! was. No server needed.

use std::path::{Path, PathBuf};

use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::tools::alter::apply::{
    apply, create, create_preview, preview, table_def,
};
use dbique_lib::db::sqlite::tools::alter::{
    ColumnDef, ColumnDefault, IndexColumn, IndexDef, TableDef, TableOptions,
};
use dbique_lib::error::AppError;
use dbique_lib::store::{Attached, Connection, Kind};
use rusqlite::types::Value as V;

fn conn(file: &Path, read_only: bool) -> Connection {
    Connection {
        id: String::new(),
        name: "it-sqlite-alter".into(),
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

fn db(path: &Path, read_only: bool) -> Db {
    Db::new(&conn(path, read_only)).unwrap()
}

const SCHEMA: &str = "
    CREATE TABLE parent (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      name TEXT NOT NULL CHECK (length(name) > 0) COLLATE NOCASE,
      qty INTEGER DEFAULT 1,
      doubled INTEGER GENERATED ALWAYS AS (qty * 2) VIRTUAL,
      note TEXT,
      UNIQUE (name, qty)
    ) STRICT;
    CREATE INDEX parent_qty ON parent (qty DESC) WHERE qty > 0;
    CREATE TABLE child (id INTEGER PRIMARY KEY,
                        parent_id INTEGER REFERENCES parent (id) ON DELETE CASCADE);
    CREATE TABLE log (msg TEXT);
    CREATE TRIGGER parent_ai AFTER INSERT ON parent
      BEGIN INSERT INTO log VALUES ('added ' || new.name); END;
    CREATE VIEW parent_notes AS SELECT id, name, note FROM parent;
    INSERT INTO parent (name, qty, note) VALUES ('a', 1, NULL), ('b', 2, 'x'), ('c', 3, NULL);
    DELETE FROM parent WHERE id = 3;
    INSERT INTO child VALUES (1, 1), (2, 2);
    DELETE FROM log;";

/// A database file in `dir` that `SCHEMA` set up.
fn create_file(dir: &Path) -> PathBuf {
    let path = dir.join("t.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(SCHEMA)
        .unwrap();
    path
}

fn open(path: &Path) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(path).unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    c
}

fn rows<T: rusqlite::types::FromSql>(c: &rusqlite::Connection, sql: &str) -> Vec<Vec<T>> {
    let mut stmt = c.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |row| (0..n).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn one<T: rusqlite::types::FromSql>(c: &rusqlite::Connection, sql: &str) -> T {
    c.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// Everything the file holds that an edit could touch.
fn snapshot(path: &Path) -> (Vec<Vec<Option<String>>>, Vec<Vec<V>>) {
    let c = open(path);
    (
        rows(
            &c,
            "SELECT type, name, sql FROM sqlite_schema ORDER BY name",
        ),
        rows(&c, "SELECT * FROM parent ORDER BY id"),
    )
}

fn column<'a>(def: &'a mut TableDef, name: &str) -> &'a mut ColumnDef {
    def.columns.iter_mut().find(|c| c.name == name).unwrap()
}

#[tokio::test]
async fn a_rebuild_keeps_data_constraints_counter_indexes_triggers_views_and_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = create_file(dir.path());
    let db = db(&path, false);
    let current = table_def(&db, "main", "parent").await.unwrap();
    assert!(current.options.strict);
    assert_eq!(current.indexes[0].where_clause.as_deref(), Some("qty > 0"));
    assert_eq!(current.triggers.len(), 1);
    assert_eq!(
        current.columns[3]
            .generated
            .as_ref()
            .map(|g| g.expression.as_str()),
        Some("qty * 2")
    );

    // NOT NULL with a default rebuilds; the rename runs after it.
    let mut desired = current.clone();
    let note = column(&mut desired, "note");
    note.nullable = false;
    note.default = ColumnDefault::Literal(String::new());
    let qty = column(&mut desired, "qty");
    qty.renamed_from = Some("qty".into());
    qty.name = "amount".into();
    desired.indexes[0].columns[0].name = Some("amount".into());

    let review = preview(&db, "main", "parent", current.clone(), desired.clone())
        .await
        .unwrap();
    assert!(review.destructive, "NULLs get the default");
    assert!(
        review.sql.contains("replaces NULL in 1 rows"),
        "{}",
        review.sql
    );
    assert!(
        review.sql.contains("PRAGMA foreign_keys = OFF;"),
        "{}",
        review.sql
    );
    assert!(
        review.sql.contains("RENAME COLUMN \"qty\" TO \"amount\""),
        "{}",
        review.sql
    );

    apply(&db, "main", "parent", current, desired)
        .await
        .unwrap();

    let c = open(&path);
    let text = |s: &str| V::Text(s.into());
    assert_eq!(
        rows::<V>(
            &c,
            "SELECT id, name, amount, doubled, note FROM parent ORDER BY id"
        ),
        [
            vec![
                V::Integer(1),
                text("a"),
                V::Integer(1),
                V::Integer(2),
                text("")
            ],
            vec![
                V::Integer(2),
                text("b"),
                V::Integer(2),
                V::Integer(4),
                text("x")
            ],
        ]
    );
    // AUTOINCREMENT goes on from where it was, not from the largest id copied.
    assert_eq!(
        one::<i64>(&c, "SELECT seq FROM sqlite_sequence WHERE name = 'parent'"),
        3
    );
    c.execute("INSERT INTO parent (name, amount) VALUES ('d', 5)", [])
        .unwrap();
    assert_eq!(one::<i64>(&c, "SELECT max(id) FROM parent"), 4);
    // The trigger came back, and still fires.
    assert_eq!(one::<String>(&c, "SELECT msg FROM log"), "added d");
    // CHECK, COLLATE, UNIQUE and STRICT hold.
    assert!(
        c.execute("INSERT INTO parent (name) VALUES ('')", [])
            .is_err()
    );
    assert_eq!(
        one::<i64>(&c, "SELECT count(*) FROM parent WHERE name = 'A'"),
        1
    );
    assert!(
        c.execute("INSERT INTO parent (name, amount) VALUES ('A', 1)", [])
            .is_err()
    );
    assert!(
        c.execute("INSERT INTO parent (name, amount) VALUES ('e', 'many')", [])
            .is_err()
    );
    assert_eq!(
        one::<i64>(&c, "SELECT strict FROM pragma_table_list('parent')"),
        1
    );
    // The partial DESC index followed the rename.
    assert_eq!(
        one::<String>(
            &c,
            "SELECT sql FROM sqlite_schema WHERE name = 'parent_qty'"
        ),
        "CREATE INDEX parent_qty ON parent (\"amount\" DESC) WHERE \"amount\" > 0"
    );
    // The view reads the new table, and the other table's foreign key still points at it.
    assert_eq!(one::<i64>(&c, "SELECT count(*) FROM parent_notes"), 3);
    assert!(rows::<String>(&c, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        one::<String>(&c, "SELECT sql FROM sqlite_schema WHERE name = 'child'"),
        "CREATE TABLE child (id INTEGER PRIMARY KEY,\n                        \
         parent_id INTEGER REFERENCES parent (id) ON DELETE CASCADE)"
    );
    c.execute("DELETE FROM parent WHERE id = 1", []).unwrap();
    assert_eq!(one::<i64>(&c, "SELECT count(*) FROM child"), 1);
    assert_eq!(one::<String>(&c, "PRAGMA integrity_check"), "ok");
    // Nothing of the rebuild is left behind, and the edit reads back as made.
    assert_eq!(
        one::<i64>(
            &c,
            "SELECT count(*) FROM sqlite_schema WHERE name LIKE '%dbique%'"
        ),
        0
    );
    let after = table_def(&db, "main", "parent").await.unwrap();
    assert!(
        after.sql.contains("note TEXT NOT NULL DEFAULT ''"),
        "{}",
        after.sql
    );
    assert!(
        after.sql.contains("UNIQUE (name, \"amount\")"),
        "{}",
        after.sql
    );
    assert!(
        after.sql.contains("AS (\"amount\" * 2) VIRTUAL"),
        "{}",
        after.sql
    );
}

#[tokio::test]
async fn direct_changes_run_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let path = create_file(dir.path());
    let db = db(&path, false);
    let current = table_def(&db, "main", "parent").await.unwrap();
    let mut desired = current.clone();
    let name = column(&mut desired, "note");
    name.renamed_from = Some("note".into());
    name.name = "remark".into();
    desired.columns.push(ColumnDef {
        name: "score".into(),
        renamed_from: None,
        column_type: "REAL".into(),
        nullable: false,
        default: ColumnDefault::Expr("0.5".into()),
        generated: None,
    });
    desired.indexes.push(IndexDef {
        name: "parent_score".into(),
        unique: false,
        columns: vec![IndexColumn {
            name: Some("score".into()),
            desc: false,
        }],
        where_clause: None,
        sql: None,
    });
    let review = preview(&db, "main", "parent", current.clone(), desired.clone())
        .await
        .unwrap();
    assert!(!review.destructive);
    assert!(!review.sql.contains("CREATE TABLE"), "{}", review.sql);
    apply(&db, "main", "parent", current, desired)
        .await
        .unwrap();

    let c = open(&path);
    // The view followed the rename.
    assert_eq!(
        rows::<V>(&c, "SELECT id, remark FROM parent_notes ORDER BY id"),
        [
            vec![V::Integer(1), V::Null],
            vec![V::Integer(2), V::Text("x".into())]
        ]
    );
    assert_eq!(one::<f64>(&c, "SELECT sum(score) FROM parent"), 1.0);
    assert_eq!(
        one::<i64>(
            &c,
            "SELECT count(*) FROM pragma_index_list('parent') WHERE name = 'parent_score'"
        ),
        1
    );
    // Dropping a plain column is DROP COLUMN.
    let current = table_def(&db, "main", "parent").await.unwrap();
    let mut desired = current.clone();
    desired.columns.retain(|c| c.name != "score");
    desired.indexes.retain(|i| i.name != "parent_score");
    let review = preview(&db, "main", "parent", current.clone(), desired.clone())
        .await
        .unwrap();
    assert!(review.destructive);
    assert!(
        review.sql.contains("DROP COLUMN \"score\""),
        "{}",
        review.sql
    );
    apply(&db, "main", "parent", current, desired)
        .await
        .unwrap();
    assert_eq!(
        one::<i64>(
            &open(&path),
            "SELECT count(*) FROM pragma_table_info('parent') WHERE name = 'score'"
        ),
        0
    );
}

#[tokio::test]
async fn a_failing_change_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = create_file(dir.path());
    let db = db(&path, false);
    let before = std::fs::read(&path).unwrap();
    let current = table_def(&db, "main", "parent").await.unwrap();

    // NOT NULL on a column holding NULLs, with no default: the copy fails half way.
    let mut desired = current.clone();
    column(&mut desired, "note").nullable = false;
    let review = preview(&db, "main", "parent", current.clone(), desired.clone())
        .await
        .unwrap();
    assert!(review.destructive);
    assert!(review.sql.contains("1 rows hold NULL"), "{}", review.sql);
    let Err(AppError::Query(message)) =
        apply(&db, "main", "parent", current.clone(), desired).await
    else {
        panic!("the copy must fail");
    };
    assert!(message.contains("NOT NULL"), "{message}");
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // Dropping a column a view reads: the rebuild would leave the view broken.
    let mut desired = current.clone();
    desired.columns.retain(|c| c.name != "note");
    column(&mut desired, "qty").column_type = "INT".into();
    let Err(AppError::Invalid(message)) = apply(&db, "main", "parent", current, desired).await
    else {
        panic!("a broken view must refuse the change");
    };
    assert!(message.contains("parent_notes"), "{message}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// Without an INTEGER PRIMARY KEY the rowid is the only row number; a full-text index with
/// external content, among others, points at it. Gaps, and a column that takes the name `rowid`,
/// must not renumber the rows.
#[tokio::test]
async fn a_rebuild_keeps_each_rows_rowid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("r.db");
    open(&path)
        .execute_batch(
            "CREATE TABLE plain (a TEXT, b INT);
             INSERT INTO plain (rowid, a, b) VALUES (3, 'x', 1), (10, 'y', 2), (42, 'z', 3);
             CREATE TABLE shadowed (rowid TEXT, b INT);
             INSERT INTO shadowed (_rowid_, rowid, b) VALUES (7, 'r', 1), (99, 's', 2);",
        )
        .unwrap();
    let db = db(&path, false);
    for table in ["plain", "shadowed"] {
        let current = table_def(&db, "main", table).await.unwrap();
        let mut desired = current.clone();
        column(&mut desired, "b").column_type = "TEXT".into();
        assert!(
            preview(&db, "main", table, current.clone(), desired.clone())
                .await
                .unwrap()
                .sql
                .contains("CREATE TABLE \"_dbique_rebuild"),
            "{table} is rebuilt"
        );
        apply(&db, "main", table, current, desired).await.unwrap();
    }
    let c = open(&path);
    assert_eq!(
        rows::<V>(&c, "SELECT rowid, a, b FROM plain ORDER BY rowid"),
        [
            [V::Integer(3), V::Text("x".into()), V::Text("1".into())],
            [V::Integer(10), V::Text("y".into()), V::Text("2".into())],
            [V::Integer(42), V::Text("z".into()), V::Text("3".into())],
        ]
    );
    assert_eq!(
        rows::<V>(&c, "SELECT _rowid_, rowid FROM shadowed ORDER BY _rowid_"),
        [
            [V::Integer(7), V::Text("r".into())],
            [V::Integer(99), V::Text("s".into())]
        ]
    );
}

#[tokio::test]
async fn a_table_changed_since_it_was_read_and_a_read_only_connection_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = create_file(dir.path());
    let current = table_def(&db(&path, false), "main", "parent")
        .await
        .unwrap();
    let mut desired = current.clone();
    column(&mut desired, "qty").column_type = "INT".into();

    let read_only = db(&path, true);
    let snap = snapshot(&path);
    assert!(
        apply(
            &read_only,
            "main",
            "parent",
            current.clone(),
            desired.clone()
        )
        .await
        .is_err()
    );
    let fresh = TableDef {
        columns: vec![ColumnDef {
            name: "a".into(),
            renamed_from: None,
            column_type: "TEXT".into(),
            nullable: true,
            default: ColumnDefault::Absent,
            generated: None,
        }],
        primary_key: Vec::new(),
        indexes: Vec::new(),
        options: TableOptions::default(),
        sql: String::new(),
        triggers: Vec::new(),
    };
    let Err(AppError::Query(message)) = create(&read_only, "main", "fresh", fresh).await else {
        panic!("a read-only file must refuse CREATE TABLE");
    };
    assert!(message.contains("readonly"), "{message}");
    assert_eq!(snapshot(&path), snap);

    // Someone else adds a CHECK meanwhile.
    open(&path)
        .execute_batch("ALTER TABLE parent ADD COLUMN extra TEXT CHECK (extra <> '')")
        .unwrap();
    let snap = snapshot(&path);
    let db = db(&path, false);
    for result in [
        preview(&db, "main", "parent", current.clone(), desired.clone())
            .await
            .map(drop),
        apply(&db, "main", "parent", current, desired).await,
    ] {
        let Err(AppError::Invalid(message)) = result else {
            panic!("a stale definition must be refused");
        };
        assert!(message.contains("changed by someone else"), "{message}");
    }
    assert_eq!(snapshot(&path), snap);
}

#[tokio::test]
async fn a_created_table_reads_back_as_described() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.db");
    std::fs::File::create(&path).unwrap();
    let db = db(&path, false);
    let column =
        |name: &str, column_type: &str, nullable: bool, default: ColumnDefault| ColumnDef {
            name: name.into(),
            renamed_from: None,
            column_type: column_type.into(),
            nullable,
            default,
            generated: None,
        };
    let def = TableDef {
        columns: vec![
            column("id", "INTEGER", false, ColumnDefault::Absent),
            column("name", "TEXT", false, ColumnDefault::Literal("it's".into())),
            column("score", "REAL", true, ColumnDefault::Expr("0".into())),
            column(
                "at",
                "TEXT",
                true,
                ColumnDefault::Expr("CURRENT_TIMESTAMP".into()),
            ),
            // SQLite reports a parenthesized default without its parentheses.
            column(
                "odd \"one\"",
                "ANY",
                true,
                ColumnDefault::Expr("1 + 2".into()),
            ),
        ],
        primary_key: vec!["id".into()],
        indexes: vec![IndexDef {
            name: "by name".into(),
            unique: true,
            columns: vec![
                IndexColumn {
                    name: Some("name".into()),
                    desc: true,
                },
                IndexColumn {
                    name: Some("score".into()),
                    desc: false,
                },
            ],
            where_clause: None,
            sql: None,
        }],
        options: TableOptions {
            strict: true,
            without_rowid: true,
        },
        sql: String::new(),
        triggers: Vec::new(),
    };
    let sql = create_preview("main", "new table", &def).unwrap();
    assert!(
        sql.ends_with("ON \"new table\" (\"name\" DESC, \"score\");"),
        "{sql}"
    );
    create(&db, "main", "new table", def.clone()).await.unwrap();

    let read = table_def(&db, "main", "new table").await.unwrap();
    assert_eq!(read.columns, def.columns);
    assert_eq!(read.primary_key, def.primary_key);
    assert_eq!(read.options, def.options);
    let indexes: Vec<IndexDef> = read
        .indexes
        .into_iter()
        .map(|i| IndexDef { sql: None, ..i })
        .collect();
    assert_eq!(indexes, def.indexes);
    // Editing it as read changes nothing.
    let unchanged = preview(
        &db,
        "main",
        "new table",
        read_back(&db).await,
        read_back(&db).await,
    )
    .await
    .unwrap();
    assert!(unchanged.sql.is_empty());
    // A second table of the same name is SQLite's error.
    assert!(create(&db, "main", "new table", def).await.is_err());
}

async fn read_back(db: &Db) -> TableDef {
    table_def(db, "main", "new table").await.unwrap()
}

/// The same table in an attached file. `main` holds a table, index and trigger target of the same
/// names, which a statement missing its database would change.
#[tokio::test]
async fn a_table_of_an_attached_database_is_rebuilt_and_created_there() {
    let dir = tempfile::tempdir().unwrap();
    let logs = create_file(dir.path());
    let main = dir.path().join("main.db");
    rusqlite::Connection::open(&main)
        .unwrap()
        .execute_batch(
            "CREATE TABLE parent (id INTEGER PRIMARY KEY, qty INTEGER, note TEXT);
             CREATE INDEX parent_qty ON parent (qty);
             CREATE TABLE log (msg TEXT);
             INSERT INTO parent VALUES (1, 7, 'main');",
        )
        .unwrap();
    let main_bytes = std::fs::read(&main).unwrap();
    let mut connection = conn(&main, false);
    connection.attached = vec![Attached {
        file: logs.display().to_string(),
        schema: "logs".into(),
    }];
    let db = Db::new(&connection).unwrap();

    let current = table_def(&db, "logs", "parent").await.unwrap();
    assert!(current.options.strict, "the attached table, not main's");
    let mut desired = current.clone();
    column(&mut desired, "note").column_type = "ANY".into();
    let qty = column(&mut desired, "qty");
    qty.renamed_from = Some("qty".into());
    qty.name = "amount".into();
    desired.indexes[0].columns[0].name = Some("amount".into());
    let review = preview(&db, "logs", "parent", current.clone(), desired.clone())
        .await
        .unwrap();
    for part in [
        "CREATE TABLE \"logs\".\"_dbique_rebuild1\"",
        "DROP TABLE \"logs\".\"parent\";",
        "CREATE INDEX \"logs\".parent_qty ON parent",
        "CREATE TRIGGER \"logs\".parent_ai",
        "ALTER TABLE \"logs\".\"parent\" RENAME COLUMN",
        "PRAGMA \"logs\".foreign_key_check;",
    ] {
        assert!(review.sql.contains(part), "{part} in {}", review.sql);
    }
    apply(&db, "logs", "parent", current, desired)
        .await
        .unwrap();

    let c = open(&logs);
    assert_eq!(one::<String>(&c, "PRAGMA integrity_check"), "ok");
    assert!(rows::<String>(&c, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        rows::<String>(
            &c,
            "SELECT name FROM sqlite_schema WHERE tbl_name = 'parent' ORDER BY name"
        ),
        [
            vec!["parent".to_string()],
            vec!["parent_ai".into()],
            vec!["parent_qty".into()],
            vec!["sqlite_autoindex_parent_1".into()],
        ]
    );
    assert_eq!(
        one::<String>(
            &c,
            "SELECT type FROM pragma_table_info('parent') WHERE name = 'note'"
        ),
        "ANY"
    );
    assert_eq!(one::<i64>(&c, "SELECT sum(amount) FROM parent"), 3);
    assert_eq!(
        one::<i64>(&c, "SELECT seq FROM sqlite_sequence WHERE name = 'parent'"),
        3
    );
    assert_eq!(one::<i64>(&c, "SELECT count(*) FROM parent_notes"), 2);
    drop(c);

    let def = TableDef {
        columns: vec![ColumnDef {
            name: "x".into(),
            renamed_from: None,
            column_type: "TEXT".into(),
            nullable: true,
            default: ColumnDefault::Absent,
            generated: None,
        }],
        primary_key: Vec::new(),
        indexes: vec![IndexDef {
            name: "fresh_x".into(),
            unique: false,
            columns: vec![IndexColumn {
                name: Some("x".into()),
                desc: false,
            }],
            where_clause: None,
            sql: None,
        }],
        options: TableOptions::default(),
        sql: String::new(),
        triggers: Vec::new(),
    };
    let sql = create_preview("logs", "fresh", &def).unwrap();
    assert!(sql.starts_with("CREATE TABLE \"logs\".\"fresh\""), "{sql}");
    create(&db, "logs", "fresh", def).await.unwrap();
    assert_eq!(
        one::<i64>(
            &open(&logs),
            "SELECT count(*) FROM sqlite_schema WHERE tbl_name = 'fresh'"
        ),
        2
    );

    assert_eq!(
        std::fs::read(&main).unwrap(),
        main_bytes,
        "main is untouched"
    );
}
