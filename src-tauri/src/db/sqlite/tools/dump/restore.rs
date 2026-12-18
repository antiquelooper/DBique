//! Restore: runs a `.sql` file on the database file in one transaction, so a statement that fails
//! or a cancel leaves the database as it was. A scan comes first and says what the file would do,
//! so the user decides with that in front of them. Files from DBique's dump and from the sqlite3
//! shell's `.dump` both load: their own `BEGIN TRANSACTION` and `COMMIT` are not run (the restore
//! is one transaction already), and a `PRAGMA foreign_keys` they start with runs before the
//! transaction begins, the only place it takes effect.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::splitter::{Splitter, is_word};
use crate::db::elapsed_ms;
use crate::db::mysql::dump::Picks;
use crate::db::mysql::dump::restore::RestoreReport;
use crate::db::mysql::exec::Job;
use crate::db::postgres::tools::dump::restore::{
    RestorePick, RestoreScan, preview, push, push_once,
};
use crate::db::protect;
use crate::db::sqlite::{Db, MAIN, query_error};
use crate::error::{AppError, Result};
use crate::store::Kind;

/// Bytes of a statement `classify` reads: its head names the verb and the object.
const HEAD: usize = 300;
/// Editors on Windows like to start UTF-8 files with a byte order mark.
const BOM: &[u8] = b"\xEF\xBB\xBF";
/// What a restore that did not finish leaves.
const UNCHANGED: &str = "Nothing was changed.";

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
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)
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
    fn next(&mut self) -> Result<Option<Vec<u8>>> {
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

/// Reads the whole file once and reports what its statements do, in the lists PostgreSQL's
/// restore uses. Nothing runs.
pub fn scan(path: &Path) -> Result<RestoreScan> {
    let bytes = std::fs::metadata(path)
        .map_err(|e| AppError::Invalid(format!("Cannot open {}: {e}", path.display())))?
        .len();
    let mut statements = Statements::open(path)?;
    let mut scan = RestoreScan {
        file_name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        bytes,
        ..RestoreScan::default()
    };
    // A table many statements load or change is listed once.
    let (mut loaded, mut changed) = (HashSet::new(), HashSet::new());
    while let Some(statement) = statements.next()? {
        scan.statements += 1;
        match classify(&statement) {
            Effect::Created(name) => push(&mut scan.created, name),
            Effect::Dropped(name) => push(&mut scan.dropped, name),
            Effect::Loaded(name) => push_once(&mut scan.loaded, &mut loaded, name),
            Effect::Changed(name) => push_once(&mut scan.changed, &mut changed, name),
            Effect::Outside(text) => push(&mut scan.outside, text),
            Effect::ForeignKeys | Effect::Other => {}
        }
    }
    Ok(scan)
}

/// Files the user picked, by token.
static PICKS: Picks = Picks::new();

/// Scans a file the user picked and remembers it for `run`.
pub async fn pick(path: PathBuf) -> Result<RestorePick> {
    let (scan, path) = tokio::task::spawn_blocking(move || scan(&path).map(|s| (s, path)))
        .await
        .map_err(AppError::internal)??;
    Ok(RestorePick {
        token: PICKS.remember(path)?,
        scan,
    })
}

/// Runs the file behind `token` (from `pick`; a token works once). The frontend asks for
/// confirmation first.
pub async fn run(db: &Db, token: &str, job: &Job) -> Result<RestoreReport> {
    restore_with(db, &PICKS.take(token)?, job).await
}

/// Runs the statements of the SQL file at `path` in order, all in one transaction: the first
/// that fails rolls it back and is named in the error, as does cancelling `job`. Statements are
/// numbered from 1 as they appear in the file, the ones not run included.
pub async fn restore_with(db: &Db, path: &Path, job: &Job) -> Result<RestoreReport> {
    let started = Instant::now();
    // Before the database opens: an unreadable file must not touch it.
    let mut statements = Statements::open(path)?;
    let mut report = RestoreReport {
        path: path.display().to_string(),
        database: MAIN.into(),
        statements: 0,
        skipped: 0,
        failed: 0,
        failures: Vec::new(),
        elapsed_ms: 0,
    };
    let run = job.clone();
    let attached: Vec<String> = db.schemas().skip(1).map(String::from).collect();
    let outcome = db
        .with(move |c| {
            // The file's names are unqualified: one that `main` lacks must not resolve to a
            // table of the same name in an attached file and write there.
            for schema in &attached {
                c.execute("DETACH DATABASE ?1", [schema])
                    .map_err(query_error)?;
            }
            run.on_sqlite(c);
            load(c, &mut statements, &run, &mut report).map(|()| report)
        })
        .await;
    let mut report = job.finish(outcome, UNCHANGED)?;
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

fn load(
    c: &Connection,
    statements: &mut Statements,
    job: &Job,
    report: &mut RestoreReport,
) -> Result<()> {
    // Rolled back when dropped, on every way out but the commit.
    let mut transaction: Option<Transaction<'_>> = None;
    while let Some(statement) = statements.next()? {
        job.check()?;
        report.statements += 1;
        let effect = classify(&statement);
        if matches!(effect, Effect::Outside(_)) {
            report.skipped += 1;
            continue;
        }
        if transaction.is_none() && effect != Effect::ForeignKeys {
            // The write lock at once: another program writing halfway through would fail it late.
            transaction = Some(
                Transaction::new_unchecked(c, TransactionBehavior::Immediate)
                    .map_err(query_error)?,
            );
        }
        let number = report.statements;
        execute(c, statement).map_err(|message| {
            AppError::Query(format!("Statement {number} failed: {message}\n{UNCHANGED}"))
        })?;
    }
    if let Some(transaction) = transaction {
        transaction
            .commit()
            .map_err(|e| AppError::Query(format!("{}\n{UNCHANGED}", query_error(e))))?;
    }
    Ok(())
}

/// Runs one statement through all its rows. The failure is SQLite's error and the start of the
/// statement, so the user can find it.
fn execute(c: &Connection, statement: Vec<u8>) -> std::result::Result<(), String> {
    let sql = String::from_utf8(statement).map_err(|e| {
        format!(
            "The statement is not valid UTF-8\n{}",
            preview(&String::from_utf8_lossy(e.as_bytes()))
        )
    })?;
    c.prepare(&sql)
        .and_then(|mut stmt| {
            let mut rows = stmt.raw_query();
            while rows.next()?.is_some() {}
            Ok(())
        })
        .map_err(|e| format!("{}\n{}", query_error(e), preview(&sql)))
}

/// What the scan and the restore need to know about a statement.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// `TABLE t`, `INDEX i`, `VIEW v`, `TRIGGER tr`.
    Created(String),
    /// `DROP TABLE t`, `DELETE FROM t` (no `WHERE`).
    Dropped(String),
    /// `INSERT` or `REPLACE` into this table.
    Loaded(String),
    /// `UPDATE t`, `ALTER TABLE t`, `DELETE FROM t` (with a `WHERE`), `PRAGMA name` that sets
    /// something.
    Changed(String),
    /// Not run: a transaction of the file's own (`BEGIN`, `COMMIT`, `END`, `ROLLBACK`), and
    /// `ATTACH`, `DETACH` (other files) and `VACUUM` (no transaction).
    Outside(String),
    /// `PRAGMA foreign_keys`: runs as it comes, before the transaction when nothing came first.
    ForeignKeys,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
enum Token {
    Word,
    /// `"…"`, `` `…` `` or `[…]`.
    Name,
    /// `'…'`, which SQLite also takes as a name where one belongs.
    Text,
    Punct,
}

/// The tokens at the head of a statement, read one at a time.
struct Head<'a> {
    tokens: Vec<(Token, &'a str)>,
    at: usize,
}

impl<'a> Head<'a> {
    /// Cuts `sql` the way SQLite's tokenizer delimits it, without whitespace and comments.
    fn new(sql: &'a str) -> Self {
        let b = sql.as_bytes();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let start = i;
            let kind = match b[i] {
                b'-' if b.get(i + 1) == Some(&b'-') => {
                    i = b[i..]
                        .iter()
                        .position(|&c| c == b'\n')
                        .map_or(b.len(), |n| i + n);
                    continue;
                }
                b'/' if b.get(i + 1) == Some(&b'*') => {
                    i = b[i + 2..]
                        .windows(2)
                        .position(|w| w == b"*/")
                        .map_or(b.len(), |n| i + n + 4);
                    continue;
                }
                c if c.is_ascii_whitespace() => {
                    i += 1;
                    continue;
                }
                quote @ (b'\'' | b'"' | b'`' | b'[') => {
                    let close = if quote == b'[' { b']' } else { quote };
                    i += 1;
                    while let Some(&c) = b.get(i) {
                        i += 1;
                        if c == close {
                            if close != b']' && b.get(i) == Some(&close) {
                                i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    if quote == b'\'' {
                        Token::Text
                    } else {
                        Token::Name
                    }
                }
                c if is_word(c) => {
                    i += b[i..].iter().take_while(|&&c| is_word(c)).count();
                    Token::Word
                }
                _ => {
                    i += 1;
                    Token::Punct
                }
            };
            tokens.push((kind, &sql[start..i]));
        }
        Self { tokens, at: 0 }
    }

    /// The next token's text when it is a bare word, in lower case.
    fn peek(&self) -> Option<String> {
        match self.tokens.get(self.at)? {
            (Token::Word, text) => Some(text.to_ascii_lowercase()),
            _ => None,
        }
    }

    fn eat(&mut self, word: &str) -> bool {
        let hit = self.peek().is_some_and(|w| w == word);
        self.at += usize::from(hit);
        hit
    }

    /// The first of `words` that is next, eaten.
    fn eat_any(&mut self, words: &[&'static str]) -> Option<&'static str> {
        let found = self
            .peek()
            .and_then(|p| words.iter().find(|w| **w == p).copied());
        self.at += usize::from(found.is_some());
        found
    }

    /// Moves to the next of `words` outside parentheses and returns it, uneaten.
    fn find(&mut self, words: &[&'static str]) -> Option<&'static str> {
        let mut depth = 0usize;
        while let Some(&(kind, text)) = self.tokens.get(self.at) {
            match (kind, text) {
                (Token::Punct, "(") => depth += 1,
                (Token::Punct, ")") => depth = depth.saturating_sub(1),
                (Token::Word, _) if depth == 0 => {
                    if let Some(w) = words.iter().find(|w| text.eq_ignore_ascii_case(w)) {
                        return Some(w);
                    }
                }
                _ => {}
            }
            self.at += 1;
        }
        None
    }

    /// `IF EXISTS` / `IF NOT EXISTS`.
    fn eat_if(&mut self) {
        if self.eat("if") {
            self.eat("not");
            self.eat("exists");
        }
    }

    /// A name, `schema.name` when qualified, without its quotes.
    fn name(&mut self) -> Option<String> {
        let mut out = self.part()?;
        while matches!(self.tokens.get(self.at), Some((Token::Punct, "."))) {
            self.at += 1;
            let Some(part) = self.part() else {
                break;
            };
            out.push('.');
            out.push_str(&part);
        }
        Some(out)
    }

    fn part(&mut self) -> Option<String> {
        let (kind, text) = *self.tokens.get(self.at)?;
        let name = match kind {
            Token::Word => text.to_string(),
            Token::Name | Token::Text => {
                let close = match text.as_bytes()[0] {
                    b'[' => "]",
                    b'`' => "`",
                    b'"' => "\"",
                    _ => "'",
                };
                let inner = text[1..].strip_suffix(close).unwrap_or(&text[1..]);
                if close == "]" {
                    inner.to_string()
                } else {
                    inner.replace(&close.repeat(2), close)
                }
            }
            Token::Punct => return None,
        };
        self.at += 1;
        Some(name)
    }
}

/// Looks at the head of a statement (from the splitter, so no comment precedes it). Everything
/// past the first few words is left unread, so a huge INSERT costs one word; only `DELETE` and
/// `WITH`, decided by a later word, are read whole.
fn classify(statement: &[u8]) -> Effect {
    let text = String::from_utf8_lossy(&statement[..statement.len().min(HEAD)]);
    let whole;
    let mut head = Head::new(&text);
    if matches!(head.peek().as_deref(), Some("delete" | "with")) {
        whole = String::from_utf8_lossy(statement);
        head = Head::new(&whole);
    }
    let Some(verb) = head.peek() else {
        return Effect::Other;
    };
    head.at += 1;
    match verb.as_str() {
        "create" => {
            head.eat_any(&["temp", "temporary"]);
            head.eat_any(&["unique", "virtual"]);
            let Some(kind) = head.eat_any(&["table", "index", "view", "trigger"]) else {
                return Effect::Other;
            };
            head.eat_if();
            head.name().map_or(Effect::Other, |name| {
                Effect::Created(format!("{} {name}", kind.to_uppercase()))
            })
        }
        "drop" => {
            let Some(kind) = head.eat_any(&["table", "index", "view", "trigger"]) else {
                return Effect::Other;
            };
            head.eat_if();
            head.name().map_or(Effect::Other, |name| {
                Effect::Dropped(format!("DROP {} {name}", kind.to_uppercase()))
            })
        }
        "alter" if head.eat("table") => head.name().map_or(Effect::Other, |name| {
            Effect::Changed(format!("ALTER TABLE {name}"))
        }),
        "insert" | "replace" | "update" | "delete" => {
            head.at -= 1;
            dml(&mut head)
        }
        // SQLite's `WITH` parts only read; the statement after them is what writes.
        "with" => match head.find(&["insert", "replace", "update", "delete"]) {
            Some(_) => dml(&mut head),
            None => Effect::Other,
        },
        "pragma" => {
            let name = head.name().unwrap_or_default().to_ascii_lowercase();
            let name = name.rsplit('.').next().unwrap_or_default();
            if name == "foreign_keys" {
                Effect::ForeignKeys
            } else if protect::is_write(Kind::Sqlite, &text) {
                Effect::Changed(format!("PRAGMA {name}"))
            } else {
                Effect::Other
            }
        }
        // `ROLLBACK TO` a savepoint stays inside the restore's transaction.
        "rollback" if head.find(&["to"]).is_some() => Effect::Other,
        "begin" | "commit" | "end" | "rollback" | "vacuum" => Effect::Outside(verb.to_uppercase()),
        "attach" => Effect::Outside(match head.find(&["as"]) {
            Some(_) => {
                head.at += 1;
                format!("ATTACH {}", head.name().unwrap_or_default())
            }
            None => "ATTACH".into(),
        }),
        "detach" => {
            head.eat("database");
            Effect::Outside(format!("DETACH {}", head.name().unwrap_or_default()))
        }
        _ => Effect::Other,
    }
}

/// `INSERT INTO t`, `REPLACE INTO t`, `UPDATE t` or `DELETE FROM t [WHERE …]` at the head.
fn dml(head: &mut Head<'_>) -> Effect {
    match head.eat_any(&["insert", "replace", "update", "delete"]) {
        Some(verb @ ("insert" | "update")) => {
            // `INSERT OR REPLACE INTO`, `UPDATE OR IGNORE`.
            if head.eat("or") {
                head.at += 1;
            }
            if verb == "update" {
                return head.name().map_or(Effect::Other, |name| {
                    Effect::Changed(format!("UPDATE {name}"))
                });
            }
            head.eat("into");
            head.name().map_or(Effect::Other, Effect::Loaded)
        }
        Some("replace") => {
            head.eat("into");
            head.name().map_or(Effect::Other, Effect::Loaded)
        }
        Some(_) => {
            head.eat("from");
            let Some(name) = head.name() else {
                return Effect::Other;
            };
            let name = format!("DELETE FROM {name}");
            if head.find(&["where"]).is_some() {
                Effect::Changed(name)
            } else {
                Effect::Dropped(name)
            }
        }
        None => Effect::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(sql: &str) -> Effect {
        classify(sql.as_bytes())
    }

    #[test]
    fn creates_drops_and_loads_name_the_object() {
        let created = |s: &str| Effect::Created(s.into());
        assert_eq!(of("CREATE TABLE t (a)"), created("TABLE t"));
        assert_eq!(
            of("create temp table if not exists \"a \"\"b\"\" c\" (x)"),
            created("TABLE a \"b\" c")
        );
        assert_eq!(
            of("CREATE TABLE IF NOT EXISTS [x y](a)"),
            created("TABLE x y")
        );
        assert_eq!(
            of("CREATE UNIQUE INDEX main.i ON t (lower(a)) WHERE a > 0"),
            created("INDEX main.i")
        );
        assert_eq!(
            of("CREATE VIRTUAL TABLE `f``t` USING fts5(body)"),
            created("TABLE f`t")
        );
        assert_eq!(of("CREATE VIEW 'v' AS SELECT 1"), created("VIEW v"));
        assert_eq!(
            of("CREATE TRIGGER tr AFTER DELETE ON t BEGIN DELETE FROM u; END"),
            created("TRIGGER tr")
        );
        assert_eq!(
            of("DROP TABLE IF EXISTS main.t"),
            Effect::Dropped("DROP TABLE main.t".into())
        );
        assert_eq!(of("DROP INDEX i"), Effect::Dropped("DROP INDEX i".into()));
        for insert in [
            "INSERT INTO t VALUES(1,'a')",
            "insert or replace into \"t\" (a) values (1)",
            "INSERT INTO \"t\"(rowid,\"a\") VALUES(3,'x')",
            "REPLACE INTO t SELECT * FROM u",
            "WITH x(a) AS (SELECT 1) INSERT INTO t SELECT a FROM x",
        ] {
            assert_eq!(of(insert), Effect::Loaded("t".into()), "{insert}");
        }
    }

    #[test]
    fn a_delete_without_where_empties_and_other_writes_change() {
        assert_eq!(
            of("DELETE FROM sqlite_sequence"),
            Effect::Dropped("DELETE FROM sqlite_sequence".into())
        );
        // A `where` in a string or a subquery is not the statement's own.
        assert_eq!(
            of("DELETE FROM t RETURNING (SELECT 1 FROM u WHERE x = 'where')"),
            Effect::Dropped("DELETE FROM t".into())
        );
        assert_eq!(
            of("DELETE FROM sqlite_sequence WHERE name = 'u'"),
            Effect::Changed("DELETE FROM sqlite_sequence".into())
        );
        assert_eq!(
            of("WITH old AS (SELECT id FROM t) DELETE FROM t WHERE id IN old"),
            Effect::Changed("DELETE FROM t".into())
        );
        assert_eq!(
            of("UPDATE OR IGNORE t SET a = 1"),
            Effect::Changed("UPDATE t".into())
        );
        assert_eq!(
            of("ALTER TABLE t RENAME TO u"),
            Effect::Changed("ALTER TABLE t".into())
        );
        assert_eq!(
            of("PRAGMA main.user_version = 3"),
            Effect::Changed("PRAGMA user_version".into())
        );
        assert_eq!(
            of("PRAGMA writable_schema=ON"),
            Effect::Changed("PRAGMA writable_schema".into())
        );
    }

    #[test]
    fn the_files_own_transaction_and_what_reaches_beyond_it_do_not_run() {
        for (sql, listed) in [
            ("BEGIN TRANSACTION", "BEGIN"),
            ("COMMIT", "COMMIT"),
            ("END TRANSACTION", "END"),
            ("ROLLBACK", "ROLLBACK"),
            ("VACUUM", "VACUUM"),
            ("VACUUM INTO 'copy.db'", "VACUUM"),
            ("ATTACH DATABASE 'other.db' AS aux", "ATTACH aux"),
            ("attach 'a' || 'b.db' as \"x\"", "ATTACH x"),
            ("DETACH DATABASE aux", "DETACH aux"),
            ("DETACH aux", "DETACH aux"),
        ] {
            assert_eq!(of(sql), Effect::Outside(listed.into()), "{sql}");
        }
        assert_eq!(of("PRAGMA foreign_keys=OFF"), Effect::ForeignKeys);
        assert_eq!(of("pragma FOREIGN_KEYS = 1"), Effect::ForeignKeys);
        for other in [
            "ROLLBACK TO SAVEPOINT a",
            "ROLLBACK TRANSACTION TO a",
            "SAVEPOINT a",
            "RELEASE a",
            "SELECT * FROM t",
            "PRAGMA table_info(t)",
            "PRAGMA integrity_check",
            "ANALYZE",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "EXPLAIN DELETE FROM t",
        ] {
            assert_eq!(of(other), Effect::Other, "{other}");
        }
    }
}
