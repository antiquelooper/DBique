//! Running the chosen items of a sync plan on B, in one transaction that first reads B again to
//! check that it is still what the plan was made from.

use serde::Serialize;
use tokio_postgres::Client;

use super::load::load_in;
use super::{SchemaModel, SyncPlan, plan, preamble};
use crate::db::mysql::exec::Job;
use crate::db::postgres::{Db, pg_error, query_error};
use crate::error::Result;

/// What `apply` did: the statements it meant to run, how many ran, and the server's error for
/// statement `done + 1` when it stopped there. They ran in one transaction, so on an error
/// nothing was kept: `done` only says how far it got.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub statements: Vec<String>,
    pub done: usize,
    pub error: Option<String>,
    /// B is no longer what the plan was made from, so nothing ran.
    pub stale: bool,
}

/// How far a transaction got.
enum Ran {
    All,
    Stale,
    /// Statements that ran before the one that failed, and why it failed.
    Failed(usize, String),
}

/// Runs the chosen items on B (`b.database`, schema `b.schema`) in one transaction. B is read
/// again inside it and must still be what `b` says, so the plan the user reviewed is the plan
/// that runs. Nothing is kept unless every statement ran.
pub async fn apply(
    db: &Db,
    a: &SchemaModel,
    b: &SchemaModel,
    selected: &[String],
    job: &Job,
) -> Result<SyncReport> {
    let plan = plan(a, b);
    let (_, statements) = plan.statements(selected);
    if statements.is_empty() {
        return Ok(SyncReport {
            statements,
            done: 0,
            error: None,
            stale: false,
        });
    }
    let c = db.get(Some(&b.database)).await?;
    job.on_postgres(&c);
    let out = transaction(&c, &plan, b, statements, job).await;
    // A cancel request on its way would hit the next borrower's statement: close this one.
    if !job.cancelled() {
        c.release();
    }
    out
}

async fn transaction(
    c: &Client,
    plan: &SyncPlan,
    b: &SchemaModel,
    statements: Vec<String>,
    job: &Job,
) -> Result<SyncReport> {
    c.batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ")
        .await
        .map_err(pg_error)?;
    let ran = run(c, plan, b, &statements, job).await;
    // Only a run that got to its end is committed; a failed commit keeps nothing either.
    let end = if matches!(ran, Ok(Ran::All)) {
        "COMMIT"
    } else {
        "ROLLBACK"
    };
    let ended = c.batch_execute(end).await;
    let ran = ran?;
    ended.map_err(pg_error)?;
    let (done, error, stale) = match ran {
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

async fn run(
    c: &Client,
    plan: &SyncPlan,
    b: &SchemaModel,
    statements: &[String],
    job: &Job,
) -> Result<Ran> {
    c.batch_execute(&preamble(&plan.schema))
        .await
        .map_err(pg_error)?;
    if load_in(c, &b.database, &b.schema).await? != *b {
        return Ok(Ran::Stale);
    }
    for (done, sql) in statements.iter().enumerate() {
        if let Err(e) = job.check() {
            return Ok(Ran::Failed(done, e.to_string()));
        }
        if let Err(e) = c.batch_execute(sql).await {
            // The statement the cancel request stopped fails as "canceled": the cancel is the news.
            let error = job.check().err().unwrap_or_else(|| query_error(&e, sql));
            return Ok(Ran::Failed(done, error.to_string()));
        }
    }
    Ok(Ran::All)
}
