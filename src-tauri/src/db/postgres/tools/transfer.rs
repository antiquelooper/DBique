//! PostgreSQL: table export (CSV, JSON, SQL INSERT), whole-result export and CSV import. Rows
//! stream between the server and the file, never held as a whole. They travel in PostgreSQL's
//! text form, which every type has and reads back, so the server does every conversion.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Instant;

use futures_util::StreamExt;
use futures_util::future::join3;
use serde_json::{Map, Value};
use tokio::fs::File;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, SimpleQueryMessage, SimpleQueryRow, SimpleQueryStream};

use super::table::refuse_system;
use crate::db::elapsed_ms;
use crate::db::mysql::dump::{NOT_WRITTEN, Picks, put, write_error};
use crate::db::mysql::exec::Job;
use crate::db::mysql::tools::csv::{self, CsvFile, Record};
use crate::db::mysql::tools::query_export::unique_keys;
use crate::db::mysql::tools::transfer::{
    ExportFormat, ExportReport, ImportColumn, ImportOptions, ImportPick, ImportReport, SAMPLE_ROWS,
};
use crate::db::postgres::session::apply_schema;
use crate::db::postgres::{
    Db, cell, error_text, pg_error, qualified, query_error, quote_ident, text,
};
use crate::db::protect;
use crate::db::result_export::{
    Cell, ResultExportReport, ResultFormat, ResultWriter, WRITE_BUFFER, number, part_path,
    settle_part,
};
use crate::error::{AppError, Result};
use crate::store::Kind;

/// An INSERT (written by an export, sent by an import) carries at most this many rows…
const INSERT_ROWS: usize = 500;
/// …or about this many bytes of them, whichever comes first.
const INSERT_BYTES: usize = 1 << 20;
/// Parameters one statement binds at most: the protocol counts them in 16 bits.
const MAX_PARAMS: usize = 65_535;

/// Files the user picked for import, by one-time token.
static PICKS: Picks = Picks::new();

/// The rows of a statement in text form, read as they arrive.
struct Source {
    sql: String,
    names: Vec<String>,
    types: Vec<Type>,
    stream: Pin<Box<SimpleQueryStream>>,
}

impl Source {
    /// Preparing names the columns and their types, and refuses text with several statements
    /// before anything runs.
    async fn open(c: &Client, sql: &str) -> Result<Self> {
        let prepared = c.prepare(sql).await.map_err(|e| query_error(&e, sql))?;
        if prepared.columns().is_empty() {
            return Err(AppError::Invalid(
                "The statement returns no rows to export".into(),
            ));
        }
        let names = prepared
            .columns()
            .iter()
            .map(|c| c.name().to_owned())
            .collect();
        let types = prepared
            .columns()
            .iter()
            .map(|c| c.type_().clone())
            .collect();
        drop(prepared);
        let stream = c
            .simple_query_raw(sql)
            .await
            .map_err(|e| query_error(&e, sql))?;
        Ok(Self {
            sql: sql.to_owned(),
            names,
            types,
            stream: Box::pin(stream),
        })
    }

    async fn next(&mut self) -> Result<Option<SimpleQueryRow>> {
        while let Some(message) = self.stream.next().await {
            if let SimpleQueryMessage::Row(row) = message.map_err(|e| query_error(&e, &self.sql))? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
}

/// Every cell of a row as the server's text.
fn cells(row: &SimpleQueryRow) -> Result<Vec<Option<&str>>> {
    (0..row.len())
        .map(|i| row.try_get(i).map_err(pg_error))
        .collect()
}

/// Runs `work` on a connection of its own, in a read-only transaction, with `schema` first in
/// its `search_path` when given (a query tab's default schema). `work` says whether it read
/// every row; if not (the cap, a failure, `Stop`), the server is asked to stop sending and the
/// connection closes, instead of reading what is left on its way back to the pool.
async fn on_export_connection<T>(
    db: &Db,
    database: Option<&str>,
    schema: Option<&str>,
    job: &Job,
    work: impl AsyncFnOnce(&Client) -> Result<(T, bool)>,
) -> Result<T> {
    // Cancelled while the save dialog was open.
    job.check()?;
    let c = db.get(database).await?;
    job.on_postgres(&c);
    let outcome = async {
        if schema.is_some() {
            apply_schema(&c, schema).await.map_err(pg_error)?;
        }
        c.batch_execute("BEGIN READ ONLY").await.map_err(pg_error)?;
        work(&c).await
    }
    .await;
    if matches!(outcome, Ok((_, true))) {
        c.release();
    } else {
        if let Some(token) = job.postgres_cancel() {
            let _ = token.cancel_query(db.tls()).await;
        }
        drop(c);
    }
    job.finish(outcome.map(|(value, _)| value), NOT_WRITTEN)
}

/// Refuses statements that write or have side effects: the export runs the text again, and
/// doing a write twice is not what "export" says. (The transaction it runs in is read-only too,
/// which catches a function that writes.)
pub fn ensure_read_only(query: &str) -> Result<()> {
    if protect::is_write(Kind::Postgres, query) {
        return Err(AppError::Invalid(
            "Only statements that read (SELECT, WITH, VALUES, TABLE, SHOW, EXPLAIN) can be \
             exported, because the export runs the statement again"
                .into(),
        ));
    }
    Ok(())
}

// --- Whole-result export and CSV/JSON table export ---

/// A cell as CSV text: NULL is `None`, a boolean `true` or `false` (not the server's `t`, `f`),
/// anything else the server's text, which an import reads back through the column's own input
/// function (a `bytea` stays `\x…`).
fn csv_field<'a>(ty: &Type, text: Option<&'a str>) -> Option<&'a str> {
    text.map(|t| match (*ty == Type::BOOL, t) {
        (true, "t") => "true",
        (true, _) => "false",
        _ => t,
    })
}

fn xlsx_cell<'a>(ty: &Type, text: Option<&'a str>) -> Cell<'a> {
    let Some(text) = text else {
        return Cell::Blank;
    };
    let float = *ty == Type::FLOAT4 || *ty == Type::FLOAT8;
    if *ty == Type::BOOL {
        return Cell::Bool(text == "t");
    }
    if (float || [Type::INT2, Type::INT4, Type::INT8, Type::NUMERIC].contains(ty))
        && let Some(n) = number(text, float)
    {
        return Cell::Num(n);
    }
    Cell::Text(text.into())
}

/// Rows of the statement into the writer; true when the cap cut the result short.
async fn write_rows(src: &mut Source, w: &mut ResultWriter, cap: u64) -> Result<bool> {
    let keys = unique_keys(&src.names);
    let mut buf = Vec::new();
    match w.format() {
        ResultFormat::Csv => {
            csv::write_record(&mut buf, src.names.iter().map(|n| Some(n.as_str())), ',');
            w.put(&buf).await?;
        }
        ResultFormat::Json => {}
        ResultFormat::Xlsx => w.xlsx_header(&src.names)?,
    }
    while let Some(row) = src.next().await? {
        if w.rows() == cap {
            return Ok(true);
        }
        let texts = cells(&row)?;
        let typed = texts.iter().zip(&src.types);
        buf.clear();
        match w.format() {
            ResultFormat::Csv => {
                csv::write_record(&mut buf, typed.map(|(t, ty)| csv_field(ty, *t)), ',');
                w.csv_row(&buf).await?;
            }
            ResultFormat::Json => {
                let object: Map<String, Value> = keys
                    .iter()
                    .zip(typed)
                    .map(|(key, (t, ty))| (key.clone(), cell(Some(ty), *t)))
                    .collect();
                serde_json::to_writer(&mut buf, &object).map_err(AppError::internal)?;
                w.json_row(&buf).await?;
            }
            ResultFormat::Xlsx => w.xlsx_row(typed.map(|(t, ty)| xlsx_cell(ty, *t)))?,
        }
    }
    Ok(false)
}

async fn rows_to_file(
    c: &Client,
    sql: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    started: Instant,
) -> Result<ResultExportReport> {
    // Opened before the file exists: a wrong statement must not truncate a file the user chose
    // to replace.
    let mut src = Source::open(c, sql).await?;
    let mut w = ResultWriter::create(path, format).await?;
    match write_rows(&mut src, &mut w, cap).await {
        Ok(capped) => w.finish(capped, started).await,
        Err(e) => {
            w.discard().await;
            Err(e)
        }
    }
}

/// Writes the whole first result set of `query` to `path`, at most `cap` rows, on a connection
/// of its own, with `schema` (the schema the result's tab ran with) first in its `search_path`.
/// Nothing is written to `path` unless every row got through; cancelling `job` stops it.
#[allow(clippy::too_many_arguments)]
pub async fn export_query(
    db: &Db,
    database: Option<&str>,
    schema: Option<&str>,
    query: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
) -> Result<ResultExportReport> {
    ensure_read_only(query)?;
    let started = Instant::now();
    on_export_connection(db, database, schema, job, async |c| {
        let report = rows_to_file(c, query, format, path, cap, started).await?;
        let complete = !report.capped;
        Ok((report, complete))
    })
    .await
}

// --- Table export ---

/// A column of a table or view as the catalog has it.
struct Column {
    name: String,
    /// With its modifiers (`numeric(10,2)`), for the mapping prompt.
    shown: String,
    /// Without them (`numeric`): an import casts text to this and lets the INSERT's assignment
    /// cast apply the modifiers, which refuses a value that is too long where an explicit cast
    /// would cut it.
    cast: String,
    generated: bool,
    /// `GENERATED ALWAYS AS IDENTITY`: takes a value only through `OVERRIDING SYSTEM VALUE`.
    always: bool,
}

/// The columns of `schema.table` (a table, view, materialized view or foreign table), in order.
async fn columns(c: &Client, schema: &str, table: &str) -> Result<Vec<Column>> {
    let rows = c
        .query(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod), format_type(a.atttypid, NULL), \
             a.attgenerated <> '', a.attidentity = 'a' \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
             AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&schema, &table],
        )
        .await
        .map_err(pg_error)?;
    if rows.is_empty() {
        return Err(AppError::NotFound(format!(
            "Table {schema}.{table} not found"
        )));
    }
    rows.iter()
        .map(|row| {
            Ok(Column {
                name: text(row, 0)?,
                shown: text(row, 1)?,
                cast: text(row, 2)?,
                generated: row.try_get(3).map_err(AppError::internal)?,
                always: row.try_get(4).map_err(AppError::internal)?,
            })
        })
        .collect()
}

/// A cell as a SQL literal: numbers and booleans bare, NULL, anything else the server's text in
/// quotes, which every type reads (`standard_conforming_strings` is on, so only `'` needs care).
fn literal(out: &mut String, ty: &Type, text: Option<&str>) {
    let Some(text) = text else {
        out.push_str("NULL");
        return;
    };
    // `NaN` and `Infinity` are no literals, and a number too long for a double stays quoted.
    let bare = [
        Type::INT2,
        Type::INT4,
        Type::INT8,
        Type::FLOAT4,
        Type::FLOAT8,
        Type::NUMERIC,
    ]
    .contains(ty)
        && text.parse::<f64>().is_ok_and(f64::is_finite);
    if *ty == Type::BOOL {
        out.push_str(if text == "t" { "true" } else { "false" });
    } else if bare {
        out.push_str(text);
    } else {
        out.push('\'');
        for ch in text.chars() {
            if ch == '\'' {
                out.push('\'');
            }
            out.push(ch);
        }
        out.push('\'');
    }
}

/// The part file's INSERTs: `head` then up to `INSERT_ROWS` tuples each. Takes the writer by
/// value so the file is closed (and renamable) when this returns.
async fn insert_statements(src: &mut Source, head: &str, mut w: BufWriter<File>) -> Result<u64> {
    put(
        &mut w,
        "SET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\n\n",
    )
    .await?;
    let mut buf = String::new();
    let (mut rows, mut in_statement, mut size) = (0u64, 0usize, 0usize);
    while let Some(row) = src.next().await? {
        buf.clear();
        buf.push_str(if in_statement == 0 { head } else { ",\n" });
        buf.push('(');
        for (i, (t, ty)) in cells(&row)?.into_iter().zip(&src.types).enumerate() {
            if i > 0 {
                buf.push_str(", ");
            }
            literal(&mut buf, ty, t);
        }
        buf.push(')');
        in_statement += 1;
        size += buf.len();
        if in_statement == INSERT_ROWS || size >= INSERT_BYTES {
            buf.push_str(";\n");
            (in_statement, size) = (0, 0);
        }
        put(&mut w, &buf).await?;
        rows += 1;
    }
    if in_statement > 0 {
        put(&mut w, ";\n").await?;
    }
    w.flush().await.map_err(write_error)?;
    Ok(rows)
}

/// The rows of `schema.table` as INSERT statements. Generated columns are left out (the server
/// computes them and refuses a value).
async fn write_sql(c: &Client, schema: &str, table: &str, path: &Path) -> Result<u64> {
    let columns: Vec<Column> = columns(c, schema, table)
        .await?
        .into_iter()
        .filter(|c| !c.generated)
        .collect();
    if columns.is_empty() {
        return Err(AppError::Invalid(format!(
            "{table} has no columns to export"
        )));
    }
    let target = qualified(schema, table);
    let list: Vec<String> = columns.iter().map(|c| quote_ident(&c.name)).collect();
    let list = list.join(", ");
    let overriding = if columns.iter().any(|c| c.always) {
        " OVERRIDING SYSTEM VALUE"
    } else {
        ""
    };
    let head = format!("INSERT INTO {target} ({list}){overriding} VALUES\n");
    let mut src = Source::open(c, &format!("SELECT {list} FROM {target}")).await?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    let outcome = insert_statements(&mut src, &head, w).await;
    settle_part(&tmp, path, outcome).await
}

/// Writes every row of `schema.table` to `path`, on a connection of its own. The rows go to a
/// part file beside it, renamed over `path` only when complete, so a failure (or cancelling
/// `job`) leaves any earlier file untouched.
pub async fn export_table(
    db: &Db,
    database: &str,
    schema: &str,
    table: &str,
    format: ExportFormat,
    path: &Path,
    job: &Job,
) -> Result<ExportReport> {
    let started = Instant::now();
    let rows = on_export_connection(db, Some(database), None, job, async |c| {
        let format = match format {
            ExportFormat::Csv => ResultFormat::Csv,
            ExportFormat::Json => ResultFormat::Json,
            ExportFormat::Sql => return Ok((write_sql(c, schema, table, path).await?, true)),
        };
        let sql = format!("SELECT * FROM {}", qualified(schema, table));
        let report = rows_to_file(c, &sql, format, path, u64::MAX, started).await?;
        Ok((report.rows, true))
    })
    .await?;
    Ok(ExportReport {
        path: path.display().to_string(),
        rows,
        bytes: tokio::fs::metadata(path).await.map_or(0, |m| m.len()),
        elapsed_ms: elapsed_ms(started),
    })
}

// --- CSV import ---

/// Columns of the table an INSERT can set (not generated ones), in table order.
async fn writable_columns(c: &Client, schema: &str, table: &str) -> Result<Vec<Column>> {
    let mut columns = columns(c, schema, table).await?;
    columns.retain(|c| !c.generated);
    Ok(columns)
}

/// Reads the head of a picked file for the mapping prompt and remembers the file.
pub async fn import_pick(
    db: &Db,
    database: &str,
    schema: &str,
    table: &str,
    path: PathBuf,
) -> Result<ImportPick> {
    let columns = db
        .with(Some(database), async |c| {
            writable_columns(c, schema, table).await
        })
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
                column_type: c.shown,
            })
            .collect(),
    })
}

/// The INSERT of an import: the mapped columns, each value a text parameter cast to its
/// column's type by the server.
struct Plan {
    head: String,
    /// The type of each mapped column's cells, in mapping order.
    casts: Vec<String>,
}

impl Plan {
    /// `mapping` checked against the table's columns.
    fn new(
        schema: &str,
        table: &str,
        columns: &[Column],
        mapping: &[Option<String>],
    ) -> Result<Self> {
        let mut names: Vec<&str> = Vec::new();
        let mut casts = Vec::new();
        let mut always = false;
        for target in mapping.iter().flatten() {
            let Some(column) = columns.iter().find(|c| c.name == *target) else {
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
            casts.push(column.cast.clone());
            always |= column.always;
        }
        if names.is_empty() {
            return Err(AppError::Invalid("Map at least one column".into()));
        }
        let list: Vec<String> = names.into_iter().map(quote_ident).collect();
        let overriding = if always {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        Ok(Self {
            head: format!(
                "INSERT INTO {} ({}){overriding} VALUES ",
                qualified(schema, table),
                list.join(", ")
            ),
            casts,
        })
    }

    /// The statement for `rows` rows: `($1::text::integer, $2::text::numeric), …`.
    fn sql(&self, rows: usize) -> String {
        let width = self.casts.len();
        let mut sql = self.head.clone();
        for row in 0..rows {
            sql.push_str(if row == 0 { "(" } else { ", (" });
            for (i, cast) in self.casts.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                let _ = write!(sql, "${}::text::{cast}", row * width + i + 1);
            }
            sql.push(')');
        }
        sql
    }
}

/// The values of the mapped columns of a record, in mapping order.
fn values(record: Record, mapping: &[Option<String>], empty_as_null: bool) -> Vec<Option<String>> {
    record
        .into_iter()
        .zip(mapping)
        .filter(|(_, target)| target.is_some())
        .map(|(field, _)| match field {
            // An empty field is NULL only when asked; a quoted empty one is always a value.
            None if !empty_as_null => Some(String::new()),
            field => field,
        })
        .collect()
}

type Batch = [(u64, Vec<Option<String>>)];

fn params<'a>(
    rows: impl IntoIterator<Item = &'a Vec<Option<String>>>,
) -> Vec<&'a (dyn ToSql + Sync)> {
    rows.into_iter()
        .flatten()
        .map(|v| v as &(dyn ToSql + Sync))
        .collect()
}

/// Inserts one batch inside a savepoint. When the server refuses it, the savepoint is rolled
/// back and the rows go one by one to find the line it refuses (a failed statement aborts the
/// transaction, which only the savepoint can undo).
async fn insert_batch(c: &Client, plan: &Plan, batch: &Batch, job: &Job) -> Result<()> {
    let statement = c.prepare(&plan.sql(batch.len())).await.map_err(pg_error)?;
    let bound = params(batch.iter().map(|(_, row)| row));
    // Sent together, so a batch costs one round trip more than its INSERT.
    let (begun, inserted, released) = join3(
        c.batch_execute("SAVEPOINT batch"),
        c.execute(&statement, &bound),
        c.batch_execute("RELEASE batch"),
    )
    .await;
    let Err(first) = inserted else {
        begun.map_err(pg_error)?;
        return released.map_err(pg_error);
    };
    // `Stop` cancelled it: no line is at fault. Nor is one when the connection was lost.
    job.check()?;
    if first.as_db_error().is_none() {
        return Err(pg_error(first));
    }
    c.batch_execute("ROLLBACK TO batch")
        .await
        .map_err(pg_error)?;
    let one = c.prepare(&plan.sql(1)).await.map_err(pg_error)?;
    for (line, row) in batch {
        c.execute(&one, &params([row]))
            .await
            .map_err(|e| AppError::Query(format!("Line {line}: {}", error_text(&e, None))))?;
    }
    Err(pg_error(first))
}

async fn copy_rows(
    c: &Client,
    file: &mut CsvFile,
    plan: &Plan,
    options: &ImportOptions,
    job: &Job,
) -> Result<u64> {
    let per_batch = INSERT_ROWS.min(MAX_PARAMS / plan.casts.len());
    let mut batch: Vec<(u64, Vec<Option<String>>)> = Vec::new();
    let mut bytes = 0;
    let mut rows = 0;
    let mut skip_header = options.has_header;
    while let Some((line, record)) = file.next_record().await? {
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
        let row = values(record, &options.mapping, options.empty_as_null);
        bytes += row.iter().flatten().map(String::len).sum::<usize>();
        batch.push((line, row));
        rows += 1;
        if batch.len() >= per_batch || bytes >= INSERT_BYTES {
            job.check()?;
            insert_batch(c, plan, &batch, job).await?;
            batch.clear();
            bytes = 0;
        }
    }
    if !batch.is_empty() {
        job.check()?;
        insert_batch(c, plan, &batch, job).await?;
    }
    Ok(rows)
}

/// Inserts the rows of a picked file into `schema.table` in one transaction, rolled back on the
/// first error or when `job` is cancelled. The token comes from `import_pick`.
pub async fn import_csv(
    db: &Db,
    database: &str,
    schema: &str,
    table: &str,
    token: &str,
    options: &ImportOptions,
    job: &Job,
) -> Result<ImportReport> {
    refuse_system(schema)?;
    let started = Instant::now();
    let delimiter = csv::parse_delimiter(&options.delimiter)?;
    let c = db.get(Some(database)).await?;
    job.on_postgres(&c);
    let loaded = async {
        let columns = writable_columns(&c, schema, table).await?;
        let plan = Plan::new(schema, table, &columns, &options.mapping)?;
        let path = PICKS.take(token)?;
        let mut file = CsvFile::open(&path, delimiter, columns.len() == 1).await?;
        c.batch_execute("BEGIN").await.map_err(pg_error)?;
        let rows = copy_rows(&c, &mut file, &plan, options, job).await?;
        c.batch_execute("COMMIT").await.map_err(pg_error)?;
        Ok(rows)
    }
    .await;
    // Giving the connection back rolls back what an error left open. After `Stop` it closes
    // instead: a cancel request already on its way would hit the next borrower's statement.
    if job.cancelled() {
        drop(c);
    } else {
        c.release();
    }
    Ok(ImportReport {
        rows: job.finish(loaded, "Nothing was imported.")?,
        elapsed_ms: elapsed_ms(started),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, cast: &str, always: bool) -> Column {
        Column {
            name: name.into(),
            shown: cast.into(),
            cast: cast.into(),
            generated: false,
            always,
        }
    }

    fn lit(ty: &Type, text: Option<&str>) -> String {
        let mut out = String::new();
        literal(&mut out, ty, text);
        out
    }

    #[test]
    fn only_reading_statements_may_run_again() {
        for ok in [
            "SELECT 1",
            "  select * from t where a = ';'; ",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "VALUES (1), (2)",
            "TABLE t",
            "SHOW search_path",
        ] {
            assert!(ensure_read_only(ok).is_ok(), "{ok}");
        }
        for bad in [
            "INSERT INTO t VALUES (1)",
            "SELECT 1; DELETE FROM t",
            "UPDATE t SET a = 1",
            "WITH c AS (DELETE FROM t RETURNING *) SELECT * FROM c",
            "CALL report()",
        ] {
            assert!(ensure_read_only(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn literals_keep_numbers_bare_and_quote_the_rest() {
        assert_eq!(lit(&Type::INT4, Some("-7")), "-7");
        assert_eq!(lit(&Type::NUMERIC, Some("12.50")), "12.50");
        assert_eq!(lit(&Type::FLOAT8, Some("1e+20")), "1e+20");
        assert_eq!(lit(&Type::BOOL, Some("t")), "true");
        assert_eq!(lit(&Type::BOOL, Some("f")), "false");
        assert_eq!(lit(&Type::INT4, None), "NULL");
        // Not literals, or not exact as one.
        assert_eq!(lit(&Type::FLOAT8, Some("NaN")), "'NaN'");
        assert_eq!(lit(&Type::FLOAT8, Some("-Infinity")), "'-Infinity'");
        // Text types, and everything else, keep the server's text; a backslash is plain.
        assert_eq!(lit(&Type::TEXT, Some("it's")), "'it''s'");
        assert_eq!(lit(&Type::TEXT, Some(r"a\b")), r"'a\b'");
        assert_eq!(lit(&Type::BYTEA, Some(r"\xdeadbeef")), r"'\xdeadbeef'");
        assert_eq!(lit(&Type::JSONB, Some(r#"{"a": "'"}"#)), r#"'{"a": "''"}'"#);
        assert_eq!(lit(&Type::TEXT, Some("1")), "'1'");
    }

    #[test]
    fn csv_and_excel_cells() {
        assert_eq!(csv_field(&Type::BOOL, Some("t")), Some("true"));
        assert_eq!(csv_field(&Type::BOOL, Some("f")), Some("false"));
        assert_eq!(csv_field(&Type::BYTEA, Some(r"\x00ff")), Some(r"\x00ff"));
        assert_eq!(csv_field(&Type::TEXT, None), None);
        assert!(matches!(xlsx_cell(&Type::INT4, Some("42")), Cell::Num(n) if n == 42.0));
        assert!(matches!(xlsx_cell(&Type::NUMERIC, Some("1.5")), Cell::Num(n) if n == 1.5));
        // More digits than a double keeps, and non-numbers, stay text.
        assert!(matches!(
            xlsx_cell(&Type::NUMERIC, Some("12345678901234567890")),
            Cell::Text(_)
        ));
        assert!(matches!(
            xlsx_cell(&Type::FLOAT8, Some("NaN")),
            Cell::Text(_)
        ));
        assert!(matches!(
            xlsx_cell(&Type::BOOL, Some("t")),
            Cell::Bool(true)
        ));
        assert!(matches!(xlsx_cell(&Type::TEXT, None), Cell::Blank));
    }

    #[test]
    fn the_import_plan_checks_the_mapping_and_numbers_the_parameters() {
        let columns = [
            column("id", "integer", true),
            column("Name", "text", false),
            column("price", "numeric", false),
        ];
        let plan = Plan::new(
            "shop",
            "t",
            &columns,
            &[Some("price".into()), None, Some("id".into())],
        )
        .unwrap();
        // The table's spelling is what is quoted, skipped fields are not listed, and an
        // always-identity column is overridden.
        assert_eq!(
            plan.sql(2),
            "INSERT INTO \"shop\".\"t\" (\"price\", \"id\") OVERRIDING SYSTEM VALUE VALUES \
             ($1::text::numeric, $2::text::integer), ($3::text::numeric, $4::text::integer)"
        );
        for mapping in [
            vec![Some("missing".to_string())],
            // PostgreSQL names are case-sensitive.
            vec![Some("name".into())],
            vec![Some("id".into()), Some("id".into())],
            vec![None, None],
        ] {
            assert!(
                matches!(
                    Plan::new("shop", "t", &columns, &mapping),
                    Err(AppError::Invalid(_))
                ),
                "{mapping:?}"
            );
        }
    }

    #[test]
    fn values_follow_the_mapping_and_the_null_option() {
        let record: Record = vec![
            Some("1".into()),
            Some("skipped".into()),
            None,
            Some(String::new()),
        ];
        let mapping = [Some("a".into()), None, Some("b".into()), Some("c".into())];
        assert_eq!(
            values(record.clone(), &mapping, true),
            [Some("1".to_string()), None, Some(String::new())]
        );
        assert_eq!(
            values(record, &mapping, false),
            [
                Some("1".to_string()),
                Some(String::new()),
                Some(String::new())
            ]
        );
    }
}
