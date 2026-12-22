//! SQLite result tools on database files in a temporary directory: which results can be edited,
//! applying edits in one transaction, how typed text is stored, the keys the grid menu follows
//! and the SQL it copies. Needs no server.

use dbique_lib::db::mysql::ColumnKind;
use dbique_lib::db::mysql::tools::edit::{Change, KeyValue, NewCell, RowEdit};
use dbique_lib::db::mysql::tools::sql::{RowColumn, Statement};
use dbique_lib::db::sqlite::tools::edit::{
    ReadOnly, apply, edit_info, preview_sql, row_sql, table_keys,
};
use dbique_lib::db::sqlite::{Db, execute};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A database file made by `setup`, and a connection to it.
struct File {
    dir: TempDir,
    db: Db,
}

fn connection(dir: &TempDir, read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: "c".into(),
        name: "it-sqlite-edit".into(),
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
        file: Some(dir.path().join("t.db").display().to_string()),
        ssh: None,
    }
}

impl File {
    fn new(setup: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        rusqlite::Connection::open(dir.path().join("t.db"))
            .unwrap()
            .execute_batch(setup)
            .unwrap();
        let db = Db::new(&connection(&dir, false)).unwrap();
        Self { dir, db }
    }

    fn read_only(&self) -> Db {
        Db::new(&connection(&self.dir, true)).unwrap()
    }

    /// Rows of `sql` as `typeof(x) || ':' || x` text, to see storage classes as well as values.
    fn rows(&self, sql: &str) -> Vec<Vec<String>> {
        let c = rusqlite::Connection::open(self.dir.path().join("t.db")).unwrap();
        let mut stmt = c.prepare(sql).unwrap();
        let n = stmt.column_count();
        stmt.query_map([], |row| {
            (0..n)
                .map(|i| {
                    row.get_ref(i).map(|v| match v {
                        rusqlite::types::ValueRef::Null => "null".to_string(),
                        rusqlite::types::ValueRef::Integer(i) => format!("integer:{i}"),
                        rusqlite::types::ValueRef::Real(f) => format!("real:{f}"),
                        rusqlite::types::ValueRef::Text(t) => {
                            format!("text:{}", String::from_utf8_lossy(t))
                        }
                        rusqlite::types::ValueRef::Blob(b) => format!("blob:{b:02x?}"),
                    })
                })
                .collect()
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }
}

fn key(column: &str, kind: ColumnKind, value: Value) -> Vec<KeyValue> {
    vec![KeyValue {
        column: column.into(),
        kind,
        value,
    }]
}

fn set(column: &str, kind: ColumnKind, value: Option<&str>) -> Change {
    Change {
        column: column.into(),
        kind,
        value: value.map(str::to_string),
    }
}

fn update(key: Vec<KeyValue>, set: Vec<Change>) -> RowEdit {
    RowEdit {
        key,
        set,
        ..RowEdit::default()
    }
}

fn delete(key: Vec<KeyValue>) -> RowEdit {
    RowEdit {
        key,
        delete: true,
        ..RowEdit::default()
    }
}

fn insert(set: Vec<Change>) -> RowEdit {
    RowEdit {
        insert: true,
        set,
        ..RowEdit::default()
    }
}

const SHOP: &str = "
    CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT NOT NULL, n INTEGER);
    INSERT INTO orders VALUES (1, 'a', 10), (2, 'b', 20), (3, 'b', 30);
    CREATE TABLE pairs (a TEXT, b INTEGER, v TEXT, PRIMARY KEY (b, a));
    CREATE TABLE plain (x TEXT NOT NULL, y);
    INSERT INTO plain VALUES ('p', 1), ('q', 2);
    CREATE TABLE wr (k TEXT PRIMARY KEY, v) WITHOUT ROWID;
    CREATE TABLE hidden (rowid TEXT, v);
    CREATE TABLE gen (id INTEGER PRIMARY KEY, a INT, b INT GENERATED ALWAYS AS (a * 2));
    CREATE VIEW v_orders AS SELECT * FROM orders;
";

#[tokio::test]
async fn a_plain_select_from_a_table_with_its_key_is_editable() {
    let f = File::new(SHOP);
    let info = |table: &str, query: &'static str| edit_info(&f.db, table.into(), query);

    let orders = info("orders", "SELECT * FROM Orders WHERE n > 1")
        .await
        .unwrap();
    assert_eq!(orders.read_only, None);
    assert_eq!((orders.key, orders.rowid), (vec!["id".to_string()], false));
    // The key keeps its value; the NOT NULL column takes none.
    assert_eq!(orders.nullable, ["n"]);

    let pairs = info("pairs", "select * from \"pairs\";").await.unwrap();
    assert_eq!(pairs.key, ["b", "a"]);

    // A rowid table without a primary key is found by its rowid.
    let plain = info("plain", "SELECT rowid, * FROM plain").await.unwrap();
    assert_eq!((plain.key, plain.rowid), (vec!["rowid".to_string()], true));
    assert_eq!(plain.nullable, ["y"]);

    // A WITHOUT ROWID table has no rowid: its primary key is the only way.
    let wr = info("wr", "SELECT * FROM wr").await.unwrap();
    assert_eq!((wr.key, wr.rowid), (vec!["k".to_string()], false));

    // A column named rowid hides the rowid: nothing tells the rows apart.
    let hidden = info("hidden", "SELECT * FROM hidden").await.unwrap();
    assert_eq!((hidden.key.len(), hidden.rowid), (0, false));

    let generated = info("gen", "SELECT * FROM gen").await.unwrap();
    assert_eq!(generated.locked, ["b"]);
}

#[tokio::test]
async fn views_joins_and_tables_outside_the_file_are_read_only() {
    let f = File::new(SHOP);
    for (table, query, why) in [
        // SQLite reports the view's columns as the table's; the statement shows the view.
        ("orders", "SELECT * FROM v_orders", ReadOnly::View),
        (
            "orders",
            "SELECT o.* FROM orders o JOIN plain p ON p.y = o.id",
            ReadOnly::Query,
        ),
        (
            "orders",
            "SELECT a.id, b.id FROM orders a, orders b",
            ReadOnly::Query,
        ),
        (
            "orders",
            "SELECT * FROM (SELECT * FROM orders)",
            ReadOnly::Query,
        ),
        (
            "orders",
            "WITH o AS (SELECT * FROM orders) SELECT * FROM o",
            ReadOnly::Query,
        ),
        (
            "orders",
            "SELECT * FROM orders UNION ALL SELECT * FROM orders",
            ReadOnly::Query,
        ),
        ("orders", "SELECT * FROM plain", ReadOnly::Query),
        ("orders", "SELECT * FROM temp.orders", ReadOnly::Missing),
        ("orders", "SELECT * FROM gone", ReadOnly::Missing),
    ] {
        let info = edit_info(&f.db, table.into(), query).await.unwrap();
        assert_eq!(info.read_only, Some(why), "{query}");
        assert!(info.key.is_empty());
    }
}

#[tokio::test]
async fn result_columns_name_the_rowid_whichever_alias_selects_it() {
    let f = File::new(SHOP);
    let column = |r: &dbique_lib::db::QueryResult, i: usize| {
        r.sources.as_ref().unwrap()[i].column.clone().unwrap()
    };
    let r = execute(&f.db, "SELECT oid, _rowid_, rowid AS r FROM plain")
        .await
        .unwrap();
    assert_eq!([column(&r, 0), column(&r, 1), column(&r, 2)], ["rowid"; 3]);
    // An INTEGER PRIMARY KEY is the rowid under its own name.
    let r = execute(&f.db, "SELECT rowid FROM orders").await.unwrap();
    assert_eq!(column(&r, 0), "id");
    // SQLite names no alias, so a self join's two sides look alike.
    let r = execute(&f.db, "SELECT a.id, b.id FROM orders a JOIN orders b")
        .await
        .unwrap();
    let sources = r.sources.unwrap();
    assert_eq!(sources[0], sources[1]);
}

#[tokio::test]
async fn applying_updates_and_deletes_in_one_transaction() {
    let f = File::new(SHOP);
    let edits = vec![
        update(
            key("id", ColumnKind::Number, json!(1)),
            vec![
                set("note", ColumnKind::Text, Some("it's \\ new")),
                set("n", ColumnKind::Number, None),
            ],
        ),
        delete(key("id", ColumnKind::Number, json!(2))),
    ];
    let report = apply(&f.db, "orders".into(), edits).await.unwrap();
    assert_eq!((report.updated, report.deleted), (1, 1));
    assert_eq!(
        f.rows("SELECT id, note, n FROM orders ORDER BY id"),
        [
            ["integer:1", "text:it's \\ new", "null"],
            ["integer:3", "text:b", "integer:30"],
        ]
    );

    // A table without a primary key: its row is found by the rowid the result showed.
    let by_rowid = vec![update(
        key("rowid", ColumnKind::Number, json!(2)),
        vec![set("x", ColumnKind::Text, Some("Q"))],
    )];
    let report = apply(&f.db, "plain".into(), by_rowid).await.unwrap();
    assert_eq!(report.updated, 1);
    assert_eq!(
        f.rows("SELECT x FROM plain ORDER BY rowid"),
        [["text:p"], ["text:Q"]]
    );
}

/// (name, automatic, default, takes NULL) of a table's columns.
fn cells(columns: &[NewCell]) -> Vec<(&str, bool, Option<&str>, bool)> {
    columns
        .iter()
        .map(|c| (c.name.as_str(), c.auto, c.default.as_deref(), c.nullable))
        .collect()
}

#[tokio::test]
async fn new_rows_know_what_each_column_left_out_gets() {
    let f = File::new(
        "CREATE TABLE a (id INTEGER PRIMARY KEY, req TEXT NOT NULL, n INT NOT NULL DEFAULT 5,
                         s TEXT DEFAULT 'x', z TEXT DEFAULT NULL, g INT AS (n * 2));
         CREATE TABLE b (k TEXT PRIMARY KEY, v);
         CREATE TABLE c (k INTEGER PRIMARY KEY, v) WITHOUT ROWID;
         CREATE TABLE d (k TEXT PRIMARY KEY, v TEXT) STRICT;
         CREATE TABLE e (k INTEGER PRIMARY KEY DESC);
         CREATE TABLE f (k INT PRIMARY KEY);
         CREATE TABLE h (rowid TEXT, v);",
    );
    let rowid = ("rowid", true, None, false);
    for (table, expected) in [
        (
            "a",
            vec![
                ("id", true, None, true),
                ("req", false, None, false),
                ("n", false, Some("5"), false),
                ("s", false, Some("'x'"), true),
                ("z", false, None, true),
                ("g", false, None, true),
                rowid,
            ],
        ),
        // An ordinary table's key may be NULL.
        (
            "b",
            vec![("k", false, None, true), ("v", false, None, true), rowid],
        ),
        // Only an INTEGER PRIMARY KEY that is the rowid is automatic.
        (
            "c",
            vec![("k", false, None, false), ("v", false, None, true), rowid],
        ),
        (
            "d",
            vec![("k", false, None, false), ("v", false, None, true), rowid],
        ),
        ("e", vec![("k", false, None, true), rowid]),
        ("f", vec![("k", false, None, true), rowid]),
        (
            "h",
            vec![("rowid", false, None, true), ("v", false, None, true)],
        ),
    ] {
        let info = edit_info(&f.db, table.into(), &format!("SELECT * FROM {table}"))
            .await
            .unwrap();
        assert_eq!(cells(&info.columns), expected, "{table}");
    }
}

const NEW_ROWS: &str = "
    CREATE TABLE t (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE, name TEXT DEFAULT 'none',
                    pic BLOB, n INTEGER NOT NULL DEFAULT 2, twice INT AS (n * 2) STORED);
    INSERT INTO t (code, name) VALUES ('a', 'one'), ('b', 'two');
    CREATE TABLE free (note TEXT);
    CREATE TABLE odd (k TEXT PRIMARY KEY, v TEXT);
";

#[tokio::test]
async fn new_rows_go_in_after_deletes_and_updates_and_the_preview_adds_the_same() {
    use ColumnKind::{Binary, Number, Text};
    let f = File::new(NEW_ROWS);
    // Sent first, inserted last: 'a' and 'b' are free by then.
    let edits = || {
        vec![
            insert(vec![
                set("code", Text, Some("a")),
                set("name", Text, None),
                set("pic", Binary, Some("0x00FF")),
            ]),
            insert(vec![
                set("code", Text, Some("b")),
                set("name", Text, Some("")),
                set("n", Number, Some("7")),
            ]),
            insert(vec![set("code", Text, Some("it's"))]),
            update(
                key("id", Number, json!(2)),
                vec![set("code", Text, Some("z"))],
            ),
            delete(key("id", Number, json!(1))),
        ]
    };
    let report = apply(&f.db, "t".into(), edits()).await.unwrap();
    assert_eq!((report.updated, report.deleted, report.inserted), (1, 1, 3));
    let all = "SELECT * FROM t ORDER BY id";
    let applied = f.rows(all);
    assert_eq!(
        applied,
        [
            [
                "integer:2",
                "text:z",
                "text:two",
                "null",
                "integer:2",
                "integer:4"
            ],
            [
                "integer:3",
                "text:a",
                "null",
                "blob:[00, ff]",
                "integer:2",
                "integer:4"
            ],
            [
                "integer:4",
                "text:b",
                "text:",
                "null",
                "integer:7",
                "integer:14"
            ],
            // Left out: neither NULL nor '', the default.
            [
                "integer:5",
                "text:it's",
                "text:none",
                "null",
                "integer:2",
                "integer:4"
            ],
        ]
    );
    let copy = File::new(NEW_ROWS);
    rusqlite::Connection::open(copy.dir.path().join("t.db"))
        .unwrap()
        .execute_batch(&preview_sql("t", &edits()))
        .unwrap();
    assert_eq!(copy.rows(all), applied);

    // The second new row fails: the delete and the first one are undone.
    for (bad, reason) in [
        (vec![set("code", Text, Some("z"))], "UNIQUE"),
        (vec![], "NOT NULL"),
        (
            vec![
                set("code", Text, Some("y")),
                set("twice", Number, Some("1")),
            ],
            "generated column",
        ),
    ] {
        let batch = vec![
            delete(key("id", Number, json!(3))),
            insert(vec![set("code", Text, Some("new"))]),
            insert(bad),
        ];
        let message = apply(&f.db, "t".into(), batch)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("New row 2: ") && message.contains(reason),
            "{message}"
        );
        assert_eq!(f.rows(all), applied);
    }

    // Nothing filled in is a row where nothing is required; a rowid may be given.
    let batch = vec![
        insert(vec![]),
        insert(vec![set("rowid", Number, Some("9"))]),
    ];
    assert_eq!(
        apply(&f.db, "free".into(), batch).await.unwrap().inserted,
        2
    );
    assert_eq!(
        f.rows("SELECT rowid, note FROM free"),
        [["integer:1", "null"], ["integer:9", "null"]]
    );
    let null_key = vec![insert(vec![set("v", Text, Some("x"))])];
    apply(&f.db, "odd".into(), null_key).await.unwrap();
    assert_eq!(f.rows("SELECT * FROM odd"), [["null", "text:x"]]);
}

#[tokio::test]
async fn a_row_that_matches_no_row_or_several_rolls_everything_back_and_is_named() {
    let f = File::new(SHOP);
    let before = f.rows("SELECT * FROM orders ORDER BY id");
    let first = || {
        update(
            key("id", ColumnKind::Number, json!(1)),
            vec![set("note", ColumnKind::Text, Some("changed"))],
        )
    };

    let gone = vec![first(), delete(key("id", ColumnKind::Number, json!(99)))];
    let Err(AppError::Query(message)) = apply(&f.db, "orders".into(), gone).await else {
        panic!("a key that matches nothing must fail");
    };
    assert!(message.starts_with("Row 2: no row matches"), "{message}");
    assert_eq!(f.rows("SELECT * FROM orders ORDER BY id"), before);

    // Two rows have note 'b': a key that matches both is refused, not applied to both.
    let several = vec![
        first(),
        first(),
        delete(key("note", ColumnKind::Text, json!("b"))),
    ];
    let Err(AppError::Query(message)) = apply(&f.db, "orders".into(), several).await else {
        panic!("a key that matches several rows must fail");
    };
    assert_eq!(message, "Row 3: its key matches several rows");
    assert_eq!(f.rows("SELECT * FROM orders ORDER BY id"), before);

    // SQLite's own refusal also names the row.
    let bad = vec![
        first(),
        update(
            key("id", ColumnKind::Number, json!(2)),
            vec![set("note", ColumnKind::Text, None)],
        ),
    ];
    let Err(AppError::Query(message)) = apply(&f.db, "orders".into(), bad).await else {
        panic!("NULL in a NOT NULL column must fail");
    };
    assert!(
        message.starts_with("Row 2: ") && message.contains("NOT NULL"),
        "{message}"
    );
    assert_eq!(f.rows("SELECT * FROM orders ORDER BY id"), before);
}

const TYPED: &str = "
    CREATE TABLE typed (id INTEGER PRIMARY KEY, i INTEGER, r REAL, num NUMERIC, t TEXT,
                        b BLOB, u);
    INSERT INTO typed (id) VALUES (1), (2);
";

/// The edits of the affinity test: kinds as the result reports them for each declared type.
fn typed_edits() -> Vec<RowEdit> {
    use ColumnKind::{Binary, Number, Text};
    vec![
        update(
            key("id", Number, json!(1)),
            vec![
                set("i", Number, Some("12")),
                set("r", Number, Some("3")),
                set("num", Number, Some("3.0")),
                set("t", Text, Some("12")),
                set("b", Binary, Some("0x0aFF")),
                set("u", Text, Some("12")),
            ],
        ),
        update(
            key("id", Number, json!("2")),
            vec![
                set("i", Number, Some("abc")),
                set("r", Number, Some("-1.5e1")),
                set("num", Number, Some("2024-01-01")),
                set("t", Text, Some("O'Brien")),
                set("b", Binary, Some("0x")),
                set("u", Text, Some("0x01")),
            ],
        ),
    ]
}

#[tokio::test]
async fn typed_text_is_stored_by_the_column_affinity_and_the_preview_stores_the_same() {
    let f = File::new(TYPED);
    apply(&f.db, "typed".into(), typed_edits()).await.unwrap();
    let applied = f.rows("SELECT i, r, num, t, b, u FROM typed ORDER BY id");
    assert_eq!(
        applied,
        [
            [
                "integer:12",
                "real:3",
                "integer:3",
                "text:12",
                "blob:[0a, ff]",
                "text:12"
            ],
            [
                "text:abc",
                "real:-15",
                "text:2024-01-01",
                "text:O'Brien",
                "blob:[]",
                "text:0x01"
            ],
        ]
    );

    // The preview, run as it is, leaves the same values of the same types.
    let copy = File::new(TYPED);
    rusqlite::Connection::open(copy.dir.path().join("t.db"))
        .unwrap()
        .execute_batch(&preview_sql("typed", &typed_edits()))
        .unwrap();
    assert_eq!(
        copy.rows("SELECT i, r, num, t, b, u FROM typed ORDER BY id"),
        applied
    );
}

#[tokio::test]
async fn blob_columns_take_only_0x_hex_and_blob_keys_find_their_row() {
    let f = File::new(
        "CREATE TABLE files (k BLOB PRIMARY KEY, v BLOB); INSERT INTO files VALUES (x'0a0b', x'00');",
    );
    let edit = |value: &str| {
        vec![update(
            key("k", ColumnKind::Binary, json!("0x0a0b")),
            vec![set("v", ColumnKind::Binary, Some(value))],
        )]
    };
    for bad in ["ff", "0xf", "0xzz"] {
        let Err(AppError::Invalid(message)) = apply(&f.db, "files".into(), edit(bad)).await else {
            panic!("{bad} is not 0x hex");
        };
        assert!(message.contains("0x"), "{message}");
    }
    apply(&f.db, "files".into(), edit("0xBEEF")).await.unwrap();
    assert_eq!(f.rows("SELECT v FROM files"), [["blob:[be, ef]"]]);
}

#[tokio::test]
async fn a_read_only_connection_changes_nothing() {
    let f = File::new(SHOP);
    let before = f.rows("SELECT * FROM orders ORDER BY id");
    let edits = vec![delete(key("id", ColumnKind::Number, json!(1)))];
    assert!(apply(&f.read_only(), "orders".into(), edits).await.is_err());
    assert_eq!(f.rows("SELECT * FROM orders ORDER BY id"), before);
    // Reading what can be edited still works.
    let info = edit_info(&f.read_only(), "orders".into(), "SELECT * FROM orders")
        .await
        .unwrap();
    assert_eq!(info.key, ["id"]);
}

#[tokio::test]
async fn keys_lead_both_ways_including_to_a_primary_key_the_key_does_not_name() {
    let f = File::new(
        "
        CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE regions (code TEXT, part INTEGER, PRIMARY KEY (code, part));
        CREATE TABLE orders (
            id INTEGER PRIMARY KEY,
            customer_id INTEGER REFERENCES Customers ON DELETE CASCADE,
            region TEXT, part INTEGER,
            FOREIGN KEY (region, part) REFERENCES regions (code, part));
        CREATE TABLE items (order_id INTEGER REFERENCES orders (id), sku TEXT);
        ",
    );
    let keys = table_keys(&f.db, "orders".into()).await.unwrap();
    assert_eq!(keys.primary_key, ["id"]);
    let own: Vec<_> = keys
        .foreign_keys
        .iter()
        .map(|k| {
            (
                k.columns.clone(),
                k.ref_schema.as_str(),
                k.ref_table.as_str(),
                k.ref_columns.clone(),
                k.on_delete.as_str(),
            )
        })
        .collect();
    assert_eq!(
        own,
        [
            (
                vec!["region".to_string(), "part".into()],
                "main",
                "regions",
                vec!["code".to_string(), "part".into()],
                "NO ACTION"
            ),
            (
                vec!["customer_id".to_string()],
                "main",
                "Customers",
                vec!["id".to_string()],
                "CASCADE"
            ),
        ]
    );
    let referrers: Vec<_> = keys
        .referenced_by
        .iter()
        .map(|k| (k.table.as_str(), k.columns.clone(), k.ref_columns.clone()))
        .collect();
    assert_eq!(
        referrers,
        [(
            "items",
            vec!["order_id".to_string()],
            vec!["id".to_string()]
        )]
    );

    // A table without a primary key leads by rowid; one that is gone is an error.
    let f = File::new(SHOP);
    assert_eq!(
        table_keys(&f.db, "plain".into()).await.unwrap().primary_key,
        ["rowid"]
    );
    assert!(matches!(
        table_keys(&f.db, "gone".into()).await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn copied_rows_use_the_table_key_and_leave_out_generated_columns() {
    let f = File::new(SHOP);
    let columns = |names: &[(&str, ColumnKind)]| {
        names
            .iter()
            .map(|(name, kind)| RowColumn {
                name: (*name).into(),
                kind: *kind,
            })
            .collect::<Vec<_>>()
    };
    let rowid = row_sql(
        &f.db,
        Statement::Update,
        Some("plain".into()),
        columns(&[("rowid", ColumnKind::Number), ("x", ColumnKind::Text)]),
        vec![vec![json!(2), json!("q")]],
    )
    .await
    .unwrap();
    assert_eq!(
        rowid,
        "UPDATE \"plain\"\nSET \"x\" = 'q'\nWHERE \"rowid\" = 2;\n"
    );

    let insert = row_sql(
        &f.db,
        Statement::Insert,
        Some("gen".into()),
        columns(&[
            ("id", ColumnKind::Number),
            ("a", ColumnKind::Number),
            ("b", ColumnKind::Number),
        ]),
        vec![vec![json!(1), json!(2), json!(4)]],
    )
    .await
    .unwrap();
    assert_eq!(
        insert,
        "INSERT INTO \"gen\" (\"id\", \"a\")\nVALUES\n  (1, 2);\n"
    );

    // Without one origin table only INSERT works.
    let anywhere = row_sql(
        &f.db,
        Statement::Delete,
        None,
        columns(&[("n", ColumnKind::Number)]),
        vec![vec![json!(1)]],
    )
    .await;
    assert!(matches!(anywhere, Err(AppError::Invalid(_))));
}
