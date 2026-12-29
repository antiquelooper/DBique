//! Restore: runs a `.sql` file statement by statement. A scan comes first and says
//! what the file would do, so the user decides with that in front of them.

use std::collections::VecDeque;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::time::Instant;

use mysql_async::prelude::*;
use mysql_async::{Conn, Pool};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::Picks;
use super::splitter::Splitter;
use crate::db::elapsed_ms;
use crate::db::mysql::exec::Job;
use crate::db::mysql::{get_conn, quote_ident, use_db};
use crate::error::{AppError, Result};

/// Characters of a failed statement quoted in an error.
const STATEMENT_PREVIEW: usize = 200;
/// Names a scan lists per kind; the rest is only counted.
const SCAN_NAMES: usize = 200;
/// Failed statements a report lists; the rest is only counted.
const FAILURE_LIST: usize = 100;
/// Editors on Windows like to start UTF-8 files with a byte order mark.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Names of one kind a scan found: the first `SCAN_NAMES` of them, and how many there were.
#[derive(Debug, Default, Serialize)]
pub struct NameList {
    pub total: u64,
    pub names: Vec<String>,
}

impl NameList {
    fn push(&mut self, name: String) {
        self.total += 1;
        if self.names.len() < SCAN_NAMES {
            self.names.push(name);
        }
    }
}

/// What a file would do, found without running anything.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreScan {
    pub file_name: String,
    pub bytes: u64,
    /// Statements in the file, numbered as `restore` numbers them.
    pub statements: u64,
    /// Tables a `DROP TABLE` removes, named without a database: the one restored into.
    pub dropped: NameList,
    /// Tables dropped by a statement that names the scanned database, and no other.
    pub dropped_same: NameList,
    /// Tables dropped by a statement that names another database. A statement is run or left
    /// out whole, so one with several tables goes by its farthest: `DROP TABLE a, other.b`
    /// lists both here. Which list a restore leaves out depends on its target and on
    /// `ignore_database_statements`; the dialog works that out.
    pub dropped_other: NameList,
    /// Tables a `CREATE TABLE` makes, split like `dropped`.
    pub created: NameList,
    pub created_same: NameList,
    pub created_other: NameList,
    /// Triggers, procedures, functions and events the file creates, as `TRIGGER name`.
    pub routines: NameList,
    /// `USE`, `CREATE`/`DROP`/`ALTER DATABASE`, accounts and server settings (`GRANT`,
    /// `CREATE USER`, `SET GLOBAL`, …), and writes to a table named with another database than
    /// the one scanned for, as `USE name` or `DELETE db.table`.
    pub database_statements: NameList,
    /// Writes to a table named with the database scanned for (`DELETE db.table`). A restore into
    /// that database runs them; one into a new database leaves them out like the ones above.
    pub same_database: NameList,
}

/// A scanned file the user picked; `token` stands for it in `run`.
#[derive(Debug, Serialize)]
pub struct RestorePick {
    pub token: String,
    #[serde(flatten)]
    pub scan: RestoreScan,
}

/// The options of the Restore dialog. `Default` is what the dialog starts with.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreOptions {
    /// Create this database first, and restore into it instead of the right-clicked one.
    pub new_database: Option<String>,
    /// Skip what reaches past the database restored into: `USE` and `CREATE`/`DROP`/`ALTER
    /// DATABASE`, accounts and server settings (`GRANT`, `CREATE USER`, `SET GLOBAL`, …), and
    /// table statements named with another database (`DELETE FROM other.orders`).
    pub ignore_database_statements: bool,
    /// Record statements the server refuses and carry on, instead of stopping at the first.
    pub continue_on_errors: bool,
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            new_database: None,
            ignore_database_statements: true,
            continue_on_errors: false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RestoreFailure {
    /// 1-based position in the file.
    pub number: u64,
    /// The server's error and the start of the statement.
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReport {
    pub path: String,
    /// The database the file ran in.
    pub database: String,
    /// Statements in the file, the skipped and failed ones included.
    pub statements: u64,
    /// Statements left out by `ignore_database_statements`.
    pub skipped: u64,
    pub failed: u64,
    /// The first `FAILURE_LIST` failures.
    pub failures: Vec<RestoreFailure>,
    pub elapsed_ms: u64,
}

/// The statements of a SQL file, one at a time. The file is read line by line, never whole.
struct Statements {
    path: String,
    reader: BufReader<File>,
    splitter: Splitter,
    line: Vec<u8>,
    ready: VecDeque<Vec<u8>>,
    first_line: bool,
    done: bool,
}

impl Statements {
    async fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)
            .await
            .map_err(|e| AppError::Invalid(format!("Cannot open {}: {e}", path.display())))?;
        Ok(Self {
            path: path.display().to_string(),
            reader: BufReader::new(file),
            splitter: Splitter::default(),
            line: Vec::new(),
            ready: VecDeque::new(),
            first_line: true,
            done: false,
        })
    }

    /// The next statement, without its delimiter; `None` at the end of the file.
    async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if let Some(statement) = self.ready.pop_front() {
                return Ok(Some(statement));
            }
            if self.done {
                return Ok(None);
            }
            self.line.clear();
            let read = self
                .reader
                .read_until(b'\n', &mut self.line)
                .await
                .map_err(|e| AppError::Internal(format!("Cannot read {}: {e}", self.path)))?;
            if self.first_line && self.line.starts_with(BOM) {
                self.line.drain(..BOM.len());
            }
            self.first_line = false;
            if read == 0 {
                self.done = true;
                self.ready.extend(self.splitter.finish());
            } else {
                self.ready.extend(self.splitter.push_line(&self.line));
            }
        }
    }
}

/// Reads the whole file once and reports what its statements do, for a restore the user started
/// on `db`. Nothing runs.
pub async fn scan(path: &Path, db: &str) -> Result<RestoreScan> {
    let bytes = tokio::fs::metadata(path)
        .await
        .map_err(|e| AppError::Invalid(format!("Cannot open {}: {e}", path.display())))?
        .len();
    let mut statements = Statements::open(path).await?;
    let mut scan = RestoreScan {
        file_name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        bytes,
        ..RestoreScan::default()
    };
    // A run of statements on one table is listed once but counted per statement, as the restore
    // counts what it skips.
    let mut last_reach = String::new();
    while let Some(statement) = statements.next().await? {
        scan.statements += 1;
        match classify(&statement) {
            Effect::Database(text) => scan.database_statements.push(text),
            Effect::Reaches(tables) => {
                // Listed by its farthest table, as `leaves_out` decides it.
                let (database, text) = tables
                    .iter()
                    .find(|(database, _)| database != db)
                    .unwrap_or(&tables[0]);
                let list = if database == db {
                    &mut scan.same_database
                } else {
                    &mut scan.database_statements
                };
                if *text == last_reach {
                    list.total += 1;
                } else {
                    list.push(text.clone());
                    last_reach.clone_from(text);
                }
            }
            Effect::DropTables(tables) => match reach_of(&tables, db) {
                Reach::Own => tables
                    .into_iter()
                    .for_each(|table| scan.dropped.push(table.to_string())),
                // Left out whole by Ignore, so one entry per statement, as the restore counts.
                reach => {
                    let list = if matches!(reach, Reach::Named) {
                        &mut scan.dropped_same
                    } else {
                        &mut scan.dropped_other
                    };
                    let names: Vec<String> = tables.iter().map(ToString::to_string).collect();
                    list.push(names.join(", "));
                }
            },
            Effect::CreateTable(table) => {
                let list = match reach_of(std::slice::from_ref(&table), db) {
                    Reach::Own => &mut scan.created,
                    Reach::Named => &mut scan.created_same,
                    Reach::Other => &mut scan.created_other,
                };
                list.push(table.to_string());
            }
            Effect::CreateRoutine(text) => scan.routines.push(text),
            Effect::Other => {}
        }
    }
    Ok(scan)
}

/// Files the user picked, by token. The path stays remembered when it is run: the dialog may be
/// confirmed again after an error.
static PICKS: Picks = Picks::new();

/// Scans a file the user picked, for a restore started on `db`, and remembers it for `run`.
pub async fn pick(path: PathBuf, db: &str) -> Result<RestorePick> {
    let scan = scan(&path, db).await?;
    Ok(RestorePick {
        token: PICKS.remember(path)?,
        scan,
    })
}

/// Runs the file behind `token` (from `pick`). The frontend asks for confirmation first.
pub async fn run(
    pool: &Pool,
    db: &str,
    token: &str,
    options: &RestoreOptions,
    job: &Job,
) -> Result<RestoreReport> {
    restore_with(pool, db, &PICKS.recall(token)?, options, job).await
}

/// Runs the statements of the SQL file at `path` in order on one connection: in `db`, or in a
/// database created first. Stops at the first failure, or with `continue_on_errors` records it
/// and goes on. Statements are numbered from 1 as they appear in the file, skipped ones included.
/// Cancelling `job` stops it at the statement running then, and says which one that was.
pub async fn restore_with(
    pool: &Pool,
    db: &str,
    path: &Path,
    options: &RestoreOptions,
    job: &Job,
) -> Result<RestoreReport> {
    let started = Instant::now();
    // Before anything is created: an unreadable file must not leave an empty database behind.
    let mut statements = Statements::open(path).await?;
    // One connection for the whole file keeps the USE and the SETs the file makes in effect.
    let mut c = get_conn(pool).await?;
    job.on(pool, &c);
    let target = match options.new_database.as_deref() {
        Some(name) => {
            if name.trim().is_empty() {
                return Err(AppError::Invalid("The new database needs a name".into()));
            }
            // No IF NOT EXISTS: a database that is already there must not be restored into.
            c.query_drop(format!("CREATE DATABASE {}", quote_ident(name)))
                .await
                .map_err(AppError::query)?;
            name
        }
        None => db,
    };
    use_db(&mut c, Some(target)).await?;
    let mut report = RestoreReport {
        path: path.display().to_string(),
        database: target.to_string(),
        statements: 0,
        skipped: 0,
        failed: 0,
        failures: Vec::new(),
        elapsed_ms: 0,
    };
    while let Some(statement) = statements.next().await? {
        report.statements += 1;
        let number = report.statements;
        if job.cancelled() {
            return Err(cancelled_at(number));
        }
        if options.ignore_database_statements && classify(&statement).leaves_out(target) {
            report.skipped += 1;
            continue;
        }
        let Err(refused) = run_statement(&mut c, statement).await else {
            continue;
        };
        // The statement `KILL QUERY` stopped fails as "interrupted"; the cancel is the news.
        if job.cancelled() {
            return Err(cancelled_at(number));
        }
        if refused.fatal || !options.continue_on_errors {
            return Err(AppError::Query(format!(
                "Statement {number} failed: {}",
                refused.message
            )));
        }
        report.failed += 1;
        if report.failures.len() < FAILURE_LIST {
            report.failures.push(RestoreFailure {
                number,
                message: refused.message,
            });
        }
    }
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

/// A cancelled restore: a file is not one transaction, so what ran before `number` stays.
fn cancelled_at(number: u64) -> AppError {
    AppError::Query(format!(
        "Cancelled at statement {number} of the file. What ran before it stays in the \
         database; it and the statements after it did not run."
    ))
}

struct Refused {
    /// The server's error and the start of the statement, so the user can find it.
    message: String,
    /// The connection failed rather than the server refusing the statement: nothing after it
    /// can run either, so even `continue_on_errors` stops.
    fatal: bool,
}

async fn run_statement(c: &mut Conn, statement: Vec<u8>) -> std::result::Result<(), Refused> {
    // Sent as bytes: dumps may hold raw binary or latin1 text, which is not valid UTF-8.
    c.query_drop(&statement).await.or_else(|e| {
        // "Query was empty": a kept `/*M!…*/` statement that is only a comment on this server.
        if matches!(&e, mysql_async::Error::Server(s) if s.code == 1065) {
            return Ok(());
        }
        let sql = String::from_utf8_lossy(&statement);
        let preview: String = sql.chars().take(STATEMENT_PREVIEW).collect();
        let more = if sql.chars().nth(STATEMENT_PREVIEW).is_some() {
            "…"
        } else {
            ""
        };
        Err(Refused {
            message: format!("{e}\n{preview}{more}"),
            fatal: !matches!(e, mysql_async::Error::Server(_)),
        })
    })
}

/// A table named in a statement, with the database it is qualified with, if any.
#[derive(Debug, PartialEq, Eq)]
struct Table {
    database: Option<String>,
    name: String,
}

impl std::fmt::Display for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.database {
            Some(database) => write!(f, "{database}.{}", self.name),
            None => f.write_str(&self.name),
        }
    }
}

/// How far a table statement reaches from the database a scan was started on. A restore into
/// that database leaves out `Other` only; one into a new database leaves out `Named` too.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// No database named.
    #[default]
    Own,
    /// Qualified with the scanned database.
    Named,
    /// Qualified with another database.
    Other,
}

/// The farthest reach among the tables of one statement: the statement is kept or left out whole.
fn reach_of(tables: &[Table], db: &str) -> Reach {
    tables
        .iter()
        .map(|table| match table.database.as_deref() {
            None => Reach::Own,
            Some(d) if d == db => Reach::Named,
            Some(_) => Reach::Other,
        })
        .max()
        .unwrap_or_default()
}

/// What the scan and the database guard need to know about a statement.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// `USE db`, `CREATE`/`DROP`/`ALTER DATABASE`, an account (`GRANT`, `REVOKE`, `CREATE USER`,
    /// …) or a server-wide setting (`SET GLOBAL`): it picks, makes, removes or changes something
    /// that is not the database restored into. Described as written, e.g. `USE shop`.
    Database(String),
    DropTables(Vec<Table>),
    CreateTable(Table),
    /// `TRIGGER name`, `PROCEDURE name`, `FUNCTION name` or `EVENT name`, named without a
    /// database (a trigger on a table named without one too).
    CreateRoutine(String),
    /// `INSERT`, `REPLACE`, `UPDATE`, `DELETE`, `TRUNCATE`, `ALTER TABLE` or `RENAME TABLE` on
    /// tables named with a database, e.g. `DELETE prod.orders`, or a view, trigger, routine,
    /// event or index statement on one, e.g. `CREATE VIEW prod.v`, `DROP INDEX i ON prod.t`:
    /// (database, text) of each. Left alone when no name is qualified: that is the database
    /// restored into.
    Reaches(Vec<(String, String)>),
    Other,
}

impl Effect {
    /// Whether `ignore_database_statements` leaves this statement out of a restore into `target`.
    fn leaves_out(&self, target: &str) -> bool {
        let elsewhere = |table: &Table| table.database.as_deref().is_some_and(|d| d != target);
        match self {
            Self::Database(_) => true,
            Self::Reaches(tables) => tables.iter().any(|(database, _)| database != target),
            Self::DropTables(tables) => tables.iter().any(elsewhere),
            Self::CreateTable(table) => elsewhere(table),
            Self::CreateRoutine(_) | Self::Other => false,
        }
    }
}

/// The modifiers that may stand between each writing verb and its table.
const WRITES: [(&str, &[&str]); 5] = [
    (
        "INSERT",
        &["low_priority", "delayed", "high_priority", "ignore", "into"],
    ),
    ("REPLACE", &["low_priority", "delayed", "into"]),
    ("UPDATE", &["low_priority", "ignore"]),
    ("DELETE", &["low_priority", "quick", "ignore", "from"]),
    ("TRUNCATE", &["table"]),
];

/// Schema objects other than tables whose statements name them right after the kind.
const OBJECTS: [&str; 6] = [
    "VIEW",
    "TRIGGER",
    "PROCEDURE",
    "FUNCTION",
    "EVENT",
    "PACKAGE",
];

/// Looks at the head of a statement (from the splitter, so comments outside `/*! */` are gone).
/// Everything past the first few words is left unread, so a huge INSERT costs one word.
fn classify(statement: &[u8]) -> Effect {
    let mut head = Head::new(statement);
    if head.eat("use") {
        return Effect::Database(format!("USE {}", head.name().unwrap_or_default()));
    }
    if head.eat("grant") {
        return Effect::Database("GRANT".into());
    }
    if head.eat("revoke") {
        return Effect::Database("REVOKE".into());
    }
    if head.eat("set") {
        return head.setting();
    }
    if head.eat("drop") {
        head.eat("temporary");
        if head.eat("table") {
            head.if_exists();
            return Effect::DropTables(head.tables());
        }
        if head.at_database() {
            return head.database("DROP");
        }
        if head.eat("index") {
            return head.index("DROP INDEX");
        }
        for kind in OBJECTS {
            if head.eat(kind) {
                if kind == "PACKAGE" {
                    head.eat("body");
                }
                head.if_exists();
                // Only `DROP VIEW` takes a list; the others stop after one name.
                return reached(&format!("DROP {kind}"), head.tables());
            }
        }
        return Effect::Other;
    }
    if head.eat("alter") {
        head.eat("online");
        head.eat("ignore");
        if head.eat("table") {
            let mut tables: Vec<Table> = head.table().into_iter().collect();
            tables.extend(head.renamed_to());
            return reached("ALTER TABLE", tables);
        }
        if head.at_database() {
            return head.database("ALTER");
        }
        head.skip_options();
        for kind in ["VIEW", "PROCEDURE", "FUNCTION", "EVENT"] {
            if head.eat(kind) {
                return reached(&format!("ALTER {kind}"), head.table().into_iter().collect());
            }
        }
        return Effect::Other;
    }
    if head.eat("rename") {
        if head.eat("table") {
            let tables = head.rename_tables();
            return reached("RENAME TABLE", tables);
        }
        return head.database("RENAME");
    }
    if head.eat("create") {
        if head.eat("or") {
            head.eat("replace");
        }
        head.eat("temporary");
        if head.eat("table") {
            head.if_exists();
            return head.table().map_or(Effect::Other, Effect::CreateTable);
        }
        if head.at_database() {
            return head.database("CREATE");
        }
        let _ = head.eat("unique") || head.eat("fulltext") || head.eat("spatial");
        if head.eat("index") {
            return head.index("CREATE INDEX");
        }
        head.skip_options();
        for kind in OBJECTS {
            if head.eat(kind) {
                return create_object(&mut head, kind);
            }
        }
        return Effect::Other;
    }
    for (verb, modifiers) in WRITES {
        if head.eat(verb) {
            return head.reaches(verb, modifiers);
        }
    }
    Effect::Other
}

/// `CREATE` of a view, trigger, routine or event: `Reaches` when its name, or a trigger's table,
/// is qualified with a database; else a routine is listed and a view is `Other`.
fn create_object(head: &mut Head<'_>, kind: &str) -> Effect {
    let kind = if kind == "PACKAGE" && head.eat("body") {
        "PACKAGE BODY"
    } else {
        kind
    };
    head.if_exists();
    let Some(name) = head.table() else {
        return Effect::Other;
    };
    // `TRIGGER name {BEFORE|AFTER} {INSERT|UPDATE|DELETE} ON table`
    let on = if kind == "TRIGGER" {
        head.on_table()
    } else {
        None
    };
    let verb = format!("CREATE {kind}");
    let mut reaches = Vec::new();
    if let Some(database) = &name.database {
        reaches.push((database.clone(), format!("{verb} {name}")));
    }
    if let Some(Table {
        database: Some(database),
        name: table,
    }) = on
    {
        let text = format!("{verb} {name} ON {database}.{table}");
        reaches.push((database, text));
    }
    if !reaches.is_empty() {
        Effect::Reaches(reaches)
    } else if kind == "VIEW" {
        Effect::Other
    } else {
        Effect::CreateRoutine(format!("{kind} {name}"))
    }
}

/// `Reaches` for the tables that are named with a database; `Other` when none is.
fn reached(verb: &str, tables: Vec<Table>) -> Effect {
    let named: Vec<(String, String)> = tables
        .into_iter()
        .filter_map(|table| {
            let database = table.database?;
            let text = format!("{verb} {database}.{}", table.name);
            Some((database, text))
        })
        .collect();
    if named.is_empty() {
        Effect::Other
    } else {
        Effect::Reaches(named)
    }
}

/// A word of a statement head: a keyword or bare name, a quoted name or string, or one
/// punctuation byte.
struct Word {
    text: String,
    quoted: bool,
}

impl Word {
    fn is(&self, keyword: &str) -> bool {
        !self.quoted && self.text.eq_ignore_ascii_case(keyword)
    }

    fn is_punct(&self, byte: u8) -> bool {
        !self.quoted && self.text.as_bytes() == [byte]
    }

    fn is_name(&self) -> bool {
        self.quoted
            || self.text.starts_with(|c: char| {
                c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
            })
    }
}

/// Splits a statement into `Word`s as it goes. `/*!40101 … */` is code to the server, so the
/// markers are skipped and the words inside are seen; any other block comment is skipped whole.
struct Words<'a> {
    rest: &'a [u8],
}

impl Words<'_> {
    /// The quoted name or string at the start of `rest`. A doubled quote stands for one; a
    /// backslash escapes in strings and `"` names, not in backticks.
    fn quoted(&mut self, quote: u8) -> Word {
        let rest = self.rest;
        let mut text = Vec::new();
        let mut i = 1;
        while i < rest.len() {
            let byte = rest[i];
            if byte == b'\\' && quote != b'`' && i + 1 < rest.len() {
                text.push(rest[i + 1]);
                i += 2;
            } else if byte == quote {
                i += 1;
                if rest.get(i) != Some(&quote) {
                    break;
                }
                text.push(quote);
                i += 1;
            } else {
                text.push(byte);
                i += 1;
            }
        }
        self.rest = &rest[i..];
        Word {
            text: String::from_utf8_lossy(&text).into_owned(),
            quoted: true,
        }
    }
}

impl Iterator for Words<'_> {
    type Item = Word;

    fn next(&mut self) -> Option<Word> {
        loop {
            let rest = self.rest;
            let &first = rest.first()?;
            match first {
                _ if first.is_ascii_whitespace() => self.rest = &rest[1..],
                // MariaDB's `/*M! … */` is code too (MySQL reads it as a comment, which a
                // statement kept whole is still right for).
                b'/' if rest.starts_with(b"/*!") || rest.starts_with(b"/*M!") => {
                    let marker = if rest[2] == b'!' { 3 } else { 4 };
                    let version = rest[marker..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    self.rest = &rest[marker + version..];
                }
                b'/' if rest.starts_with(b"/*") => {
                    self.rest = rest
                        .windows(2)
                        .position(|pair| pair == b"*/")
                        .map_or(&[][..], |end| &rest[end + 2..]);
                }
                // The end of an executable comment that was seen through.
                b'*' if rest.starts_with(b"*/") => self.rest = &rest[2..],
                b'`' | b'"' | b'\'' => return Some(self.quoted(first)),
                _ if first.is_ascii_alphanumeric()
                    || matches!(first, b'_' | b'$')
                    || first >= 0x80 =>
                {
                    let len = rest
                        .iter()
                        .take_while(|&&b| {
                            b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
                        })
                        .count();
                    self.rest = &rest[len..];
                    return Some(Word {
                        text: String::from_utf8_lossy(&rest[..len]).into_owned(),
                        quoted: false,
                    });
                }
                _ => {
                    self.rest = &rest[1..];
                    return Some(Word {
                        text: char::from(first).to_string(),
                        quoted: false,
                    });
                }
            }
        }
    }
}

/// Reads the head of a statement word by word.
struct Head<'a> {
    words: Peekable<Words<'a>>,
}

impl<'a> Head<'a> {
    fn new(statement: &'a [u8]) -> Self {
        Self {
            words: Words { rest: statement }.peekable(),
        }
    }

    /// Consumes the next word if it is this keyword.
    fn eat(&mut self, keyword: &str) -> bool {
        self.words.next_if(|word| word.is(keyword)).is_some()
    }

    fn eat_punct(&mut self, byte: u8) -> bool {
        self.words.next_if(|word| word.is_punct(byte)).is_some()
    }

    /// `[IF [NOT] EXISTS]`
    fn if_exists(&mut self) {
        if self.eat("if") {
            self.eat("not");
            self.eat("exists");
        }
    }

    /// A name, qualified or not: `` `db`.`t` `` is `db.t`.
    fn name(&mut self) -> Option<String> {
        let mut name = self.words.next_if(Word::is_name)?.text;
        while self.eat_punct(b'.') {
            name.push('.');
            name.push_str(&self.words.next_if(Word::is_name)?.text);
        }
        Some(name)
    }

    /// A table name and the database it is qualified with, if any: `` `db`.`t` `` is `db.t`.
    fn table(&mut self) -> Option<Table> {
        let first = self.words.next_if(Word::is_name)?.text;
        if !self.eat_punct(b'.') {
            return Some(Table {
                database: None,
                name: first,
            });
        }
        let name = self.words.next_if(Word::is_name)?.text;
        Some(Table {
            database: Some(first),
            name,
        })
    }

    /// A comma-separated list of names, as `DROP TABLE` and `DROP VIEW` take.
    fn tables(&mut self) -> Vec<Table> {
        let mut tables = Vec::new();
        while let Some(table) = self.table() {
            tables.push(table);
            if !self.eat_punct(b',') {
                break;
            }
        }
        tables
    }

    /// The table after `ON`, at most two words past an index or trigger name (`USING BTREE`,
    /// `BEFORE INSERT`).
    fn on_table(&mut self) -> Option<Table> {
        for _ in 0..2 {
            self.words.next_if(|word| !word.is("on"));
        }
        if self.eat("on") { self.table() } else { None }
    }

    /// `name [USING type] ON table` after `CREATE INDEX` or `DROP INDEX`: `Reaches` when the
    /// table is named with a database.
    fn index(&mut self, verb: &str) -> Effect {
        self.if_exists();
        let Some(index) = self.words.next_if(Word::is_name) else {
            return Effect::Other;
        };
        match self.on_table() {
            Some(Table {
                database: Some(database),
                name,
            }) => {
                let text = format!("{verb} {} ON {database}.{name}", index.text);
                Effect::Reaches(vec![(database, text)])
            }
            _ => Effect::Other,
        }
    }

    /// A database, or an account (`USER`, `ROLE`), comes next.
    fn at_database(&mut self) -> bool {
        self.words.peek().is_some_and(|word| {
            ["database", "schema", "user", "role"]
                .iter()
                .any(|kind| word.is(kind))
        })
    }

    /// After `SET`: `GLOBAL`, `PERSIST` and `PERSIST_ONLY` change the server, `SET @@global.x`
    /// too; the session's own settings and `@x` variables are the file's business.
    fn setting(&mut self) -> Effect {
        if self.eat_punct(b'@') && !self.eat_punct(b'@') {
            return Effect::Other;
        }
        for scope in ["GLOBAL", "PERSIST", "PERSIST_ONLY"] {
            if self.eat(scope) {
                return Effect::Database(format!("SET {scope}"));
            }
        }
        Effect::Other
    }

    /// The tables a writing statement names after its `modifiers`. Only a name qualified with a
    /// database says where it writes.
    fn reaches(&mut self, verb: &str, modifiers: &[&str]) -> Effect {
        while modifiers.iter().any(|modifier| self.eat(modifier)) {}
        let tables = match verb {
            // These take a list: `UPDATE a, prod.b SET …`, `DELETE a FROM a JOIN prod.b ON …`.
            "UPDATE" => self.table_list(&["set"]),
            "DELETE" => self.table_list(&["where", "order", "limit", "returning"]),
            _ => self.table().into_iter().collect(),
        };
        reached(verb, tables)
    }

    /// The new name of `ALTER TABLE t …, RENAME [TO|AS] name` (not `RENAME COLUMN|INDEX|KEY`),
    /// which may move the table into another database.
    fn renamed_to(&mut self) -> Option<Table> {
        let mut depth = 0usize;
        while let Some(word) = self.words.next() {
            if word.is_punct(b'(') {
                depth += 1;
            } else if word.is_punct(b')') {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && word.is("rename") {
                if ["column", "index", "key"].iter().any(|k| self.eat(k)) {
                    continue;
                }
                let _ = self.eat("to") || self.eat("as");
                return self.table();
            }
        }
        None
    }

    /// `[IF EXISTS] a TO b [, c TO d] …`: both sides of every pair.
    fn rename_tables(&mut self) -> Vec<Table> {
        self.if_exists();
        let mut tables = Vec::new();
        loop {
            tables.extend(self.table());
            self.eat("to");
            tables.extend(self.table());
            if !self.eat_punct(b',') {
                return tables;
            }
        }
    }

    /// The tables of a statement head up to a word of `stops`: the names that start the list or
    /// follow a comma or `FROM`, `JOIN`, `USING` outside parentheses. Aliases, join conditions
    /// and subqueries hold no table of the statement.
    fn table_list(&mut self, stops: &[&str]) -> Vec<Table> {
        let mut tables = Vec::new();
        let mut depth = 0usize;
        let mut next = true;
        while let Some(word) = self.words.peek() {
            if depth == 0 && stops.iter().any(|stop| word.is(stop)) {
                break;
            }
            if depth == 0 && next && word.is_name() {
                tables.extend(self.table());
                next = false;
                continue;
            }
            let Some(word) = self.words.next() else {
                break;
            };
            if word.is_punct(b'(') {
                depth += 1;
            } else if word.is_punct(b')') {
                depth = depth.saturating_sub(1);
            }
            next = depth == 0
                && (word.is_punct(b',')
                    || ["from", "join", "straight_join", "using"]
                        .iter()
                        .any(|keyword| word.is(keyword)));
        }
        tables
    }

    /// `DATABASE|SCHEMA [IF [NOT] EXISTS] [name]` after `verb`, or `USER`/`ROLE`, which belong to
    /// the server; anything else (`DROP VIEW`, `ALTER TABLE`) is not a database statement.
    fn database(&mut self, verb: &str) -> Effect {
        if !self.at_database() {
            return Effect::Other;
        }
        if let Some(account) = self
            .words
            .next_if(|word| word.is("user") || word.is("role"))
        {
            return Effect::Database(format!("{verb} {}", account.text.to_uppercase()));
        }
        self.words.next();
        self.if_exists();
        // `ALTER DATABASE` may leave the name out (it means the current database) and go
        // straight to an option; those are reserved words, so no name starts like them.
        let options = [
            "default",
            "character",
            "charset",
            "collate",
            "encryption",
            "read",
        ];
        let name = if self
            .words
            .peek()
            .is_some_and(|word| options.iter().any(|o| word.is(o)))
        {
            String::new()
        } else {
            self.name().unwrap_or_default()
        };
        Effect::Database(format!("{verb} DATABASE {name}").trim_end().to_string())
    }

    /// `[ALGORITHM=x] [DEFINER=user[@host]] [SQL SECURITY x]` between `CREATE` or `ALTER` and the
    /// object kind.
    fn skip_options(&mut self) {
        if self.eat("algorithm") {
            self.eat_punct(b'=');
            self.words.next();
        }
        if self.eat("definer") {
            self.eat_punct(b'=');
            let current = self
                .words
                .next()
                .is_some_and(|user| user.is("current_user"));
            if current {
                if self.eat_punct(b'(') {
                    self.eat_punct(b')');
                }
            } else if self.eat_punct(b'@') {
                self.words.next();
            }
        }
        if self.eat("sql") {
            self.eat("security");
            self.words.next();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The statements of `text` as `restore` sees them.
    fn statements(text: &str) -> Vec<Vec<u8>> {
        let mut splitter = Splitter::default();
        let mut all: Vec<Vec<u8>> = text
            .split_inclusive('\n')
            .flat_map(|line| splitter.push_line(line.as_bytes()))
            .collect();
        all.extend(splitter.finish());
        all
    }

    fn effects(text: &str) -> Vec<Effect> {
        statements(text).iter().map(|s| classify(s)).collect()
    }

    fn database(text: &str) -> Effect {
        Effect::Database(text.into())
    }

    #[test]
    fn finds_use_and_database_statements() {
        assert_eq!(classify(b"USE `other`"), database("USE other"));
        assert_eq!(classify(b"use other_db"), database("USE other_db"));
        assert_eq!(classify(b"  \n USE\n`we``ird`"), database("USE we`ird"));
        assert_eq!(
            classify(b"CREATE DATABASE IF NOT EXISTS `x` DEFAULT CHARACTER SET utf8mb4"),
            database("CREATE DATABASE x")
        );
        assert_eq!(classify(b"create schema x"), database("CREATE DATABASE x"));
        assert_eq!(
            classify(b"DROP DATABASE IF EXISTS `x`"),
            database("DROP DATABASE x")
        );
        assert_eq!(
            classify(b"ALTER DATABASE x CHARACTER SET utf8mb4"),
            database("ALTER DATABASE x")
        );
        assert_eq!(
            classify(b"ALTER SCHEMA DEFAULT CHARACTER SET utf8mb4"),
            database("ALTER DATABASE")
        );
        // mysqldump --databases writes these inside executable comments.
        assert_eq!(
            classify(b"/*!40000 DROP DATABASE IF EXISTS `x`*/"),
            database("DROP DATABASE x")
        );
        assert_eq!(
            classify(b"CREATE DATABASE /*!32312 IF NOT EXISTS*/ `x` /*!40100 DEFAULT CHARACTER SET utf8mb4 */"),
            database("CREATE DATABASE x")
        );
        assert_eq!(classify(b"/*!40101 USE x */"), database("USE x"));
    }

    #[test]
    fn other_statements_are_not_database_statements() {
        for sql in [
            "SELECT 'USE x'",
            "SELECT 1 /* USE x */",
            "INSERT INTO t VALUES ('CREATE DATABASE x')",
            "CREATE TABLE `use` (`database` int)",
            "DROP TABLE `database`",
            "DROP VIEW v",
            "ALTER TABLE t ADD c int",
            "CREATE INDEX i ON t (a)",
            "SET NAMES utf8mb4",
            "CALL use_it()",
            "USER",
        ] {
            assert!(
                !matches!(classify(sql.as_bytes()), Effect::Database(_)),
                "{sql}"
            );
        }
    }

    #[test]
    fn use_in_comments_and_strings_is_not_a_statement() {
        let text = "-- USE other;\n# USE other;\n/* USE other; */\nSELECT 'a;\nUSE other;\nb';\nINSERT INTO t VALUES ('USE other');\nUSE real_one;\n";
        assert_eq!(
            effects(text),
            [Effect::Other, Effect::Other, database("USE real_one")]
        );
    }

    #[test]
    fn a_use_after_a_delimiter_change_is_still_seen() {
        let text = "DELIMITER ;;\nUSE other;;\nSELECT 1;;\nDELIMITER ;\n";
        assert_eq!(effects(text), [database("USE other"), Effect::Other]);
    }

    fn table(text: &str) -> Table {
        match text.split_once('.') {
            Some((database, name)) => Table {
                database: Some(database.into()),
                name: name.into(),
            },
            None => Table {
                database: None,
                name: text.into(),
            },
        }
    }

    /// Whether a restore into `shop` that ignores database statements leaves `sql` out.
    fn left_out(sql: &str) -> bool {
        classify(sql.as_bytes()).leaves_out("shop")
    }

    #[test]
    fn statements_that_write_into_another_database_are_left_out() {
        for sql in [
            "DELETE FROM prod.orders",
            "DELETE FROM `prod`.`orders` WHERE id = 1",
            "delete low_priority quick ignore from prod . orders",
            "INSERT INTO prod.orders VALUES (1)",
            "INSERT IGNORE INTO `prod`.`orders` (a) VALUES (1)",
            "REPLACE prod.orders VALUES (1)",
            "UPDATE LOW_PRIORITY prod.orders SET a = 1",
            "TRUNCATE TABLE prod.orders",
            "TRUNCATE prod.orders",
            "ALTER TABLE prod.orders ADD c int",
            "ALTER TABLE orders RENAME TO prod.orders",
            "ALTER TABLE orders ADD c int, RENAME AS `prod`.`orders`",
            "ALTER TABLE orders RENAME prod.orders",
            "RENAME TABLE prod.orders TO prod.old",
            "DROP TABLE IF EXISTS shop.a, prod.b",
            "CREATE TABLE prod.orders (a int)",
            // Every table of a list counts, not the first one only.
            "RENAME TABLE a TO prod.b",
            "RENAME TABLE a TO b, prod.c TO d",
            "RENAME TABLE a TO b, c TO prod.d",
            "UPDATE t1, prod.t2 SET t1.a = t2.a",
            "UPDATE t1 AS x JOIN prod.t2 ON x.id = t2.id SET x.a = 1",
            "UPDATE t1 LEFT JOIN (SELECT 1) AS s ON 1, prod.t2 SET t1.a = 1",
            "DELETE t1 FROM t1 JOIN prod.t2 ON t1.id = t2.id WHERE t2.a = 1",
            "DELETE t1, prod.t2 FROM t1 JOIN t2",
            "DELETE FROM t1 USING t1, prod.t2 WHERE t1.id = t2.id",
            "/*M!100100 DELETE FROM prod.orders */",
        ] {
            assert!(left_out(sql), "{sql}");
        }
        assert_eq!(
            classify(b"DELETE FROM `prod`.`orders`"),
            Effect::Reaches(vec![("prod".into(), "DELETE prod.orders".into())])
        );
    }

    #[test]
    fn statements_for_the_restored_database_run() {
        for sql in [
            "DELETE FROM orders",
            "DELETE FROM `orders` WHERE id = 1",
            "INSERT INTO orders VALUES (1)",
            "RENAME TABLE a TO b, shop.c TO d",
            "UPDATE t1, shop.t2 SET t1.a = 1",
            // Names in a join condition, a subquery or the WHERE clause are not tables written.
            "UPDATE t1 JOIN t2 ON t1.id = prod.t2.id SET t1.a = 1",
            "UPDATE t1 SET a = (SELECT 1 FROM prod.x)",
            "DELETE t1 FROM t1 JOIN t2 ON f(t1.id, prod.t2.id) WHERE t1.a IN (SELECT a FROM prod.x)",
            "DELETE FROM shop.orders",
            "DELETE FROM `shop`.`orders`",
            "CREATE TABLE shop.orders (a int)",
            "DROP TABLE orders, shop.items",
            "ALTER TABLE orders ADD c int",
            "ALTER TABLE orders RENAME TO old_orders",
            "ALTER TABLE orders RENAME COLUMN a TO prod.b",
            "ALTER TABLE orders RENAME INDEX i TO j, ADD CHECK (a IN ('rename'))",
            "SET NAMES utf8mb4",
            "SET @x = 1",
            "SET @global = 1",
            "SET @@session.sql_mode = ''",
            "SET SESSION sql_mode = ''",
            "SELECT * FROM prod.orders",
            "CREATE TABLE t LIKE prod.orders",
            "INSERT INTO orders SELECT * FROM prod.orders",
        ] {
            assert!(!left_out(sql), "{sql}");
        }
    }

    #[test]
    fn accounts_and_server_settings_are_left_out_whatever_the_target() {
        for (sql, text) in [
            ("GRANT ALL ON *.* TO 'a'@'%'", "GRANT"),
            ("revoke select on shop.* from a", "REVOKE"),
            (
                "CREATE USER IF NOT EXISTS 'a'@'%' IDENTIFIED BY 'x'",
                "CREATE USER",
            ),
            ("DROP USER 'a'@'%'", "DROP USER"),
            ("ALTER USER 'a'@'%' ACCOUNT LOCK", "ALTER USER"),
            ("RENAME USER 'a'@'%' TO 'b'@'%'", "RENAME USER"),
            ("CREATE ROLE r", "CREATE ROLE"),
            ("SET GLOBAL max_connections = 1", "SET GLOBAL"),
            ("SET PERSIST max_connections = 1", "SET PERSIST"),
            ("SET @@GLOBAL.GTID_PURGED = 'x'", "SET GLOBAL"),
        ] {
            assert_eq!(classify(sql.as_bytes()), database(text), "{sql}");
            assert!(left_out(sql), "{sql}");
        }
    }

    #[test]
    fn lists_dropped_and_created_tables() {
        assert_eq!(
            classify(b"DROP TABLE IF EXISTS `users`"),
            Effect::DropTables(vec![table("users")])
        );
        assert_eq!(
            classify(b"DROP TABLE a, `b c`, other.d CASCADE"),
            Effect::DropTables(vec![table("a"), table("b c"), table("other.d")])
        );
        assert_eq!(
            classify(b"DROP TEMPORARY TABLE t"),
            Effect::DropTables(vec![table("t")])
        );
        assert_eq!(
            classify(b"CREATE TABLE IF NOT EXISTS `db`.`t` (\n  `a` int\n)"),
            Effect::CreateTable(table("db.t"))
        );
        assert_eq!(
            classify(b"CREATE TEMPORARY TABLE t (a int)"),
            Effect::CreateTable(table("t"))
        );
        assert_eq!(classify(b"CREATE VIEW v AS SELECT 1"), Effect::Other);
    }

    #[test]
    fn lists_routines_whatever_the_definer_clause_looks_like() {
        let routine = |text: &str| Effect::CreateRoutine(text.into());
        assert_eq!(
            classify(b"CREATE DEFINER=`root`@`%` TRIGGER `t_bi` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1"),
            routine("TRIGGER t_bi")
        );
        assert_eq!(
            classify(b"CREATE PROCEDURE p()\nBEGIN\nEND"),
            routine("PROCEDURE p")
        );
        assert_eq!(
            classify(b"CREATE DEFINER=root@localhost FUNCTION f(a int) RETURNS int RETURN a"),
            routine("FUNCTION f")
        );
        assert_eq!(classify(b"CREATE PACKAGE `p` AS END"), routine("PACKAGE p"));
        assert_eq!(
            classify(b"CREATE PACKAGE BODY `p` AS END"),
            routine("PACKAGE BODY p")
        );
        // A user called like a keyword does not end the search.
        assert_eq!(
            classify(b"CREATE DEFINER=event@localhost EVENT e ON SCHEDULE EVERY 1 DAY DO SELECT 1"),
            routine("EVENT e")
        );
        assert_eq!(
            classify(b"CREATE DEFINER=CURRENT_USER() PROCEDURE `p`()"),
            routine("PROCEDURE p")
        );
        assert_eq!(
            classify(b"CREATE OR REPLACE DEFINER = 'a b'@'h' FUNCTION IF NOT EXISTS f() RETURNS int RETURN 1"),
            routine("FUNCTION f")
        );
        // Older mysqldump versions split the statement over executable comments.
        assert_eq!(
            classify(b"/*!50003 CREATE*/ /*!50017 DEFINER=`root`@`localhost`*/ /*!50003 TRIGGER `t` BEFORE INSERT ON `x` FOR EACH ROW SET NEW.a = 1 */"),
            routine("TRIGGER t")
        );
        assert_eq!(
            classify(b"CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS SELECT 1"),
            Effect::Other
        );
    }

    #[test]
    fn view_routine_trigger_event_and_index_statements_on_another_database_are_reported() {
        let reaches =
            |database: &str, text: &str| Effect::Reaches(vec![(database.into(), text.into())]);
        for (sql, text) in [
            ("CREATE VIEW prod.v AS SELECT 1", "CREATE VIEW prod.v"),
            (
                "CREATE OR REPLACE ALGORITHM=MERGE DEFINER=`root`@`%` SQL SECURITY INVOKER VIEW `prod`.`v` AS SELECT 1",
                "CREATE VIEW prod.v",
            ),
            // As mysqldump writes a view.
            (
                "/*!50001 CREATE ALGORITHM=UNDEFINED */\n/*!50013 DEFINER=`root`@`localhost` SQL SECURITY DEFINER */\n/*!50001 VIEW `prod`.`v` AS select 1 AS `a` */",
                "CREATE VIEW prod.v",
            ),
            (
                "/*!50003 CREATE*/ /*!50017 DEFINER=`root`@`localhost`*/ /*!50003 TRIGGER `prod`.`t_bi` BEFORE INSERT ON `x` FOR EACH ROW SET NEW.a = 1 */",
                "CREATE TRIGGER prod.t_bi",
            ),
            (
                "CREATE DEFINER=`root`@`%` TRIGGER t_bi AFTER UPDATE ON `prod`.`x` FOR EACH ROW SET @a = 1",
                "CREATE TRIGGER t_bi ON prod.x",
            ),
            (
                "CREATE DEFINER=`root`@`localhost` PROCEDURE `prod`.`p`()\nBEGIN\nEND",
                "CREATE PROCEDURE prod.p",
            ),
            (
                "/*!50003 CREATE*/ /*!50020 DEFINER=`root`@`localhost`*/ /*!50003 FUNCTION prod.f() RETURNS int RETURN 1 */",
                "CREATE FUNCTION prod.f",
            ),
            (
                "/*!50106 CREATE*/ /*!50117 DEFINER=`root`@`localhost`*/ /*!50106 EVENT IF NOT EXISTS prod.e ON SCHEDULE EVERY 1 DAY DO SELECT 1 */",
                "CREATE EVENT prod.e",
            ),
            (
                "ALTER ALGORITHM=MERGE DEFINER=root@localhost SQL SECURITY INVOKER VIEW prod.v AS SELECT 2",
                "ALTER VIEW prod.v",
            ),
            ("ALTER EVENT `prod`.`e` DISABLE", "ALTER EVENT prod.e"),
            (
                "ALTER PROCEDURE prod.p COMMENT 'x'",
                "ALTER PROCEDURE prod.p",
            ),
            ("ALTER FUNCTION prod.f COMMENT 'x'", "ALTER FUNCTION prod.f"),
            (
                "/*!50001 DROP VIEW IF EXISTS `prod`.`v`*/",
                "DROP VIEW prod.v",
            ),
            ("DROP TRIGGER IF EXISTS prod.t_bi", "DROP TRIGGER prod.t_bi"),
            ("DROP PROCEDURE prod.p", "DROP PROCEDURE prod.p"),
            ("DROP FUNCTION IF EXISTS `prod`.`f`", "DROP FUNCTION prod.f"),
            (
                "/*!50106 DROP EVENT IF EXISTS prod.e */",
                "DROP EVENT prod.e",
            ),
            ("CREATE INDEX i ON prod.t (a)", "CREATE INDEX i ON prod.t"),
            (
                "CREATE UNIQUE INDEX `i` USING BTREE ON `prod`.`t` (a)",
                "CREATE INDEX i ON prod.t",
            ),
            (
                "CREATE FULLTEXT INDEX i ON prod.t (a)",
                "CREATE INDEX i ON prod.t",
            ),
            ("DROP INDEX `i` ON `prod`.`t`", "DROP INDEX i ON prod.t"),
        ] {
            assert_eq!(classify(sql.as_bytes()), reaches("prod", text), "{sql}");
            assert!(left_out(sql), "{sql}");
        }
        // Every view of a list counts.
        assert_eq!(
            classify(b"DROP VIEW IF EXISTS v, shop.w, `prod`.`x` CASCADE"),
            Effect::Reaches(vec![
                ("shop".into(), "DROP VIEW shop.w".into()),
                ("prod".into(), "DROP VIEW prod.x".into()),
            ])
        );
        assert!(left_out("DROP VIEW v, prod.x"));
        // Named with the database restored into, or with none: they run.
        for sql in [
            "CREATE VIEW shop.v AS SELECT 1",
            "CREATE TRIGGER t BEFORE INSERT ON shop.x FOR EACH ROW SET NEW.a = 1",
            "DROP VIEW v, shop.w",
            "DROP INDEX i ON shop.t",
            "CREATE INDEX i ON t (a)",
        ] {
            assert!(!left_out(sql), "{sql}");
        }
        for sql in [
            "CREATE VIEW v AS SELECT * FROM prod.t",
            "/*!50001 CREATE ALGORITHM=UNDEFINED */\n/*!50013 DEFINER=`root`@`localhost` SQL SECURITY DEFINER */\n/*!50001 VIEW `v` AS select `a` from `prod`.`t` */",
            "ALTER VIEW v AS SELECT 1",
            "ALTER EVENT e DISABLE",
            "/*!50001 DROP VIEW IF EXISTS `v`*/",
            "DROP VIEW a, `b`",
            "DROP TRIGGER IF EXISTS t",
            "DROP PROCEDURE IF EXISTS p",
            "DROP FUNCTION f",
            "DROP EVENT e",
            "CREATE UNIQUE INDEX i ON t (a)",
            "DROP INDEX i ON t",
        ] {
            assert_eq!(classify(sql.as_bytes()), Effect::Other, "{sql}");
        }
        assert_eq!(
            classify(b"CREATE TRIGGER `t` BEFORE INSERT ON `x` FOR EACH ROW INSERT INTO prod.log VALUES (1)"),
            Effect::CreateRoutine("TRIGGER t".into())
        );
    }

    #[test]
    fn only_the_head_of_a_big_statement_is_read() {
        let mut insert = b"INSERT INTO t VALUES ".to_vec();
        insert.extend(std::iter::repeat_n(&b"('USE x'),"[..], 100_000).flatten());
        assert_eq!(classify(&insert), Effect::Other);
    }

    #[test]
    fn name_lists_keep_a_cap_and_the_full_count() {
        let mut list = NameList::default();
        for i in 0..SCAN_NAMES + 5 {
            list.push(format!("t{i}"));
        }
        assert_eq!(list.total, SCAN_NAMES as u64 + 5);
        assert_eq!(list.names.len(), SCAN_NAMES);
        assert_eq!(list.names[0], "t0");
    }

    #[tokio::test]
    async fn scans_a_file_without_running_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        std::fs::write(
            &path,
            "\u{feff}-- USE nope;\nUSE `other`;\nDROP TABLE IF EXISTS `a`;\nCREATE TABLE `a` (x int);\n\
             INSERT INTO `a` VALUES (1),(2);\nDELIMITER ;;\nCREATE DEFINER=`r`@`h` TRIGGER `t` BEFORE INSERT ON `a` FOR EACH ROW SET NEW.x = 1;;\nDELIMITER ;\n\
             CREATE DATABASE x;\nGRANT ALL ON *.* TO 'u'@'%';\nDELETE FROM prod.orders;\nDELETE FROM prod.orders WHERE id = 1;\nDELETE FROM orders;\n",
        )
        .unwrap();
        let scan = scan(&path, "shop").await.unwrap();
        assert_eq!(scan.file_name, "dump.sql");
        assert_eq!(scan.statements, 10);
        assert_eq!(scan.dropped.names, ["a"]);
        assert_eq!(scan.created.names, ["a"]);
        assert_eq!(scan.routines.names, ["TRIGGER t"]);
        // A run of statements on one table is listed once; `orders` without a database is the
        // restored one and is not listed.
        assert_eq!(
            scan.database_statements.names,
            [
                "USE other",
                "CREATE DATABASE x",
                "GRANT",
                "DELETE prod.orders"
            ]
        );
        assert_eq!(scan.same_database.total, 0);
    }

    /// Which list a write to a named table lands in depends on the database the restore was
    /// started on: a restore into it runs those statements, the dialog needs them apart to say
    /// so, and to list them as skipped once the user picks a new database.
    #[tokio::test]
    async fn splits_writes_to_the_started_database_from_those_to_others() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        std::fs::write(
            &path,
            "DELETE FROM shop.orders;\nINSERT INTO `shop`.`items` VALUES (1);\nDELETE FROM prod.orders;\n\
             UPDATE shop.items SET a = 1;\nTRUNCATE shop.items;\nTRUNCATE TABLE items;\n\
             INSERT INTO prod.t VALUES (1);\nINSERT INTO prod.t VALUES (2);\n",
        )
        .unwrap();
        let scan = scan(&path, "shop").await.unwrap();
        assert_eq!(scan.statements, 8);
        assert_eq!(
            scan.same_database.names,
            [
                "DELETE shop.orders",
                "INSERT shop.items",
                "UPDATE shop.items",
                "TRUNCATE shop.items"
            ]
        );
        // A run on one table is listed once and counted per statement, as the restore skips it.
        assert_eq!(
            scan.database_statements.names,
            ["DELETE prod.orders", "INSERT prod.t"]
        );
        assert_eq!(scan.database_statements.total, 3);
        // Started on another database, the same file reads the other way round.
        let scan = super::scan(&path, "prod").await.unwrap();
        assert_eq!(
            scan.same_database.names,
            ["DELETE prod.orders", "INSERT prod.t"]
        );
        assert_eq!(scan.same_database.total, 3);
        assert_eq!(scan.database_statements.total, 4);
    }

    /// The dialog works out what a restore skips from these lists, so a statement must be in the
    /// one that says what its restore does with it.
    #[tokio::test]
    async fn splits_dropped_and_created_tables_by_the_database_they_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        std::fs::write(
            &path,
            "DROP TABLE a;\nDROP TABLE IF EXISTS shop.b;\nDROP TABLE prod.c;\nDROP TABLE d, prod.e;\n\
             DROP TABLE shop.f, g;\nDROP TABLE shop.h, prod.i;\nCREATE TABLE j (x int);\n\
             CREATE TABLE IF NOT EXISTS `shop`.`k` (x int);\nCREATE TABLE prod.l (x int);\n",
        )
        .unwrap();
        let scan = scan(&path, "shop").await.unwrap();
        assert_eq!(scan.statements, 9);
        assert_eq!(scan.dropped.names, ["a"]);
        // A statement Ignore may leave out is one entry, however many tables it names.
        assert_eq!(scan.dropped_same.names, ["shop.b", "shop.f, g"]);
        assert_eq!(
            scan.dropped_other.names,
            ["prod.c", "d, prod.e", "shop.h, prod.i"]
        );
        assert_eq!(scan.created.names, ["j"]);
        assert_eq!(scan.created_same.names, ["shop.k"]);
        assert_eq!(scan.created_other.names, ["prod.l"]);
    }

    /// The lists above decide what the dialog calls skipped; `leaves_out` decides what the restore
    /// skips. They must agree, in the scanned database and in a new one.
    #[test]
    fn a_table_statement_is_left_out_by_its_farthest_table() {
        for (sql, reach) in [
            ("DROP TABLE a, b", Reach::Own),
            ("DROP TABLE shop.a, b", Reach::Named),
            ("DROP TABLE a, prod.b", Reach::Other),
            ("DROP TABLE shop.a, prod.b", Reach::Other),
            ("CREATE TABLE a (x int)", Reach::Own),
            ("CREATE TABLE shop.a (x int)", Reach::Named),
            ("CREATE TABLE prod.a (x int)", Reach::Other),
        ] {
            let effect = classify(sql.as_bytes());
            let tables = match &effect {
                Effect::DropTables(tables) => tables.as_slice(),
                Effect::CreateTable(table) => std::slice::from_ref(table),
                other => panic!("{sql}: {other:?}"),
            };
            assert_eq!(reach_of(tables, "shop"), reach, "{sql}");
            assert_eq!(effect.leaves_out("shop"), reach == Reach::Other, "{sql}");
            assert_eq!(effect.leaves_out("fresh"), reach != Reach::Own, "{sql}");
        }
    }
}
