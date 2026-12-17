//! SQLite: table export (CSV, JSON, SQL INSERT), whole-result export and CSV import. Like every
//! SQLite operation they run on a connection of their own on a blocking thread, and rows stream
//! between the database and the file, never held as a whole. The file writers and the CSV reader
//! are the async ones every engine shares, so that thread drives them with `Handle::block_on`.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::Rows;
use rusqlite::types::{Value as SqlValue, ValueRef};
use serde_json::{Map, Value};
use tokio::runtime::Handle;

use crate::db::elapsed_ms;
use crate::db::mysql::ColumnKind;
use crate::db::mysql::dump::{NOT_WRITTEN, Picks, write_error};
use crate::db::mysql::exec::Job;
use crate::db::mysql::tools::csv::{self, CsvFile};
use crate::db::mysql::tools::edit::hex_bytes;
use crate::db::mysql::tools::query_export::unique_keys;
use crate::db::mysql::tools::transfer::{
    ExportFormat, ExportReport, ImportColumn, ImportOptions, ImportPick, ImportReport, SAMPLE_ROWS,
};
use crate::db::postgres::session::Setup;
use crate::db::protect;
use crate::db::result_export::{
    Cell, ResultExportReport, ResultFormat, ResultWriter, WRITE_BUFFER, number, part_path,
    settle_part,
};
use crate::db::sqlite::{Db, column_kind, query_error, value};
use crate::error::{AppError, Result};
use crate::store::Kind;

/// An exported INSERT carries at most this many rows…
const INSERT_ROWS: usize = 500;
/// …or about this many bytes of them, whichever comes first.
const INSERT_BYTES: usize = 1 << 20;

/// Files the user picked for import, by one-time token.
static PICKS: Picks = Picks::new();

/// A name in `"…"`, an inner `"` doubled.
pub(super) fn quote_name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn not_a_read() -> AppError {
    AppError::Invalid(
        "Only statements that read (SELECT, WITH, VALUES, a PRAGMA that reports) can be \
         exported, because the export runs the statement again"
            .into(),
    )
}

/// Refuses statements that write: the export runs the text again, and doing a write twice is not
/// what "export" says.
pub fn ensure_read_only(query: &str) -> Result<()> {
    if protect::is_write(Kind::Sqlite, query) {
        return Err(not_a_read());
    }
    Ok(())
}

// --- Whole-result export and CSV/JSON table export ---

/// A cell as CSV text: NULL is `None`, a BLOB (and text that is not UTF-8) `0x…` hex, a number
/// as the grid shows it.
fn csv_field(v: ValueRef<'_>) -> Option<Cow<'_, str>> {
    if let ValueRef::Text(t) = v
        && let Ok(text) = std::str::from_utf8(t)
    {
        return Some(Cow::Borrowed(text));
    }
    match value(v) {
        Value::Null => None,
        Value::String(s) => Some(Cow::Owned(s)),
        n => Some(Cow::Owned(n.to_string())),
    }
}

fn xlsx_cell(v: ValueRef<'_>) -> Cell<'_> {
    match v {
        ValueRef::Integer(i) => {
            let text = i.to_string();
            number(&text, false).map_or_else(|| Cell::Text(text.into()), Cell::Num)
        }
        ValueRef::Real(f) if f.is_finite() => Cell::Num(f),
        v => csv_field(v).map_or(Cell::Blank, Cell::Text),
    }
}

/// Rows of the statement into the writer; true when the cap cut the result short.
fn write_rows(
    rt: &Handle,
    rows: &mut Rows<'_>,
    names: &[String],
    w: &mut ResultWriter,
    cap: u64,
) -> Result<bool> {
    let keys = unique_keys(names);
    let mut buf = Vec::new();
    match w.format() {
        ResultFormat::Csv => {
            csv::write_record(&mut buf, names.iter().map(|n| Some(n.as_str())), ',');
            rt.block_on(w.put(&buf))?;
        }
        ResultFormat::Json => {}
        ResultFormat::Xlsx => w.xlsx_header(names)?,
    }
    while let Some(row) = rows.next().map_err(query_error)? {
        if w.rows() == cap {
            return Ok(true);
        }
        let cells = (0..names.len())
            .map(|i| row.get_ref(i))
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(query_error)?;
        buf.clear();
        match w.format() {
            ResultFormat::Csv => {
                let fields: Vec<_> = cells.iter().map(|v| csv_field(*v)).collect();
                csv::write_record(&mut buf, fields.iter().map(|f| f.as_deref()), ',');
                rt.block_on(w.csv_row(&buf))?;
            }
            ResultFormat::Json => {
                let object: Map<String, Value> = keys
                    .iter()
                    .cloned()
                    .zip(cells.iter().map(|v| value(*v)))
                    .collect();
                serde_json::to_writer(&mut buf, &object).map_err(AppError::internal)?;
                rt.block_on(w.json_row(&buf))?;
            }
            ResultFormat::Xlsx => w.xlsx_row(cells.iter().map(|v| xlsx_cell(*v)))?,
        }
    }
    Ok(false)
}

/// Runs `sql` and writes its rows to `path`, at most `cap`. Only a statement SQLite calls
/// read-only runs, the one the grid pages by running it again.
fn rows_to_file(
    c: &rusqlite::Connection,
    sql: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    started: Instant,
) -> Result<ResultExportReport> {
    // Prepared before the file exists: a wrong statement leaves nothing behind.
    let mut stmt = c.prepare(sql).map_err(query_error)?;
    if stmt.column_count() == 0 {
        return Err(AppError::Invalid(
            "The statement returns no rows to export".into(),
        ));
    }
    if !stmt.readonly() && stmt.is_explain() == 0 {
        return Err(not_a_read());
    }
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let rt = Handle::current();
    let mut w = rt.block_on(ResultWriter::create(path, format))?;
    match write_rows(&rt, &mut stmt.raw_query(), &names, &mut w, cap) {
        Ok(capped) => rt.block_on(w.finish(capped, started)),
        Err(e) => {
            rt.block_on(w.discard());
            Err(e)
        }
    }
}

/// Writes the whole result of `query`, a statement that only reads, to `path`, at most `cap`
/// rows. Nothing is written to `path` unless every row got through; cancelling `job` stops it.
/// `setup`: on the connection a query tab keeps, so it reads what that one's transaction and
/// temporary tables hold.
pub async fn export_query(
    db: &Db,
    query: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
    setup: &Setup,
) -> Result<ResultExportReport> {
    ensure_read_only(query)?;
    // Cancelled while the save dialog was open.
    job.check()?;
    let started = Instant::now();
    let (sql, path, run) = (query.to_owned(), path.to_owned(), job.clone());
    let outcome = db
        .with_tab(setup, move |c| {
            run.on_sqlite(c);
            rows_to_file(c, &sql, format, &path, cap, started)
        })
        .await;
    job.finish(outcome, NOT_WRITTEN)
}

// --- Table export ---

/// A column of a table or view.
pub(super) struct Column {
    pub(super) name: String,
    /// The declared type (`VARCHAR(20)`, or empty), which sets the column's affinity.
    declared: String,
    /// Generated, or a hidden column of a virtual table: an INSERT cannot set it.
    hidden: bool,
}

/// The columns of `table` (a table or view) of `schema`, in order.
fn columns(c: &rusqlite::Connection, schema: &str, table: &str) -> Result<Vec<Column>> {
    let mut stmt = c
        .prepare("SELECT name, type, hidden FROM pragma_table_xinfo(?1, ?2) ORDER BY cid")
        .map_err(query_error)?;
    let columns = stmt
        .query_map([table, schema], |row| {
            Ok(Column {
                name: row.get(0)?,
                declared: row.get(1)?,
                hidden: row.get::<_, i64>(2)? != 0,
            })
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(query_error)?;
    if columns.is_empty() {
        return Err(AppError::NotFound(format!("Table {table} not found")));
    }
    Ok(columns)
}

/// The columns an INSERT can set, in table order.
pub(super) fn writable_columns(
    c: &rusqlite::Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<Column>> {
    let mut columns = columns(c, schema, table)?;
    columns.retain(|c| !c.hidden);
    Ok(columns)
}

fn hex(out: &mut String, bytes: &[u8]) {
    out.push_str("X'");
    crate::db::push_hex(out, bytes);
    out.push('\'');
}

/// A cell as a SQLite literal: numbers bare, text `'…'` (`'` doubled, a backslash plain), a BLOB
/// `X'…'`. Text that is not UTF-8 or holds a NUL (which would end the statement) goes as hex
/// cast to text, which keeps its bytes.
pub(super) fn literal(out: &mut String, v: ValueRef<'_>) {
    match v {
        ValueRef::Null => out.push_str("NULL"),
        ValueRef::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        // `{:?}` is the shortest text that reads back as the same double, and keeps `.0`, so the
        // value stays REAL.
        ValueRef::Real(f) if f.is_finite() => {
            let _ = write!(out, "{f:?}");
        }
        // SQLite reads a number too large for a double as infinity, and stores no NaN.
        ValueRef::Real(f) => out.push_str(if f > 0.0 { "1e999" } else { "-1e999" }),
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(text) if !text.contains('\0') => {
                out.push('\'');
                out.push_str(&text.replace('\'', "''"));
                out.push('\'');
            }
            _ => {
                out.push_str("CAST(");
                hex(out, t);
                out.push_str(" AS TEXT)");
            }
        },
        ValueRef::Blob(b) => hex(out, b),
    }
}

/// The part file's INSERTs: `head`, then up to `INSERT_ROWS` tuples each. Takes the writer by
/// value so the file is closed (and renamable) when this returns.
fn insert_statements(
    rows: &mut Rows<'_>,
    width: usize,
    head: &str,
    mut w: BufWriter<File>,
) -> Result<u64> {
    let mut buf = String::new();
    let (mut count, mut in_statement, mut size) = (0u64, 0usize, 0usize);
    while let Some(row) = rows.next().map_err(query_error)? {
        buf.clear();
        buf.push_str(if in_statement == 0 { head } else { ",\n" });
        buf.push('(');
        for i in 0..width {
            if i > 0 {
                buf.push_str(", ");
            }
            literal(&mut buf, row.get_ref(i).map_err(query_error)?);
        }
        buf.push(')');
        in_statement += 1;
        size += buf.len();
        if in_statement == INSERT_ROWS || size >= INSERT_BYTES {
            buf.push_str(";\n");
            (in_statement, size) = (0, 0);
        }
        w.write_all(buf.as_bytes()).map_err(write_error)?;
        count += 1;
    }
    if in_statement > 0 {
        w.write_all(b";\n").map_err(write_error)?;
    }
    w.flush().map_err(write_error)?;
    Ok(count)
}

/// The rows of `table` as INSERT statements into the bare table name, so the file loads into
/// any database. Generated columns are left out: SQLite computes them and refuses a value.
fn write_sql(c: &rusqlite::Connection, schema: &str, table: &str, path: &Path) -> Result<u64> {
    let names: Vec<String> = writable_columns(c, schema, table)?
        .iter()
        .map(|c| quote_name(&c.name))
        .collect();
    let list = names.join(", ");
    let name = quote_name(table);
    let head = format!("INSERT INTO {name} ({list}) VALUES\n");
    let mut stmt = c
        .prepare(&format!("SELECT {list} FROM {}.{name}", quote_name(schema)))
        .map_err(query_error)?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    let outcome = insert_statements(&mut stmt.raw_query(), names.len(), &head, w);
    Handle::current().block_on(settle_part(&tmp, path, outcome))
}

/// Writes every row of `table` (a table or view) of `schema` to `path`. The rows go to a part
/// file beside it, renamed over `path` only when complete, so a failure (or cancelling `job`)
/// leaves any earlier file untouched.
pub async fn export_table(
    db: &Db,
    schema: &str,
    table: &str,
    format: ExportFormat,
    path: &Path,
    job: &Job,
) -> Result<ExportReport> {
    // Cancelled while the save dialog was open.
    job.check()?;
    let started = Instant::now();
    let (schema, table, target, run) = (
        schema.to_owned(),
        table.to_owned(),
        path.to_owned(),
        job.clone(),
    );
    let outcome = db
        .with(move |c| {
            run.on_sqlite(c);
            let format = match format {
                ExportFormat::Csv => ResultFormat::Csv,
                ExportFormat::Json => ResultFormat::Json,
                ExportFormat::Sql => return write_sql(c, &schema, &table, &target),
            };
            let sql = format!(
                "SELECT * FROM {}.{}",
                quote_name(&schema),
                quote_name(&table)
            );
            Ok(rows_to_file(c, &sql, format, &target, u64::MAX, started)?.rows)
        })
        .await;
    let rows = job.finish(outcome, NOT_WRITTEN)?;
    Ok(ExportReport {
        path: path.display().to_string(),
        rows,
        bytes: tokio::fs::metadata(path).await.map_or(0, |m| m.len()),
        elapsed_ms: elapsed_ms(started),
    })
}

// --- CSV import ---

/// Reads the head of a picked file for the mapping prompt and remembers the file.
pub async fn import_pick(db: &Db, schema: &str, table: &str, path: PathBuf) -> Result<ImportPick> {
    let (schema, name) = (schema.to_owned(), table.to_owned());
    let columns = db
        .with(move |c| writable_columns(c, &schema, &name))
        .await?;
    let delimiter = csv::file_delimiter(&path).await?;
    let mut file = CsvFile::open(&path, delimiter, columns.len() == 1).await?;
    let mut records = Vec::new();
    while records.len() <= SAMPLE_ROWS {
        match file.next_record().await? {
            Some((_, record)) => records.push(record),
            None => break,
        }
    }
    if records.is_empty() {
        return Err(AppError::Invalid("The file has no rows".into()));
    }
    let header = records.remove(0);
    Ok(ImportPick {
        file_name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        token: PICKS.remember(path)?,
        delimiter: delimiter.to_string(),
        header,
        sample: records,
        columns: columns
            .into_iter()
            .map(|c| ImportColumn {
                name: c.name,
                column_type: c.declared,
            })
            .collect(),
    })
}

/// The INSERT of an import: one row of the mapped columns, each a parameter.
struct Plan {
    sql: String,
    /// Per mapped column: a BLOB column, which takes `0x…` hex (as the export writes a BLOB) as
    /// bytes.
    binary: Vec<bool>,
}

impl Plan {
    /// `mapping` checked against the columns of `table` in `schema`.
    fn new(
        schema: &str,
        table: &str,
        columns: &[Column],
        mapping: &[Option<String>],
    ) -> Result<Self> {
        let mut names: Vec<&str> = Vec::new();
        let mut binary = Vec::new();
        for target in mapping.iter().flatten() {
            // SQLite names ignore ASCII case.
            let Some(column) = columns.iter().find(|c| c.name.eq_ignore_ascii_case(target)) else {
                return Err(AppError::Invalid(format!(
                    "{table} has no writable column {target}"
                )));
            };
            if names.contains(&column.name.as_str()) {
                return Err(AppError::Invalid(format!(
                    "Column {target} is mapped twice"
                )));
            }
            names.push(&column.name);
            binary.push(column_kind(&column.declared) == ColumnKind::Binary);
        }
        if names.is_empty() {
            return Err(AppError::Invalid("Map at least one column".into()));
        }
        let list: Vec<String> = names.into_iter().map(quote_name).collect();
        Ok(Self {
            sql: format!(
                "INSERT INTO {}.{} ({}) VALUES ({})",
                quote_name(schema),
                quote_name(table),
                list.join(", "),
                vec!["?"; list.len()].join(", ")
            ),
            binary,
        })
    }
}

/// Inserts the records row by row through one prepared statement (SQLite runs in this process,
/// so there is no round trip to save by batching), and a refused row names its line.
fn copy_rows(
    rt: &Handle,
    c: &rusqlite::Connection,
    file: &mut CsvFile,
    plan: &Plan,
    options: &ImportOptions,
    job: &Job,
) -> Result<u64> {
    let mut stmt = c.prepare(&plan.sql).map_err(query_error)?;
    let mut rows = 0;
    let mut skip_header = options.has_header;
    while let Some((line, record)) = rt.block_on(file.next_record())? {
        // `Stop` interrupts a running statement only, and between rows none runs.
        job.check()?;
        if skip_header {
            skip_header = false;
            continue;
        }
        if record.len() != options.mapping.len() {
            return Err(AppError::Invalid(format!(
                "Line {line}: expected {} fields, found {}",
                options.mapping.len(),
                record.len()
            )));
        }
        let fields = record
            .into_iter()
            .zip(&options.mapping)
            .filter_map(|(field, target)| target.is_some().then_some(field));
        for (i, (field, &binary)) in fields.zip(&plan.binary).enumerate() {
            let value = match field {
                // An empty field is NULL only when asked; a quoted empty one is always a value.
                None if options.empty_as_null => SqlValue::Null,
                None => SqlValue::Text(String::new()),
                Some(text) if binary => {
                    hex_bytes(&text).map_or(SqlValue::Text(text), SqlValue::Blob)
                }
                Some(text) => SqlValue::Text(text),
            };
            stmt.raw_bind_parameter(i + 1, value).map_err(query_error)?;
        }
        stmt.raw_execute()
            .map_err(|e| AppError::Query(format!("Line {line}: {}", query_error(e))))?;
        rows += 1;
    }
    Ok(rows)
}

/// Inserts the rows of a picked file into `table` in one transaction, rolled back on the first
/// error or when `job` is cancelled. The token comes from `import_pick`.
pub async fn import_csv(
    db: &Db,
    schema: &str,
    table: &str,
    token: &str,
    options: ImportOptions,
    job: &Job,
) -> Result<ImportReport> {
    if db.read_only {
        return Err(AppError::Invalid(
            "This is a read-only connection: writes are refused".into(),
        ));
    }
    let started = Instant::now();
    let delimiter = csv::parse_delimiter(&options.delimiter)?;
    let (schema, table, token, run) = (
        schema.to_owned(),
        table.to_owned(),
        token.to_owned(),
        job.clone(),
    );
    let loaded = db
        .with(move |c| {
            run.on_sqlite(c);
            let columns = writable_columns(c, &schema, &table)?;
            let plan = Plan::new(&schema, &table, &columns, &options.mapping)?;
            let path = PICKS.take(&token)?;
            let rt = Handle::current();
            let mut file = rt.block_on(CsvFile::open(&path, delimiter, columns.len() == 1))?;
            // A failure leaves the transaction open, and closing the connection rolls it back.
            c.execute_batch("BEGIN IMMEDIATE").map_err(query_error)?;
            let rows = copy_rows(&rt, c, &mut file, &plan, &options, &run)?;
            c.execute_batch("COMMIT").map_err(query_error)?;
            Ok(rows)
        })
        .await;
    Ok(ImportReport {
        rows: job.finish(loaded, "Nothing was imported.")?,
        elapsed_ms: elapsed_ms(started),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(v: ValueRef<'_>) -> String {
        let mut out = String::new();
        literal(&mut out, v);
        out
    }

    #[test]
    fn literals_keep_every_value_as_sqlite_reads_it_back() {
        assert_eq!(lit(ValueRef::Real(3.0)), "3.0");
        assert_eq!(lit(ValueRef::Real(1e300)), "1e300");
        assert_eq!(lit(ValueRef::Real(f64::NEG_INFINITY)), "-1e999");
        assert_eq!(lit(ValueRef::Integer(i64::MIN)), "-9223372036854775808");
        assert_eq!(lit(ValueRef::Text(br"it's a\b")), r"'it''s a\b'");
        assert_eq!(lit(ValueRef::Text(b"a\0b")), "CAST(X'610062' AS TEXT)");
        assert_eq!(lit(ValueRef::Text(b"\xff")), "CAST(X'ff' AS TEXT)");
        assert_eq!(lit(ValueRef::Blob(b"")), "X''");
    }

    #[test]
    fn the_import_plan_checks_the_mapping() {
        let column = |name: &str, declared: &str| Column {
            name: name.into(),
            declared: declared.into(),
            hidden: false,
        };
        let columns = [column("id", "INTEGER"), column("Data", "BLOB")];
        let plan = Plan::new(
            "main",
            "t",
            &columns,
            &[Some("data".into()), None, Some("id".into())],
        )
        .unwrap();
        assert_eq!(
            plan.sql,
            "INSERT INTO \"main\".\"t\" (\"Data\", \"id\") VALUES (?, ?)"
        );
        assert_eq!(plan.binary, [true, false]);
        for mapping in [
            vec![Some("missing".to_string())],
            vec![Some("id".into()), Some("ID".into())],
            vec![None, None],
        ] {
            assert!(
                Plan::new("main", "t", &columns, &mapping).is_err(),
                "{mapping:?}"
            );
        }
    }
}
