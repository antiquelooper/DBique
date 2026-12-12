//! Collections as files: export to JSON, JSON lines or CSV, import from the same.
//!
//! Documents stream through a cursor (export) or a reader thread that hands batches to the
//! inserter over a small channel (import), so memory stays bounded by a batch whatever the size.
//! JSON is relaxed Extended JSON, so ObjectIds and dates survive the trip.

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use mongodb::bson::oid::ObjectId;
use mongodb::bson::{Bson, Document, doc};
use mongodb::error::ErrorKind;
use mongodb::{Client, Collection, Cursor};
use serde::de::{Deserializer as _, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio::io::{AsyncWriteExt, BufWriter};

use super::validate_collection_name;
use crate::db::elapsed_ms;
use crate::db::mongo::exec::Job;
use crate::db::result_export::part_path;
use crate::error::{AppError, Result};

/// Documents per `insertMany`.
const IMPORT_BATCH: usize = 500;
/// Bytes of file text per `insertMany`: a batch of large documents is cut here, not at
/// `IMPORT_BATCH` documents, so memory stays bounded whatever their size.
const IMPORT_BATCH_BYTES: u64 = 16 << 20;
/// Bytes of the file one JSON document may take. The parser holds a whole value in memory, so a
/// file that is one huge value would otherwise take it all. Twice BSON's 16 MiB limit, since
/// Extended JSON runs larger than the BSON it stands for (base64 binary by a third).
const MAX_DOCUMENT: u64 = 32 << 20;
/// Distinct top-level fields a CSV export keeps as columns.
pub(super) const CSV_COLUMN_LIMIT: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// One JSON array.
    Json,
    /// One document per line.
    Jsonl,
    Csv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    /// A JSON array of documents, or documents one after another (JSON lines).
    Json,
    Csv,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferReport {
    pub path: String,
    pub collections: u64,
    pub documents: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub path: String,
    pub inserted: u64,
    /// Documents the server refused (duplicate `_id`, validation); the rest were kept.
    pub skipped: u64,
    /// The first refusal's message.
    pub first_error: Option<String>,
    pub elapsed_ms: u64,
}

fn write_error(e: io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the export file: {e}"))
}

// ---- Export ----

/// Output written beside the target and renamed over it when complete, so a failed export
/// leaves an existing file as it was.
struct Output {
    writer: BufWriter<tokio::fs::File>,
    tmp: PathBuf,
    path: PathBuf,
    bytes: u64,
}

impl Output {
    async fn create(path: &Path) -> Result<Self> {
        let tmp = part_path(path);
        let file = tokio::fs::File::create(&tmp)
            .await
            .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
        Ok(Self {
            writer: BufWriter::new(file),
            tmp,
            path: path.to_path_buf(),
            bytes: 0,
        })
    }

    async fn write(&mut self, data: &[u8]) -> Result<()> {
        self.writer.write_all(data).await.map_err(write_error)?;
        self.bytes += data.len() as u64;
        Ok(())
    }

    async fn finish(self) -> Result<u64> {
        let Self {
            mut writer,
            tmp,
            path,
            bytes,
        } = self;
        let done = async {
            writer.flush().await?;
            writer.shutdown().await?;
            drop(writer);
            tokio::fs::rename(&tmp, &path).await
        }
        .await;
        match done {
            Ok(()) => Ok(bytes),
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                Err(write_error(e))
            }
        }
    }

    async fn discard(self) {
        drop(self.writer);
        let _ = tokio::fs::remove_file(&self.tmp).await;
    }
}

/// Relaxed Extended JSON of one document on one line.
pub(super) fn extjson(doc: Document) -> Result<Vec<u8>> {
    serde_json::to_vec(&Bson::Document(doc).into_relaxed_extjson()).map_err(AppError::internal)
}

/// A cursor over the whole collection. Its `find` carries the job's request id, so `cancel` can
/// kill it while the server is still working on the first batch.
async fn open_cursor(collection: &Collection<Document>, job: &Job) -> Result<Cursor<Document>> {
    let find = collection.find(doc! {}).batch_size(1000);
    match job.tag() {
        Some(tag) => find.comment(tag).await,
        None => find.await,
    }
    .map_err(AppError::mongo)
}

/// Writes every document of `collection` as a JSON array (`array`) or as lines.
async fn write_json(
    out: &mut Output,
    collection: &Collection<Document>,
    array: bool,
    job: &Job,
) -> Result<u64> {
    let mut cursor = open_cursor(collection, job).await?;
    let mut count = 0;
    if array {
        out.write(b"[").await?;
    }
    while cursor.advance().await.map_err(AppError::mongo)? {
        job.check()?;
        let line = extjson(cursor.deserialize_current().map_err(AppError::mongo)?)?;
        match (array, count) {
            (true, 0) => out.write(b"\n").await?,
            (true, _) => out.write(b",\n").await?,
            (false, _) => {}
        }
        out.write(&line).await?;
        if !array {
            out.write(b"\n").await?;
        }
        count += 1;
    }
    if array {
        out.write(b"\n]").await?;
    }
    Ok(count)
}

/// Two passes: the first collects the union of top-level fields for the header, the second
/// writes the rows. Fields that only appear in documents inserted in between are left out.
async fn write_csv(out: &mut Output, collection: &Collection<Document>, job: &Job) -> Result<u64> {
    let mut columns: Vec<String> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut cursor = open_cursor(collection, job).await?;
    while cursor.advance().await.map_err(AppError::mongo)? {
        job.check()?;
        for entry in cursor.current() {
            let (key, _) = entry.map_err(AppError::query)?;
            if !known.contains(key) {
                if columns.len() >= CSV_COLUMN_LIMIT {
                    return Err(AppError::Invalid(format!(
                        "The documents have more than {CSV_COLUMN_LIMIT} different top-level \
                         fields; export JSON instead"
                    )));
                }
                known.insert(key.to_string());
                columns.push(key.to_string());
            }
        }
    }
    out.write(csv_line(columns.iter().map(String::as_str)).as_bytes())
        .await?;
    let mut cursor = open_cursor(collection, job).await?;
    let mut count = 0;
    while cursor.advance().await.map_err(AppError::mongo)? {
        job.check()?;
        let doc: Document = cursor.deserialize_current().map_err(AppError::mongo)?;
        let cells: Vec<String> = columns
            .iter()
            .map(|c| doc.get(c).map(csv_cell).unwrap_or_default())
            .collect();
        out.write(csv_line(cells.iter().map(String::as_str)).as_bytes())
            .await?;
        count += 1;
    }
    Ok(count)
}

async fn finish_export(
    out: Output,
    written: Result<u64>,
    collections: u64,
    started: Instant,
) -> Result<TransferReport> {
    let path = out.path.display().to_string();
    match written {
        Ok(documents) => Ok(TransferReport {
            path,
            collections,
            documents,
            bytes: out.finish().await?,
            elapsed_ms: elapsed_ms(started),
        }),
        Err(e) => {
            out.discard().await;
            Err(e)
        }
    }
}

pub async fn export_collection(
    client: &Client,
    db: &str,
    collection: &str,
    format: ExportFormat,
    path: &Path,
    job: &Job,
) -> Result<TransferReport> {
    let started = Instant::now();
    let collection = client.database(db).collection::<Document>(collection);
    let mut out = Output::create(path).await?;
    let written = match format {
        ExportFormat::Json => {
            let written = write_json(&mut out, &collection, true, job).await;
            match written {
                Ok(n) => out.write(b"\n").await.map(|()| n),
                err => err,
            }
        }
        ExportFormat::Jsonl => write_json(&mut out, &collection, false, job).await,
        ExportFormat::Csv => write_csv(&mut out, &collection, job).await,
    };
    finish_export(out, job.finish(written), 1, started).await
}

/// One JSON object, `{"<collection>": [documents…], …}`, written collection by collection.
/// Views and `system.*` collections are skipped.
pub async fn export_database(
    client: &Client,
    db: &str,
    path: &Path,
    job: &Job,
) -> Result<TransferReport> {
    let started = Instant::now();
    let database = client.database(db);
    let mut names = Vec::new();
    let mut specs = database
        .list_collections()
        .filter(doc! { "type": "collection" })
        .await
        .map_err(AppError::mongo)?;
    while specs.advance().await.map_err(AppError::mongo)? {
        let name = specs.deserialize_current().map_err(AppError::mongo)?.name;
        if !name.starts_with("system.") {
            names.push(name);
        }
    }
    names.sort();

    let mut out = Output::create(path).await?;
    let written = async {
        let mut documents = 0;
        out.write(b"{").await?;
        for (i, name) in names.iter().enumerate() {
            let key = serde_json::to_string(name).map_err(AppError::internal)?;
            let separator: &[u8] = if i == 0 { b"\n" } else { b",\n" };
            out.write(separator).await?;
            out.write(key.as_bytes()).await?;
            out.write(b": ").await?;
            documents +=
                write_json(&mut out, &database.collection::<Document>(name), true, job).await?;
        }
        out.write(b"\n}\n").await?;
        Ok(documents)
    }
    .await;
    finish_export(out, job.finish(written), names.len() as u64, started).await
}

// ---- CSV ----

/// A cell as text. Scalars print plainly; nested values and the rarer BSON types become
/// relaxed Extended JSON so the importer can read them back.
pub(crate) fn csv_cell(value: &Bson) -> String {
    match value {
        Bson::Null | Bson::Undefined => String::new(),
        Bson::String(s) => s.clone(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        // Debug keeps the ".0" of whole numbers, so the importer reads a double again.
        Bson::Double(d) => format!("{d:?}"),
        Bson::Decimal128(d) => d.to_string(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::DateTime(d) => d
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| d.timestamp_millis().to_string()),
        other => other.clone().into_relaxed_extjson().to_string(),
    }
}

/// One CSV record, quoted where a cell needs it, ending in a newline.
pub(crate) fn csv_line<'a>(cells: impl IntoIterator<Item = &'a str>) -> String {
    let mut line = String::new();
    for (i, cell) in cells.into_iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        if cell.contains([',', '"', '\n', '\r']) || cell.starts_with(' ') || cell.ends_with(' ') {
            line.push('"');
            line.push_str(&cell.replace('"', "\"\""));
            line.push('"');
        } else {
            line.push_str(cell);
        }
    }
    line.push('\n');
    line
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Reads one CSV record (RFC 4180: quoted cells may hold commas, quotes and line breaks).
/// `None` at the end of the input; a blank line comes back as a single empty cell.
pub(crate) fn read_record(
    reader: &mut impl BufRead,
    max_record: u64,
) -> io::Result<Option<Vec<String>>> {
    #[derive(PartialEq)]
    enum State {
        Plain,
        Quoted,
        /// Just saw a quote inside a quoted cell: an escaped quote or the end of the cell.
        QuoteInQuoted,
    }
    let mut cells: Vec<Vec<u8>> = Vec::new();
    let mut cell: Vec<u8> = Vec::new();
    let mut state = State::Plain;
    let mut seen = false;
    let mut size = 0u64;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if state == State::Quoted {
                return Err(invalid_data("A quoted cell is never closed"));
            }
            break;
        }
        let mut used = 0;
        let mut end_of_record = false;
        for &byte in buf {
            used += 1;
            seen = true;
            // An unclosed quote would otherwise buffer the rest of the file.
            size += 1;
            if size > max_record {
                return Err(invalid_data("A CSV record is too large"));
            }
            state = match (state, byte) {
                (State::Quoted, b'"') => State::QuoteInQuoted,
                (State::Quoted, b) => {
                    cell.push(b);
                    State::Quoted
                }
                (State::QuoteInQuoted, b'"') => {
                    cell.push(b'"');
                    State::Quoted
                }
                (State::QuoteInQuoted | State::Plain, b',') => {
                    cells.push(std::mem::take(&mut cell));
                    State::Plain
                }
                (State::QuoteInQuoted | State::Plain, b'\n') => {
                    end_of_record = true;
                    State::Plain
                }
                // The CR of a CRLF line end.
                (State::QuoteInQuoted | State::Plain, b'\r') => State::Plain,
                (State::Plain, b'"') if cell.is_empty() => State::Quoted,
                // A stray quote after a closed cell, or inside an unquoted one, is kept as text.
                (State::QuoteInQuoted | State::Plain, b) => {
                    cell.push(b);
                    State::Plain
                }
            };
            if end_of_record {
                break;
            }
        }
        reader.consume(used);
        if end_of_record {
            break;
        }
    }
    if !seen {
        return Ok(None);
    }
    cells.push(cell);
    cells
        .into_iter()
        .map(|c| String::from_utf8(c).map_err(|_| invalid_data("The file is not valid UTF-8")))
        .collect::<io::Result<Vec<_>>>()
        .map(Some)
}

/// A CSV cell as the value it most likely was: numbers, booleans and `{…}`/`[…]` Extended
/// JSON are read back; everything else stays text. `_id` cells that look like an ObjectId
/// become one, so a default-id collection survives the trip.
pub(crate) fn csv_value(column: &str, cell: &str) -> Bson {
    if column == "_id"
        && cell.len() == 24
        && let Ok(id) = ObjectId::parse_str(cell)
    {
        return Bson::ObjectId(id);
    }
    match cell {
        "true" => return Bson::Boolean(true),
        "false" => return Bson::Boolean(false),
        _ => {}
    }
    let numeric = cell.starts_with(|c: char| c == '-' || c.is_ascii_digit());
    let parsed = if numeric || cell.starts_with(['{', '[']) {
        serde_json::from_str::<Json>(cell).ok()
    } else {
        None
    };
    match parsed {
        Some(Json::Number(n)) if n.is_i64() => {
            Bson::try_from(Json::Number(n)).unwrap_or_else(|_| Bson::String(cell.to_string()))
        }
        // An integer beyond i64 would become a double and lose digits: keep the text.
        Some(Json::Number(_)) if !cell.contains(['.', 'e', 'E']) => Bson::String(cell.to_string()),
        Some(Json::Number(n)) => n
            .as_f64()
            .map_or_else(|| Bson::String(cell.to_string()), Bson::Double),
        Some(json @ (Json::Object(_) | Json::Array(_))) => {
            Bson::try_from(json).unwrap_or_else(|_| Bson::String(cell.to_string()))
        }
        _ => Bson::String(cell.to_string()),
    }
}

// ---- Import ----

/// Collects documents into batches and hands each full one to `emit`, which returns false
/// when the consumer is gone.
struct Batcher<'a> {
    batch: Vec<Document>,
    /// File text the batch was read from.
    bytes: u64,
    emit: &'a mut dyn FnMut(Vec<Document>) -> bool,
    count: u64,
    stopped: bool,
}

impl Batcher<'_> {
    /// `bytes`: how much file text `doc` came from. `false` once the consumer stopped listening.
    fn push(&mut self, doc: Document, bytes: u64) -> bool {
        self.count += 1;
        self.bytes += bytes;
        self.batch.push(doc);
        if self.batch.len() >= IMPORT_BATCH || self.bytes >= IMPORT_BATCH_BYTES {
            self.flush();
        }
        !self.stopped
    }

    fn flush(&mut self) {
        self.bytes = 0;
        if !self.batch.is_empty() && !(self.emit)(std::mem::take(&mut self.batch)) {
            self.stopped = true;
        }
    }

    fn push_json(&mut self, value: Json, bytes: u64) -> Result<bool> {
        let number = self.count + 1;
        match Bson::try_from(value) {
            Ok(Bson::Document(doc)) => Ok(self.push(doc, bytes)),
            Ok(_) => Err(AppError::Invalid(format!(
                "Item {number} is not a JSON object"
            ))),
            Err(e) => Err(AppError::Invalid(format!(
                "Item {number} is not valid Extended JSON: {e}"
            ))),
        }
    }
}

/// Feeds the elements of a JSON array to the batcher one at a time, restarting the byte count of
/// the `Capped` reader for each.
struct Elements<'a, 'b>(&'a mut Batcher<'b>, &'a Cell<u64>);

impl<'de> Visitor<'de> for Elements<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an array of documents")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while let Some(value) = seq.next_element::<Json>()? {
            match self.0.push_json(value, self.1.replace(0)) {
                Ok(true) => {}
                // The consumer is gone; the caller ignores the resulting syntax error.
                Ok(false) => break,
                Err(e) => return Err(serde::de::Error::custom(e)),
            }
        }
        Ok(())
    }
}

/// Reads through `inner`, counting into `used`, and fails once more than `max` bytes went by
/// since `used` was last reset.
struct Capped<'a, R> {
    inner: R,
    used: &'a Cell<u64>,
    max: u64,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.used.set(self.used.get() + n as u64);
        if self.used.get() > self.max {
            return Err(invalid_data("A document is too large"));
        }
        Ok(n)
    }
}

/// The shape `export_database` writes: one object of collections, each an array of documents.
fn is_database_export(value: &Json) -> bool {
    value.as_object().is_some_and(|collections| {
        !collections.is_empty()
            && collections.values().all(|docs| {
                docs.as_array()
                    .is_some_and(|docs| docs.iter().all(Json::is_object))
            })
    })
}

/// Skips a UTF-8 byte order mark.
fn skip_bom(reader: &mut impl BufRead) -> io::Result<()> {
    if reader.fill_buf()?.starts_with(&[0xEF, 0xBB, 0xBF]) {
        reader.consume(3);
    }
    Ok(())
}

/// The first byte that is not whitespace, left unread.
fn peek_non_blank(reader: &mut impl BufRead) -> io::Result<Option<u8>> {
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        let blanks = buf.iter().take_while(|b| b.is_ascii_whitespace()).count();
        if blanks < buf.len() {
            let byte = buf[blanks];
            reader.consume(blanks);
            return Ok(Some(byte));
        }
        let all = buf.len();
        reader.consume(all);
    }
}

fn syntax_error(e: impl fmt::Display) -> AppError {
    AppError::Invalid(format!("Invalid JSON: {e}"))
}

/// Parses `reader` into batches of at most `IMPORT_BATCH` documents, or about `IMPORT_BATCH_BYTES`
/// of text, for `emit`. Returns how many documents were read. Stops quietly once `emit` says
/// nobody listens any more. A JSON document may take at most `max_document` bytes of the file.
pub(crate) fn read_documents(
    mut reader: impl BufRead,
    format: ImportFormat,
    max_document: u64,
    emit: &mut dyn FnMut(Vec<Document>) -> bool,
) -> Result<u64> {
    skip_bom(&mut reader).map_err(read_error)?;
    let mut batcher = Batcher {
        batch: Vec::new(),
        bytes: 0,
        emit,
        count: 0,
        stopped: false,
    };
    let outcome = match format {
        ImportFormat::Json => read_json(&mut reader, &mut batcher, max_document),
        ImportFormat::Csv => read_csv(&mut reader, &mut batcher),
    };
    if batcher.stopped {
        return Ok(batcher.count);
    }
    outcome?;
    batcher.flush();
    Ok(batcher.count)
}

fn read_error(e: io::Error) -> AppError {
    AppError::Invalid(format!("Cannot read the file: {e}"))
}

fn read_json(reader: &mut impl BufRead, batcher: &mut Batcher, max_document: u64) -> Result<()> {
    let first = peek_non_blank(reader).map_err(read_error)?;
    let used = Cell::new(0);
    let reader = Capped {
        inner: reader,
        used: &used,
        max: max_document,
    };
    let error = |e: serde_json::Error| {
        if used.get() > max_document {
            AppError::Invalid(format!(
                "A document is larger than {} MiB: the file is not a list of documents",
                max_document >> 20
            ))
        } else {
            syntax_error(e)
        }
    };
    match first {
        None => Err(AppError::Invalid("The file is empty".into())),
        Some(b'[') => {
            let mut de = serde_json::Deserializer::from_reader(reader);
            (&mut de)
                .deserialize_seq(Elements(batcher, &used))
                .map_err(error)?;
            de.end().map_err(error)
        }
        Some(_) => {
            let values = serde_json::Deserializer::from_reader(reader).into_iter::<Json>();
            for (i, value) in values.enumerate() {
                let value = value.map_err(error)?;
                if i == 0 && is_database_export(&value) {
                    return Err(AppError::Invalid(
                        "The file is a database export: export and import one collection at a time"
                            .into(),
                    ));
                }
                if !batcher.push_json(value, used.replace(0))? {
                    break;
                }
            }
            Ok(())
        }
    }
}

fn read_csv(reader: &mut impl BufRead, batcher: &mut Batcher) -> Result<()> {
    let header = read_record(reader, MAX_DOCUMENT)
        .map_err(read_error)?
        .ok_or_else(|| AppError::Invalid("The file is empty".into()))?;
    if header.iter().any(|name| name.is_empty()) {
        return Err(AppError::Invalid(
            "The first row holds the field names; one of them is empty".into(),
        ));
    }
    let mut row = 1;
    while let Some(cells) = read_record(reader, MAX_DOCUMENT).map_err(read_error)? {
        row += 1;
        // A blank line is one empty cell.
        if cells.len() == 1 && cells[0].is_empty() {
            continue;
        }
        if cells.len() > header.len() {
            return Err(AppError::Invalid(format!(
                "Row {row} has {} cells but the header has {}",
                cells.len(),
                header.len()
            )));
        }
        let mut doc = Document::new();
        for (name, cell) in header.iter().zip(&cells) {
            // An empty cell means the field is absent.
            if !cell.is_empty() {
                doc.insert(name.clone(), csv_value(name, cell));
            }
        }
        let bytes = cells.iter().map(|c| c.len() as u64).sum();
        if !doc.is_empty() && !batcher.push(doc, bytes) {
            break;
        }
    }
    Ok(())
}

/// Counts what `insertMany` kept and what the server refused.
async fn insert_batch(
    collection: &Collection<Document>,
    batch: Vec<Document>,
    report: &mut ImportReport,
    job: &Job,
) -> Result<()> {
    let len = batch.len() as u64;
    let insert = collection.insert_many(batch).ordered(false);
    let inserted = match job.tag() {
        Some(tag) => insert.comment(tag).await,
        None => insert.await,
    };
    match inserted {
        Ok(_) => report.inserted += len,
        Err(e) => {
            let errors = match &*e.kind {
                ErrorKind::InsertMany(failure) => failure.write_errors.as_deref(),
                _ => None,
            };
            let Some(errors) = errors else {
                return Err(AppError::mongo(e));
            };
            let refused = errors.len() as u64;
            report.skipped += refused;
            report.inserted += len.saturating_sub(refused);
            if report.first_error.is_none() {
                report.first_error = errors.first().map(|w| w.message.clone());
            }
        }
    }
    Ok(())
}

/// Says how far an import got when it fails midway.
fn after_inserting(e: AppError, inserted: u64) -> AppError {
    if inserted == 0 {
        return e;
    }
    let note = format!("{e} ({inserted} documents were already imported)");
    match e {
        AppError::Query(_) => AppError::Query(note),
        AppError::Invalid(_) => AppError::Invalid(note),
        _ => AppError::Internal(note),
    }
}

/// Inserts the documents of `path` into `db.collection` (created if missing) in unordered
/// batches: a document the server refuses is counted and skipped, the rest go in.
pub async fn import_file(
    client: &Client,
    db: &str,
    collection: &str,
    format: ImportFormat,
    path: &Path,
    job: &Job,
) -> Result<ImportReport> {
    let started = Instant::now();
    validate_collection_name(collection)?;
    let file = std::fs::File::open(path)
        .map_err(|e| AppError::Invalid(format!("Cannot open {}: {e}", path.display())))?;
    let collection = client.database(db).collection::<Document>(collection);

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Vec<Document>>>(2);
    let reader = tokio::task::spawn_blocking(move || {
        let mut emit = |batch| tx.blocking_send(Ok(batch)).is_ok();
        if let Err(e) = read_documents(BufReader::new(file), format, MAX_DOCUMENT, &mut emit) {
            let _ = tx.blocking_send(Err(e));
        }
    });

    let mut report = ImportReport {
        path: path.display().to_string(),
        ..ImportReport::default()
    };
    let inserted = async {
        while let Some(item) = rx.recv().await {
            job.check()?;
            insert_batch(&collection, item?, &mut report, job).await?;
        }
        Ok::<(), AppError>(())
    }
    .await;
    // Dropping the receiver stops a reader that is still producing after a failure.
    drop(rx);
    reader.await.map_err(AppError::internal)?;
    job.finish(inserted)
        .map_err(|e| after_inserting(e, report.inserted))?;
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn records(text: &str) -> Vec<Vec<String>> {
        let mut reader = Cursor::new(text.as_bytes());
        let mut out = Vec::new();
        while let Some(record) = read_record(&mut reader, MAX_DOCUMENT).unwrap() {
            out.push(record);
        }
        out
    }

    fn read(text: &str, format: ImportFormat) -> Result<Vec<Document>> {
        let mut docs = Vec::new();
        read_documents(
            Cursor::new(text.as_bytes()),
            format,
            MAX_DOCUMENT,
            &mut |batch| {
                docs.extend(batch);
                true
            },
        )?;
        Ok(docs)
    }

    #[test]
    fn csv_lines_quote_only_when_needed() {
        assert_eq!(csv_line(["a", "b c", ""]), "a,b c,\n");
        assert_eq!(
            csv_line(["x,y", "say \"hi\"", "two\nlines", " pad"]),
            "\"x,y\",\"say \"\"hi\"\"\",\"two\nlines\",\" pad\"\n"
        );
    }

    #[test]
    fn csv_records_round_trip_through_the_reader() {
        let cells = [
            "plain",
            "x,y",
            "say \"hi\"",
            "two\r\nlines",
            "",
            " pad ",
            "가나",
        ];
        let text = csv_line(cells) + &csv_line(["second", "", "", "", "", "", ""]);
        let got = records(&text);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], cells);
        assert_eq!(got[1][0], "second");
    }

    #[test]
    fn csv_reader_handles_crlf_missing_final_newline_and_blank_lines() {
        assert_eq!(
            records("a,b\r\n1,2\r\n\r\n3,4"),
            [vec!["a", "b"], vec!["1", "2"], vec![""], vec!["3", "4"]]
        );
        assert!(records("").is_empty());
        let mut unclosed = Cursor::new(b"a,\"b".as_slice());
        assert!(read_record(&mut unclosed, MAX_DOCUMENT).is_err());
        let mut huge = Cursor::new(b"a,\"bbbbbbbb".as_slice());
        assert!(read_record(&mut huge, 8).is_err());
        let mut fits = Cursor::new(b"a,bbbbbb\n".as_slice());
        assert_eq!(read_record(&mut fits, 9).unwrap().unwrap(), ["a", "bbbbbb"]);
        let mut bad = Cursor::new([b'a', 0xFF, b'\n'].as_slice());
        assert!(read_record(&mut bad, MAX_DOCUMENT).is_err());
    }

    #[test]
    fn cells_print_plainly_and_nested_values_as_extended_json() {
        let id = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        assert_eq!(csv_cell(&Bson::ObjectId(id)), "65a1b2c3d4e5f60718293a4b");
        assert_eq!(csv_cell(&Bson::Null), "");
        assert_eq!(csv_cell(&Bson::Double(2.0)), "2.0");
        assert_eq!(
            csv_cell(&Bson::Int64(9_007_199_254_740_993)),
            "9007199254740993"
        );
        assert_eq!(
            csv_cell(&Bson::DateTime(mongodb::bson::DateTime::from_millis(
                1_704_164_645_000
            ))),
            "2024-01-02T03:04:05Z"
        );
        assert_eq!(
            csv_cell(&Bson::Document(doc! { "a": [1, "x"], "b": { "c": null } })),
            r#"{"a":[1,"x"],"b":{"c":null}}"#
        );
    }

    #[test]
    fn cells_are_typed_when_imported() {
        assert_eq!(csv_value("n", "42"), Bson::Int32(42));
        assert_eq!(csv_value("n", "-7"), Bson::Int32(-7));
        assert_eq!(csv_value("n", "5000000000"), Bson::Int64(5_000_000_000));
        assert_eq!(csv_value("n", "1.5"), Bson::Double(1.5));
        assert_eq!(csv_value("n", "2.0"), Bson::Double(2.0));
        assert_eq!(csv_value("n", "true"), Bson::Boolean(true));
        // Not numbers: leading zeros (zip codes), too large for an i64, plain text.
        for text in [
            "007",
            "+1",
            "18446744073709551616",
            "1e5x",
            "null",
            "hello",
            "12abc",
        ] {
            assert_eq!(csv_value("n", text), Bson::String(text.into()), "{text}");
        }
        assert_eq!(
            csv_value("n", r#"{"$oid": "65a1b2c3d4e5f60718293a4b"}"#),
            Bson::ObjectId(ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap())
        );
        assert_eq!(
            csv_value("n", "[1,2]"),
            Bson::Array(vec![1.into(), 2.into()])
        );
        assert_eq!(csv_value("n", "{broken"), Bson::String("{broken".into()));
        assert!(matches!(
            csv_value("_id", "65a1b2c3d4e5f60718293a4b"),
            Bson::ObjectId(_)
        ));
        assert!(matches!(
            csv_value("name", "65a1b2c3d4e5f60718293a4b"),
            Bson::String(_)
        ));
    }

    #[test]
    fn reads_json_arrays_and_json_lines_as_extended_json() {
        let array = r#"  [{"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}, "n": 1},
            {"at": {"$date": "2024-01-02T03:04:05Z"}}]"#;
        let docs = read(array, ImportFormat::Json).unwrap();
        assert_eq!(docs.len(), 2);
        assert!(matches!(docs[0].get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(docs[1].get("at"), Some(Bson::DateTime(_))));

        let lines = "{\"a\": 1}\n{\"a\": 2}\n\n{\"a\": {\"$numberLong\": \"3\"}}\n";
        let docs = read(lines, ImportFormat::Json).unwrap();
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[2].get("a"), Some(&Bson::Int64(3)));

        // A lone object is one document; a BOM is skipped.
        assert_eq!(
            read("\u{feff}{\"a\": 1}", ImportFormat::Json)
                .unwrap()
                .len(),
            1
        );
        assert!(read("[]", ImportFormat::Json).unwrap().is_empty());
    }

    #[test]
    fn rejects_bad_json_with_a_reason() {
        for bad in [
            "",
            "  ",
            "[1, 2]",
            "[{\"a\": 1},",
            "{\"a\": 1} trailing",
            "[{\"a\": 1}] x",
        ] {
            let err = read(bad, ImportFormat::Json).unwrap_err();
            assert!(matches!(err, AppError::Invalid(_)), "{bad:?}: {err}");
        }
        let err = read("[{\"a\": 1}, 5]", ImportFormat::Json).unwrap_err();
        assert!(err.to_string().contains("Item 2"), "{err}");
    }

    #[test]
    fn refuses_json_that_is_not_a_list_of_documents() {
        let read_capped = |text: &str| {
            read_documents(
                Cursor::new(text.as_bytes()),
                ImportFormat::Json,
                64,
                &mut |_| true,
            )
        };
        // The cap is per document: many small ones add up to far more than it.
        let small = [r#"{"a": 1}"#; 50];
        assert_eq!(read_capped(&format!("[{}]", small.join(", "))).unwrap(), 50);
        assert_eq!(read_capped(&small.join("\n")).unwrap(), 50);
        // One larger than the cap, in an array or on a line of its own, stops the import.
        let big = format!(r#"{{"a": "{}"}}"#, "x".repeat(100));
        for text in [
            format!(r#"[{{"a": 1}}, {big}]"#),
            format!("{{\"a\": 1}}\n{big}"),
        ] {
            let err = read_capped(&text).unwrap_err();
            assert!(
                matches!(&err, AppError::Invalid(m) if m.contains("not a list of documents")),
                "{err}"
            );
        }

        // A small database export is not imported as one document.
        let err = read(r#"{"users": [{"a": 1}], "logs": []}"#, ImportFormat::Json).unwrap_err();
        assert!(err.to_string().contains("database export"), "{err}");
        // Array fields among others, or of plain values, still make a document.
        for doc in [r#"{"tags": ["x"]}"#, r#"{"n": 1, "items": [{"a": 1}]}"#] {
            assert_eq!(read(doc, ImportFormat::Json).unwrap().len(), 1, "{doc}");
        }
    }

    #[test]
    fn batches_are_bounded_and_stop_when_the_consumer_leaves() {
        let text = format!(
            "[{}]",
            (0..IMPORT_BATCH * 2 + 3)
                .map(|i| format!("{{\"i\": {i}}}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let mut sizes = Vec::new();
        let count = read_documents(
            Cursor::new(text.as_bytes()),
            ImportFormat::Json,
            MAX_DOCUMENT,
            &mut |b| {
                sizes.push(b.len());
                true
            },
        )
        .unwrap();
        assert_eq!(count as usize, IMPORT_BATCH * 2 + 3);
        assert_eq!(sizes, [IMPORT_BATCH, IMPORT_BATCH, 3]);

        // The consumer leaves after the first batch: reading stops without an error.
        let mut calls = 0;
        let count = read_documents(
            Cursor::new(text.as_bytes()),
            ImportFormat::Json,
            MAX_DOCUMENT,
            &mut |_| {
                calls += 1;
                false
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(count as usize, IMPORT_BATCH);
    }

    #[test]
    fn a_batch_of_large_documents_is_cut_by_size_not_only_by_count() {
        // 40 documents of 1 MiB of text: 16 fit a batch, so 16 + 16 + 8, not one batch of 40.
        let big = "x".repeat(1 << 20);
        let text = (0..40)
            .map(|_| format!(r#"{{"a": "{big}"}}"#))
            .collect::<Vec<_>>()
            .join("\n");
        let mut sizes = Vec::new();
        read_documents(
            Cursor::new(text.as_bytes()),
            ImportFormat::Json,
            MAX_DOCUMENT,
            &mut |b| {
                sizes.push(b.len());
                true
            },
        )
        .unwrap();
        assert_eq!(sizes, [16, 16, 8]);
    }

    #[test]
    fn imports_csv_with_typed_cells_and_absent_empties() {
        let csv = "_id,name,age,tags,note\n\
                   65a1b2c3d4e5f60718293a4b,Ann,31,\"[\"\"a\"\",\"\"b\"\"]\",\n\
                   ,Bob,,,\"line1\nline2\"\n\n";
        let docs = read(csv, ImportFormat::Csv).unwrap();
        assert_eq!(docs.len(), 2);
        assert!(matches!(docs[0].get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(docs[0].get("age"), Some(&Bson::Int32(31)));
        assert_eq!(docs[0].get_array("tags").unwrap().len(), 2);
        assert!(!docs[0].contains_key("note"));
        assert!(!docs[1].contains_key("_id"));
        assert_eq!(docs[1].get_str("note"), Ok("line1\nline2"));

        assert!(read("a,b\n1,2,3\n", ImportFormat::Csv).is_err());
        assert!(read("a,,c\n1,2,3\n", ImportFormat::Csv).is_err());
        assert!(read("", ImportFormat::Csv).is_err());
    }

    #[test]
    fn partial_import_errors_say_how_far_they_got() {
        let e = after_inserting(AppError::Invalid("bad".into()), 1500);
        assert!(matches!(&e, AppError::Invalid(m) if m.contains("1500 documents")));
        assert!(
            matches!(after_inserting(AppError::Invalid("bad".into()), 0), AppError::Invalid(m) if m == "bad")
        );
    }
}
