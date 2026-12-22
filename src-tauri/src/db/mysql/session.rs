//! A query tab's kept connection: one of the tab's own, never one of the pool's, that is not reset
//! between runs, so a transaction, `SET`, user variables, temporary tables and `PREPARE` carry
//! over. It opens with the pool's settings (TLS, tunnel, read-only), and the tab's runs, pages,
//! counts and exports take turns on it.

use std::sync::Arc;

use mysql_async::consts::StatusFlags;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Error as MyError};

use super::Db;
use crate::db::postgres::session::lost_commit;
use crate::db::{CONNECT_TIMEOUT, lock};
use crate::error::{AppError, Result};

/// What a count or export that found its tab's kept connection gone says. It opens no new one, so
/// the next run still reports the loss.
const LOST: &str = "The connection this tab kept was lost, so its transaction, settings, \
     variables and temporary tables are gone. Run again to go on with a new connection.";

/// A tab's connection and what is known of it between the tab's calls.
pub(super) struct Kept {
    pub(super) conn: Conn,
    /// The database it was last given. `None`: none yet, or a statement of the tab's may have
    /// changed it.
    pub(super) database: Option<String>,
    /// A statement of the tab's may have made a temporary table.
    pub(super) temporary: bool,
    /// A transaction is open, as the server last said.
    pub(super) transaction: bool,
}

/// `None` until the first run opens it. Holding the lock is what makes the tab's work take turns.
pub(super) type Slot = Arc<tokio::sync::Mutex<Option<Kept>>>;

/// Whether the server's last reply on `c` said that a transaction is open.
pub(super) fn transaction_flag(c: &Conn) -> bool {
    c.last_ok_packet().is_some_and(|ok| {
        ok.status_flags()
            .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
    })
}

/// Whether a transaction is open on `c`, from the status flags of the server's reply to a ping:
/// no SQL to read and no privilege needed, and `SHOW WARNINGS` still works after it. First reads
/// away what the last statement left unread. `None`: the connection is gone.
pub(super) async fn in_transaction(c: &mut Conn) -> Option<bool> {
    for _ in 0..3 {
        match c.ping().await {
            Ok(()) => return Some(transaction_flag(c)),
            // How the unread rest ended; the ping itself was not sent yet.
            Err(MyError::Server(_)) => {}
            Err(_) => return None,
        }
    }
    None
}

impl Kept {
    /// Updates `transaction`. `false`: the connection is gone.
    pub(super) async fn look(&mut self) -> bool {
        let state = in_transaction(&mut self.conn).await;
        self.transaction = state == Some(true);
        state.is_some()
    }

    /// Selects `database`, unless it is selected: `USE` clears what `SHOW WARNINGS` would show
    /// of the run before. With no target the connection stays where it is.
    pub(super) async fn use_db(&mut self, database: Option<&str>) -> Result<()> {
        if database.is_none() || self.database.as_deref() == database {
            return Ok(());
        }
        super::use_db(&mut self.conn, database).await?;
        self.database = database.map(str::to_owned);
        Ok(())
    }

    /// Ends the transaction that a count or an export opened by reading, which `autocommit=0`
    /// makes any read do. `open`: one was open before it, which stays.
    pub(super) async fn restore(&mut self, open: bool) {
        if self.look().await && self.transaction && !open {
            let _ = self.conn.query_drop(end_with("ROLLBACK")).await;
            self.look().await;
        }
    }
}

/// `COMMIT` or `ROLLBACK` that does only that, also when `completion_type` says otherwise.
fn end_with(verb: &str) -> String {
    format!("{verb} AND NO CHAIN NO RELEASE")
}

/// Drops the connection in `slot` when it no longer answers. Whether a tab that `resumed` its
/// session finds it gone, and with it what it carried.
async fn check(slot: &mut Option<Kept>, resumed: bool) -> bool {
    let Some(kept) = slot else {
        return resumed;
    };
    // A route that swallows packets would otherwise keep the tab waiting.
    let alive = tokio::time::timeout(CONNECT_TIMEOUT, kept.look())
        .await
        .unwrap_or(false);
    if !alive {
        *slot = None;
    }
    !alive
}

impl Db {
    pub(super) fn slot(&self, tab: &str) -> Slot {
        Arc::clone(lock(&self.kept).entry(tab.to_owned()).or_default())
    }

    /// The connection in `slot`, opened when there is none or when it no longer answers. `true`:
    /// the one a tab that `resumed` its session had is gone.
    pub(super) async fn open<'a>(
        &self,
        slot: &'a mut Option<Kept>,
        resumed: bool,
    ) -> Result<(&'a mut Kept, bool)> {
        let lost = check(slot, resumed).await;
        let kept = match *slot {
            Some(ref mut kept) => kept,
            None => slot.insert(self.connect_kept().await?),
        };
        Ok((kept, lost))
    }

    /// `open` for a count or an export: a lost connection is an error, since what they read may
    /// have gone with it.
    pub(super) async fn open_to_read<'a>(
        &self,
        slot: &'a mut Option<Kept>,
        resumed: bool,
    ) -> Result<&'a mut Kept> {
        if check(slot, resumed).await {
            return Err(AppError::Connection(LOST.into()));
        }
        Ok(self.open(slot, false).await?.0)
    }

    async fn connect_kept(&self) -> Result<Kept> {
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, Conn::new(self.opts.clone()))
            .await
            .map_err(|_| AppError::Connection("Timed out connecting to MySQL".into()))?
            .map_err(AppError::connection)?;
        Ok(Kept {
            conn,
            database: None,
            temporary: false,
            transaction: false,
        })
    }

    /// Closes the connection kept for `tab`, which rolls back what it had open. A run still on it
    /// finishes first.
    pub fn end_kept(&self, tab: &str) {
        lock(&self.kept).remove(tab);
    }

    /// Closes every connection tabs keep: the connection is being closed, edited or deleted.
    pub fn close(&self) {
        lock(&self.kept).clear();
    }

    /// COMMIT or ROLLBACK on the connection kept for `tab`, once the work on it is done. Whether a
    /// transaction is open afterwards. A Commit that did not commit is an error, and the
    /// transaction is rolled back. A Rollback with no kept connection has nothing to do.
    pub async fn finish_kept(&self, tab: &str, commit: bool) -> Result<bool> {
        let gone = || {
            if commit {
                Err(lost_commit())
            } else {
                Ok(false)
            }
        };
        let slot = lock(&self.kept).get(tab).cloned();
        let Some(slot) = slot else {
            return gone();
        };
        let mut slot = slot.lock().await;
        check(&mut slot, false).await;
        let Some(kept) = slot.as_mut() else {
            return gone();
        };
        if !kept.transaction {
            return Ok(false);
        }
        let verb = if commit { "COMMIT" } else { "ROLLBACK" };
        match kept.conn.query_drop(end_with(verb)).await {
            Ok(()) => {
                let alive = kept.look().await;
                let open = kept.transaction;
                if !alive {
                    *slot = None;
                }
                Ok(open)
            }
            Err(e @ MyError::Server(_)) => {
                let _ = kept.conn.query_drop(end_with("ROLLBACK")).await;
                // What refuses even that (an XA transaction) ends with the connection.
                if !kept.look().await || kept.transaction {
                    *slot = None;
                }
                let e = AppError::query(e);
                Err(if commit {
                    AppError::Query(format!("{e}. The transaction was rolled back"))
                } else {
                    e
                })
            }
            Err(_) => {
                *slot = None;
                if commit {
                    // The server may have committed before its reply was lost.
                    Err(AppError::Connection(
                        "The connection closed during the commit: check whether the changes were \
                         saved"
                            .into(),
                    ))
                } else {
                    Ok(false)
                }
            }
        }
    }
}
