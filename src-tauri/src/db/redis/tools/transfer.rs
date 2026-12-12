//! Keys as files: the keys under a prefix exported as JSON lines, and such a file imported.
//! Values travel a chunk at a time, so no key is ever held whole.

use std::path::Path;

use redis::aio::ConnectionManager;
use redis::{Cmd, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};

use super::{Chunk, Fields, KeyScan, Reader, STRING_HEAD, bytes, int, lossy};
use crate::db::redis::{db_index, on_db, query};
use crate::db::result_export::{WRITE_BUFFER, part_path, settle_part};
use crate::error::{AppError, Result};

const FORMAT: &str = "dbique-redis-jsonl";
const FORMAT_VERSION: u64 = 1;
/// A key's lines are held back until it is complete, or its text reaches this size; after
/// that a failure aborts the export instead of leaving half a key in the file.
const COMMIT_BYTES: usize = 8 << 20;
/// The importer refuses lines longer than this.
const MAX_LINE: usize = 64 << 20;
/// A collection chunk whose line would pass this is written as several lines, so lines stay well
/// under `MAX_LINE` and an import holds little at a time.
const LINE_BYTES: usize = 4 << 20;
/// Failures (keys skipped or lines refused) before a run gives up.
const MAX_FAILURES: u64 = 100;
const ERROR_SAMPLES: usize = 10;

/// `redis-db<N>[-<prefix>].jsonl` for the save dialog.
pub fn export_file_name(db: &str, prefix: &str) -> String {
    let safe: String = prefix
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let safe = safe.trim_matches('_');
    if safe.is_empty() {
        format!("redis-db{db}.jsonl")
    } else {
        format!("redis-db{db}-{safe}.jsonl")
    }
}

fn to_hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    let nibble = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let bad = || AppError::Invalid("Invalid hex bytes in the file".into());
    if !text.len().is_multiple_of(2) {
        return Err(bad());
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| Ok((nibble(pair[0]).ok_or_else(bad)? << 4) | nibble(pair[1]).ok_or_else(bad)?))
        .collect()
}

/// A JSON string for UTF-8 bytes, `{"hex": "…"}` for anything else.
fn bytes_json(data: &[u8]) -> Json {
    match std::str::from_utf8(data) {
        Ok(text) => Json::String(text.to_string()),
        Err(_) => json!({ "hex": to_hex(data) }),
    }
}

/// Bytes as `bytes_json` wrote them.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Bytes {
    Text(String),
    Hex { hex: String },
}

impl Bytes {
    fn into_vec(self) -> Result<Vec<u8>> {
        match self {
            Self::Text(text) => Ok(text.into_bytes()),
            Self::Hex { hex } => from_hex(&hex),
        }
    }
}

fn fields_json(fields: &Fields) -> Json {
    Json::Array(
        fields
            .iter()
            .map(|(f, v)| json!([bytes_json(f), bytes_json(v)]))
            .collect(),
    )
}

impl Chunk {
    fn to_json(&self) -> Json {
        match self {
            Self::Str(data) => bytes_json(data),
            Self::Pairs(fields) => fields_json(fields),
            Self::Items(items) => Json::Array(items.iter().map(|i| bytes_json(i)).collect()),
            Self::Scored(members) => Json::Array(
                members
                    .iter()
                    .map(|(member, score)| json!([bytes_json(member), score]))
                    .collect(),
            ),
            Self::Entries(entries) => Json::Array(
                entries
                    .iter()
                    .map(|(id, fields)| json!({ "id": id, "fields": fields_json(fields) }))
                    .collect(),
            ),
            Self::Json(doc) => Json::String(lossy(doc)),
        }
    }
}

/// One line of an export: a key's first chunk carries its TTL, later ones `cont`.
fn record(key: &[u8], type_name: &str, ttl_ms: Option<i64>, first: bool, value: Json) -> Json {
    let mut line = serde_json::Map::new();
    line.insert("key".into(), bytes_json(key));
    line.insert("type".into(), type_name.into());
    if first {
        line.insert("ttlMs".into(), ttl_ms.map_or(Json::Null, Json::from));
    } else {
        line.insert("cont".into(), Json::Bool(true));
    }
    line.insert("value".into(), value);
    Json::Object(line)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub path: String,
    /// Keys written to the file.
    pub keys: u64,
    /// Keys left out: unsupported type, unreadable, or holding an element too long for a line.
    pub skipped: u64,
    /// The first few reasons.
    pub errors: Vec<String>,
    pub bytes: u64,
    /// False: the time limit stopped the scan, so keys may be missing.
    pub complete: bool,
}

impl ExportReport {
    fn skip(&mut self, key: &[u8], why: impl std::fmt::Display) {
        self.skipped += 1;
        if self.errors.len() < ERROR_SAMPLES {
            self.errors.push(format!("{:?}: {why}", lossy(key)));
        }
    }
}

/// Writes the keys under `prefix` ("" = all) of one database to `path`; the file is written
/// beside it and only replaces `path` once complete, so a failed export leaves it untouched.
pub async fn export_keys(
    manager: &ConnectionManager,
    db: &str,
    prefix: &str,
    path: &Path,
) -> Result<ExportReport> {
    let db = db_index(Some(db))?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    // write_export owns the writer, so the file is closed before the rename.
    let outcome = write_export(&mut manager.clone(), db, prefix, w).await;
    let mut report = settle_part(&tmp, path, outcome).await?;
    report.path = path.display().to_string();
    Ok(report)
}

fn write_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the file: {e}"))
}

async fn write_export(
    m: &mut ConnectionManager,
    db: u32,
    prefix: &str,
    mut w: BufWriter<File>,
) -> Result<ExportReport> {
    let mut report = ExportReport::default();
    let header = json!({ "format": FORMAT, "version": FORMAT_VERSION }).to_string();
    w.write_all(format!("{header}\n").as_bytes())
        .await
        .map_err(write_error)?;
    report.bytes = header.len() as u64 + 1;
    let mut scan = KeyScan::new(db, prefix);
    while let Some(mut batch) = scan.next(m).await? {
        // SCAN may repeat a key within and across pages; the neighbours are what repeat.
        batch.sort_unstable();
        batch.dedup();
        if batch.is_empty() {
            continue;
        }
        let mut types = on_db(db);
        let mut ttls = on_db(db);
        for key in &batch {
            types.cmd("TYPE").arg(key.as_slice());
            ttls.cmd("PTTL").arg(key.as_slice());
        }
        let types: Vec<String> = query(m, &types).await?;
        let ttls: Vec<i64> = query(m, &ttls).await?;
        let mut heads = string_heads(m, db, &batch, &types).await?.into_iter();
        for ((key, type_name), ttl) in batch.iter().zip(types).zip(ttls) {
            let found = Found {
                key,
                ttl_ms: (ttl >= 0).then_some(ttl),
                head: if type_name == "string" {
                    heads.next().flatten()
                } else {
                    None
                },
                type_name: &type_name,
            };
            match export_key(m, db, found, &mut w, &mut report.bytes).await {
                Ok(written) => report.keys += u64::from(written),
                Err(KeyFailure {
                    error,
                    committed: true,
                }) => {
                    return Err(AppError::Query(format!(
                        "Export stopped inside the key {:?}: {error}",
                        lossy(key)
                    )));
                }
                Err(KeyFailure { error, .. }) => report.skip(key, error),
            }
            if report.skipped >= MAX_FAILURES {
                return Err(AppError::Query(format!(
                    "Export stopped after {MAX_FAILURES} skipped keys; first reason: {}",
                    report.errors.first().map_or("unknown", String::as_str)
                )));
            }
        }
    }
    report.complete = scan.done;
    w.flush().await.map_err(write_error)?;
    Ok(report)
}

struct KeyFailure {
    error: AppError,
    /// Part of the key is already in the file.
    committed: bool,
}

/// A key of a SCAN page, and what the page's pipelines already read about it.
struct Found<'a> {
    key: &'a [u8],
    type_name: &'a str,
    ttl_ms: Option<i64>,
    /// A string's length, whether it exists and its first bytes.
    head: Option<(usize, bool, Vec<u8>)>,
}

/// The first bytes of every string of a page in one round trip, in the order of `batch`'s
/// strings: a key costs a round trip of its own to read, and most keys are small strings. `None`
/// for a key that stopped being a string since its `TYPE` (the per-key read reports it). Not
/// asked for when the page has no string.
async fn string_heads(
    m: &mut ConnectionManager,
    db: u32,
    batch: &[Vec<u8>],
    types: &[String],
) -> Result<Vec<Option<(usize, bool, Vec<u8>)>>> {
    let strings: Vec<&Vec<u8>> = batch
        .iter()
        .zip(types)
        .filter(|(_, t)| *t == "string")
        .map(|(k, _)| k)
        .collect();
    if strings.is_empty() {
        return Ok(Vec::new());
    }
    let mut probe = on_db(db);
    for key in &strings {
        probe
            .cmd("STRLEN")
            .arg(key.as_slice())
            .cmd("EXISTS")
            .arg(key.as_slice())
            .cmd("GETRANGE")
            .arg(key.as_slice())
            .arg(0)
            .arg(STRING_HEAD - 1);
    }
    // One key of another type fails the whole pipeline (WRONGTYPE): then every string is read
    // on its own, which reports that key alone.
    let Ok(replies) = query::<Vec<Value>>(m, &probe).await else {
        return Ok(vec![None; strings.len()]);
    };
    let mut replies = replies.into_iter();
    let mut heads = Vec::with_capacity(strings.len());
    while let (Some(len), Some(exists), Some(head)) =
        (replies.next(), replies.next(), replies.next())
    {
        let len = usize::try_from(int(&len)).unwrap_or(0);
        heads.push(Some((len, int(&exists) == 1, bytes(head))));
    }
    Ok(heads)
}

/// Writes one key's lines and says whether the key was there to write (volatile keys expire
/// between the SCAN and the read). The lines are buffered until the key is whole, so a key
/// that fails to read leaves nothing behind unless it is bigger than `COMMIT_BYTES`.
async fn export_key(
    m: &mut ConnectionManager,
    db: u32,
    found: Found<'_>,
    w: &mut BufWriter<File>,
    written: &mut u64,
) -> std::result::Result<bool, KeyFailure> {
    let Found {
        key,
        type_name,
        ttl_ms,
        head,
    } = found;
    if type_name == "none" {
        return Ok(false);
    }
    let mut committed = false;
    let fail = |error: AppError, committed: bool| KeyFailure { error, committed };
    let mut reader = Reader::new(type_name, key).map_err(|e| fail(e, false))?;
    if let Some((len, exists, head)) = head {
        reader.prime(len, exists, head);
    }
    let mut out: Vec<u8> = Vec::new();
    let mut first = true;
    while let Some(chunk) = reader.next(m, db).await.map_err(|e| fail(e, committed))? {
        push_lines(
            &mut out,
            key,
            type_name,
            ttl_ms,
            &mut first,
            chunk.to_json(),
        )
        .map_err(|e| fail(e, committed))?;
        if out.len() >= COMMIT_BYTES {
            w.write_all(&out)
                .await
                .map_err(|e| fail(write_error(e), true))?;
            *written += out.len() as u64;
            out.clear();
            committed = true;
        }
    }
    if first {
        return Ok(false);
    }
    w.write_all(&out)
        .await
        .map_err(|e| fail(write_error(e), committed))?;
    *written += out.len() as u64;
    Ok(true)
}

/// Appends `value` to `out` as a line of the key, or as several when the line would pass
/// `LINE_BYTES`: a collection splits between its elements, which the importer appends in order.
/// An element too long for the importer's `MAX_LINE` on its own fails the key.
fn push_lines(
    out: &mut Vec<u8>,
    key: &[u8],
    type_name: &str,
    ttl_ms: Option<i64>,
    first: &mut bool,
    value: Json,
) -> Result<()> {
    let mut line = record(key, type_name, ttl_ms, *first, value);
    let text = line.to_string();
    if text.len() > LINE_BYTES {
        match line["value"].take() {
            Json::Array(items) if items.len() > 1 => {
                // Even pieces by count; a piece that is still too long splits again.
                let per = items.len().div_ceil(text.len().div_ceil(LINE_BYTES));
                let mut items = items.into_iter().peekable();
                while items.peek().is_some() {
                    let piece = items.by_ref().take(per).collect();
                    push_lines(out, key, type_name, ttl_ms, first, Json::Array(piece))?;
                }
                return Ok(());
            }
            // The importer counts the newline too.
            _ if text.len() >= MAX_LINE => {
                return Err(AppError::Invalid(format!(
                    "one element takes more than the {} MiB a line of the file may hold",
                    MAX_LINE >> 20
                )));
            }
            _ => {}
        }
    }
    *first = false;
    out.extend_from_slice(text.as_bytes());
    out.push(b'\n');
    Ok(())
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub path: String,
    /// Keys the file holds.
    pub keys: u64,
    pub written: u64,
    /// Keys left alone because they exist (skip mode).
    pub existing: u64,
    /// Keys or lines that could not be imported.
    pub failed: u64,
    pub errors: Vec<String>,
    pub bytes: u64,
}

impl ImportReport {
    fn fail(&mut self, line: u64, why: impl std::fmt::Display) {
        self.failed += 1;
        if self.errors.len() < ERROR_SAMPLES {
            self.errors.push(format!("Line {line}: {why}"));
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    key: Bytes,
    #[serde(rename = "type")]
    type_name: String,
    ttl_ms: Option<i64>,
    #[serde(default)]
    cont: bool,
    value: Json,
}

#[derive(Debug, Deserialize)]
struct StreamEntry {
    id: String,
    fields: Vec<(Bytes, Bytes)>,
}

/// The write commands for one line of the file. `first`: the key's first line, which
/// replaces rather than extends a string.
fn write_commands(type_name: &str, key: &[u8], value: Json, first: bool) -> Result<Vec<Cmd>> {
    fn parse<T: serde::de::DeserializeOwned>(type_name: &str, value: Json) -> Result<T> {
        serde_json::from_value(value)
            .map_err(|e| AppError::Invalid(format!("Bad {type_name} value: {e}")))
    }
    fn command(name: &str, key: &[u8]) -> Cmd {
        let mut cmd = Cmd::new();
        cmd.arg(name).arg(key);
        cmd
    }
    fn nonempty<T>(items: Vec<T>) -> Result<Vec<T>> {
        if items.is_empty() {
            Err(AppError::Invalid("The value has no elements".into()))
        } else {
            Ok(items)
        }
    }
    Ok(match type_name {
        "string" => {
            let mut cmd = command(if first { "SET" } else { "APPEND" }, key);
            cmd.arg(parse::<Bytes>(type_name, value)?.into_vec()?.as_slice());
            vec![cmd]
        }
        "hash" => {
            let mut cmd = command("HSET", key);
            for (field, val) in nonempty(parse::<Vec<(Bytes, Bytes)>>(type_name, value)?)? {
                cmd.arg(field.into_vec()?.as_slice())
                    .arg(val.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "list" | "set" => {
            let mut cmd = command(if type_name == "list" { "RPUSH" } else { "SADD" }, key);
            for item in nonempty(parse::<Vec<Bytes>>(type_name, value)?)? {
                cmd.arg(item.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "zset" => {
            let mut cmd = command("ZADD", key);
            for (member, score) in nonempty(parse::<Vec<(Bytes, String)>>(type_name, value)?)? {
                cmd.arg(score).arg(member.into_vec()?.as_slice());
            }
            vec![cmd]
        }
        "stream" => nonempty(parse::<Vec<StreamEntry>>(type_name, value)?)?
            .into_iter()
            .map(|entry| {
                let mut cmd = command("XADD", key);
                cmd.arg(entry.id);
                for (field, val) in entry.fields {
                    cmd.arg(field.into_vec()?.as_slice())
                        .arg(val.into_vec()?.as_slice());
                }
                Ok(cmd)
            })
            .collect::<Result<_>>()?,
        "ReJSON-RL" => {
            if !first {
                return Err(AppError::Invalid("A JSON document is a single line".into()));
            }
            let mut cmd = command("JSON.SET", key);
            cmd.arg("$").arg(parse::<String>(type_name, value)?);
            vec![cmd]
        }
        other => {
            return Err(AppError::Invalid(format!("Unsupported type {other:?}")));
        }
    })
}

/// Reads one line (without limits on what it holds, but at most `MAX_LINE` bytes).
/// `false` at the end of the file.
async fn read_line(reader: &mut BufReader<File>, line: &mut Vec<u8>, number: u64) -> Result<bool> {
    line.clear();
    let read = (&mut *reader)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot read the file: {e}")))?;
    if line.len() > MAX_LINE {
        return Err(AppError::Invalid(format!(
            "Line {number} is longer than {} MiB, so the import stopped there",
            MAX_LINE >> 20
        )));
    }
    Ok(read > 0)
}

/// The key being read from the file.
struct OpenKey {
    key: Vec<u8>,
    /// Where its lines go: `key`, or when `key` is replaced a scratch key that is renamed over
    /// it once the whole key is in, so a key that fails half way leaves the old value alone.
    target: Vec<u8>,
    type_name: String,
    ttl_ms: Option<i64>,
    /// Left alone: it exists already (skip mode) or a line of it failed.
    skip: bool,
    wrote: bool,
}

fn scratch_key(key: &[u8]) -> Vec<u8> {
    [b"dbique-import:".as_slice(), key].concat()
}

/// Drops what was written of a key that cannot be completed, and ignores its remaining lines:
/// a key cut in half would be worse than none.
async fn abandon(m: &mut ConnectionManager, db: u32, open: &mut OpenKey) {
    if !open.skip {
        let _ = query::<Value>(m, on_db(db).cmd("UNLINK").arg(open.target.as_slice())).await;
    }
    open.wrote = false;
    open.skip = true;
}

/// Whether a line that is not a valid record could be a later line of a key: a first line is an
/// object without `"cont": true`. What cannot be read at all counts as one, as a hole in the open
/// key is worse than losing it.
fn continues(line: &[u8]) -> bool {
    match serde_json::from_slice::<Json>(line) {
        Ok(value) => !value.is_object() || value["cont"] == true,
        Err(_) => true,
    }
}

/// Puts the finished key in place, applies its TTL and counts it.
async fn close_key(
    m: &mut ConnectionManager,
    db: u32,
    open: Option<OpenKey>,
    report: &mut ImportReport,
    line: u64,
) {
    let Some(open) = open.filter(|o| !o.skip && o.wrote) else {
        return;
    };
    if open.target != open.key {
        let moved = query::<Value>(
            m,
            on_db(db)
                .cmd("RENAME")
                .arg(open.target.as_slice())
                .arg(open.key.as_slice()),
        )
        .await;
        if let Err(e) = moved {
            report.fail(line, format!("{:?}: {e}", lossy(&open.key)));
            let _ = query::<Value>(m, on_db(db).cmd("UNLINK").arg(open.target.as_slice())).await;
            return;
        }
    }
    if let Some(ms) = open.ttl_ms.filter(|ms| *ms > 0) {
        let ttl =
            query::<Value>(m, on_db(db).cmd("PEXPIRE").arg(open.key.as_slice()).arg(ms)).await;
        if let Err(e) = ttl {
            report.fail(line, format!("TTL of {:?}: {e}", lossy(&open.key)));
        }
    }
    report.written += 1;
}

/// Loads a file `export_keys` wrote into `db`. Keys that exist are left alone, or with
/// `overwrite` replaced. Bad lines and failing keys are counted and the rest goes on.
pub async fn import_keys(
    manager: &ConnectionManager,
    db: &str,
    path: &Path,
    overwrite: bool,
) -> Result<ImportReport> {
    let db = db_index(Some(db))?;
    let m = &mut manager.clone();
    let file = File::open(path)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot open {}: {e}", path.display())))?;
    let mut report = ImportReport {
        path: path.display().to_string(),
        bytes: file.metadata().await.map_or(0, |meta| meta.len()),
        ..ImportReport::default()
    };
    let mut reader = BufReader::with_capacity(WRITE_BUFFER, file);
    let mut line = Vec::new();
    let (mut number, mut header_seen) = (0u64, false);
    let mut open: Option<OpenKey> = None;
    let stopped = loop {
        match read_line(&mut reader, &mut line, number + 1).await {
            Ok(true) => number += 1,
            Ok(false) => break None,
            Err(e) => break Some(e),
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if !header_seen {
            check_header(&line)?;
            header_seen = true;
            continue;
        }
        let record: Record = match serde_json::from_slice(&line) {
            Ok(record) => record,
            Err(e) => {
                report.fail(number, e);
                if !continues(&line) {
                    // A new key's first line: the open key is complete.
                    close_key(m, db, open.take(), &mut report, number).await;
                } else if let Some(open) = open.as_mut() {
                    abandon(m, db, open).await;
                }
                continue;
            }
        };
        if let Err(e) =
            import_record(m, db, overwrite, record, &mut open, &mut report, number).await
        {
            report.fail(number, e);
        }
        if report.failed >= MAX_FAILURES {
            break Some(AppError::Invalid(format!(
                "Import stopped after {MAX_FAILURES} failures; first: {}",
                report.errors.first().map_or("unknown", String::as_str)
            )));
        }
    };
    if let Some(e) = stopped {
        // How much of the key being written is still to come is unknown, and a key cut short is
        // worse than none: a new key goes, a replaced one keeps its old value.
        if let Some(open) = open.as_mut() {
            abandon(m, db, open).await;
        }
        return Err(e);
    }
    if !header_seen {
        return Err(AppError::Invalid("The file is empty".into()));
    }
    close_key(m, db, open.take(), &mut report, number).await;
    Ok(report)
}

fn check_header(line: &[u8]) -> Result<()> {
    let header: Json = serde_json::from_slice(line).unwrap_or(Json::Null);
    if header["format"] == FORMAT && header["version"] == FORMAT_VERSION {
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "Not a DBique Redis export: the first line must be a {FORMAT} version {FORMAT_VERSION} header"
        )))
    }
}

async fn import_record(
    m: &mut ConnectionManager,
    db: u32,
    overwrite: bool,
    record: Record,
    open: &mut Option<OpenKey>,
    report: &mut ImportReport,
    line: u64,
) -> Result<()> {
    let key = record.key.into_vec()?;
    if !record.cont {
        close_key(m, db, open.take(), report, line).await;
        report.keys += 1;
        let (exists,): (bool,) = query(m, on_db(db).cmd("EXISTS").arg(key.as_slice())).await?;
        let skip = exists && !overwrite;
        if skip {
            report.existing += 1;
        }
        *open = Some(OpenKey {
            target: if exists && overwrite {
                scratch_key(&key)
            } else {
                key.clone()
            },
            key: key.clone(),
            type_name: record.type_name.clone(),
            ttl_ms: record.ttl_ms,
            skip,
            wrote: false,
        });
    }
    let Some(current) = open
        .as_mut()
        .filter(|o| o.key == key && o.type_name == record.type_name)
    else {
        return Err(AppError::Invalid(
            "A continuation line does not follow its key".into(),
        ));
    };
    if current.skip {
        return Ok(());
    }
    let first = !current.wrote;
    let scratch = current.target != current.key;
    if let Err(e) = write_chunk(
        m,
        db,
        scratch,
        &record.type_name,
        &current.target,
        record.value,
        first,
    )
    .await
    {
        abandon(m, db, current).await;
        return Err(e);
    }
    current.wrote = true;
    Ok(())
}

/// One line's data into the database. The first line of a scratch key clears what an
/// interrupted import may have left under that name.
async fn write_chunk(
    m: &mut ConnectionManager,
    db: u32,
    scratch: bool,
    type_name: &str,
    key: &[u8],
    value: Json,
    first: bool,
) -> Result<()> {
    let commands = write_commands(type_name, key, value, first)?;
    let mut pipe = on_db(db);
    if scratch && first {
        pipe.cmd("UNLINK").arg(key).ignore();
    }
    for cmd in commands {
        pipe.add_command(cmd).ignore();
    }
    query::<Value>(m, &pipe).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_export_files() {
        assert_eq!(export_file_name("3", ""), "redis-db3.jsonl");
        assert_eq!(
            export_file_name("0", "cache:item:"),
            "redis-db0-cache_item.jsonl"
        );
        assert_eq!(export_file_name("0", "a/b\\c*"), "redis-db0-a_b_c.jsonl");
    }

    #[test]
    fn encodes_bytes_for_the_file() {
        assert_eq!(bytes_json("héllo".as_bytes()), json!("héllo"));
        assert_eq!(bytes_json(&[0x61, 0xff]), json!({ "hex": "61ff" }));
        assert_eq!(bytes_json(b""), json!(""));
        for data in [
            b"text".to_vec(),
            vec![0, 255, 7],
            "한글".as_bytes().to_vec(),
        ] {
            let back: Bytes = serde_json::from_value(bytes_json(&data)).unwrap();
            assert_eq!(back.into_vec().unwrap(), data);
        }
        assert!(from_hex("abc").is_err());
        assert!(from_hex("zz").is_err());
        assert!(from_hex("é1").is_err());
        assert_eq!(from_hex("00ff7F").unwrap(), [0, 255, 127]);
    }

    #[test]
    fn writes_records_and_reads_them_back_as_commands() {
        let line = record(b"h", "hash", Some(1500), true, json!([["f", "v"]]));
        assert_eq!(
            line.to_string(),
            r#"{"key":"h","type":"hash","ttlMs":1500,"value":[["f","v"]]}"#
        );
        let cont = record(&[0xff], "list", None, false, json!(["a"]));
        assert_eq!(
            cont.to_string(),
            r#"{"key":{"hex":"ff"},"type":"list","cont":true,"value":["a"]}"#
        );
        let parsed: Record = serde_json::from_value(line).unwrap();
        assert_eq!(parsed.ttl_ms, Some(1500));
        assert!(!parsed.cont);
        let parsed: Record = serde_json::from_value(cont).unwrap();
        assert!(parsed.cont && parsed.ttl_ms.is_none());
        assert_eq!(parsed.key.into_vec().unwrap(), [0xff]);

        let args = |cmd: &Cmd| {
            cmd.args_iter()
                .map(|a| match a {
                    redis::Arg::Simple(b) => lossy(b),
                    _ => "<cursor>".into(),
                })
                .collect::<Vec<_>>()
        };
        let first = write_commands("string", b"k", json!("v1"), true).unwrap();
        assert_eq!(args(&first[0]), ["SET", "k", "v1"]);
        let more = write_commands("string", b"k", json!("v2"), false).unwrap();
        assert_eq!(args(&more[0]), ["APPEND", "k", "v2"]);
        let hash = write_commands(
            "hash",
            b"h",
            json!([["a", "1"], [{ "hex": "62" }, "2"]]),
            true,
        )
        .unwrap();
        assert_eq!(args(&hash[0]), ["HSET", "h", "a", "1", "b", "2"]);
        let zset =
            write_commands("zset", b"z", json!([["m", "1.5"], ["n", "-inf"]]), true).unwrap();
        assert_eq!(args(&zset[0]), ["ZADD", "z", "1.5", "m", "-inf", "n"]);
        let stream = write_commands(
            "stream",
            b"s",
            json!([{ "id": "1-0", "fields": [["f", "v"]] }, { "id": "2-0", "fields": [["g", "w"]] }]),
            true,
        )
        .unwrap();
        assert_eq!(stream.len(), 2);
        assert_eq!(args(&stream[1]), ["XADD", "s", "2-0", "g", "w"]);
        let doc = write_commands("ReJSON-RL", b"j", json!("{\"a\":1}"), true).unwrap();
        assert_eq!(args(&doc[0]), ["JSON.SET", "j", "$", "{\"a\":1}"]);

        assert!(write_commands("hash", b"h", json!([]), true).is_err());
        assert!(write_commands("hash", b"h", json!("oops"), true).is_err());
        assert!(write_commands("ReJSON-RL", b"j", json!("{}"), false).is_err());
        assert!(write_commands("MBbloom--", b"b", json!([]), true).is_err());
    }

    #[test]
    fn splits_long_chunks_into_lines_the_importer_reads() {
        let lines = |out: &[u8]| -> Vec<Record> {
            out.split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .map(|l| serde_json::from_slice(l).unwrap())
                .collect()
        };
        // Ten elements of a third of a line each: several lines of whole elements, in order.
        let items: Vec<Json> = (0..10)
            .map(|i| json!(format!("{i}{}", "a".repeat(LINE_BYTES / 3))))
            .collect();
        let (mut out, mut first) = (Vec::new(), true);
        push_lines(&mut out, b"l", "list", Some(5), &mut first, json!(items)).unwrap();
        assert!(!first);
        assert!(out.split(|b| *b == b'\n').all(|l| l.len() <= LINE_BYTES));
        let read = lines(&out);
        assert!(read.len() > 1);
        assert_eq!((read[0].ttl_ms, read[0].cont), (Some(5), false));
        assert!(read[1..].iter().all(|r| r.cont && r.ttl_ms.is_none()));
        let back: Vec<Json> = read
            .into_iter()
            .flat_map(|r| match r.value {
                Json::Array(values) => values,
                other => panic!("{other}"),
            })
            .collect();
        assert_eq!(back, items);

        // An element past a line's size but within what the importer reads gets a line of its own.
        let mut out = Vec::new();
        let big = "b".repeat(LINE_BYTES + 1);
        push_lines(&mut out, b"l", "list", None, &mut true, json!([big, "c"])).unwrap();
        let read = lines(&out);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].value, json!([big]));
        assert_eq!(read[1].value, json!(["c"]));

        // One the importer would refuse fails the key instead of making a file it cannot read.
        let huge = json!(["d".repeat(MAX_LINE)]);
        assert!(push_lines(&mut Vec::new(), b"l", "list", None, &mut true, huge).is_err());
    }

    #[test]
    fn tells_a_broken_continuation_from_a_broken_first_line() {
        assert!(continues(
            br#"{"key":"k","type":"list","cont":true,"value":["a""#
        ));
        assert!(continues(br#"{"key":"k","type":"list","cont":true}"#));
        assert!(continues(b"[1]"));
        assert!(!continues(br#"{"key":"k","type":"list"}"#));
        assert!(!continues(br#"{"key":"k","cont":false,"value":1}"#));
    }

    #[test]
    fn checks_the_file_header() {
        let ok = json!({ "format": FORMAT, "version": FORMAT_VERSION }).to_string();
        assert!(check_header(ok.as_bytes()).is_ok());
        assert!(check_header(br#"{"format":"other","version":1}"#).is_err());
        assert!(check_header(br#"{"format":"dbique-redis-jsonl","version":2}"#).is_err());
        assert!(check_header(b"not json").is_err());
    }
}
