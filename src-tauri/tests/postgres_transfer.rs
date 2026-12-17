//! PostgreSQL export (table and whole result) and CSV import against the `postgres` service in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Each test works in database `dbique`,
//! in its own schema `it_pg_transfer_<name>`, dropped first and last.

use std::path::Path;
use std::time::{Duration, Instant};

use dbique_lib::db::mysql::exec::Runs;
use dbique_lib::db::mysql::tools::transfer::{ExportFormat, ImportOptions};
use dbique_lib::db::postgres::Db;
use dbique_lib::db::postgres::exec::cancel;
use dbique_lib::db::postgres::tools::transfer::{
    export_query, export_table, import_csv, import_pick,
};
use dbique_lib::db::result_export::ResultFormat;
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
const DATABASE: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port: 35432,
        username: Some("postgres".into()),
        database: Some(DATABASE.into()),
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

/// A session on database `dbique` with the empty schema `it_pg_transfer_<name>` to write in.
struct Ctx {
    session: Session,
    conn: Connection,
    schema: String,
    runs: Runs,
    dir: tempfile::TempDir,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let conn = conn();
        let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
        let schema = format!("it_pg_transfer_{name}");
        for sql in [
            format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            format!("CREATE SCHEMA {schema}"),
        ] {
            session.execute(&conn, &sql, None).await.unwrap();
        }
        Some(Self {
            session,
            conn,
            schema,
            runs: Runs::default(),
            dir: tempfile::tempdir().unwrap(),
        })
    }

    fn pg(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    async fn sql(&self, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, None)
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    /// Several statements in one go (a replayed export file).
    async fn batch(&self, text: &str) {
        let c = self.pg().get(Some(DATABASE)).await.unwrap();
        c.batch_execute(text)
            .await
            .unwrap_or_else(|e| panic!("{e}: {text}"));
        c.release();
    }

    async fn count(&self, table: &str) -> i64 {
        let r = self
            .sql(&format!("SELECT count(*) FROM {}.{}", self.schema, table))
            .await;
        r.rows[0][0].as_i64().unwrap()
    }

    async fn export(&self, table: &str, format: ExportFormat, file: &str) -> String {
        let path = self.file(file);
        let job = self.runs.start(file);
        let report = export_table(
            self.pg(),
            DATABASE,
            &self.schema,
            table,
            format,
            &path,
            &job,
        )
        .await
        .unwrap_or_else(|e| panic!("{table}: {e}"));
        assert_eq!(report.path, path.display().to_string());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(report.bytes, text.len() as u64);
        text
    }

    async fn query_export(
        &self,
        query: &str,
        format: ResultFormat,
        file: &str,
        cap: u64,
    ) -> dbique_lib::error::Result<dbique_lib::db::result_export::ResultExportReport> {
        let job = self.runs.start(file);
        export_query(
            self.pg(),
            Some(DATABASE),
            None,
            query,
            format,
            &self.file(file),
            cap,
            &job,
        )
        .await
    }

    async fn done(self) {
        let drop = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        self.session.execute(&self.conn, &drop, None).await.unwrap();
        self.session.close().await;
    }
}

/// Numeric, boolean, bytea, jsonb, timestamp, text and array columns, with NULLs and an empty
/// string among the rows.
async fn items(ctx: &Ctx) {
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE TABLE {s}.items (id integer PRIMARY KEY, price numeric(10,2), flag boolean, \
         data bytea, doc jsonb, seen timestamp, note text, tags text[])"
    ))
    .await;
    ctx.sql(&format!(
        "INSERT INTO {s}.items VALUES \
         (1, 12.5, true, '\\xdeadbeef', '{{\"a\": 1}}', '2026-12-03 04:45:01.5', \
          'it''s, \"quoted\"', '{{a,b}}'), \
         (2, NULL, false, NULL, NULL, NULL, NULL, NULL), \
         (3, 0.1, NULL, '\\x', '[]', '1999-01-01', '', '{{}}')"
    ))
    .await;
}

const ITEMS_CSV: &str = "id,price,flag,data,doc,seen,note,tags\n\
    1,12.50,true,\\xdeadbeef,\"{\"\"a\"\": 1}\",2026-12-03 04:45:01.5,\"it's, \"\"quoted\"\"\",\"{a,b}\"\n\
    2,,false,,,,,\n\
    3,0.10,,\\x,[],1999-01-01 00:00:00,\"\",{}\n";

#[tokio::test]
async fn exports_a_table_as_csv_json_and_sql() {
    let Some(ctx) = Ctx::new("export").await else {
        return;
    };
    items(&ctx).await;

    assert_eq!(
        ctx.export("items", ExportFormat::Csv, "a.csv").await,
        ITEMS_CSV
    );

    let json: Value =
        serde_json::from_str(&ctx.export("items", ExportFormat::Json, "a.json").await).unwrap();
    assert_eq!(
        json,
        json!([
            {"id": 1, "price": "12.50", "flag": true, "data": "0xdeadbeef", "doc": "{\"a\": 1}",
             "seen": "2026-12-03 04:45:01.5", "note": "it's, \"quoted\"", "tags": "{a,b}"},
            {"id": 2, "price": null, "flag": false, "data": null, "doc": null,
             "seen": null, "note": null, "tags": null},
            {"id": 3, "price": "0.10", "flag": null, "data": "0x", "doc": "[]",
             "seen": "1999-01-01 00:00:00", "note": "", "tags": "{}"},
        ])
    );

    let sql = ctx.export("items", ExportFormat::Sql, "a.sql").await;
    let s = &ctx.schema;
    assert!(
        sql.contains(&format!(
            "INSERT INTO \"{s}\".\"items\" (\"id\", \"price\", \"flag\", \"data\", \"doc\", \"seen\", \
             \"note\", \"tags\") VALUES\n\
             (1, 12.50, true, '\\xdeadbeef', '{{\"a\": 1}}', '2026-12-03 04:45:01.5', \
             'it''s, \"quoted\"', '{{a,b}}'),\n\
             (2, NULL, false, NULL, NULL, NULL, NULL, NULL),\n\
             (3, 0.10, NULL, '\\x', '[]', '1999-01-01 00:00:00', '', '{{}}');\n"
        )),
        "{sql}"
    );
    // Replayed into a copy, it gives the table back.
    ctx.sql(&format!(
        "CREATE TABLE {s}.items2 (LIKE {s}.items INCLUDING ALL)"
    ))
    .await;
    ctx.batch(&sql.replace(
        &format!("\"{s}\".\"items\""),
        &format!("\"{s}\".\"items2\""),
    ))
    .await;
    for (a, b) in [("items", "items2"), ("items2", "items")] {
        let missing = ctx
            .sql(&format!(
                "SELECT count(*) FROM (SELECT * FROM {s}.{a} EXCEPT SELECT * FROM {s}.{b}) d"
            ))
            .await;
        assert_eq!(missing.rows[0][0], json!(0), "{a} minus {b}");
    }
    assert_eq!(ctx.count("items2").await, 3);

    ctx.done().await;
}

#[tokio::test]
async fn exports_views_and_empty_tables() {
    let Some(ctx) = Ctx::new("views").await else {
        return;
    };
    items(&ctx).await;
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE VIEW {s}.v AS SELECT id, note FROM {s}.items WHERE id < 3"
    ))
    .await;
    ctx.sql(&format!(
        "CREATE MATERIALIZED VIEW {s}.m AS SELECT id FROM {s}.items"
    ))
    .await;
    ctx.sql(&format!("CREATE TABLE {s}.empty (a int)")).await;
    assert_eq!(
        ctx.export("v", ExportFormat::Csv, "v.csv").await,
        "id,note\n1,\"it's, \"\"quoted\"\"\"\n2,\n"
    );
    assert_eq!(
        ctx.export("m", ExportFormat::Csv, "m.csv").await,
        "id\n1\n2\n3\n"
    );
    assert_eq!(ctx.export("empty", ExportFormat::Csv, "e.csv").await, "a\n");
    assert_eq!(
        ctx.export("empty", ExportFormat::Json, "e.json").await,
        "[]\n"
    );
    assert_eq!(
        ctx.export("empty", ExportFormat::Sql, "e.sql")
            .await
            .matches("INSERT")
            .count(),
        0
    );
    ctx.done().await;
}

#[tokio::test]
async fn sql_export_skips_generated_columns_and_overrides_identity() {
    let Some(ctx) = Ctx::new("generated").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE TABLE {s}.g (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, a int, \
         doubled int GENERATED ALWAYS AS (a * 2) STORED)"
    ))
    .await;
    ctx.sql(&format!("INSERT INTO {s}.g (a) VALUES (1), (2), (3)"))
        .await;
    ctx.sql(&format!("DELETE FROM {s}.g WHERE id = 2")).await;
    let sql = ctx.export("g", ExportFormat::Sql, "g.sql").await;
    assert!(
        sql.contains("(\"id\", \"a\") OVERRIDING SYSTEM VALUE VALUES\n(1, 1),\n(3, 3);"),
        "{sql}"
    );
    ctx.sql(&format!("CREATE TABLE {s}.g2 (LIKE {s}.g INCLUDING ALL)"))
        .await;
    ctx.batch(&sql.replace(&format!("\"{s}\".\"g\""), &format!("\"{s}\".\"g2\"")))
        .await;
    let rows = ctx
        .sql(&format!("SELECT id, a, doubled FROM {s}.g2 ORDER BY id"))
        .await;
    assert_eq!(
        rows.rows,
        [
            [json!(1), json!(1), json!(2)],
            [json!(3), json!(3), json!(6)]
        ]
    );
    // The CSV has every column, generated ones too.
    assert_eq!(
        ctx.export("g", ExportFormat::Csv, "g.csv").await,
        "id,a,doubled\n1,1,2\n3,3,6\n"
    );
    ctx.done().await;
}

#[tokio::test]
async fn a_failed_table_export_leaves_an_earlier_file_alone() {
    let Some(ctx) = Ctx::new("failed").await else {
        return;
    };
    let path = ctx.file("keep.csv");
    std::fs::write(&path, "earlier").unwrap();
    for format in [ExportFormat::Csv, ExportFormat::Json, ExportFormat::Sql] {
        let job = ctx.runs.start("failed");
        let e = export_table(
            ctx.pg(),
            DATABASE,
            &ctx.schema,
            "missing",
            format,
            &path,
            &job,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(e, AppError::NotFound(_) | AppError::Query(_)),
            "{e}"
        );
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "earlier");
    assert_eq!(
        std::fs::read_dir(ctx.dir.path()).unwrap().count(),
        1,
        "no part file"
    );
    ctx.done().await;
}

#[tokio::test]
async fn exports_the_whole_result_up_to_the_cap() {
    let Some(ctx) = Ctx::new("query").await else {
        return;
    };
    items(&ctx).await;
    let s = &ctx.schema;
    let query = format!("SELECT id, price, flag, note FROM {s}.items ORDER BY id;");

    let r = ctx
        .query_export(&query, ResultFormat::Csv, "q.csv", 100)
        .await
        .unwrap();
    assert_eq!((r.rows, r.capped), (3, false));
    assert_eq!(
        std::fs::read_to_string(ctx.file("q.csv")).unwrap(),
        "id,price,flag,note\n1,12.50,true,\"it's, \"\"quoted\"\"\"\n2,,false,\n3,0.10,,\"\"\n"
    );

    // Exactly the cap is not capped; one more row is.
    let r = ctx
        .query_export(&query, ResultFormat::Csv, "q3.csv", 3)
        .await
        .unwrap();
    assert_eq!((r.rows, r.capped), (3, false));
    let r = ctx
        .query_export(&query, ResultFormat::Json, "q2.json", 2)
        .await
        .unwrap();
    assert_eq!((r.rows, r.capped), (2, true));
    let json: Value =
        serde_json::from_str(&std::fs::read_to_string(ctx.file("q2.json")).unwrap()).unwrap();
    assert_eq!(
        json,
        json!([
            {"id": 1, "price": "12.50", "flag": true, "note": "it's, \"quoted\""},
            {"id": 2, "price": null, "flag": false, "note": null},
        ])
    );

    // A repeated column name does not overwrite the first value.
    ctx.query_export("SELECT 1 AS id, 2 AS id", ResultFormat::Json, "d.json", 10)
        .await
        .unwrap();
    let json: Value =
        serde_json::from_str(&std::fs::read_to_string(ctx.file("d.json")).unwrap()).unwrap();
    assert_eq!(json, json!([{"id": 1, "id_2": 2}]));

    let r = ctx
        .query_export(&query, ResultFormat::Xlsx, "q.xlsx", 100)
        .await
        .unwrap();
    assert_eq!((r.rows, r.capped), (3, false));
    assert_eq!(&std::fs::read(ctx.file("q.xlsx")).unwrap()[..2], b"PK");
    ctx.done().await;
}

#[tokio::test]
async fn a_capped_export_does_not_read_the_rest_of_a_huge_result() {
    let Some(ctx) = Ctx::new("cap").await else {
        return;
    };
    let started = Instant::now();
    let r = ctx
        .query_export(
            "SELECT g, md5(g::text) FROM (SELECT generate_series(1, 2000000000) AS g) s",
            ResultFormat::Csv,
            "huge.csv",
            50,
        )
        .await
        .unwrap();
    assert_eq!((r.rows, r.capped), (50, true));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        std::fs::read_to_string(ctx.file("huge.csv"))
            .unwrap()
            .lines()
            .count(),
        51
    );
    // The pool still works.
    assert_eq!(ctx.sql("SELECT 1").await.rows, [[json!(1)]]);
    ctx.done().await;
}

#[tokio::test]
async fn only_reading_statements_are_exported_and_nothing_is_written_by_one() {
    let Some(ctx) = Ctx::new("readonly").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!("CREATE TABLE {s}.t (a int)")).await;
    ctx.sql(&format!("CREATE SEQUENCE {s}.seq")).await;
    for bad in [
        format!("INSERT INTO {s}.t VALUES (1) RETURNING a"),
        format!("SELECT 1; DELETE FROM {s}.t"),
    ] {
        let e = ctx
            .query_export(&bad, ResultFormat::Csv, "bad.csv", 10)
            .await
            .unwrap_err();
        assert!(matches!(e, AppError::Invalid(_)), "{bad}: {e}");
    }
    // A function that writes is not seen by the statement check, but the transaction is read-only.
    let e = ctx
        .query_export(
            &format!("SELECT nextval('{s}.seq')"),
            ResultFormat::Csv,
            "bad.csv",
            10,
        )
        .await
        .unwrap_err();
    assert!(e.to_string().contains("read-only"), "{e}");
    assert!(!ctx.file("bad.csv").exists());
    // Text with no rows to write, and with several statements, is refused before a file exists.
    for text in [
        "CREATE TEMP TABLE x (a int)".to_string(),
        "SELECT 1; SELECT 2".to_string(),
    ] {
        assert!(
            ctx.query_export(&text, ResultFormat::Csv, "bad.csv", 10)
                .await
                .is_err(),
            "{text}"
        );
    }
    assert!(!ctx.file("bad.csv").exists());
    assert_eq!(ctx.count("t").await, 0);
    ctx.done().await;
}

#[tokio::test]
async fn an_export_can_be_cancelled() {
    let Some(ctx) = Ctx::new("cancel").await else {
        return;
    };
    let slow = ctx.file("slow.csv");
    let job = ctx.runs.start("slow");
    let started = Instant::now();
    let (exported, stopped) = tokio::join!(
        export_query(
            ctx.pg(),
            Some(DATABASE),
            None,
            "SELECT pg_sleep(30)",
            ResultFormat::Csv,
            &slow,
            10,
            &job,
        ),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(ctx.pg(), &ctx.runs, "slow").await.unwrap()
        }
    );
    assert!(stopped);
    let e = exported.unwrap_err();
    assert!(e.to_string().contains("Cancelled"), "{e}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert!(!ctx.file("slow.csv").exists());
    assert!(!ctx.file("slow.csv.dbique-part").exists());
    drop(job);
    // Stopped before it began (while the save dialog was open): nothing runs.
    let job = ctx.runs.start("early");
    job.stop();
    let e = export_table(
        ctx.pg(),
        DATABASE,
        &ctx.schema,
        "x",
        ExportFormat::Csv,
        &ctx.file("e.csv"),
        &job,
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("Cancelled"), "{e}");
    drop(job);
    ctx.done().await;
}

// --- Import ---

async fn write_csv(ctx: &Ctx, name: &str, text: &str) -> std::path::PathBuf {
    let path = ctx.file(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn options(delimiter: &str, mapping: &[Option<&str>], empty_as_null: bool) -> ImportOptions {
    ImportOptions {
        delimiter: delimiter.into(),
        has_header: true,
        mapping: mapping.iter().map(|m| m.map(Into::into)).collect(),
        empty_as_null,
    }
}

async fn import(
    ctx: &Ctx,
    table: &str,
    path: &Path,
    options: &ImportOptions,
) -> dbique_lib::error::Result<u64> {
    let pick = import_pick(ctx.pg(), DATABASE, &ctx.schema, table, path.to_path_buf()).await?;
    let job = ctx.runs.start("import");
    import_csv(
        ctx.pg(),
        DATABASE,
        &ctx.schema,
        table,
        &pick.token,
        options,
        &job,
    )
    .await
    .map(|r| r.rows)
}

#[tokio::test]
async fn imports_a_csv_through_the_mapping() {
    let Some(ctx) = Ctx::new("import").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE TABLE {s}.imp (id integer PRIMARY KEY, name varchar(5), price numeric(10,2), \
         seen timestamp, data bytea, flag boolean, total int GENERATED ALWAYS AS (id * 2) STORED)"
    ))
    .await;
    let path = write_csv(
        &ctx,
        "in.csv",
        "id;name;skip;seen;blob;ok\n\
         1;ann;x;2026-01-02 03:04:05;\\xdeadbeef;true\n\
         2;;y;;;f\n\
         3;\"\";z;2026-01-03;\\x;\n",
    )
    .await;

    let pick = import_pick(ctx.pg(), DATABASE, s, "imp", path.clone())
        .await
        .unwrap();
    assert_eq!(pick.delimiter, ";");
    assert_eq!(pick.file_name, "in.csv");
    assert_eq!(pick.header.len(), 6);
    assert_eq!(pick.sample.len(), 3);
    // The writable columns in table order, with their types; the generated column is not one.
    let columns: Vec<(&str, &str)> = pick
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.column_type.as_str()))
        .collect();
    assert_eq!(
        columns,
        [
            ("id", "integer"),
            ("name", "character varying(5)"),
            ("price", "numeric(10,2)"),
            ("seen", "timestamp without time zone"),
            ("data", "bytea"),
            ("flag", "boolean"),
        ]
    );
    let job = ctx.runs.start("import");
    let report = import_csv(
        ctx.pg(),
        DATABASE,
        s,
        "imp",
        &pick.token,
        &options(
            ";",
            &[
                Some("id"),
                Some("name"),
                None,
                Some("seen"),
                Some("data"),
                Some("flag"),
            ],
            true,
        ),
        &job,
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 3);
    let rows = ctx
        .sql(&format!(
            "SELECT id, name, seen::text, encode(data, 'hex'), flag, price, total FROM {s}.imp ORDER BY id"
        ))
        .await;
    assert_eq!(
        rows.rows,
        [
            [
                json!(1),
                json!("ann"),
                json!("2026-01-02 03:04:05"),
                json!("deadbeef"),
                json!(true),
                Value::Null,
                json!(2)
            ],
            // An empty field is NULL; the quoted empty string is a value.
            [
                json!(2),
                Value::Null,
                Value::Null,
                Value::Null,
                json!(false),
                Value::Null,
                json!(4)
            ],
            [
                json!(3),
                json!(""),
                json!("2026-01-03 00:00:00"),
                json!(""),
                Value::Null,
                Value::Null,
                json!(6)
            ],
        ]
    );
    // A token works once.
    let again = import_csv(
        ctx.pg(),
        DATABASE,
        s,
        "imp",
        &pick.token,
        &options(";", &[Some("id")], true),
        &job,
    )
    .await;
    assert!(matches!(again, Err(AppError::NotFound(_))), "{again:?}");
    drop(job);
    ctx.done().await;
}

#[tokio::test]
async fn empty_fields_are_empty_strings_when_not_null() {
    let Some(ctx) = Ctx::new("empty").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!("CREATE TABLE {s}.e (a text, b text)"))
        .await;
    let path = write_csv(&ctx, "e.csv", "a,b\n1,\n2,x\n").await;
    assert_eq!(
        import(
            &ctx,
            "e",
            &path,
            &options(",", &[Some("a"), Some("b")], false)
        )
        .await
        .unwrap(),
        2
    );
    let rows = ctx.sql(&format!("SELECT a, b FROM {s}.e ORDER BY a")).await;
    assert_eq!(
        rows.rows,
        [[json!("1"), json!("")], [json!("2"), json!("x")]]
    );
    ctx.done().await;
}

#[tokio::test]
async fn the_first_bad_row_rolls_everything_back_and_names_its_line() {
    let Some(ctx) = Ctx::new("rollback").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE TABLE {s}.r (id integer PRIMARY KEY, name varchar(5))"
    ))
    .await;
    // Three batches and a bad row at line 1202 (the header is line 1): the earlier batches are
    // undone too.
    let mut text = String::from("id,name\n");
    for i in 1..=1200 {
        text.push_str(&format!("{i},n{i}\n"));
    }
    text.push_str("abc,x\n");
    let path = write_csv(&ctx, "bad.csv", &text).await;
    let both = options(",", &[Some("id"), Some("name")], true);
    let e = import(&ctx, "r", &path, &both)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("Line 1202") && e.contains("integer"), "{e}");
    assert_eq!(ctx.count("r").await, 0);

    // A value too long for its column is refused, not cut to fit.
    let path = write_csv(&ctx, "long.csv", "id,name\n1,ok\n2,toolong\n").await;
    let e = import(&ctx, "r", &path, &both)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("Line 3") && e.contains("too long"), "{e}");
    // A duplicate key inside one batch.
    let path = write_csv(&ctx, "dup.csv", "id,name\n1,a\n2,b\n1,c\n").await;
    let e = import(&ctx, "r", &path, &both)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("Line 4") && e.contains("duplicate"), "{e}");
    // A row with the wrong number of fields, and a bad mapping.
    let path = write_csv(&ctx, "short.csv", "id,name\n1,a\n2\n").await;
    let e = import(&ctx, "r", &path, &both).await.unwrap_err();
    assert!(
        matches!(e, AppError::Invalid(_)) && e.to_string().contains("Line 3"),
        "{e}"
    );
    let path = write_csv(&ctx, "ok.csv", "id,name\n1,a\n").await;
    for bad in [
        options(",", &[Some("id"), Some("nope")], true),
        options(",", &[Some("id"), Some("id")], true),
        options(",", &[None, None], true),
        options(",,", &[Some("id"), Some("name")], true),
    ] {
        let e = import(&ctx, "r", &path, &bad).await.unwrap_err();
        assert!(matches!(e, AppError::Invalid(_)), "{e}");
    }
    assert_eq!(ctx.count("r").await, 0);

    // And the table takes a good file afterwards.
    assert_eq!(import(&ctx, "r", &path, &both).await.unwrap(), 1);
    assert_eq!(ctx.count("r").await, 1);
    ctx.done().await;
}

#[tokio::test]
async fn an_import_can_be_stopped_and_rolls_back() {
    let Some(ctx) = Ctx::new("stop").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!("CREATE TABLE {s}.p (id integer)")).await;
    let mut text = String::from("id\n");
    for i in 0..1200 {
        text.push_str(&format!("{i}\n"));
    }
    let path = write_csv(&ctx, "p.csv", &text).await;
    let pick = import_pick(ctx.pg(), DATABASE, s, "p", path).await.unwrap();
    let job = ctx.runs.start("stop");
    job.stop();
    let e = import_csv(
        ctx.pg(),
        DATABASE,
        s,
        "p",
        &pick.token,
        &options(",", &[Some("id")], true),
        &job,
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("Cancelled"), "{e}");
    assert_eq!(ctx.count("p").await, 0);
    // An unknown table is not found.
    let e = import_pick(ctx.pg(), DATABASE, s, "nope", ctx.file("p.csv"))
        .await
        .unwrap_err();
    assert!(matches!(e, AppError::NotFound(_)), "{e}");
    drop(job);
    ctx.done().await;
}

#[tokio::test]
async fn an_always_identity_column_takes_the_file_value() {
    let Some(ctx) = Ctx::new("identity").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE TABLE {s}.i (id int GENERATED ALWAYS AS IDENTITY, a text)"
    ))
    .await;
    let path = write_csv(&ctx, "i.csv", "id,a\n7,x\n9,y\n").await;
    assert_eq!(
        import(
            &ctx,
            "i",
            &path,
            &options(",", &[Some("id"), Some("a")], true)
        )
        .await
        .unwrap(),
        2
    );
    let rows = ctx.sql(&format!("SELECT id FROM {s}.i ORDER BY id")).await;
    assert_eq!(rows.rows, [[json!(7)], [json!(9)]]);
    // Without the id column the server numbers the rows.
    let path = write_csv(&ctx, "j.csv", "a\nz\n").await;
    assert_eq!(
        import(&ctx, "i", &path, &options(",", &[Some("a")], true))
            .await
            .unwrap(),
        1
    );
    assert_eq!(ctx.count("i").await, 3);
    ctx.done().await;
}

#[tokio::test]
async fn a_system_schema_takes_no_import() {
    let Some(ctx) = Ctx::new("system").await else {
        return;
    };
    for schema in ["pg_catalog", "information_schema"] {
        let job = ctx.runs.start("system");
        let e = import_csv(
            ctx.pg(),
            DATABASE,
            schema,
            "t",
            "no-such-token",
            &options(",", &[Some("relname")], true),
            &job,
        )
        .await
        .unwrap_err();
        // Refused before the token or the table is looked at.
        assert!(
            matches!(&e, AppError::Invalid(m) if m.contains("system schema")),
            "{schema}: {e}"
        );
    }
    ctx.done().await;
}
