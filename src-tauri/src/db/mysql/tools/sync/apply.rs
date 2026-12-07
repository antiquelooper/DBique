//! Running the chosen items of a sync plan on B, after reading B again to check that it is
//! still what the plan was made from.

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Serialize;

use super::load::schema_defs;
use super::{SchemaDefs, SyncOptions, SyncPlan, plan};
use crate::db::mysql::dump::use_db;
use crate::db::mysql::get_conn;
use crate::error::{AppError, Result};

impl SyncPlan {
    /// Runs the statements of the items with these ids on one connection, stopping at the first error.
    async fn run(&self, pool: &Pool, selected: &[String]) -> Result<SyncReport> {
        let (_, statements) = self.statements(selected);
        let mut c = get_conn(pool).await?;
        use_db(&mut c, &self.database).await?;
        let mut done = 0;
        let mut error = None;
        for sql in &statements {
            if let Err(e) = c.query_drop(sql).await {
                error = Some(AppError::query(e).to_string());
                break;
            }
            done += 1;
        }
        // A cycle turns foreign key checks off for this session; the connection goes back to the pool.
        c.query_drop("SET FOREIGN_KEY_CHECKS = 1").await.ok();
        Ok(SyncReport {
            statements,
            done,
            error,
        })
    }
}

/// What `apply` did: the statements it meant to run, how many ran, and the server's error for
/// statement `done + 1` when it stopped there. DDL commits per statement, so nothing is undone.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub statements: Vec<String>,
    pub done: usize,
    pub error: Option<String>,
}

/// Runs the chosen items on B (`pool`, database `db_b`) one statement at a time. B is read again
/// first and must still be what `b` says, so the plan the user reviewed is the plan that runs.
pub async fn apply(
    pool: &Pool,
    db_b: &str,
    a: &SchemaDefs,
    b: &SchemaDefs,
    options: &SyncOptions,
    selected: &[String],
) -> Result<SyncReport> {
    if b.database != db_b {
        return Err(AppError::invalid(format!(
            "The plan is for {}, not {db_b}",
            b.database
        )));
    }
    let plan = plan(a, b, options)?;
    let only = options.pair.as_ref().map(|(_, y)| vec![y.clone()]);
    if schema_defs(pool, db_b, only.as_deref(), false).await? != *b {
        return Err(AppError::invalid(format!(
            "{db_b} changed since it was compared. Reload the comparison and review again."
        )));
    }
    plan.run(pool, selected).await
}
