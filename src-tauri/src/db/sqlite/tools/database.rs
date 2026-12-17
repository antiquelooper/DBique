//! SQLite: what the database file holds and how it is laid out, its integrity check, `VACUUM`,
//! `PRAGMA optimize`, and a backup copy by `VACUUM INTO`.

use std::path::Path;

use serde::Serialize;

use crate::db::mysql::exec::Job;
use crate::db::result_export::{part_path, settle_part};
use crate::db::sqlite::{Db, query_error, quote_schema};
use crate::error::{AppError, Result};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInfo {
    pub path: String,
    /// The database file alone, without a `-wal` file beside it.
    pub file_bytes: u64,
    /// The SQLite library DBique opens the file with.
    pub sqlite_version: String,
    pub page_size: i64,
    pub page_count: i64,
    pub freelist_count: i64,
    pub journal_mode: String,
    pub encoding: String,
    pub user_version: i64,
    /// `none`, `full` or `incremental`.
    pub auto_vacuum: String,
    /// The user's objects; SQLite's own `sqlite_…` ones are not counted.
    pub tables: i64,
    pub views: i64,
    pub indexes: i64,
    pub triggers: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    pub path: String,
    pub bytes: u64,
}

/// What `schema` (`main` or an attached database) holds and how its file is laid out.
pub async fn database_info(db: &Db, schema: &str) -> Result<DatabaseInfo> {
    let path = db.file(schema)?.to_string();
    let s = quote_schema(schema);
    db.with(move |c| {
        let int = |pragma: &str| {
            c.query_row(&format!("PRAGMA {s}.{pragma}"), [], |r| r.get::<_, i64>(0))
                .map_err(query_error)
        };
        let text = |sql: &str| {
            c.query_row(sql, [], |r| r.get::<_, String>(0))
                .map_err(query_error)
        };
        let (tables, views, indexes, triggers) = c
            .query_row(
                &format!(
                    "SELECT count(*) FILTER (WHERE type = 'table'), \
                        count(*) FILTER (WHERE type = 'view'), \
                        count(*) FILTER (WHERE type = 'index'), \
                        count(*) FILTER (WHERE type = 'trigger') \
                 FROM {s}.sqlite_schema WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\'"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(query_error)?;
        let auto_vacuum = match int("auto_vacuum")? {
            0 => "none",
            1 => "full",
            _ => "incremental",
        };
        let file_bytes = std::fs::metadata(&path)
            .map_err(|e| AppError::Internal(format!("Cannot read the size of {path}: {e}")))?
            .len();
        Ok(DatabaseInfo {
            file_bytes,
            sqlite_version: text("SELECT sqlite_version()")?,
            page_size: int("page_size")?,
            page_count: int("page_count")?,
            freelist_count: int("freelist_count")?,
            journal_mode: text(&format!("PRAGMA {s}.journal_mode"))?,
            // One for the whole connection: SQLite attaches only files of its own encoding.
            encoding: text("PRAGMA encoding")?,
            user_version: int("user_version")?,
            auto_vacuum: auto_vacuum.into(),
            tables,
            views,
            indexes,
            triggers,
            path,
        })
    })
    .await
}

/// `PRAGMA integrity_check` of `schema`: `["ok"]`, or the problems it found (SQLite stops at
/// 100). Reads only.
pub async fn integrity_check(db: &Db, schema: &str, job: &Job) -> Result<Vec<String>> {
    let sql = format!("PRAGMA {}.integrity_check", quote_schema(schema));
    run(db, job, move |c| {
        let mut stmt = c.prepare(&sql).map_err(query_error)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(query_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(query_error)
    })
    .await
}

/// `VACUUM` of `schema`: rebuilds its file without its free pages. A cancelled one leaves the
/// file as it was.
pub async fn vacuum(db: &Db, schema: &str, job: &Job) -> Result<()> {
    let sql = format!("VACUUM {}", quote_schema(schema));
    run(db, job, move |c| c.execute_batch(&sql).map_err(query_error)).await
}

/// `PRAGMA optimize` of `schema` over every table, not only the ones this connection used: each
/// operation opens a new connection, which has used none.
pub async fn optimize(db: &Db, schema: &str, job: &Job) -> Result<()> {
    let sql = format!("PRAGMA {}.optimize(0x10002)", quote_schema(schema));
    run(db, job, move |c| c.execute_batch(&sql).map_err(query_error)).await
}

/// `<name>-backup.<ext>` for the save dialog, after the file of `schema`.
pub fn backup_file_name(db: &Db, schema: &str) -> Result<String> {
    let file = Path::new(db.file(schema)?);
    let stem = file
        .file_stem()
        .map_or("database".into(), |s| s.to_string_lossy());
    Ok(match file.extension() {
        Some(ext) => format!("{stem}-backup.{}", ext.to_string_lossy()),
        None => format!("{stem}-backup"),
    })
}

/// Copies the file of `schema` to `path` by `VACUUM INTO`, one consistent point in time even
/// while another program writes to it. Read-only connections can do it too. The copy is written
/// to a part file beside `path` and renamed over it when complete, so a cancelled or failed backup
/// leaves an existing file at `path` as it was.
pub async fn backup(db: &Db, schema: &str, path: &Path, job: &Job) -> Result<BackupReport> {
    db.file(schema)?;
    // Renaming over a file the connection opens would replace it under any program writing to it.
    if let Ok(b) = std::fs::canonicalize(path)
        && db
            .schemas()
            .filter_map(|s| db.file(s).ok())
            .any(|f| std::fs::canonicalize(f).is_ok_and(|a| a == b))
    {
        return Err(AppError::Invalid(
            "Choose another file: a backup cannot replace a database of this connection".into(),
        ));
    }
    // SQLite would replay a leftover WAL or rollback journal over the fresh copy when it opens it.
    for suffix in ["-wal", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if Path::new(&side).exists() {
            return Err(AppError::Invalid(format!(
                "Choose another file: another program has {} open or it was not closed cleanly (a {suffix} file is beside it)",
                path.display()
            )));
        }
    }
    let tmp = part_path(path);
    let into = tmp
        .to_str()
        .ok_or_else(|| AppError::Invalid(format!("Cannot write to {}", path.display())))?
        .to_string();
    let sql = format!("VACUUM {} INTO ?1", quote_schema(schema));
    let ran = run(db, job, move |c| {
        // `VACUUM INTO` refuses a file that is not empty, such as a part file a crash left.
        let _ = std::fs::remove_file(&into);
        c.execute(&sql, [&into]).map(drop).map_err(query_error)
    })
    .await;
    let ran = job.finish(ran, "The file was not written.");
    settle_part(&tmp, path, ran).await?;
    let bytes = tokio::fs::metadata(path)
        .await
        .map_err(AppError::internal)?
        .len();
    Ok(BackupReport {
        path: path.display().to_string(),
        bytes,
    })
}

/// Runs `work` on a connection of its own that `job` can interrupt. A run cancelled before the
/// file opened does not start, and an interrupted one fails as "Cancelled".
async fn run<T: Send + 'static>(
    db: &Db,
    job: &Job,
    work: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let job = job.clone();
    db.with(move |c| {
        job.on_sqlite(c);
        job.check()?;
        work(c).or_else(|e| {
            job.check()?;
            Err(e)
        })
    })
    .await
}
