//! Query history: what ran in a query tab, per connection. One JSON line per
//! statement in `<config>/history/<connection id>.jsonl`, appended and synced, cut back to the
//! newest `MAX_ENTRIES` once `TRIM_SLACK` more have piled up. Whether a connection records at
//! all is a preference kept beside the files (`enabled.json`), on when unset, read once and then
//! kept in memory (only this module writes it). Production connections never record: their
//! statements carry real data in their literals, and the file is plain text.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::store::{Connection, read_json, write_atomic};

/// Statements `list` returns per connection; the file may hold up to `TRIM_SLACK` more.
pub const MAX_ENTRIES: usize = 1000;
/// Rewriting the file costs a full read, write and sync (statements run to 20 KB), so it is
/// done once per this many appends instead of on every one past the cap.
const TRIM_SLACK: usize = 100;
/// Bytes of one statement that are kept, so one huge paste cannot fill the disk.
const MAX_STATEMENT: usize = 20_000;
const MAX_ERROR: usize = 500;
const DIR: &str = "history";
const PREFS_FILE: &str = "enabled.json";

// ponytail: one lock for every connection's file; per-connection locks if recording ever contends.
/// Also holds the lines of each file appended to since the app started, so an append need not
/// read the file to know when to trim it.
static LOCK: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

fn lock() -> MutexGuard<'static, BTreeMap<PathBuf, usize>> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

type Prefs = HashMap<String, bool>;

/// Each config folder's `enabled.json` as last read or written, so recording a statement does
/// not read the file. Its own lock: a preference check never waits behind a history file's sync.
static PREFS: LazyLock<Mutex<HashMap<PathBuf, Prefs>>> = LazyLock::new(Default::default);

/// The folder's preferences, read from the file the first time; the guard serializes changes.
fn prefs(dir: &Path) -> Result<(MutexGuard<'static, HashMap<PathBuf, Prefs>>, PathBuf)> {
    let mut all = PREFS.lock().unwrap_or_else(PoisonError::into_inner);
    let path = prefs_file(dir);
    if !all.contains_key(&path) {
        let read = read_json::<Prefs>(&path)?.unwrap_or_default();
        all.insert(path.clone(), read);
    }
    Ok((all, path))
}

/// One statement that ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// When it started: milliseconds since the Unix epoch.
    pub at: i64,
    /// The database it ran in (Redis: the db number).
    pub db: Option<String>,
    pub statement: String,
    pub duration_ms: u64,
    pub ok: bool,
    /// First line of the error message; `ok` is false.
    pub error: Option<String>,
    /// Rows a row-returning statement returned.
    pub rows: Option<u64>,
    pub affected: Option<u64>,
}

impl Entry {
    /// Cuts what the file must not grow without bound on.
    fn tidy(&mut self) {
        cut(&mut self.statement, MAX_STATEMENT);
        if let Some(error) = &mut self.error {
            *error = error.lines().next().unwrap_or_default().to_string();
            cut(error, MAX_ERROR);
        }
    }
}

/// Does the statement set or send a password? The file is plain text, and passwords live in the
/// keyring only, so such statements are not recorded.
// ponytail: substring markers, not a parser; a statement that hides a password some other way is recorded.
fn carries_secret(statement: &str) -> bool {
    const MARKERS: [&str; 12] = [
        // MySQL
        "identified by",
        "identified with",
        "set password",
        // MongoDB
        "createuser",
        "updateuser",
        "changeuserpassword",
        // `db.auth("u", "p")`, `db.getSiblingDB("admin").auth(…)`, `{"authenticate": 1, …}`
        ".auth(",
        "\"authenticate\"",
        "authenticate:",
        // Redis
        "requirepass",
        "masterauth",
        "acl setuser",
    ];
    let lower = statement.to_lowercase();
    let first = lower.split_whitespace().next();
    // The markers are phrases: `IDENTIFIED  BY` and `IDENTIFIED\nBY` are the same clause.
    let phrases = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    // `PASSWORD='x'`, `SOURCE_PASSWORD = 'x'`, `OPTIONS (PASSWORD 'x')`, `PASSWORD('x')`, and a
    // connection string's `'password=x host=…'`; a quoted `'password'` is a value, not a clause.
    let password_clause = lower.match_indices("password").any(|(i, m)| {
        let after = &lower[i + m.len()..];
        let quoted_word = lower[..i].ends_with(['\'', '"']) && after.starts_with(['\'', '"']);
        !quoted_word && after.trim_start().starts_with(['=', '\'', '"', '('])
    });
    // `mongodb://user:pass@host`, `postgresql://user:pass@host/db`: a password in the authority.
    let uri_password = lower.match_indices("://").any(|(i, m)| {
        let authority = lower[i + m.len()..]
            .split(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '\'' | '"' | '`'))
            .next()
            .unwrap_or_default();
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
    });
    password_clause
        || uri_password
        || MARKERS.iter().any(|m| phrases.contains(m))
        || first == Some("auth")
        || (matches!(first, Some("hello" | "migrate"))
            && (lower.contains(" auth ") || lower.contains(" auth2 ")))
}

/// Truncates to at most `max` bytes, on a character boundary.
fn cut(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

fn file(dir: &Path, conn_id: &str) -> Result<PathBuf> {
    // Ids come from the store (UUIDs), but the name becomes a path: nothing else gets through.
    if conn_id.is_empty()
        || !conn_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Invalid("Invalid connection id".into()));
    }
    Ok(dir.join(DIR).join(format!("{conn_id}.jsonl")))
}

fn prefs_file(dir: &Path) -> PathBuf {
    dir.join(DIR).join(PREFS_FILE)
}

fn io_err(path: &Path, e: std::io::Error) -> AppError {
    AppError::Internal(format!("{}: {e}", path.display()))
}

/// What the user chose for a connection: `None` = never chose, so the default applies.
pub fn preference(dir: &Path, conn_id: &str) -> Result<Option<bool>> {
    let (all, path) = prefs(dir)?;
    Ok(all[&path].get(conn_id).copied())
}

/// Remembers the user's choice; `None` goes back to the default.
pub fn set_preference(dir: &Path, conn_id: &str, enabled: Option<bool>) -> Result<()> {
    let (mut all, path) = prefs(dir)?;
    // Changed on a copy: if the write fails, memory still matches the file.
    let mut prefs = all[&path].clone();
    let changed = match enabled {
        Some(on) => prefs.insert(conn_id.to_string(), on) != Some(on),
        None => prefs.remove(conn_id).is_some(),
    };
    if !changed {
        return Ok(());
    }
    write_atomic(
        &path,
        &serde_json::to_vec_pretty(&prefs).map_err(AppError::internal)?,
    )?;
    all.insert(path, prefs);
    Ok(())
}

/// Does this connection's history record: never for Production, else the user's choice (on by default).
pub fn records(dir: &Path, conn: &Connection) -> Result<bool> {
    Ok(!conn.production && preference(dir, &conn.id)?.unwrap_or(true))
}

/// Records `entries` if the connection's history is on. Returns whether anything was written.
pub fn record(dir: &Path, conn: &Connection, entries: Vec<Entry>) -> Result<bool> {
    if !records(dir, conn)? {
        return Ok(false);
    }
    append(dir, &conn.id, entries)
}

/// Appends the statements (blank ones are skipped) and cuts the file back once it has grown
/// `TRIM_SLACK` past `MAX_ENTRIES`.
fn append(dir: &Path, conn_id: &str, entries: Vec<Entry>) -> Result<bool> {
    let path = file(dir, conn_id)?;
    let (mut lines, mut added) = (String::new(), 0);
    for mut entry in entries {
        if entry.statement.trim().is_empty() || carries_secret(&entry.statement) {
            continue;
        }
        entry.tidy();
        lines.push_str(&serde_json::to_string(&entry).map_err(AppError::internal)?);
        lines.push('\n');
        added += 1;
    }
    if lines.is_empty() {
        return Ok(false);
    }
    let mut counts = lock();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| io_err(parent, e))?;
    }
    let mut out = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| io_err(&path, e))?;
    out.write_all(lines.as_bytes())
        .and_then(|()| out.sync_data())
        .map_err(|e| io_err(&path, e))?;
    drop(out);
    let count = match counts.get(&path) {
        Some(count) => count + added,
        None => count_lines(&path)?,
    };
    let count = if count < MAX_ENTRIES + TRIM_SLACK {
        count
    } else {
        trim(&path)?
    };
    counts.insert(path, count);
    Ok(true)
}

fn count_lines(path: &Path) -> Result<usize> {
    let source = fs::File::open(path).map_err(|e| io_err(path, e))?;
    let mut reader = BufReader::new(source);
    let (mut line, mut count) = (Vec::new(), 0);
    while reader
        .read_until(b'\n', &mut line)
        .map_err(|e| io_err(path, e))?
        > 0
    {
        line.clear();
        count += 1;
    }
    Ok(count)
}

/// Rewrites the file with only its newest `MAX_ENTRIES` lines and returns how many it kept.
fn trim(path: &Path) -> Result<usize> {
    let text = fs::read_to_string(path).map_err(|e| io_err(path, e))?;
    let count = text.lines().count();
    if count <= MAX_ENTRIES {
        return Ok(count);
    }
    let mut kept = text
        .lines()
        .skip(count - MAX_ENTRIES)
        .collect::<Vec<_>>()
        .join("\n");
    kept.push('\n');
    write_atomic(path, kept.as_bytes())?;
    Ok(MAX_ENTRIES)
}

/// The history file's text; empty when nothing was recorded.
fn read(dir: &Path, conn_id: &str) -> Result<String> {
    let path = file(dir, conn_id)?;
    match fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io_err(&path, e)),
    }
}

/// The newest entries of a history file's text, newest first. A line a crash cut short is skipped.
fn newest(text: &str) -> impl Iterator<Item = Entry> {
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str(line).ok())
        .take(MAX_ENTRIES)
}

/// The connection's history, newest first. A line a crash cut short is skipped.
pub fn list(dir: &Path, conn_id: &str) -> Result<Vec<Entry>> {
    Ok(newest(&read(dir, conn_id)?).collect())
}

/// How many entries `list` would return, without handing them over.
pub fn count(dir: &Path, conn_id: &str) -> Result<usize> {
    Ok(newest(&read(dir, conn_id)?).count())
}

/// Deletes the connection's recorded statements (not its on/off choice).
pub fn clear(dir: &Path, conn_id: &str) -> Result<()> {
    let path = file(dir, conn_id)?;
    let mut counts = lock();
    counts.remove(&path);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(&path, e)),
    }
}

/// Everything history keeps about a connection that is being deleted.
pub fn forget(dir: &Path, conn_id: &str) -> Result<()> {
    clear(dir, conn_id)?;
    set_preference(dir, conn_id, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(statement: &str) -> Entry {
        Entry {
            at: 1,
            db: Some("shop".into()),
            statement: statement.into(),
            duration_ms: 3,
            ok: true,
            error: None,
            rows: Some(2),
            affected: None,
        }
    }

    #[test]
    fn long_statements_are_cut_on_a_character_boundary() {
        let mut e = entry(&"가".repeat(MAX_STATEMENT));
        e.tidy();
        assert!(e.statement.len() <= MAX_STATEMENT);
        assert!(e.statement.chars().all(|c| c == '가'));
    }

    #[test]
    fn errors_keep_only_their_first_line() {
        let mut e = entry("x");
        e.ok = false;
        e.error = Some("first\nsecond".into());
        e.tidy();
        assert_eq!(e.error.as_deref(), Some("first"));
    }

    #[test]
    fn statements_that_carry_a_password_are_recognized() {
        for secret in [
            "CREATE USER 'a'@'%' IDENTIFIED BY 'x'",
            "alter user a identified with mysql_native_password by 'x'",
            "SET PASSWORD FOR a = 'x'",
            "SELECT PASSWORD('x')",
            "CHANGE MASTER TO MASTER_PASSWORD='x'",
            "CHANGE REPLICATION SOURCE TO SOURCE_USER='r', SOURCE_PASSWORD = 'x'",
            "START REPLICA USER='r' PASSWORD='x'",
            "CREATE SERVER s FOREIGN DATA WRAPPER mysql OPTIONS (USER 'u', PASSWORD 'x')",
            r#"ALTER SERVER s OPTIONS (PASSWORD "x")"#,
            r#"{"createUser": "a", "pwd": "x", "roles": []}"#,
            r#"db.updateUser("a", { pwd: "x" })"#,
            "db.changeUserPassword('a', 'x')",
            "AUTH x",
            "auth user pass",
            "HELLO 3 AUTH user pass",
            "MIGRATE h 6379 k 0 5000 AUTH pass",
            "migrate h 6379 \"\" 0 5000 AUTH2 user pass KEYS a b",
            "CONFIG SET requirepass x",
            "ACL SETUSER u on >x",
            "ALTER USER u IDENTIFIED  BY 'x'",
            "ALTER USER u IDENTIFIED\nBY 'x'",
            "SET\n PASSWORD FOR a = 'x'",
            "SELECT 1;\nSET PASSWORD = 'x'",
            "CREATE ROLE a LOGIN ENCRYPTED PASSWORD 'x'",
            "SELECT * FROM users WHERE password = 'x'",
            "SELECT PASSWORD ('x')",
            r#"db.auth("a", "x")"#,
            "db.getSiblingDB('admin').auth('a', 'x')",
            r#"{"authenticate": 1, "user": "a", "pwd": "x"}"#,
            r#"new Mongo("mongodb://a:x@db.example.com:27017/?authSource=admin")"#,
            "SELECT * FROM dblink('postgresql://a:x@h/db', 'SELECT 1') AS t(a int)",
            "SELECT dblink_connect('password=x host=h dbname=d')",
        ] {
            assert!(carries_secret(secret), "{secret}");
        }
        for fine in [
            "SELECT * FROM users WHERE name = 'password'",
            r#"SELECT "password" FROM t"#,
            "SELECT password_hash FROM users",
            "SELECT author FROM books",
            "GET auth",
            "HGETALL user:1",
            r#"{"find": "users", "filter": {}}"#,
            "INSERT INTO t VALUES (1)",
            "SELECT 'https://example.com:8080/a@b'",
            "SELECT 'mailto:a@b.com', 'https://user@example.com/'",
            "SELECT author_id FROM authors",
            "SELECT authenticated FROM sessions",
        ] {
            assert!(!carries_secret(fine), "{fine}");
        }
    }

    #[test]
    fn ids_cannot_leave_the_history_folder() {
        let dir = Path::new("cfg");
        assert!(file(dir, "../connections").is_err());
        assert!(file(dir, "a/b").is_err());
        assert!(file(dir, "").is_err());
        assert!(file(dir, "3f2a-77_b").is_ok());
    }

    #[test]
    fn the_file_is_rewritten_once_per_slack_not_per_append() {
        let dir = tempfile::tempdir().unwrap();
        let rows = |n: usize| (0..n).map(|i| entry(&format!("q{i}"))).collect::<Vec<_>>();
        let lines = || {
            fs::read_to_string(file(dir.path(), "c").unwrap())
                .unwrap()
                .lines()
                .count()
        };

        // Over the cap but inside the slack: nothing is cut, `list` still shows the newest 1000.
        append(dir.path(), "c", rows(MAX_ENTRIES + TRIM_SLACK - 1)).unwrap();
        assert_eq!(lines(), MAX_ENTRIES + TRIM_SLACK - 1);
        let listed = list(dir.path(), "c").unwrap();
        assert_eq!(listed.len(), MAX_ENTRIES);
        assert_eq!(
            listed[0].statement,
            format!("q{}", MAX_ENTRIES + TRIM_SLACK - 2)
        );
        assert_eq!(
            listed[MAX_ENTRIES - 1].statement,
            format!("q{}", TRIM_SLACK - 1)
        );

        // The slack is used up: back to the newest `MAX_ENTRIES`.
        append(dir.path(), "c", vec![entry("last")]).unwrap();
        assert_eq!(lines(), MAX_ENTRIES);
        let listed = list(dir.path(), "c").unwrap();
        assert_eq!(listed.len(), MAX_ENTRIES);
        assert_eq!(listed[0].statement, "last");
        assert_eq!(
            listed[1].statement,
            format!("q{}", MAX_ENTRIES + TRIM_SLACK - 2)
        );
    }

    #[test]
    fn count_matches_what_list_returns() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(count(dir.path(), "c").unwrap(), 0);

        append(dir.path(), "c", vec![entry("a"), entry("b")]).unwrap();
        let path = file(dir.path(), "c").unwrap();
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("{\"at\":2,\"db\":\"sh");
        fs::write(&path, text).unwrap();
        assert_eq!(count(dir.path(), "c").unwrap(), 2);

        let rows = (0..MAX_ENTRIES + 5)
            .map(|i| entry(&format!("q{i}")))
            .collect();
        append(dir.path(), "c", rows).unwrap();
        assert_eq!(count(dir.path(), "c").unwrap(), MAX_ENTRIES);
        assert_eq!(
            count(dir.path(), "c").unwrap(),
            list(dir.path(), "c").unwrap().len()
        );
    }

    #[test]
    fn preferences_are_read_once_and_changes_reach_the_next_record() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection {
            attached: Vec::new(),
            id: "c".into(),
            name: "c".into(),
            folder_id: None,
            kind: crate::store::Kind::Sqlite,
            host: String::new(),
            port: 0,
            username: None,
            database: None,
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: false,
            production: false,
            read_only: false,
            ssh: None,
            auth_database: None,
            file: None,
        };
        let ran = || vec![entry("SELECT 1")];

        set_preference(dir.path(), "c", Some(false)).unwrap();
        assert!(!record(dir.path(), &conn, ran()).unwrap());
        set_preference(dir.path(), "c", Some(true)).unwrap();
        assert!(record(dir.path(), &conn, ran()).unwrap());
        set_preference(dir.path(), "c", None).unwrap();
        assert!(record(dir.path(), &conn, ran()).unwrap());
        set_preference(dir.path(), "c", Some(false)).unwrap();
        assert!(!record(dir.path(), &conn, ran()).unwrap());

        // Recording does not go back to the file: the app is its only writer.
        fs::write(prefs_file(dir.path()), r#"{"c": true}"#).unwrap();
        assert!(!record(dir.path(), &conn, ran()).unwrap());
        assert_eq!(preference(dir.path(), "c").unwrap(), Some(false));
    }
}
