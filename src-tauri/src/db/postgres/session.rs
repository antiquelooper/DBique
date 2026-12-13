//! What a query tab adds to the connection its statements run on: a default schema, put first in
//! `search_path` for the run, and the kept session, a connection of the tab's own that is not
//! reset between runs, so a transaction, `SET` and temporary tables carry over. Any other run
//! borrows a pooled connection, which is reset when it comes back.

use std::sync::Arc;

use serde::Deserialize;
use tokio_postgres::Client;
use tokio_postgres::error::SqlState;

use super::exec::{Txn, txn_state};
use super::{Db, Link, pg_error};
use crate::db::lock;
use crate::error::{AppError, Result};

/// What a page or count that found its tab's kept connection gone says: a new one is open now,
/// without the old one's transaction, settings and temporary tables.
pub(super) const LOST: &str = "The connection this tab kept was lost, so its transaction, \
     settings and temporary tables are gone. A new connection is open now: run again.";

/// How a tab's statements run; the default is a pooled connection with the server's `search_path`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    /// Put first in `search_path` while the statements run.
    pub schema: Option<String>,
    /// The tab's id when the tab keeps its session.
    pub keep: Option<String>,
    /// The tab used its kept session before (opened it, or has a transaction on it): a missing or
    /// closed connection is then a loss, not a first use.
    #[serde(default)]
    pub resumed: bool,
}

/// The connection kept for one tab, for one database: a connection cannot change it.
pub(crate) struct Kept {
    pub(super) link: Link,
    database: String,
    /// The schema `search_path` was last given for this tab, held while the tab runs, pages or
    /// counts, so those never overlap on the connection.
    pub(super) schema: tokio::sync::Mutex<Option<String>>,
}

impl Kept {
    /// Gives `search_path` the tab's schema if it is not the one it was last given, so what the
    /// user's own `SET search_path` set stays until the pick changes. An aborted transaction
    /// refuses it: the statements then fail on their own, and the next run tries again. Inside a
    /// transaction the setting goes with a rollback, so it is not recorded as given.
    pub(super) async fn use_schema(
        &self,
        applied: &mut Option<String>,
        schema: Option<&str>,
    ) -> Result<()> {
        if applied.as_deref() == schema {
            return Ok(());
        }
        let c = &self.link.client;
        match apply_schema(c, schema).await {
            Ok(()) if txn_state(c).await == Txn::None => *applied = schema.map(str::to_owned),
            Ok(()) => {}
            Err(e) if e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => {}
            Err(e) => return Err(pg_error(e)),
        }
        Ok(())
    }
}

/// `search_path` as the session started with it, `schema` put first when given.
pub(super) async fn apply_schema(
    c: &Client,
    schema: Option<&str>,
) -> std::result::Result<(), tokio_postgres::Error> {
    c.batch_execute("RESET search_path").await?;
    if let Some(schema) = schema {
        c.query_one(
            "SELECT set_config('search_path', concat_ws(', ', quote_ident($1), \
             nullif(current_setting('search_path'), '')), false)",
            &[&schema],
        )
        .await?;
    }
    Ok(())
}

impl Db {
    /// The connection kept for `tab` in `database`, opened when there is none or when the tab
    /// moved to another database. `true`: a tab that `resumed` its session finds it gone (the
    /// server closed it, or a dropped session did), so what it carried is gone.
    pub(super) async fn kept(
        &self,
        tab: &str,
        database: Option<&str>,
        resumed: bool,
    ) -> Result<(Arc<Kept>, bool)> {
        let database = self.database(database);
        let lost = {
            let mut all = lock(&self.0.kept);
            match all.get(tab) {
                Some(old) if old.database == database && !old.link.client.is_closed() => {
                    return Ok((Arc::clone(old), false));
                }
                Some(old) => {
                    // Another database is a move the tab asked for, not a loss.
                    let lost = old.database == database;
                    all.remove(tab);
                    lost
                }
                None => resumed,
            }
        };
        let kept = Arc::new(Kept {
            link: self.connect(database, None).await?,
            database: database.to_owned(),
            schema: tokio::sync::Mutex::default(),
        });
        lock(&self.0.kept).insert(tab.to_owned(), Arc::clone(&kept));
        Ok((kept, lost))
    }

    /// Closes the connection kept for `tab`, which rolls back what it had open. A run still on
    /// it finishes first.
    pub fn end_kept(&self, tab: &str) {
        lock(&self.0.kept).remove(tab);
    }

    /// COMMIT or ROLLBACK on the connection kept for `tab`, once the run on it is done. Whether
    /// a transaction is open afterwards. A Commit that did not commit is an error: the connection
    /// is gone (what it had open was rolled back), the transaction was aborted by an error (it is
    /// rolled back instead), or the server refused it (a deferred constraint, which also rolls
    /// the transaction back). A Rollback with no kept connection has nothing to do.
    pub async fn finish_kept(&self, tab: &str, commit: bool) -> Result<bool> {
        let kept = lock(&self.0.kept).get(tab).cloned();
        let Some(kept) = kept.filter(|k| !k.link.client.is_closed()) else {
            lock(&self.0.kept).remove(tab);
            return if commit {
                Err(lost_commit())
            } else {
                Ok(false)
            };
        };
        let _idle = kept.schema.lock().await;
        let c = &kept.link.client;
        if commit && txn_state(c).await == Txn::Aborted {
            c.batch_execute("ROLLBACK").await.map_err(pg_error)?;
            return Err(AppError::Query(
                "The transaction was aborted by an error, so it was rolled back instead of \
                 committed"
                    .into(),
            ));
        }
        c.batch_execute(if commit { "COMMIT" } else { "ROLLBACK" })
            .await
            .map_err(pg_error)?;
        Ok(txn_state(c).await != Txn::None)
    }
}

/// A Commit for a transaction whose connection is gone.
pub fn lost_commit() -> AppError {
    AppError::Connection("The connection closed; the transaction was rolled back".into())
}
