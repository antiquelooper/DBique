//! SQLite: a database file instead of a server. Nothing stays open between operations: each one
//! (a script, a tree listing, a schema read) opens its own connection on a blocking thread and
//! closes it when done, so a long script never holds up the tree, and the statements of one
//! script share one connection (temporary tables, `ATTACH` and transactions carry over within it,
//! never past it). The one exception is a query tab that keeps its session (`session`).

pub mod exec;
pub mod session;
pub mod tools;

use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::types::ValueRef;
use rusqlite::{OpenFlags, Statement};
use serde_json::Value;

use super::mysql::schema_names::{ColumnName, MAX_COLUMNS, MAX_TABLES, SchemaNames, TableNames};
use super::mysql::{
    ColumnInfo, ColumnKind, ColumnSource, ForeignKey, IndexInfo, TableDescription, TableInfo,
};
use super::{
    Capped, FIELD_LIMIT, LIST_LIMIT, ObjectKind, ObjectNode, QueryResult, bytes_value, float_value,
    hex_value, int_value, protect, single_level,
};
use crate::error::{AppError, Result};
use crate::store::{Attached, Connection, Kind};

/// The connection's own file. Others are attached as the connection says, or by a script for as
/// long as its connection lasts.
pub const MAIN: &str = "main";
/// How long a statement waits for another program's lock before failing with `database is locked`.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Tables described to the AI at most, to keep the prompt bounded.
const SCHEMA_TABLE_LIMIT: usize = 200;
/// The user's tables and views; SQLite's own `sqlite_…` tables are internal. After `FROM <schema>`.
const USER_OBJECTS: &str = ".sqlite_schema \
     WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
     ORDER BY name COLLATE NOCASE, name";

/// What opening the file takes; cloning it is cheap.
#[derive(Clone)]
pub struct Db {
    path: Arc<str>,
    read_only: bool,
    attached: Arc<[Attached]>,
    /// The connections query tabs keep, by tab id.
    kept: Arc<Mutex<HashMap<String, session::Kept>>>,
}

/// A schema name in `"…"`, for SQL that names it (`"logs".sqlite_schema`).
pub(crate) fn quote_schema(schema: &str) -> String {
    format!("\"{}\"", schema.replace('"', "\"\""))
}

impl Db {
    pub fn new(conn: &Connection) -> Result<Self> {
        let path = conn
            .file
            .as_deref()
            .filter(|f| !f.trim().is_empty())
            .ok_or_else(|| AppError::Invalid("The connection has no database file".into()))?;
        Ok(Self {
            path: path.into(),
            read_only: conn.read_only,
            attached: conn.attached.clone().into(),
            kept: Arc::default(),
        })
    }

    /// `main`, then the attached databases in the order they attach.
    pub fn schemas(&self) -> impl Iterator<Item = &str> {
        std::iter::once(MAIN).chain(self.attached.iter().map(|a| a.schema.as_str()))
    }

    /// The file of `schema`, `main` or one the connection attaches (ASCII case ignored, as SQLite
    /// does).
    pub fn file(&self, schema: &str) -> Result<&str> {
        if schema.eq_ignore_ascii_case(MAIN) {
            return Ok(&self.path);
        }
        self.attached
            .iter()
            .find(|a| a.schema.eq_ignore_ascii_case(schema))
            .map(|a| a.file.as_str())
            .ok_or_else(|| AppError::NotFound(format!("No database {schema} on this connection")))
    }

    /// A new connection to the file, which must exist: a mistyped path must not leave an empty
    /// database behind. A read-only connection opens the file read-only, so SQLite itself refuses
    /// what the statement check let through, and so does every file it attaches. Then the files
    /// the connection attaches, in order.
    pub fn open(&self) -> Result<rusqlite::Connection> {
        let mode = if self.read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let c = rusqlite::Connection::open_with_flags(
            &*self.path,
            mode | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| {
            if Path::new(&*self.path).exists() {
                AppError::Connection(format!("Cannot open {}: {e}", self.path))
            } else {
                AppError::Connection(format!("The database file {} does not exist", self.path))
            }
        })?;
        // A file from someone else may hold views and triggers written to do harm: defensive mode
        // keeps SQL from corrupting the file itself, and an untrusted schema may call only
        // harmless functions. Loading extensions is off unless turned on, and nothing here can.
        c.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
            .and_then(|_| c.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false))
            .and_then(|_| c.busy_timeout(BUSY_TIMEOUT))
            .map_err(AppError::connection)?;
        utf8_schema(&c, "main").map_err(|e| AppError::Connection(format!("{}: {e}", self.path)))?;
        for a in self.attached.iter() {
            // ATTACH opens with the connection's flags: read-only stays read-only, and without
            // SQLITE_OPEN_CREATE a missing file is an error rather than a new empty database.
            c.execute("ATTACH DATABASE ?1 AS ?2", [&a.file, &a.schema])
                .map_err(|e| {
                    if Path::new(&a.file).exists() {
                        AppError::Connection(format!("Cannot attach {}: {e}", a.file))
                    } else {
                        AppError::Connection(format!(
                            "The attached database file {} does not exist",
                            a.file
                        ))
                    }
                })?;
            utf8_schema(&c, &a.schema)
                .map_err(|e| AppError::Connection(format!("{}: {e}", a.file)))?;
        }
        Ok(c)
    }
}

/// rusqlite panics on a result column name, declared type or table name that is not UTF-8, and
/// the release build aborts on a panic. Such names can only come from the schema's text, which
/// a file written by another program may hold, so the file is refused before anything reads it.
/// `schema` is `main` or the name a script attached a file as.
pub(crate) fn utf8_schema(c: &rusqlite::Connection, schema: &str) -> Result<()> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT name, sql FROM {}.sqlite_schema",
            quote_schema(schema)
        ))
        .map_err(AppError::connection)?;
    let mut rows = stmt.query([]).map_err(AppError::connection)?;
    while let Some(row) = rows.next().map_err(AppError::connection)? {
        for i in 0..2 {
            if let Ok(ValueRef::Text(text)) = row.get_ref(i)
                && std::str::from_utf8(text).is_err()
            {
                return Err(AppError::Connection(
                    "the schema holds names that are not valid UTF-8".into(),
                ));
            }
        }
    }
    Ok(())
}

impl Db {
    /// Runs `work` on a connection of its own on a blocking thread, and closes it after.
    pub async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.clone();
        tokio::task::spawn_blocking(move || work(&db.open()?))
            .await
            .map_err(AppError::internal)?
    }
}

/// Opens the file and reads its schema once, so a missing file or one that is not a database
/// fails here, as a connection error.
pub async fn connect(conn: &Connection) -> Result<Db> {
    let db = Db::new(conn)?;
    ping(&db).await?;
    Ok(db)
}

pub async fn ping(db: &Db) -> Result<()> {
    let path = db.path.clone();
    db.with(move |c| {
        c.query_row("SELECT count(*) FROM main.sqlite_schema", [], |_| Ok(()))
            .map_err(|e| AppError::Connection(format!("{path}: {e}")))
    })
    .await
}

/// A SQLite error in SQLite's words, without the statement text rusqlite appends to syntax errors.
pub(crate) fn query_error(e: rusqlite::Error) -> AppError {
    match e {
        rusqlite::Error::SqlInputError { msg, .. } => AppError::Query(msg),
        rusqlite::Error::MultipleStatement => AppError::Query(
            "This text holds more than one statement; run them one at a time".into(),
        ),
        rusqlite::Error::Empty => {
            AppError::Query("Nothing to run: the text is only a comment".into())
        }
        e => AppError::query(e),
    }
}

/// `[]`: `main`, then the attached databases. `["main"]`: its tables and views by name, views
/// marked like MySQL's.
pub async fn list_objects(db: &Db, path: &[String]) -> Result<Vec<ObjectNode>> {
    let Some(name) = single_level(path)? else {
        return Ok(db
            .schemas()
            .map(|s| ObjectNode {
                name: s.into(),
                path: vec![s.into()],
                kind: ObjectKind::Database,
                leaf: false,
                meta: None,
            })
            .collect());
    };
    db.file(name)?;
    let schema = name.to_string();
    let objects = db.with(move |c| objects(c, &schema, usize::MAX)).await?;
    Ok(objects
        .into_iter()
        .map(|(table, view)| ObjectNode {
            path: vec![name.into(), table.clone()],
            name: table,
            kind: ObjectKind::Table,
            leaf: true,
            meta: view.then(|| "view".to_string()),
        })
        .collect())
}

/// Up to `limit` tables and views of `schema` as (name, is a view).
fn objects(c: &rusqlite::Connection, schema: &str, limit: usize) -> Result<Vec<(String, bool)>> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut stmt = c
        .prepare(&format!(
            "SELECT name, type = 'view' FROM {}{USER_OBJECTS} LIMIT ?1",
            quote_schema(schema)
        ))
        .map_err(query_error)?;
    let rows = stmt
        .query_map([limit], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(query_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(query_error)
}

/// Tables, views and their declared column types of `schema` (`main` or an attached one), for
/// completion. Names only, no values.
pub async fn schema_names(db: &Db, schema: &str) -> Result<SchemaNames> {
    db.file(schema)?;
    let schema = schema.to_string();
    db.with(move |c| {
        let objects = objects(c, &schema, MAX_TABLES + 1)?;
        let mut truncated = objects.len() > MAX_TABLES;
        let mut tables = Vec::new();
        let mut budget = MAX_COLUMNS;
        let mut stmt = c
            .prepare("SELECT name, type FROM pragma_table_info(?1, ?2)")
            .map_err(query_error)?;
        for (name, view) in objects.into_iter().take(MAX_TABLES) {
            // A view over a dropped table cannot report its columns; it still completes by name.
            let mut cols: Vec<(String, String)> = stmt
                .query_map([&name, &schema], |row| Ok((row.get(0)?, row.get(1)?)))
                .and_then(Iterator::collect)
                .unwrap_or_default();
            if cols.len() > budget {
                cols.truncate(budget);
                truncated = true;
            }
            budget -= cols.len();
            tables.push(TableNames {
                schema: None,
                name,
                kind: if view { "view" } else { "table" },
                columns: cols
                    .into_iter()
                    .map(|(name, column_type)| ColumnName { name, column_type })
                    .collect(),
            });
            if truncated && budget == 0 {
                break;
            }
        }
        Ok(SchemaNames { tables, truncated })
    })
    .await
}

/// `table(column type, ...)` lines for the AI prompt (`schema.table` for an attached database),
/// at most `SCHEMA_TABLE_LIMIT` tables and a closing line that counts the ones left out.
pub async fn schema_summary(db: &Db) -> Result<String> {
    let mut out = String::new();
    let mut left = SCHEMA_TABLE_LIMIT;
    let mut omitted = false;
    for schema in db.schemas() {
        let names = schema_names(db, schema).await?;
        let prefix = if schema == MAIN {
            String::new()
        } else {
            format!("{schema}.")
        };
        omitted |= names.truncated || names.tables.len() > left;
        for table in names.tables.iter().take(left) {
            let columns: Vec<String> = table
                .columns
                .iter()
                .map(|c| {
                    format!("{} {}", c.name, c.column_type)
                        .trim_end()
                        .to_string()
                })
                .collect();
            let _ = writeln!(out, "{prefix}{}({})", table.name, columns.join(", "));
        }
        left = left.saturating_sub(names.tables.len());
    }
    if omitted {
        let _ = writeln!(out, "… more tables not listed");
    }
    Ok(out)
}

/// One statement, whole up to the row cap. The app runs statements through `exec::run_script`;
/// this serves `Session::execute`.
pub async fn execute(db: &Db, query: &str) -> Result<QueryResult> {
    let query = query.to_string();
    db.with(move |c| exec::run_statement(c, &query, None).map_err(|f| f.error))
        .await
}

// --- Values ---

/// A cell by its storage class, whatever the column declares: one column may mix them.
pub(crate) fn value(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => int_value(i.into()),
        ValueRef::Real(f) => float_value(f),
        ValueRef::Text(t) => bytes_value(t),
        ValueRef::Blob(b) => hex_value(b),
    }
}

/// Where each result column comes from; a computed one has no table and no column. SQLite does
/// not say which use of a table a column is, so `alias` stays empty and a self join's two sides
/// look alike.
pub(crate) fn sources(stmt: &Statement<'_>) -> Vec<ColumnSource> {
    (0..stmt.column_count())
        .map(|i| {
            let origin = stmt.column_metadata(i).ok().flatten();
            let text = |s: &std::ffi::CStr| s.to_str().ok().map(str::to_owned);
            match origin {
                Some((db, table, column, declared, ..)) => ColumnSource {
                    db: text(db),
                    schema: None,
                    table: text(table),
                    alias: None,
                    column: text(column),
                    kind: column_kind(
                        declared
                            .as_deref()
                            .and_then(|d| d.to_str().ok())
                            .unwrap_or_default(),
                    ),
                },
                None => ColumnSource {
                    db: None,
                    schema: None,
                    table: None,
                    alias: None,
                    column: None,
                    kind: ColumnKind::default(),
                },
            }
        })
        .collect()
}

/// The kind of a declared type by SQLite's affinity rules: the column's values may still be of
/// any storage class.
fn column_kind(declared: &str) -> ColumnKind {
    let t = declared.to_ascii_uppercase();
    if t.contains("INT") {
        ColumnKind::Number
    } else if t.contains("CHAR") || t.contains("CLOB") || t.contains("TEXT") || t.is_empty() {
        ColumnKind::Text
    } else if t.contains("BLOB") {
        ColumnKind::Binary
    } else {
        ColumnKind::Number
    }
}

// --- MCP schema tools: names, types and counts only ---

pub async fn list_tables(db: &Db) -> Result<Capped<TableInfo>> {
    let objects = db.with(|c| objects(c, MAIN, LIST_LIMIT + 1)).await?;
    let tables = objects
        .into_iter()
        .map(|(name, view)| TableInfo {
            name,
            kind: if view { "view" } else { "table" }.into(),
            rows: None,
        })
        .collect();
    Ok(Capped::new(tables, LIST_LIMIT))
}

/// Columns, indexes and foreign keys from the table PRAGMAs; no row data is read.
pub async fn describe_table(db: &Db, table: &str) -> Result<TableDescription> {
    let table = table.to_string();
    db.with(move |c| {
        let read = |sql: &str| c.prepare(sql).map_err(query_error);
        let mut stmt = read(
            "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?1, 'main') \
             ORDER BY cid LIMIT ?2",
        )?;
        let columns = stmt
            .query_map(rusqlite::params![table, FIELD_LIMIT as i64 + 1], |row| {
                Ok(ColumnInfo {
                    name: row.get(0)?,
                    column_type: row.get(1)?,
                    nullable: !row.get::<_, bool>(2)?,
                    key: if row.get::<_, i64>(4)? > 0 { "PRI" } else { "" }.into(),
                    default: row.get(3)?,
                    extra: String::new(),
                })
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(query_error)?;
        if columns.is_empty() {
            return Err(AppError::NotFound(format!("Table {table} not found")));
        }

        let mut indexes: Vec<IndexInfo> = Vec::new();
        let mut stmt = read(
            "SELECT il.name, il.\"unique\", ii.name \
             FROM pragma_index_list(?1, 'main') il JOIN pragma_index_info(il.name, 'main') ii \
             ORDER BY il.seq, ii.seqno",
        )?;
        let rows = stmt
            .query_map([&table], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(query_error)?;
        for (name, unique, column) in rows {
            // Expression index parts have no column name.
            let column = column.unwrap_or_else(|| "(expression)".into());
            match indexes.last_mut() {
                Some(index) if index.name == name => index.columns.push(column),
                _ => indexes.push(IndexInfo {
                    name,
                    unique,
                    columns: vec![column],
                }),
            }
        }

        let mut foreign_keys: Vec<ForeignKey> = Vec::new();
        let mut stmt = read(
            "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1, 'main') \
             ORDER BY id, seq",
        )?;
        let rows = stmt
            .query_map([&table], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(query_error)?;
        for (id, ref_table, column, ref_column) in rows {
            // Without a column the key points at the parent's primary key.
            let ref_column = ref_column.unwrap_or_else(|| "(primary key)".into());
            let name = format!("fk{id}");
            match foreign_keys.last_mut() {
                Some(fk) if fk.name == name => {
                    fk.columns.push(column);
                    fk.ref_columns.push(ref_column);
                }
                _ => foreign_keys.push(ForeignKey {
                    name,
                    columns: vec![column],
                    ref_table: format!("{MAIN}.{ref_table}"),
                    ref_columns: vec![ref_column],
                }),
            }
        }

        Ok(TableDescription {
            columns: Capped::new(columns, FIELD_LIMIT),
            indexes,
            foreign_keys,
        })
    })
    .await
}

/// The plan of a read statement as an indented tree, from `EXPLAIN QUERY PLAN`, which plans the
/// statement without running it.
pub async fn explain_plan(db: &Db, query: &str) -> Result<String> {
    if protect::is_write(Kind::Sqlite, query) {
        return Err(AppError::Invalid(
            "Only a read statement (SELECT, WITH … SELECT, VALUES) can be explained".into(),
        ));
    }
    let sql = format!("EXPLAIN QUERY PLAN {query}");
    db.with(move |c| {
        let mut stmt = c.prepare(&sql).map_err(query_error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(query_error)?;
        let mut depth: HashMap<i64, usize> = HashMap::new();
        let mut out = String::new();
        for row in rows.take(LIST_LIMIT) {
            let (id, parent, detail) = row.map_err(query_error)?;
            let d = depth.get(&parent).map_or(0, |d| d + 1);
            depth.insert(id, d);
            let _ = writeln!(out, "{}{detail}", "  ".repeat(d));
        }
        Ok(out)
    })
    .await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A read-write connection to a new database file in `dir`.
    pub(crate) fn file_db(dir: &Path, read_only: bool) -> Db {
        let path = dir.join("test.db");
        std::fs::File::create(&path).unwrap();
        Db {
            path: path.display().to_string().into(),
            read_only,
            attached: Arc::new([]),
            kept: Arc::default(),
        }
    }

    pub(crate) fn setup(db: &Db, sql: &str) {
        Db {
            read_only: false,
            ..db.clone()
        }
        .open()
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    }

    pub(crate) fn connection(file: &Path, read_only: bool) -> Connection {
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

    #[tokio::test]
    async fn connecting_needs_an_existing_database_file_and_never_creates_one() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.db");
        let Err(AppError::Connection(message)) = connect(&connection(&missing, false)).await else {
            panic!("a missing file must not connect");
        };
        assert!(message.contains("missing.db"), "{message}");
        assert!(!missing.exists(), "no empty database is left behind");

        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "x".repeat(4096)).unwrap();
        let Err(AppError::Connection(message)) = connect(&connection(&text, true)).await else {
            panic!("a file that is not a database must not connect");
        };
        assert!(message.contains("not a database"), "{message}");

        // An empty file is an empty database.
        let empty = dir.path().join("empty.db");
        std::fs::File::create(&empty).unwrap();
        let db = connect(&connection(&empty, false)).await.unwrap();
        assert!(
            list_objects(&db, &["main".into()])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_schema_with_names_that_are_not_utf8_is_refused_instead_of_crashing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.db");
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute_batch(
            "CREATE TABLE t (a);
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE TABLE t (' || CAST(x'ff' AS TEXT) || ')';",
        )
        .unwrap();
        drop(raw);
        let Err(AppError::Connection(message)) = connect(&connection(&path, false)).await else {
            panic!("a schema that is not UTF-8 must not connect");
        };
        assert!(message.contains("UTF-8"), "{message}");
    }

    #[tokio::test]
    async fn lists_main_then_its_tables_and_views_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), true);
        setup(
            &db,
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE Orders (id INTEGER PRIMARY KEY AUTOINCREMENT,
                                  user_id INTEGER REFERENCES users (id));
             CREATE INDEX idx_orders_user ON Orders (user_id);
             CREATE VIEW v_names AS SELECT name FROM users;",
        );
        let top = list_objects(&db, &[]).await.unwrap();
        assert_eq!(top.len(), 1);
        assert_eq!(
            (top[0].name.as_str(), top[0].kind, top[0].leaf),
            ("main", ObjectKind::Database, false)
        );

        // AUTOINCREMENT made `sqlite_sequence`, which is not the user's.
        let nodes = list_objects(&db, &["main".into()]).await.unwrap();
        let names: Vec<_> = nodes
            .iter()
            .map(|n| (n.name.as_str(), n.meta.as_deref()))
            .collect();
        assert_eq!(
            names,
            [("Orders", None), ("users", None), ("v_names", Some("view"))]
        );
        assert_eq!(nodes[1].path, ["main", "users"]);
        assert!(nodes.iter().all(|n| n.kind == ObjectKind::Table && n.leaf));
        assert!(list_objects(&db, &["temp".into()]).await.is_err());

        let names = schema_names(&db, "main").await.unwrap();
        assert!(!names.truncated);
        let users = names.tables.iter().find(|t| t.name == "users").unwrap();
        let columns: Vec<_> = users
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.column_type.as_str()))
            .collect();
        assert_eq!(columns, [("id", "INTEGER"), ("name", "TEXT")]);
        assert_eq!(
            names
                .tables
                .iter()
                .find(|t| t.name == "v_names")
                .unwrap()
                .kind,
            "view"
        );

        let summary = schema_summary(&db).await.unwrap();
        assert!(
            summary.contains("users(id INTEGER, name TEXT)"),
            "{summary}"
        );

        let described = describe_table(&db, "Orders").await.unwrap();
        assert_eq!(described.columns.items[0].key, "PRI");
        assert_eq!(described.indexes[0].columns, ["user_id"]);
        assert_eq!(described.foreign_keys[0].ref_table, "main.users");
        assert!(matches!(
            describe_table(&db, "nope").await,
            Err(AppError::NotFound(_))
        ));

        let plan = explain_plan(&db, "SELECT * FROM Orders WHERE user_id = 1")
            .await
            .unwrap();
        assert!(plan.contains("idx_orders_user"), "{plan}");
        assert!(explain_plan(&db, "DELETE FROM users").await.is_err());
    }
}
