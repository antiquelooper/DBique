//! Whole-result export: the statement or command of a result runs again
//! and every row goes to a file, not just the 1000 the grid holds. Runs against the databases in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Each test works in its own
//! `it_results_export_*` database and drops it at the end.

use std::io::Read;
use std::path::Path;

use dbique_lib::db::Session;
use dbique_lib::db::mongo::exec::Job as MongoJob;
use dbique_lib::db::mongo::tools::query_export as mongo_export;
use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::tools::query_export as mysql_export;
use dbique_lib::db::result_export::{ROW_CAP, ResultFormat};
use dbique_lib::store::{Connection, Kind};
use mongodb::bson::{Bson, Document, doc};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
const ROWS: u64 = 5000;

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, port: u16, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: Some("root".into()),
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

const FORMATS: [(ResultFormat, &str); 3] = [
    (ResultFormat::Csv, "csv"),
    (ResultFormat::Json, "json"),
    (ResultFormat::Xlsx, "xlsx"),
];

// ---- Reading the files back ----

/// RFC 4180 records; an unquoted empty field is `None` (NULL), a quoted empty one `Some("")`.
fn parse_csv(text: &str) -> Vec<Vec<Option<String>>> {
    fn end(field: &mut String, quoted: &mut bool) -> Option<String> {
        let text = std::mem::take(field);
        (std::mem::take(quoted) || !text.is_empty()).then_some(text)
    }
    let (mut records, mut record) = (Vec::new(), Vec::new());
    let (mut field, mut quoted, mut inside) = (String::new(), false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (inside, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => inside = false,
            (true, c) => field.push(c),
            (false, '"') => (inside, quoted) = (true, true),
            (false, ',') => record.push(end(&mut field, &mut quoted)),
            (false, '\n') => {
                record.push(end(&mut field, &mut quoted));
                records.push(std::mem::take(&mut record));
            }
            (false, c) => field.push(c),
        }
    }
    records
}

fn sheet_xml(path: &Path) -> String {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut xml = String::new();
    zip.by_name("xl/worksheets/sheet1.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    xml
}

fn unescape(xml: &str) -> String {
    xml.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#xA;", "\n")
        .replace("&amp;", "&")
}

/// The text of a number or inline-string cell (`B12`); `None` for a blank cell.
fn cell(xml: &str, at: &str) -> Option<String> {
    let start = xml.find(&format!("<c r=\"{at}\""))?;
    let cell = &xml[start..start + xml[start..].find("</c>")?];
    let body = &cell[cell.find('>')? + 1..];
    let inner = match body.strip_prefix("<v>") {
        Some(v) => v.strip_suffix("</v>")?,
        None => {
            let t = body.strip_prefix("<is><t")?;
            &t[t.find('>')? + 1..t.rfind("</t>")?]
        }
    };
    Some(unescape(inner))
}

fn rows_in(xml: &str) -> usize {
    xml.matches("<row ").count()
}

/// No `.dbique-part` file is left beside `path`.
fn assert_clean(path: &Path) {
    let part = format!("{}.dbique-part", path.display());
    assert!(!Path::new(&part).exists(), "{part} was left behind");
}

// ---- MySQL ----

async fn mysql_db(session: &Session, conn: &Connection, db: &str) {
    for sql in [
        format!("DROP DATABASE IF EXISTS {db}"),
        format!("CREATE DATABASE {db}"),
    ] {
        session.execute(conn, &sql, None).await.unwrap();
    }
}

const BIG_QUERY: &str = "SELECT id, name, amount, note, bin, at, big FROM t ORDER BY id";

/// 5000 rows with the awkward values of the table export: NULL, '', commas, quotes, line breaks,
/// DECIMAL, binary, DATETIME and a BIGINT past 2^53.
async fn mysql_big_table(session: &Session, conn: &Connection, db: &str) {
    mysql_db(session, conn, db).await;
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(60), amount DECIMAL(10,2), note TEXT, \
         bin VARBINARY(8), at DATETIME, big BIGINT UNSIGNED)"
            .to_string(),
        format!(
            r#"INSERT INTO t SELECT n,
                 IF(n % 11 = 0, CONCAT('a,"b"\n', n), CONCAT('name ', n)),
                 n / 4,
                 IF(n % 7 = 0, NULL, IF(n % 13 = 0, '', CONCAT('note ', n))),
                 UNHEX(LPAD(HEX(n), 8, '0')),
                 TIMESTAMP('2024-01-01 00:00:00') + INTERVAL n SECOND,
                 18446744073709551615 - n
               FROM (SELECT CAST(@n := @n + 1 AS UNSIGNED) AS n
                     FROM information_schema.COLUMNS a, information_schema.COLUMNS b,
                          (SELECT @n := 0) init LIMIT {ROWS}) q"#
        ),
    ] {
        session.execute(conn, &sql, Some(db)).await.unwrap();
    }
}

#[tokio::test]
async fn mysql_query_export_writes_every_row_in_each_format() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let db = "it_results_export_mysql_all";
    mysql_big_table(&session, &conn, db).await;
    let dir = tempfile::tempdir().unwrap();

    for (format, ext) in FORMATS {
        let path = dir.path().join(format!("big.{ext}"));
        let report = mysql_export::export_query(
            pool,
            Some(db),
            BIG_QUERY,
            format,
            &path,
            ROW_CAP,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, ROWS, "{ext}");
        assert!(!report.capped && report.clipped_cells == 0, "{ext}");
        assert_eq!(
            report.bytes,
            std::fs::metadata(&path).unwrap().len(),
            "{ext}"
        );
        assert_clean(&path);
    }

    // CSV: header, NULL is an empty field, '' is `""`, binary is hex, DATETIME keeps its space.
    let csv = parse_csv(&std::fs::read_to_string(dir.path().join("big.csv")).unwrap());
    assert_eq!(csv.len(), ROWS as usize + 1);
    let some = |s: &str| Some(s.to_string());
    assert_eq!(
        csv[0],
        ["id", "name", "amount", "note", "bin", "at", "big"].map(some)
    );
    assert_eq!(
        csv[1],
        [
            "1",
            "name 1",
            "0.25",
            "note 1",
            "0x00000001",
            "2024-01-01 00:00:01",
            "18446744073709551614"
        ]
        .map(some)
    );
    assert_eq!(csv[7][3], None, "NULL");
    assert_eq!(csv[13][3], some(""), "empty string");
    assert_eq!(csv[11][1], some("a,\"b\"\n11"), "comma, quotes, line break");
    assert_eq!(csv[ROWS as usize][0], some("5000"));

    // JSON: objects keyed by column name, values as in the grid.
    let json: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("big.json")).unwrap())
            .unwrap();
    assert_eq!(json.len(), ROWS as usize);
    assert_eq!(
        json[0],
        json!({"id": 1, "name": "name 1", "amount": "0.25", "note": "note 1",
               "bin": "0x00000001", "at": "2024-01-01T00:00:01", "big": "18446744073709551614"})
    );
    assert_eq!(json[6]["note"], Value::Null);
    assert_eq!(json[12]["note"], json!(""));
    assert_eq!(json[10]["name"], json!("a,\"b\"\n11"));
    assert_eq!(json[4999]["id"], json!(5000));

    // Excel: numbers stay numbers, text and 20-digit integers stay text, NULL is a blank cell.
    let xml = sheet_xml(&dir.path().join("big.xlsx"));
    assert_eq!(rows_in(&xml), ROWS as usize + 1);
    assert_eq!(cell(&xml, "A1").as_deref(), Some("id"));
    assert_eq!(cell(&xml, "A2").as_deref(), Some("1"));
    assert!(xml.contains("<c r=\"A2\"") && !xml.contains("<c r=\"A2\" t="));
    assert_eq!(cell(&xml, "B2").as_deref(), Some("name 1"));
    assert_eq!(cell(&xml, "C2").as_deref(), Some("0.25"));
    assert_eq!(cell(&xml, "E2").as_deref(), Some("0x00000001"));
    assert_eq!(cell(&xml, "F2").as_deref(), Some("2024-01-01 00:00:01"));
    assert_eq!(cell(&xml, "G2").as_deref(), Some("18446744073709551614"));
    assert!(
        xml.contains("<c r=\"G2\" t=\"inlineStr\""),
        "too long for a double: text"
    );
    assert_eq!(cell(&xml, "D8"), None, "NULL");
    assert_eq!(cell(&xml, "B12").as_deref(), Some("a,\"b\"\n11"));
    assert_eq!(cell(&xml, "A5001").as_deref(), Some("5000"));

    session
        .execute(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn mysql_query_export_stops_at_the_cap_and_says_so() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let db = "it_results_export_mysql_cap";
    mysql_big_table(&session, &conn, db).await;
    let dir = tempfile::tempdir().unwrap();

    for (format, ext) in FORMATS {
        let path = dir.path().join(format!("capped.{ext}"));
        let report = mysql_export::export_query(
            pool,
            Some(db),
            BIG_QUERY,
            format,
            &path,
            100,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!((report.rows, report.capped), (100, true), "{ext}");
        let text_rows = match format {
            ResultFormat::Csv => parse_csv(&std::fs::read_to_string(&path).unwrap()).len() - 1,
            ResultFormat::Json => {
                serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(&path).unwrap())
                    .unwrap()
                    .len()
            }
            ResultFormat::Xlsx => rows_in(&sheet_xml(&path)) - 1,
        };
        assert_eq!(text_rows, 100, "{ext}");

        // A result that is exactly as long as the cap is not cut.
        let exact = dir.path().join(format!("exact.{ext}"));
        let report = mysql_export::export_query(
            pool,
            Some(db),
            BIG_QUERY,
            format,
            &exact,
            ROWS,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!((report.rows, report.capped), (ROWS, false), "{ext}");
    }

    session
        .execute(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn mysql_query_export_cuts_cells_to_what_excel_holds() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let db = "it_results_export_mysql_clip";
    mysql_db(&session, &conn, db).await;
    session
        .execute(&conn, "CREATE TABLE t (id INT, body LONGTEXT)", Some(db))
        .await
        .unwrap();
    session
        .execute(
            &conn,
            "INSERT INTO t VALUES (1, REPEAT('x', 40000)), (2, 'short')",
            Some(db),
        )
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();

    let path = dir.path().join("clip.xlsx");
    let report = mysql_export::export_query(
        pool,
        Some(db),
        "SELECT id, body FROM t ORDER BY id",
        ResultFormat::Xlsx,
        &path,
        ROW_CAP,
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.rows, report.clipped_cells), (2, 1));
    let xml = sheet_xml(&path);
    assert_eq!(cell(&xml, "B2").map(|s| s.len()), Some(32_767));
    assert_eq!(cell(&xml, "B3").as_deref(), Some("short"));

    // CSV and JSON keep the whole value.
    let csv = dir.path().join("clip.csv");
    let report = mysql_export::export_query(
        pool,
        Some(db),
        "SELECT id, body FROM t ORDER BY id",
        ResultFormat::Csv,
        &csv,
        ROW_CAP,
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.clipped_cells, 0);
    assert_eq!(
        parse_csv(&std::fs::read_to_string(&csv).unwrap())[1][1]
            .as_ref()
            .map(|s| s.len()),
        Some(40_000)
    );

    session
        .execute(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn mysql_query_export_names_duplicate_columns_and_refuses_writes() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let db = "it_results_export_mysql_misc";
    mysql_db(&session, &conn, db).await;
    for sql in [
        "CREATE TABLE a (id INT, v INT)",
        "CREATE TABLE b (id INT, v INT)",
        "INSERT INTO a VALUES (1, 10)",
        "INSERT INTO b VALUES (1, 20)",
    ] {
        session.execute(&conn, sql, Some(db)).await.unwrap();
    }
    let dir = tempfile::tempdir().unwrap();

    // A join repeats names; JSON keeps both values instead of overwriting one.
    let path = dir.path().join("join.json");
    mysql_export::export_query(
        pool,
        Some(db),
        "SELECT a.id, a.v, b.id, b.v FROM a JOIN b ON a.id = b.id",
        ResultFormat::Json,
        &path,
        ROW_CAP,
        &Job::default(),
    )
    .await
    .unwrap();
    let json: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        json,
        [json!({"id": 1, "v": 10, "id_2": 1, "v_2": 20})],
        "duplicate names"
    );

    // A statement that writes would run twice: it is refused and nothing changes.
    for sql in [
        "INSERT INTO a VALUES (2, 11)",
        "CALL nothing()",
        "SELECT 1; DELETE FROM a",
    ] {
        let path = dir.path().join("refused.csv");
        let err = mysql_export::export_query(
            pool,
            Some(db),
            sql,
            ResultFormat::Csv,
            &path,
            ROW_CAP,
            &Job::default(),
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("Only statements that read"),
            "{sql}: {err}"
        );
        assert!(!path.exists());
    }
    let left = session
        .execute(&conn, "SELECT COUNT(*) FROM a", Some(db))
        .await
        .unwrap();
    assert_eq!(left.rows, [vec![json!(1)]]);

    session
        .execute(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn mysql_query_export_failure_leaves_no_file_and_keeps_the_old_one() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mysql, 33306, "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let db = "it_results_export_mysql_fail";
    mysql_big_table(&session, &conn, db).await;
    let dir = tempfile::tempdir().unwrap();

    // The subquery fails on row 4000, after thousands of rows were read.
    let failing = "SELECT IF(id = 4000, (SELECT 1 UNION SELECT 2), id) AS x FROM t ORDER BY id";
    for (format, ext) in FORMATS {
        let path = dir.path().join(format!("fail.{ext}"));
        std::fs::write(&path, "keep me").unwrap();
        let err = mysql_export::export_query(
            pool,
            Some(db),
            failing,
            format,
            &path,
            ROW_CAP,
            &Job::default(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("more than 1 row"), "{ext}: {err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep me", "{ext}");
        assert_clean(&path);
        // And with nothing to replace, nothing appears.
        let fresh = dir.path().join(format!("fresh.{ext}"));
        mysql_export::export_query(
            pool,
            Some(db),
            failing,
            format,
            &fresh,
            ROW_CAP,
            &Job::default(),
        )
        .await
        .unwrap_err();
        assert!(!fresh.exists(), "{ext}");
        assert_clean(&fresh);
    }

    session
        .execute(&conn, &format!("DROP DATABASE {db}"), None)
        .await
        .unwrap();
}

// ---- MongoDB ----

fn mongo_docs() -> Vec<Document> {
    (1..=ROWS as i32)
        .map(|i| {
            let mut d = doc! {
                "_id": i,
                "name": format!("doc {i}, \"quoted\""),
                "n": i,
                "ok": i % 2 == 0,
                "nested": { "a": i, "list": [1, 2] },
            };
            // Present on some documents only: a blank cell elsewhere.
            if i % 5 == 0 {
                d.insert("extra", "only here");
            }
            if i == 3 {
                d.insert("big", Bson::Int64((1 << 53) + 1));
                d.insert("nothing", Bson::Null);
            }
            d
        })
        .collect()
}

#[tokio::test]
async fn mongo_query_export_writes_every_document_in_each_format() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mongodb, 37017, "shop");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let client = session.mongo().unwrap();
    let db = "it_results_export_mongo";
    client.database(db).drop().await.unwrap();
    let docs = mongo_docs();
    client
        .database(db)
        .collection::<Document>("docs")
        .insert_many(docs.clone())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (command, collection) = mongo_export::read_command(
        r#"{"find": "docs", "filter": {"n": {"$gte": 1}}, "sort": {"_id": 1}}"#,
    )
    .unwrap();
    assert_eq!(collection, "docs");

    for (format, ext) in FORMATS {
        let path = dir.path().join(format!("docs.{ext}"));
        let report = mongo_export::export_query(
            client,
            db,
            &command,
            format,
            &path,
            ROW_CAP,
            &MongoJob::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.rows, ROWS, "{ext}");
        assert!(!report.capped, "{ext}");
        assert_eq!(
            report.bytes,
            std::fs::metadata(&path).unwrap().len(),
            "{ext}"
        );
        assert_clean(&path);
    }

    // JSON is relaxed Extended JSON that reads back as the documents that were stored.
    let text = std::fs::read_to_string(dir.path().join("docs.json")).unwrap();
    let back: Vec<Document> = serde_json::from_str::<Vec<Value>>(&text)
        .unwrap()
        .into_iter()
        .map(|v| match Bson::try_from(v).unwrap() {
            Bson::Document(d) => d,
            other => panic!("not a document: {other}"),
        })
        .collect();
    assert_eq!(back, docs);

    // CSV: the union of top-level fields in first-seen order; nested values are JSON text.
    let csv = parse_csv(&std::fs::read_to_string(dir.path().join("docs.csv")).unwrap());
    assert_eq!(csv.len(), ROWS as usize + 1);
    let some = |s: &str| Some(s.to_string());
    assert_eq!(
        csv[0],
        [
            "_id", "name", "n", "ok", "nested", "big", "nothing", "extra"
        ]
        .map(some)
    );
    assert_eq!(csv[1][1], some("doc 1, \"quoted\""));
    assert_eq!(csv[1][7], None, "missing field");
    assert_eq!(csv[5][7], some("only here"));
    assert_eq!(csv[2][3], some("true"));
    assert_eq!(csv[1][4], some(r#"{"a":1,"list":[1,2]}"#));
    assert_eq!(csv[3][5], some("9007199254740993"));
    assert_eq!(csv[3][6], None, "null");

    // Excel: numbers, booleans and text keep their types; a missing field is a blank cell.
    let xml = sheet_xml(&dir.path().join("docs.xlsx"));
    assert_eq!(rows_in(&xml), ROWS as usize + 1);
    assert_eq!(cell(&xml, "A1").as_deref(), Some("_id"));
    assert_eq!(cell(&xml, "A2").as_deref(), Some("1"));
    assert!(!xml.contains("<c r=\"A2\" t="), "a number");
    assert_eq!(cell(&xml, "B2").as_deref(), Some("doc 1, \"quoted\""));
    assert!(
        xml.contains("<c r=\"D3\" t=\"b\"><v>1</v></c>"),
        "a boolean"
    );
    assert_eq!(cell(&xml, "H2"), None, "missing field");
    assert_eq!(cell(&xml, "H6").as_deref(), Some("only here"));
    assert_eq!(cell(&xml, "E2").as_deref(), Some(r#"{"a":1,"list":[1,2]}"#));
    assert_eq!(cell(&xml, "F4").as_deref(), Some("9007199254740993"));
    assert!(
        xml.contains("<c r=\"F4\" t=\"inlineStr\""),
        "past 2^53: text"
    );
    assert_eq!(cell(&xml, "G4"), None, "null");

    client.database(db).drop().await.unwrap();
}

#[tokio::test]
async fn mongo_query_export_follows_the_query_not_the_collection() {
    if !enabled() {
        return;
    }
    let conn = conn(Kind::Mongodb, 37017, "shop");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let client = session.mongo().unwrap();
    let db = "it_results_export_mongo_query";
    client.database(db).drop().await.unwrap();
    client
        .database(db)
        .collection::<Document>("docs")
        .insert_many(mongo_docs())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();

    let json = |path: &Path| -> Vec<Document> {
        serde_json::from_str::<Vec<Value>>(&std::fs::read_to_string(path).unwrap())
            .unwrap()
            .into_iter()
            .map(|v| match Bson::try_from(v).unwrap() {
                Bson::Document(d) => d,
                other => panic!("not a document: {other}"),
            })
            .collect()
    };

    // A filter, a sort and a limit are the server's to apply.
    let (find, _) = mongo_export::read_command(
        r#"{"find": "docs", "filter": {"n": {"$gt": 4000}}, "sort": {"n": -1}, "limit": 1500}"#,
    )
    .unwrap();
    let path = dir.path().join("find.json");
    let report = mongo_export::export_query(
        client,
        db,
        &find,
        ResultFormat::Json,
        &path,
        ROW_CAP,
        &MongoJob::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 1000 /* 4001..=5000 */);
    let found = json(&path);
    assert_eq!(found[0].get_i32("n"), Ok(5000));
    assert_eq!(found[999].get_i32("n"), Ok(4001));

    // An aggregation, with the cursor the server requires added for it.
    let (aggregate, _) = mongo_export::read_command(
        r#"{"aggregate": "docs", "pipeline": [{"$match": {"n": {"$lte": 50}}}, {"$sort": {"n": 1}}]}"#,
    )
    .unwrap();
    let path = dir.path().join("aggregate.json");
    let report = mongo_export::export_query(
        client,
        db,
        &aggregate,
        ResultFormat::Json,
        &path,
        ROW_CAP,
        &MongoJob::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 50);

    // The cap, and an empty result.
    let path = dir.path().join("capped.csv");
    let report = mongo_export::export_query(
        client,
        db,
        &find,
        ResultFormat::Csv,
        &path,
        10,
        &MongoJob::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.rows, report.capped), (10, true));
    assert_eq!(
        parse_csv(&std::fs::read_to_string(&path).unwrap()).len(),
        11
    );
    let (none, _) = mongo_export::read_command(r#"{"find": "docs", "filter": {"n": -1}}"#).unwrap();
    let path = dir.path().join("none.json");
    let report = mongo_export::export_query(
        client,
        db,
        &none,
        ResultFormat::Json,
        &path,
        ROW_CAP,
        &MongoJob::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "[]");

    // A command the server refuses fails before any file appears.
    let (bad, _) =
        mongo_export::read_command(r#"{"find": "docs", "filter": {"$nope": 1}}"#).unwrap();
    for (format, ext) in FORMATS {
        let path = dir.path().join(format!("bad.{ext}"));
        mongo_export::export_query(
            client,
            db,
            &bad,
            format,
            &path,
            ROW_CAP,
            &MongoJob::default(),
        )
        .await
        .unwrap_err();
        assert!(!path.exists(), "{ext}");
        assert_clean(&path);
    }

    client.database(db).drop().await.unwrap();
}
