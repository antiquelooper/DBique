//! Restore: runs a `.sql` file statement by statement on one connection. A scan comes first and
//! says what the file would do, so the user decides with that in front of them.

use std::collections::{HashSet, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

use futures_util::SinkExt;
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_postgres::SimpleQueryMessage;

use super::TIMEOUTS_OFF;
use super::splitter::{Splitter, copies_stdin};
use crate::db::elapsed_ms;
use crate::db::mysql::dump::Picks;
use crate::db::mysql::dump::restore::{NameList, RestoreFailure, RestoreReport};
use crate::db::mysql::exec::Job;
use crate::db::postgres::{Db, error_text, pg_error, quote_ident};
use crate::db::protect::{PgToken, PgTokenKind, postgres_tokens};
use crate::error::{AppError, Result};

/// Characters of a failed statement quoted in an error.
const STATEMENT_PREVIEW: usize = 200;
/// Names a scan lists per kind; the rest is only counted.
const SCAN_NAMES: usize = 200;
/// Failed statements a report lists; the rest is only counted.
const FAILURE_LIST: usize = 100;
/// Bytes of a statement `classify` reads: its head names the verb and the object.
const HEAD: usize = 300;
/// The rows of a `COPY` go to the server in messages of about this many bytes.
const COPY_CHUNK: usize = 64 << 10;
/// Editors on Windows like to start UTF-8 files with a byte order mark.
const BOM: &[u8] = b"\xEF\xBB\xBF";

pub(crate) fn push(list: &mut NameList, name: String) {
    list.total += 1;
    if list.names.len() < SCAN_NAMES {
        list.names.push(name);
    }
}

/// `push`, but only the first time `seen` meets `name`.
pub(crate) fn push_once(list: &mut NameList, seen: &mut HashSet<String>, name: String) {
    if !seen.contains(&name) {
        seen.insert(name.clone());
        push(list, name);
    }
}

/// What a file would do, found without running anything.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreScan {
    pub file_name: String,
    pub bytes: u64,
    /// Statements in the file, numbered as `restore_with` numbers them.
    pub statements: u64,
    /// Schemas, tables, views, sequences, types, functions, triggers and extensions the file
    /// creates, as `TABLE public.orders`.
    pub created: NameList,
    /// What `DROP`, `TRUNCATE` and `DELETE` without a `WHERE` remove, as
    /// `DROP TABLE public.orders`.
    pub dropped: NameList,
    /// Tables that `INSERT` and `COPY … FROM STDIN` add rows to, as `public.orders`, each once
    /// however many statements load it.
    pub loaded: NameList,
    /// What existing objects `UPDATE`, `ALTER`, `GRANT … ON`, `REVOKE … ON` and `DELETE … WHERE`
    /// change, as `ALTER TABLE public.orders`, each once.
    pub changed: NameList,
    /// Left out: `\connect` and other psql commands, `CREATE`/`DROP`/`ALTER DATABASE`, roles,
    /// tablespaces and `ALTER SYSTEM`.
    pub outside: NameList,
}

/// A scanned file the user picked; `token` stands for it in `run`.
#[derive(Debug, Serialize)]
pub struct RestorePick {
    pub token: String,
    #[serde(flatten)]
    pub scan: RestoreScan,
}

/// The options of the Restore dialog.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreOptions {
    /// Create this database first, and restore into it instead of the right-clicked one.
    pub new_database: Option<String>,
    /// Record statements the server refuses and carry on, instead of stopping at the first.
    pub continue_on_errors: bool,
}

/// What a file holds next.
enum Item {
    Statement(Vec<u8>),
    /// A `COPY … FROM STDIN`: its rows follow in the file, up to the line `\.`, and are read with
    /// `Statements::copy_line` before anything else is asked for.
    Copy(Vec<u8>),
}

impl Item {
    fn text(&self) -> &[u8] {
        let (Self::Statement(text) | Self::Copy(text)) = self;
        text
    }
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

    /// The next statement, without its `;`; `None` at the end of the file.
    async fn next(&mut self) -> Result<Option<Item>> {
        loop {
            if let Some(statement) = self.ready.pop_front() {
                return Ok(Some(if copies_stdin(&statement) {
                    Item::Copy(statement)
                } else {
                    Item::Statement(statement)
                }));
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

    /// The next row of the `COPY` just returned, with its newline; `None` at the line `\.` (or
    /// the end of the file), after which `next` goes on with the statements.
    async fn copy_line(&mut self) -> Result<Option<Vec<u8>>> {
        if self.done {
            return Ok(None);
        }
        self.line.clear();
        let read = self
            .reader
            .read_until(b'\n', &mut self.line)
            .await
            .map_err(|e| AppError::Internal(format!("Cannot read {}: {e}", self.path)))?;
        if read == 0 {
            self.done = true;
            return Ok(None);
        }
        Ok((self.line.trim_ascii_end() != b"\\.").then(|| std::mem::take(&mut self.line)))
    }

    /// Reads past the rows of the `COPY` just returned.
    async fn skip_copy(&mut self) -> Result<()> {
        while self.copy_line().await?.is_some() {}
        Ok(())
    }
}

/// Reads the whole file once and reports what its statements do. Nothing runs.
pub async fn scan(path: &Path) -> Result<RestoreScan> {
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
    // A table many statements load or change is listed once.
    let mut loaded = HashSet::new();
    let mut changed = HashSet::new();
    while let Some(item) = statements.next().await? {
        scan.statements += 1;
        if matches!(item, Item::Copy(_)) {
            statements.skip_copy().await?;
        }
        let mut effects = vec![classify(item.text())];
        while let Some(effect) = effects.pop() {
            match effect {
                Effect::Created(name) => push(&mut scan.created, name),
                Effect::Dropped(names) => {
                    names.into_iter().for_each(|n| push(&mut scan.dropped, n));
                }
                Effect::Loaded(name) => push_once(&mut scan.loaded, &mut loaded, name),
                Effect::Changed(names) => names
                    .into_iter()
                    .for_each(|n| push_once(&mut scan.changed, &mut changed, n)),
                Effect::Outside(text) => push(&mut scan.outside, text),
                Effect::Many(more) => effects.extend(more.into_iter().rev()),
                Effect::Other => {}
            }
        }
    }
    Ok(scan)
}

/// Files the user picked, by token.
static PICKS: Picks = Picks::new();

/// Scans a file the user picked and remembers it for `run`.
pub async fn pick(path: PathBuf) -> Result<RestorePick> {
    let scan = scan(&path).await?;
    Ok(RestorePick {
        token: PICKS.remember(path)?,
        scan,
    })
}

/// Runs the file behind `token` (from `pick`; a token works once). The frontend asks for
/// confirmation first.
pub async fn run(
    db: &Db,
    database: &str,
    token: &str,
    options: &RestoreOptions,
    job: &Job,
) -> Result<RestoreReport> {
    restore_with(db, database, &PICKS.take(token)?, options, job).await
}

/// Runs the statements of the SQL file at `path` in order on one connection: in `database`, or
/// in a database created first. Stops at the first failure, or with `continue_on_errors` records
/// it and goes on. Statements are numbered from 1 as they appear in the file, skipped ones
/// included. Cancelling `job` stops it at the statement running then, and says which one that was.
pub async fn restore_with(
    db: &Db,
    database: &str,
    path: &Path,
    options: &RestoreOptions,
    job: &Job,
) -> Result<RestoreReport> {
    let started = Instant::now();
    // Before anything is created: an unreadable file must not leave an empty database behind.
    let mut statements = Statements::open(path).await?;
    let target = match options.new_database.as_deref() {
        Some(name) => {
            if name.trim().is_empty() {
                return Err(AppError::Invalid("The new database needs a name".into()));
            }
            // No IF NOT EXISTS: a database that is already there must not be restored into.
            let c = db.get(Some(database)).await?;
            let created = c
                .batch_execute(&format!("CREATE DATABASE {}", quote_ident(name)))
                .await;
            c.release();
            created.map_err(|e| AppError::Query(error_text(&e, None)))?;
            name
        }
        None => database,
    };
    // One connection for the whole file keeps the SETs the file makes in effect.
    let c = db.get(Some(target)).await?;
    job.on_postgres(&c);
    // The server's own limits would cut a long statement or a lock wait of a big file; the file
    // may set its own after this.
    c.batch_execute(TIMEOUTS_OFF).await.map_err(pg_error)?;
    let mut report = RestoreReport {
        path: path.display().to_string(),
        database: target.to_string(),
        statements: 0,
        skipped: 0,
        failed: 0,
        failures: Vec::new(),
        elapsed_ms: 0,
    };
    while let Some(item) = statements.next().await? {
        report.statements += 1;
        let number = report.statements;
        if job.cancelled() {
            return Err(cancelled_at(number));
        }
        let ran = match item {
            Item::Statement(statement) => {
                if matches!(classify(&statement), Effect::Outside(_)) {
                    report.skipped += 1;
                    continue;
                }
                run_statement(&c, statement).await
            }
            Item::Copy(statement) => copy_rows(&c, &mut statements, statement, job).await?,
        };
        let Err(refused) = ran else {
            continue;
        };
        // The statement the server cancelled fails as "canceled"; the cancel is the news.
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
    // A transaction the file left open is rolled back by the reset.
    c.release();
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

async fn run_statement(
    c: &tokio_postgres::Client,
    statement: Vec<u8>,
) -> std::result::Result<(), Refused> {
    let sql = String::from_utf8(statement).map_err(|e| Refused {
        message: format!(
            "The statement is not valid UTF-8\n{}",
            preview(&String::from_utf8_lossy(e.as_bytes()))
        ),
        fatal: false,
    })?;
    c.batch_execute(&sql).await.map_err(|e| Refused {
        message: format!("{}\n{}", error_text(&e, None), preview(&sql)),
        fatal: e.as_db_error().is_none() || c.is_closed(),
    })
}

/// Runs a `COPY … FROM STDIN` and streams the rows after it in the file to the server, in chunks.
/// The rows are read to the end even when the server has refused the statement or a row, so the
/// file stays in step. Only a failure to read the file is an outer error.
async fn copy_rows(
    c: &tokio_postgres::Client,
    statements: &mut Statements,
    statement: Vec<u8>,
    job: &Job,
) -> Result<std::result::Result<(), Refused>> {
    let sql = match String::from_utf8(statement) {
        Ok(sql) => sql,
        Err(e) => {
            statements.skip_copy().await?;
            return Ok(Err(Refused {
                message: format!(
                    "The statement is not valid UTF-8\n{}",
                    preview(&String::from_utf8_lossy(e.as_bytes()))
                ),
                fatal: false,
            }));
        }
    };
    let refuse = |e: &tokio_postgres::Error| Refused {
        message: format!("{}\n{}", error_text(e, None), preview(&sql)),
        fatal: e.as_db_error().is_none() || c.is_closed(),
    };
    // `COPY` is not analyzed when it is prepared, so a missing table or column only fails when
    // it starts. A `SELECT` of the same table and columns fails beforehand, harmlessly.
    if let Some(probe) = copy_probe(&sql)
        && let Err(e) = c.prepare(&probe).await
    {
        statements.skip_copy().await?;
        return Ok(Err(refuse(&e)));
    }
    let sink = match c.copy_in::<str, Cursor<Vec<u8>>>(&sql).await {
        Ok(sink) => sink,
        Err(e) => {
            statements.skip_copy().await?;
            return Ok(Err(settle(c, refuse(&e)).await));
        }
    };
    let mut sink = Box::pin(sink);
    let mut failed = None;
    let mut chunk = Vec::with_capacity(COPY_CHUNK);
    while let Some(line) = statements.copy_line().await? {
        if failed.is_some() {
            continue;
        }
        chunk.extend_from_slice(&line);
        if chunk.len() >= COPY_CHUNK {
            failed = sink
                .send(Cursor::new(std::mem::take(&mut chunk)))
                .await
                .err();
            if job.cancelled() {
                // Dropped unfinished, which aborts the COPY.
                return Ok(Err(Refused {
                    message: "Cancelled".into(),
                    fatal: true,
                }));
            }
        }
    }
    if failed.is_none() && !chunk.is_empty() {
        failed = sink.send(Cursor::new(chunk)).await.err();
    }
    // The server's verdict on the rows comes with the end of the data, whether or not a send
    // already failed.
    let finished = match failed {
        None => sink.as_mut().finish().await.map(|_| ()),
        Some(e) => Err(e),
    };
    // An unfinished sink holds the connection's writes until it is gone.
    drop(sink);
    match finished {
        Ok(()) => Ok(Ok(())),
        Err(e) => Ok(Err(settle(c, refuse(&e)).await)),
    }
}

/// The driver aborts a COPY it never got to feed with a second `Sync`, and the server answers
/// that one as well when it refused the COPY before reading any row (a view, a privilege): a reply
/// nobody waits for, which shifts every later answer by one and ends the connection. A refusal
/// while rows were being read leaves nothing over. A `SELECT` tells the two apart: it answers
/// with its row only when the replies are in step. Out of step, nothing after this can run.
async fn settle(c: &tokio_postgres::Client, mut refused: Refused) -> Refused {
    if refused.fatal {
        return refused;
    }
    let in_step = match c.simple_query("SELECT 1").await {
        Ok(replies) => {
            replies
                .iter()
                .filter(|reply| matches!(reply, SimpleQueryMessage::Row(_)))
                .count()
                == 1
        }
        Err(_) => false,
    };
    if !in_step {
        refused.fatal = true;
        refused.message.push_str(
            "\nThe restore stops here: the connection cannot go on after a COPY the server \
             refused to start.",
        );
    }
    refused
}

/// A `SELECT … LIMIT 0` of the table and columns a `COPY table (columns) FROM STDIN` names, to
/// prepare before the COPY starts; `None` when the statement is not that plain a shape.
fn copy_probe(sql: &str) -> Option<String> {
    let mut head = Head::new(sql);
    head.eat("copy");
    // The names as written, quotes included.
    let name = |head: &mut Head| -> Option<String> {
        let first = head.at;
        head.name()?;
        Some(sql[head.tokens[first].start..head.tokens[head.at - 1].end].to_string())
    };
    let table = name(&mut head)?;
    let mut columns = Vec::new();
    if head.eat_punct('(') {
        loop {
            columns.push(name(&mut head)?);
            if head.eat_punct(')') {
                break;
            }
            if !head.eat_punct(',') {
                return None;
            }
        }
    }
    let columns = if columns.is_empty() {
        "*".to_string()
    } else {
        columns.join(", ")
    };
    head.eat("from")
        .then(|| format!("SELECT {columns} FROM {table} LIMIT 0"))
}

/// The start of a failed statement, for its error.
pub(crate) fn preview(sql: &str) -> String {
    let head: String = sql.chars().take(STATEMENT_PREVIEW).collect();
    if sql.chars().nth(STATEMENT_PREVIEW).is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// What the scan and the restore need to know about a statement.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// `TABLE public.orders`.
    Created(String),
    /// `DROP TABLE public.orders`, `TRUNCATE public.orders`, `DELETE FROM public.orders` (no
    /// `WHERE`).
    Dropped(Vec<String>),
    /// `INSERT` or `COPY … FROM STDIN` into this table.
    Loaded(String),
    /// `UPDATE public.orders`, `ALTER TABLE public.orders`, `GRANT ON TABLE public.orders`,
    /// `DELETE FROM public.orders` (with a `WHERE`).
    Changed(Vec<String>),
    /// Not run: it reaches beyond the database restored into, or is a psql command.
    Outside(String),
    /// The data-changing parts of a `WITH` statement.
    Many(Vec<Effect>),
    Other,
}

/// The tokens at the head of a statement, read one at a time.
struct Head<'a> {
    sql: &'a str,
    tokens: Vec<PgToken>,
    at: usize,
}

impl<'a> Head<'a> {
    fn new(sql: &'a str) -> Self {
        Self {
            sql,
            tokens: postgres_tokens(sql, false),
            at: 0,
        }
    }

    /// The next token's text when it is a bare word, in lower case.
    fn peek(&self) -> Option<String> {
        let t = self.tokens.get(self.at)?;
        (t.kind == PgTokenKind::Word).then(|| self.sql[t.start..t.end].to_ascii_lowercase())
    }

    fn eat(&mut self, word: &str) -> bool {
        let hit = self.peek().is_some_and(|w| w == word);
        self.at += usize::from(hit);
        hit
    }

    /// The first of `words` that is next, eaten.
    fn eat_any(&mut self, words: &[&'static str]) -> Option<&'static str> {
        let found = words.iter().find(|w| self.peek().is_some_and(|p| p == **w));
        self.at += usize::from(found.is_some());
        found.copied()
    }

    fn eat_punct(&mut self, c: char) -> bool {
        let hit = self.tokens.get(self.at).is_some_and(|t| {
            t.kind == PgTokenKind::Punct && self.sql[t.start..t.end].starts_with(c)
        });
        self.at += usize::from(hit);
        hit
    }

    /// Skips to just past the next of `words` outside parentheses, which it returns; `None` at
    /// the end, or at the `)` that closes the parentheses reading started in (a `WITH` part).
    fn skip_to(&mut self, words: &[&'static str]) -> Option<&'static str> {
        let mut depth = 0usize;
        while let Some(t) = self.tokens.get(self.at) {
            self.at += 1;
            let text = &self.sql[t.start..t.end];
            match t.kind {
                PgTokenKind::Punct if text == "(" => depth += 1,
                PgTokenKind::Punct if text == ")" => depth = depth.checked_sub(1)?,
                PgTokenKind::Word if depth == 0 => {
                    if let Some(w) = words.iter().find(|w| text.eq_ignore_ascii_case(w)) {
                        return Some(*w);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// An object kind after `DROP`, `ALTER` or `ON`, in upper case: `TABLE`,
    /// `MATERIALIZED VIEW`, `FOREIGN DATA WRAPPER`, `TEXT SEARCH CONFIGURATION`.
    fn kind(&mut self) -> Option<String> {
        let mut kind = self.peek()?;
        self.at += 1;
        while matches!(
            kind.as_str(),
            "materialized"
                | "foreign"
                | "foreign data"
                | "event"
                | "text"
                | "text search"
                | "large"
                | "default"
                | "access"
        ) && let Some(next) = self.peek()
        {
            kind = format!("{kind} {next}");
            self.at += 1;
        }
        Some(kind.to_uppercase())
    }

    /// Names separated by commas, the `(arguments)` of a function skipped.
    fn names(&mut self) -> Vec<String> {
        let mut names = Vec::new();
        while let Some(name) = self.name() {
            names.push(name);
            if self.eat_punct('(') {
                let mut depth = 1usize;
                while depth > 0
                    && let Some(t) = self.tokens.get(self.at)
                {
                    self.at += 1;
                    match &self.sql[t.start..t.end] {
                        "(" => depth += 1,
                        ")" => depth -= 1,
                        _ => {}
                    }
                }
            }
            if !self.eat_punct(',') {
                break;
            }
        }
        names
    }

    /// `USER MAPPING [IF [NOT] EXISTS] FOR …` is next, eaten: unlike `USER name`, a mapping
    /// belongs to a foreign server of this database.
    fn eat_user_mapping(&mut self) -> bool {
        let word = |i: usize| {
            self.tokens
                .get(self.at + i)
                .filter(|t| t.kind == PgTokenKind::Word)
                .map(|t| self.sql[t.start..t.end].to_ascii_lowercase())
        };
        let hit = word(0).as_deref() == Some("user")
            && word(1).as_deref() == Some("mapping")
            && matches!(word(2).as_deref(), Some("for" | "if"));
        self.at += if hit { 2 } else { 0 };
        hit
    }

    /// The `INSERT`, `UPDATE` and `DELETE` of a `WITH` statement: those right after a `(` (a
    /// part, `AS (DELETE …)`) or a `)` (the main statement after the last part).
    fn data_changes(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        for i in 1..self.tokens.len() {
            let (before, t) = (&self.tokens[i - 1], &self.tokens[i]);
            let after_paren = before.kind == PgTokenKind::Punct
                && matches!(&self.sql[before.start..before.end], "(" | ")");
            let verb = &self.sql[t.start..t.end];
            if after_paren
                && t.kind == PgTokenKind::Word
                && ["insert", "update", "delete"]
                    .iter()
                    .any(|v| verb.eq_ignore_ascii_case(v))
            {
                self.at = i;
                match dml(self) {
                    Effect::Other => {}
                    effect => effects.push(effect),
                }
            }
        }
        effects
    }

    /// `IF EXISTS` / `IF NOT EXISTS`.
    fn eat_if(&mut self) {
        if self.eat("if") {
            self.eat("not");
            self.eat("exists");
        }
    }

    /// A name, possibly schema-qualified and quoted, without the quotes: the tokens that touch.
    fn name(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut end = None;
        while let Some(t) = self.tokens.get(self.at) {
            if end.is_some_and(|e| e != t.start)
                || !matches!(t.kind, PgTokenKind::Word | PgTokenKind::Quoted)
            {
                break;
            }
            let text = &self.sql[t.start..t.end];
            match text.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                Some(quoted) => out.push_str(&quoted.replace("\"\"", "\"")),
                None => out.push_str(text),
            }
            end = Some(t.end);
            self.at += 1;
        }
        (!out.is_empty()).then_some(out)
    }
}

/// The start of `statement` as text, cut at a character boundary.
fn head_text(statement: &[u8]) -> String {
    String::from_utf8_lossy(&statement[..statement.len().min(HEAD)]).into_owned()
}

/// What the object kinds listed in a scan are called.
const CREATED: [&str; 10] = [
    "table",
    "view",
    "sequence",
    "type",
    "domain",
    "function",
    "procedure",
    "schema",
    "extension",
    "trigger",
];
/// Statements about these reach beyond the database.
const SERVER_WIDE: [&str; 5] = ["database", "role", "user", "group", "tablespace"];

/// Privileges on these reach beyond the database.
const GRANT_SERVER_WIDE: [&str; 3] = ["DATABASE", "TABLESPACE", "PARAMETER"];
/// What may follow `GRANT … ON` before the object's name; without one it is a table.
const GRANT_KINDS: [&str; 14] = [
    "table",
    "sequence",
    "database",
    "domain",
    "foreign",
    "function",
    "procedure",
    "routine",
    "language",
    "large",
    "parameter",
    "schema",
    "tablespace",
    "type",
];

/// Looks at the head of a statement (from the splitter, so comments are gone). Everything past
/// the first few words is left unread, so a huge INSERT costs one word; only `DELETE`, `GRANT`,
/// `REVOKE` and `WITH`, decided by a later word, are read whole.
///
/// What a `DO` block or a called procedure or function changes is not read: a `DO` block and a
/// `CALL` are listed as changes without it, and a `SELECT f()` not at all (a dump's `setval`
/// would fill the list).
fn classify(statement: &[u8]) -> Effect {
    if statement.starts_with(b"\\") {
        return Effect::Outside(String::from_utf8_lossy(statement).into_owned());
    }
    let text = head_text(statement);
    let whole;
    let mut head = Head::new(&text);
    if matches!(
        head.peek().as_deref(),
        Some("delete" | "grant" | "revoke" | "with")
    ) {
        whole = String::from_utf8_lossy(statement);
        head = Head::new(&whole);
    }
    let outside = |what: &str, name: Option<String>| {
        Effect::Outside(match name {
            Some(name) => format!("{what} {name}"),
            None => what.to_string(),
        })
    };
    match head.peek().as_deref() {
        Some("create") => {
            head.eat("create");
            if head.eat_user_mapping() {
                return Effect::Other;
            }
            if head.eat("or") {
                head.eat("replace");
            }
            head.eat_any(&["global", "local", "temporary", "temp", "unlogged"]);
            head.eat("recursive");
            let materialized = head.eat("materialized");
            if let Some(kind) = head.eat_any(&SERVER_WIDE) {
                return outside(&format!("CREATE {}", kind.to_uppercase()), head.name());
            }
            let kind = if materialized && head.eat("view") {
                "MATERIALIZED VIEW"
            } else {
                match head.eat_any(&CREATED) {
                    Some(kind) => kind_label(kind),
                    None => return Effect::Other,
                }
            };
            head.eat_if();
            head.name().map_or(Effect::Other, |name| {
                Effect::Created(format!("{kind} {name}"))
            })
        }
        Some("drop") => {
            head.eat("drop");
            if head.eat_user_mapping() {
                head.eat_if();
                head.eat("for");
                return Effect::Dropped(vec![format!(
                    "DROP USER MAPPING FOR {}",
                    head.name().unwrap_or_default()
                )]);
            }
            if let Some(kind) = head.eat_any(&SERVER_WIDE) {
                head.eat_if();
                return outside(&format!("DROP {}", kind.to_uppercase()), head.name());
            }
            let Some(kind) = head.kind() else {
                return Effect::Other;
            };
            head.eat_if();
            let names = head.names();
            if names.is_empty() {
                Effect::Other
            } else {
                Effect::Dropped(names.iter().map(|n| format!("DROP {kind} {n}")).collect())
            }
        }
        Some("alter") => {
            head.eat("alter");
            if head.eat("system") {
                return Effect::Outside("ALTER SYSTEM".into());
            }
            if head.eat_user_mapping() {
                head.eat("for");
                return Effect::Changed(vec![format!(
                    "ALTER USER MAPPING FOR {}",
                    head.name().unwrap_or_default()
                )]);
            }
            if let Some(kind) = head.eat_any(&SERVER_WIDE) {
                return outside(&format!("ALTER {}", kind.to_uppercase()), head.name());
            }
            let Some(kind) = head.kind() else {
                return Effect::Other;
            };
            // `ALTER DEFAULT PRIVILEGES FOR ROLE … IN SCHEMA …` names no object.
            let name = if kind == "DEFAULT PRIVILEGES" {
                None
            } else {
                head.eat_if();
                head.eat("only");
                head.name()
            };
            Effect::Changed(vec![match name {
                Some(name) => format!("ALTER {kind} {name}"),
                None => format!("ALTER {kind}"),
            }])
        }
        Some("truncate") => {
            head.eat("truncate");
            head.eat("table");
            head.eat("only");
            Effect::Dropped(
                head.names()
                    .iter()
                    .map(|n| format!("TRUNCATE {n}"))
                    .collect(),
            )
        }
        Some("delete" | "update" | "insert") => dml(&mut head),
        Some("with") => {
            let mut effects = head.data_changes();
            match effects.len() {
                0 => Effect::Other,
                1 => effects.remove(0),
                _ => Effect::Many(effects),
            }
        }
        Some("do") => Effect::Changed(vec!["DO".into()]),
        Some("call") => {
            head.eat("call");
            head.name().map_or(Effect::Other, |name| {
                Effect::Changed(vec![format!("CALL {name}")])
            })
        }
        Some(verb @ ("grant" | "revoke")) => {
            let verb = verb.to_uppercase();
            head.at += 1;
            let start = head.at;
            if head.skip_to(&["on"]).is_none() {
                // `GRANT role TO role`: membership is cluster-wide, like `ALTER ROLE`.
                head.at = start;
                if head.eat_any(&["admin", "inherit", "set"]).is_some() {
                    head.eat("option");
                    head.eat("for");
                }
                let roles = head.names();
                return if roles.is_empty() {
                    Effect::Other
                } else {
                    Effect::Outside(format!("{verb} {}", roles.join(", ")))
                };
            }
            let object = if head.eat("all") {
                // `ON ALL TABLES IN SCHEMA s`.
                let what = head.peek().unwrap_or_default().to_uppercase();
                head.at += 1;
                head.eat("in");
                head.eat("schema");
                vec![format!("ALL {what} IN SCHEMA {}", head.names().join(", "))]
            } else {
                let kind = match head.peek() {
                    Some(word) if GRANT_KINDS.contains(&word.as_str()) => head.kind(),
                    _ => None,
                }
                .unwrap_or_else(|| "TABLE".into());
                if GRANT_SERVER_WIDE.contains(&kind.as_str()) {
                    return outside(&format!("{verb} ON {kind}"), head.name());
                }
                head.names().iter().map(|n| format!("{kind} {n}")).collect()
            };
            if object.is_empty() {
                Effect::Other
            } else {
                Effect::Changed(object.iter().map(|o| format!("{verb} ON {o}")).collect())
            }
        }
        Some("copy") if copies_stdin(statement) => {
            head.eat("copy");
            head.name().map_or(Effect::Other, Effect::Loaded)
        }
        _ => Effect::Other,
    }
}

/// `INSERT INTO t`, `UPDATE t` or `DELETE FROM t [WHERE …]` at the head.
fn dml(head: &mut Head<'_>) -> Effect {
    match head.peek().as_deref() {
        Some("insert") => {
            head.eat("insert");
            head.eat("into");
            head.name().map_or(Effect::Other, Effect::Loaded)
        }
        Some("update") => {
            head.eat("update");
            head.eat("only");
            head.name().map_or(Effect::Other, |name| {
                Effect::Changed(vec![format!("UPDATE {name}")])
            })
        }
        Some("delete") => {
            head.eat("delete");
            head.eat("from");
            head.eat("only");
            let Some(name) = head.name() else {
                return Effect::Other;
            };
            let name = format!("DELETE FROM {name}");
            if head.skip_to(&["where"]).is_some() {
                Effect::Changed(vec![name])
            } else {
                Effect::Dropped(vec![name])
            }
        }
        _ => Effect::Other,
    }
}

/// The scan's name of an object kind: `TABLE`, `FUNCTION`, …
fn kind_label(kind: &str) -> &'static str {
    match kind {
        "table" => "TABLE",
        "view" => "VIEW",
        "sequence" => "SEQUENCE",
        "type" => "TYPE",
        "domain" => "DOMAIN",
        "function" => "FUNCTION",
        "procedure" => "PROCEDURE",
        "schema" => "SCHEMA",
        "extension" => "EXTENSION",
        _ => "TRIGGER",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(sql: &str) -> Effect {
        classify(sql.as_bytes())
    }

    fn created(name: &str) -> Effect {
        Effect::Created(name.into())
    }

    fn dropped(names: &[&str]) -> Effect {
        Effect::Dropped(names.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn creates_are_named_with_their_kind_and_unquoted_name() {
        assert_eq!(
            effect("CREATE TABLE public.orders (id int)"),
            created("TABLE public.orders")
        );
        assert_eq!(
            effect("create table if not exists \"My Schema\".\"it\"\"s\" (a int)"),
            created("TABLE My Schema.it\"s")
        );
        assert_eq!(
            effect("CREATE OR REPLACE VIEW s.v AS SELECT 1"),
            created("VIEW s.v")
        );
        assert_eq!(
            effect("CREATE MATERIALIZED VIEW s.m AS SELECT 1 WITH NO DATA"),
            created("MATERIALIZED VIEW s.m")
        );
        assert_eq!(
            effect(
                "CREATE OR REPLACE FUNCTION s.f(a int) RETURNS int AS $$ SELECT 1 $$ LANGUAGE sql"
            ),
            created("FUNCTION s.f")
        );
        assert_eq!(effect("CREATE TEMP TABLE t (a int)"), created("TABLE t"));
        assert_eq!(effect("CREATE UNIQUE INDEX i ON t (a)"), Effect::Other);
        assert_eq!(effect("CREATE SCHEMA IF NOT EXISTS s"), created("SCHEMA s"));
    }

    #[test]
    fn drops_and_truncates_are_listed_per_name() {
        assert_eq!(
            effect("DROP TABLE IF EXISTS s.a, \"b\" CASCADE"),
            dropped(&["DROP TABLE s.a", "DROP TABLE b"])
        );
        assert_eq!(
            effect("DROP MATERIALIZED VIEW IF EXISTS s.m"),
            dropped(&["DROP MATERIALIZED VIEW s.m"])
        );
        assert_eq!(
            effect("DROP FUNCTION IF EXISTS s.f(integer)"),
            dropped(&["DROP FUNCTION s.f"])
        );
        assert_eq!(
            effect("TRUNCATE TABLE ONLY s.a, s.b"),
            dropped(&["TRUNCATE s.a", "TRUNCATE s.b"])
        );
        assert_eq!(
            effect("DROP TEXT SEARCH CONFIGURATION IF EXISTS s.c"),
            dropped(&["DROP TEXT SEARCH CONFIGURATION s.c"])
        );
        assert_eq!(
            effect("DROP FUNCTION s.f(int, text), s.g()"),
            dropped(&["DROP FUNCTION s.f", "DROP FUNCTION s.g"])
        );
    }

    fn changed(names: &[&str]) -> Effect {
        Effect::Changed(names.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn a_delete_changes_rows_when_it_has_a_top_level_where_and_drops_them_without() {
        assert_eq!(
            effect("DELETE FROM s.a WHERE id = 1"),
            changed(&["DELETE FROM s.a"])
        );
        assert_eq!(
            effect("delete from only \"S\".\"a b\" as x using t where x.id = t.id"),
            changed(&["DELETE FROM S.a b"])
        );
        assert_eq!(effect("DELETE FROM s.a"), dropped(&["DELETE FROM s.a"]));
        // A WHERE inside a string or a subquery leaves every row of the table in reach.
        assert_eq!(
            effect("DELETE FROM a RETURNING 'where', (SELECT 1 WHERE true)"),
            dropped(&["DELETE FROM a"])
        );
        assert_eq!(
            effect("DELETE FROM a USING (SELECT id FROM b WHERE b.x) AS c"),
            dropped(&["DELETE FROM a"])
        );
        // The WHERE of a long DELETE lies past the head the other statements are read by.
        let long = format!("DELETE FROM a {} WHERE true", "/**/ ".repeat(HEAD));
        assert_eq!(effect(&long), changed(&["DELETE FROM a"]));
    }

    #[test]
    fn updates_alters_and_object_privileges_change_existing_objects() {
        for (sql, text) in [
            ("UPDATE ONLY \"s\".\"t\" SET a = 1", "UPDATE s.t"),
            ("update t set a = 1", "UPDATE t"),
            (
                "ALTER TABLE IF EXISTS ONLY s.t DROP COLUMN a",
                "ALTER TABLE s.t",
            ),
            ("ALTER VIEW s.v RENAME TO w", "ALTER VIEW s.v"),
            (
                "ALTER FUNCTION s.f(integer) OWNER TO bob",
                "ALTER FUNCTION s.f",
            ),
            (
                "ALTER MATERIALIZED VIEW s.m SET SCHEMA x",
                "ALTER MATERIALIZED VIEW s.m",
            ),
            (
                "ALTER DEFAULT PRIVILEGES IN SCHEMA s GRANT SELECT ON TABLES TO app",
                "ALTER DEFAULT PRIVILEGES",
            ),
            (
                "GRANT SELECT, UPDATE (a, b) ON s.t TO app",
                "GRANT ON TABLE s.t",
            ),
            (
                "REVOKE ALL ON FUNCTION s.f(int) FROM PUBLIC",
                "REVOKE ON FUNCTION s.f",
            ),
            (
                "GRANT USAGE ON SCHEMA \"My S\" TO app",
                "GRANT ON SCHEMA My S",
            ),
            (
                "GRANT SELECT ON ALL TABLES IN SCHEMA s TO app",
                "GRANT ON ALL TABLES IN SCHEMA s",
            ),
            (
                "REVOKE GRANT OPTION FOR SELECT ON SEQUENCE s.q FROM app",
                "REVOKE ON SEQUENCE s.q",
            ),
        ] {
            assert_eq!(effect(sql), changed(&[text]), "{sql}");
        }
        assert_eq!(
            effect("GRANT SELECT ON TABLE a, s.b TO app"),
            changed(&["GRANT ON TABLE a", "GRANT ON TABLE s.b"])
        );
    }

    #[test]
    fn the_data_changes_of_a_with_statement_are_listed() {
        assert_eq!(
            effect(
                "WITH gone AS (DELETE FROM s.a WHERE id < 10 RETURNING *) \
                 INSERT INTO s.archive SELECT * FROM gone"
            ),
            Effect::Many(vec![
                changed(&["DELETE FROM s.a"]),
                Effect::Loaded("s.archive".into()),
            ])
        );
        // The DELETE of a part ends at its `)`: the WHERE after it belongs to the main statement.
        assert_eq!(
            effect(
                "WITH x AS MATERIALIZED (DELETE FROM a RETURNING id) \
                 UPDATE b SET n = 0 FROM x WHERE b.id = x.id"
            ),
            Effect::Many(vec![dropped(&["DELETE FROM a"]), changed(&["UPDATE b"])])
        );
        assert_eq!(
            effect("WITH RECURSIVE r(n) AS (SELECT 1) DELETE FROM t WHERE n IN (SELECT n FROM r)"),
            changed(&["DELETE FROM t"])
        );
        // An UPDATE that is not a statement: a locking clause, an upsert.
        for sql in [
            "WITH x AS (SELECT * FROM t FOR UPDATE) SELECT * FROM x",
            "WITH x AS (SELECT 1) SELECT * FROM x",
        ] {
            assert_eq!(effect(sql), Effect::Other, "{sql}");
        }
        assert_eq!(
            effect(
                "WITH v(a) AS (VALUES (1)) INSERT INTO t SELECT a FROM v \
                 ON CONFLICT (a) DO UPDATE SET a = 2"
            ),
            Effect::Loaded("t".into())
        );
    }

    #[test]
    fn do_blocks_and_procedure_calls_are_listed_without_what_they_change() {
        assert_eq!(
            effect("DO $$ BEGIN DELETE FROM t; END $$"),
            changed(&["DO"])
        );
        assert_eq!(effect("CALL s.purge(30)"), changed(&["CALL s.purge"]));
        assert_eq!(effect("SELECT pg_catalog.setval('s.q', 5)"), Effect::Other);
    }

    #[test]
    fn user_mappings_belong_to_the_database() {
        assert_eq!(
            effect("CREATE USER MAPPING IF NOT EXISTS FOR app SERVER remote OPTIONS (user 'x')"),
            Effect::Other
        );
        assert_eq!(
            effect("ALTER USER MAPPING FOR \"App\" SERVER remote OPTIONS (SET user 'y')"),
            changed(&["ALTER USER MAPPING FOR App"])
        );
        assert_eq!(
            effect("DROP USER MAPPING IF EXISTS FOR CURRENT_USER SERVER remote"),
            dropped(&["DROP USER MAPPING FOR CURRENT_USER"])
        );
        // A role called `mapping` is still a role.
        assert_eq!(
            effect("CREATE USER mapping"),
            Effect::Outside("CREATE USER mapping".into())
        );
    }

    #[test]
    fn inserts_name_their_table() {
        assert_eq!(
            effect("INSERT INTO \"s\".\"t\" (a) VALUES (1)"),
            Effect::Loaded("s.t".into())
        );
        assert_eq!(
            effect("insert into t values (1)"),
            Effect::Loaded("t".into())
        );
    }

    #[test]
    fn what_reaches_beyond_the_database_or_is_a_psql_command_is_outside() {
        for (sql, text) in [
            ("\\connect shop", "\\connect shop"),
            ("CREATE DATABASE shop2", "CREATE DATABASE shop2"),
            ("DROP DATABASE IF EXISTS shop2", "DROP DATABASE shop2"),
            ("ALTER ROLE app SET search_path = x", "ALTER ROLE app"),
            ("CREATE USER bob", "CREATE USER bob"),
            ("ALTER SYSTEM SET work_mem = '1GB'", "ALTER SYSTEM"),
            ("GRANT pg_read_all_data TO app", "GRANT pg_read_all_data"),
            ("GRANT a, \"B\" TO app WITH ADMIN OPTION", "GRANT a, B"),
            ("REVOKE ADMIN OPTION FOR admins FROM bob", "REVOKE admins"),
            (
                "GRANT CONNECT ON DATABASE shop TO app",
                "GRANT ON DATABASE shop",
            ),
            (
                "REVOKE CREATE ON TABLESPACE fast FROM app",
                "REVOKE ON TABLESPACE fast",
            ),
        ] {
            assert_eq!(effect(sql), Effect::Outside(text.into()), "{sql}");
        }
        // COPY FROM STDIN loads rows like an INSERT; any other COPY runs unlisted.
        assert_eq!(
            effect("COPY s.t (a, b) FROM stdin"),
            Effect::Loaded("s.t".into())
        );
        assert_eq!(effect("COPY (SELECT 1) TO '/tmp/x'"), Effect::Other);
        assert_eq!(effect("SET search_path = ''"), Effect::Other);
    }

    #[test]
    fn a_copy_is_probed_with_a_select_of_its_table_and_columns() {
        assert_eq!(
            copy_probe("COPY public.t (a, \"b c\") FROM stdin").as_deref(),
            Some("SELECT a, \"b c\" FROM public.t LIMIT 0")
        );
        assert_eq!(
            copy_probe("copy \"S\".\"t\"(a,b) from stdin with (format csv)").as_deref(),
            Some("SELECT a, b FROM \"S\".\"t\" LIMIT 0")
        );
        assert_eq!(
            copy_probe("COPY t FROM stdin").as_deref(),
            Some("SELECT * FROM t LIMIT 0")
        );
        // Anything but plain names in the list is left to the server.
        assert_eq!(copy_probe("COPY t (a, (SELECT 1)) FROM stdin"), None);
        assert_eq!(copy_probe("COPY (SELECT 1) TO stdout"), None);
    }

    #[test]
    fn a_huge_statement_is_classified_from_its_head() {
        let mut sql = b"INSERT INTO s.t VALUES ('".to_vec();
        sql.extend(std::iter::repeat_n(b'x', 5_000_000));
        sql.extend_from_slice(b"')");
        assert_eq!(classify(&sql), Effect::Loaded("s.t".into()));
    }
}
