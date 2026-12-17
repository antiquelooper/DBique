//! SQLite export (table and whole result) and CSV import, on database files in a temporary
//! directory. No server needed.

use std::path::{Path, PathBuf};

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::tools::transfer::{ExportFormat, ImportOptions};
use dbique_lib::db::postgres::session::Setup;
use dbique_lib::db::result_export::{ROW_CAP, ResultFormat};
use dbique_lib::db::sqlite::tools::transfer::{
    export_query, export_table, import_csv, import_pick,
};
use dbique_lib::db::sqlite::{Db, connect};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use rusqlite::types::Value as Sql;
use serde_json::{Value, json};

const SCHEMA: &str = "CREATE TABLE t (
    id INTEGER PRIMARY KEY,
    name TEXT,
    big INTEGER,
    price REAL,
    data BLOB,
    doubled INTEGER GENERATED ALWAYS AS (id * 2) VIRTUAL
);";

/// Quotes, a line break, NULLs, a BLOB and an empty one, the largest and smallest integers and
/// one just past what a double keeps exactly.
const ROWS: &str = "INSERT INTO t (id, name, big, price, data) VALUES
    (1, 'it''s \"quoted\", here', 9223372036854775807, 1.5, X'00ff'),
    (2, 'two\nlines', -9223372036854775808, NULL, NULL),
    (3, NULL, 9007199254740993, 3.0, X'');";

fn connection(file: &Path, read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: "c".into(),
        name: "t".into(),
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

struct Ctx {
    dir: tempfile::TempDir,
    db: Db,
}

impl Ctx {
    /// A database file made by `sql`.
    async fn new(sql: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let db = connect(&connection(&path, false)).await.unwrap();
        Self { dir, db }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn rows(&self, sql: &str) -> Vec<Vec<Sql>> {
        rows(&self.file("test.db"), sql)
    }

    async fn export(&self, format: ExportFormat, name: &str) -> String {
        let path = self.file(name);
        let report = export_table(&self.db, "main", "t", format, &path, &Job::default())
            .await
            .unwrap();
        assert_eq!(report.rows, 3);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(report.bytes, text.len() as u64);
        text
    }

    /// Picks `csv` (written to a file) for `table` and imports it with `mapping`.
    async fn import(
        &self,
        db: &Db,
        table: &str,
        csv: &str,
        mapping: &[Option<&str>],
    ) -> dbique_lib::error::Result<u64> {
        let path = self.file("in.csv");
        std::fs::write(&path, csv).unwrap();
        let pick = import_pick(db, "main", table, path).await?;
        let options = ImportOptions {
            delimiter: pick.delimiter,
            has_header: true,
            mapping: mapping.iter().map(|m| m.map(str::to_owned)).collect(),
            empty_as_null: true,
        };
        Ok(
            import_csv(db, "main", table, &pick.token, options, &Job::default())
                .await?
                .rows,
        )
    }
}

fn rows(file: &Path, sql: &str) -> Vec<Vec<Sql>> {
    let c = rusqlite::Connection::open(file).unwrap();
    let mut stmt = c.prepare(sql).unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |row| (0..width).map(|i| row.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[tokio::test]
async fn exports_a_table_as_csv_json_and_sql() {
    let ctx = Ctx::new(&format!("{SCHEMA}{ROWS}")).await;

    assert_eq!(
        ctx.export(ExportFormat::Csv, "t.csv").await,
        "id,name,big,price,data,doubled\n\
         1,\"it's \"\"quoted\"\", here\",9223372036854775807,1.5,0x00ff,2\n\
         2,\"two\nlines\",-9223372036854775808,,,4\n\
         3,,9007199254740993,3.0,0x,6\n"
    );

    // Integers a double cannot keep exactly are strings, as in the grid.
    let json: Value =
        serde_json::from_str(&ctx.export(ExportFormat::Json, "t.json").await).unwrap();
    assert_eq!(
        json,
        json!([
            {"id": 1, "name": "it's \"quoted\", here", "big": "9223372036854775807",
             "price": 1.5, "data": "0x00ff", "doubled": 2},
            {"id": 2, "name": "two\nlines", "big": "-9223372036854775808",
             "price": null, "data": null, "doubled": 4},
            {"id": 3, "name": null, "big": "9007199254740993", "price": 3.0, "data": "0x",
             "doubled": 6},
        ])
    );

    // The generated column is left out: SQLite computes it.
    let sql = ctx.export(ExportFormat::Sql, "t.sql").await;
    assert_eq!(
        sql,
        "INSERT INTO \"t\" (\"id\", \"name\", \"big\", \"price\", \"data\") VALUES\n\
         (1, 'it''s \"quoted\", here', 9223372036854775807, 1.5, X'00ff'),\n\
         (2, 'two\nlines', -9223372036854775808, NULL, NULL),\n\
         (3, NULL, 9007199254740993, 3.0, X'');\n"
    );

    // Loaded into an empty copy of the table, it gives the same rows, storage classes included.
    let copy = ctx.file("copy.db");
    let c = rusqlite::Connection::open(&copy).unwrap();
    c.execute_batch(SCHEMA).unwrap();
    c.execute_batch(&sql).unwrap();
    drop(c);
    let all = "SELECT *, typeof(price), typeof(data) FROM t ORDER BY id";
    assert_eq!(rows(&copy, all), ctx.rows(all));

    // A missing table writes nothing, and an earlier file stays as it was.
    let kept = ctx.file("t.csv");
    let Err(AppError::Query(message)) = export_table(
        &ctx.db,
        "main",
        "nope",
        ExportFormat::Csv,
        &kept,
        &Job::default(),
    )
    .await
    else {
        panic!("a missing table must not export");
    };
    assert!(message.contains("no such table"), "{message}");
    assert!(std::fs::read_to_string(&kept).unwrap().starts_with("id,"));
    assert!(std::fs::read_dir(ctx.dir.path()).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".dbique-part")
    }));
}

#[tokio::test]
async fn exports_the_whole_result_of_a_read_and_refuses_a_write() {
    let ctx = Ctx::new(&format!("{SCHEMA}{ROWS}")).await;
    let path = ctx.file("r.csv");
    let job = Job::default();

    let report = export_query(
        &ctx.db,
        "SELECT id, name AS n, id FROM t WHERE id > 1 ORDER BY id",
        ResultFormat::Json,
        &path,
        ROW_CAP,
        &job,
        &Setup::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.rows, report.capped), (2, false));
    let json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        json,
        json!([{"id": 2, "n": "two\nlines", "id_2": 2}, {"id": 3, "n": null, "id_2": 3}])
    );

    // A longer result stops at the cap and says so.
    let report = export_query(
        &ctx.db,
        "WITH x AS (SELECT id FROM t) SELECT * FROM x ORDER BY id",
        ResultFormat::Csv,
        &path,
        2,
        &job,
        &Setup::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.rows, report.capped), (2, true));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "id\n1\n2\n");

    let xlsx = ctx.file("r.xlsx");
    let report = export_query(
        &ctx.db,
        "SELECT * FROM t",
        ResultFormat::Xlsx,
        &xlsx,
        ROW_CAP,
        &job,
        &Setup::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.rows, 3);
    assert!(std::fs::metadata(&xlsx).unwrap().len() > 0);

    for write in [
        "DELETE FROM t",
        "INSERT INTO t (id) VALUES (9) RETURNING id",
        "SELECT 1; DELETE FROM t",
        "PRAGMA user_version = 7",
    ] {
        let target = ctx.file("w.csv");
        let Err(AppError::Invalid(message)) = export_query(
            &ctx.db,
            write,
            ResultFormat::Csv,
            &target,
            ROW_CAP,
            &job,
            &Setup::default(),
        )
        .await
        else {
            panic!("{write} must not run again");
        };
        assert!(message.contains("runs the statement again"), "{message}");
        assert!(!target.exists());
    }
    assert_eq!(ctx.rows("SELECT count(*) FROM t"), [[Sql::Integer(3)]]);
    assert_eq!(ctx.rows("PRAGMA user_version"), [[Sql::Integer(0)]]);
}

#[tokio::test]
async fn imports_csv_in_one_transaction_or_not_at_all() {
    let ctx = Ctx::new(
        "CREATE TABLE u (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT '-', data BLOB, \
         twice INTEGER GENERATED ALWAYS AS (id * 2));",
    )
    .await;

    // Columns map out of order, one field is skipped, `0x…` in the BLOB column is bytes, and
    // an unquoted empty field is NULL while a quoted one is text.
    let imported = ctx
        .import(
            &ctx.db,
            "u",
            "name,id,data,skip\n\"a, b\",10,0x0102,x\n\"\",11,,y\n\"line\nbreak\",12,plain,z\n",
            &[Some("name"), Some("id"), Some("data"), None],
        )
        .await
        .unwrap();
    assert_eq!(imported, 3);
    let all = "SELECT id, name, data, twice FROM u ORDER BY id";
    let expected = vec![
        vec![
            Sql::Integer(10),
            Sql::Text("a, b".into()),
            Sql::Blob(vec![1, 2]),
            Sql::Integer(20),
        ],
        vec![
            Sql::Integer(11),
            Sql::Text(String::new()),
            Sql::Null,
            Sql::Integer(22),
        ],
        vec![
            Sql::Integer(12),
            Sql::Text("line\nbreak".into()),
            Sql::Text("plain".into()),
            Sql::Integer(24),
        ],
    ];
    assert_eq!(ctx.rows(all), expected);

    // Line 4 repeats a key after two good lines: nothing of the file stays, and the error names
    // the line.
    let Err(AppError::Query(message)) = ctx
        .import(
            &ctx.db,
            "u",
            "id,name\n1,a\n2,b\n10,c\n",
            &[Some("id"), Some("name")],
        )
        .await
    else {
        panic!("a duplicate key must fail the import");
    };
    assert!(
        message.starts_with("Line 4: UNIQUE constraint failed"),
        "{message}"
    );
    assert_eq!(ctx.rows(all), expected);

    // A record with too few fields names its line too.
    let Err(AppError::Invalid(message)) = ctx
        .import(
            &ctx.db,
            "u",
            "id,name\n1,a\n2\n",
            &[Some("id"), Some("name")],
        )
        .await
    else {
        panic!("a short record must fail the import");
    };
    assert_eq!(message, "Line 3: expected 2 fields, found 1");
    assert_eq!(ctx.rows(all), expected);

    // A read-only connection refuses before anything is written.
    let read_only = connect(&connection(&ctx.file("test.db"), true))
        .await
        .unwrap();
    let Err(AppError::Invalid(message)) = ctx
        .import(
            &read_only,
            "u",
            "id,name\n1,a\n",
            &[Some("id"), Some("name")],
        )
        .await
    else {
        panic!("a read-only connection must not import");
    };
    assert!(message.contains("read-only"), "{message}");
    assert_eq!(ctx.rows(all), expected);
}
