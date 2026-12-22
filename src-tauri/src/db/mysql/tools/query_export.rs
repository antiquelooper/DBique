//! Export of a statement's whole result: the statement runs again on its own
//! connection and its rows stream to the file, so the 1000 rows the grid shows are not the limit.
//! Cell rules are those of the table export: `transfer::csv_field` for CSV and
//! Excel text, `mysql::cell` for JSON.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{Column, Conn, QueryResult, TextProtocol, Value as MyValue};
use serde_json::{Map, Value as Json};

use super::csv;
use super::transfer::csv_field;
use crate::db::mysql::dump::NOT_WRITTEN;
use crate::db::mysql::exec::Job;
use crate::db::mysql::{ColumnKind, Db, cell, column_kind, get_conn, stop_stream, use_db};
use crate::db::postgres::session::Setup;
use crate::db::protect;
use crate::db::result_export::{Cell, ResultExportReport, ResultFormat, ResultWriter, number};
use crate::error::{AppError, Result};
use crate::store::Kind;

/// Refuses statements that write or have side effects (`CALL`, `INSERT`, `SELECT 1; DELETE …`):
/// the export runs the text again, and doing a write twice is not what "export" says.
pub fn ensure_read_only(query: &str) -> Result<()> {
    if protect::is_write(Kind::Mysql, query) {
        return Err(AppError::Invalid(
            "Only statements that read (SELECT, WITH, SHOW, DESCRIBE, EXPLAIN, TABLE, VALUES) can be \
             exported, because the export runs the statement again"
                .into(),
        ));
    }
    Ok(())
}

/// Writes the whole first result set of `query` to `path`, at most `cap` rows. Nothing is
/// written to `path` unless every row got through; cancelling `job` stops it.
pub async fn export_query(
    pool: &mysql_async::Pool,
    db: Option<&str>,
    query: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
) -> Result<ResultExportReport> {
    ensure_read_only(query)?;
    // Cancelled while the save dialog was open.
    job.check()?;
    let mut c = get_conn(pool).await?;
    job.on(pool, &c);
    use_db(&mut c, db).await?;
    export_on(pool, &mut c, query, format, path, cap, job).await
}

/// `export_query` for a tab: on the connection kept for it when it keeps its session, which the
/// export leaves as it was.
#[allow(clippy::too_many_arguments)]
pub async fn export_query_with(
    db: &Db,
    database: Option<&str>,
    query: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
    setup: &Setup,
) -> Result<ResultExportReport> {
    let Some(tab) = &setup.keep else {
        return export_query(db, database, query, format, path, cap, job).await;
    };
    ensure_read_only(query)?;
    let slot = db.slot(tab);
    let mut slot = slot.lock().await;
    let kept = db.open_to_read(&mut slot, setup.resumed).await?;
    let open = kept.transaction;
    kept.use_db(database).await?;
    job.on(db, &kept.conn);
    let exported = export_on(db, &mut kept.conn, query, format, path, cap, job).await;
    job.over().await;
    kept.restore(open).await;
    exported
}

async fn export_on(
    pool: &mysql_async::Pool,
    c: &mut Conn,
    query: &str,
    format: ResultFormat,
    path: &Path,
    cap: u64,
    job: &Job,
) -> Result<ResultExportReport> {
    // Cancelled while it waited for its connection: `Stop` found no statement to kill.
    job.check()?;
    let started = Instant::now();
    let id = c.id();
    // A slow statement can be cancelled before its first row.
    let started_query = c.query_iter(query).await.map_err(AppError::query);
    let mut result = job.finish(started_query, NOT_WRITTEN)?;
    let cols = result.columns().unwrap_or_default();
    if cols.is_empty() {
        return Err(AppError::Invalid(
            "The statement returns no rows to export".into(),
        ));
    }
    let mut w = match ResultWriter::create(path, format).await {
        Ok(w) => w,
        Err(e) => {
            stop_stream(pool, id, query, &mut result).await;
            return Err(e);
        }
    };
    let outcome = stream(&mut result, &cols, &mut w, cap).await;
    // The cap or a failure ends the export with rows still to come: have the server stop sending
    // them instead of reading them all before the connection is used again.
    if !matches!(outcome, Ok(false)) {
        stop_stream(pool, id, query, &mut result).await;
    }
    match outcome {
        Ok(capped) => w.finish(capped, started).await,
        Err(e) => {
            w.discard().await;
            job.finish(Err(e), NOT_WRITTEN)
        }
    }
}

/// Column names as JSON keys: a repeated name (`a.id`, `b.id`) gets `_2`, `_3`, … so no value is
/// overwritten.
pub(crate) fn unique_keys(names: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    names
        .iter()
        .map(|name| {
            let mut key = name.clone();
            let mut n = 2;
            while !seen.insert(key.clone()) {
                key = format!("{name}_{n}");
                n += 1;
            }
            key
        })
        .collect()
}

fn xlsx_cell<'a>(col: &Column, value: Option<&'a MyValue>) -> Cell<'a> {
    let Some(text) = csv_field(col, value) else {
        return Cell::Blank;
    };
    let ty = col.column_type();
    if column_kind(ty, col.character_set()) == ColumnKind::Number
        && let Some(n) = number(
            &text,
            matches!(
                ty,
                ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE
            ),
        )
    {
        return Cell::Num(n);
    }
    Cell::Text(text)
}

/// Rows of the result into the writer; true when the cap cut the result short.
async fn stream(
    result: &mut QueryResult<'_, '_, TextProtocol>,
    cols: &[Column],
    w: &mut ResultWriter,
    cap: u64,
) -> Result<bool> {
    let names: Vec<String> = cols.iter().map(|c| c.name_str().into_owned()).collect();
    let keys = unique_keys(&names);
    let mut buf = Vec::new();
    match w.format() {
        ResultFormat::Csv => {
            csv::write_record(&mut buf, names.iter().map(|n| Some(n.as_str())), ',');
            w.put(&buf).await?;
        }
        ResultFormat::Json => {}
        ResultFormat::Xlsx => w.xlsx_header(&names)?,
    }
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        if w.rows() == cap {
            return Ok(true);
        }
        buf.clear();
        match w.format() {
            ResultFormat::Csv => {
                let fields: Vec<Option<Cow<str>>> = cols
                    .iter()
                    .enumerate()
                    .map(|(i, col)| csv_field(col, row.as_ref(i)))
                    .collect();
                csv::write_record(&mut buf, fields.iter().map(|f| f.as_deref()), ',');
                w.csv_row(&buf).await?;
            }
            ResultFormat::Json => {
                let object: Map<String, Json> = cols
                    .iter()
                    .enumerate()
                    .map(|(i, col)| (keys[i].clone(), cell(col, row.as_ref(i))))
                    .collect();
                serde_json::to_writer(&mut buf, &object).map_err(AppError::internal)?;
                w.json_row(&buf).await?;
            }
            ResultFormat::Xlsx => w.xlsx_row(
                cols.iter()
                    .enumerate()
                    .map(|(i, col)| xlsx_cell(col, row.as_ref(i))),
            )?,
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reading_statements_may_run_again() {
        for ok in [
            "SELECT 1",
            "  select * from t where a = ';'; ",
            "(SELECT 1) UNION (SELECT 2)",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "-- a comment\nSHOW TABLES",
            "SELECT 1;\nSELECT 2",
            "EXPLAIN SELECT 1",
        ] {
            assert!(ensure_read_only(ok).is_ok(), "{ok}");
        }
        for bad in [
            "CALL report()",
            "INSERT INTO t VALUES (1)",
            "SELECT 1; DELETE FROM t",
            "UPDATE t SET a = 1",
            "/*! SELECT 1 */",
            "WITH c AS (SELECT 1) DELETE FROM t WHERE id IN (SELECT * FROM c)",
        ] {
            assert!(ensure_read_only(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn repeated_column_names_do_not_overwrite_each_other() {
        let names: Vec<String> = ["id", "id", "name", "id", "id_2"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            unique_keys(&names),
            ["id", "id_2", "name", "id_3", "id_2_2"]
        );
    }
}
