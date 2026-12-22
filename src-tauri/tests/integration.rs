//! Runs against the databases in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.

use dbique_lib::db::mysql::dump as mysql_dump;
use dbique_lib::db::redis::{
    KEY_LIMIT, KeyItem, VALUE_CAP, create_key_items, edit_key, key_info, key_page,
};
use dbique_lib::db::{ObjectKind, QueryResult, ROW_LIMIT, Session, mongo};
use dbique_lib::error::AppError;
use dbique_lib::mcp::Server;
use dbique_lib::secrets::Secrets;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
/// Redis tests take turns: some share and flush db2, and MONITOR and CLIENT LIST counts see every
/// connection's commands, so a concurrent Redis test would fill or skew them.
static REDIS_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, port: u16, username: Option<&str>, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: username.map(Into::into),
        database: Some(database.into()),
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

async fn run(session: &Session, conn: &Connection, query: &str) -> QueryResult {
    session
        .execute(conn, query, None)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn column(result: &QueryResult, name: &str) -> usize {
    result
        .columns
        .iter()
        .position(|c| c == name)
        .unwrap_or_else(|| panic!("no column {name} in {:?}", result.columns))
}

#[tokio::test]
async fn mysql_round_trip() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, Some("root"), "dbique");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();

    run(&session, &conn, "DROP TABLE IF EXISTS it_values").await;
    run(
        &session,
        &conn,
        "CREATE TABLE it_values (id INT PRIMARY KEY, big BIGINT UNSIGNED, price DECIMAL(10,2), \
         at DATETIME(3), note VARCHAR(20) NULL, raw VARBINARY(4))",
    )
    .await;
    let inserted = run(
        &session,
        &conn,
        "INSERT INTO it_values VALUES \
         (1, 9007199254740993, 12.30, '2024-01-02 03:04:05.678', NULL, 0xDEADBEEF), \
         (2, 42, -0.50, '1999-12-31 23:59:59', 'hi', NULL)",
    )
    .await;
    assert_eq!(inserted.affected, Some(2));
    assert!(inserted.columns.is_empty());

    let rows = run(&session, &conn, "SELECT * FROM it_values ORDER BY id").await;
    assert_eq!(rows.columns, ["id", "big", "price", "at", "note", "raw"]);
    assert_eq!(rows.affected, None);
    assert!(!rows.truncated);
    assert_eq!(
        rows.rows,
        [
            vec![
                json!(1),
                json!("9007199254740993"),
                json!("12.30"),
                json!("2024-01-02T03:04:05.678"),
                Value::Null,
                json!("0xdeadbeef"),
            ],
            vec![
                json!(2),
                json!(42),
                json!("-0.50"),
                json!("1999-12-31T23:59:59.000"),
                json!("hi"),
                Value::Null,
            ],
        ]
    );

    // The explicit database applies to this call only; the default comes back afterwards.
    let other = session
        .execute(&conn, "SELECT DATABASE() AS db", Some("mysql"))
        .await
        .unwrap();
    assert_eq!(other.rows, [[json!("mysql")]]);
    let default = run(&session, &conn, "SELECT DATABASE() AS db").await;
    assert_eq!(default.rows, [[json!("dbique")]]);

    let many = run(
        &session,
        &conn,
        "SELECT 1 FROM information_schema.COLUMNS a, information_schema.COLUMNS b LIMIT 1500",
    )
    .await;
    assert!(many.truncated);
    assert_eq!(many.rows.len(), ROW_LIMIT);

    let err = session
        .execute(&conn, "SELECT * FROM no_such_table", None)
        .await
        .unwrap_err();
    assert!(matches!(err, dbique_lib::error::AppError::Query(_)));

    let dbs = session.list_objects(&conn, &[], None).await.unwrap();
    assert!(
        dbs.iter()
            .any(|n| n.name == "dbique" && n.kind == ObjectKind::Database && !n.leaf)
    );
    let tables = session
        .list_objects(&conn, &["dbique".into()], None)
        .await
        .unwrap();
    let table = tables.iter().find(|n| n.name == "it_values").unwrap();
    assert_eq!(table.path, ["dbique", "it_values"]);
    assert!(table.leaf);
    let filtered = session
        .list_objects(&conn, &["dbique".into()], Some("IT_VAL"))
        .await
        .unwrap();
    assert!(filtered.iter().all(|n| n.name.contains("it_val")));
    assert!(filtered.iter().any(|n| n.name == "it_values"));

    let schema = session.schema_summary(&conn, None).await.unwrap();
    assert!(
        schema.contains("dbique.it_values(id int, big bigint unsigned, price decimal(10,2)"),
        "{schema}"
    );
    assert!(
        !schema.contains("9007199254740993"),
        "schema must not carry row values"
    );

    run(&session, &conn, "DROP TABLE it_values").await;
    session.close().await;
}

#[tokio::test]
async fn mysql_rejects_wrong_password() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, Some("root"), "dbique");
    let err = Session::connect(&conn, Some("wrong-password"))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, dbique_lib::error::AppError::Connection(_)));
    assert!(!err.to_string().contains("wrong-password"));
}

async fn scalar(session: &Session, conn: &Connection, query: &str) -> Value {
    run(session, conn, query).await.rows[0][0].clone()
}

/// COUNT(*) and CHECKSUM TABLE of every base table in `db`, by table name.
async fn fingerprints(
    session: &Session,
    conn: &Connection,
    db: &str,
) -> Vec<(String, Value, Value)> {
    let names = run(
        session,
        conn,
        &format!(
            "SELECT TABLE_NAME FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = '{db}' AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME"
        ),
    )
    .await;
    let mut out = Vec::new();
    for row in names.rows {
        let table = row[0].as_str().unwrap().to_string();
        let count = scalar(
            session,
            conn,
            &format!("SELECT COUNT(*) FROM `{db}`.`{table}`"),
        )
        .await;
        let checksum = run(session, conn, &format!("CHECKSUM TABLE `{db}`.`{table}`")).await;
        out.push((table, count, checksum.rows[0][1].clone()));
    }
    out
}

#[tokio::test]
async fn mysql_dump_restores_into_an_identical_database() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, Some("root"), "shop");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.sql");

    run(&session, &conn, "DROP DATABASE IF EXISTS it_restore").await;
    run(
        &session,
        &conn,
        "CREATE DATABASE it_restore CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci",
    )
    .await;

    let dumped = mysql_dump::dump(pool, "shop", &path).await.unwrap();
    // Seed: the six shop tables plus page_views (02-page-views.sql), and one view.
    assert_eq!((dumped.tables, dumped.views), (7, 1));
    assert!(dumped.rows >= 5000, "events alone has 5000 rows");
    assert_eq!(dumped.bytes, std::fs::metadata(&path).unwrap().len());
    let text = std::fs::read_to_string(&path).unwrap();
    println!(
        "dump head:\n{}",
        text.lines().take(8).collect::<Vec<_>>().join("\n")
    );
    println!(
        "dump tail:\n{}",
        text.lines().rev().take(3).collect::<Vec<_>>().join("\n")
    );
    assert!(text.contains("SET NAMES utf8mb4;"));
    assert!(text.contains("SET FOREIGN_KEY_CHECKS=0;"));
    assert!(text.trim_end().ends_with("SET SQL_MODE=@OLD_SQL_MODE;"));
    assert!(text.contains("DROP TABLE IF EXISTS `users`;"));
    assert!(text.contains("DROP VIEW IF EXISTS `v_order_summary`;"));
    assert!(!text.contains("DEFINER="), "views must not pin the definer");
    assert!(text.contains("김민준"), "text is written as UTF-8");
    assert!(
        text.find("CREATE TABLE `users`").unwrap() < text.find("VIEW `v_order_summary`").unwrap(),
        "views come after tables"
    );

    let restored = mysql_dump::restore(pool, "it_restore", &path)
        .await
        .unwrap();
    assert!(restored.statements > 20, "{restored:?}");

    let source = fingerprints(&session, &conn, "shop").await;
    let copy = fingerprints(&session, &conn, "it_restore").await;
    assert_eq!(source.len(), 7);
    assert_eq!(source, copy, "row counts and checksums per table");
    assert_eq!(
        scalar(
            &session,
            &conn,
            "SELECT COUNT(*) FROM it_restore.v_order_summary"
        )
        .await,
        scalar(&session, &conn, "SELECT COUNT(*) FROM shop.v_order_summary").await,
    );

    let ddl = mysql_dump::schema_ddl(pool, "shop", None)
        .await
        .unwrap()
        .ddl;
    let copy_ddl = mysql_dump::schema_ddl(pool, "it_restore", None)
        .await
        .unwrap()
        .ddl;
    assert_eq!(ddl, copy_ddl.replace("`it_restore`", "`shop`"));
    assert!(ddl.contains("CREATE TABLE `users`"));
    assert!(ddl.contains("VIEW `v_order_summary`"));
    assert!(
        !ddl.contains("AUTO_INCREMENT=") && !ddl.contains("DEFINER="),
        "{ddl}"
    );
    assert!(
        ddl.find("CREATE TABLE `users`").unwrap() < ddl.find("VIEW `v_order_summary`").unwrap()
    );

    // Restore stops at the first failing statement and says which one it was.
    let broken = dir.path().join("broken.sql");
    std::fs::write(
        &broken,
        "SELECT 1;\n-- c; x\nSELECT * FROM no_such_table_x;\nSELECT 3;",
    )
    .unwrap();
    let err = mysql_dump::restore(pool, "it_restore", &broken)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Query(_)));
    let message = err.to_string();
    assert!(message.contains("Statement 2 failed"), "{message}");
    assert!(
        message.contains("SELECT * FROM no_such_table_x"),
        "{message}"
    );

    // A leading byte order mark and a DELIMITER block load like any other file.
    let bom = dir.path().join("bom.sql");
    std::fs::write(
        &bom,
        "\u{feff}-- c\nSELECT 1;\nDELIMITER //\nSELECT 2//\nDELIMITER ;\nSELECT 3",
    )
    .unwrap();
    let ok = mysql_dump::restore(pool, "it_restore", &bom).await.unwrap();
    assert_eq!(ok.statements, 3);

    // A bad database name fails before the file is touched.
    let untouched = dir.path().join("untouched.sql");
    std::fs::write(&untouched, "keep").unwrap();
    assert!(
        mysql_dump::dump(pool, "no_such_db_x", &untouched)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&untouched).unwrap(), "keep");

    run(&session, &conn, "DROP DATABASE it_restore").await;
    session.close().await;
}

/// Values that are easy to get wrong in a dump: floats, escapes, every byte value, generated and
/// invisible columns, a view over a view that sorts before it, and an INSERT-splitting amount of rows.
#[tokio::test]
async fn mysql_dump_keeps_awkward_values() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, Some("root"), "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edge.sql");
    for db in ["it_dump_src", "it_dump_dst"] {
        run(&session, &conn, &format!("DROP DATABASE IF EXISTS {db}")).await;
        run(
            &session,
            &conn,
            &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci"),
        )
        .await;
    }
    // a_top sorts before v_base but selects from it, so a dump in name order would not load.
    for query in [
        "CREATE TABLE it_dump_src.edge (
           id INT AUTO_INCREMENT PRIMARY KEY, f FLOAT, d DOUBLE, s VARCHAR(100), b VARBINARY(300),
           j JSON, dt DATETIME(6), tm TIME(3), big BIGINT UNSIGNED, e ENUM('a', 'b'),
           st SET('x', 'y'), bits BIT(10), g INT AS (CHAR_LENGTH(s)) STORED, hidden INT INVISIBLE DEFAULT 5,
           latin VARCHAR(20) CHARACTER SET latin1
         ) AUTO_INCREMENT = 100",
        "CREATE TABLE it_dump_src.bulk (id INT AUTO_INCREMENT PRIMARY KEY, txt VARCHAR(1000))",
        "CREATE VIEW it_dump_src.v_base AS SELECT id, s FROM it_dump_src.edge",
        "CREATE VIEW it_dump_src.a_top AS SELECT id, s FROM it_dump_src.v_base",
    ] {
        run(&session, &conn, query).await;
    }
    let every_byte: String = (0..=255u8).map(|b| format!("{b:02X}")).collect();
    run(
        &session,
        &conn,
        &format!(
            "INSERT INTO it_dump_src.edge (id, f, d, s, b, j, dt, tm, big, e, st, bits, hidden, latin) VALUES
             (1, 3.1415927, 2.718281828459045, 'it\\'s \\\\ \"q\" ; -- /* x */\\nline2\\r\\n\\t\\0 \\Z 😀 한글',
              X'{every_byte}', '{{\"k\": \"v;1\", \"n\": [1, 2.5, null], \"u\": \"한글\"}}',
              '2024-02-29 23:59:59.999999', '-838:59:59.000', 18446744073709551615, 'b', 'x,y',
              b'1010101010', 7, CONVERT('café' USING latin1)),
             (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 8, NULL),
             (3, 0, -0.5, '', X'', '[]', '0001-01-01 00:00:00', '00:00:00', 0, 'a', '', b'0', 9, '')"
        ),
    )
    .await;
    run(
        &session,
        &conn,
        "INSERT INTO it_dump_src.bulk (txt) SELECT REPEAT('x', 1000) \
         FROM information_schema.COLUMNS a, information_schema.COLUMNS b LIMIT 3000",
    )
    .await;

    let dumped = mysql_dump::dump(pool, "it_dump_src", &path).await.unwrap();
    assert_eq!((dumped.tables, dumped.views, dumped.rows), (2, 2, 3003));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.matches("INSERT INTO `bulk`").count() >= 3,
        "3 MB of rows are split into INSERTs of about 1 MB"
    );
    assert!(
        text.find("VIEW `v_base`").unwrap() < text.find("VIEW `a_top`").unwrap(),
        "a view is created after the view it selects from"
    );
    assert!(
        !text.contains("`it_dump_src`"),
        "the dump must load into any database"
    );

    mysql_dump::restore(pool, "it_dump_dst", &path)
        .await
        .unwrap();
    // Values first: a differing checksum alone does not say which column changed.
    let select = |db: &str| {
        format!(
            "SELECT id, f, CAST(f AS DOUBLE), d, s, HEX(b), j, dt, tm, big, e, st, BIN(bits), g, hidden, HEX(latin) \
             FROM {db}.edge ORDER BY id"
        )
    };
    let original = run(&session, &conn, &select("it_dump_src")).await;
    assert_eq!(original.rows.len(), 3);
    assert_eq!(
        original.rows,
        run(&session, &conn, &select("it_dump_dst")).await.rows
    );
    assert_eq!(
        original.rows[1][14],
        json!(8),
        "the invisible column is kept"
    );
    assert_eq!(
        fingerprints(&session, &conn, "it_dump_src").await,
        fingerprints(&session, &conn, "it_dump_dst").await
    );
    assert_eq!(
        scalar(&session, &conn, "SELECT MAX(id) FROM it_dump_dst.bulk").await,
        scalar(&session, &conn, "SELECT MAX(id) FROM it_dump_src.bulk").await
    );

    for db in ["it_dump_src", "it_dump_dst"] {
        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
    }
    session.close().await;
}

#[tokio::test]
async fn mongo_round_trip() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mongodb, 37017, Some("root"), "dbique_it");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();

    let _ = session.execute(&conn, r#"{"drop": "it_docs"}"#, None).await;
    let inserted = run(
        &session,
        &conn,
        r#"{"insert": "it_docs", "documents": [
            {"_id": 1, "name": "a", "big": {"$numberLong": "9007199254740993"}},
            {"_id": 2, "name": "b", "tags": ["x", "y"], "at": {"$date": "2024-01-02T03:04:05Z"}}
        ]}"#,
    )
    .await;
    assert_eq!(inserted.affected, Some(2));

    let found = run(
        &session,
        &conn,
        r#"{"find": "it_docs", "filter": {}, "sort": {"_id": 1}}"#,
    )
    .await;
    assert_eq!(found.columns, ["_id", "name", "big", "tags", "at"]);
    assert!(!found.truncated);
    assert_eq!(
        mongo::table_rows(&found.columns, found.documents.as_deref().unwrap()),
        [
            vec![
                json!(1),
                json!("a"),
                json!("9007199254740993"),
                Value::Null,
                Value::Null
            ],
            vec![
                json!(2),
                json!("b"),
                Value::Null,
                json!(["x", "y"]),
                json!({ "$date": "2024-01-02T03:04:05Z" }),
            ],
        ]
    );
    // The document view gets canonical Extended JSON, so BSON types stay distinguishable.
    assert_eq!(
        found.documents,
        Some(vec![
            json!({
                "_id": { "$numberInt": "1" },
                "name": "a",
                "big": { "$numberLong": "9007199254740993" },
            }),
            json!({
                "_id": { "$numberInt": "2" },
                "name": "b",
                "tags": ["x", "y"],
                "at": { "$date": { "$numberLong": "1704164645000" } },
            }),
        ])
    );

    let grouped = run(
        &session,
        &conn,
        r#"{"aggregate": "it_docs", "pipeline": [{"$group": {"_id": null, "n": {"$sum": 1}}}], "cursor": {}}"#,
    )
    .await;
    assert_eq!(
        mongo::table_rows(&grouped.columns, grouped.documents.as_deref().unwrap())[0]
            [column(&grouped, "n")],
        json!(2)
    );

    let docs: Vec<String> = (10..1110).map(|i| format!(r#"{{"_id": {i}}}"#)).collect();
    run(
        &session,
        &conn,
        &format!(
            r#"{{"insert": "it_docs", "documents": [{}]}}"#,
            docs.join(",")
        ),
    )
    .await;
    let capped = run(&session, &conn, r#"{"find": "it_docs"}"#).await;
    assert!(capped.truncated);
    assert_eq!(capped.row_count(), ROW_LIMIT);

    // The shell's syntax gives the same documents as the command it stands for.
    let by_shell = run(&session, &conn, "db.it_docs.find()").await;
    assert_eq!(by_shell.documents, capped.documents);
    let err = session
        .execute(&conn, "this is not a query", None)
        .await
        .unwrap_err();
    assert!(matches!(err, dbique_lib::error::AppError::Invalid(_)));

    let dbs = session.list_objects(&conn, &[], None).await.unwrap();
    assert!(dbs.iter().any(|n| n.name == "dbique_it" && !n.leaf));
    let colls = session
        .list_objects(&conn, &["dbique_it".into()], None)
        .await
        .unwrap();
    let coll = colls.iter().find(|n| n.name == "it_docs").unwrap();
    assert_eq!(coll.kind, ObjectKind::Collection);
    assert_eq!(coll.path, ["dbique_it", "it_docs"]);

    let schema = session.schema_summary(&conn, None).await.unwrap();
    assert!(schema.contains("it_docs: _id"), "{schema}");
    assert!(!schema.contains("9007199254740993"));

    run(&session, &conn, r#"{"dropDatabase": 1}"#).await;
}

#[tokio::test]
async fn redis_round_trip() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let conn = conn(Kind::Redis, 36379, None, "2");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();

    run(&session, &conn, "FLUSHDB").await;
    let set = run(&session, &conn, r#"SET it:str "hello world""#).await;
    assert_eq!(set.rows, [[json!("OK")]]);
    let get = run(&session, &conn, "GET it:str").await;
    assert_eq!(get.columns, ["value"]);
    assert_eq!(get.rows, [[json!("hello world")]]);
    assert_eq!(
        run(&session, &conn, "GET it:missing").await.rows,
        [[Value::Null]]
    );

    let hset = run(&session, &conn, "HSET it:hash f1 v1 f2 'v 2'").await;
    assert_eq!(hset.rows, [[json!(2)]]);
    let mut hash = run(&session, &conn, "HGETALL it:hash").await;
    assert_eq!(hash.columns, ["key", "value"]);
    hash.rows.sort_by_key(|r| r[0].to_string());
    assert_eq!(
        hash.rows,
        [[json!("f1"), json!("v1")], [json!("f2"), json!("v 2")]]
    );

    run(&session, &conn, "RPUSH it:list a b c").await;
    let list = run(&session, &conn, "LRANGE it:list 0 -1").await;
    assert_eq!(list.rows, [[json!("a")], [json!("b")], [json!("c")]]);

    // The database argument selects per command without leaking into the next one.
    session
        .execute(&conn, "SET it:other 1", Some("3"))
        .await
        .unwrap();
    assert_eq!(
        run(&session, &conn, "GET it:other").await.rows,
        [[Value::Null]]
    );
    let other = session
        .execute(&conn, "GET it:other", Some("3"))
        .await
        .unwrap();
    assert_eq!(other.rows, [[json!("1")]]);
    session
        .execute(&conn, "DEL it:other", Some("3"))
        .await
        .unwrap();

    let err = session
        .execute(&conn, "NOSUCHCOMMAND", None)
        .await
        .unwrap_err();
    assert!(matches!(err, dbique_lib::error::AppError::Query(_)));

    let mut keys: Vec<(String, Option<String>)> = session
        .list_objects(&conn, &["2".into()], None)
        .await
        .unwrap()
        .into_iter()
        .map(|n| {
            assert_eq!(n.kind, ObjectKind::Key);
            assert_eq!(n.path, ["2", n.name.as_str()]);
            (n.name, n.meta)
        })
        .collect();
    keys.sort();
    let typed = |name: &str, kind: &str| (name.to_string(), Some(kind.to_string()));
    assert_eq!(
        keys,
        [
            typed("it:hash", "hash"),
            typed("it:list", "list"),
            typed("it:str", "string")
        ]
    );
    let names = |nodes: Vec<dbique_lib::db::ObjectNode>| {
        nodes.into_iter().map(|n| n.name).collect::<Vec<_>>()
    };
    let substring = session
        .list_objects(&conn, &["2".into()], Some("ash"))
        .await
        .unwrap();
    assert_eq!(names(substring), ["it:hash"]);
    let glob = session
        .list_objects(&conn, &["2".into()], Some("it:l*"))
        .await
        .unwrap();
    assert_eq!(names(glob), ["it:list"]);

    // Databases: every configured one, each with its key count.
    let dbs = session.list_objects(&conn, &[], None).await.unwrap();
    let db = |index: &str| dbs.iter().find(|n| n.path == [index]).unwrap();
    assert_eq!(db("0").name, "db0");
    assert_eq!(db("0").kind, ObjectKind::Database);
    assert!(db("0").meta.as_deref().unwrap().parse::<u64>().is_ok());
    assert_eq!(db("2").meta.as_deref(), Some("3"));
    assert!(dbs.len() >= 16);

    // db0 holds the dev seed (read only here): user:1..5 are hashes.
    let users = session
        .list_objects(&conn, &["0".into()], Some("user:*"))
        .await
        .unwrap();
    assert!(!users.is_empty());
    assert!(users.iter().all(|n| n.meta.as_deref() == Some("hash")));

    let args: Vec<String> = (0..KEY_LIMIT + 100)
        .map(|i| format!("it:k:{i} v"))
        .collect();
    run(&session, &conn, &format!("MSET {}", args.join(" "))).await;
    let listed = session
        .list_objects(&conn, &["2".into()], None)
        .await
        .unwrap();
    assert_eq!(listed.len(), KEY_LIMIT);

    run(&session, &conn, "FLUSHDB").await;
}

async fn edit(session: &Session, key: &str, edit: Value) -> Result<(), AppError> {
    let edit = serde_json::from_value(edit).unwrap();
    edit_key(session.redis().unwrap(), "2", key, edit).await
}

async fn create(session: &Session, key: &str, value: Value, ttl_ms: Option<i64>) {
    let value = serde_json::from_value(value).unwrap();
    create_key_items(
        session.redis().unwrap(),
        "2",
        key,
        std::slice::from_ref(&value),
        ttl_ms,
    )
    .await
    .unwrap();
}

/// Every page of a key, `count` at a time; also returns how many pages it took.
async fn pages(
    session: &Session,
    key: &str,
    count: usize,
    filter: Option<&str>,
) -> (Vec<KeyItem>, usize) {
    let (mut items, mut cursor, mut pages) = (Vec::new(), "0".to_string(), 0);
    loop {
        let page = key_page(session.redis().unwrap(), "2", key, &cursor, count, filter)
            .await
            .unwrap();
        pages += 1;
        items.extend(page.items);
        if page.done {
            return (items, pages);
        }
        cursor = page.cursor;
    }
}

fn values(items: &[KeyItem]) -> Vec<&str> {
    items.iter().map(|i| i.value.as_str()).collect()
}

#[tokio::test]
async fn redis_key_editing() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let conn = conn(Kind::Redis, 36379, None, "2");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let m = session.redis().unwrap();
    run(&session, &conn, "FLUSHDB").await;
    let invalid = |r: Result<(), AppError>| matches!(r, Err(AppError::Invalid(_)));
    let gone = |r: Result<(), AppError>| matches!(r, Err(AppError::NotFound(_)));

    // Hash: create, add, edit, rename, delete; paging and MATCH.
    create(
        &session,
        "it:h",
        json!({ "op": "hashSet", "field": "f1", "value": "v1" }),
        None,
    )
    .await;
    let again = serde_json::from_value(json!({ "op": "hashSet", "field": "x", "value": "y" }));
    assert!(invalid(
        create_key_items(m, "2", "it:h", &[again.unwrap()], None).await
    ));
    let info = key_info(m, "2", "it:h").await.unwrap();
    assert_eq!(
        (info.kind.as_str(), info.ttl_ms, info.size),
        ("hash", -1, Some(1))
    );
    edit(
        &session,
        "it:h",
        json!({ "op": "hashSet", "field": "f2", "value": "v2" }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(
            &session,
            "it:h",
            json!({ "op": "hashSet", "field": "f2", "value": "x" })
        )
        .await
    ));
    edit(
        &session,
        "it:h",
        json!({ "op": "hashSet", "field": "f2", "value": "v2b", "oldField": "f2" }),
    )
    .await
    .unwrap();
    edit(
        &session,
        "it:h",
        json!({ "op": "hashSet", "field": "f3", "value": "v3", "oldField": "f2" }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(
            &session,
            "it:h",
            json!({ "op": "hashSet", "field": "f1", "value": "x", "oldField": "f3" })
        )
        .await
    ));
    let mut hash: Vec<(Option<String>, String)> = pages(&session, "it:h", 200, None)
        .await
        .0
        .into_iter()
        .map(|i| (i.key, i.value))
        .collect();
    hash.sort();
    assert_eq!(
        hash,
        [
            (Some("f1".into()), "v1".into()),
            (Some("f3".into()), "v3".into())
        ]
    );
    edit(&session, "it:h", json!({ "op": "hashDel", "field": "f3" }))
        .await
        .unwrap();
    assert!(gone(
        edit(&session, "it:h", json!({ "op": "hashDel", "field": "f3" })).await
    ));
    // More than Redis 8's listpack limits (512), so the SCAN family really pages.
    let fields: Vec<String> = (0..1000).map(|i| format!("f{i} v")).collect();
    run(
        &session,
        &conn,
        &format!("HSET it:big {}", fields.join(" ")),
    )
    .await;
    let (all, n) = pages(&session, "it:big", 200, None).await;
    let mut names: Vec<String> = all.into_iter().filter_map(|i| i.key).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 1000);
    assert!(n > 1, "1000 fields in pages of 200 took {n} page(s)");
    let (matched, _) = pages(&session, "it:big", 200, Some("f1")).await;
    let mut matched: Vec<String> = matched.into_iter().filter_map(|i| i.key).collect();
    matched.sort();
    matched.dedup();
    // `*f1*`: f1, f10..f19 and f100..f199.
    assert_eq!(matched.len(), 111);
    assert!(matched.iter().all(|f| f.contains("f1")));

    // A binary value is shown lossily and refuses edits.
    run(&session, &conn, r#"HSET it:bin f "\xff\xfe""#).await;
    let (bin, _) = pages(&session, "it:bin", 10, None).await;
    assert!(bin[0].binary);
    assert!(invalid(
        edit(
            &session,
            "it:bin",
            json!({ "op": "hashSet", "field": "f", "value": "x", "oldField": "f" })
        )
        .await
    ));

    // List: push, set and remove by index (duplicates stay put), ranges.
    create(
        &session,
        "it:l",
        json!({ "op": "listPush", "value": "a", "head": false }),
        None,
    )
    .await;
    edit(
        &session,
        "it:l",
        json!({ "op": "listPush", "value": "b", "head": false }),
    )
    .await
    .unwrap();
    edit(
        &session,
        "it:l",
        json!({ "op": "listPush", "value": "a", "head": false }),
    )
    .await
    .unwrap();
    edit(
        &session,
        "it:l",
        json!({ "op": "listPush", "value": "z", "head": true }),
    )
    .await
    .unwrap();
    edit(
        &session,
        "it:l",
        json!({ "op": "listSet", "index": 0, "old": "z", "value": "y" }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(
            &session,
            "it:l",
            json!({ "op": "listSet", "index": 0, "old": "z", "value": "w" })
        )
        .await
    ));
    edit(
        &session,
        "it:l",
        json!({ "op": "listRem", "index": 3, "value": "a" }),
    )
    .await
    .unwrap();
    let (list, n) = pages(&session, "it:l", 2, None).await;
    assert_eq!(values(&list), ["y", "a", "b"]);
    assert_eq!(list[2].key.as_deref(), Some("2"));
    assert_eq!(n, 2);

    // Set: add, replace, remove; SSCAN paging.
    create(
        &session,
        "it:s",
        json!({ "op": "setAdd", "member": "a" }),
        None,
    )
    .await;
    assert!(invalid(
        edit(&session, "it:s", json!({ "op": "setAdd", "member": "a" })).await
    ));
    edit(&session, "it:s", json!({ "op": "setAdd", "member": "b" }))
        .await
        .unwrap();
    edit(
        &session,
        "it:s",
        json!({ "op": "setAdd", "member": "c", "oldMember": "b" }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(
            &session,
            "it:s",
            json!({ "op": "setAdd", "member": "a", "oldMember": "c" })
        )
        .await
    ));
    edit(&session, "it:s", json!({ "op": "setRem", "member": "a" }))
        .await
        .unwrap();
    assert_eq!(values(&pages(&session, "it:s", 10, None).await.0), ["c"]);
    let members: Vec<String> = (0..1000).map(|i| format!("m{i}")).collect();
    run(
        &session,
        &conn,
        &format!("SADD it:sbig {}", members.join(" ")),
    )
    .await;
    let (all, n) = pages(&session, "it:sbig", 200, None).await;
    let mut all: Vec<String> = all.into_iter().map(|i| i.value).collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 1000);
    assert!(n > 1);

    // Sorted set: score order by rank windows, score update, rename, ZSCAN with MATCH.
    create(
        &session,
        "it:z",
        json!({ "op": "zsetAdd", "member": "a", "score": "3" }),
        None,
    )
    .await;
    edit(
        &session,
        "it:z",
        json!({ "op": "zsetAdd", "member": "b", "score": "1" }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(
            &session,
            "it:z",
            json!({ "op": "zsetAdd", "member": "b", "score": "9" })
        )
        .await
    ));
    edit(
        &session,
        "it:z",
        json!({ "op": "zsetAdd", "member": "a", "score": "0.5", "oldMember": "a" }),
    )
    .await
    .unwrap();
    edit(
        &session,
        "it:z",
        json!({ "op": "zsetAdd", "member": "c", "score": "2", "oldMember": "b" }),
    )
    .await
    .unwrap();
    // Renaming onto a member that exists, or from one that is gone, changes nothing.
    assert!(invalid(
        edit(
            &session,
            "it:z",
            json!({ "op": "zsetAdd", "member": "a", "score": "7", "oldMember": "c" }),
        )
        .await
    ));
    assert!(gone(
        edit(
            &session,
            "it:z",
            json!({ "op": "zsetAdd", "member": "x", "score": "7", "oldMember": "nope" }),
        )
        .await
    ));
    // The server refuses these scores only when the rename runs, after it removed the old
    // member: they are refused before it starts, and `c` stays.
    for score in ["1e999", "1e-999"] {
        assert!(invalid(
            edit(
                &session,
                "it:z",
                json!({ "op": "zsetAdd", "member": "d", "score": score, "oldMember": "c" }),
            )
            .await
        ));
    }
    let (zset, _) = pages(&session, "it:z", 1, None).await;
    let scored: Vec<(&str, Option<&str>)> = zset
        .iter()
        .map(|i| (i.value.as_str(), i.score.as_deref()))
        .collect();
    assert_eq!(scored, [("a", Some("0.5")), ("c", Some("2"))]);
    edit(&session, "it:z", json!({ "op": "zsetRem", "member": "a" }))
        .await
        .unwrap();
    assert!(gone(
        edit(&session, "it:z", json!({ "op": "zsetRem", "member": "a" })).await
    ));
    let scores: Vec<String> = (0..1000).map(|i| format!("{i} m{i}")).collect();
    run(
        &session,
        &conn,
        &format!("ZADD it:zbig {}", scores.join(" ")),
    )
    .await;
    let (ranked, n) = pages(&session, "it:zbig", 300, None).await;
    assert_eq!((ranked.len(), n), (1000, 4));
    assert_eq!(ranked[999].score.as_deref(), Some("999"));
    let (matched, _) = pages(&session, "it:zbig", 200, Some("m29")).await;
    let mut matched = values(&matched);
    matched.sort();
    matched.dedup();
    assert_eq!(matched.len(), 11);

    // Stream: add with fields, page by exclusive id, delete.
    create(
        &session,
        "it:x",
        json!({ "op": "streamAdd", "fields": [["a", "1"]] }),
        None,
    )
    .await;
    edit(
        &session,
        "it:x",
        json!({ "op": "streamAdd", "id": "*", "fields": [["b", "2"], ["c", "3"]] }),
    )
    .await
    .unwrap();
    assert!(invalid(
        edit(&session, "it:x", json!({ "op": "streamAdd", "fields": [] })).await
    ));
    let (entries, n) = pages(&session, "it:x", 1, None).await;
    assert_eq!(values(&entries), [r#"{"a":"1"}"#, r#"{"b":"2","c":"3"}"#]);
    assert_eq!(n, 3);
    let first = entries[0].key.clone().unwrap();
    edit(&session, "it:x", json!({ "op": "streamDel", "id": first }))
        .await
        .unwrap();
    assert!(gone(
        edit(&session, "it:x", json!({ "op": "streamDel", "id": first })).await
    ));

    // String: TTL survives edits; persist and expire; binary and oversized values refuse edits.
    create(
        &session,
        "it:str",
        json!({ "op": "stringSet", "value": "hello" }),
        Some(60_000),
    )
    .await;
    edit(
        &session,
        "it:str",
        json!({ "op": "stringSet", "value": "world" }),
    )
    .await
    .unwrap();
    let info = key_info(m, "2", "it:str").await.unwrap();
    assert!(info.ttl_ms > 0 && info.ttl_ms <= 60_000);
    assert_eq!(info.size, Some(5));
    assert_eq!(
        values(&pages(&session, "it:str", 1, None).await.0),
        ["world"]
    );
    edit(&session, "it:str", json!({ "op": "persist" }))
        .await
        .unwrap();
    assert_eq!(key_info(m, "2", "it:str").await.unwrap().ttl_ms, -1);
    edit(
        &session,
        "it:str",
        json!({ "op": "expire", "ttlMs": 30_000 }),
    )
    .await
    .unwrap();
    assert!(key_info(m, "2", "it:str").await.unwrap().ttl_ms > 0);
    assert!(invalid(
        edit(&session, "it:str", json!({ "op": "expire", "ttlMs": 0 })).await
    ));
    run(&session, &conn, r#"SET it:strbin "a\xffb""#).await;
    assert!(pages(&session, "it:strbin", 1, None).await.0[0].binary);
    assert!(invalid(
        edit(
            &session,
            "it:strbin",
            json!({ "op": "stringSet", "value": "x" })
        )
        .await
    ));
    run(
        &session,
        &conn,
        &format!("SET it:strbig {}", "a".repeat(VALUE_CAP + 10)),
    )
    .await;
    let big = key_page(m, "2", "it:strbig", "0", 1, None).await.unwrap();
    assert!(big.truncated && big.done);
    assert_eq!(big.items[0].value.len(), VALUE_CAP);
    assert!(invalid(
        edit(
            &session,
            "it:strbig",
            json!({ "op": "stringSet", "value": "x" })
        )
        .await
    ));

    // JSON (built into Redis 8).
    create(
        &session,
        "it:j",
        json!({ "op": "jsonSet", "value": r#"{"a":1}"# }),
        None,
    )
    .await;
    assert!(invalid(
        edit(&session, "it:j", json!({ "op": "jsonSet", "value": "{" })).await
    ));
    edit(
        &session,
        "it:j",
        json!({ "op": "jsonSet", "value": r#"{"a":[1,2]}"# }),
    )
    .await
    .unwrap();
    let doc = &pages(&session, "it:j", 1, None).await.0[0].value;
    assert_eq!(
        serde_json::from_str::<Value>(doc).unwrap(),
        json!({ "a": [1, 2] })
    );

    // Rename refuses an existing name; delete, then the key is gone.
    let rename =
        |to: &'static str| dbique_lib::db::redis::tools::rename_key(m, "2", "it:str", to, false);
    assert!(invalid(rename("it:h").await));
    rename("it:str2").await.unwrap();
    assert!(matches!(
        key_info(m, "2", "it:str").await,
        Err(AppError::NotFound(_))
    ));
    edit(&session, "it:str2", json!({ "op": "delete" }))
        .await
        .unwrap();
    assert!(gone(
        edit(&session, "it:str2", json!({ "op": "delete" })).await
    ));
    assert!(matches!(
        key_page(m, "2", "it:str2", "0", 1, None).await,
        Err(AppError::NotFound(_))
    ));

    run(&session, &conn, "FLUSHDB").await;
}

/// Calls one MCP tool through the JSON-RPC dispatch. `Err` is the text of an `isError` result.
async fn tool(server: &mut Server, name: &str, args: Value) -> Result<String, String> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args },
    });
    let reply = server.handle(&request).await.unwrap();
    let result = &reply["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    if result["isError"] == json!(true) {
        Err(text)
    } else {
        Ok(text)
    }
}

fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l.trim() == line)
}

#[tokio::test]
async fn mcp_mysql_describes_schema() {
    if !enabled() {
        return;
    }
    // The default database is a system schema, so every call proves `database` overrides it.
    let mut server = Server::new(
        conn(Kind::Mysql, 33306, Some("root"), "mysql"),
        Some(PASSWORD.into()),
    );
    let shop = json!({ "database": "shop" });

    let dbs = tool(&mut server, "list_databases", json!({}))
        .await
        .unwrap();
    assert!(has_line(&dbs, "shop"), "{dbs}");
    for system in ["mysql", "sys", "information_schema", "performance_schema"] {
        assert!(!has_line(&dbs, system), "{dbs}");
    }

    let tables = tool(&mut server, "list_tables", shop.clone())
        .await
        .unwrap();
    assert!(
        tables
            .lines()
            .any(|l| l.starts_with("orders (BASE TABLE, ~")),
        "{tables}"
    );
    assert!(has_line(&tables, "v_order_summary (VIEW)"), "{tables}");

    let described = tool(
        &mut server,
        "describe_table",
        json!({ "database": "shop", "table": "orders" }),
    )
    .await
    .unwrap();
    for expected in [
        "shop.orders",
        "id bigint unsigned NOT NULL key=PRI auto_increment",
        "note text NULL",
        "total decimal(12,2) NOT NULL default=0.00",
        "PRIMARY (id) unique",
        "idx_orders_status (status, ordered_at)",
        "-> shop.users (id)",
    ] {
        assert!(
            described.contains(expected),
            "{expected:?} missing from:\n{described}"
        );
    }
    // Row data stays out: only the schema is read.
    assert!(!described.contains("선물 포장 요청"), "{described}");

    let missing = tool(
        &mut server,
        "describe_table",
        json!({ "database": "shop", "table": "no_such_table" }),
    )
    .await
    .unwrap_err();
    assert!(missing.contains("not found"), "{missing}");

    let mut no_default = Server::new(
        Connection {
            database: None,
            ..conn(Kind::Mysql, 33306, Some("root"), "")
        },
        Some(PASSWORD.into()),
    );
    let err = tool(&mut no_default, "list_tables", json!({}))
        .await
        .unwrap_err();
    assert!(err.contains("`database`"), "{err}");
}

#[tokio::test]
async fn mcp_mongo_describes_shape_not_values() {
    if !enabled() {
        return;
    }
    let mut server = Server::new(
        conn(Kind::Mongodb, 37017, Some("root"), "shop"),
        Some(PASSWORD.into()),
    );
    let dbs = tool(&mut server, "list_databases", json!({}))
        .await
        .unwrap();
    assert!(has_line(&dbs, "shop"), "{dbs}");
    let collections = tool(&mut server, "list_collections", json!({}))
        .await
        .unwrap();
    assert!(has_line(&collections, "users") && has_line(&collections, "orders"));

    let users = tool(
        &mut server,
        "describe_collection",
        json!({ "collection": "users" }),
    )
    .await
    .unwrap();
    for field in [
        "email: string 50/50",
        "profile.settings.lang: string",
        "tags[]: string",
        "guid: uuid",
        "userNo: long",
    ] {
        assert!(
            users.lines().any(|l| l.trim().starts_with(field)),
            "{field:?} missing from:\n{users}"
        );
    }
    assert!(
        has_line(&users, r#"email_1: { "email": 1 } unique"#),
        "{users}"
    );
    for value in ["user1@example.com", "김민준", "Alice"] {
        assert!(!users.contains(value), "{value} leaked:\n{users}");
    }

    let missing = tool(
        &mut server,
        "describe_collection",
        json!({ "collection": "no_such_collection" }),
    )
    .await;
    assert!(missing.is_err(), "{missing:?}");
}

#[tokio::test]
async fn mcp_redis_key_patterns_hide_key_names() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let conn = conn(Kind::Redis, 36379, None, "2");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    run(&session, &conn, "FLUSHDB").await;
    for command in [
        "HSET user:1 name secretvalue",
        "HSET user:2 name secretvalue",
        "SET session:ab12cd secretvalue",
        "SET app:config secretvalue",
        "SET a@b.com:cart secretvalue",
    ] {
        run(&session, &conn, command).await;
    }

    let mut server = Server::new(conn.clone(), Some(PASSWORD.into()));
    let patterns = tool(&mut server, "key_patterns", json!({})).await.unwrap();
    assert!(
        patterns.starts_with("db2: 5 keys sampled (all keys)"),
        "{patterns}"
    );
    // Patterns only one key has fold into `*:*`: they would still name that key.
    for line in ["user:* (hash, 2 keys)", "*:* (string, 3 keys)"] {
        assert!(
            has_line(&patterns, line),
            "{line:?} missing from:\n{patterns}"
        );
    }
    for leaked in [
        "user:1",
        "user:2",
        "ab12cd",
        "a@b.com",
        "secretvalue",
        "app:config",
        "session:",
        "cart",
    ] {
        assert!(!patterns.contains(leaked), "{leaked} leaked:\n{patterns}");
    }

    // An explicit database wins over the connection's, and the counts come from INFO.
    let dbs = tool(&mut server, "list_databases", json!({}))
        .await
        .unwrap();
    assert!(has_line(&dbs, "db2: 5 keys"), "{dbs}");
    let empty = tool(&mut server, "key_patterns", json!({ "database": "9" }))
        .await
        .unwrap();
    assert!(
        empty.starts_with("db9: 0 keys sampled (all keys)"),
        "{empty}"
    );
    let bad = tool(&mut server, "key_patterns", json!({ "database": "x" }))
        .await
        .unwrap_err();
    assert!(bad.contains("must be a number"), "{bad}");

    run(&session, &conn, "FLUSHDB").await;
}

#[test]
fn keyring_round_trip() {
    if !enabled() {
        return;
    }
    let secrets = Secrets::new("dbique-test");
    let account = Secrets::conn_account(&uuid_like());
    assert_eq!(secrets.get(&account).unwrap(), None);
    secrets.apply(&account, Some("s3cret")).unwrap();
    assert_eq!(secrets.get(&account).unwrap().as_deref(), Some("s3cret"));
    secrets.apply(&account, None).unwrap();
    assert_eq!(secrets.get(&account).unwrap().as_deref(), Some("s3cret"));
    secrets.apply(&account, Some("")).unwrap();
    assert_eq!(secrets.get(&account).unwrap(), None);
    secrets.delete(&account).unwrap();
}

fn uuid_like() -> String {
    format!(
        "it-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

// --- MongoDB tools ---

use dbique_lib::db::mongo::exec::Job;
use dbique_lib::db::mongo::tools as mt;
use mongodb::bson::{Bson, Document, doc};

async fn mt_session() -> (Session, Connection) {
    let conn = conn(Kind::Mongodb, 37017, Some("root"), "shop");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    (session, conn)
}

/// A database name no other test run uses.
fn mt_db(tag: &str) -> String {
    format!("it_mongo_tools_{tag}_{}", &uuid_like()[3..])
}

async fn mt_insert(client: &mongodb::Client, db: &str, coll: &str, docs: Vec<Document>) {
    client
        .database(db)
        .collection::<Document>(coll)
        .insert_many(docs)
        .await
        .unwrap();
}

/// Every document, ordered by `_id`.
async fn mt_all(client: &mongodb::Client, db: &str, coll: &str) -> Vec<Document> {
    let mut cursor = client
        .database(db)
        .collection::<Document>(coll)
        .find(doc! {})
        .sort(doc! { "_id": 1 })
        .await
        .unwrap();
    let mut out = Vec::new();
    while cursor.advance().await.unwrap() {
        out.push(cursor.deserialize_current().unwrap());
    }
    out
}

async fn mt_collections(client: &mongodb::Client, db: &str) -> Vec<String> {
    dbique_lib::db::mongo::list_collections(client, db)
        .await
        .unwrap()
        .items
}

fn mt_stat(stats: &mt::Stats, name: &str) -> f64 {
    stats
        .entries
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no stat {name} in {:?}", stats.entries))
        .1
}

fn mt_spec(keys: &str) -> mt::IndexSpec {
    mt::IndexSpec {
        keys: keys.into(),
        name: None,
        unique: false,
        sparse: false,
        ttl_seconds: None,
        partial_filter: None,
    }
}

#[tokio::test]
async fn mongo_tools_collection_lifecycle() {
    if !enabled() {
        return;
    }
    let (session, conn) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("life");

    // A database exists once it has a collection; bad names never reach the server.
    assert!(matches!(
        mt::create_database(client, "bad name", "c").await,
        Err(AppError::Invalid(_))
    ));
    mt::create_database(client, &db, "first").await.unwrap();
    let dbs = dbique_lib::db::mongo::list_databases(client).await.unwrap();
    assert!(dbs.contains(&db));

    // Capped, with a validator: the oldest documents go, a document without "msg" is refused.
    let options = mt::CollectionOptions {
        capped_size: Some(1 << 20),
        capped_max: Some(3),
        validator: Some(r#"{"$jsonSchema": {"required": ["msg"]}}"#.into()),
    };
    mt::create_collection(client, &db, "log", &options)
        .await
        .unwrap();
    for i in 0..4 {
        let insert =
            format!(r#"{{"insert": "log", "documents": [{{"_id": {i}, "msg": "m{i}"}}]}}"#);
        let done = session.execute(&conn, &insert, Some(&db)).await.unwrap();
        assert_eq!(done.affected, Some(1));
    }
    let refused = session
        .execute(
            &conn,
            r#"{"insert": "log", "documents": [{"x": 1}]}"#,
            Some(&db),
        )
        .await
        .unwrap_err();
    // The server answers a refused write with ok: 1 and writeErrors; that is a failure.
    assert!(
        refused.to_string().contains("failed validation"),
        "{refused}"
    );
    let kept = session
        .execute(&conn, r#"{"find": "log", "filter": {}}"#, Some(&db))
        .await
        .unwrap();
    assert_eq!(kept.row_count(), 3);

    let stats = mt::db_stats(client, &db).await.unwrap();
    assert_eq!(mt_stat(&stats, "collections"), 2.0);
    assert_eq!(mt_stat(&stats, "objects"), 3.0);
    let coll_stats = mt::collection_stats(client, &db, "log").await.unwrap();
    assert_eq!(mt_stat(&coll_stats, "count"), 3.0);
    assert!(mt_stat(&coll_stats, "storageSize") > 0.0);
    assert!(
        coll_stats
            .index_sizes
            .iter()
            .any(|(name, _)| name == "_id_")
    );

    // Rename moves the data; an existing name is never overwritten.
    mt::rename_collection(client, &db, "first", "second")
        .await
        .unwrap();
    assert_eq!(mt_collections(client, &db).await, ["log", "second"]);
    assert!(
        mt::rename_collection(client, &db, "second", "log")
            .await
            .is_err()
    );
    assert!(
        mt::rename_collection(client, &db, "second", "bad$name")
            .await
            .is_err()
    );

    // Duplicate: documents, indexes and the create-time options (capped, validator) come along.
    mt::create_index(client, &db, "log", &mt_spec(r#"{"msg": 1}"#))
        .await
        .unwrap();
    let copy = mt::duplicate_collection(client, &db, "log", "log_copy", &Job::default())
        .await
        .unwrap();
    assert_eq!((copy.documents, copy.indexes), (3, 1));
    let names: Vec<_> = mt::list_indexes(client, &db, "log_copy")
        .await
        .unwrap()
        .into_iter()
        .map(|ix| ix.name)
        .collect();
    assert_eq!(names, ["_id_", "msg_1"]);
    let validation = mt::get_validation(client, &db, "log_copy").await.unwrap();
    assert!(validation.validator.contains("required"), "{validation:?}");
    assert_eq!(
        mt_all(client, &db, "log_copy").await,
        mt_all(client, &db, "log").await
    );
    assert!(matches!(
        mt::duplicate_collection(client, &db, "log", "log_copy", &Job::default()).await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        mt::duplicate_collection(client, &db, "missing", "x", &Job::default()).await,
        Err(AppError::NotFound(_))
    ));
    // The failed attempts left nothing behind.
    assert_eq!(
        mt_collections(client, &db).await,
        ["log", "log_copy", "second"]
    );

    mt::drop_collection(client, &db, "log_copy").await.unwrap();
    assert_eq!(mt_collections(client, &db).await, ["log", "second"]);

    mt::drop_database(client, &db).await.unwrap();
    let dbs = dbique_lib::db::mongo::list_databases(client).await.unwrap();
    assert!(!dbs.contains(&db));
    for system in ["admin", "local", "config"] {
        assert!(matches!(
            mt::drop_database(client, system).await,
            Err(AppError::Invalid(_))
        ));
    }
}

#[tokio::test]
async fn mongo_tools_indexes_are_created_listed_and_dropped() {
    if !enabled() {
        return;
    }
    let (session, _) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("idx");
    let docs = (0..5)
        .map(|i| doc! { "email": format!("a{i}@x"), "a": i, "b": i % 2, "active": i % 2 == 0 })
        .collect();
    mt_insert(client, &db, "people", docs).await;

    let full = mt::IndexSpec {
        name: Some("by_email".into()),
        unique: true,
        partial_filter: Some(r#"{"active": true}"#.into()),
        ..mt_spec(r#"{"email": 1}"#)
    };
    assert_eq!(
        mt::create_index(client, &db, "people", &full)
            .await
            .unwrap(),
        "by_email"
    );
    let sparse = mt::IndexSpec {
        sparse: true,
        ..mt_spec(r#"{"a": 1, "b": -1}"#)
    };
    let compound = mt::create_index(client, &db, "people", &sparse)
        .await
        .unwrap();
    assert_eq!(compound, "a_1_b_-1");
    let ttl = mt::IndexSpec {
        ttl_seconds: Some(3600),
        ..mt_spec(r#"{"at": 1}"#)
    };
    mt::create_index(client, &db, "people", &ttl).await.unwrap();

    let listed = mt::list_indexes(client, &db, "people").await.unwrap();
    let get = |name: &str| listed.iter().find(|ix| ix.name == name).unwrap();
    assert!(get("_id_").unique);
    let by_email = get("by_email");
    assert!(by_email.unique && !by_email.sparse);
    assert!(get("a_1_b_-1").sparse);
    assert_eq!(by_email.partial_filter, Some(json!({ "active": true })));
    // Key order is kept.
    assert_eq!(
        serde_json::to_string(&get("a_1_b_-1").keys).unwrap(),
        r#"{"a":1,"b":-1}"#
    );
    assert_eq!(get("at_1").ttl_seconds, Some(3600));
    assert!(listed.iter().all(|ix| ix.size_bytes.is_some()));

    // Refusals: the _id index, bad specs, a unique index over duplicates.
    assert!(matches!(
        mt::drop_index(client, &db, "people", "_id_").await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        mt::create_index(client, &db, "people", &mt_spec(r#"{"a": true}"#)).await,
        Err(AppError::Invalid(_))
    ));
    let dup = mt::IndexSpec {
        unique: true,
        ..mt_spec(r#"{"b": 1}"#)
    };
    assert!(matches!(
        mt::create_index(client, &db, "people", &dup).await,
        Err(AppError::Query(_))
    ));

    mt::drop_index(client, &db, "people", "by_email")
        .await
        .unwrap();
    let names: Vec<_> = mt::list_indexes(client, &db, "people")
        .await
        .unwrap()
        .into_iter()
        .map(|ix| ix.name)
        .collect();
    assert_eq!(names, ["_id_", "a_1_b_-1", "at_1"]);

    mt::drop_database(client, &db).await.unwrap();
}

#[tokio::test]
async fn mongo_tools_schema_analysis_reports_paths_and_types_not_values() {
    if !enabled() {
        return;
    }
    let (session, _) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("schema");
    let docs: Vec<Document> = (0..20)
        .map(|i| {
            let mut d = doc! {
                "name": format!("secret-name-{i}"),
                "address": { "city": "secret-city", "geo": { "lat": 1.5 } },
                "tags": ["secret-tag"],
                "items": [{ "sku": "secret-sku" }],
                "mixed": if i % 2 == 0 { Bson::Int32(i) } else { Bson::String("x".into()) },
            };
            if i % 2 == 0 {
                d.insert("email", "secret@example.com");
            }
            d
        })
        .collect();
    mt_insert(client, &db, "users", docs).await;

    let schema = mt::schema_analysis(client, &db, "users", None)
        .await
        .unwrap();
    assert_eq!(schema.sampled, 20);
    assert!(!schema.truncated);
    let field = |path: &str| {
        schema
            .fields
            .iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("no {path}"))
    };
    assert_eq!(field("email").docs, 10);
    assert_eq!(field("name").docs, 20);
    assert_eq!(field("address.geo.lat").types, [("double", 20)]);
    assert_eq!(field("items[].sku").types, [("string", 20)]);
    let mut mixed = field("mixed").types.clone();
    mixed.sort();
    assert_eq!(mixed, [("int", 10), ("string", 10)]);
    assert_eq!(field("mixed").docs, 20);

    let small = mt::schema_analysis(client, &db, "users", Some(5))
        .await
        .unwrap();
    assert_eq!(small.sampled, 5);
    // More than the collection holds just samples all of it; zero is raised to one.
    let all = mt::schema_analysis(client, &db, "users", Some(9999))
        .await
        .unwrap();
    assert_eq!(all.sampled, 20);
    let one = mt::schema_analysis(client, &db, "users", Some(0))
        .await
        .unwrap();
    assert_eq!(one.sampled, 1);
    // A collection that does not exist has nothing to sample.
    let none = mt::schema_analysis(client, &db, "nothing", None)
        .await
        .unwrap();
    assert_eq!(none.sampled, 0);

    mt::drop_database(client, &db).await.unwrap();
}

#[tokio::test]
async fn mongo_tools_validation_rules_apply_and_clear() {
    if !enabled() {
        return;
    }
    let (session, conn) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("valid");
    mt::create_database(client, &db, "c").await.unwrap();

    let none = mt::get_validation(client, &db, "c").await.unwrap();
    assert_eq!(
        (
            none.validator.as_str(),
            none.level.as_str(),
            none.action.as_str()
        ),
        ("{}", "strict", "error")
    );

    let rules = mt::Validation {
        validator: r#"{"$jsonSchema": {"bsonType": "object", "required": ["name"]}}"#.into(),
        level: "strict".into(),
        action: "error".into(),
    };
    mt::set_validation(client, &db, "c", &rules).await.unwrap();
    let insert = |body: &str| format!(r#"{{"insert": "c", "documents": [{body}]}}"#);
    let bad = session
        .execute(&conn, &insert(r#"{"other": 1}"#), Some(&db))
        .await
        .unwrap_err();
    assert!(bad.to_string().contains("failed validation"), "{bad}");
    let good = session
        .execute(&conn, &insert(r#"{"name": "ok"}"#), Some(&db))
        .await
        .unwrap();
    assert_eq!(good.affected, Some(1));

    let shown = mt::get_validation(client, &db, "c").await.unwrap();
    assert!(shown.validator.contains("\"required\""), "{shown:?}");
    assert_eq!(
        (shown.level.as_str(), shown.action.as_str()),
        ("strict", "error")
    );

    // Warn lets the write through; an empty validator removes the rules.
    let warn = mt::Validation {
        action: "warn".into(),
        ..rules
    };
    mt::set_validation(client, &db, "c", &warn).await.unwrap();
    let allowed = session
        .execute(&conn, &insert(r#"{"other": 2}"#), Some(&db))
        .await
        .unwrap();
    assert_eq!(allowed.affected, Some(1));
    let cleared = mt::Validation {
        validator: "{}".into(),
        level: "off".into(),
        action: "error".into(),
    };
    mt::set_validation(client, &db, "c", &cleared)
        .await
        .unwrap();
    let shown = mt::get_validation(client, &db, "c").await.unwrap();
    assert_eq!(
        (shown.validator.as_str(), shown.level.as_str()),
        ("{}", "off")
    );

    let invalid = mt::Validation {
        level: "loud".into(),
        ..cleared
    };
    assert!(matches!(
        mt::set_validation(client, &db, "c", &invalid).await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        mt::get_validation(client, &db, "missing").await,
        Err(AppError::NotFound(_))
    ));

    mt::drop_database(client, &db).await.unwrap();
}

#[tokio::test]
async fn mongo_tools_server_status_users_and_operations() {
    if !enabled() {
        return;
    }
    let (session, conn) = mt_session().await;
    let client = session.mongo().unwrap();

    let status = mt::server_status(client).await.unwrap();
    assert!(!status.version.is_empty());
    assert!(status.uptime_secs > 0);
    assert!(
        status
            .connections
            .iter()
            .any(|(k, n)| k == "current" && *n > 0)
    );
    assert_eq!(status.opcounters.len(), 6);
    assert!(status.memory.iter().any(|(k, _)| k == "resident"));
    assert!(status.network.iter().any(|(k, _)| k == "bytesIn"));

    // Users: the root user lives in admin; a user made here shows its roles, never credentials.
    let admin = mt::users(client, "admin").await.unwrap();
    let root = admin.iter().find(|u| u.user == "root").unwrap();
    assert!(
        root.roles
            .iter()
            .any(|r| r.role == "root" && r.db == "admin")
    );
    let db = mt_db("users");
    mt::create_database(client, &db, "c").await.unwrap();
    let create = format!(
        r#"{{"createUser": "it_user", "pwd": "pw-12345-secret", "roles": [{{"role": "readWrite", "db": "{db}"}}]}}"#
    );
    session.execute(&conn, &create, Some(&db)).await.unwrap();
    let users = mt::users(client, &db).await.unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(
        (users[0].user.as_str(), users[0].db.as_str()),
        ("it_user", db.as_str())
    );
    assert_eq!(users[0].roles[0].role, "readWrite");
    assert!(!format!("{users:?}").contains("pw-12345"));

    // Operations: the listing never includes its own command; a long query shows up and can be killed.
    let ops = mt::current_ops(client, false).await.unwrap();
    assert!(ops.ops.iter().all(|op| !op.raw.contains("\"currentOp\"")));
    let everything = mt::current_ops(client, true).await.unwrap();
    assert!(everything.ops.len() >= ops.ops.len());

    mt_insert(client, &db, "c", vec![doc! { "n": 1 }]).await;
    let (slow_session, slow_conn) = mt_session().await;
    let slow_db = db.clone();
    let slow = tokio::spawn(async move {
        slow_session
            .execute(
                &slow_conn,
                r#"{"find": "c", "filter": {"$where": "sleep(20000) || true"}}"#,
                Some(&slow_db),
            )
            .await
    });
    let ns = format!("{db}.c");
    let mut found = None;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let listing = mt::current_ops(client, false).await.unwrap();
        found = listing
            .ops
            .into_iter()
            .find(|op| op.ns == ns && op.command.as_deref().is_some_and(|c| c.contains("$where")));
        if found.is_some() {
            break;
        }
    }
    let op = found.expect("the slow query never showed up in currentOp");
    assert!(op.active);
    mt::kill_op(client, op.opid.clone()).await.unwrap();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), slow)
        .await
        .expect("the killed query kept running")
        .unwrap();
    assert!(outcome.is_err(), "the killed query should fail");
    for bad in [json!(true), json!([1]), json!(null)] {
        assert!(matches!(
            mt::kill_op(client, bad).await,
            Err(AppError::Invalid(_))
        ));
    }

    mt::drop_database(client, &db).await.unwrap();
}

/// Documents with one value of every type that survives relaxed Extended JSON unchanged.
fn mt_rich_docs() -> Vec<Document> {
    use mongodb::bson::oid::ObjectId;
    (0..3)
        .map(|i| {
            doc! {
                "_id": ObjectId::parse_str(format!("65a1b2c3d4e5f60718293a4{i}")).unwrap(),
                "text": "a, \"quoted\"\nline",
                "int": i,
                "long": 5_000_000_000_i64 + i64::from(i),
                "double": 1.5,
                "whole": 2.0,
                "flag": true,
                "nothing": Bson::Null,
                "at": mongodb::bson::DateTime::from_millis(1_704_164_645_123),
                "dec": "1.25".parse::<mongodb::bson::Decimal128>().unwrap(),
                "list": [1, "x", { "k": Bson::Null }],
                "nested": { "deep": { "er": 1 } },
                "bin": Bson::Binary(mongodb::bson::Binary {
                    subtype: mongodb::bson::spec::BinarySubtype::Generic,
                    bytes: vec![0, 1, 2, 255],
                }),
                "re": Bson::RegularExpression(mongodb::bson::Regex {
                    pattern: "^a.*z$".into(),
                    options: "i".into(),
                }),
            }
        })
        .collect()
}

#[tokio::test]
async fn mongo_tools_json_export_and_import_round_trip() {
    use dbique_lib::db::mongo::tools::{ExportFormat, ImportFormat};
    if !enabled() {
        return;
    }
    let (session, _) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("json");
    let dir = tempfile::tempdir().unwrap();

    // 1203 documents: more than two import batches, plus the rich ones.
    let mut docs = mt_rich_docs();
    docs.extend((0..1200).map(|i| doc! { "_id": 1000 + i, "n": i }));
    mt_insert(client, &db, "src", docs).await;
    let original = mt_all(client, &db, "src").await;

    for (format, file, target) in [
        (ExportFormat::Json, "src.json", "from_json"),
        (ExportFormat::Jsonl, "src.jsonl", "from_jsonl"),
    ] {
        let path = dir.path().join(file);
        let report = mt::export_collection(client, &db, "src", format, &path, &Job::default())
            .await
            .unwrap();
        assert_eq!(report.documents, 1203);
        assert_eq!(report.bytes, std::fs::metadata(&path).unwrap().len());
        assert!(!dir.path().join(format!("{file}.dbique-part")).exists());

        let imported = mt::import_file(
            client,
            &db,
            target,
            ImportFormat::Json,
            &path,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!((imported.inserted, imported.skipped), (1203, 0));
        assert_eq!(mt_all(client, &db, target).await, original, "{file}");

        // Importing again hits every _id: all skipped, none lost or doubled.
        let again = mt::import_file(
            client,
            &db,
            target,
            ImportFormat::Json,
            &path,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!((again.inserted, again.skipped), (0, 1203));
        assert!(again.first_error.unwrap().contains("duplicate"));
        assert_eq!(mt_all(client, &db, target).await.len(), 1203);
    }
    // The array file is JSON; the lines file has one document per line.
    let array: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("src.json")).unwrap()).unwrap();
    assert_eq!(array.as_array().unwrap().len(), 1203);
    assert_eq!(
        array[0]["_id"],
        json!({ "$oid": "65a1b2c3d4e5f60718293a40" })
    );
    let lines = std::fs::read_to_string(dir.path().join("src.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 1203);

    // Files that are not importable fail with a reason and insert nothing.
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "[{\"a\": 1}, {\"a\": ").unwrap();
    let err = mt::import_file(
        client,
        &db,
        "from_bad",
        ImportFormat::Json,
        &bad,
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::Invalid(_)), "{err}");
    std::fs::write(&bad, "[1, 2]").unwrap();
    assert!(
        mt::import_file(
            client,
            &db,
            "from_bad",
            ImportFormat::Json,
            &bad,
            &Job::default()
        )
        .await
        .is_err()
    );
    let missing = dir.path().join("missing.json");
    assert!(matches!(
        mt::import_file(
            client,
            &db,
            "from_bad",
            ImportFormat::Json,
            &missing,
            &Job::default()
        )
        .await,
        Err(AppError::Invalid(_))
    ));
    assert!(
        mt_collections(client, &db)
            .await
            .iter()
            .all(|c| c != "from_bad")
    );

    // An empty collection exports as an empty array, and a failed export keeps the old file.
    mt::create_collection(client, &db, "empty", &mt::CollectionOptions::default())
        .await
        .unwrap();
    let empty = dir.path().join("empty.json");
    let report = mt::export_collection(
        client,
        &db,
        "empty",
        ExportFormat::Json,
        &empty,
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.documents, 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&empty).unwrap()).unwrap(),
        json!([])
    );
    let nowhere = dir.path().join("no-such-dir").join("x.json");
    assert!(
        mt::export_collection(
            client,
            &db,
            "src",
            ExportFormat::Json,
            &nowhere,
            &Job::default()
        )
        .await
        .is_err()
    );

    mt::drop_database(client, &db).await.unwrap();
}

#[tokio::test]
async fn mongo_tools_csv_export_and_import() {
    use dbique_lib::db::mongo::tools::{ExportFormat, ImportFormat};
    use mongodb::bson::oid::ObjectId;
    if !enabled() {
        return;
    }
    let (session, _) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("csv");
    let dir = tempfile::tempdir().unwrap();
    let id = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
    mt_insert(
        client,
        &db,
        "people",
        vec![
            doc! { "_id": id, "name": "Ann, \"A\"", "age": 31, "tags": ["a", "b"], "geo": { "lat": 1.5 } },
            // A field the first document does not have, a null, and a text that looks numeric.
            doc! { "_id": 2, "name": "Bob", "note": "line1\nline2", "gone": Bson::Null, "zip": "00123" },
        ],
    )
    .await;

    let path = dir.path().join("people.csv");
    let report = mt::export_collection(
        client,
        &db,
        "people",
        ExportFormat::Csv,
        &path,
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.documents, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(report.bytes, text.len() as u64);
    // The header is the union of top-level fields in first-seen order; nested values are JSON text.
    assert!(
        text.starts_with("_id,name,age,tags,geo,note,gone,zip\n"),
        "{text}"
    );
    assert!(
        text.contains(
            r#"65a1b2c3d4e5f60718293a4b,"Ann, ""A""",31,"[""a"",""b""]","{""lat"":1.5}",,,"#
        ),
        "{text}"
    );

    let imported = mt::import_file(
        client,
        &db,
        "again",
        ImportFormat::Csv,
        &path,
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!((imported.inserted, imported.skipped), (2, 0));
    let docs = mt_all(client, &db, "again").await;
    assert_eq!(docs.len(), 2);
    // The ObjectId _id, numbers, arrays and nested documents come back typed; empty cells are absent.
    let ann = docs
        .iter()
        .find(|d| d.get_str("name") == Ok("Ann, \"A\""))
        .unwrap();
    assert_eq!(ann.get("_id"), Some(&Bson::ObjectId(id)));
    assert_eq!(ann.get_i32("age"), Ok(31));
    assert_eq!(ann.get_array("tags").unwrap().len(), 2);
    assert_eq!(ann.get_document("geo").unwrap(), &doc! { "lat": 1.5 });
    assert!(!ann.contains_key("note"));
    let bob = docs
        .iter()
        .find(|d| d.get_str("name") == Ok("Bob"))
        .unwrap();
    assert_eq!(bob.get_str("note"), Ok("line1\nline2"));
    assert!(!bob.contains_key("gone"));
    // Leading zeros stay text; a plain integer _id (no ObjectId shape) becomes a number.
    assert_eq!(bob.get_str("zip"), Ok("00123"));
    assert_eq!(bob.get_i32("_id"), Ok(2));

    // Ragged rows are refused up front.
    let ragged = dir.path().join("ragged.csv");
    std::fs::write(&ragged, "a,b\n1,2,3\n").unwrap();
    assert!(matches!(
        mt::import_file(
            client,
            &db,
            "ragged",
            ImportFormat::Csv,
            &ragged,
            &Job::default()
        )
        .await,
        Err(AppError::Invalid(_))
    ));

    mt::drop_database(client, &db).await.unwrap();
}

#[tokio::test]
async fn mongo_tools_database_export_writes_every_collection() {
    if !enabled() {
        return;
    }
    let (session, conn) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("dbexp");
    let dir = tempfile::tempdir().unwrap();
    mt_insert(client, &db, "b", vec![doc! { "_id": 1 }, doc! { "_id": 2 }]).await;
    mt_insert(
        client,
        &db,
        "a",
        vec![doc! { "_id": "x", "at": mongodb::bson::DateTime::from_millis(0) }],
    )
    .await;
    mt::create_collection(client, &db, "empty", &mt::CollectionOptions::default())
        .await
        .unwrap();
    // Views are not data of their own and are left out.
    session
        .execute(
            &conn,
            r#"{"create": "v", "viewOn": "b", "pipeline": []}"#,
            Some(&db),
        )
        .await
        .unwrap();

    let path = dir.path().join("db.json");
    let report = mt::export_database(client, &db, &path, &Job::default())
        .await
        .unwrap();
    assert_eq!((report.collections, report.documents), (3, 3));
    assert_eq!(report.bytes, std::fs::metadata(&path).unwrap().len());
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["a", "b", "empty"]);
    assert_eq!(value["b"], json!([{ "_id": 1 }, { "_id": 2 }]));
    assert_eq!(
        value["a"][0]["at"],
        json!({ "$date": "1970-01-01T00:00:00Z" })
    );
    assert_eq!(value["empty"], json!([]));

    mt::drop_database(client, &db).await.unwrap();
}

/// The shapes the right-click menus generate (src/components/menus/mongoQuery.ts) must run
/// against a real server, not just parse.
#[tokio::test]
async fn mongo_tools_generated_queries_run_on_the_server() {
    if !enabled() {
        return;
    }
    let (session, conn) = mt_session().await;
    let client = session.mongo().unwrap();
    let db = mt_db("gen");
    let id = r#"{"$oid": "65a1b2c3d4e5f60718293a4b"}"#;
    mt_insert(
        client,
        &db,
        "users",
        vec![doc! {
            "_id": mongodb::bson::oid::ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap(),
            "name": "Ann", "age": 31, "big": 5_000_000_000_i64, "tags": ["x", "y"],
            "profile": { "level": 3 },
        }],
    )
    .await;
    let run = |query: String| {
        let (session, conn, db) = (&session, &conn, &db);
        async move { session.execute(conn, &query, Some(db)).await.unwrap() }
    };

    // Field menu: filter by value, exclude, exists, type, sort, array element paths.
    for (filter, expected) in [
        (r#"{"profile.level": {"$numberInt": "3"}}"#, 1),
        (r#"{"name": {"$ne": "Ann"}}"#, 0),
        (r#"{"tags.0": {"$exists": true}}"#, 1),
        (r#"{"age": {"$type": "int"}}"#, 1),
        (r#"{"big": {"$type": "long"}}"#, 1),
        (r#"{"_id": {"$type": "objectId"}}"#, 1),
        (r#"{"tags.1": "y"}"#, 1),
    ] {
        let found = run(format!(
            r#"{{"find": "users", "filter": {filter}, "limit": 100}}"#
        ))
        .await;
        assert_eq!(found.row_count(), expected, "{filter}");
    }
    let sorted =
        run(r#"{"find": "users", "filter": {}, "sort": {"age": -1}, "limit": 100}"#.into()).await;
    assert_eq!(sorted.row_count(), 1);
    let agg = run(r#"{"aggregate": "users", "pipeline": [{"$match": {}}, {"$sort": {"age": 1}}], "cursor": {}}"#.into()).await;
    assert_eq!(agg.row_count(), 1);

    // Follow ObjectId, then the editor statements by _id.
    let followed = run(format!(
        r#"{{"find": "users", "filter": {{"_id": {id}}}, "limit": 100}}"#
    ))
    .await;
    assert_eq!(followed.row_count(), 1);
    let updated = run(format!(
        r#"{{"update": "users", "updates": [{{"q": {{"_id": {id}}}, "u": {{"$set": {{"name": "Zed", "age": {{"$numberInt": "40"}}, "big": {{"$numberLong": "5000000001"}}, "profile": {{"level": {{"$numberInt": "4"}}}}}}}}}}]}}"#
    ))
    .await;
    assert_eq!(updated.affected, Some(1));
    let replaced = run(format!(
        r#"{{"update": "users", "updates": [{{"q": {{"_id": {id}}}, "u": {{"_id": {id}, "name": "Replaced", "age": {{"$numberInt": "1"}}}}}}]}}"#
    ))
    .await;
    assert_eq!(replaced.affected, Some(1));
    let copy = run(
        r#"{"insert": "users", "documents": [{"name": "Replaced", "age": {"$numberInt": "1"}}]}"#
            .into(),
    )
    .await;
    assert_eq!(copy.affected, Some(1));
    let docs = mt_all(client, &db, "users").await;
    assert_eq!(docs.len(), 2);
    assert!(
        docs.iter()
            .all(|d| d.get_str("name") == Ok("Replaced") && !d.contains_key("big"))
    );
    let deleted = run(format!(
        r#"{{"delete": "users", "deletes": [{{"q": {{"_id": {id}}}, "limit": 1}}]}}"#
    ))
    .await;
    assert_eq!(deleted.affected, Some(1));
    assert_eq!(mt_all(client, &db, "users").await.len(), 1);

    // Templates run unedited without touching data: they match field "field" = "value".
    for template in [
        r#"{"update": "users", "updates": [{"q": {"field": "value"}, "u": {"$set": {"field": "new value"}}, "multi": true}]}"#,
        r#"{"delete": "users", "deletes": [{"q": {"field": "value"}, "limit": 0}]}"#,
    ] {
        assert_eq!(run(template.into()).await.affected, Some(0));
    }
    assert_eq!(mt_all(client, &db, "users").await.len(), 1);
    let tpl = run(r#"{"aggregate": "users", "pipeline": [{"$match": {}}, {"$group": {"_id": "$field", "count": {"$sum": 1}}}, {"$sort": {"count": -1}}], "cursor": {}}"#.into()).await;
    assert_eq!(tpl.row_count(), 1);
    let find = run(
        r#"{"find": "users", "filter": {}, "projection": {}, "sort": {"_id": -1}, "limit": 100}"#
            .into(),
    )
    .await;
    assert_eq!(find.row_count(), 1);

    mt::drop_database(client, &db).await.unwrap();
}

// --- Redis tools ---
//
// Database 14 holds the source keys (prefix `it:redis_tools:`), 12 the import target, 13 the
// copy/move target and 11 the FLUSHDB victim. Each test cleans up its own prefix.

use dbique_lib::db::redis::tools;
use redis::aio::ConnectionManager;
use std::collections::{BTreeMap, BTreeSet, HashMap};

async fn tools_session(db: &str) -> (Session, Connection) {
    let conn = conn(Kind::Redis, 36379, None, db);
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    (session, conn)
}

fn command(parts: &[&[u8]]) -> redis::Cmd {
    let mut cmd = redis::Cmd::new();
    for part in parts {
        cmd.arg(*part);
    }
    cmd
}

/// One raw command on `db`, arguments as bytes.
async fn try_ask<T: redis::FromRedisValue>(
    m: &ConnectionManager,
    db: u32,
    args: &[&[u8]],
) -> redis::RedisResult<T> {
    let mut pipe = redis::pipe();
    pipe.cmd("SELECT").arg(db).ignore();
    pipe.add_command(command(args));
    let (value,): (T,) = pipe.query_async(&mut m.clone()).await?;
    Ok(value)
}

async fn ask<T: redis::FromRedisValue>(m: &ConnectionManager, db: u32, args: &[&[u8]]) -> T {
    try_ask(m, db, args).await.unwrap_or_else(|e| {
        panic!(
            "{:?}: {e}",
            args.iter()
                .map(|a| String::from_utf8_lossy(a))
                .collect::<Vec<_>>()
        )
    })
}

/// Runs commands in pipelines of 500.
async fn run_all(m: &ConnectionManager, db: u32, commands: Vec<redis::Cmd>) {
    for chunk in commands.chunks(500) {
        let mut pipe = redis::pipe();
        pipe.cmd("SELECT").arg(db).ignore();
        for cmd in chunk {
            pipe.add_command(cmd.clone()).ignore();
        }
        pipe.query_async::<()>(&mut m.clone()).await.unwrap();
    }
}

/// `<prefix><i>` = i for i in 0..count.
async fn seed_strings(m: &ConnectionManager, db: u32, prefix: &str, count: usize) {
    let commands = (0..count)
        .map(|i| {
            command(&[
                b"SET",
                format!("{prefix}{i}").as_bytes(),
                i.to_string().as_bytes(),
            ])
        })
        .collect();
    run_all(m, db, commands).await;
}

async fn wipe(m: &ConnectionManager, db: &str, prefix: &str) {
    tools::delete_keys(m, db, prefix).await.unwrap();
}

/// A key's whole content in a form that compares equal across databases.
#[derive(Debug, PartialEq)]
enum Snap {
    Bytes(Vec<u8>),
    Map(BTreeMap<Vec<u8>, Vec<u8>>),
    List(Vec<Vec<u8>>),
    Set(BTreeSet<Vec<u8>>),
    Zset(Vec<(Vec<u8>, f64)>),
    Stream(redis::Value),
}

async fn snapshot(m: &ConnectionManager, db: u32, key: &str) -> Snap {
    let k = key.as_bytes();
    let kind: String = ask(m, db, &[b"TYPE", k]).await;
    match kind.as_str() {
        "string" => Snap::Bytes(ask(m, db, &[b"GET", k]).await),
        "ReJSON-RL" => Snap::Bytes(ask(m, db, &[b"JSON.GET", k]).await),
        "hash" => Snap::Map(ask(m, db, &[b"HGETALL", k]).await),
        "list" => Snap::List(ask(m, db, &[b"LRANGE", k, b"0", b"-1"]).await),
        "set" => Snap::Set(ask(m, db, &[b"SMEMBERS", k]).await),
        "zset" => Snap::Zset(ask(m, db, &[b"ZRANGE", k, b"0", b"-1", b"WITHSCORES"]).await),
        "stream" => Snap::Stream(ask(m, db, &[b"XRANGE", k, b"-", b"+"]).await),
        other => panic!("{key} is a {other}"),
    }
}

/// Awkward but valid keys of every type under `prefix` in db 14; returns their names.
async fn seed_every_type(m: &ConnectionManager, prefix: &str) -> Vec<String> {
    let k = |name: &str| format!("{prefix}{name}");
    let mut names: Vec<String> = [
        "str", "bin", "empty", "big", "hash", "bighash", "list", "set", "zset", "stream",
    ]
    .iter()
    .map(|n| k(n))
    .collect();
    let mut cmds = vec![
        command(&[
            b"SET",
            k("str").as_bytes(),
            "hello \"한글\" \n tab\t".as_bytes(),
            b"PX",
            b"100000",
        ]),
        command(&[
            b"SET",
            k("bin").as_bytes(),
            &[0, 255, 1, 2, 0x80, 0xc3, 0x28],
        ]),
        command(&[b"SET", k("empty").as_bytes(), b""]),
        // 1.5 MiB of 3-byte characters: the chunk edges fall inside characters.
        command(&[b"SET", k("big").as_bytes(), "가".repeat(524_288).as_bytes()]),
        command(&[
            b"HSET",
            k("hash").as_bytes(),
            b"f 1",
            b"v \"1\"",
            &[0xff, 0x00],
            &[1, 2, 3],
            "필드".as_bytes(),
            "값".as_bytes(),
        ]),
        command(&[b"SADD", k("set").as_bytes(), &[0xfe, 0xff]]),
        command(&[
            b"ZADD",
            k("zset").as_bytes(),
            b"inf",
            b"top",
            b"-inf",
            b"bottom",
        ]),
        command(&[
            b"XADD",
            k("stream").as_bytes(),
            b"1-1",
            b"a",
            b"1",
            b"b",
            b"two words",
        ]),
        command(&[
            b"XADD",
            k("stream").as_bytes(),
            b"2-1",
            b"c",
            "세".as_bytes(),
        ]),
        command(&[b"XADD", k("stream").as_bytes(), b"2-2", b"a", b"3"]),
    ];
    for i in 0..700 {
        cmds.push(command(&[
            b"HSET",
            k("bighash").as_bytes(),
            format!("field{i}").as_bytes(),
            format!("value{i}").as_bytes(),
        ]));
        cmds.push(command(&[
            b"SADD",
            k("set").as_bytes(),
            format!("member{i}").as_bytes(),
        ]));
    }
    for i in 0..1200 {
        cmds.push(command(&[
            b"RPUSH",
            k("list").as_bytes(),
            format!("item {i}").as_bytes(),
        ]));
    }
    for i in 0..600 {
        cmds.push(command(&[
            b"ZADD",
            k("zset").as_bytes(),
            format!("{i}.5").as_bytes(),
            format!("z{i}").as_bytes(),
        ]));
    }
    run_all(m, 14, cmds).await;
    // The JSON module ships with Redis 8; older servers skip this key.
    let json = r#"{"a":[1,2,{"b":null}],"big":12345678901234567890,"s":"한글"}"#.as_bytes();
    if try_ask::<redis::Value>(m, 14, &[b"JSON.SET", k("json").as_bytes(), b"$", json])
        .await
        .is_ok()
    {
        names.push(k("json"));
    }
    names
}

/// Dedicated connections the server sees with this CLIENT LIST flag (P: pub/sub, O: monitor).
async fn flagged(m: &ConnectionManager, flag: char) -> usize {
    let page = tools::clients(m).await.unwrap();
    page.clients
        .iter()
        .filter(|c| c.flags.contains(flag))
        .count()
}

/// Waits (up to 5 s) until the server has closed every dedicated connection with `flag`.
async fn none_flagged(m: &ConnectionManager, flag: char) {
    for _ in 0..50 {
        if flagged(m, flag).await == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("a dedicated connection with flag {flag} is still open");
}

/// Polls until `done` accepts the lines gathered so far (up to 10 s).
async fn collect(
    stream: &str,
    done: impl Fn(&[tools::streams::StreamLine], Option<&tools::streams::StopReason>) -> bool,
) -> (
    Vec<tools::streams::StreamLine>,
    Option<tools::streams::StopReason>,
) {
    let (mut lines, mut since) = (Vec::new(), 0);
    for _ in 0..100 {
        let poll = tools::streams::poll_stream(stream, since).unwrap();
        since = poll.next;
        lines.extend(poll.lines);
        if done(&lines, poll.stopped.as_ref()) {
            return (lines, poll.stopped);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the stream did not deliver in time: {} lines", lines.len());
}

#[tokio::test]
async fn redis_tools_info_slowlog_clients() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, _) = tools_session("14").await;
    let m = session.redis().unwrap();

    let info = tools::info(m).await.unwrap();
    let entry = |section: &str, key: &str| {
        info.iter()
            .find(|s| s.name == section)
            .and_then(|s| s.entries.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.clone())
    };
    assert!(entry("Server", "redis_version").is_some_and(|v| v.contains('.')));
    assert!(entry("Server", "uptime_in_seconds").is_some_and(|v| v.parse::<u64>().is_ok()));
    assert!(entry("Clients", "connected_clients").is_some());
    assert!(entry("Memory", "used_memory_human").is_some());
    assert!(entry("Stats", "instantaneous_ops_per_sec").is_some());
    assert!(entry("Replication", "role").is_some());
    assert!(info.iter().any(|s| s.name == "Keyspace"));

    // A genuinely slow command (a Lua busy loop) with awkward text, logged at a 5 ms threshold
    // and read back; logging every command would bury it under the other tests' traffic.
    let config: HashMap<String, String> =
        ask(m, 0, &[b"CONFIG", b"GET", b"slowlog-log-slower-than"]).await;
    let threshold = config["slowlog-log-slower-than"].clone();
    let set_threshold = |micros: String| async move {
        ask::<redis::Value>(
            m,
            0,
            &[
                b"CONFIG",
                b"SET",
                b"slowlog-log-slower-than",
                micros.as_bytes(),
            ],
        )
        .await;
    };
    set_threshold("5000".into()).await;
    let script = "-- it:redis_tools:slow \"q\" 한글\nfor i=1,8000000 do end";
    ask::<redis::Value>(m, 0, &[b"EVAL", script.as_bytes(), b"0"]).await;
    set_threshold(threshold).await;
    let page = tools::slowlog(m).await.unwrap();
    let ours = page
        .entries
        .iter()
        .find(|e| e.command.contains("it:redis_tools:slow"))
        .unwrap_or_else(|| panic!("no slowlog entry in {:?}", page.entries));
    assert!(
        ours.command.starts_with("EVAL -- it:redis_tools:slow"),
        "{ours:?}"
    );
    assert!(ours.command.ends_with(" 0"), "{ours:?}");
    assert!(
        ours.at_secs > 1_600_000_000 && ours.micros >= 5000,
        "{ours:?}"
    );
    assert!(ours.client.contains(':'), "{ours:?}");
    assert!(page.total >= page.entries.len() as u64);
    tools::slowlog_reset(m).await.unwrap();
    let after = tools::slowlog(m).await.unwrap();
    assert!(
        !after
            .entries
            .iter()
            .any(|e| e.command.contains("it:redis_tools:slow"))
    );

    // CLIENT LIST: our own connection is listed, and another one can be killed by id.
    let page = tools::clients(m).await.unwrap();
    let own = page.current_id.expect("CLIENT ID");
    let me = page
        .clients
        .iter()
        .find(|c| c.id == own)
        .expect("own client");
    assert!(me.addr.contains(':') && me.age_secs < 3600);
    let other =
        dbique_lib::db::redis::connect(&conn(Kind::Redis, 36379, None, "14"), Some(PASSWORD))
            .await
            .unwrap();
    let other_id: u64 = ask(&other, 0, &[b"CLIENT", b"ID"]).await;
    ask::<redis::Value>(
        &other,
        0,
        &[b"CLIENT", b"SETNAME", b"it-redis-tools-victim"],
    )
    .await;
    let page = tools::clients(m).await.unwrap();
    let victim = page
        .clients
        .iter()
        .find(|c| c.id == other_id)
        .expect("victim");
    assert_eq!(victim.name, "it-redis-tools-victim");
    assert_eq!(tools::kill_client(m, other_id).await.unwrap(), 1);
    let page = tools::clients(m).await.unwrap();
    assert!(page.clients.iter().all(|c| c.id != other_id));
    assert_eq!(tools::kill_client(m, other_id).await.unwrap(), 0);
}

#[tokio::test]
async fn redis_tools_pubsub_and_monitor() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, c) = tools_session("14").await;
    let m = session.redis().unwrap();
    none_flagged(m, 'P').await;
    none_flagged(m, 'O').await;

    // SUBSCRIBE and PSUBSCRIBE on a dedicated connection.
    let start = tools::streams::start_subscribe(
        &c,
        Some(PASSWORD),
        &["it:redis_tools:chan".to_string()],
        &["it:redis_tools:pat:*".to_string()],
    )
    .await
    .unwrap();
    assert_eq!(start.max_lines, 1000);
    assert_eq!(flagged(m, 'P').await, 1);
    let channels = tools::pubsub_channels(m, Some("it:redis_tools:*"))
        .await
        .unwrap();
    assert_eq!(channels.channels.len(), 1);
    assert_eq!(channels.channels[0].name, "it:redis_tools:chan");
    assert_eq!(channels.channels[0].subscribers, 1);
    assert!(channels.patterns >= 1);
    assert_eq!(
        tools::publish(m, "it:redis_tools:chan", "hello 한글")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        tools::publish(m, "it:redis_tools:pat:x", "via pattern")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        tools::publish(m, "it:redis_tools:nobody", "x")
            .await
            .unwrap(),
        0
    );
    let (lines, stopped) = collect(&start.stream, |l, _| l.len() >= 2).await;
    assert!(stopped.is_none());
    assert_eq!(lines[0].channel.as_deref(), Some("it:redis_tools:chan"));
    assert_eq!(lines[0].pattern, None);
    assert_eq!(lines[0].text, "hello 한글");
    assert_eq!(lines[1].channel.as_deref(), Some("it:redis_tools:pat:x"));
    assert_eq!(lines[1].pattern.as_deref(), Some("it:redis_tools:pat:*"));
    assert!(lines[1].seq > lines[0].seq);
    // Reading from `next` gets nothing twice.
    let again = tools::streams::poll_stream(&start.stream, 2).unwrap();
    assert!(again.lines.is_empty() && again.dropped == 0);

    tools::streams::stop_stream(&start.stream).await;
    assert!(matches!(
        tools::streams::poll_stream(&start.stream, 0),
        Err(AppError::NotFound(_))
    ));
    none_flagged(m, 'P').await;
    // Stopping twice, or an unknown id, is harmless.
    tools::streams::stop_stream(&start.stream).await;
    tools::streams::stop_stream("no-such-stream").await;
    assert!(matches!(
        tools::streams::start_subscribe(&c, Some(PASSWORD), &[], &[]).await,
        Err(AppError::Invalid(_))
    ));

    // MONITOR sees commands from other connections, and ends by itself at its line cap.
    let start = tools::streams::start_monitor(&c, Some(PASSWORD))
        .await
        .unwrap();
    assert_eq!((start.max_lines, start.max_seconds), (5000, 30));
    assert_eq!(flagged(m, 'O').await, 1);
    ask::<redis::Value>(m, 14, &[b"SET", b"it:redis_tools:mon", b"1"]).await;
    let (lines, _) = collect(&start.stream, |l, _| {
        l.iter().any(|l| l.text.contains("it:redis_tools:mon"))
    })
    .await;
    let seen = lines
        .iter()
        .find(|l| l.text.contains("it:redis_tools:mon"))
        .unwrap();
    assert!(
        seen.text.contains("\"SET\"") && seen.text.contains("[14 "),
        "{}",
        seen.text
    );
    run_all(m, 14, vec![command(&[b"PING"]); 5200]).await;
    let (lines, stopped) = collect(&start.stream, |_, s| s.is_some()).await;
    assert_eq!(
        stopped,
        Some(tools::streams::StopReason::LineLimit { lines: 5000 })
    );
    assert!(lines.len() <= 5000);
    tools::streams::stop_stream(&start.stream).await;
    none_flagged(m, 'O').await;
    ask::<i64>(m, 14, &[b"DEL", b"it:redis_tools:mon"]).await;
}

/// A stream nobody reads ends itself, so a closed webview leaves no connection behind.
#[tokio::test]
async fn redis_tools_stream_stops_when_unread() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, c) = tools_session("14").await;
    let m = session.redis().unwrap();
    none_flagged(m, 'P').await;
    let channels = ["it:redis_tools:idle".to_string()];
    let start = tools::streams::start_subscribe(&c, Some(PASSWORD), &channels, &[])
        .await
        .unwrap();
    assert_eq!(flagged(m, 'P').await, 1);
    tokio::time::sleep(std::time::Duration::from_secs(17)).await;
    none_flagged(m, 'P').await;
    let poll = tools::streams::poll_stream(&start.stream, 0).unwrap();
    assert_eq!(poll.stopped, Some(tools::streams::StopReason::Idle));
    tools::streams::stop_stream(&start.stream).await;
}

#[tokio::test]
async fn redis_tools_export_import() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, _) = tools_session("14").await;
    let m = session.redis().unwrap();
    let prefix = "it:redis_tools:ex:";
    wipe(m, "14", prefix).await;
    wipe(m, "12", prefix).await;
    let names = seed_every_type(m, prefix).await;
    let dir = tempfile::tempdir().unwrap();

    let file = dir.path().join("all.jsonl");
    let report = tools::transfer::export_keys(m, "14", prefix, &file)
        .await
        .unwrap();
    assert_eq!(report.keys as usize, names.len());
    assert_eq!((report.skipped, report.complete), (0, true));
    assert_eq!(report.path, file.display().to_string());
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(report.bytes as usize, text.len());
    assert!(text.lines().next().unwrap().contains("dbique-redis-jsonl"));
    assert!(
        text.contains("\"cont\":true"),
        "a 1200-element list is split over lines"
    );
    assert!(text.contains("{\"hex\":\""), "binary data is hex");

    // Every type comes out of the file equal, in another database.
    let imported = tools::transfer::import_keys(m, "12", &file, false)
        .await
        .unwrap();
    assert_eq!(
        (
            imported.keys as usize,
            imported.written as usize,
            imported.existing,
            imported.failed
        ),
        (names.len(), names.len(), 0, 0),
        "{:?}",
        imported.errors
    );
    for name in &names {
        assert_eq!(
            snapshot(m, 14, name).await,
            snapshot(m, 12, name).await,
            "{name}"
        );
    }
    let str_ttl: i64 = ask(m, 12, &[b"PTTL", format!("{prefix}str").as_bytes()]).await;
    assert!((1..=100_000).contains(&str_ttl), "{str_ttl}");
    assert_eq!(
        ask::<i64>(m, 12, &[b"PTTL", format!("{prefix}hash").as_bytes()]).await,
        -1
    );

    // Existing keys: skipped by default, replaced on request (even by another type).
    let again = tools::transfer::import_keys(m, "12", &file, false)
        .await
        .unwrap();
    assert_eq!((again.existing as usize, again.written), (names.len(), 0));
    let (list, hash) = (format!("{prefix}list"), format!("{prefix}hash"));
    ask::<redis::Value>(m, 12, &[b"SET", hash.as_bytes(), b"changed"]).await;
    ask::<redis::Value>(m, 12, &[b"RPUSH", list.as_bytes(), b"extra"]).await;
    let kept = tools::transfer::import_keys(m, "12", &file, false)
        .await
        .unwrap();
    assert_eq!(kept.written, 0);
    assert_eq!(
        snapshot(m, 12, &hash).await,
        Snap::Bytes(b"changed".to_vec())
    );
    let replaced = tools::transfer::import_keys(m, "12", &file, true)
        .await
        .unwrap();
    assert_eq!(
        (
            replaced.written as usize,
            replaced.existing,
            replaced.failed
        ),
        (names.len(), 0, 0)
    );
    for name in &names {
        assert_eq!(
            snapshot(m, 14, name).await,
            snapshot(m, 12, name).await,
            "{name}"
        );
    }

    // Only the keys under a prefix.
    let part = dir.path().join("list.jsonl");
    let only = tools::transfer::export_keys(m, "14", &format!("{prefix}li"), &part)
        .await
        .unwrap();
    assert_eq!((only.keys, only.skipped), (1, 0));
    assert!(std::fs::read_to_string(&part).unwrap().contains(&list));

    // Files that are not exports are refused; bad lines are counted and the rest still loads.
    let bad = dir.path().join("bad.jsonl");
    std::fs::write(&bad, "{\"hello\": 1}\n").unwrap();
    assert!(matches!(
        tools::transfer::import_keys(m, "12", &bad, false).await,
        Err(AppError::Invalid(_))
    ));
    std::fs::write(&bad, "").unwrap();
    assert!(matches!(
        tools::transfer::import_keys(m, "12", &bad, false).await,
        Err(AppError::Invalid(_))
    ));
    let header = std::fs::read_to_string(&file)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_string();
    let good = format!(r#"{{"key":"{prefix}ok","type":"set","ttlMs":null,"value":["a","b"]}}"#);
    let broken = [
        header.as_str(),
        "not json",
        &format!(r#"{{"key":"{prefix}nope","type":"MBbloom--","ttlMs":null,"value":[]}}"#),
        &format!(r#"{{"key":"{prefix}empty-hash","type":"hash","ttlMs":null,"value":[]}}"#),
        &good,
    ]
    .join("\n");
    std::fs::write(&bad, broken).unwrap();
    let partial = tools::transfer::import_keys(m, "12", &bad, true)
        .await
        .unwrap();
    assert_eq!(
        (partial.written, partial.failed),
        (1, 3),
        "{:?}",
        partial.errors
    );
    assert_eq!(partial.errors.len(), 3);
    assert!(partial.errors[0].starts_with("Line 2:"));
    assert_eq!(
        ask::<i64>(m, 12, &[b"SCARD", format!("{prefix}ok").as_bytes()]).await,
        2
    );
    assert_eq!(
        ask::<i64>(m, 12, &[b"EXISTS", format!("{prefix}nope").as_bytes()]).await,
        0
    );

    wipe(m, "14", prefix).await;
    wipe(m, "12", prefix).await;
}

#[tokio::test]
async fn redis_tools_bulk_and_keys() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, c13) = tools_session("13").await;
    let (target_session, _) = tools_session("13").await;
    let m = session.redis().unwrap();
    let m13 = target_session.redis().unwrap();
    let p = "it:redis_tools:bk:";
    wipe(m, "14", p).await;
    wipe(m, "13", p).await;

    // Counting, with a prefix whose glob characters must match literally.
    let cnt = format!("{p}cnt:");
    seed_strings(m, 14, &cnt, 2500).await;
    seed_strings(m, 14, &format!("{p}other:"), 7).await;
    seed_strings(m, 14, &format!("{p}a*b:"), 1).await;
    seed_strings(m, 14, &format!("{p}aXb:"), 1).await;
    let found = tools::count_keys(m, "14", &cnt).await.unwrap();
    assert_eq!(
        (found.count, found.complete, found.sample.len()),
        (2500, true, 20)
    );
    assert!(found.sample.iter().all(|k| k.starts_with(&cnt)));
    assert_eq!(
        tools::count_keys(m, "14", &format!("{p}a*b:"))
            .await
            .unwrap()
            .count,
        1
    );
    assert_eq!(
        tools::count_keys(m, "14", p).await.unwrap().count,
        2500 + 7 + 2
    );
    assert_eq!(
        tools::count_keys(m, "14", &format!("{p}nothing:"))
            .await
            .unwrap()
            .count,
        0
    );

    // TTL for all and removing it again.
    let set = tools::expire_keys(m, "14", &cnt, Some(1000)).await.unwrap();
    assert_eq!((set.matched, set.changed, set.complete), (2500, 2500, true));
    let ttl: i64 = ask(m, 14, &[b"PTTL", format!("{cnt}42").as_bytes()]).await;
    assert!((1..=1_000_000).contains(&ttl), "{ttl}");
    let removed = tools::expire_keys(m, "14", &cnt, None).await.unwrap();
    assert_eq!((removed.matched, removed.changed), (2500, 2500));
    assert_eq!(
        ask::<i64>(m, 14, &[b"PTTL", format!("{cnt}42").as_bytes()]).await,
        -1
    );
    // Nothing to remove the second time.
    assert_eq!(
        tools::expire_keys(m, "14", &cnt, None)
            .await
            .unwrap()
            .changed,
        0
    );
    assert!(matches!(
        tools::expire_keys(m, "14", &cnt, Some(0)).await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        tools::expire_keys(m, "14", &cnt, Some(-5)).await,
        Err(AppError::Invalid(_))
    ));
    assert_eq!(
        ask::<i64>(m, 14, &[b"EXISTS", format!("{cnt}42").as_bytes()]).await,
        1
    );

    // Memory: a sum, and a capped sample when there are more keys.
    let mem = tools::memory_keys(m, "14", &cnt).await.unwrap();
    assert_eq!((mem.keys, mem.complete), (2500, true));
    assert!(mem.bytes > 2500 * 8, "{mem:?}");
    let many = format!("{p}mem:");
    seed_strings(m, 14, &many, 10_050).await;
    let capped = tools::memory_keys(m, "14", &many).await.unwrap();
    assert_eq!((capped.keys, capped.complete), (10_000, false));
    assert_eq!(
        tools::count_keys(m, "14", &many).await.unwrap().count,
        10_050
    );

    // Delete by pattern leaves the neighbours alone.
    let deleted = tools::delete_keys(m, "14", &cnt).await.unwrap();
    assert_eq!((deleted.changed, deleted.complete), (2500, true));
    assert_eq!(tools::count_keys(m, "14", &cnt).await.unwrap().count, 0);
    assert_eq!(
        tools::count_keys(m, "14", &format!("{p}other:"))
            .await
            .unwrap()
            .count,
        7
    );
    assert_eq!(
        tools::delete_keys(m, "14", &many).await.unwrap().changed,
        10_050
    );
    let star = tools::delete_keys(m, "14", &format!("{p}a*b:"))
        .await
        .unwrap();
    assert_eq!(star.changed, 1);
    assert_eq!(
        ask::<i64>(m, 14, &[b"EXISTS", format!("{p}aXb:0").as_bytes()]).await,
        1
    );

    // Rename.
    let key = |n: &str| format!("{p}{n}");
    for (name, value) in [("r1", "v1"), ("r2", "v2")] {
        ask::<redis::Value>(m, 14, &[b"SET", key(name).as_bytes(), value.as_bytes()]).await;
    }
    let invalid = |r: Result<(), AppError>| matches!(r, Err(AppError::Invalid(_)));
    let not_found = |r: Result<(), AppError>| matches!(r, Err(AppError::NotFound(_)));
    assert!(invalid(
        tools::rename_key(m, "14", &key("r1"), &key("r2"), false).await
    ));
    assert_eq!(
        snapshot(m, 14, &key("r2")).await,
        Snap::Bytes(b"v2".to_vec())
    );
    tools::rename_key(m, "14", &key("r1"), &key("r3"), false)
        .await
        .unwrap();
    assert_eq!(
        ask::<i64>(m, 14, &[b"EXISTS", key("r1").as_bytes()]).await,
        0
    );
    tools::rename_key(m, "14", &key("r3"), &key("r2"), true)
        .await
        .unwrap();
    assert_eq!(
        snapshot(m, 14, &key("r2")).await,
        Snap::Bytes(b"v1".to_vec())
    );
    assert!(not_found(
        tools::rename_key(m, "14", &key("gone"), &key("x"), false).await
    ));
    assert!(invalid(
        tools::rename_key(m, "14", &key("r2"), "", false).await
    ));

    // Copy: to another database, then refused, then replacing; and within the database.
    tools::copy_key(m, "14", &key("r2"), "13", &key("r2"), false)
        .await
        .unwrap();
    assert_eq!(
        snapshot(m, 13, &key("r2")).await,
        Snap::Bytes(b"v1".to_vec())
    );
    assert!(invalid(
        tools::copy_key(m, "14", &key("r2"), "13", &key("r2"), false).await
    ));
    ask::<redis::Value>(m, 14, &[b"SET", key("r2").as_bytes(), b"v9"]).await;
    tools::copy_key(m, "14", &key("r2"), "13", &key("r2"), true)
        .await
        .unwrap();
    assert_eq!(
        snapshot(m, 13, &key("r2")).await,
        Snap::Bytes(b"v9".to_vec())
    );
    tools::copy_key(m, "14", &key("r2"), "14", &key("r2:copy"), false)
        .await
        .unwrap();
    assert_eq!(
        snapshot(m, 14, &key("r2:copy")).await,
        Snap::Bytes(b"v9".to_vec())
    );
    assert!(not_found(
        tools::copy_key(m, "14", &key("gone"), "13", &key("x"), false).await
    ));
    assert!(invalid(
        tools::copy_key(m, "14", &key("r2"), "x", &key("y"), false).await
    ));

    // Move.
    ask::<redis::Value>(m, 14, &[b"SET", key("mv").as_bytes(), b"m"]).await;
    tools::move_key(m, "14", &key("mv"), "13").await.unwrap();
    assert_eq!(
        ask::<i64>(m, 14, &[b"EXISTS", key("mv").as_bytes()]).await,
        0
    );
    assert_eq!(
        snapshot(m, 13, &key("mv")).await,
        Snap::Bytes(b"m".to_vec())
    );
    assert!(not_found(tools::move_key(m, "14", &key("mv"), "13").await));
    ask::<redis::Value>(m, 14, &[b"SET", key("mv").as_bytes(), b"again"]).await;
    assert!(invalid(tools::move_key(m, "14", &key("mv"), "13").await));
    assert!(invalid(tools::move_key(m, "14", &key("mv"), "14").await));

    // Object info.
    let stats = tools::key_stats(m, "14", &key("r2")).await.unwrap();
    assert!(stats.memory_bytes.is_some_and(|b| b > 0), "{stats:?}");
    assert!(stats.encoding.is_some() && stats.refcount.is_some());
    assert!(matches!(
        tools::key_stats(m, "14", &key("gone")).await,
        Err(AppError::NotFound(_))
    ));

    // DUMP and RESTORE to another database through a second connection, with the TTL.
    let src = key("dump");
    ask::<redis::Value>(
        m,
        14,
        &[b"HSET", src.as_bytes(), b"f", b"v", &[0xff, 0x01], &[0x00]],
    )
    .await;
    ask::<redis::Value>(m, 14, &[b"PEXPIRE", src.as_bytes(), b"100000"]).await;
    let dest = key("dump:new");
    tools::copy_to(m, "14", &src, m13, "13", &dest, false)
        .await
        .unwrap();
    assert_eq!(snapshot(m, 14, &src).await, snapshot(m13, 13, &dest).await);
    let kept: i64 = ask(m13, 13, &[b"PTTL", dest.as_bytes()]).await;
    assert!((1..=100_000).contains(&kept), "{kept}");
    let busy = tools::copy_to(m, "14", &src, m13, "13", &dest, false).await;
    assert!(matches!(busy, Err(AppError::Invalid(_))), "{busy:?}");
    ask::<redis::Value>(m, 14, &[b"HSET", src.as_bytes(), b"extra", b"1"]).await;
    tools::copy_to(m, "14", &src, m13, "13", &dest, true)
        .await
        .unwrap();
    assert_eq!(snapshot(m, 14, &src).await, snapshot(m13, 13, &dest).await);
    assert!(not_found(
        tools::copy_to(m, "14", &key("gone"), m13, "13", &dest, true).await
    ));

    // Commands that recreate keys of every type run through the app's tokenizer to the same data.
    let sp = format!("{p}sc:");
    let names = seed_every_type(m, &sp).await;
    for name in &names {
        let short = name.strip_prefix(&sp).unwrap();
        if short == "big" {
            assert!(matches!(
                tools::key_script(m, "14", name).await,
                Err(AppError::Invalid(_))
            ));
            continue;
        }
        let script = tools::key_script(m, "14", name).await.unwrap();
        let cut = ["bighash", "list", "set", "zset"].contains(&short);
        assert_eq!(script.truncated, cut, "{name}");
        for line in script.text.lines() {
            session
                .execute(&c13, line, None)
                .await
                .unwrap_or_else(|e| panic!("{line:.200}: {e}"));
        }
        if cut {
            let size: i64 = match short {
                "list" => ask(m, 13, &[b"LLEN", name.as_bytes()]).await,
                "set" => ask(m, 13, &[b"SCARD", name.as_bytes()]).await,
                "zset" => ask(m, 13, &[b"ZCARD", name.as_bytes()]).await,
                _ => ask(m, 13, &[b"HLEN", name.as_bytes()]).await,
            };
            assert_eq!(size, 500, "{name} is cut to its first 500 elements");
        } else {
            assert_eq!(
                snapshot(m, 14, name).await,
                snapshot(m, 13, name).await,
                "{name}"
            );
        }
    }
    let ttl: i64 = ask(m, 13, &[b"PTTL", format!("{sp}str").as_bytes()]).await;
    assert!((1..=100_000).contains(&ttl), "{ttl}");
    assert!(matches!(
        tools::key_script(m, "14", &key("gone")).await,
        Err(AppError::NotFound(_))
    ));

    wipe(m, "14", p).await;
    wipe(m, "13", p).await;
}

#[tokio::test]
async fn redis_tools_flush_db_and_sizes() {
    if !enabled() {
        return;
    }
    let _redis = REDIS_SERIAL.lock().await;
    let (session, _) = tools_session("11").await;
    let m = session.redis().unwrap();
    // Database 11 belongs to this test: empty it, fill it, flush it.
    tools::flush_db(m, "11").await.unwrap();
    seed_strings(m, 11, "it:redis_tools:fl:", 3).await;
    assert_eq!(tools::db_size(m, "11").await.unwrap(), 3);
    seed_strings(m, 14, "it:redis_tools:keep:", 1).await;
    tools::flush_db(m, "11").await.unwrap();
    assert_eq!(tools::db_size(m, "11").await.unwrap(), 0);
    // Other databases are untouched.
    assert_eq!(
        tools::count_keys(m, "14", "it:redis_tools:keep:")
            .await
            .unwrap()
            .count,
        1
    );
    wipe(m, "14", "it:redis_tools:keep:").await;
    assert!(matches!(
        tools::db_size(m, "x").await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        tools::flush_db(m, "-1").await,
        Err(AppError::Invalid(_))
    ));
}

// --- MySQL tools ---
// Each test works in its own `it_mysql_tools_*` database (or user) and
// removes it at the end; seed data is only read.

mod mysql_tools_it {
    use std::time::Duration;

    use dbique_lib::db::mysql::ColumnKind;
    use dbique_lib::db::mysql::dump as mysql_dump;
    use dbique_lib::db::mysql::exec::Job;
    use dbique_lib::db::mysql::tools::sql::{Condition, RowColumn, Statement, select_where};
    use dbique_lib::db::mysql::tools::transfer::{
        ExportFormat, ImportOptions, export_table, import_csv, import_pick,
    };
    use dbique_lib::db::mysql::tools::{self as mysql_tools, Generate};

    use super::*;

    fn root() -> Connection {
        conn(Kind::Mysql, 33306, Some("root"), "shop")
    }

    async fn connect(conn: &Connection) -> Session {
        Session::connect(conn, Some(PASSWORD)).await.unwrap()
    }

    /// A fresh `it_mysql_tools_<name>` database.
    async fn fresh_db(session: &Session, conn: &Connection, name: &str) -> String {
        let db = format!("it_mysql_tools_{name}");
        run(session, conn, &format!("DROP DATABASE IF EXISTS {db}")).await;
        run(
            session,
            conn,
            &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci"),
        )
        .await;
        db
    }

    /// Runs each statement in `db`.
    async fn exec_all(session: &Session, conn: &Connection, db: &str, statements: &[&str]) {
        for statement in statements {
            session
                .execute(conn, statement, Some(db))
                .await
                .unwrap_or_else(|e| panic!("{statement}: {e}"));
        }
    }

    async fn rows_in(
        session: &Session,
        conn: &Connection,
        db: &str,
        query: &str,
    ) -> Vec<Vec<Value>> {
        session
            .execute(conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
            .rows
    }

    #[tokio::test]
    async fn mysql_tools_sources_name_the_origin_table() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let origin = |r: &QueryResult, i: usize| {
            let s = &r.sources.as_ref().unwrap()[i];
            (s.db.clone(), s.table.clone(), s.column.clone(), s.kind)
        };
        let some = |db: &str, table: &str, column: &str, kind| {
            (
                Some(db.to_string()),
                Some(table.to_string()),
                Some(column.to_string()),
                kind,
            )
        };

        // Aliases on the table and on the column still name the base table and column.
        let simple = run(
            &session,
            &conn,
            "SELECT u.id, u.name AS who, u.balance, u.created_at FROM users u LIMIT 1",
        )
        .await;
        assert_eq!(
            origin(&simple, 0),
            some("shop", "users", "id", ColumnKind::Number)
        );
        assert_eq!(
            origin(&simple, 1),
            some("shop", "users", "name", ColumnKind::Text)
        );
        assert_eq!(
            origin(&simple, 2),
            some("shop", "users", "balance", ColumnKind::Number)
        );
        assert_eq!(
            origin(&simple, 3),
            some("shop", "users", "created_at", ColumnKind::Text)
        );
        assert_eq!(simple.columns[1], "who");

        // A JOIN: each column keeps its own table; computed columns have none.
        let join = run(
            &session,
            &conn,
            "SELECT u.name, o.id AS order_id, COUNT(*) AS n, UPPER(o.status) AS st \
             FROM users u JOIN orders o ON o.user_id = u.id GROUP BY u.name, o.id, o.status LIMIT 1",
        )
        .await;
        assert_eq!(
            origin(&join, 0),
            some("shop", "users", "name", ColumnKind::Text)
        );
        assert_eq!(
            origin(&join, 1),
            some("shop", "orders", "id", ColumnKind::Number)
        );
        assert_eq!(origin(&join, 2), (None, None, None, ColumnKind::Number));
        assert_eq!(origin(&join, 3), (None, None, None, ColumnKind::Text));

        let binary = run(&session, &conn, "SELECT UNHEX('00FF') AS b").await;
        assert_eq!(origin(&binary, 0), (None, None, None, ColumnKind::Binary));
        assert_eq!(binary.rows[0][0], json!("0x00ff"));

        // No result set, no sources.
        let set = run(&session, &conn, "SET @it_mysql_tools = 1").await;
        assert_eq!(set.sources, None);
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_server_info_has_key_status() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let info = mysql_tools::server_info(session.mysql().unwrap(), mysql_tools::PAIR_LIMIT)
            .await
            .unwrap();
        assert!(
            info.version.starts_with(|c: char| c.is_ascii_digit()),
            "{}",
            info.version
        );
        for name in [
            "Uptime",
            "Threads_connected",
            "Threads_running",
            "Questions",
            "Slow_queries",
            "Connections",
            "Bytes_received",
            "Bytes_sent",
            "Innodb_buffer_pool_pages_total",
            "Innodb_buffer_pool_pages_free",
        ] {
            assert!(info.status.iter().any(|p| p.name == name), "{name}");
        }
        assert!(info.variables.iter().any(|p| p.name == "version"));
        assert!(info.variables.len() > 100 && !info.truncated);
        // No real server has 2000 of either; a small cap shows the cut and that it says so.
        let cut = mysql_tools::server_info(session.mysql().unwrap(), 10)
            .await
            .unwrap();
        assert_eq!((cut.status.len(), cut.variables.len()), (10, 10));
        assert!(cut.truncated);
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_processlist_sees_a_running_query_and_kills_it() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();

        for (connection, tag) in [(false, "it_mysql_tools_q"), (true, "it_mysql_tools_c")] {
            let worker = connect(&conn).await;
            let worker_conn = conn.clone();
            let query = format!("SELECT SLEEP(30) /* {tag} */");
            let task = tokio::spawn(async move {
                let result = worker.execute(&worker_conn, &query, None).await;
                worker.close().await;
                result
            });
            let mut found = None;
            for _ in 0..100 {
                let list = mysql_tools::processlist(pool).await.unwrap();
                found = list.rows.into_iter().find(|p| {
                    p.command == "Query" && p.info.as_deref().is_some_and(|i| i.contains(tag))
                });
                if found.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let process = found.expect("the sleeping query is listed");
            let list = mysql_tools::processlist(pool).await.unwrap();
            assert_ne!(
                process.id, list.own_id,
                "the panel's own connection is told apart"
            );
            assert!(list.rows.iter().any(|p| p.id == list.own_id));
            assert!(!list.truncated);

            mysql_tools::kill(pool, process.id, connection)
                .await
                .unwrap();
            let outcome = tokio::time::timeout(Duration::from_secs(10), task)
                .await
                .expect("the query ends after KILL")
                .unwrap();
            // KILL QUERY makes SLEEP return early; KILL CONNECTION breaks the connection.
            assert_eq!(outcome.is_err(), connection, "{outcome:?}");
        }
        assert!(mysql_tools::kill(pool, 4_000_000_000, false).await.is_err());
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_users_and_grants() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let user = "it_mysql_tools_u";
        run(
            &session,
            &conn,
            &format!("DROP USER IF EXISTS '{user}'@'%'"),
        )
        .await;
        run(
            &session,
            &conn,
            &format!("CREATE USER '{user}'@'%' IDENTIFIED BY 'x1y2z3'"),
        )
        .await;
        run(
            &session,
            &conn,
            &format!("GRANT SELECT ON shop.* TO '{user}'@'%'"),
        )
        .await;

        let users = mysql_tools::users(pool).await.unwrap();
        let account = users
            .items
            .iter()
            .find(|u| u.user == user)
            .expect("the new account is listed");
        assert_eq!(
            (account.host.as_str(), account.locked, account.expired),
            ("%", Some(false), Some(false))
        );
        assert!(users.items.iter().any(|u| u.user == "root"));

        let grants = mysql_tools::grants(pool, user, "%").await.unwrap();
        assert!(
            grants
                .grants
                .iter()
                .any(|g| g.contains("GRANT SELECT ON `shop`.*")),
            "{grants:?}"
        );
        assert!(grants.script.contains(&format!(
            "CREATE USER '{user}'@'%' IDENTIFIED BY '<password>';"
        )));
        assert!(grants.script.contains("GRANT SELECT ON `shop`.* TO"));
        assert!(
            !grants.script.contains("x1y2z3"),
            "no password or hash in the template"
        );
        assert!(
            mysql_tools::grants(pool, "it_mysql_tools_nobody", "%")
                .await
                .is_err()
        );

        // An account that may not read mysql.user gets an error to show, not an empty list.
        let mut limited_conn = root();
        limited_conn.username = Some(user.into());
        let limited = Session::connect(&limited_conn, Some("x1y2z3"))
            .await
            .unwrap();
        let denied = mysql_tools::users(limited.mysql().unwrap()).await;
        assert!(
            matches!(denied, Err(AppError::Query(ref m)) if m.contains("denied")),
            "{denied:?}"
        );
        limited.close().await;

        run(
            &session,
            &conn,
            &format!("ALTER USER '{user}'@'%' ACCOUNT LOCK"),
        )
        .await;
        let users = mysql_tools::users(pool).await.unwrap();
        assert_eq!(
            users.items.iter().find(|u| u.user == user).unwrap().locked,
            Some(true)
        );
        run(&session, &conn, &format!("DROP USER '{user}'@'%'")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_database_lifecycle() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = "it_mysql_tools_lifecycle";
        run(&session, &conn, &format!("DROP DATABASE IF EXISTS {db}")).await;

        let charsets = mysql_tools::charsets(pool).await.unwrap();
        let utf8mb4 = charsets
            .iter()
            .find(|c| c.name == "utf8mb4")
            .expect("utf8mb4 is listed");
        assert!(utf8mb4.collations.contains(&"utf8mb4_bin".to_string()));
        assert!(utf8mb4.collations.contains(&utf8mb4.default_collation));

        // A collation of another character set is refused before the server sees it.
        assert!(matches!(
            mysql_tools::create_database(pool, db, Some("utf8mb4"), Some("latin1_swedish_ci"))
                .await,
            Err(AppError::Invalid(_))
        ));
        mysql_tools::create_database(pool, db, Some("utf8mb4"), Some("utf8mb4_bin"))
            .await
            .unwrap();
        assert!(
            mysql_tools::create_database(pool, db, None, None)
                .await
                .is_err(),
            "already exists"
        );

        exec_all(
            &session,
            &conn,
            db,
            &[
                "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(100))",
                "CREATE VIEW vw AS SELECT id FROM t",
                "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
            ],
        )
        .await;
        let info = mysql_tools::database_info(pool, db).await.unwrap();
        assert_eq!(
            (info.charset.as_str(), info.collation.as_str()),
            ("utf8mb4", "utf8mb4_bin")
        );
        assert_eq!((info.tables, info.views), (1, 1));
        assert!(info.data_bytes > 0, "{info:?}");
        assert!(matches!(
            mysql_tools::database_info(pool, "it_mysql_tools_missing").await,
            Err(AppError::NotFound(_))
        ));

        for system in ["mysql", "SYS", "information_schema", "performance_schema"] {
            assert!(
                matches!(
                    mysql_tools::drop_database(pool, system).await,
                    Err(AppError::Invalid(_))
                ),
                "{system}"
            );
        }
        // The tree tells views from tables by `meta`, so its menus can hide table-only items.
        let nodes = session
            .list_objects(&conn, &[db.to_string()], None)
            .await
            .unwrap();
        let kinds: Vec<(&str, Option<&str>)> = nodes
            .iter()
            .map(|n| (n.name.as_str(), n.meta.as_deref()))
            .collect();
        assert_eq!(kinds, [("t", None), ("vw", Some("view"))]);
        mysql_tools::drop_database(pool, db).await.unwrap();
        let gone = rows_in(
            &session,
            &conn,
            "mysql",
            &format!("SHOW DATABASES LIKE '{db}'"),
        )
        .await;
        assert!(gone.is_empty());
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_generate_templates() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "generate").await;
        exec_all(
            &session,
            &conn,
            &db,
            &[
                "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, `na``me` VARCHAR(20), total INT AS (CHAR_LENGTH(`na``me`)) STORED)",
                "CREATE TABLE nopk (a INT, b INT)",
                "CREATE TABLE comp (a INT, b INT, c INT, PRIMARY KEY (a, b))",
                "CREATE VIEW v AS SELECT id, `na``me` FROM t",
            ],
        )
        .await;
        let gen_ = |table: &'static str, what| {
            let db = db.clone();
            async move { mysql_tools::generate(pool, &db, table, what).await.unwrap() }
        };

        assert_eq!(
            gen_("t", Generate::Select).await,
            format!("SELECT\n  `id`,\n  `na``me`,\n  `total`\nFROM `{db}`.`t`\nLIMIT 100;\n")
        );
        // The generated column is never written.
        let insert = gen_("t", Generate::Insert).await;
        assert_eq!(
            insert,
            format!("INSERT INTO `{db}`.`t` (`id`, `na``me`)\nVALUES (?, ?);\n")
        );
        assert_eq!(
            gen_("t", Generate::Update).await,
            format!("UPDATE `{db}`.`t`\nSET `na``me` = ?\nWHERE `id` = ?;\n")
        );
        assert_eq!(
            gen_("t", Generate::Delete).await,
            format!("DELETE FROM `{db}`.`t`\nWHERE `id` = ?;\n")
        );
        assert!(
            gen_("comp", Generate::Delete)
                .await
                .ends_with("WHERE `a` = ?\n  AND `b` = ?;\n")
        );
        let no_key = gen_("nopk", Generate::Delete).await;
        assert!(no_key.starts_with("-- No primary key"), "{no_key}");
        assert!(no_key.ends_with("WHERE `a` = ?\n  AND `b` = ?\nLIMIT 1;\n"));
        let create = gen_("t", Generate::Create).await;
        assert!(
            create.starts_with("CREATE TABLE `t`") && create.ends_with(";\n"),
            "{create}"
        );
        let view = gen_("v", Generate::Create).await;
        assert!(
            view.starts_with("CREATE ") && view.contains(" VIEW `"),
            "{view}"
        );
        // The view lists its columns like a table does.
        assert!(gen_("v", Generate::Select).await.contains("  `na``me`"));
        assert!(matches!(
            mysql_tools::generate(pool, &db, "missing", Generate::Select).await,
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            mysql_tools::generate(pool, &db, "missing", Generate::Create).await,
            Err(AppError::NotFound(_))
        ));

        // A template does not run before it is filled in.
        for sql in [
            &insert,
            &gen_("t", Generate::Update).await,
            &gen_("t", Generate::Delete).await,
        ] {
            assert!(
                session.execute(&conn, sql, Some(&db)).await.is_err(),
                "{sql}"
            );
        }
        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_table_details_lists_columns_keys_and_foreign_keys() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "details").await;
        exec_all(
            &session,
            &conn,
            &db,
            &[
                "CREATE TABLE parent (id INT PRIMARY KEY, code VARCHAR(10) NOT NULL, UNIQUE KEY uq_code (code)) COMMENT='parents'",
                "CREATE TABLE child (
                   id INT AUTO_INCREMENT PRIMARY KEY, parent_id INT NOT NULL,
                   note VARCHAR(50) NULL COMMENT 'free text', KEY idx_note (note(5)),
                   CONSTRAINT fk_child_parent FOREIGN KEY (parent_id) REFERENCES parent (id)
                     ON DELETE CASCADE ON UPDATE RESTRICT
                 ) ENGINE=InnoDB",
                "CREATE VIEW v AS SELECT id FROM child",
                "INSERT INTO parent VALUES (1, 'a'), (2, 'b'), (3, 'c')",
            ],
        )
        .await;

        let child = mysql_tools::table_details(pool, &db, "child")
            .await
            .unwrap();
        assert_eq!(
            (child.kind.as_str(), child.engine.as_deref()),
            ("BASE TABLE", Some("InnoDB"))
        );
        let names: Vec<&str> = child.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "parent_id", "note"]);
        assert!(child.columns[0].extra.contains("auto_increment") && child.columns[0].key == "PRI");
        assert!(!child.columns[1].nullable && child.columns[2].nullable);
        assert_eq!(child.columns[2].comment, "free text");
        assert_eq!(child.columns[2].default, None);
        assert_eq!(child.columns[2].column_type, "varchar(50)");
        let index = |name: &str| child.indexes.iter().find(|i| i.name == name).unwrap();
        assert!(index("PRIMARY").unique && index("PRIMARY").columns == ["id"]);
        assert!(!index("idx_note").unique && index("idx_note").columns == ["note(5)"]);
        assert_eq!(
            index("fk_child_parent").columns,
            ["parent_id"],
            "the FK's own index"
        );
        assert_eq!(child.foreign_keys.len(), 1);
        let fk = &child.foreign_keys[0];
        assert_eq!(
            (
                fk.name.as_str(),
                fk.columns.clone(),
                fk.ref_schema.as_str(),
                fk.ref_table.as_str()
            ),
            (
                "fk_child_parent",
                vec!["parent_id".to_string()],
                db.as_str(),
                "parent"
            )
        );
        assert_eq!(fk.ref_columns, ["id"]);
        assert_eq!(
            (fk.on_update.as_str(), fk.on_delete.as_str()),
            ("RESTRICT", "CASCADE")
        );
        assert!(child.referenced_by.is_empty());
        assert!(
            child.ddl.starts_with("CREATE TABLE `child`"),
            "{}",
            child.ddl
        );
        assert!(!child.columns_truncated);

        let parent = mysql_tools::table_details(pool, &db, "parent")
            .await
            .unwrap();
        assert_eq!(parent.comment, "parents");
        assert_eq!(parent.rows_estimate, Some(3), "statistics are read fresh");
        assert!(parent.data_bytes.unwrap_or(0) > 0 && parent.index_bytes.unwrap_or(0) > 0);
        assert!(
            parent
                .indexes
                .iter()
                .any(|i| i.name == "uq_code" && i.unique)
        );
        assert_eq!(parent.referenced_by.len(), 1);
        let referrer = &parent.referenced_by[0];
        assert_eq!(
            (
                referrer.table.as_str(),
                referrer.columns.clone(),
                referrer.ref_columns.clone()
            ),
            (
                "child",
                vec!["parent_id".to_string()],
                vec!["id".to_string()]
            )
        );

        let view = mysql_tools::table_details(pool, &db, "v").await.unwrap();
        assert_eq!(view.kind, "VIEW");
        assert!(view.ddl.contains(" VIEW `"), "{}", view.ddl);
        assert!(view.indexes.is_empty() && view.engine.is_none());
        assert!(matches!(
            mysql_tools::table_details(pool, &db, "missing").await,
            Err(AppError::NotFound(_))
        ));

        // What the grid menu reads to follow keys.
        let keys = mysql_tools::table_keys(pool, &db, "child").await.unwrap();
        assert_eq!(keys.primary_key, ["id"]);
        assert_eq!(keys.foreign_keys.len(), 1);
        assert!(keys.referenced_by.is_empty());
        let keys = mysql_tools::table_keys(pool, &db, "parent").await.unwrap();
        assert_eq!(keys.primary_key, ["id"]);
        assert_eq!(keys.referenced_by.len(), 1);
        assert!(
            mysql_tools::table_keys(pool, &db, "v")
                .await
                .unwrap()
                .primary_key
                .is_empty()
        );

        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_table_ddl_actions() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "ddl").await;
        exec_all(
            &session,
            &conn,
            &db,
            &[
                "CREATE TABLE t1 (id INT PRIMARY KEY)",
                "INSERT INTO t1 VALUES (1), (2), (3)",
                "CREATE VIEW vv AS SELECT id FROM t1",
            ],
        )
        .await;
        let tables = |s: &Session| {
            let (s, conn, db) = (s.clone(), conn.clone(), db.clone());
            async move {
                rows_in(&s, &conn, &db, "SHOW FULL TABLES")
                    .await
                    .into_iter()
                    .map(|r| format!("{}:{}", r[0].as_str().unwrap(), r[1].as_str().unwrap()))
                    .collect::<Vec<_>>()
            }
        };

        assert_eq!(mysql_tools::count_rows(pool, &db, "t1").await.unwrap(), 3);
        assert!(matches!(
            mysql_tools::count_rows(pool, &db, "missing").await,
            Err(AppError::Query(_))
        ));

        for bad in ["", "  ", "t1"] {
            assert!(
                matches!(
                    mysql_tools::rename_table(pool, &db, "t1", bad).await,
                    Err(AppError::Invalid(_))
                ),
                "{bad:?}"
            );
        }
        mysql_tools::rename_table(pool, &db, "t1", " t2 ")
            .await
            .unwrap();
        assert_eq!(tables(&session).await, ["t2:BASE TABLE", "vv:VIEW"]);

        // The view followed nothing: it still points at the old name, which is why the UI asks.
        assert!(mysql_tools::count_rows(pool, &db, "vv").await.is_err());
        mysql_tools::rename_table(pool, &db, "t2", "t1")
            .await
            .unwrap();
        assert_eq!(mysql_tools::count_rows(pool, &db, "vv").await.unwrap(), 3);

        mysql_tools::truncate_table(pool, &db, "t1").await.unwrap();
        assert_eq!(mysql_tools::count_rows(pool, &db, "t1").await.unwrap(), 0);

        // DROP picks TABLE or VIEW itself.
        mysql_tools::drop_table(pool, &db, "vv").await.unwrap();
        assert_eq!(tables(&session).await, ["t1:BASE TABLE"]);
        mysql_tools::drop_table(pool, &db, "t1").await.unwrap();
        assert!(tables(&session).await.is_empty());
        assert!(matches!(
            mysql_tools::drop_table(pool, &db, "t1").await,
            Err(AppError::NotFound(_))
        ));
        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    /// Rows of `table` in a form that compares equal after a copy.
    async fn snapshot(
        session: &Session,
        conn: &Connection,
        db: &str,
        table: &str,
        cols: &str,
    ) -> Vec<Vec<Value>> {
        rows_in(
            session,
            conn,
            db,
            &format!("SELECT {cols} FROM `{table}` ORDER BY id"),
        )
        .await
    }

    fn options(
        mapping: &[&str],
        has_header: bool,
        empty_as_null: bool,
        delimiter: &str,
    ) -> ImportOptions {
        ImportOptions {
            delimiter: delimiter.into(),
            has_header,
            mapping: mapping
                .iter()
                .map(|m| (!m.is_empty()).then(|| m.to_string()))
                .collect(),
            empty_as_null,
        }
    }

    #[tokio::test]
    async fn mysql_tools_export_import_round_trip() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "transfer").await;
        let dir = tempfile::tempdir().unwrap();
        let columns = "id, s, n, dt, j, big, e, s IS NULL, e IS NULL";
        exec_all(
            &session,
            &conn,
            &db,
            &[
                "CREATE TABLE awkward (id INT PRIMARY KEY, s VARCHAR(100), n DECIMAL(10,2), dt DATETIME(3), j JSON, big BIGINT UNSIGNED, e TEXT)",
                "CREATE TABLE awkward_copy LIKE awkward",
                "CREATE TABLE edge (id INT PRIMARY KEY, f FLOAT, b VARBINARY(20), s VARCHAR(50), g INT AS (id * 2) STORED)",
                "CREATE TABLE edge_copy LIKE edge",
                "CREATE TABLE bulk (id INT PRIMARY KEY, txt VARCHAR(40))",
                "CREATE TABLE bulk_copy LIKE bulk",
                "INSERT INTO awkward VALUES
                   (1, 'plain', 12.30, '2024-01-02 03:04:05.678', '{\"a\": 1}', 18446744073709551615, 'x'),
                   (2, NULL, NULL, NULL, NULL, NULL, NULL),
                   (3, '', 0.00, '1999-12-31 23:59:59.000', '[]', 0, ''),
                   (4, 'with,comma \"quotes\"\nand newline\r\nand crlf', -1.50, '2000-01-01 00:00:00.001', '{\"k\": \"v,1\"}', 1, 'it''s \\\\ back'),
                   (5, '한글 😀', 1.00, '2024-02-29 12:00:00.000', 'null', 7, ' padded ')",
                "INSERT INTO edge (id, f, b, s) VALUES
                   (1, 1.5, X'00FF10', 'it''s'), (2, NULL, X'', ''), (3, -0.25, NULL, NULL)",
                "INSERT INTO bulk SELECT n, CONCAT('row ', n) FROM
                   (SELECT (@n := @n + 1) AS n FROM information_schema.COLUMNS a, information_schema.COLUMNS b,
                           (SELECT @n := 0) init LIMIT 1234) q",
            ],
        )
        .await;

        // CSV: NULL is an empty field, '' is `""`, and the file loads back as it was.
        let csv = dir.path().join("awkward.csv");
        let report = export_table(
            pool,
            &db,
            "awkward",
            ExportFormat::Csv,
            &csv,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, 5);
        assert_eq!(report.bytes, std::fs::metadata(&csv).unwrap().len());
        let text = std::fs::read_to_string(&csv).unwrap();
        assert!(text.starts_with("id,s,n,dt,j,big,e\n"), "{text}");
        assert!(text.contains("\n2,,,,,,\n"), "NULLs are bare: {text}");
        assert!(
            text.contains("\n3,\"\",0.00,1999-12-31 23:59:59.000,[],0,\"\"\n"),
            "{text}"
        );
        assert!(
            text.contains("\"with,comma \"\"quotes\"\"\nand newline\r\nand crlf\""),
            "{text}"
        );

        let pick = import_pick(pool, &db, "awkward_copy", csv.clone())
            .await
            .unwrap();
        assert_eq!(pick.delimiter, ",");
        assert_eq!(pick.file_name, "awkward.csv");
        assert_eq!(pick.header.len(), 7);
        assert_eq!(pick.header[0].as_deref(), Some("id"));
        assert_eq!(pick.sample.len(), 3);
        assert_eq!(pick.sample[1][1], None, "NULL stays distinct from ''");
        assert_eq!(pick.sample[2][1].as_deref(), Some(""));
        let names: Vec<&str> = pick.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "s", "n", "dt", "j", "big", "e"]);
        let all = ["id", "s", "n", "dt", "j", "big", "e"];
        let imported = import_csv(
            pool,
            &db,
            "awkward_copy",
            &pick.token,
            &options(&all, true, true, ","),
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(imported.rows, 5);
        assert_eq!(
            snapshot(&session, &conn, &db, "awkward", columns).await,
            snapshot(&session, &conn, &db, "awkward_copy", columns).await
        );
        assert!(
            matches!(
                import_csv(
                    pool,
                    &db,
                    "awkward_copy",
                    &pick.token,
                    &options(&all, true, true, ","),
                    &Job::default()
                )
                .await,
                Err(AppError::NotFound(_))
            ),
            "a pick is used once"
        );

        // JSON: an array of objects, NULL as null, big numbers as strings.
        let json_path = dir.path().join("awkward.json");
        let report = export_table(
            pool,
            &db,
            "awkward",
            ExportFormat::Json,
            &json_path,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, 5);
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
        let objects = parsed.as_array().unwrap();
        assert_eq!(objects.len(), 5);
        assert_eq!(objects[0]["big"], json!("18446744073709551615"));
        assert_eq!(objects[0]["id"], json!(1));
        assert_eq!(objects[1]["s"], Value::Null);
        assert_eq!(objects[2]["s"], json!(""));
        assert_eq!(objects[4]["s"], json!("한글 😀"));
        assert_eq!(
            objects[0].as_object().unwrap().keys().collect::<Vec<_>>(),
            ["id", "s", "n", "dt", "j", "big", "e"]
        );
        // An empty table is still a valid array.
        run(
            &session,
            &conn,
            &format!("CREATE TABLE {db}.empty (id INT)"),
        )
        .await;
        let empty_path = dir.path().join("empty.json");
        let empty = export_table(
            pool,
            &db,
            "empty",
            ExportFormat::Json,
            &empty_path,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(empty.rows, 0);
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(&empty_path).unwrap()).unwrap(),
            json!([])
        );

        // SQL: binary, floats and NULLs survive; the file loads with the restore tool.
        let sql_path = dir.path().join("edge.sql");
        let report = export_table(
            pool,
            &db,
            "edge",
            ExportFormat::Sql,
            &sql_path,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, 3);
        let sql = std::fs::read_to_string(&sql_path).unwrap();
        assert!(
            sql.contains("INSERT INTO `edge` (`id`,`f`,`b`,`s`) VALUES"),
            "{sql}"
        );
        assert!(sql.contains("X'00FF10'"), "{sql}");
        // Loads in the UTC it was read in, then gives the session its zone back.
        assert!(sql.contains("/*!40103 SET TIME_ZONE='+00:00' */;"), "{sql}");
        assert!(
            sql.trim_end().ends_with(
                "/*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */;\n\
                 SET FOREIGN_KEY_CHECKS=1;\nSET SQL_MODE=@OLD_SQL_MODE;"
            ),
            "{sql}"
        );
        // The dump's session settings come with it, so a 0 in an AUTO_INCREMENT column loads as 0.
        assert!(sql.contains("SQL_MODE='NO_AUTO_VALUE_ON_ZERO'"), "{sql}");
        run(&session, &conn, &format!("CREATE DATABASE {db}_b")).await;
        run(
            &session,
            &conn,
            &format!("CREATE TABLE {db}_b.edge LIKE {db}.edge"),
        )
        .await;
        mysql_dump::restore(pool, &format!("{db}_b"), &sql_path)
            .await
            .unwrap();
        let edge = "id, f, HEX(b), s, g";
        assert_eq!(
            snapshot(&session, &conn, &db, "edge", edge).await,
            snapshot(&session, &conn, &format!("{db}_b"), "edge", edge).await
        );
        run(&session, &conn, &format!("DROP DATABASE {db}_b")).await;

        // More rows than fit one INSERT: batches of 500.
        let bulk_path = dir.path().join("bulk.csv");
        assert_eq!(
            export_table(
                pool,
                &db,
                "bulk",
                ExportFormat::Csv,
                &bulk_path,
                &Job::default()
            )
            .await
            .unwrap()
            .rows,
            1234
        );
        let pick = import_pick(pool, &db, "bulk_copy", bulk_path)
            .await
            .unwrap();
        let report = import_csv(
            pool,
            &db,
            "bulk_copy",
            &pick.token,
            &options(&["id", "txt"], true, true, ","),
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, 1234);
        assert_eq!(
            snapshot(
                &session,
                &conn,
                &db,
                "bulk",
                "COUNT(*), SUM(id), MIN(txt), MAX(txt)"
            )
            .await,
            snapshot(
                &session,
                &conn,
                &db,
                "bulk_copy",
                "COUNT(*), SUM(id), MIN(txt), MAX(txt)"
            )
            .await
        );

        // A wrong table does not touch the file the user chose.
        let kept = dir.path().join("kept.csv");
        std::fs::write(&kept, "keep me").unwrap();
        assert!(
            export_table(
                pool,
                &db,
                "missing",
                ExportFormat::Csv,
                &kept,
                &Job::default()
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "keep me");
        let never = dir.path().join("never.csv");
        assert!(
            export_table(
                pool,
                "it_mysql_tools_missing",
                "t",
                ExportFormat::Csv,
                &never,
                &Job::default()
            )
            .await
            .is_err()
        );
        assert!(!never.exists());

        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_import_reports_line_numbers() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "import").await;
        let dir = tempfile::tempdir().unwrap();
        exec_all(
            &session,
            &conn,
            &db,
            &["CREATE TABLE imp (id INT PRIMARY KEY, name VARCHAR(10) NOT NULL) ENGINE=InnoDB"],
        )
        .await;
        let count =
            || async { scalar(&session, &conn, &format!("SELECT COUNT(*) FROM {db}.imp")).await };
        // Writes `bytes` as a file, picks it and imports it with `opts`.
        let import = |bytes: &'static [u8], opts: ImportOptions| {
            let path = dir.path().join("in.csv");
            let db = db.clone();
            async move {
                std::fs::write(&path, bytes).unwrap();
                match import_pick(pool, &db, "imp", path).await {
                    Ok(pick) => {
                        import_csv(pool, &db, "imp", &pick.token, &opts, &Job::default()).await
                    }
                    // Reading the head of the file already finds bad lines.
                    Err(e) => Err(e),
                }
            }
        };
        let plain = || options(&["id", "name"], true, true, ",");

        // A record with the wrong number of fields: its line, nothing inserted.
        let e = import(b"id,name\n1,a\n2\n3,c\n", plain())
            .await
            .unwrap_err();
        assert!(
            matches!(&e, AppError::Invalid(m) if m.contains("Line 3") && m.contains("expected 2 fields, found 1")),
            "{e:?}"
        );
        assert_eq!(count().await, json!(0));

        // The server refuses line 4 (duplicate key) in a batch that holds lines 2 to 5; the
        // earlier lines are rolled back too.
        let e = import(b"id,name\n1,a\n2,b\n2,dup\n4,d\n", plain())
            .await
            .unwrap_err();
        assert!(
            matches!(&e, AppError::Query(m) if m.contains("Line 4") && m.contains("Duplicate")),
            "{e:?}"
        );
        assert_eq!(count().await, json!(0), "rolled back");

        // NOT NULL column, empty field read as NULL: line 3.
        let e = import(b"id,name\n1,a\n2,\n", plain()).await.unwrap_err();
        assert!(
            matches!(&e, AppError::Query(m) if m.contains("Line 3")),
            "{e:?}"
        );

        let e = import(b"id,name\n1,\"never closed\n2,b\n", plain())
            .await
            .unwrap_err();
        assert!(
            matches!(&e, AppError::Invalid(m) if m.contains("Line 2") && m.contains("never closed")),
            "{e:?}"
        );
        let e = import(b"id,name\n1,\xff\n", plain()).await.unwrap_err();
        assert!(
            matches!(&e, AppError::Invalid(m) if m.contains("Line 2") && m.contains("UTF-8")),
            "{e:?}"
        );
        assert_eq!(count().await, json!(0));

        // Bad mappings are refused before any row is read.
        for mapping in [vec!["id", "nope"], vec!["id", "ID"], vec!["", ""]] {
            let e = import(b"id,name\n1,a\n", options(&mapping, true, true, ","))
                .await
                .unwrap_err();
            assert!(matches!(e, AppError::Invalid(_)), "{mapping:?}: {e:?}");
        }
        let e = import(
            b"id,name\n1,a\n",
            options(&["id", "name"], true, true, ",,"),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, AppError::Invalid(_)));

        // BOM, semicolons, CRLF, a quoted line break and a skipped column.
        let ok = import(
            "\u{feff}id;name;ignored\r\n5;\"a\nb\";x\r\n6;c;y\r\n".as_bytes(),
            options(&["id", "name", ""], true, true, ";"),
        )
        .await
        .unwrap();
        assert_eq!(ok.rows, 2);
        assert_eq!(
            rows_in(&session, &conn, &db, "SELECT id, name FROM imp ORDER BY id").await,
            [[json!(5), json!("a\nb")], [json!(6), json!("c")]]
        );
        // No header, tabs, and empty fields kept as empty strings.
        let ok = import(b"7\t\n8\tz\n", options(&["id", "name"], false, false, "\t"))
            .await
            .unwrap();
        assert_eq!(ok.rows, 2);
        assert_eq!(
            scalar(
                &session,
                &conn,
                &format!("SELECT name FROM {db}.imp WHERE id = 7")
            )
            .await,
            json!("")
        );
        // A file with only a header inserts nothing.
        assert_eq!(import(b"id,name\n", plain()).await.unwrap().rows, 0);

        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_tools_row_sql_uses_the_primary_key() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = connect(&conn).await;
        let pool = session.mysql().unwrap();
        let db = fresh_db(&session, &conn, "rowsql").await;
        exec_all(
            &session,
            &conn,
            &db,
            &[
                "CREATE TABLE people (id INT PRIMARY KEY, name VARCHAR(30), score DECIMAL(6,2), bin VARBINARY(8), at DATETIME, note TEXT, big BIGINT UNSIGNED, j JSON)",
                "CREATE TABLE people_copy LIKE people",
                "CREATE TABLE nopk (a INT, b VARCHAR(10))",
                "INSERT INTO people VALUES
                   (1, 'it''s \\\\ \"q\"\nline', 12.30, X'00FF', '2024-01-02 03:04:05', NULL, 18446744073709551615, '{\"k\": [1, 2]}'),
                   (2, NULL, -0.5, NULL, NULL, '', 0, NULL),
                   (3, '한글 😀', 0, X'', '1999-12-31 23:59:59', 'a;b -- c', 9007199254740993, 'null')",
                "INSERT INTO nopk VALUES (1, 'x'), (1, 'x'), (NULL, 'y')",
            ],
        )
        .await;

        let people = session
            .execute(&conn, "SELECT * FROM people ORDER BY id", Some(&db))
            .await
            .unwrap();
        let columns: Vec<RowColumn> = people
            .sources
            .as_ref()
            .unwrap()
            .iter()
            .map(|s| RowColumn {
                name: s.column.clone().unwrap(),
                kind: s.kind,
            })
            .collect();

        // INSERT of the whole result into a copy rebuilds every value exactly.
        let insert = mysql_tools::row_sql(
            pool,
            Statement::Insert,
            Some(&db),
            Some("people_copy"),
            &columns,
            &people.rows,
        )
        .await
        .unwrap();
        assert!(
            insert.starts_with(&format!("INSERT INTO `{db}`.`people_copy` (`id`, `name`")),
            "{insert}"
        );
        assert!(
            insert.contains("X'00ff'")
                && insert.contains("18446744073709551615")
                && insert.contains("12.30"),
            "{insert}"
        );
        run(&session, &conn, &insert).await;
        let cols = "id, name, score, HEX(bin), at, note, big, j, name IS NULL, note IS NULL";
        assert_eq!(
            snapshot(&session, &conn, &db, "people", cols).await,
            snapshot(&session, &conn, &db, "people_copy", cols).await
        );
        // Without an origin table it still builds, against a placeholder.
        let loose = mysql_tools::row_sql(
            pool,
            Statement::Insert,
            None,
            None,
            &columns,
            &people.rows[..1],
        )
        .await
        .unwrap();
        assert!(loose.starts_with("INSERT INTO `table` (`id`"), "{loose}");

        // UPDATE matches on the key; editing the value in the row changes it in the table.
        let mut edited = people.rows[..1].to_vec();
        edited[0][1] = json!("new 'name'");
        edited[0][2] = json!("99.90");
        let update = mysql_tools::row_sql(
            pool,
            Statement::Update,
            Some(&db),
            Some("people"),
            &columns,
            &edited,
        )
        .await
        .unwrap();
        assert!(update.contains("WHERE `id` = 1;"), "{update}");
        assert!(!update.contains("LIMIT"));
        assert_eq!(run(&session, &conn, &update).await.affected, Some(1));
        assert_eq!(
            rows_in(
                &session,
                &conn,
                &db,
                "SELECT name, score FROM people WHERE id = 1"
            )
            .await,
            [[json!("new 'name'"), json!("99.90")]]
        );

        // DELETE of two rows: one statement each.
        let delete = mysql_tools::row_sql(
            pool,
            Statement::Delete,
            Some(&db),
            Some("people"),
            &columns,
            &people.rows[1..],
        )
        .await
        .unwrap();
        assert_eq!(delete.matches("DELETE FROM").count(), 2);
        for statement in delete.lines().collect::<Vec<_>>().chunks(2) {
            assert_eq!(
                run(&session, &conn, &statement.join("\n")).await.affected,
                Some(1)
            );
        }
        assert_eq!(
            scalar(
                &session,
                &conn,
                &format!("SELECT COUNT(*) FROM {db}.people")
            )
            .await,
            json!(1)
        );

        // No key to match on: every column plus LIMIT 1, so duplicates lose one row, not both.
        let nopk = session
            .execute(&conn, "SELECT * FROM nopk ORDER BY a DESC, b", Some(&db))
            .await
            .unwrap();
        let nopk_cols: Vec<RowColumn> = nopk
            .sources
            .as_ref()
            .unwrap()
            .iter()
            .map(|s| RowColumn {
                name: s.column.clone().unwrap(),
                kind: s.kind,
            })
            .collect();
        let sql = mysql_tools::row_sql(
            pool,
            Statement::Delete,
            Some(&db),
            Some("nopk"),
            &nopk_cols,
            &nopk.rows[..1],
        )
        .await
        .unwrap();
        assert!(sql.starts_with("-- nopk has no primary key"), "{sql}");
        assert!(
            sql.ends_with("WHERE `a` = 1\n  AND `b` = 'x'\nLIMIT 1;\n"),
            "{sql}"
        );
        assert_eq!(run(&session, &conn, &sql).await.affected, Some(1));
        assert_eq!(
            scalar(&session, &conn, &format!("SELECT COUNT(*) FROM {db}.nopk")).await,
            json!(2)
        );
        // NULL is matched with IS NULL.
        let sql = mysql_tools::row_sql(
            pool,
            Statement::Delete,
            Some(&db),
            Some("nopk"),
            &nopk_cols,
            &nopk.rows[2..],
        )
        .await
        .unwrap();
        assert!(sql.contains("`a` IS NULL"), "{sql}");
        assert_eq!(run(&session, &conn, &sql).await.affected, Some(1));

        // A result that lacks the key says so and falls back the same way.
        let names = session
            .execute(&conn, "SELECT name FROM people", Some(&db))
            .await
            .unwrap();
        let name_col = [RowColumn {
            name: "name".into(),
            kind: ColumnKind::Text,
        }];
        let sql = mysql_tools::row_sql(
            pool,
            Statement::Update,
            Some(&db),
            Some("people"),
            &name_col,
            &names.rows,
        )
        .await
        .unwrap();
        assert!(
            sql.starts_with("-- The primary key (id) is not selected in full"),
            "{sql}"
        );
        assert!(matches!(
            mysql_tools::row_sql(pool, Statement::Update, None, None, &name_col, &names.rows).await,
            Err(AppError::Invalid(_))
        ));

        // Filter and exclude, as the menu builds them.
        let eq = |value: Value, negate| Condition {
            column: "name".into(),
            kind: ColumnKind::Text,
            value,
            negate,
        };
        let find = |value: Value, negate| {
            let sql = select_where(Some(&db), "people_copy", &[eq(value, negate)], 100).unwrap();
            let (session, conn) = (session.clone(), conn.clone());
            async move { run(&session, &conn, &sql).await.rows.len() }
        };
        assert_eq!(
            find(json!("it's \\ \"q\"\nline"), false).await,
            1,
            "escapes survive"
        );
        assert_eq!(
            find(json!("it's \\ \"q\"\nline"), true).await,
            1,
            "<> leaves out NULL names"
        );
        assert_eq!(find(Value::Null, false).await, 1);
        assert_eq!(find(Value::Null, true).await, 2);
        assert_eq!(
            find(json!("1' OR '1'='1"), false).await,
            0,
            "a value cannot add conditions"
        );

        run(&session, &conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }
}

// --- MySQL result editing ---
// Each test works in its own `it_mysql_edit_*` database and drops it at the end.

mod mysql_edit_it {
    use dbique_lib::db::mysql::ColumnKind;
    use dbique_lib::db::mysql::tools::edit::{EditReport, RowEdit, apply, preview_sql};

    use super::*;

    fn root() -> Connection {
        conn(Kind::Mysql, 33306, Some("root"), "shop")
    }

    /// A fresh `it_mysql_edit_<name>` database with the statements run in it.
    async fn setup(
        session: &Session,
        conn: &Connection,
        name: &str,
        statements: &[&str],
    ) -> String {
        let db = format!("it_mysql_edit_{name}");
        run(session, conn, &format!("DROP DATABASE IF EXISTS {db}")).await;
        run(
            session,
            conn,
            &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4"),
        )
        .await;
        exec_all(session, conn, &db, statements).await;
        db
    }

    async fn exec_all(session: &Session, conn: &Connection, db: &str, statements: &[&str]) {
        for statement in statements {
            session
                .execute(conn, statement, Some(db))
                .await
                .unwrap_or_else(|e| panic!("{statement}: {e}"));
        }
    }

    async fn query(session: &Session, conn: &Connection, db: &str, query: &str) -> QueryResult {
        session
            .execute(conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    async fn rows(session: &Session, conn: &Connection, db: &str, sql: &str) -> Vec<Vec<Value>> {
        query(session, conn, db, sql).await.rows
    }

    /// Edits in the JSON the frontend sends.
    fn edits(v: Value) -> Vec<RowEdit> {
        serde_json::from_value(v).unwrap()
    }

    fn int_key(column: &str, value: &Value) -> Value {
        json!({ "column": column, "kind": "number", "value": value })
    }

    async fn drop_db(session: Session, conn: &Connection, db: &str) {
        run(&session, conn, &format!("DROP DATABASE {db}")).await;
        session.close().await;
    }

    #[tokio::test]
    async fn mysql_edit_updates_and_deletes_in_one_apply() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let pool = session.mysql().unwrap();
        let seed = [
            "TRUNCATE items",
            "INSERT INTO items VALUES (1,'a',1,'n1',1.50),(2,'b',2,'n2',2.50),\
             (3,'c',3,'n3',3.50),(4,'d',4,'n4',4.50)",
        ];
        let db = setup(
            &session,
            &conn,
            "basic",
            &["CREATE TABLE items (id INT PRIMARY KEY, name VARCHAR(20), qty INT, note TEXT, price DECIMAL(6,2))"],
        )
        .await;
        exec_all(&session, &conn, &db, &seed).await;

        // The grid's result is what the frontend builds the edits from.
        let shown = query(
            &session,
            &conn,
            &db,
            "SELECT id, name AS label, price * 2 AS twice FROM items ORDER BY id",
        )
        .await;
        let sources = shown.sources.as_ref().unwrap();
        assert_eq!(sources[1].column.as_deref(), Some("name"));
        assert_eq!(sources[2].table, None, "a computed column has no origin");
        let id = |row: usize| int_key("id", &shown.rows[row][0]);
        let batch = edits(json!([
            { "key": [id(0)], "delete": false, "set": [
                { "column": "name", "kind": "text", "value": "it's \\ \"x\"" },
                { "column": "qty", "kind": "number", "value": null },
            ] },
            { "key": [id(1)], "delete": false, "set": [
                { "column": "price", "kind": "number", "value": "9.99" },
                { "column": "note", "kind": "text", "value": "" },
            ] },
            { "key": [id(3)], "delete": true, "set": [] },
        ]));
        let expected = vec![
            vec![
                json!(1),
                json!("it's \\ \"x\""),
                Value::Null,
                json!("n1"),
                json!("1.50"),
            ],
            vec![json!(2), json!("b"), json!(2), json!(""), json!("9.99")],
            vec![json!(3), json!("c"), json!(3), json!("n3"), json!("3.50")],
        ];
        let all = "SELECT * FROM items ORDER BY id";

        // The preview, run by hand, does what apply does.
        for statement in preview_sql(&db, "items", &batch).lines() {
            run(&session, &conn, statement).await;
        }
        assert_eq!(rows(&session, &conn, &db, all).await, expected);
        exec_all(&session, &conn, &db, &seed).await;

        let report = apply(pool, &db, "items", &batch).await.unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 2,
                deleted: 1,
                inserted: 0
            }
        );
        assert_eq!(rows(&session, &conn, &db, all).await, expected);

        drop_db(session, &conn, &db).await;
    }

    #[tokio::test]
    async fn mysql_edit_adds_rows_after_deletes_and_updates() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let pool = session.mysql().unwrap();
        let seed = [
            "TRUNCATE t",
            "INSERT INTO t (code, name) VALUES ('a', 'one'), ('b', 'two')",
        ];
        let db = setup(
            &session,
            &conn,
            "insert",
            &[
                "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, code VARCHAR(5) NOT NULL UNIQUE, \
                 name VARCHAR(20) DEFAULT 'none', pic VARBINARY(4), qty INT NOT NULL DEFAULT (1 + 1), \
                 twice INT GENERATED ALWAYS AS (qty * 2) STORED)",
                "CREATE TABLE free (id INT AUTO_INCREMENT PRIMARY KEY, note TEXT)",
            ],
        )
        .await;
        exec_all(&session, &conn, &db, &seed).await;

        // Sent new rows first: they still go in last, so 'a' is free again and then 'z' is.
        let text = |column: &str, value: Value| json!({ "column": column, "kind": "text", "value": value });
        let batch = edits(json!([
            { "key": [], "insert": true, "set": [
                text("code", json!("a")), text("name", Value::Null),
                { "column": "pic", "kind": "binary", "value": "0x00ff" },
            ] },
            { "key": [], "insert": true, "set": [
                text("code", json!("b")), text("name", json!("")),
                { "column": "qty", "kind": "number", "value": "7" },
            ] },
            { "key": [], "insert": true, "set": [text("code", json!("it's"))] },
            { "key": [int_key("id", &json!(2))], "set": [text("code", json!("z"))] },
            { "key": [int_key("id", &json!(1))], "delete": true },
        ]));
        let all = "SELECT id, code, name, HEX(pic), qty, twice FROM t ORDER BY id";
        let expected = vec![
            vec![
                json!(2),
                json!("z"),
                json!("two"),
                Value::Null,
                json!(2),
                json!(4),
            ],
            vec![
                json!(3),
                json!("a"),
                Value::Null,
                json!("00FF"),
                json!(2),
                json!(4),
            ],
            vec![
                json!(4),
                json!("b"),
                json!(""),
                Value::Null,
                json!(7),
                json!(14),
            ],
            // Left out: neither NULL nor '', the default.
            vec![
                json!(5),
                json!("it's"),
                json!("none"),
                Value::Null,
                json!(2),
                json!(4),
            ],
        ];
        for statement in preview_sql(&db, "t", &batch).lines() {
            run(&session, &conn, statement).await;
        }
        assert_eq!(rows(&session, &conn, &db, all).await, expected);
        exec_all(&session, &conn, &db, &seed).await;
        let report = apply(pool, &db, "t", &batch).await.unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 1,
                deleted: 1,
                inserted: 3
            }
        );
        assert_eq!(rows(&session, &conn, &db, all).await, expected);

        // The second new row fails: the delete and the first one are undone.
        for (bad, reason) in [
            (json!([text("code", json!("z"))]), "Duplicate entry"),
            (json!([]), "doesn't have a default value"),
            (
                json!([text("code", json!("y")), { "column": "twice", "kind": "number", "value": "1" }]),
                "generated column",
            ),
        ] {
            let batch = edits(json!([
                { "key": [int_key("id", &json!(3))], "delete": true },
                { "key": [], "insert": true, "set": [text("code", json!("new"))] },
                { "key": [], "insert": true, "set": bad },
            ]));
            let message = apply(pool, &db, "t", &batch).await.unwrap_err().to_string();
            assert!(
                message.contains("New row 2: ") && message.contains(reason),
                "{message}"
            );
            assert_eq!(rows(&session, &conn, &db, all).await, expected);
        }

        // Nothing filled in is a row where nothing is required.
        let empty = edits(json!([{ "key": [], "insert": true }]));
        run(&session, &conn, &preview_sql(&db, "free", &empty)).await;
        assert_eq!(apply(pool, &db, "free", &empty).await.unwrap().inserted, 1);
        assert_eq!(
            rows(&session, &conn, &db, "SELECT * FROM free").await,
            vec![vec![json!(1), Value::Null], vec![json!(2), Value::Null]]
        );

        drop_db(session, &conn, &db).await;
    }

    #[tokio::test]
    async fn mysql_edit_changes_nothing_when_one_row_fails() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let pool = session.mysql().unwrap();
        let db = setup(
            &session,
            &conn,
            "stale",
            &[
                "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(10), grp INT)",
                "INSERT INTO t VALUES (1,'a',1),(2,'b',1),(3,'c',2)",
            ],
        )
        .await;
        let untouched = vec![
            vec![json!(1), json!("a"), json!(1)],
            vec![json!(2), json!("b"), json!(1)],
            vec![json!(3), json!("c"), json!(2)],
        ];
        let all = "SELECT * FROM t ORDER BY id";
        let set_name = |id: i32, name: &str| {
            json!({ "key": [int_key("id", &json!(id))], "delete": false, "set": [
                { "column": "name", "kind": "text", "value": name }] })
        };
        let message = |e: AppError| match e {
            AppError::Query(m) => m,
            other => panic!("not a query error: {other:?}"),
        };

        // Someone else deletes row 2 after the grid was filled.
        let stale = edits(json!([
            set_name(1, "A"),
            set_name(2, "B"),
            { "key": [int_key("id", &json!(3))], "delete": true, "set": [] },
        ]));
        run(&session, &conn, &format!("DELETE FROM {db}.t WHERE id = 2")).await;
        let e = apply(pool, &db, "t", &stale).await.unwrap_err();
        assert_eq!(message(e), "Row 2: no row matches its primary key any more");
        assert_eq!(
            rows(&session, &conn, &db, all).await,
            vec![untouched[0].clone(), untouched[2].clone()],
            "row 1 was rolled back, row 3 was not deleted"
        );

        // A key that is not unique is refused before anything is changed.
        run(
            &session,
            &conn,
            &format!("INSERT INTO {db}.t VALUES (2,'b',1)"),
        )
        .await;
        let ambiguous = edits(json!([
            set_name(3, "Z"),
            { "key": [int_key("grp", &json!(1))], "delete": true, "set": [] },
        ]));
        let e = apply(pool, &db, "t", &ambiguous).await.unwrap_err();
        assert_eq!(message(e), "Row 2: its primary key matches several rows");
        assert_eq!(rows(&session, &conn, &db, all).await, untouched);

        // A server error names the row and its reason, and undoes the rows before it.
        let clash = edits(json!([
            set_name(1, "A"),
            { "key": [int_key("id", &json!(3))], "delete": false, "set": [
                { "column": "id", "kind": "number", "value": "1" }] },
        ]));
        let e = apply(pool, &db, "t", &clash).await.unwrap_err();
        let text = message(e);
        assert!(
            text.starts_with("Row 2: ") && text.contains("Duplicate entry"),
            "{text}"
        );
        assert_eq!(rows(&session, &conn, &db, all).await, untouched);

        // Nothing to apply, or a binary value that is not hex, never reaches the server.
        assert!(matches!(
            apply(pool, &db, "t", &[]).await,
            Err(AppError::Invalid(_))
        ));
        let not_hex = edits(
            json!([{ "key": [int_key("id", &json!(1))], "delete": false, "set": [
            { "column": "name", "kind": "binary", "value": "zz" }] }]),
        );
        assert!(matches!(
            apply(pool, &db, "t", &not_hex).await,
            Err(AppError::Invalid(m)) if m.starts_with("Row 1: column name is binary")
        ));
        assert_eq!(rows(&session, &conn, &db, all).await, untouched);

        drop_db(session, &conn, &db).await;
    }

    #[tokio::test]
    async fn mysql_edit_writes_null_and_binary_values() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let pool = session.mysql().unwrap();
        let db = setup(
            &session,
            &conn,
            "binary",
            &[
                "CREATE TABLE bin (id BINARY(4) PRIMARY KEY, data BLOB, label VARCHAR(10), \
                 flag BIT(8), name VARCHAR(10) NOT NULL)",
                "INSERT INTO bin VALUES (X'FF00FE01', X'00', 'x', b'00000001', 'n'), \
                 (X'00000002', NULL, NULL, NULL, 'm'), (X'AA000003', X'01', 'y', NULL, 'o')",
            ],
        )
        .await;

        let shown = query(&session, &conn, &db, "SELECT * FROM bin ORDER BY id").await;
        let sources = shown.sources.as_ref().unwrap();
        assert_eq!(sources[0].kind, ColumnKind::Binary);
        assert_eq!(sources[3].kind, ColumnKind::Binary);
        assert_eq!(shown.rows[2][0], json!("0xff00fe01"));
        let id =
            |row: usize| json!({ "column": "id", "kind": "binary", "value": shown.rows[row][0] });
        let batch = edits(json!([
            { "key": [id(2)], "delete": false, "set": [
                { "column": "data", "kind": "binary", "value": "0xdeadbeef" },
                { "column": "label", "kind": "text", "value": null },
                { "column": "flag", "kind": "binary", "value": "0xFF" },
                { "column": "name", "kind": "text", "value": "0x41" },
            ] },
            { "key": [id(0)], "delete": false, "set": [
                { "column": "data", "kind": "binary", "value": "0x" },
                { "column": "label", "kind": "text", "value": "filled" },
            ] },
            { "key": [id(1)], "delete": true, "set": [] },
        ]));
        let report = apply(pool, &db, "bin", &batch).await.unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 2,
                deleted: 1,
                inserted: 0
            }
        );
        assert_eq!(
            rows(
                &session,
                &conn,
                &db,
                "SELECT HEX(id), HEX(data), label, HEX(flag), name FROM bin ORDER BY id"
            )
            .await,
            vec![
                vec![
                    json!("00000002"),
                    json!(""),
                    json!("filled"),
                    Value::Null,
                    json!("m")
                ],
                vec![
                    json!("FF00FE01"),
                    json!("DEADBEEF"),
                    Value::Null,
                    json!("FF"),
                    json!("0x41")
                ],
            ],
            "binary text stays text in a text column and becomes bytes in a binary one"
        );

        // NULL into a NOT NULL column is the server's error, and nothing is changed.
        let null_name = edits(json!([
            { "key": [id(2)], "delete": false, "set": [
                { "column": "label", "kind": "text", "value": "changed" }] },
            { "key": [id(0)], "delete": false, "set": [
                { "column": "name", "kind": "text", "value": null }] },
        ]));
        let e = apply(pool, &db, "bin", &null_name).await.unwrap_err();
        assert!(e.to_string().starts_with("Row 2: "), "{e}");
        assert_eq!(
            rows(
                &session,
                &conn,
                &db,
                "SELECT label FROM bin WHERE HEX(id) = 'FF00FE01'"
            )
            .await,
            vec![vec![Value::Null]]
        );

        drop_db(session, &conn, &db).await;
    }

    #[tokio::test]
    async fn mysql_edit_finds_rows_by_a_composite_key_beyond_2_pow_53() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let pool = session.mysql().unwrap();
        let db = setup(
            &session,
            &conn,
            "composite",
            &[
                "CREATE TABLE pairs (id BIGINT UNSIGNED, tag VARCHAR(10), v VARCHAR(10), PRIMARY KEY (id, tag))",
                "INSERT INTO pairs VALUES (9007199254740992,'x','a'), (9007199254740993,'x','b'), \
                 (9007199254740993,'y','c'), (18446744073709551615,'z','d')",
            ],
        )
        .await;

        let shown = query(
            &session,
            &conn,
            &db,
            "SELECT id, tag, v FROM pairs ORDER BY id, tag",
        )
        .await;
        assert_eq!(
            shown.rows[1][0],
            json!("9007199254740993"),
            "beyond 2^53 arrives as text"
        );
        let key = |row: usize| {
            json!([
                { "column": "id", "kind": "number", "value": shown.rows[row][0] },
                { "column": "tag", "kind": "text", "value": shown.rows[row][1] },
            ])
        };
        let batch = edits(json!([
            { "key": key(1), "delete": false, "set": [
                { "column": "v", "kind": "text", "value": "B" }] },
            // The key itself may change: the original values find the row.
            { "key": key(2), "delete": false, "set": [
                { "column": "tag", "kind": "text", "value": "w" }] },
            { "key": key(3), "delete": true, "set": [] },
        ]));
        let report = apply(pool, &db, "pairs", &batch).await.unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 2,
                deleted: 1,
                inserted: 0
            }
        );
        assert_eq!(
            rows(
                &session,
                &conn,
                &db,
                "SELECT CAST(id AS CHAR), tag, v FROM pairs ORDER BY id, tag"
            )
            .await,
            vec![
                vec![json!("9007199254740992"), json!("x"), json!("a")],
                vec![json!("9007199254740993"), json!("w"), json!("c")],
                vec![json!("9007199254740993"), json!("x"), json!("B")],
            ],
            "2^53 + 1 is not mistaken for 2^53"
        );

        drop_db(session, &conn, &db).await;
    }

    #[tokio::test]
    async fn mysql_edit_sources_name_the_table_use() {
        if !enabled() {
            return;
        }
        let conn = root();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let db = setup(
            &session,
            &conn,
            "sources",
            &[
                "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(10))",
                "INSERT INTO t VALUES (1,'a')",
                "CREATE VIEW v AS SELECT id, name FROM t",
            ],
        )
        .await;
        let origin = |r: &QueryResult| {
            r.sources
                .as_ref()
                .unwrap()
                .iter()
                .map(|s| (s.table.clone(), s.alias.clone()))
                .collect::<Vec<_>>()
        };
        let some = |table: &str, alias: &str| (Some(table.to_string()), Some(alias.to_string()));

        let plain = query(&session, &conn, &db, "SELECT * FROM t").await;
        assert_eq!(origin(&plain), vec![some("t", "t"), some("t", "t")]);
        let aliased = query(&session, &conn, &db, "SELECT * FROM t AS x").await;
        assert_eq!(origin(&aliased), vec![some("t", "x"), some("t", "x")]);
        // A self join uses one table twice; the aliases tell the two apart.
        let joined = query(
            &session,
            &conn,
            &db,
            "SELECT a.id, b.name FROM t a JOIN t b ON b.id = a.id",
        )
        .await;
        assert_eq!(origin(&joined), vec![some("t", "a"), some("t", "b")]);
        let view = query(&session, &conn, &db, "SELECT * FROM v").await;
        // A view is its own origin (it has no primary key, so it is never editable).
        assert_eq!(origin(&view), vec![some("v", "v"), some("v", "v")]);

        drop_db(session, &conn, &db).await;
    }
}

// --- MongoDB result editing ---
// Each test works in its own `it_mongo_edit_*` database and drops it at the end;
// seed data is never touched.

mod mongo_edit_it {
    use dbique_lib::db::mongo::tools::{DocumentEdit, EditReport, apply_edits};
    use mongodb::bson::oid::ObjectId;
    use mongodb::bson::{DateTime, Decimal128};

    use super::*;

    async fn fresh(tag: &str) -> (Session, Connection, String) {
        let (session, conn) = mt_session().await;
        (
            session,
            conn,
            format!("it_mongo_edit_{tag}_{}", &uuid_like()[3..]),
        )
    }

    async fn finish(session: Session, db: &str) {
        session.mongo().unwrap().database(db).drop().await.unwrap();
        session.close().await;
    }

    fn edit(value: Value) -> DocumentEdit {
        serde_json::from_value(value).unwrap()
    }

    fn dec(text: &str) -> Decimal128 {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn mongo_edit_set_keeps_bson_types_and_reaches_nested_paths() {
        if !enabled() {
            return;
        }
        let (session, conn, db) = fresh("set").await;
        let client = session.mongo().unwrap();
        let oid = ObjectId::parse_str("65f0000000000000000000a1").unwrap();
        mt_insert(
            client,
            &db,
            "c",
            vec![doc! {
                "_id": oid, "i": 1_i32, "l": 2_i64, "d": 3.5_f64, "dec": dec("1.5"),
                "when": DateTime::from_millis(1_700_000_000_000), "ref": oid, "s": "old",
                "b": true, "nested": { "a": { "b": [1_i32, 2_i32] } }, "untouched": 9_i64,
            }],
        )
        .await;

        // The id is taken from what the app shows: canonical Extended JSON.
        let shown = session
            .execute(&conn, r#"{"find": "c"}"#, Some(&db))
            .await
            .unwrap();
        let id = shown.documents.as_ref().unwrap()[0]["_id"].clone();
        assert_eq!(id, json!({ "$oid": "65f0000000000000000000a1" }));

        let report = apply_edits(
            client,
            &db,
            "c",
            vec![edit(json!({
                "id": id,
                "set": {
                    "i": { "$numberInt": "10" },
                    "l": { "$numberLong": "20" },
                    "d": { "$numberDouble": "30.5" },
                    "dec": { "$numberDecimal": "40.25" },
                    "when": { "$date": { "$numberLong": "1710000000123" } },
                    "ref": { "$oid": "65f0000000000000000000a2" },
                    "s": "new",
                    "b": false,
                    "nested.a.b.1": { "$numberInt": "7" },
                },
            }))],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            mt_all(client, &db, "c").await,
            vec![doc! {
                "_id": oid, "i": 10_i32, "l": 20_i64, "d": 30.5_f64, "dec": dec("40.25"),
                "when": DateTime::from_millis(1_710_000_000_123),
                "ref": ObjectId::parse_str("65f0000000000000000000a2").unwrap(), "s": "new",
                "b": false, "nested": { "a": { "b": [1_i32, 7_i32] } }, "untouched": 9_i64,
            }]
        );
        finish(session, &db).await;
    }

    #[tokio::test]
    async fn mongo_edit_replaces_and_deletes_by_id() {
        if !enabled() {
            return;
        }
        let (session, _conn, db) = fresh("repl").await;
        let client = session.mongo().unwrap();
        mt_insert(
            client,
            &db,
            "c",
            vec![
                doc! { "_id": "one", "a": 1_i32, "gone": true },
                doc! { "_id": 2_i64, "a": 2_i32 },
                doc! { "_id": 3_i32, "a": 3_i32 },
            ],
        )
        .await;

        let report = apply_edits(
            client,
            &db,
            "c",
            vec![
                edit(json!({ "id": "one", "replace": { "_id": "one", "b": { "$numberLong": "5" } } })),
                edit(json!({ "id": { "$numberLong": "2" }, "delete": true })),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            EditReport {
                updated: 0,
                replaced: 1,
                deleted: 1
            }
        );
        // A replacement keeps its _id and loses the fields it no longer has.
        assert_eq!(
            mt_all(client, &db, "c").await,
            vec![
                doc! { "_id": 3_i32, "a": 3_i32 },
                doc! { "_id": "one", "b": 5_i64 }
            ]
        );

        // A replacement that names another _id is refused before anything runs.
        let refused = apply_edits(
            client,
            &db,
            "c",
            vec![
                edit(json!({ "id": { "$numberInt": "3" }, "delete": true })),
                edit(json!({ "id": "one", "replace": { "_id": "two" } })),
            ],
        )
        .await;
        assert!(matches!(refused, Err(AppError::Invalid(_))), "{refused:?}");
        assert_eq!(mt_all(client, &db, "c").await.len(), 2);
        finish(session, &db).await;
    }

    #[tokio::test]
    async fn mongo_edit_with_a_missing_id_changes_nothing() {
        if !enabled() {
            return;
        }
        let (session, _conn, db) = fresh("gone").await;
        let client = session.mongo().unwrap();
        let docs = vec![
            doc! { "_id": 1_i32, "a": 1_i32 },
            doc! { "_id": 2_i32, "a": 2_i32 },
        ];
        mt_insert(client, &db, "c", docs.clone()).await;

        let result = apply_edits(
            client,
            &db,
            "c",
            vec![
                edit(
                    json!({ "id": { "$numberInt": "1" }, "set": { "a": { "$numberInt": "10" } } }),
                ),
                edit(json!({ "id": { "$numberInt": "2" }, "delete": true })),
                edit(
                    json!({ "id": { "$numberInt": "99" }, "set": { "a": { "$numberInt": "0" } } }),
                ),
            ],
        )
        .await;
        let Err(AppError::NotFound(message)) = result else {
            panic!("expected NotFound, got {result:?}");
        };
        assert!(message.contains("99"), "{message}");
        assert!(message.contains("Nothing was changed"), "{message}");
        assert_eq!(mt_all(client, &db, "c").await, docs);
        finish(session, &db).await;
    }

    #[tokio::test]
    async fn mongo_edit_stops_at_the_first_failure_and_says_how_far_it_got() {
        if !enabled() {
            return;
        }
        let (session, _conn, db) = fresh("stop").await;
        let client = session.mongo().unwrap();
        mt_insert(
            client,
            &db,
            "c",
            (1..=3_i32).map(|i| doc! { "_id": i, "a": i }).collect(),
        )
        .await;

        // The server refuses to change an _id; the edit before it is in, the one after is not.
        let result = apply_edits(
            client,
            &db,
            "c",
            vec![
                edit(
                    json!({ "id": { "$numberInt": "1" }, "set": { "a": { "$numberInt": "10" } } }),
                ),
                edit(
                    json!({ "id": { "$numberInt": "2" }, "set": { "_id": { "$numberInt": "5" } } }),
                ),
                edit(
                    json!({ "id": { "$numberInt": "3" }, "set": { "a": { "$numberInt": "30" } } }),
                ),
            ],
        )
        .await;
        let Err(AppError::Query(message)) = result else {
            panic!("expected Query, got {result:?}");
        };
        assert!(message.contains("Stopped at _id 2:"), "{message}");
        assert!(message.contains("1 of 3 edits were applied"), "{message}");
        assert_eq!(
            mt_all(client, &db, "c").await,
            vec![
                doc! { "_id": 1_i32, "a": 10_i32 },
                doc! { "_id": 2_i32, "a": 2_i32 },
                doc! { "_id": 3_i32, "a": 3_i32 },
            ]
        );
        finish(session, &db).await;
    }
}
