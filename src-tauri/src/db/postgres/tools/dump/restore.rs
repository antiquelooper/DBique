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

fn push(list: &mut NameList, name: String) {
    list.total += 1;
    if list.names.len() < SCAN_NAMES {
        list.names.push(name);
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
    /// What `DROP`, `TRUNCATE` and `DELETE` remove, as `DROP TABLE public.orders`.
    pub dropped: NameList,
    /// Tables that `INSERT` and `COPY … FROM STDIN` add rows to, as `public.orders`, each once
    /// however many statements load it.
    pub loaded: NameList,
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
    // A table many statements load is listed once.
    let mut loaded = HashSet::new();
    while let Some(item) = statements.next().await? {
        scan.statements += 1;
        if matches!(item, Item::Copy(_)) {
            statements.skip_copy().await?;
        }
        match classify(item.text()) {
            Effect::Created(name) => push(&mut scan.created, name),
            Effect::Dropped(names) => names.into_iter().for_each(|n| push(&mut scan.dropped, n)),
            Effect::Loaded(name) => {
                if loaded.insert(name.clone()) {
                    push(&mut scan.loaded, name);
                }
            }
            Effect::Outside(text) => push(&mut scan.outside, text),
            Effect::Other => {}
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

fn preview(sql: &str) -> String {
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
    /// `DROP TABLE public.orders`, `TRUNCATE public.orders`, `DELETE FROM public.orders`.
    Dropped(Vec<String>),
    /// `INSERT` or `COPY … FROM STDIN` into this table.
    Loaded(String),
    /// Not run: it reaches beyond the database restored into, or is a psql command.
    Outside(String),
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

/// Looks at the head of a statement (from the splitter, so comments are gone). Everything past
/// the first few words is left unread, so a huge INSERT costs one word.
// shortcut: only the statements a dump or a typical migration holds are named; GRANT, ALTER
// TABLE and the like run unlisted, and `DELETE` is listed whether or not it has a WHERE.
fn classify(statement: &[u8]) -> Effect {
    if statement.starts_with(b"\\") {
        return Effect::Outside(String::from_utf8_lossy(statement).into_owned());
    }
    let text = head_text(statement);
    let mut head = Head::new(&text);
    let outside = |what: &str, name: Option<String>| {
        Effect::Outside(match name {
            Some(name) => format!("{what} {name}"),
            None => what.to_string(),
        })
    };
    match head.peek().as_deref() {
        Some("create") => {
            head.eat("create");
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
            if let Some(kind) = head.eat_any(&SERVER_WIDE) {
                head.eat_if();
                return outside(&format!("DROP {}", kind.to_uppercase()), head.name());
            }
            let Some(mut kind) = head.peek() else {
                return Effect::Other;
            };
            head.at += 1;
            if matches!(kind.as_str(), "materialized" | "foreign" | "event" | "text")
                && let Some(second) = head.peek()
            {
                kind = format!("{kind} {second}");
                head.at += 1;
            }
            head.eat_if();
            let mut names = Vec::new();
            while let Some(name) = head.name() {
                names.push(format!("DROP {} {name}", kind.to_uppercase()));
                if !head.eat_punct(',') {
                    break;
                }
            }
            if names.is_empty() {
                Effect::Other
            } else {
                Effect::Dropped(names)
            }
        }
        Some("alter") => {
            head.eat("alter");
            if head.eat("system") {
                return Effect::Outside("ALTER SYSTEM".into());
            }
            match head.eat_any(&SERVER_WIDE) {
                Some(kind) => outside(&format!("ALTER {}", kind.to_uppercase()), head.name()),
                None => Effect::Other,
            }
        }
        Some("truncate") => {
            head.eat("truncate");
            head.eat("table");
            head.eat("only");
            let mut names = Vec::new();
            while let Some(name) = head.name() {
                names.push(format!("TRUNCATE {name}"));
                if !head.eat_punct(',') {
                    break;
                }
            }
            Effect::Dropped(names)
        }
        Some("delete") => {
            head.eat("delete");
            head.eat("from");
            head.eat("only");
            head.name().map_or(Effect::Other, |name| {
                Effect::Dropped(vec![format!("DELETE FROM {name}")])
            })
        }
        Some("insert") => {
            head.eat("insert");
            head.eat("into");
            head.name().map_or(Effect::Other, Effect::Loaded)
        }
        Some("copy") if copies_stdin(statement) => {
            head.eat("copy");
            head.name().map_or(Effect::Other, Effect::Loaded)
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
    fn drops_truncates_and_deletes_are_listed_per_name() {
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
            effect("DELETE FROM s.a WHERE id = 1"),
            dropped(&["DELETE FROM s.a"])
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
