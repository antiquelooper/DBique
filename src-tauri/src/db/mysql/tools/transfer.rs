//! Table export (CSV, JSON, SQL) and CSV import. Rows are streamed
//! between the server and the file, never held as a whole.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use mysql_async::prelude::*;
use mysql_async::{Column, Conn, Pool, Value as MyValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};

use super::csv::{self, Record, RecordParser};
use super::sql::{quote_str, table_ref};
use crate::db::mysql::dump::{
    UTC_FOOTER, UTC_HEADER, UTC_SESSION, dump_rows, file_safe, millis, put, use_db, write_error,
};
use crate::db::mysql::{ColumnKind, cell, column_kind, exec_rows, get_conn, quote_ident};
use crate::db::result_export::{part_path, settle_part};
use crate::error::{AppError, Result};

const WRITE_BUFFER: usize = 256 << 10;
/// An import INSERT carries at most this many rows…
const BATCH_ROWS: usize = 500;
/// …or about this many bytes, whichever comes first.
const BATCH_BYTES: usize = 1 << 20;
/// Longest physical line read at once; a file without line breaks cannot fill the memory.
const MAX_LINE: u64 = 16 << 20;
/// Largest record (a quoted field may span lines); a never-closed quote ends up here.
const MAX_RECORD: usize = 16 << 20;
/// Data rows the mapping prompt shows next to the header.
const SAMPLE_ROWS: usize = 3;
/// Picked files remembered at once.
const MAX_PICKS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Sql => "sql",
        }
    }

    /// Name and extensions for the save dialog's filter.
    pub fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Csv => ("CSV", &["csv"]),
            Self::Json => ("JSON", &["json"]),
            Self::Sql => ("SQL", &["sql"]),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub path: String,
    pub rows: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

/// `<table>.<ext>` for the save dialog.
pub fn export_file_name(table: &str, format: ExportFormat) -> String {
    format!("{}.{}", file_safe(table), format.extension())
}

/// Writes every row of `db.table` to `path`. The rows go to a part file beside it, renamed over
/// `path` only when complete, so a failure leaves any earlier file untouched.
pub async fn export_table(
    pool: &Pool,
    db: &str,
    table: &str,
    format: ExportFormat,
    path: &Path,
) -> Result<ExportReport> {
    let started = Instant::now();
    let mut c = get_conn(pool).await?;
    use_db(&mut c, db).await?;
    // Before the file exists: a wrong table must not truncate a file the user chose to replace.
    c.query_drop(format!("SELECT 1 FROM {} LIMIT 0", table_ref(None, table)))
        .await
        .map_err(AppError::query)?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    let outcome = write_export(&mut c, db, table, format, w).await;
    let rows = settle_part(&tmp, path, outcome).await?;
    Ok(ExportReport {
        path: path.display().to_string(),
        rows,
        bytes: tokio::fs::metadata(path).await.map_or(0, |m| m.len()),
        elapsed_ms: millis(started),
    })
}

/// Takes the writer by value so the file is closed (and renamable) when this returns. SQL is read
/// and loaded back in UTC, as a dump is; CSV and JSON keep the server's zone, the one the grid
/// shows and a CSV import reads them back in.
async fn write_export(
    c: &mut Conn,
    db: &str,
    table: &str,
    format: ExportFormat,
    mut w: BufWriter<File>,
) -> Result<u64> {
    let rows = match format {
        ExportFormat::Sql => {
            c.query_drop(UTC_SESSION).await.map_err(AppError::query)?;
            put(&mut w, format!("SET NAMES utf8mb4;\n{UTC_HEADER}\n")).await?;
            let rows = dump_rows(c, db, table, &mut w).await?;
            put(&mut w, UTC_FOOTER).await?;
            rows
        }
        ExportFormat::Csv | ExportFormat::Json => stream_rows(c, db, table, format, &mut w).await?,
    };
    w.flush().await.map_err(write_error)?;
    Ok(rows)
}

/// A cell as CSV text: NULL is `None`, binary is `0x…` hex, anything else the server's own text
/// (so a DATETIME keeps its space, which loads back as it is).
pub(super) fn csv_field<'a>(col: &Column, value: Option<&'a MyValue>) -> Option<Cow<'a, str>> {
    match value {
        None | Some(MyValue::NULL) => None,
        Some(MyValue::Bytes(bytes))
            if column_kind(col.column_type(), col.character_set()) != ColumnKind::Binary =>
        {
            Some(String::from_utf8_lossy(bytes))
        }
        Some(_) => Some(Cow::Owned(match cell(col, value) {
            Json::String(s) => s,
            other => other.to_string(),
        })),
    }
}

async fn stream_rows(
    c: &mut Conn,
    db: &str,
    table: &str,
    format: ExportFormat,
    w: &mut BufWriter<File>,
) -> Result<u64> {
    let mut result = c
        .query_iter(format!("SELECT * FROM {}", table_ref(Some(db), table)))
        .await
        .map_err(AppError::query)?;
    let cols = result.columns().unwrap_or_default();
    let names: Vec<String> = cols.iter().map(|c| c.name_str().into_owned()).collect();
    let mut buf = Vec::new();
    match format {
        ExportFormat::Csv => {
            csv::write_record(&mut buf, names.iter().map(|n| Some(n.as_str())), ',')
        }
        _ => buf.push(b'['),
    }
    put(w, &buf).await?;
    let mut rows = 0;
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        buf.clear();
        if format == ExportFormat::Csv {
            let fields: Vec<Option<Cow<str>>> = cols
                .iter()
                .enumerate()
                .map(|(i, col)| csv_field(col, row.as_ref(i)))
                .collect();
            csv::write_record(&mut buf, fields.iter().map(|f| f.as_deref()), ',');
        } else {
            buf.extend_from_slice(if rows == 0 { b"\n  " } else { b",\n  " });
            let object: Map<String, Json> = cols
                .iter()
                .enumerate()
                .map(|(i, col)| (names[i].clone(), cell(col, row.as_ref(i))))
                .collect();
            serde_json::to_writer(&mut buf, &object).map_err(AppError::internal)?;
        }
        put(w, &buf).await?;
        rows += 1;
    }
    if format == ExportFormat::Json {
        put(w, if rows == 0 { "]\n" } else { "\n]\n" }).await?;
    }
    Ok(rows)
}

/// Files the user picked, by one-time token. The frontend only ever holds the token, so it
/// cannot make the backend read a path of its choosing.
static PICKS: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

fn remember(path: PathBuf) -> Result<String> {
    let token = uuid::Uuid::new_v4().to_string();
    let mut picks = PICKS
        .lock()
        .map_err(|_| AppError::Internal("The import state is unavailable".into()))?;
    picks.push((token.clone(), path));
    if picks.len() > MAX_PICKS {
        picks.remove(0);
    }
    Ok(token)
}

fn take(token: &str) -> Result<PathBuf> {
    let mut picks = PICKS
        .lock()
        .map_err(|_| AppError::Internal("The import state is unavailable".into()))?;
    let at = picks.iter().position(|(t, _)| t == token).ok_or_else(|| {
        AppError::NotFound("The file is no longer selected; pick it again".into())
    })?;
    Ok(picks.remove(at).1)
}

/// A CSV file read record by record.
struct CsvFile {
    reader: BufReader<File>,
    parser: RecordParser,
    /// Physical lines read so far.
    line: u64,
    buf: Vec<u8>,
}

fn read_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot read the file: {e}"))
}

impl CsvFile {
    async fn open(path: &Path, delimiter: char) -> Result<Self> {
        let file = File::open(path)
            .await
            .map_err(|e| AppError::Internal(format!("Cannot open {}: {e}", path.display())))?;
        Ok(Self {
            reader: BufReader::new(file),
            parser: RecordParser::new(delimiter),
            line: 0,
            buf: Vec::new(),
        })
    }

    /// The next record and the number of the line it starts on (1-based).
    async fn next_record(&mut self) -> Result<Option<(u64, Record)>> {
        let mut start = self.line + 1;
        loop {
            self.buf.clear();
            let n = (&mut self.reader)
                .take(MAX_LINE)
                .read_until(b'\n', &mut self.buf)
                .await
                .map_err(read_error)?;
            if n == 0 {
                return if self.parser.in_record() {
                    Err(AppError::Invalid(format!(
                        "Line {start}: a quoted field is never closed"
                    )))
                } else {
                    Ok(None)
                };
            }
            self.line += 1;
            if n as u64 == MAX_LINE && !self.buf.ends_with(b"\n") {
                return Err(AppError::Invalid(format!(
                    "Line {}: the line is too long",
                    self.line
                )));
            }
            let text = std::str::from_utf8(&self.buf)
                .map_err(|_| AppError::Invalid(format!("Line {}: not valid UTF-8", self.line)))?;
            let text = if self.line == 1 {
                text.strip_prefix('\u{feff}').unwrap_or(text)
            } else {
                text
            };
            if !self.parser.in_record() {
                start = self.line;
            }
            if let Some(record) = self.parser.push_line(text) {
                return Ok(Some((start, record)));
            }
            if self.parser.pending_len() > MAX_RECORD {
                return Err(AppError::Invalid(format!(
                    "Line {start}: a quoted field is never closed (the record is over {} MB)",
                    MAX_RECORD >> 20
                )));
            }
        }
    }
}

/// The delimiter of a file, from its first line.
async fn detect_delimiter(path: &Path) -> Result<char> {
    let file = File::open(path)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot open {}: {e}", path.display())))?;
    let mut first = Vec::new();
    BufReader::new(file)
        .take(MAX_LINE)
        .read_until(b'\n', &mut first)
        .await
        .map_err(read_error)?;
    let text = String::from_utf8_lossy(&first);
    Ok(csv::detect_delimiter(text.trim_start_matches('\u{feff}')))
}

/// What the mapping prompt needs to know about a picked file.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPick {
    /// Pass to `import_csv`; the file itself stays on the backend.
    pub token: String,
    pub file_name: String,
    pub delimiter: String,
    /// The first record (a header, if the file has one).
    pub header: Record,
    /// The records after it, up to `SAMPLE_ROWS`.
    pub sample: Vec<Record>,
    /// The table's writable columns.
    pub columns: Vec<ImportColumn>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportColumn {
    pub name: String,
    pub column_type: String,
}

/// Columns of the table an INSERT can set (not generated ones), in table order.
async fn writable_columns(c: &mut Conn, db: &str, table: &str) -> Result<Vec<ImportColumn>> {
    let columns: Vec<(String, String)> = exec_rows(
        c,
        "SELECT COLUMN_NAME, COLUMN_TYPE FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND COALESCE(GENERATION_EXPRESSION, '') = '' \
         ORDER BY ORDINAL_POSITION",
        (db, table),
    )
    .await?;
    if columns.is_empty() {
        return Err(AppError::NotFound(format!("Table {db}.{table} not found")));
    }
    Ok(columns
        .into_iter()
        .map(|(name, column_type)| ImportColumn { name, column_type })
        .collect())
}

/// Reads the head of a picked file for the mapping prompt and remembers the file.
pub async fn import_pick(pool: &Pool, db: &str, table: &str, path: PathBuf) -> Result<ImportPick> {
    let mut c = get_conn(pool).await?;
    let columns = writable_columns(&mut c, db, table).await?;
    let delimiter = detect_delimiter(&path).await?;
    let mut file = CsvFile::open(&path, delimiter).await?;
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
        token: remember(path)?,
        delimiter: delimiter.to_string(),
        header,
        sample: records,
        columns,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    pub delimiter: String,
    /// The first record is column names, not data.
    pub has_header: bool,
    /// Per CSV field the table column it goes to; `None` skips the field.
    pub mapping: Vec<Option<String>>,
    /// Unquoted empty fields become NULL instead of an empty string.
    pub empty_as_null: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub rows: u64,
    pub elapsed_ms: u64,
}

/// The delimiter option: exactly one character.
fn parse_delimiter(text: &str) -> Result<char> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c != '"' && c != '\n' && c != '\r' => Ok(c),
        _ => Err(AppError::Invalid(
            "The delimiter must be one character".into(),
        )),
    }
}

/// `INSERT INTO db.table (cols) VALUES `, with the mapped columns checked against the table.
fn insert_head(
    db: &str,
    table: &str,
    columns: &[ImportColumn],
    mapping: &[Option<String>],
) -> Result<String> {
    let mut names = Vec::new();
    for target in mapping.iter().flatten() {
        let Some(column) = columns.iter().find(|c| c.name.eq_ignore_ascii_case(target)) else {
            return Err(AppError::Invalid(format!(
                "{table} has no writable column {target}"
            )));
        };
        if names.contains(&column.name) {
            return Err(AppError::Invalid(format!(
                "Column {target} is mapped twice"
            )));
        }
        names.push(column.name.clone());
    }
    if names.is_empty() {
        return Err(AppError::Invalid("Map at least one column".into()));
    }
    let list: Vec<String> = names.iter().map(|n| quote_ident(n)).collect();
    Ok(format!(
        "INSERT INTO {} ({}) VALUES ",
        table_ref(Some(db), table),
        list.join(", ")
    ))
}

/// One `(…)` tuple of a record, or the reason the record does not fit.
fn tuple(record: &Record, mapping: &[Option<String>], empty_as_null: bool) -> String {
    let cells: Vec<String> = record
        .iter()
        .zip(mapping)
        .filter(|(_, target)| target.is_some())
        .map(|(field, _)| match field {
            Some(text) => quote_str(text),
            None if empty_as_null => "NULL".into(),
            None => "''".into(),
        })
        .collect();
    format!("({})", cells.join(", "))
}

/// Inserts one batch. When the batch fails, its rows are retried one by one to find the line
/// the server refuses (a failed INSERT statement leaves nothing behind).
async fn insert_batch(c: &mut Conn, head: &str, batch: &[(u64, String)]) -> Result<()> {
    let tuples: Vec<&str> = batch.iter().map(|(_, t)| t.as_str()).collect();
    let Err(first) = c.query_drop(format!("{head}{}", tuples.join(", "))).await else {
        return Ok(());
    };
    // Deadlock and lock wait timeout roll back the whole transaction: a row-by-row retry would
    // commit rows on their own and hide the batches already lost.
    let rolled_back = matches!(
        first,
        mysql_async::Error::Server(mysql_async::ServerError {
            code: 1205 | 1213,
            ..
        })
    );
    if rolled_back || !matches!(first, mysql_async::Error::Server(_)) {
        return Err(AppError::query(first));
    }
    for (line, tuple) in batch {
        c.query_drop(format!("{head}{tuple}"))
            .await
            .map_err(|e| AppError::Query(format!("Line {line}: {e}")))?;
    }
    Ok(())
}

/// Inserts the rows of a picked file into `db.table` in one transaction, rolled back on the
/// first error. The token comes from `import_pick`.
pub async fn import_csv(
    pool: &Pool,
    db: &str,
    table: &str,
    token: &str,
    options: &ImportOptions,
) -> Result<ImportReport> {
    let started = Instant::now();
    let delimiter = parse_delimiter(&options.delimiter)?;
    let mut c = get_conn(pool).await?;
    let columns = writable_columns(&mut c, db, table).await?;
    let head = insert_head(db, table, &columns, &options.mapping)?;
    let path = take(token)?;
    let mut file = CsvFile::open(&path, delimiter).await?;
    c.query_drop("START TRANSACTION")
        .await
        .map_err(AppError::query)?;
    match copy_rows(&mut c, &mut file, &head, options).await {
        Ok(rows) => {
            c.query_drop("COMMIT").await.map_err(AppError::query)?;
            Ok(ImportReport {
                rows,
                elapsed_ms: millis(started),
            })
        }
        Err(e) => {
            let _ = c.query_drop("ROLLBACK").await;
            Err(e)
        }
    }
}

async fn copy_rows(
    c: &mut Conn,
    file: &mut CsvFile,
    head: &str,
    options: &ImportOptions,
) -> Result<u64> {
    let mut batch: Vec<(u64, String)> = Vec::new();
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
        let tuple = tuple(&record, &options.mapping, options.empty_as_null);
        bytes += tuple.len();
        batch.push((line, tuple));
        rows += 1;
        if batch.len() >= BATCH_ROWS || bytes >= BATCH_BYTES {
            insert_batch(c, head, &batch).await?;
            batch.clear();
            bytes = 0;
        }
    }
    if !batch.is_empty() {
        insert_batch(c, head, &batch).await?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> ImportColumn {
        ImportColumn {
            name: name.into(),
            column_type: "int".into(),
        }
    }

    #[test]
    fn export_file_names_are_safe() {
        assert_eq!(export_file_name("orders", ExportFormat::Csv), "orders.csv");
        assert_eq!(export_file_name("a/b:c", ExportFormat::Sql), "a_b_c.sql");
    }

    #[test]
    fn delimiter_is_one_plain_character() {
        assert_eq!(parse_delimiter(",").unwrap(), ',');
        assert_eq!(parse_delimiter("\t").unwrap(), '\t');
        for bad in ["", ",,", "\"", "\n"] {
            assert!(parse_delimiter(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn insert_head_checks_the_mapping() {
        let columns = [column("id"), column("Name")];
        let head = insert_head(
            "shop",
            "t",
            &columns,
            &[Some("NAME".into()), None, Some("id".into())],
        )
        .unwrap();
        // Table spelling wins over what the prompt sent, and skipped fields are not listed.
        assert_eq!(head, "INSERT INTO `shop`.`t` (`Name`, `id`) VALUES ");
        for mapping in [
            vec![Some("missing".to_string())],
            vec![Some("id".into()), Some("ID".into())],
            vec![None, None],
        ] {
            assert!(
                matches!(
                    insert_head("shop", "t", &columns, &mapping),
                    Err(AppError::Invalid(_))
                ),
                "{mapping:?}"
            );
        }
    }

    #[test]
    fn tuples_follow_the_mapping_and_the_null_option() {
        let record: Record = vec![
            Some("1".into()),
            Some("skipped".into()),
            None,
            Some("it's".into()),
        ];
        let mapping = [Some("a".into()), None, Some("b".into()), Some("c".into())];
        assert_eq!(tuple(&record, &mapping, true), r"('1', NULL, 'it\'s')");
        assert_eq!(tuple(&record, &mapping, false), r"('1', '', 'it\'s')");
        // Quoted-empty is a value, not NULL.
        let record: Record = vec![Some(String::new())];
        assert_eq!(tuple(&record, &[Some("a".into())], true), "('')");
    }
}
