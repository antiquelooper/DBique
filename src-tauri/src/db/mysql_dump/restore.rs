//! Restore: runs a `.sql` file statement by statement. A scan comes first and says
//! what the file would do, so the user decides with that in front of them.

use std::collections::VecDeque;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use mysql_async::prelude::*;
use mysql_async::{Conn, Pool};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::splitter::Splitter;
use super::{millis, use_db};
use crate::db::mysql::{get_conn, quote_ident};
use crate::error::{AppError, Result};

/// Characters of a failed statement quoted in an error.
const STATEMENT_PREVIEW: usize = 200;
/// Names a scan lists per kind; the rest is only counted.
const SCAN_NAMES: usize = 200;
/// Failed statements a report lists; the rest is only counted.
const FAILURE_LIST: usize = 100;
/// Picked files remembered at once.
const MAX_PICKS: usize = 8;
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
    /// Tables a `DROP TABLE` removes.
    pub dropped: NameList,
    /// Tables a `CREATE TABLE` makes.
    pub created: NameList,
    /// Triggers, procedures, functions and events the file creates, as `TRIGGER name`.
    pub routines: NameList,
    /// `USE` and `CREATE`/`DROP`/`ALTER DATABASE` statements, as `USE name`.
    pub database_statements: NameList,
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
    /// Skip `USE` and `CREATE`/`DROP`/`ALTER DATABASE` statements, so the file cannot write
    /// into another database.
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
    /// `USE` and `DATABASE` statements left out.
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
    while let Some(statement) = statements.next().await? {
        scan.statements += 1;
        match classify(&statement) {
            Effect::Database(text) => scan.database_statements.push(text),
            Effect::DropTables(names) => names.into_iter().for_each(|n| scan.dropped.push(n)),
            Effect::CreateTable(name) => scan.created.push(name),
            Effect::CreateRoutine(text) => scan.routines.push(text),
            Effect::Other => {}
        }
    }
    Ok(scan)
}

/// Files the user picked, by token. The frontend only ever holds the token, so it cannot make
/// the backend run a path of its choosing.
static PICKS: Mutex<Vec<(String, PathBuf)>> = Mutex::new(Vec::new());

fn remember(path: PathBuf) -> Result<String> {
    let token = uuid::Uuid::new_v4().to_string();
    let mut picks = PICKS
        .lock()
        .map_err(|_| AppError::Internal("The restore state is unavailable".into()))?;
    picks.push((token.clone(), path));
    if picks.len() > MAX_PICKS {
        picks.remove(0);
    }
    Ok(token)
}

/// The path stays remembered: the dialog may be confirmed again after an error.
fn recall(token: &str) -> Result<PathBuf> {
    let picks = PICKS
        .lock()
        .map_err(|_| AppError::Internal("The restore state is unavailable".into()))?;
    picks
        .iter()
        .find(|(t, _)| t == token)
        .map(|(_, path)| path.clone())
        .ok_or_else(|| AppError::NotFound("The file is no longer selected; pick it again".into()))
}

/// Scans a file the user picked and remembers it for `run`.
pub async fn pick(path: PathBuf) -> Result<RestorePick> {
    let scan = scan(&path).await?;
    Ok(RestorePick {
        token: remember(path)?,
        scan,
    })
}

/// Runs the file behind `token` (from `pick`). The frontend asks for confirmation first.
pub async fn run(
    pool: &Pool,
    db: &str,
    token: &str,
    options: &RestoreOptions,
) -> Result<RestoreReport> {
    restore_with(pool, db, &recall(token)?, options).await
}

/// Runs the statements of the SQL file at `path` in order on one connection: in `db`, or in a
/// database created first. Stops at the first failure, or with `continue_on_errors` records it
/// and goes on. Statements are numbered from 1 as they appear in the file, skipped ones included.
pub async fn restore_with(
    pool: &Pool,
    db: &str,
    path: &Path,
    options: &RestoreOptions,
) -> Result<RestoreReport> {
    let started = Instant::now();
    // Before anything is created: an unreadable file must not leave an empty database behind.
    let mut statements = Statements::open(path).await?;
    // One connection for the whole file keeps the USE and the SETs the file makes in effect.
    let mut c = get_conn(pool).await?;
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
    use_db(&mut c, target).await?;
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
        if options.ignore_database_statements && matches!(classify(&statement), Effect::Database(_))
        {
            report.skipped += 1;
            continue;
        }
        let number = report.statements;
        let Err(refused) = run_statement(&mut c, statement).await else {
            continue;
        };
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
    report.elapsed_ms = millis(started);
    Ok(report)
}

struct Refused {
    /// The server's error and the start of the statement, so the user can find it.
    message: String,
    /// The connection failed rather than the server refusing the statement: nothing after it
    /// can run either, so even `continue_on_errors` stops.
    fatal: bool,
}

async fn run_statement(c: &mut Conn, statement: Vec<u8>) -> std::result::Result<(), Refused> {
    let sql = String::from_utf8(statement).map_err(|_| Refused {
        message: "the statement is not valid UTF-8".into(),
        fatal: false,
    })?;
    c.query_drop(&sql).await.map_err(|e| {
        let preview: String = sql.chars().take(STATEMENT_PREVIEW).collect();
        let more = if sql.chars().nth(STATEMENT_PREVIEW).is_some() {
            "…"
        } else {
            ""
        };
        Refused {
            message: format!("{e}\n{preview}{more}"),
            fatal: !matches!(e, mysql_async::Error::Server(_)),
        }
    })
}

/// What the scan and the database guard need to know about a statement.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// `USE db`, or `CREATE`/`DROP`/`ALTER DATABASE`: it picks, makes, removes or changes a
    /// database. Described as written, e.g. `USE shop`.
    Database(String),
    DropTables(Vec<String>),
    CreateTable(String),
    /// `TRIGGER name`, `PROCEDURE name`, `FUNCTION name` or `EVENT name`.
    CreateRoutine(String),
    Other,
}

/// Looks at the head of a statement (from the splitter, so comments outside `/*! */` are gone).
/// Everything past the first few words is left unread, so a huge INSERT costs one word.
fn classify(statement: &[u8]) -> Effect {
    let mut head = Head::new(statement);
    if head.eat("use") {
        return Effect::Database(format!("USE {}", head.name().unwrap_or_default()));
    }
    if head.eat("drop") {
        head.eat("temporary");
        if !head.eat("table") {
            return head.database("DROP");
        }
        head.if_exists();
        let mut names = Vec::new();
        while let Some(name) = head.name() {
            names.push(name);
            if !head.eat_punct(b',') {
                break;
            }
        }
        return Effect::DropTables(names);
    }
    if head.eat("alter") {
        return head.database("ALTER");
    }
    if head.eat("create") {
        if head.eat("or") {
            head.eat("replace");
        }
        head.eat("temporary");
        if head.eat("table") {
            head.if_exists();
            return head.name().map_or(Effect::Other, Effect::CreateTable);
        }
        if head.at_database() {
            return head.database("CREATE");
        }
        head.skip_options();
        for kind in ["TRIGGER", "PROCEDURE", "FUNCTION", "EVENT"] {
            if head.eat(kind) {
                head.if_exists();
                return head.name().map_or(Effect::Other, |name| {
                    Effect::CreateRoutine(format!("{kind} {name}"))
                });
            }
        }
    }
    Effect::Other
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
                b'/' if rest.starts_with(b"/*!") => {
                    let version = rest[3..].iter().take_while(|b| b.is_ascii_digit()).count();
                    self.rest = &rest[3 + version..];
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

    fn at_database(&mut self) -> bool {
        self.words
            .peek()
            .is_some_and(|word| word.is("database") || word.is("schema"))
    }

    /// `DATABASE|SCHEMA [IF [NOT] EXISTS] [name]` after `verb`; anything else (`DROP VIEW`,
    /// `ALTER TABLE`) is not a database statement.
    fn database(&mut self, verb: &str) -> Effect {
        if !self.at_database() {
            return Effect::Other;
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

    /// `[ALGORITHM=x] [DEFINER=user[@host]]` between `CREATE` and the object kind.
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

    #[test]
    fn lists_dropped_and_created_tables() {
        assert_eq!(
            classify(b"DROP TABLE IF EXISTS `users`"),
            Effect::DropTables(vec!["users".into()])
        );
        assert_eq!(
            classify(b"DROP TABLE a, `b c`, other.d CASCADE"),
            Effect::DropTables(vec!["a".into(), "b c".into(), "other.d".into()])
        );
        assert_eq!(
            classify(b"DROP TEMPORARY TABLE t"),
            Effect::DropTables(vec!["t".into()])
        );
        assert_eq!(
            classify(b"CREATE TABLE IF NOT EXISTS `db`.`t` (\n  `a` int\n)"),
            Effect::CreateTable("db.t".into())
        );
        assert_eq!(
            classify(b"CREATE TEMPORARY TABLE t (a int)"),
            Effect::CreateTable("t".into())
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

    #[test]
    fn a_picked_file_is_found_by_its_token_until_it_is_pushed_out() {
        let token = remember(PathBuf::from("a.sql")).unwrap();
        assert_eq!(recall(&token).unwrap(), PathBuf::from("a.sql"));
        assert_eq!(
            recall(&token).unwrap(),
            PathBuf::from("a.sql"),
            "not consumed"
        );
        assert!(matches!(recall("nope"), Err(AppError::NotFound(_))));
        for i in 0..MAX_PICKS {
            remember(PathBuf::from(format!("{i}.sql"))).unwrap();
        }
        assert!(recall(&token).is_err(), "the oldest pick is forgotten");
    }

    #[tokio::test]
    async fn scans_a_file_without_running_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dump.sql");
        std::fs::write(
            &path,
            "\u{feff}-- USE nope;\nUSE `other`;\nDROP TABLE IF EXISTS `a`;\nCREATE TABLE `a` (x int);\n\
             INSERT INTO `a` VALUES (1),(2);\nDELIMITER ;;\nCREATE DEFINER=`r`@`h` TRIGGER `t` BEFORE INSERT ON `a` FOR EACH ROW SET NEW.x = 1;;\nDELIMITER ;\n\
             CREATE DATABASE x;\n",
        )
        .unwrap();
        let scan = scan(&path).await.unwrap();
        assert_eq!(scan.file_name, "dump.sql");
        assert_eq!(scan.statements, 6);
        assert_eq!(scan.dropped.names, ["a"]);
        assert_eq!(scan.created.names, ["a"]);
        assert_eq!(scan.routines.names, ["TRIGGER t"]);
        assert_eq!(
            scan.database_statements.names,
            ["USE other", "CREATE DATABASE x"]
        );
    }
}
