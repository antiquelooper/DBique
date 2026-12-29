//! Running the chosen items of a sync plan on B, after reading B again to check that it is
//! still what the plan was made from.

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Serialize;

use super::load::schema_defs;
use super::{SchemaDefs, SyncOptions, SyncPlan, plan};
use crate::db::mysql::exec::Job;
use crate::db::mysql::{get_conn, use_db};
use crate::error::{AppError, Result};

impl SyncPlan {
    /// Runs the statements of the items with these ids on one connection, stopping at the first
    /// error or when `job` is cancelled.
    async fn run(&self, pool: &Pool, selected: &[String], job: &Job) -> Result<SyncReport> {
        let (_, statements) = self.statements(selected);
        let mut c = get_conn(pool).await?;
        job.on(pool, &c);
        use_db(&mut c, Some(&self.database)).await?;
        let mut done = 0;
        let mut error = None;
        for sql in &statements {
            let ran = match job.check() {
                Ok(()) => c.query_drop(sql).await.map_err(AppError::query),
                Err(e) => Err(e),
            };
            if let Err(e) = ran {
                // The statement `KILL QUERY` stopped fails as "interrupted"; the cancel is the news.
                error = Some(job.check().err().unwrap_or(e).to_string());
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

/// Whether B still holds what the plan was made from. The next AUTO_INCREMENT value is data, not
/// structure (as in `TableDef::same_structure`): it moves with every insert, so it must not make
/// a reviewed plan unappliable.
fn unchanged(mut live: SchemaDefs, reviewed: &SchemaDefs) -> bool {
    let mut reviewed = reviewed.clone();
    for defs in [&mut live, &mut reviewed] {
        for table in &mut defs.tables {
            table.def.options.auto_increment = None;
        }
    }
    live == reviewed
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
    job: &Job,
) -> Result<SyncReport> {
    if b.database != db_b {
        return Err(AppError::invalid(format!(
            "The plan is for {}, not {db_b}",
            b.database
        )));
    }
    let plan = plan(a, b, options)?;
    let only = options.pair.as_ref().map(|(_, y)| vec![y.clone()]);
    if !unchanged(schema_defs(pool, db_b, only.as_deref(), false).await?, b) {
        return Err(AppError::invalid(format!(
            "{db_b} changed since it was compared. Reload the comparison and review again."
        )));
    }
    plan.run(pool, selected, job).await
}

#[cfg(test)]
mod tests {
    use super::super::TableSchema;
    use super::*;
    use crate::db::mysql::tools::alter::{TableDef, TableOptions};

    fn defs(engine: &str, counter: Option<u64>) -> SchemaDefs {
        SchemaDefs {
            database: "b".into(),
            tables: vec![TableSchema {
                name: "t".into(),
                def: TableDef {
                    columns: Vec::new(),
                    primary_key: Vec::new(),
                    indexes: Vec::new(),
                    options: TableOptions {
                        engine: Some(engine.into()),
                        collation: None,
                        comment: String::new(),
                        auto_increment: counter,
                        convert: false,
                    },
                },
                foreign_keys: Vec::new(),
                create_sql: String::new(),
                checks: Vec::new(),
            }],
            views: Vec::new(),
            sequences: Vec::new(),
            skipped: Vec::new(),
            collations: Vec::new(),
            srids: false,
            desc_indexes: false,
            mariadb: false,
        }
    }

    #[test]
    fn a_moved_auto_increment_counter_is_not_a_change_but_structure_is() {
        assert!(unchanged(
            defs("InnoDB", Some(901)),
            &defs("InnoDB", Some(5))
        ));
        assert!(!unchanged(
            defs("MyISAM", Some(5)),
            &defs("InnoDB", Some(5))
        ));
    }
}
