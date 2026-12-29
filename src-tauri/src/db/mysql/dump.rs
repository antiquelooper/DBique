//! MySQL dump and schema DDL; running a dump file is `restore`
//!. A dump is plain SQL text, so the `mysql` client loads it as well as `restore`
//! does.

pub mod restore;
mod routines;
pub(super) mod splitter;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{Column, Conn, Pool, Row, Value};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncWriteExt, BufWriter};

use self::routines::Kind;
use super::exec::Job;
use super::tools::fresh_stats;
use super::tools::sync::unqualify;
use super::{
    ColumnKind, column_kind, exec_rows, get_conn, kill_query, query_row, quote_ident, use_db,
};
use crate::db::elapsed_ms;
use crate::db::result_export::{WRITE_BUFFER, part_path, settle_part};
use crate::error::{AppError, Result};

use self::restore::{RestoreOptions, RestoreReport};

/// One multi-row INSERT is closed once it reaches about this many bytes.
const INSERT_TARGET: usize = 1 << 20;
/// Tables and views `schema_ddl` includes at most.
pub const SCHEMA_OBJECT_LIMIT: usize = 2000;

/// TIMESTAMP values are read in UTC (`UTC_SESSION` on the reading connection) and loaded back in
/// UTC (`UTC_HEADER` … `UTC_FOOTER` in the file), so a server in another zone does not shift them;
/// what `mysqldump` does.
pub(super) const UTC_SESSION: &str = "SET SESSION time_zone = '+00:00'";
pub(super) const UTC_HEADER: &str = "/*!40103 SET @OLD_TIME_ZONE=@@TIME_ZONE */;\n\
    /*!40103 SET TIME_ZONE='+00:00' */;\n";
pub(super) const UTC_FOOTER: &str = "/*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */;\n";

/// `NO_AUTO_VALUE_ON_ZERO` keeps a 0 in an AUTO_INCREMENT column as 0, and dropping the strict
/// modes lets zero dates load; both are what `mysqldump` does.
pub(super) const HEADER: &str = "SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO';\n\
    SET FOREIGN_KEY_CHECKS=0;\n\n";
pub(super) const FOOTER: &str = "SET FOREIGN_KEY_CHECKS=1;\nSET SQL_MODE=@OLD_SQL_MODE;\n";

/// What a dump holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DumpContent {
    /// Structure and rows.
    Both,
    Structure,
    Data,
}

/// The statement the rows are written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InsertMode {
    Insert,
    Ignore,
    Replace,
}

impl InsertMode {
    fn verb(self) -> &'static str {
        match self {
            Self::Insert => "INSERT INTO",
            Self::Ignore => "INSERT IGNORE INTO",
            Self::Replace => "REPLACE INTO",
        }
    }
}

/// The options of the Dump dialog. `Default` is what the dialog starts with.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpOptions {
    pub content: DumpContent,
    /// Only these base tables (and the triggers on them); `None` is every table, the views and
    /// the sequences.
    pub tables: Option<Vec<String>>,
    /// `DROP … IF EXISTS` before each object; rows alone have nothing to drop.
    pub drop_objects: bool,
    /// `CREATE DATABASE IF NOT EXISTS` and `USE` first.
    pub create_database: bool,
    pub triggers: bool,
    /// Procedures and functions.
    pub routines: bool,
    pub events: bool,
    pub insert: InsertMode,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            content: DumpContent::Both,
            tables: None,
            drop_objects: true,
            create_database: false,
            triggers: true,
            routines: true,
            events: false,
            insert: InsertMode::Insert,
        }
    }
}

impl DumpOptions {
    fn structure(&self) -> bool {
        self.content != DumpContent::Data
    }

    fn data(&self) -> bool {
        self.content != DumpContent::Structure
    }

    /// Checked before the save dialog opens, so a hopeless request does not ask for a file.
    pub fn validate(&self) -> Result<()> {
        match &self.tables {
            Some(tables) if tables.is_empty() => {
                Err(AppError::Invalid("Select at least one table".into()))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpReport {
    pub path: String,
    pub tables: u64,
    pub views: u64,
    /// MariaDB only.
    pub sequences: u64,
    pub triggers: u64,
    /// Procedures and functions.
    pub routines: u64,
    pub events: u64,
    pub rows: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

/// A base table in the dump dialog's list; `rows` and `bytes` are the server's estimates.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpTable {
    pub name: String,
    /// Keeps a history the dump leaves out (MariaDB only).
    pub versioned: bool,
    pub rows: u64,
    pub bytes: u64,
}

/// What a database holds, for the dump dialog.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpPlan {
    pub tables: Vec<DumpTable>,
    pub views: u64,
    pub triggers: u64,
    /// Procedures and functions.
    pub routines: u64,
    pub events: u64,
}

/// `<database>-<YYYYMMDD-HHMMSS>.sql` for the save dialog. The stamp is UTC.
/// ponytail: UTC because std has no local time; a time-zone crate would fix it.
pub fn dump_file_name(db: &str) -> String {
    format!("{}-{}.sql", file_safe(db), utc_stamp(now_secs()))
}

/// Database names may hold characters a file name cannot.
pub(crate) fn file_safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect()
}

fn utc_stamp(secs: u64) -> String {
    let (y, m, d) = civil_from_days(i64::try_from(secs / 86_400).unwrap_or(0));
    let day_secs = secs % 86_400;
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        day_secs / 3600,
        day_secs % 3600 / 60,
        day_secs % 60
    )
}

/// Days since 1970-01-01 to (year, month, day), by Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

type PickList = Vec<(String, PathBuf)>;

/// Files the user picked, by token. The frontend only ever holds the token, so it cannot make
/// the backend read or run a path of its choosing.
pub(crate) struct Picks(Mutex<PickList>);

impl Picks {
    /// Picks remembered at once; the oldest is forgotten first.
    const MAX: usize = 8;

    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(crate) fn remember(&self, path: PathBuf) -> Result<String> {
        let token = uuid::Uuid::new_v4().to_string();
        let mut picks = self.lock()?;
        picks.push((token.clone(), path));
        if picks.len() > Self::MAX {
            picks.remove(0);
        }
        Ok(token)
    }

    /// The path behind `token`, which stays remembered.
    pub(super) fn recall(&self, token: &str) -> Result<PathBuf> {
        let picks = self.lock()?;
        Ok(picks[Self::position(&picks, token)?].1.clone())
    }

    /// The path behind `token`, forgotten: a token works once.
    pub(crate) fn take(&self, token: &str) -> Result<PathBuf> {
        let mut picks = self.lock()?;
        let at = Self::position(&picks, token)?;
        Ok(picks.remove(at).1)
    }

    fn lock(&self) -> Result<MutexGuard<'_, PickList>> {
        self.0
            .lock()
            .map_err(|_| AppError::Internal("The picked files are unavailable".into()))
    }

    fn position(picks: &PickList, token: &str) -> Result<usize> {
        picks.iter().position(|(t, _)| t == token).ok_or_else(|| {
            AppError::NotFound("The file is no longer selected; pick it again".into())
        })
    }
}

/// `TABLE_TYPE` of a MariaDB table that keeps its old rows. A dump holds only the current ones.
const VERSIONED: &str = "SYSTEM VERSIONED";

/// What `information_schema.TABLES` lists of a database, each kind in name order.
#[derive(Default)]
struct Names {
    /// MariaDB only.
    sequences: Vec<String>,
    tables: Vec<String>,
    /// Which of `tables` are system-versioned (MariaDB only).
    versioned: HashSet<String>,
    views: Vec<String>,
}

async fn list_names(c: &mut Conn, db: &str) -> Result<Names> {
    let rows: Vec<(String, String)> = exec_rows(
        c,
        "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        (db,),
    )
    .await?;
    let mut names = Names::default();
    for (name, kind) in rows {
        match kind.as_str() {
            "VIEW" => names.views.push(name),
            "SEQUENCE" => names.sequences.push(name),
            VERSIONED => {
                names.versioned.insert(name.clone());
                names.tables.push(name);
            }
            _ => names.tables.push(name),
        }
    }
    Ok(names)
}

/// The statement text of `SHOW CREATE TABLE`, `SHOW CREATE VIEW` or `SHOW CREATE SEQUENCE`.
pub(super) async fn show_create(c: &mut Conn, kind: &str, db: &str, name: &str) -> Result<String> {
    let row = query_row::<Row>(
        c,
        format!(
            "SHOW CREATE {kind} {}.{}",
            quote_ident(db),
            quote_ident(name)
        ),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("{name} does not exist")))?;
    // Column 1 is `Create Table` / `Create View`.
    row.get_opt::<String, _>(1)
        .and_then(|text| text.ok())
        .ok_or_else(|| AppError::query(format!("SHOW CREATE {kind} {name} returned no statement")))
}

/// The columns of `table` as (column list, SELECT list). A row INSERT cannot set generated
/// columns (the server refuses explicit values), so they are in only with `generated`; invisible
/// ones are always in (`SELECT *` skips them).
pub(super) async fn column_lists(
    c: &mut Conn,
    db: &str,
    table: &str,
    generated: bool,
) -> Result<(String, String)> {
    let columns: Vec<(String, String)> = exec_rows(
        c,
        format!(
            "SELECT COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? {}ORDER BY ORDINAL_POSITION",
            if generated {
                ""
            } else {
                "AND COALESCE(GENERATION_EXPRESSION, '') = '' "
            }
        ),
        (db, table),
    )
    .await?;
    Ok(select_lists(&columns))
}

/// The text protocol prints a FLOAT with 6 digits, which would change the value; as a DOUBLE it
/// prints exactly what the FLOAT holds, and loading that into the FLOAT column gives it back. The
/// alias keeps the column's name for the header of an export.
fn select_lists(columns: &[(String, String)]) -> (String, String) {
    let names: Vec<String> = columns.iter().map(|(name, _)| quote_ident(name)).collect();
    let selects: Vec<String> = columns
        .iter()
        .zip(&names)
        .map(|((_, ty), name)| {
            if ty.eq_ignore_ascii_case("float") {
                format!("{name} + 0e0 AS {name}")
            } else {
                name.clone()
            }
        })
        .collect();
    (names.join(","), selects.join(","))
}

/// Writes `database` to `path` as SQL with the default options. A failure leaves any earlier
/// file at `path` untouched.
pub async fn dump(pool: &Pool, db: &str, path: &Path) -> Result<DumpReport> {
    dump_with(pool, db, path, &DumpOptions::default(), &Job::default()).await
}

/// Runs the SQL file at `path` in `db` with the default restore options (the first failing
/// statement stops it; `USE` and `CREATE DATABASE` statements in the file are skipped).
pub async fn restore(pool: &Pool, db: &str, path: &Path) -> Result<RestoreReport> {
    restore::restore_with(pool, db, path, &RestoreOptions::default(), &Job::default()).await
}

/// (name, type, estimated rows, data bytes, index bytes) of a table or view; the estimates are
/// NULL for views.
type TableRow = (String, String, Option<u64>, Option<u64>, Option<u64>);

/// Tables and views of `database` with the server's size estimates, for the dump dialog.
pub async fn dump_plan(pool: &Pool, db: &str) -> Result<DumpPlan> {
    let mut c = get_conn(pool).await?;
    use_db(&mut c, Some(db)).await?;
    fresh_stats(&mut c).await;
    let rows: Vec<TableRow> = exec_rows(
        &mut c,
        "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH \
         FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        (db,),
    )
    .await?;
    let views = rows.iter().filter(|row| row.1 == "VIEW").count() as u64;
    let tables = rows
        .into_iter()
        .filter(|row| !matches!(row.1.as_str(), "VIEW" | "SEQUENCE"))
        .map(|(name, kind, rows, data, index)| DumpTable {
            name,
            versioned: kind == VERSIONED,
            rows: rows.unwrap_or(0),
            bytes: data.unwrap_or(0) + index.unwrap_or(0),
        })
        .collect();
    Ok(DumpPlan {
        tables,
        views,
        triggers: routines::triggers(&mut c, db).await?.len() as u64,
        routines: routines::procedures(&mut c, db).await?.len() as u64,
        events: routines::events(&mut c, db).await?.len() as u64,
    })
}

/// Writes `database` to `path` as SQL. A failure leaves any earlier file at `path` untouched.
/// Cancelling `job` stops it the same way.
pub async fn dump_with(
    pool: &Pool,
    db: &str,
    path: &Path,
    options: &DumpOptions,
    job: &Job,
) -> Result<DumpReport> {
    options.validate()?;
    let started = Instant::now();
    let mut c = get_conn(pool).await?;
    job.on(pool, &c);
    // Before the file exists: a wrong database name must not truncate the user's file. Selecting
    // the database also makes SHOW CREATE VIEW leave out its name, so the dump loads into any
    // database.
    use_db(&mut c, Some(db)).await?;
    let outcome = dump_to(&mut c, db, path, options, job).await;
    if outcome.is_err() {
        // A failed write leaves the table's rows unread; the ROLLBACK below would read every one
        // of them first. Stopping the statement ends that read at once, and the next statement
        // on `c` only reports how the killed one ended, so a no-op takes that.
        let _ = kill_query(pool, c.id()).await;
        let _ = c.query_drop("DO 0").await;
    }
    // Ends the snapshot even if the pool does not reset the connection; an open transaction
    // would keep metadata locks that block other sessions' DDL.
    let _ = c.query_drop("ROLLBACK").await;
    let mut report = job.finish(outcome, NOT_WRITTEN)?;
    report.path = path.display().to_string();
    report.bytes = tokio::fs::metadata(path).await.map_or(0, |m| m.len());
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

/// What a cancelled dump or export left: the part file is removed and an earlier file is kept.
pub(crate) const NOT_WRITTEN: &str = "The file was not written.";

async fn dump_to(
    c: &mut Conn,
    db: &str,
    path: &Path,
    options: &DumpOptions,
    job: &Job,
) -> Result<DumpReport> {
    // One consistent view of every table without locking them (InnoDB), with TIMESTAMPs in the
    // UTC the header loads them in.
    for setup in [
        UTC_SESSION,
        "SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ",
        "START TRANSACTION WITH CONSISTENT SNAPSHOT",
    ] {
        c.query_drop(setup).await.map_err(AppError::query)?;
    }
    // Before the file exists, so a table that is gone does not truncate the user's file either.
    let plan = select_objects(list_names(c, db).await?, options)?;
    job.check()?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    // Written beside the target and renamed when complete, so a failure keeps the previous backup.
    let outcome = write_dump(c, db, options, &plan, w, job).await;
    settle_part(&tmp, path, outcome).await
}

/// What a dump writes, resolved against what the database holds. Views come only with structure
/// and every table, sequences only with every table.
fn select_objects(mut names: Names, options: &DumpOptions) -> Result<Names> {
    let Some(wanted) = &options.tables else {
        if !options.structure() {
            names.views.clear();
        }
        return Ok(names);
    };
    let wanted: HashSet<&str> = wanted.iter().map(String::as_str).collect();
    let tables: Vec<String> = names
        .tables
        .into_iter()
        .filter(|table| wanted.contains(table.as_str()))
        .collect();
    if tables.len() < wanted.len() {
        let missing = wanted
            .into_iter()
            .find(|name| !tables.iter().any(|table| table == name))
            .unwrap_or_default();
        return Err(AppError::NotFound(format!(
            "Table {missing} does not exist; choose the tables again"
        )));
    }
    Ok(Names {
        tables,
        versioned: names.versioned,
        ..Names::default()
    })
}

/// `CREATE DATABASE IF NOT EXISTS` with the database's character set, then `USE`.
async fn database_header(c: &mut Conn, db: &str) -> Result<String> {
    let row = query_row::<Row>(c, format!("SHOW CREATE DATABASE {}", quote_ident(db)))
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Database {db} not found")))?;
    let statement = row
        .get_opt::<String, _>(1)
        .and_then(|text| text.ok())
        .ok_or_else(|| AppError::query("SHOW CREATE DATABASE returned no statement"))?;
    Ok(create_database_header(&statement, db))
}

fn create_database_header(statement: &str, db: &str) -> String {
    let rest = statement
        .strip_prefix("CREATE DATABASE ")
        .unwrap_or(statement);
    format!(
        "CREATE DATABASE IF NOT EXISTS {rest};\nUSE {};\n\n",
        quote_ident(db)
    )
}

/// Takes the writer by value so the file is closed (and renamable) when this returns.
async fn write_dump(
    c: &mut Conn,
    db: &str,
    options: &DumpOptions,
    plan: &Names,
    mut w: BufWriter<File>,
    job: &Job,
) -> Result<DumpReport> {
    let mut report = DumpReport {
        tables: plan.tables.len() as u64,
        views: plan.views.len() as u64,
        sequences: plan.sequences.len() as u64,
        ..DumpReport::default()
    };
    put(
        &mut w,
        format!(
            "-- DBique dump {} UTC\nSET NAMES utf8mb4;\n{UTC_HEADER}{HEADER}",
            utc_stamp(now_secs())
        ),
    )
    .await?;
    if options.create_database {
        put(&mut w, database_header(c, db).await?).await?;
    }
    // Before the tables: a column default may take its value from one.
    for sequence in &plan.sequences {
        dump_sequence(c, db, sequence, options, &mut w).await?;
    }
    for table in &plan.tables {
        // `KILL QUERY` stops the table being read; this stops a cancel that came between two.
        job.check()?;
        if options.data() && plan.versioned.contains(table) {
            put(
                &mut w,
                "-- System-versioned: this file has the current rows only, not their history.\n",
            )
            .await?;
        }
        report.rows += dump_table(c, db, table, options, &mut w).await?;
    }
    if options.structure() {
        // Functions before views (a view may call one); triggers after the rows, so loading them
        // does not fire them; events last.
        if options.routines {
            for (kind, name) in routines::procedures(c, db).await? {
                put(
                    &mut w,
                    routines::definition(c, db, kind, &name, options.drop_objects).await?,
                )
                .await?;
                report.routines += 1;
            }
        }
        write_views(c, db, &plan.views, options, &mut w).await?;
        if options.triggers {
            let dumped: HashSet<&str> = plan.tables.iter().map(String::as_str).collect();
            for (name, table) in routines::triggers(c, db).await? {
                if !dumped.contains(table.as_str()) {
                    continue;
                }
                let text =
                    routines::definition(c, db, Kind::Trigger, &name, options.drop_objects).await?;
                put(&mut w, text).await?;
                report.triggers += 1;
            }
        }
        if options.events {
            for name in routines::events(c, db).await? {
                let text =
                    routines::definition(c, db, Kind::Event, &name, options.drop_objects).await?;
                put(&mut w, text).await?;
                report.events += 1;
            }
        }
    }
    put(&mut w, UTC_FOOTER).await?;
    put(&mut w, FOOTER).await?;
    w.flush().await.map_err(write_error)?;
    Ok(report)
}

/// Views in creation order, each with its `DROP` when asked for.
async fn write_views(
    c: &mut Conn,
    db: &str,
    views: &[String],
    options: &DumpOptions,
    w: &mut BufWriter<File>,
) -> Result<()> {
    let mut definitions = Vec::with_capacity(views.len());
    for view in views {
        let ddl = strip_definer(&show_create(c, "VIEW", db, view).await?);
        definitions.push((view.clone(), ddl));
    }
    let uses = if definitions.len() > 1 {
        view_dependencies(c, db, &definitions).await?
    } else {
        Vec::new()
    };
    for (view, ddl) in order_views(definitions, &uses) {
        let drop = if options.drop_objects {
            format!("DROP VIEW IF EXISTS {};\n", quote_ident(&view))
        } else {
            String::new()
        };
        put(w, format!("{drop}{ddl};\n\n")).await?;
    }
    Ok(())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn write_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the file: {e}"))
}

pub(crate) async fn put(w: &mut BufWriter<File>, data: impl AsRef<[u8]>) -> Result<()> {
    w.write_all(data.as_ref()).await.map_err(write_error)
}

/// What `dump_table` writes before the rows: the `DROP` when asked for, then the `CREATE`. A
/// table dumped without rows starts at 1 again, so its AUTO_INCREMENT counter is left out.
fn table_ddl(table: &str, create: &str, options: &DumpOptions) -> String {
    let drop = if options.drop_objects {
        format!("DROP TABLE IF EXISTS {};\n", quote_ident(table))
    } else {
        String::new()
    };
    if options.data() {
        format!("{drop}{create};\n\n")
    } else {
        format!("{drop}{};\n\n", strip_auto_increment(create))
    }
}

/// A sequence with the structure, and where it stands with the data, as `mariadb-dump` writes it.
async fn dump_sequence(
    c: &mut Conn,
    db: &str,
    sequence: &str,
    options: &DumpOptions,
    w: &mut BufWriter<File>,
) -> Result<()> {
    let name = quote_ident(sequence);
    let mut text = String::new();
    if options.structure() {
        if options.drop_objects {
            text = format!("DROP SEQUENCE IF EXISTS {name};\n");
        }
        text += &show_create(c, "SEQUENCE", db, sequence).await?;
        text += ";\n";
    }
    if options.data() {
        let from = format!(
            "SELECT next_not_cached_value FROM {}.{name}",
            quote_ident(db)
        );
        if let Some(next) = query_row::<String>(c, from).await? {
            text += &format!("DO SETVAL({name}, {next}, 0);\n");
        }
    }
    put(w, text + "\n").await
}

/// Drop, create and rows of one table, as the options say, streamed; returns the row count.
async fn dump_table(
    c: &mut Conn,
    db: &str,
    table: &str,
    options: &DumpOptions,
    w: &mut BufWriter<File>,
) -> Result<u64> {
    if options.structure() {
        let create = unqualify(&show_create(c, "TABLE", db, table).await?, db);
        put(w, table_ddl(table, &create, options)).await?;
    }
    if options.data() {
        dump_rows_with(c, db, table, options.insert, w).await
    } else {
        Ok(0)
    }
}

/// The rows of one table as multi-row INSERTs, streamed; returns the row count. Also the SQL
/// export of the table tools.
pub(super) async fn dump_rows(
    c: &mut Conn,
    db: &str,
    table: &str,
    w: &mut BufWriter<File>,
) -> Result<u64> {
    dump_rows_with(c, db, table, InsertMode::Insert, w).await
}

async fn dump_rows_with(
    c: &mut Conn,
    db: &str,
    table: &str,
    mode: InsertMode,
    w: &mut BufWriter<File>,
) -> Result<u64> {
    let name = quote_ident(table);
    let (columns, selects) = column_lists(c, db, table, false).await?;
    let head = format!("{} {name} ({columns}) VALUES\n", mode.verb());
    let mut result = c
        .query_iter(format!("SELECT {selects} FROM {}.{name}", quote_ident(db)))
        .await
        .map_err(AppError::query)?;
    let cols = result.columns().unwrap_or_default();
    let mut rows = 0;
    // Bytes in the INSERT being written; 0 means none is open.
    let mut open = 0;
    let mut buf = Vec::new();
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        buf.clear();
        buf.extend_from_slice(if open == 0 { head.as_bytes() } else { b",\n" });
        buf.push(b'(');
        for (i, col) in cols.iter().enumerate() {
            if i > 0 {
                buf.push(b',');
            }
            push_cell(&mut buf, col, row.as_ref(i));
        }
        buf.push(b')');
        open += buf.len();
        rows += 1;
        if open >= INSERT_TARGET {
            buf.extend_from_slice(b";\n");
            open = 0;
        }
        put(w, &buf).await?;
    }
    if open > 0 {
        put(w, ";\n").await?;
    }
    put(w, "\n").await?;
    Ok(rows)
}

/// Appends a cell as a SQL literal. The text protocol only yields bytes and NULL.
fn push_cell(out: &mut Vec<u8>, col: &Column, value: Option<&Value>) {
    match value {
        None | Some(Value::NULL) => out.extend_from_slice(b"NULL"),
        Some(Value::Bytes(bytes)) => {
            push_literal(out, col.column_type(), col.character_set(), bytes);
        }
        Some(other) => out.extend_from_slice(other.as_sql(false).as_bytes()),
    }
}

/// Numbers as they are, binary strings and bits as `X'hex'`, everything else a quoted string.
fn push_literal(out: &mut Vec<u8>, ty: ColumnType, charset: u16, bytes: &[u8]) {
    match column_kind(ty, charset) {
        ColumnKind::Number => out.extend_from_slice(bytes),
        ColumnKind::Binary => push_hex(out, bytes),
        ColumnKind::Text => push_quoted(out, bytes),
    }
}

fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    out.extend_from_slice(b"X'");
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)]);
        out.push(DIGITS[usize::from(b & 0xf)]);
    }
    out.push(b'\'');
}

/// A single-quoted string with the backslash escapes MySQL reads back verbatim.
pub(super) fn push_quoted(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'\'');
    for &b in bytes {
        match b {
            0 => out.extend_from_slice(b"\\0"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            0x1a => out.extend_from_slice(b"\\Z"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\'' => out.extend_from_slice(b"\\'"),
            _ => out.push(b),
        }
    }
    out.push(b'\'');
}

/// Removes ` DEFINER=user@host` from a `SHOW CREATE` statement of a view, trigger, routine or
/// event, so the object is created by whoever loads the dump. Only the statement head is touched:
/// the clause sits right after `CREATE` (after a view's `ALGORITHM=` option), never in the body.
pub(super) fn strip_definer(ddl: &str) -> String {
    const CLAUSE: &str = " DEFINER=";
    if !ddl.starts_with("CREATE ") {
        return ddl.to_string();
    }
    let mut start = "CREATE".len();
    if ddl[start..].starts_with(" ALGORITHM=") {
        start = ddl[start + 1..]
            .find(' ')
            .map_or(ddl.len(), |n| start + 1 + n);
    }
    if !ddl[start..].starts_with(CLAUSE) {
        return ddl.to_string();
    }
    let mut end = skip_name(ddl, start + CLAUSE.len());
    if ddl[end..].starts_with('@') {
        end = skip_name(ddl, end + 1);
    }
    format!("{}{}", &ddl[..start], &ddl[end..])
}

/// End of the quoted or bare user/host name starting at `from`.
fn skip_name(s: &str, from: usize) -> usize {
    let bytes = s.as_bytes();
    let Some(&quote @ (b'`' | b'\'' | b'"')) = bytes.get(from) else {
        return s[from..].find([' ', '@']).map_or(s.len(), |n| from + n);
    };
    let mut i = from + 1;
    while i < bytes.len() {
        if bytes[i] == quote {
            if bytes.get(i + 1) != Some(&quote) {
                return i + 1;
            }
            i += 1; // A doubled quote is part of the name.
        }
        i += 1;
    }
    s.len()
}

/// Removes the ` AUTO_INCREMENT=<n>` table option, so differing row counts do not look like
/// differing structure. Only the option line after the closing `)` is searched, and not past a
/// table COMMENT, which may say anything.
pub(super) fn strip_auto_increment(ddl: &str) -> String {
    let Some(close) = ddl.rfind("\n) ") else {
        return ddl.to_string();
    };
    let line_end = ddl[close + 1..]
        .find('\n')
        .map_or(ddl.len(), |n| close + 1 + n);
    let options_end = ddl[close..line_end]
        .find(" COMMENT='")
        .map_or(line_end, |n| close + n);
    const OPTION: &str = " AUTO_INCREMENT=";
    let Some(at) = ddl[close..options_end].find(OPTION).map(|n| close + n) else {
        return ddl.to_string();
    };
    let digits = ddl[at + OPTION.len()..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    format!("{}{}", &ddl[..at], &ddl[at + OPTION.len() + digits..])
}

/// (view, table or view it selects from) pairs inside `db`. `VIEW_TABLE_USAGE` exists from MySQL
/// 8.0.13; without it (older servers, MariaDB) the pairs are read off the `CREATE VIEW` texts of
/// `views` (name, statement) instead.
pub(super) async fn view_dependencies(
    c: &mut Conn,
    db: &str,
    views: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    let has_usage: Option<u64> = query_row(
        c,
        "SELECT COUNT(*) FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = 'information_schema' AND TABLE_NAME = 'VIEW_TABLE_USAGE'",
    )
    .await?;
    if has_usage.unwrap_or(0) == 0 {
        return Ok(text_dependencies(views));
    }
    exec_rows(
        c,
        "SELECT VIEW_NAME, TABLE_NAME FROM information_schema.VIEW_TABLE_USAGE \
         WHERE VIEW_SCHEMA = ? AND TABLE_SCHEMA = ?",
        (db, db),
    )
    .await
}

/// The views whose `CREATE VIEW` text names another of `views` as a quoted identifier. A column
/// that happens to share a view's name adds a pair too, which only moves a view later.
fn text_dependencies(views: &[(String, String)]) -> Vec<(String, String)> {
    let mut uses = Vec::new();
    for (view, ddl) in views {
        // The statement's own head names the view itself, and nothing else before `AS`.
        let body = ddl
            .split_once(" AS ")
            .map_or(ddl.as_str(), |(_, body)| body);
        for (other, _) in views.iter().filter(|(other, _)| other != view) {
            if body.contains(&quote_ident(other)) {
                uses.push((view.clone(), other.clone()));
            }
        }
    }
    uses
}

/// Views in creation order: one that selects from another view comes after it (the server
/// checks that on CREATE VIEW), otherwise name order is kept. `uses` as `view_dependencies`.
/// ponytail: quadratic in the view count; a real dependency sort if thousands of views matter.
pub(super) fn order_views(
    views: Vec<(String, String)>,
    uses: &[(String, String)],
) -> Vec<(String, String)> {
    let mut rest = views;
    let mut ordered = Vec::with_capacity(rest.len());
    while !rest.is_empty() {
        let at = rest
            .iter()
            .position(|(name, _)| {
                !uses.iter().any(|(view, source)| {
                    view == name && rest.iter().any(|(other, _)| other == source)
                })
            })
            .unwrap_or(0);
        ordered.push(rest.remove(at));
    }
    ordered
}

/// The text of `schema_ddl` and how much of the database it shows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDdl {
    pub ddl: String,
    /// Tables and views in `ddl`.
    pub shown: usize,
    /// Tables and views the database has (or of the one asked for); more than `shown` when the
    /// limit cut the list.
    pub total: usize,
}

/// `CREATE` statements of all sequences, all tables, then all views (or just `table`, one of
/// them), each in name order and terminated by `;`, for comparing two databases: no
/// AUTO_INCREMENT counter, no view DEFINER. Capped at `SCHEMA_OBJECT_LIMIT` objects; `shown` and
/// `total` say when it is.
pub async fn schema_ddl(pool: &Pool, db: &str, table: Option<&str>) -> Result<SchemaDdl> {
    let mut c = get_conn(pool).await?;
    use_db(&mut c, Some(db)).await?;
    let names = list_names(&mut c, db).await?;
    let mut views = names.views;
    let mut tables: Vec<(&str, String)> = names
        .sequences
        .into_iter()
        .map(|name| ("SEQUENCE", name))
        .chain(names.tables.into_iter().map(|name| ("TABLE", name)))
        .collect();
    if let Some(only) = table {
        tables.retain(|(_, t)| t == only);
        views.retain(|v| v == only);
        if tables.is_empty() && views.is_empty() {
            return Err(AppError::NotFound(format!("{db}.{only} not found")));
        }
    }
    let total = tables.len() + views.len();
    let (table_count, view_count) = within_limit(tables.len(), views.len(), SCHEMA_OBJECT_LIMIT);
    let mut statements = Vec::new();
    for (kind, name) in tables.iter().take(table_count) {
        let ddl = show_create(&mut c, kind, db, name).await?;
        statements.push(strip_auto_increment(&unqualify(&ddl, db)));
    }
    for view in views.iter().take(view_count) {
        let ddl = show_create(&mut c, "VIEW", db, view).await?;
        statements.push(strip_definer(&ddl));
    }
    Ok(SchemaDdl {
        ddl: schema_text(&statements),
        shown: statements.len(),
        total,
    })
}

/// How many tables and then how many views fit under `limit` objects; tables come first.
fn within_limit(tables: usize, views: usize, limit: usize) -> (usize, usize) {
    let tables = tables.min(limit);
    (tables, views.min(limit - tables))
}

/// `statements` terminated by `;` and separated by a blank line.
fn schema_text(statements: &[String]) -> String {
    let mut text = statements.join(";\n\n");
    if !statements.is_empty() {
        text.push(';');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::BINARY_CHARSET;
    use super::*;
    use ColumnType::*;

    const UTF8MB4: u16 = 255;

    fn literal(ty: ColumnType, charset: u16, bytes: &[u8]) -> String {
        let mut out = Vec::new();
        push_literal(&mut out, ty, charset, bytes);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn quotes_strings_with_mysql_escapes() {
        assert_eq!(
            literal(
                MYSQL_TYPE_VAR_STRING,
                UTF8MB4,
                "a'b\\c\0\n\r\x1a\"d 한".as_bytes()
            ),
            "'a\\'b\\\\c\\0\\n\\r\\Z\"d 한'"
        );
        assert_eq!(literal(MYSQL_TYPE_BLOB, UTF8MB4, b"text"), "'text'");
        assert_eq!(literal(MYSQL_TYPE_VAR_STRING, UTF8MB4, b""), "''");
    }

    #[test]
    fn writes_binary_as_hex_and_numbers_as_is() {
        assert_eq!(
            literal(MYSQL_TYPE_BLOB, BINARY_CHARSET, &[0xde, 0xad, 0]),
            "X'DEAD00'"
        );
        assert_eq!(literal(MYSQL_TYPE_VAR_STRING, BINARY_CHARSET, b""), "X''");
        assert_eq!(literal(MYSQL_TYPE_BIT, BINARY_CHARSET, &[0xa5]), "X'A5'");
        assert_eq!(literal(MYSQL_TYPE_LONGLONG, BINARY_CHARSET, b"-42"), "-42");
        assert_eq!(
            literal(MYSQL_TYPE_NEWDECIMAL, BINARY_CHARSET, b"12.30"),
            "12.30"
        );
        assert_eq!(
            literal(MYSQL_TYPE_DOUBLE, BINARY_CHARSET, b"1.5e-7"),
            "1.5e-7"
        );
    }

    #[test]
    fn quotes_temporal_and_json_values_despite_the_binary_charset() {
        assert_eq!(
            literal(
                MYSQL_TYPE_DATETIME,
                BINARY_CHARSET,
                b"2024-01-02 03:04:05.123"
            ),
            "'2024-01-02 03:04:05.123'"
        );
        assert_eq!(
            literal(MYSQL_TYPE_TIME, BINARY_CHARSET, b"-838:59:59"),
            "'-838:59:59'"
        );
        assert_eq!(
            literal(MYSQL_TYPE_JSON, BINARY_CHARSET, br#"{"a": "x\\y"}"#),
            r#"'{"a": "x\\\\y"}'"#
        );
    }

    #[test]
    fn strips_the_view_definer() {
        assert_eq!(
            strip_definer(
                "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1 AS `a`"
            ),
            "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1 AS `a`"
        );
        assert_eq!(
            strip_definer("CREATE DEFINER=`a b`@`10.%` VIEW `v` AS select 1"),
            "CREATE VIEW `v` AS select 1"
        );
        assert_eq!(
            strip_definer("CREATE DEFINER=`we``ird`@`h@st` VIEW `v` AS select 1"),
            "CREATE VIEW `v` AS select 1"
        );
        assert_eq!(
            strip_definer("CREATE DEFINER='root'@'localhost' VIEW `v` AS select 1"),
            "CREATE VIEW `v` AS select 1"
        );
        assert_eq!(
            strip_definer("CREATE DEFINER=root@localhost VIEW `v` AS select 1"),
            "CREATE VIEW `v` AS select 1"
        );
        // No definer in the head: the SELECT is never touched.
        let plain = "CREATE VIEW `v` AS select ' DEFINER=`x`@`y` ' AS `a`";
        assert_eq!(strip_definer(plain), plain);
    }

    #[test]
    fn strips_the_definer_of_triggers_routines_and_events() {
        assert_eq!(
            strip_definer(
                "CREATE DEFINER=`root`@`%` TRIGGER `t_bi` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1"
            ),
            "CREATE TRIGGER `t_bi` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1"
        );
        assert_eq!(
            strip_definer(
                "CREATE DEFINER=`a``b`@`h@x` PROCEDURE `p`(IN x int)\nBEGIN\n  SELECT 1;\nEND"
            ),
            "CREATE PROCEDURE `p`(IN x int)\nBEGIN\n  SELECT 1;\nEND"
        );
        assert_eq!(
            strip_definer(
                "CREATE DEFINER=`root`@`localhost` FUNCTION `f`(a int) RETURNS int\n    DETERMINISTIC\nRETURN a"
            ),
            "CREATE FUNCTION `f`(a int) RETURNS int\n    DETERMINISTIC\nRETURN a"
        );
        assert_eq!(
            strip_definer(
                "CREATE DEFINER=`root`@`%` EVENT `e` ON SCHEDULE EVERY 1 DAY DO SELECT 1"
            ),
            "CREATE EVENT `e` ON SCHEDULE EVERY 1 DAY DO SELECT 1"
        );
        // Only the head: a body that mentions DEFINER is left alone, so is a name that looks like it.
        let body = "CREATE PROCEDURE `p`()\nBEGIN\n  SELECT ' DEFINER=`x`@`y` ';\nEND";
        assert_eq!(strip_definer(body), body);
        let named = "CREATE TRIGGER `DEFINER=x` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1";
        assert_eq!(strip_definer(named), named);
        // A user called like a keyword is skipped as a name.
        assert_eq!(
            strip_definer(
                "CREATE DEFINER=`trigger`@`%` TRIGGER `a` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1"
            ),
            "CREATE TRIGGER `a` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1"
        );
    }

    #[test]
    fn writes_rows_as_insert_insert_ignore_or_replace() {
        assert_eq!(InsertMode::Insert.verb(), "INSERT INTO");
        assert_eq!(InsertMode::Ignore.verb(), "INSERT IGNORE INTO");
        assert_eq!(InsertMode::Replace.verb(), "REPLACE INTO");
    }

    #[test]
    fn options_deserialize_from_what_the_dialog_sends() {
        let options: DumpOptions = serde_json::from_str(
            r#"{"content":"structure","tables":["a","b"],"dropObjects":false,"createDatabase":true,
                "triggers":false,"routines":true,"events":true,"insert":"replace"}"#,
        )
        .unwrap();
        assert_eq!(options.content, DumpContent::Structure);
        assert_eq!(
            options.tables.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );
        assert!(!options.drop_objects && options.create_database && !options.triggers);
        assert!(options.routines && options.events);
        assert_eq!(options.insert, InsertMode::Replace);
        let all: DumpOptions = serde_json::from_str(
            r#"{"content":"data","tables":null,"dropObjects":true,"createDatabase":false,
                "triggers":true,"routines":true,"events":false,"insert":"ignore"}"#,
        )
        .unwrap();
        assert!(all.tables.is_none() && !all.structure() && all.data());
    }

    #[test]
    fn selecting_no_tables_is_refused_before_a_file_is_asked_for() {
        let none = DumpOptions {
            tables: Some(Vec::new()),
            ..DumpOptions::default()
        };
        assert!(matches!(none.validate(), Err(AppError::Invalid(_))));
        assert!(DumpOptions::default().validate().is_ok());
    }

    #[test]
    fn writes_the_drop_and_keeps_the_counter_only_with_rows() {
        let create = "CREATE TABLE `t` (\n  `id` int NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB AUTO_INCREMENT=9 DEFAULT CHARSET=utf8mb4";
        let with = |content, drop_objects| {
            table_ddl(
                "t",
                create,
                &DumpOptions {
                    content,
                    drop_objects,
                    ..DumpOptions::default()
                },
            )
        };
        assert_eq!(
            with(DumpContent::Both, true),
            format!("DROP TABLE IF EXISTS `t`;\n{create};\n\n")
        );
        assert_eq!(with(DumpContent::Both, false), format!("{create};\n\n"));
        let empty = with(DumpContent::Structure, true);
        assert!(
            empty.starts_with("DROP TABLE IF EXISTS `t`;\nCREATE TABLE `t`"),
            "{empty}"
        );
        assert!(!empty.contains("AUTO_INCREMENT=9"), "{empty}");
        assert!(
            empty.contains("`id` int NOT NULL AUTO_INCREMENT,"),
            "{empty}"
        );
    }

    #[test]
    fn picks_the_selected_tables_and_drops_the_views_and_sequences() {
        let names = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        let pick = |tables: Option<&[&str]>, content| {
            select_objects(
                Names {
                    sequences: names(&["s"]),
                    tables: names(&["a", "b", "c"]),
                    versioned: HashSet::new(),
                    views: names(&["v"]),
                },
                &DumpOptions {
                    content,
                    tables: tables.map(names),
                    ..DumpOptions::default()
                },
            )
        };
        let all = pick(None, DumpContent::Both).unwrap();
        assert_eq!(
            (all.tables, all.views),
            (names(&["a", "b", "c"]), names(&["v"]))
        );
        let data = pick(None, DumpContent::Data).unwrap();
        assert!(data.views.is_empty(), "views have no rows to dump");
        assert_eq!(data.sequences, names(&["s"]), "a sequence has a position");
        // Table order stays by name, not by the order they were ticked; no views.
        let some = pick(Some(&["c", "a", "a"]), DumpContent::Both).unwrap();
        assert_eq!(some.tables, names(&["a", "c"]));
        assert!(some.views.is_empty() && some.sequences.is_empty());
        let err = pick(Some(&["a", "gone"]), DumpContent::Both).err().unwrap();
        assert!(
            matches!(&err, AppError::NotFound(m) if m.contains("gone")),
            "{err}"
        );
    }

    #[test]
    fn the_database_header_creates_it_if_missing_and_selects_it() {
        assert_eq!(
            create_database_header(
                "CREATE DATABASE `shop` /*!40100 DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci */ /*!80016 DEFAULT ENCRYPTION='N' */",
                "shop"
            ),
            "CREATE DATABASE IF NOT EXISTS `shop` /*!40100 DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci */ /*!80016 DEFAULT ENCRYPTION='N' */;\nUSE `shop`;\n\n"
        );
    }

    #[test]
    fn strips_the_auto_increment_table_option() {
        let ddl = "CREATE TABLE `users` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB AUTO_INCREMENT=51 DEFAULT CHARSET=utf8mb4 COMMENT='Shop customers'";
        assert_eq!(
            strip_auto_increment(ddl),
            "CREATE TABLE `users` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COMMENT='Shop customers'"
        );
        let partitioned = "CREATE TABLE `t` (\n  `id` int\n) ENGINE=InnoDB AUTO_INCREMENT=7\n/*!50100 PARTITION BY HASH (`id`) PARTITIONS 4 */";
        assert_eq!(
            strip_auto_increment(partitioned),
            "CREATE TABLE `t` (\n  `id` int\n) ENGINE=InnoDB\n/*!50100 PARTITION BY HASH (`id`) PARTITIONS 4 */"
        );
        // Without the option, even a comment that mentions it stays.
        let commented =
            "CREATE TABLE `t` (\n  `id` int\n) ENGINE=InnoDB COMMENT='x AUTO_INCREMENT=3'";
        assert_eq!(strip_auto_increment(commented), commented);
        assert_eq!(strip_auto_increment("CREATE TABLE t"), "CREATE TABLE t");
    }

    #[test]
    fn creates_a_view_after_the_views_it_selects_from() {
        let view = |name: &str| {
            (
                name.to_string(),
                format!("CREATE VIEW `{name}` AS select 1"),
            )
        };
        let uses = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(view, source)| (view.to_string(), source.to_string()))
                .collect()
        };
        let names = |ordered: Vec<(String, String)>| -> Vec<String> {
            ordered.into_iter().map(|(name, _)| name).collect()
        };
        // a selects from z, z from the table t, m from nothing.
        let ordered = order_views(
            vec![view("a"), view("m"), view("z")],
            &uses(&[("a", "z"), ("z", "t")]),
        );
        assert_eq!(names(ordered), ["m", "z", "a"]);
        // Without dependency info the order stays by name.
        let ordered = order_views(vec![view("a"), view("b")], &[]);
        assert_eq!(names(ordered), ["a", "b"]);
        // Servers without VIEW_TABLE_USAGE: the pairs come from the statements' text.
        let on = |name: &str, source: &str| {
            (
                name.to_string(),
                format!("CREATE VIEW `{name}` AS select `{source}`.`x` AS `x` from `{source}`"),
            )
        };
        let definitions = vec![on("a", "z"), on("m", "t"), on("z", "t")];
        let found = text_dependencies(&definitions);
        assert_eq!(found, uses(&[("a", "z")]));
        assert_eq!(names(order_views(definitions, &found)), ["m", "z", "a"]);
        // A cycle (the server cannot produce one) still comes out, whole.
        let ordered = order_views(vec![view("a"), view("b")], &uses(&[("a", "b"), ("b", "a")]));
        assert_eq!(ordered.len(), 2);
    }

    #[test]
    fn names_the_dump_file_with_a_utc_stamp() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(20_790 * 86_400 + 49_501), "20261203-134501");
        assert_eq!(utc_stamp(11_016 * 86_400), "20000229-000000");
        assert!(dump_file_name("shop").starts_with("shop-"));
        assert!(dump_file_name("shop").ends_with(".sql"));
        assert!(dump_file_name("a/b:c").starts_with("a_b_c-"));
    }

    #[test]
    fn joins_schema_statements() {
        let statements = ["CREATE TABLE a".to_string(), "CREATE VIEW b".to_string()];
        assert_eq!(
            schema_text(&statements),
            "CREATE TABLE a;\n\nCREATE VIEW b;"
        );
        assert_eq!(schema_text(&[]), "");
    }

    #[test]
    fn the_object_limit_takes_tables_before_views() {
        assert_eq!(within_limit(3, 2, 10), (3, 2));
        assert_eq!(within_limit(3, 2, 4), (3, 1));
        assert_eq!(within_limit(3, 2, 3), (3, 0));
        assert_eq!(within_limit(3, 2, 2), (2, 0));
        assert_eq!(within_limit(0, 5, 2), (0, 2));
    }

    #[test]
    fn floats_are_selected_as_doubles_under_their_own_name() {
        let columns = [
            ("id".to_string(), "int".to_string()),
            ("price".to_string(), "FLOAT".to_string()),
            ("ratio".to_string(), "double".to_string()),
        ];
        assert_eq!(
            select_lists(&columns),
            (
                "`id`,`price`,`ratio`".to_string(),
                "`id`,`price` + 0e0 AS `price`,`ratio`".to_string()
            )
        );
    }

    #[test]
    fn picks_are_found_by_token_and_the_oldest_is_pushed_out() {
        let picks = Picks::new();
        let token = picks.remember(PathBuf::from("a.sql")).unwrap();
        assert_eq!(picks.recall(&token).unwrap(), PathBuf::from("a.sql"));
        assert_eq!(picks.recall(&token).unwrap(), PathBuf::from("a.sql"));
        assert!(matches!(picks.recall("nope"), Err(AppError::NotFound(_))));
        assert_eq!(picks.take(&token).unwrap(), PathBuf::from("a.sql"));
        assert!(picks.take(&token).is_err(), "a taken token works once");
        let first = picks.remember(PathBuf::from("b.sql")).unwrap();
        for i in 0..Picks::MAX {
            picks.remember(PathBuf::from(format!("{i}.sql"))).unwrap();
        }
        assert!(picks.recall(&first).is_err());
    }
}
