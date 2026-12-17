//! A query tab's kept connection: one of the tab's own that stays open between runs, so a
//! transaction, temporary tables, `ATTACH` and `PRAGMA` carry over. It opens like any other
//! (`Db::open`: read-only for a read-only connection, defensive), and the tab's runs, pages,
//! counts and exports take turns on it.

use std::sync::{Arc, Mutex};

use super::{Db, query_error};
use crate::db::lock;
use crate::db::postgres::session::{Setup, lost_commit};
use crate::error::{AppError, Result};

/// What a count or export that found its tab's kept connection gone says: a new one is open now,
/// without the old one's transaction, temporary tables and attached files.
const LOST: &str = "The connection this tab kept was closed, so its transaction, temporary \
     tables and attached files are gone. A new connection is open now: run again.";

/// A tab's connection; holding the lock is what makes the tab's work on it take turns.
pub(crate) type Kept = Arc<Mutex<rusqlite::Connection>>;

/// Runs `work` on `kept` on a blocking thread, once what else runs on it is done.
pub(super) async fn on_kept<T: Send + 'static>(
    kept: Kept,
    work: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || work(&lock(&kept)))
        .await
        .map_err(AppError::internal)?
}

impl Db {
    /// The connection kept for `tab`, opened when there is none. `true`: a tab that `resumed` its
    /// session found it gone (closed with the connection's session), so what it carried is gone.
    pub(super) async fn kept(&self, tab: &str, resumed: bool) -> Result<(Kept, bool)> {
        if let Some(kept) = lock(&self.kept).get(tab) {
            return Ok((Arc::clone(kept), false));
        }
        let db = self.clone();
        let c = tokio::task::spawn_blocking(move || db.open())
            .await
            .map_err(AppError::internal)??;
        let kept = Arc::new(Mutex::new(c));
        lock(&self.kept).insert(tab.to_owned(), Arc::clone(&kept));
        Ok((kept, resumed))
    }

    /// `with`, but on the connection kept for the tab `setup` names when it keeps one. Finding
    /// that connection gone is an error: what `work` reads may have gone with it.
    pub(crate) async fn with_tab<T: Send + 'static>(
        &self,
        setup: &Setup,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let Some(tab) = &setup.keep else {
            return self.with(work).await;
        };
        let (kept, lost) = self.kept(tab, setup.resumed).await?;
        if lost {
            return Err(AppError::Connection(LOST.into()));
        }
        on_kept(kept, work).await
    }

    /// Closes the connection kept for `tab`, which rolls back what it had open and releases the
    /// file's locks. A run still on it finishes first.
    pub fn end_kept(&self, tab: &str) {
        // Bound, so the connection closes after the map is unlocked.
        let _gone = lock(&self.kept).remove(tab);
    }

    /// Closes every connection tabs keep: the connection is being closed, edited or deleted.
    pub fn close(&self) {
        let _gone = std::mem::take(&mut *lock(&self.kept));
    }

    /// COMMIT or ROLLBACK on the connection kept for `tab`, once the work on it is done. Whether
    /// a transaction is open afterwards. A Commit that did not commit is an error and, as with
    /// PostgreSQL, rolls the transaction back (a deferred foreign key, the file locked by another
    /// program past the busy timeout). A Rollback with no kept connection has nothing to do.
    pub async fn finish_kept(&self, tab: &str, commit: bool) -> Result<bool> {
        let kept = lock(&self.kept).get(tab).cloned();
        let Some(kept) = kept else {
            return if commit {
                Err(lost_commit())
            } else {
                Ok(false)
            };
        };
        on_kept(kept, move |c| {
            // Stop or a failed statement may have rolled it back since the tab last looked.
            if c.is_autocommit() {
                return Ok(false);
            }
            if !commit {
                c.execute_batch("ROLLBACK").map_err(query_error)?;
            } else if let Err(e) = c.execute_batch("COMMIT") {
                let e = query_error(e);
                if !c.is_autocommit() {
                    c.execute_batch("ROLLBACK").map_err(query_error)?;
                }
                return Err(AppError::Query(format!(
                    "{e}. The transaction was rolled back"
                )));
            }
            Ok(!c.is_autocommit())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sqlite::tests::{file_db, setup};

    #[tokio::test]
    async fn a_read_only_connection_keeps_a_read_only_connection() {
        let dir = tempfile::tempdir().unwrap();
        let db = file_db(dir.path(), true);
        setup(&db, "CREATE TABLE t (n)");
        let (kept, lost) = db.kept("a", false).await.unwrap();
        assert!(!lost);
        // What the statement check would refuse anyway: SQLite itself refuses it here.
        let e = on_kept(kept, |c| {
            c.execute_batch("INSERT INTO t VALUES (1)")
                .map_err(query_error)
        })
        .await
        .unwrap_err();
        assert!(e.to_string().contains("readonly"), "{e}");
    }
}
