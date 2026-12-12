//! Export of a MongoDB result's whole query: the `find` or `aggregate` command runs
//! again and its cursor streams to the file, so the 1000 documents the view holds are not the
//! limit. Cell rules are those of the collection export: relaxed Extended JSON, and
//! the union of top-level fields as CSV/Excel columns, collected in a first pass.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use mongodb::bson::{Bson, Document};
use mongodb::{Client, Cursor, Database};

use super::transfer::{CSV_COLUMN_LIMIT, csv_cell, csv_line, extjson};
use crate::db::mongo::exec::{Job, tag_command};
use crate::db::mongo::{default_batch_size, parse_command};
use crate::db::result_export::{Cell, ResultExportReport, ResultFormat, ResultWriter};
use crate::error::{AppError, Result};

/// Largest integer a double (an Excel number) holds exactly.
const EXACT_INT: u64 = 1 << 53;

/// The command to run again, and the collection it reads (for the file name). Only `find` and
/// `aggregate` without `$out`/`$merge` qualify: the export runs the command a second time (a third
/// for CSV), which must not write.
pub fn read_command(query: &str) -> Result<(Document, String)> {
    let command = parse_command(query)?;
    let Some((name, target)) = command.iter().next() else {
        return Err(AppError::Invalid("The query has no command".into()));
    };
    match name.as_str() {
        "find" => {}
        "aggregate" => {
            let writes = command
                .get_array("pipeline")
                .is_ok_and(|stages| crate::db::protect::pipeline_writes(stages));
            if writes {
                return Err(AppError::Invalid(
                    "A pipeline with $out or $merge writes, so it cannot be run again to export"
                        .into(),
                ));
            }
        }
        other => {
            return Err(AppError::Invalid(format!(
                "Only find and aggregate results can be exported, not {other}"
            )));
        }
    }
    let collection = match target {
        Bson::String(name) => name.clone(),
        _ => "result".into(),
    };
    Ok((command, collection))
}

async fn open(database: &Database, command: &Document, job: &Job) -> Result<Cursor<Document>> {
    let mut command = command.clone();
    let name = command.keys().next().cloned().unwrap_or_default();
    default_batch_size(&name, &mut command);
    // The request id lets `cancel` kill the command while the server is still working on it.
    if let Some(tag) = job.tag() {
        tag_command(&mut command, tag);
    }
    database
        .run_cursor_command(command)
        .await
        .map_err(AppError::mongo)
}

/// Writes the documents `command` yields to `path`, at most `cap`. `command` comes from
/// `read_command`.
pub async fn export_query(
    client: &Client,
    db: &str,
    command: &Document,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
) -> Result<ResultExportReport> {
    let started = Instant::now();
    let database = client.database(db);
    // The command fails here, before the file exists, when the server refuses it.
    let first = job.finish(open(&database, command, job).await)?;
    let mut w = ResultWriter::create(path, format).await?;
    match job.finish(stream(&database, command, first, &mut w, cap, job).await) {
        Ok(capped) => w.finish(capped, started).await,
        Err(e) => {
            w.discard().await;
            Err(e)
        }
    }
}

/// Top-level fields of the first `cap` documents, in first-seen order.
async fn columns(mut cursor: Cursor<Document>, cap: u64, job: &Job) -> Result<Vec<String>> {
    let mut columns: Vec<String> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    let mut seen = 0;
    while cursor.advance().await.map_err(AppError::mongo)? && seen < cap {
        job.check()?;
        seen += 1;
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
    Ok(columns)
}

fn bson_cell(value: &Bson) -> Cell<'static> {
    match value {
        Bson::Null | Bson::Undefined => Cell::Blank,
        Bson::Boolean(b) => Cell::Bool(*b),
        Bson::Int32(i) => Cell::Num(f64::from(*i)),
        Bson::Int64(i) if i.unsigned_abs() <= EXACT_INT => Cell::Num(*i as f64),
        Bson::Double(d) if d.is_finite() => Cell::Num(*d),
        other => Cell::Text(Cow::Owned(csv_cell(other))),
    }
}

/// `cursor` is the first run of `command`; CSV and Excel read the documents twice (columns, then
/// rows), so they run the command again for the second pass.
async fn stream(
    database: &Database,
    command: &Document,
    mut cursor: Cursor<Document>,
    w: &mut ResultWriter,
    cap: u64,
    job: &Job,
) -> Result<bool> {
    let format = w.format();
    let names = if format == ResultFormat::Json {
        Vec::new()
    } else {
        let names = columns(cursor, cap, job).await?;
        cursor = open(database, command, job).await?;
        names
    };
    match format {
        ResultFormat::Csv => {
            w.put(csv_line(names.iter().map(String::as_str)).as_bytes())
                .await?;
        }
        ResultFormat::Json => {}
        ResultFormat::Xlsx => w.xlsx_header(&names)?,
    }
    while cursor.advance().await.map_err(AppError::mongo)? {
        job.check()?;
        if w.rows() == cap {
            return Ok(true);
        }
        let doc: Document = cursor.deserialize_current().map_err(AppError::mongo)?;
        match format {
            ResultFormat::Csv => {
                let cells: Vec<String> = names
                    .iter()
                    .map(|c| doc.get(c).map(csv_cell).unwrap_or_default())
                    .collect();
                w.csv_row(csv_line(cells.iter().map(String::as_str)).as_bytes())
                    .await?;
            }
            ResultFormat::Json => w.json_row(&extjson(doc)?).await?,
            ResultFormat::Xlsx => w.xlsx_row(
                names
                    .iter()
                    .map(|c| doc.get(c).map_or(Cell::Blank, bson_cell)),
            )?,
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reading_commands_may_run_again() {
        let (command, collection) =
            read_command(r#"{"find": "users", "filter": {"a": 1}, "limit": 5}"#).unwrap();
        assert_eq!(collection, "users");
        assert_eq!(command.keys().next().map(String::as_str), Some("find"));
        assert!(read_command(r#"{"aggregate": "users", "pipeline": [{"$match": {}}]}"#).is_ok());
        // The shell's syntax runs again just the same.
        let (shell, collection) = read_command("db.users.find({a: 1}).limit(5)").unwrap();
        assert_eq!((shell, collection), (command.clone(), "users".to_string()));
        for bad in [
            r#"{"aggregate": "users", "pipeline": [{"$match": {}}, {"$out": "copy"}]}"#,
            r#"{"aggregate": "users", "pipeline": [{"$merge": {"into": "copy"}}]}"#,
            r#"{"delete": "users", "deletes": [{"q": {}, "limit": 0}]}"#,
            r#"{"count": "users"}"#,
            "db.users.deleteMany({})",
            "db.users.aggregate([{$out: 'copy'}])",
            "use shop",
            "show dbs",
        ] {
            assert!(read_command(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn excel_cells_keep_types_a_double_can_hold() {
        let text = |c: Cell| match c {
            Cell::Text(t) => t.into_owned(),
            _ => panic!("not text"),
        };
        assert!(matches!(bson_cell(&Bson::Int32(7)), Cell::Num(n) if n == 7.0));
        assert!(matches!(bson_cell(&Bson::Boolean(true)), Cell::Bool(true)));
        assert!(matches!(bson_cell(&Bson::Null), Cell::Blank));
        assert!(matches!(bson_cell(&Bson::Int64(1 << 53)), Cell::Num(_)));
        // One past 2^53 would round: it stays text.
        assert_eq!(
            text(bson_cell(&Bson::Int64((1 << 53) + 1))),
            "9007199254740993"
        );
        assert_eq!(text(bson_cell(&Bson::Double(f64::NAN))), "NaN");
        assert_eq!(text(bson_cell(&Bson::String("x".into()))), "x");
    }
}
