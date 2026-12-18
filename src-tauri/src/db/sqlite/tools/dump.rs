//! SQLite dump: the file's tables and rows, then its indexes, views and triggers, as SQL shaped
//! like the sqlite3 shell's `.dump`, so DBique's restore and `sqlite3 new.db < dump.sql` both
//! load it. Everything is read in one read transaction: the file as of one moment, even while
//! another program writes to it. Running a file is `restore`.

pub mod restore;
mod splitter;

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::time::Instant;

use rusqlite::Connection;
use serde::Deserialize;
use tokio::runtime::Handle;

use super::transfer::{literal, quote_name, writable_columns};
use crate::db::elapsed_ms;
use crate::db::mysql::dump::{DumpContent, DumpReport, NOT_WRITTEN, write_error};
use crate::db::mysql::exec::Job;
use crate::db::result_export::{WRITE_BUFFER, part_path, settle_part};
use crate::db::sqlite::{Db, MAIN, query_error};
use crate::error::{AppError, Result};

/// What the file starts with, as `.dump` does: rows load whatever order their foreign keys need.
const HEADER: &str = "PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n";

/// The options of the Dump dialog.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpOptions {
    pub content: DumpContent,
    /// Only these tables, with their indexes and triggers; `None` is every table and the views.
    pub tables: Option<Vec<String>>,
}

impl DumpOptions {
    /// Checked before the save dialog opens, so a hopeless request does not ask for a file.
    pub fn validate(&self) -> Result<()> {
        match &self.tables {
            Some(tables) if tables.is_empty() => {
                Err(AppError::Invalid("Select at least one table".into()))
            }
            _ => Ok(()),
        }
    }
}

/// A table, index, view or trigger of `sqlite_schema`.
struct Object {
    kind: String,
    name: String,
    /// The table an index or trigger belongs to; a table's own name.
    table: String,
    sql: String,
}

/// `<file name>-<YYYYMMDD-HHMMSS>.sql` for the save dialog.
pub fn dump_file_name(db: &Db) -> Result<String> {
    let stem = Path::new(db.file(MAIN)?)
        .file_stem()
        .map_or("database".into(), |s| s.to_string_lossy());
    Ok(crate::db::mysql::dump::dump_file_name(&stem))
}

/// The tables a dump of everything writes, by name: the dialog offers exactly these.
pub async fn tables(db: &Db) -> Result<Vec<String>> {
    db.with(|c| {
        let mut names: Vec<String> = objects(c, None)?
            .into_iter()
            .filter(|o| o.kind == "table")
            .map(|o| o.name)
            .collect();
        names.sort_by_cached_key(|n| n.to_ascii_lowercase());
        Ok(names)
    })
    .await
}

/// Writes the database to `path` as `options` say. A failure, or cancelling `job`, leaves any
/// earlier file at `path` untouched.
pub async fn dump(db: &Db, path: &Path, options: &DumpOptions, job: &Job) -> Result<DumpReport> {
    options.validate()?;
    // Cancelled while the save dialog was open.
    job.check()?;
    let started = Instant::now();
    let (target, options, run) = (path.to_owned(), options.clone(), job.clone());
    let outcome = db
        .with(move |c| {
            run.on_sqlite(c);
            dump_to(c, &target, &options, &run)
        })
        .await;
    let mut report = job.finish(outcome, NOT_WRITTEN)?;
    report.path = path.display().to_string();
    report.bytes = std::fs::metadata(path).map_or(0, |m| m.len());
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

fn dump_to(c: &Connection, path: &Path, options: &DumpOptions, job: &Job) -> Result<DumpReport> {
    // Its first read fixes the moment every later read sees; dropping it ends the read.
    let _snapshot = c.unchecked_transaction().map_err(query_error)?;
    // Before the file exists: a table that is gone must not replace the user's file.
    let objects = objects(c, options.tables.as_deref())?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    // Written beside the target and renamed when complete, so a failure keeps the previous file.
    let outcome = write_dump(c, &objects, options, w, job);
    Handle::current().block_on(settle_part(&tmp, path, outcome))
}

/// The user's objects in the order they were made, `tables` and what belongs to them when given.
/// SQLite's own `sqlite_…` tables are left out (their rows are written apart), and so are the
/// tables a virtual table keeps its data in, which creating it makes again.
fn objects(c: &Connection, tables: Option<&[String]>) -> Result<Vec<Object>> {
    let shadow: HashSet<String> = c
        .prepare("SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'shadow'")
        .and_then(|mut stmt| stmt.query_map([], |r| r.get(0))?.collect())
        .map_err(query_error)?;
    let all: Vec<Object> = c
        .prepare(
            "SELECT type, name, tbl_name, sql FROM main.sqlite_schema \
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY rowid",
        )
        .and_then(|mut stmt| {
            stmt.query_map([], |r| {
                Ok(Object {
                    kind: r.get(0)?,
                    name: r.get(1)?,
                    table: r.get(2)?,
                    sql: r.get(3)?,
                })
            })?
            .collect()
        })
        .map_err(query_error)?;
    let all = all.into_iter().filter(|o| !shadow.contains(&o.table));
    let Some(tables) = tables else {
        return Ok(all.collect());
    };
    let all: Vec<Object> = all.collect();
    if let Some(missing) = tables
        .iter()
        .find(|t| !all.iter().any(|o| o.kind == "table" && &o.name == *t))
    {
        return Err(AppError::NotFound(format!(
            "Table {missing} does not exist; choose the tables again"
        )));
    }
    // Views are left out: one may read tables that are not in the file.
    Ok(all
        .into_iter()
        .filter(|o| o.kind != "view" && tables.contains(&o.table))
        .collect())
}

/// Takes the writer by value so the file is closed (and renamable) when this returns.
fn write_dump(
    c: &Connection,
    objects: &[Object],
    options: &DumpOptions,
    mut w: BufWriter<File>,
    job: &Job,
) -> Result<DumpReport> {
    let structure = options.content != DumpContent::Data;
    let data = options.content != DumpContent::Structure;
    let mut report = DumpReport::default();
    put(&mut w, HEADER)?;
    for table in objects.iter().filter(|o| o.kind == "table") {
        job.check()?;
        report.tables += 1;
        if structure {
            statement(&mut w, &table.sql)?;
        }
        if data {
            report.rows += write_rows(c, &table.name, &mut w)?;
        }
    }
    if data {
        write_sequences(c, objects, &mut w)?;
    }
    // After the rows: an index is built once, and a trigger does not fire while they load.
    if structure {
        for kind in ["index", "view", "trigger"] {
            for object in objects.iter().filter(|o| o.kind == kind) {
                statement(&mut w, &object.sql)?;
                match kind {
                    "view" => report.views += 1,
                    "trigger" => report.triggers += 1,
                    _ => {}
                }
            }
        }
    }
    put(&mut w, "COMMIT;\n")?;
    w.flush().map_err(write_error)?;
    Ok(report)
}

fn put(w: &mut BufWriter<File>, text: &str) -> Result<()> {
    w.write_all(text.as_bytes()).map_err(write_error)
}

fn statement(w: &mut BufWriter<File>, sql: &str) -> Result<()> {
    put(w, sql)?;
    put(w, ";\n")
}

/// The rows of `table` as `INSERT INTO "t" VALUES(…)`, one each, as `.dump` writes them.
/// Generated columns are left out: SQLite computes them, and a `VALUES` without a column list
/// has none of them. A table whose rowid no column holds gets it first, as
/// `.dump --preserve-rowids` writes it (`INSERT INTO "t"(rowid,"a") VALUES(…)`): a restore would
/// number the rows again, and full-text indexes and programs may point at the old numbers.
fn write_rows(c: &Connection, table: &str, w: &mut BufWriter<File>) -> Result<u64> {
    let mut columns: Vec<String> = writable_columns(c, MAIN, table)?
        .iter()
        .map(|c| quote_name(&c.name))
        .collect();
    let rowid = hidden_rowid(c, table)?;
    if let Some(alias) = rowid {
        columns.insert(0, alias.to_string());
    }
    let name = quote_name(table);
    let mut stmt = c
        .prepare(&format!("SELECT {} FROM main.{name}", columns.join(", ")))
        .map_err(query_error)?;
    let head = match rowid {
        Some(_) => format!("INSERT INTO {name}({}) VALUES(", columns.join(",")),
        None => format!("INSERT INTO {name} VALUES("),
    };
    let mut rows = stmt.raw_query();
    let mut line = String::new();
    let mut count = 0;
    while let Some(row) = rows.next().map_err(query_error)? {
        line.clear();
        line.push_str(&head);
        for i in 0..columns.len() {
            if i > 0 {
                line.push(',');
            }
            literal(&mut line, row.get_ref(i).map_err(query_error)?);
        }
        line.push_str(");\n");
        put(w, &line)?;
        count += 1;
    }
    Ok(count)
}

/// The name to read and write `table`'s rowid under when no column holds it: `None` for a
/// WITHOUT ROWID table, a table whose `INTEGER PRIMARY KEY` is the rowid, and one whose columns
/// take all of `rowid`, `_rowid_` and `oid`.
fn hidden_rowid(c: &Connection, table: &str) -> Result<Option<&'static str>> {
    let without_rowid: bool = c
        .query_row(
            "SELECT wr FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
            [table],
            |r| r.get(0),
        )
        .map_err(query_error)?;
    if without_rowid {
        return Ok(None);
    }
    let columns: Vec<(String, String, i64)> = c
        .prepare("SELECT name, type, pk FROM pragma_table_xinfo(?1, 'main')")
        .and_then(|mut stmt| {
            stmt.query_map([table], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        })
        .map_err(query_error)?;
    // One INTEGER key column is the rowid, unless it is `INTEGER PRIMARY KEY DESC`, which SQLite
    // keeps in an index of its own (the `sqlite3` shell tells them apart the same way).
    let keys: Vec<&(String, String, i64)> = columns.iter().filter(|c| c.2 > 0).collect();
    if let [(_, kind, _)] = keys[..]
        && kind.eq_ignore_ascii_case("integer")
    {
        let key_index: bool = c
            .query_row(
                "SELECT count(*) > 0 FROM pragma_index_list(?1, 'main') WHERE origin = 'pk'",
                [table],
                |r| r.get(0),
            )
            .map_err(query_error)?;
        if !key_index {
            return Ok(None);
        }
    }
    Ok(["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|alias| !columns.iter().any(|c| c.0.eq_ignore_ascii_case(alias))))
}

/// The `AUTOINCREMENT` counters of the dumped tables. The rows alone would set each to the
/// highest key left, so a table whose last rows were deleted would reuse their keys.
fn write_sequences(c: &Connection, objects: &[Object], w: &mut BufWriter<File>) -> Result<()> {
    let exists: bool = c
        .query_row(
            "SELECT count(*) > 0 FROM main.sqlite_schema WHERE name = 'sqlite_sequence'",
            [],
            |r| r.get(0),
        )
        .map_err(query_error)?;
    if !exists {
        return Ok(());
    }
    let dumped: HashSet<&str> = objects
        .iter()
        .filter(|o| o.kind == "table")
        .map(|o| o.name.as_str())
        .collect();
    let mut stmt = c
        .prepare("SELECT name, seq FROM main.sqlite_sequence")
        .map_err(query_error)?;
    let mut rows = stmt.raw_query();
    let mut sql = String::new();
    while let Some(row) = rows.next().map_err(query_error)? {
        let name = row.get_ref(0).map_err(query_error)?;
        if !name.as_str().is_ok_and(|n| dumped.contains(n)) {
            continue;
        }
        // Only this table's counter: the file may load into a database with other tables.
        sql.clear();
        sql.push_str("DELETE FROM sqlite_sequence WHERE name = ");
        literal(&mut sql, name);
        sql.push_str(";\nINSERT INTO sqlite_sequence VALUES(");
        literal(&mut sql, name);
        sql.push(',');
        literal(&mut sql, row.get_ref(1).map_err(query_error)?);
        sql.push_str(");\n");
        put(w, &sql)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::types::ValueRef;

    use super::*;

    /// `v` as the dump writes it, and what SQLite reads that text back as.
    fn round_trip(c: &Connection, v: ValueRef<'_>) -> (String, rusqlite::types::Value) {
        let mut text = String::new();
        literal(&mut text, v);
        let back = c
            .query_row(&format!("SELECT {text}"), [], |r| r.get(0))
            .unwrap();
        (text, back)
    }

    #[test]
    fn reals_read_back_as_the_same_bits() {
        use rusqlite::types::Value;
        let c = Connection::open_in_memory().unwrap();
        let mut reals = vec![
            0.1,
            -0.0,
            1e308,
            -1e308,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
            1.0 / 3.0,
            123_456.789,
            1e16,
            2f64.powi(53) + 2.0,
            3.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        // And a spread of bit patterns, from a fixed seed.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..2000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let f = f64::from_bits(seed);
            if f.is_finite() {
                reals.push(f);
            }
        }
        for f in reals {
            let (text, back) = round_trip(&c, ValueRef::Real(f));
            match back {
                Value::Real(b) => assert_eq!(b.to_bits(), f.to_bits(), "{f:e} as {text}"),
                other => panic!("{f:e} as {text} read back as {other:?}"),
            }
        }
    }

    #[test]
    fn other_values_read_back_as_the_same_value_and_type() {
        use rusqlite::types::Value;
        let c = Connection::open_in_memory().unwrap();
        let cases = [
            (ValueRef::Null, Value::Null),
            (ValueRef::Integer(i64::MIN), Value::Integer(i64::MIN)),
            (ValueRef::Integer(i64::MAX), Value::Integer(i64::MAX)),
            (ValueRef::Blob(b""), Value::Blob(Vec::new())),
            (
                ValueRef::Blob(b"\x00\xff'"),
                Value::Blob(b"\x00\xff'".to_vec()),
            ),
            (ValueRef::Text(b""), Value::Text(String::new())),
            (
                ValueRef::Text("it's\n\\ 한글 \"q\"".as_bytes()),
                Value::Text("it's\n\\ 한글 \"q\"".into()),
            ),
        ];
        for (v, want) in cases {
            assert_eq!(round_trip(&c, v).1, want, "{v:?}");
        }
    }

    #[test]
    fn sqlite_stores_no_nan() {
        // So a dump never meets one: it reads back as NULL.
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t (x REAL, y)").unwrap();
        c.execute("INSERT INTO t VALUES (?1, ?1)", [f64::NAN])
            .unwrap();
        let (x, y): (Option<f64>, Option<f64>) = c
            .query_row("SELECT x, y FROM t", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((x, y), (None, None));
    }
}
