//! SQLite table tools on temporary database files: Table info (WITHOUT ROWID, STRICT, generated
//! columns, partial and expression indexes, foreign keys, triggers, DDL), generated SQL with odd
//! names, count, empty, drop, rename and read-only connections. No server needed.

use std::path::{Path, PathBuf};

use dbique_lib::db::postgres::tools::table::Generate;
use dbique_lib::db::sqlite::Db;
use dbique_lib::db::sqlite::tools::table::{
    count_rows, drop_table, empty_table, generate, rename_table, table_details,
};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};

fn conn(file: &Path, read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-sqlite-table".into(),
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

/// A database file in `dir` that `sql` set up.
fn create(dir: &Path, sql: &str) -> PathBuf {
    let path = dir.join("t.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    path
}

fn db(path: &Path, read_only: bool) -> Db {
    Db::new(&conn(path, read_only)).unwrap()
}

/// The names of the file's tables, views, indexes and triggers with what they belong to.
fn schema(path: &Path) -> Vec<(String, String)> {
    let c = rusqlite::Connection::open(path).unwrap();
    let mut stmt = c
        .prepare("SELECT name, tbl_name FROM sqlite_schema ORDER BY name")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[tokio::test]
async fn table_info_shows_keys_generated_columns_indexes_triggers_and_ddl() {
    let dir = tempfile::tempdir().unwrap();
    let path = create(
        dir.path(),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, name);
         CREATE TABLE orders (
           user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
           n INTEGER NOT NULL,
           qty INTEGER NOT NULL DEFAULT 1,
           price REAL,
           total REAL GENERATED ALWAYS AS (qty * price) VIRTUAL,
           label TEXT AS ('#' || n) STORED,
           PRIMARY KEY (n, user_id)
         ) WITHOUT ROWID;
         CREATE INDEX big_orders ON orders (price DESC) WHERE price > 100;
         CREATE INDEX by_label ON orders (lower(label), qty);
         CREATE TRIGGER orders_ai AFTER INSERT ON Orders BEGIN SELECT 1; END;
         CREATE TABLE s (a INTEGER, b TEXT) STRICT;
         CREATE VIEW v AS SELECT id, name FROM users;",
    );
    let db = db(&path, true);

    let t = table_details(&db, "main", "orders").await.unwrap();
    assert_eq!(
        (t.kind.as_str(), t.without_rowid, t.strict),
        ("table", true, false)
    );
    let columns: Vec<_> = t
        .columns
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.data_type.as_str(),
                c.not_null,
                c.default.as_deref(),
                c.primary_key,
                c.generated.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        columns,
        [
            ("user_id", "INTEGER", true, None, 2, None),
            ("n", "INTEGER", true, None, 1, None),
            ("qty", "INTEGER", true, Some("1"), 0, None),
            ("price", "REAL", false, None, 0, None),
            ("total", "REAL", false, None, 0, Some("virtual")),
            ("label", "TEXT", false, None, 0, Some("stored")),
        ]
    );
    assert!(t.columns.iter().all(|c| !c.hidden));

    let indexes: Vec<_> = t
        .indexes
        .iter()
        .map(|i| {
            let columns: Vec<_> = i
                .columns
                .iter()
                .map(|c| (c.name.as_deref(), c.desc))
                .collect();
            (i.origin.as_str(), i.unique, i.partial, columns)
        })
        .collect();
    assert_eq!(
        indexes,
        [
            (
                "pk",
                true,
                false,
                vec![(Some("n"), false), (Some("user_id"), false)]
            ),
            ("c", false, true, vec![(Some("price"), true)]),
            ("c", false, false, vec![(None, false), (Some("qty"), false)]),
        ]
    );
    assert_eq!(t.indexes[1].name, "big_orders");

    assert_eq!(t.foreign_keys.len(), 1);
    let fk = &t.foreign_keys[0];
    assert_eq!(
        (
            fk.columns.as_slice(),
            fk.ref_table.as_str(),
            fk.ref_columns.as_slice(),
            fk.on_update.as_str(),
            fk.on_delete.as_str()
        ),
        (
            &["user_id".to_string()][..],
            "users",
            &["id".to_string()][..],
            "NO ACTION",
            "CASCADE"
        )
    );

    // The trigger names the table in another case; it is the same table.
    assert_eq!(t.triggers.len(), 1);
    assert_eq!(t.triggers[0].name, "orders_ai");
    assert!(
        t.triggers[0]
            .definition
            .starts_with("CREATE TRIGGER orders_ai")
    );

    // The table, its indexes, then its trigger, each as stored and ended by `;`.
    let statements: Vec<&str> = t.ddl.split(";\n\n").collect();
    assert_eq!(statements.len(), 4, "{}", t.ddl);
    assert!(statements[0].starts_with("CREATE TABLE orders ("));
    assert!(statements[0].ends_with(") WITHOUT ROWID"));
    assert_eq!(
        statements[1],
        "CREATE INDEX big_orders ON orders (price DESC) WHERE price > 100"
    );
    assert!(statements[2].starts_with("CREATE INDEX by_label"));
    assert!(statements[3].starts_with("CREATE TRIGGER") && statements[3].ends_with("END;\n"));

    // An index from UNIQUE has no text; INTEGER PRIMARY KEY is the rowid and has no index.
    let users = table_details(&db, "main", "users").await.unwrap();
    assert_eq!(users.indexes.len(), 1);
    assert_eq!(
        (users.indexes[0].origin.as_str(), users.indexes[0].unique),
        ("u", true)
    );
    assert_eq!(users.columns[0].primary_key, 1);
    assert_eq!(users.columns[2].data_type, "");
    assert!(users.foreign_keys.is_empty() && users.triggers.is_empty());
    assert_eq!(
        users.ddl,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, name);\n"
    );

    let s = table_details(&db, "main", "s").await.unwrap();
    assert_eq!((s.without_rowid, s.strict), (false, true));

    let v = table_details(&db, "main", "v").await.unwrap();
    assert_eq!(v.kind, "view");
    let names: Vec<_> = v.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name"]);
    assert_eq!(v.ddl, "CREATE VIEW v AS SELECT id, name FROM users;\n");

    assert!(matches!(
        table_details(&db, "main", "nope").await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn virtual_tables_show_their_hidden_columns_and_leave_them_out_of_templates() {
    let dir = tempfile::tempdir().unwrap();
    let path = create(
        dir.path(),
        "CREATE VIRTUAL TABLE docs USING fts5(title, body);",
    );
    let db = db(&path, true);
    let t = table_details(&db, "main", "docs").await.unwrap();
    assert_eq!(t.kind, "virtual");
    let columns: Vec<_> = t
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.hidden))
        .collect();
    assert_eq!(
        columns,
        [
            ("title", false),
            ("body", false),
            ("docs", true),
            ("rank", true)
        ]
    );
    assert_eq!(
        generate(&db, "main", "docs", Generate::Insert)
            .await
            .unwrap(),
        "INSERT INTO \"docs\" (\"title\", \"body\")\nVALUES (<value>, <value>);\n"
    );
    assert_eq!(
        t.ddl,
        "CREATE VIRTUAL TABLE docs USING fts5(title, body);\n"
    );
}

#[tokio::test]
async fn generated_sql_quotes_odd_names_and_never_runs_unfilled() {
    let dir = tempfile::tempdir().unwrap();
    let path = create(
        dir.path(),
        "CREATE TABLE \"my \"\"odd\"\" table\" (
           \"id\" INTEGER, \"na\"\"me\" TEXT, \"it's\" TEXT, g AS (\"id\" + 1),
           PRIMARY KEY (\"id\"));
         CREATE INDEX \"i\"\"x\" ON \"my \"\"odd\"\" table\" (\"it's\");
         CREATE TABLE np (a, b);
         CREATE VIEW nv AS SELECT a FROM np;",
    );
    let db = db(&path, true);
    let table = "my \"odd\" table";
    let sql = async |what| generate(&db, "main", table, what).await.unwrap();

    assert_eq!(
        sql(Generate::Select).await,
        "SELECT\n  \"id\",\n  \"na\"\"me\",\n  \"it's\",\n  \"g\"\nFROM \"my \"\"odd\"\" table\"\nLIMIT 100;\n"
    );
    // The generated column takes no value.
    let insert = sql(Generate::Insert).await;
    assert_eq!(
        insert,
        "INSERT INTO \"my \"\"odd\"\" table\" (\"id\", \"na\"\"me\", \"it's\")\nVALUES (<value>, <value>, <value>);\n"
    );
    // The key stays out of SET and goes in WHERE.
    let update = sql(Generate::Update).await;
    assert_eq!(
        update,
        "UPDATE \"my \"\"odd\"\" table\"\nSET \"na\"\"me\" = <value>,\n    \"it's\" = <value>\nWHERE \"id\" = <value>;\n"
    );
    let delete = sql(Generate::Delete).await;
    assert_eq!(
        delete,
        "DELETE FROM \"my \"\"odd\"\" table\"\nWHERE \"id\" = <value>;\n"
    );
    assert_eq!(
        sql(Generate::Create).await,
        "CREATE TABLE \"my \"\"odd\"\" table\" (\n           \"id\" INTEGER, \"na\"\"me\" TEXT, \
         \"it's\" TEXT, g AS (\"id\" + 1),\n           PRIMARY KEY (\"id\"));\n\n\
         CREATE INDEX \"i\"\"x\" ON \"my \"\"odd\"\" table\" (\"it's\");\n"
    );

    // Unfilled, a template does not even prepare; filled in, the names are right.
    let c = rusqlite::Connection::open(&path).unwrap();
    for template in [&insert, &update, &delete] {
        assert!(c.prepare(template).is_err(), "{template}");
    }
    c.execute(&insert.replace("<value>", "'1'"), []).unwrap();
    assert_eq!(c.execute(&update.replace("<value>", "'1'"), []).unwrap(), 1);
    assert_eq!(c.execute(&delete.replace("<value>", "'1'"), []).unwrap(), 1);
    c.prepare(&sql(Generate::Select).await).unwrap();

    // Without a primary key, rows are matched on every column.
    let delete = generate(&db, "main", "np", Generate::Delete).await.unwrap();
    assert!(delete.starts_with("-- No primary key"), "{delete}");
    assert!(
        delete.ends_with("WHERE \"a\" = <value>\n  AND \"b\" = <value>;\n"),
        "{delete}"
    );
    assert_eq!(
        generate(&db, "main", "nv", Generate::Create).await.unwrap(),
        "CREATE VIEW nv AS SELECT a FROM np;\n"
    );
    assert!(matches!(
        generate(&db, "main", "nope", Generate::Select).await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn counts_empties_renames_and_drops() {
    let dir = tempfile::tempdir().unwrap();
    let path = create(
        dir.path(),
        "CREATE TABLE t (id INTEGER PRIMARY KEY, a);
         INSERT INTO t (a) VALUES (1), (2), (3);
         CREATE INDEX t_a ON t (a);
         CREATE TABLE log (n);
         CREATE TRIGGER t_ad AFTER DELETE ON t BEGIN INSERT INTO log VALUES (old.id); END;
         CREATE VIEW tv AS SELECT a FROM t;",
    );
    let db = db(&path, false);
    assert_eq!(count_rows(&db, "main", "t").await.unwrap(), 3);
    assert_eq!(count_rows(&db, "main", "tv").await.unwrap(), 3);
    assert!(count_rows(&db, "main", "nope").await.is_err());

    // DELETE FROM fires the delete trigger for every row.
    empty_table(&db, "main", "t").await.unwrap();
    assert_eq!(count_rows(&db, "main", "t").await.unwrap(), 0);
    assert_eq!(count_rows(&db, "main", "log").await.unwrap(), 3);

    // The index, the trigger and the view follow the new name.
    rename_table(&db, "main", "t", " new \"t\" ").await.unwrap();
    let names = schema(&path);
    assert!(
        names.contains(&("t_a".into(), "new \"t\"".into())),
        "{names:?}"
    );
    assert!(
        names.contains(&("t_ad".into(), "new \"t\"".into())),
        "{names:?}"
    );
    assert!(!names.iter().any(|(n, _)| n == "t"), "{names:?}");
    assert_eq!(count_rows(&db, "main", "tv").await.unwrap(), 0);
    for (to, error) in [("", "required"), ("new \"t\"", "same")] {
        let Err(AppError::Invalid(message)) = rename_table(&db, "main", "new \"t\"", to).await
        else {
            panic!("renaming to {to:?} must be refused");
        };
        assert!(message.contains(error), "{message}");
    }

    drop_table(&db, "main", "tv").await.unwrap();
    drop_table(&db, "main", "new \"t\"").await.unwrap();
    let names = schema(&path);
    assert_eq!(names, [("log".to_string(), "log".to_string())]);
    assert!(matches!(
        drop_table(&db, "main", "tv").await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_read_only_connection_reads_but_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = create(
        dir.path(),
        "CREATE TABLE t (a); INSERT INTO t VALUES (1); CREATE VIEW v AS SELECT a FROM t;",
    );
    let db = db(&path, true);
    assert_eq!(count_rows(&db, "main", "t").await.unwrap(), 1);
    assert!(table_details(&db, "main", "t").await.is_ok());
    assert!(empty_table(&db, "main", "t").await.is_err());
    assert!(drop_table(&db, "main", "t").await.is_err());
    assert!(drop_table(&db, "main", "v").await.is_err());
    assert!(rename_table(&db, "main", "t", "u").await.is_err());
    assert_eq!(count_rows(&db, "main", "t").await.unwrap(), 1);
    assert_eq!(schema(&path).len(), 2);
}
