//! Running the chosen items of a sync on B, in one transaction that first reads B again to check
//! that it is still what the plan was made from.

use rusqlite::Connection;

use super::load::model;
use super::{SchemaModel, compose};
use crate::db::mysql::exec::Job;
pub use crate::db::postgres::tools::sync::apply::SyncReport;
use crate::db::sqlite::tools::alter::apply::{
    broken_foreign_keys, foreign_keys, view_reads, working_views,
};
use crate::db::sqlite::{Db, query_error, quote_schema};
use crate::error::{AppError, Result};

/// How far the transaction got.
enum Ran {
    All,
    Stale,
    /// Statements that ran before the one that failed, and why it failed.
    Failed(usize, String),
}

/// Runs the chosen items on B (`b.schema` of this connection) in one transaction. B is read again
/// inside it and must still be what `b` says, so the plan the user reviewed is the plan that
/// runs. Nothing is kept unless every statement ran, and a sync that leaves more rows without
/// their parent row, or a view of B that read before no longer reading, is refused. Foreign keys
/// are off meanwhile, as SQLite's rebuild prescribes.
pub async fn apply(
    db: &Db,
    a: &SchemaModel,
    b: &SchemaModel,
    selected: &[String],
    job: &Job,
) -> Result<SyncReport> {
    db.file(&b.schema)?;
    let statements = compose(a, b, selected)?.statements;
    if statements.is_empty() {
        return Ok(SyncReport {
            statements,
            done: 0,
            error: None,
            stale: false,
        });
    }
    let (b, job) = (b.clone(), job.clone());
    db.with(move |c| {
        job.on_sqlite(c);
        let switch = foreign_keys(c)?;
        if switch {
            c.execute_batch("PRAGMA foreign_keys = OFF")
                .map_err(query_error)?;
        }
        let out = transaction(c, &b, statements, &job);
        if switch {
            let _ = c.execute_batch("PRAGMA foreign_keys = ON");
        }
        out
    })
    .await
}

fn transaction(
    c: &Connection,
    b: &SchemaModel,
    statements: Vec<String>,
    job: &Job,
) -> Result<SyncReport> {
    c.execute_batch("BEGIN IMMEDIATE").map_err(query_error)?;
    let ran = run(c, b, &statements, job);
    if matches!(ran, Ok(Ran::All)) {
        if let Err(e) = c.execute_batch("COMMIT") {
            let _ = c.execute_batch("ROLLBACK");
            return Err(query_error(e));
        }
    } else {
        // A failed statement may have ended the transaction already.
        let _ = c.execute_batch("ROLLBACK");
    }
    let (done, error, stale) = match ran? {
        Ran::All => (statements.len(), None, false),
        Ran::Stale => (0, None, true),
        Ran::Failed(done, error) => (done, Some(error), false),
    };
    Ok(SyncReport {
        statements,
        done,
        error,
        stale,
    })
}

fn run(c: &Connection, b: &SchemaModel, statements: &[String], job: &Job) -> Result<Ran> {
    let schema = b.schema.as_str();
    if model(c, schema)? != *b {
        return Ok(Ran::Stale);
    }
    let views = working_views(c, schema)?;
    let broken = broken_foreign_keys(c, schema)?;
    for (done, sql) in statements.iter().enumerate() {
        if let Err(e) = job.check() {
            return Ok(Ran::Failed(done, e.to_string()));
        }
        if let Err(e) = c.execute_batch(sql) {
            // The statement the interrupt stopped fails as "interrupted": the cancel is the news.
            let error = job.check().err().unwrap_or_else(|| query_error(e));
            return Ok(Ran::Failed(done, error.to_string()));
        }
    }
    let now = broken_foreign_keys(c, schema)?;
    if now > broken {
        return Err(AppError::invalid(format!(
            "PRAGMA foreign_key_check finds {} more rows whose parent row is missing; nothing was \
             changed.",
            now - broken
        )));
    }
    let mut kept = c
        .prepare(&format!(
            "SELECT 1 FROM {}.sqlite_schema WHERE type = 'view' AND name = ?1",
            quote_schema(schema)
        ))
        .map_err(query_error)?;
    for view in &views {
        if kept.exists([view]).map_err(query_error)? {
            view_reads(c, schema, view).map_err(|e| {
                AppError::invalid(format!(
                    "View {view} would no longer read ({}); nothing was changed.",
                    query_error(e)
                ))
            })?;
        }
    }
    Ok(Ran::All)
}
