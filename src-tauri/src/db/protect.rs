//! Which statements write: the guard of read-only connections and the question
//! production connections ask. Read off the text alone, the server is not consulted.
//!
//! The classification leans safe: every engine names what reads and treats anything unknown,
//! a command of a newer server included, as a write. A wrongly flagged read costs one extra
//! confirmation, a missed write costs data.

use mongodb::bson::{Bson, Document};

use super::mongo::shell::{self, Statement};
use crate::error::AppError;
use crate::store::{Connection, Kind};

/// Does `query` change data, schema, settings or locks on the server?
pub fn is_write(kind: Kind, query: &str) -> bool {
    match kind {
        Kind::Mysql => mysql_writes(query),
        Kind::Mongodb => mongo_writes(query),
        Kind::Redis => redis_writes(query),
        Kind::Sqlite => sqlite_writes(query),
    }
}

/// The error a read-only connection answers a write with.
pub fn refused(conn: &Connection) -> AppError {
    AppError::Invalid(format!(
        "\"{}\" is a read-only connection: writes are refused",
        conn.name
    ))
}

/// MONITOR echoes every command of every client, and slows the server down for it: refused
/// on a production connection, whatever the frontend asked.
pub fn monitor_allowed(conn: &Connection) -> Result<(), AppError> {
    if conn.production {
        return Err(AppError::Invalid(format!(
            "MONITOR is refused on the production connection \"{}\": it echoes every command the \
             server runs and slows it down",
            conn.name
        )));
    }
    Ok(())
}

// --- MySQL ---

fn mysql_writes(sql: &str) -> bool {
    statements(sql).iter().any(|words| !mysql_reads(words))
}

/// Statements as lowercase words, split at `;`. Comments are dropped and the contents of
/// strings and quoted identifiers are replaced by nothing, so neither can hide or fake a
/// keyword. An executable comment (`/*! ... */`, MariaDB's `/*M! ... */`) becomes the word
/// `/*!`, which no read has.
fn statements(sql: &str) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    let mut word = String::new();
    let mut chars = sql.chars().peekable();
    let flush = |word: &mut String, out: &mut Vec<Vec<String>>| {
        if !word.is_empty()
            && let Some(last) = out.last_mut()
        {
            last.push(std::mem::take(word));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '`' => {
                flush(&mut word, &mut out);
                while let Some(d) = chars.next() {
                    if d == '\\' && c != '`' {
                        chars.next();
                    } else if d == c {
                        // A doubled quote closes and reopens, which reads the same.
                        break;
                    }
                }
            }
            '#' => skip_line(&mut chars),
            '-' if chars.peek() == Some(&'-') => {
                chars.next();
                // `--` starts a comment only before whitespace.
                if chars.peek().is_none_or(|n| n.is_whitespace()) {
                    skip_line(&mut chars);
                } else {
                    word.push_str("--");
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                flush(&mut word, &mut out);
                let mut ahead = chars.clone();
                let executable = match ahead.next() {
                    Some('!') => true,
                    Some('M') => ahead.next() == Some('!'),
                    _ => false,
                };
                if executable && let Some(last) = out.last_mut() {
                    last.push("/*!".into());
                }
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            ';' => {
                flush(&mut word, &mut out);
                out.push(Vec::new());
            }
            c if c.is_alphanumeric() || matches!(c, '_' | '$' | '@' | '.') => {
                word.extend(c.to_lowercase());
            }
            _ => flush(&mut word, &mut out),
        }
    }
    flush(&mut word, &mut out);
    out.retain(|words| !words.is_empty());
    out
}

fn skip_line(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for d in chars.by_ref() {
        if d == '\n' {
            break;
        }
    }
}

/// One statement's words: does it only read?
fn mysql_reads(words: &[String]) -> bool {
    let has = |w: &str| words.iter().any(|x| x == w);
    let first = words.first().map(String::as_str).unwrap_or_default();
    if has("/*!") {
        return false;
    }
    // `INTO OUTFILE` writes a file on the server.
    let into_file = || {
        words
            .windows(2)
            .any(|w| w[0] == "into" && (w[1] == "outfile" || w[1] == "dumpfile"))
    };
    match first {
        "select" | "table" | "values" => !into_file(),
        // A CTE can only lead SELECT, UPDATE or DELETE; INSERT/REPLACE take it after their
        // keyword, so those words here are string functions.
        "with" => !into_file() && !has("update") && !has("delete"),
        "show" | "use" | "check" | "checksum" => true,
        // EXPLAIN ANALYZE runs the statement, plain EXPLAIN never does; DESC is the same verb.
        // `FORMAT=TREE` splits into two words in front of the statement.
        "explain" | "describe" | "desc" => match &words[1..] {
            [a, f, v, rest @ ..]
                if a == "analyze" && f == "format" && matches!(v.as_str(), "tree" | "json") =>
            {
                mysql_reads(rest)
            }
            [a, rest @ ..] if a == "analyze" => mysql_reads(rest),
            _ => true,
        },
        "set" => match words.get(1).map(String::as_str) {
            // MariaDB's `SET STATEMENT var=val FOR <statement>` runs the statement.
            Some("statement") => words
                .iter()
                .position(|w| w == "for")
                .is_some_and(|i| set_reads(&words[2..i]) && mysql_reads(&words[i + 1..])),
            _ => set_reads(&words[1..]),
        },
        "begin" => !has("write"),
        // `START TRANSACTION READ WRITE` lifts a read-only session default for one transaction;
        // any other START (`START REPLICA`, `START GROUP_REPLICATION`) changes the server.
        "start" => words.get(1).is_some_and(|w| w == "transaction") && !has("write"),
        "commit" | "rollback" | "savepoint" | "release" => true,
        _ => false,
    }
}

/// The words after `SET`: does setting them leave the server and the protection as they were?
fn set_reads(words: &[String]) -> bool {
    // A character set or SQL mode changes how the server reads the next statement (backslash
    // escapes, `"` quotes, multibyte tails), so a string skipped here could hide a write there.
    let utf8_next = |i: usize| words.get(i + 1).is_some_and(|w| w.starts_with("utf8"));
    !words.iter().enumerate().any(|(i, w)| match w.as_str() {
        "global" | "persist" | "persist_only" | "password" | "transaction" | "default" => true,
        "names" | "charset" => !utf8_next(i),
        "character" => words.get(i + 1).is_some_and(|n| n == "set") && !utf8_next(i + 1),
        // Spaced forms (`@@global . x`) leave the prefix as a word of its own.
        w => {
            w.starts_with("@@global")
                || w.starts_with("@@persist")
                // Lifting the connection's read-only mode is a write as far as protection goes.
                || w.contains("read_only")
                || w.contains("sql_mode")
                || w.contains("character_set_client")
        }
    })
}

// --- MongoDB ---

/// Commands that only read (matched in lowercase). Anything else counts as a write.
const MONGO_READS: &[&str] = &[
    "find",
    "count",
    "distinct",
    "getmore",
    "killcursors",
    "explain",
    "listcollections",
    "listdatabases",
    "listindexes",
    "dbstats",
    "collstats",
    "dbhash",
    "datasize",
    "validate",
    "serverstatus",
    "hostinfo",
    "buildinfo",
    "ping",
    "hello",
    "ismaster",
    "whatsmyuri",
    "connectionstatus",
    "currentop",
    "top",
    "usersinfo",
    "rolesinfo",
    "getparameter",
    "getcmdlineopts",
    "getlog",
    "listcommands",
    "replsetgetstatus",
    "replsetgetconfig",
    "endsessions",
    "refreshsessions",
];

/// Every statement the text holds is read the way the editor reads it (shell syntax or a JSON
/// command document). Text that stops parsing counts as a write: a script runs on past a bad
/// statement when it continues on error, and nothing after it was classified.
fn mongo_writes(query: &str) -> bool {
    let (statements, error) = shell::parse_all(query);
    error.is_some() || statements.iter().any(mongo_statement_writes)
}

/// Does running this statement change anything? `use`, `show dbs` and `db.getName()` do not.
pub(crate) fn mongo_statement_writes(statement: &Statement) -> bool {
    let Statement::Command(command) = statement else {
        return false;
    };
    command_writes(command)
}

fn command_writes(command: &Document) -> bool {
    let Some(name) = command.keys().next() else {
        return false;
    };
    let name = name.to_lowercase();
    if name == "aggregate" {
        return command
            .get_array("pipeline")
            .is_ok_and(|stages| pipeline_writes(stages));
    }
    !MONGO_READS.contains(&name.as_str())
}

/// Does an aggregation pipeline write? `$out` and `$merge` store its result in a collection.
pub(crate) fn pipeline_writes(stages: &[Bson]) -> bool {
    stages.iter().any(|stage| {
        stage
            .as_document()
            .is_some_and(|s| s.contains_key("$out") || s.contains_key("$merge"))
    })
}

// --- SQLite ---

/// PRAGMAs that only report when given no value. Any other PRAGMA, and these with `= v`, writes.
const SQLITE_READ_PRAGMAS: &[&str] = &[
    "analysis_limit",
    "application_id",
    "auto_vacuum",
    "automatic_index",
    "busy_timeout",
    "cache_size",
    "cache_spill",
    "cell_size_check",
    "checkpoint_fullfsync",
    "collation_list",
    "compile_options",
    "data_version",
    "database_list",
    "defer_foreign_keys",
    "encoding",
    "foreign_key_check",
    "foreign_keys",
    "freelist_count",
    "fullfsync",
    "function_list",
    "hard_heap_limit",
    "ignore_check_constraints",
    "integrity_check",
    "journal_mode",
    "journal_size_limit",
    "legacy_alter_table",
    "locking_mode",
    "max_page_count",
    "mmap_size",
    "module_list",
    "page_count",
    "page_size",
    "pragma_list",
    "query_only",
    "quick_check",
    "read_uncommitted",
    "recursive_triggers",
    "reverse_unordered_selects",
    "schema_version",
    "secure_delete",
    "soft_heap_limit",
    "synchronous",
    "table_list",
    "temp_store",
    "threads",
    "trusted_schema",
    "user_version",
    "wal_autocheckpoint",
];

/// PRAGMAs whose `(argument)` names what to report on (a table, an index, a row limit) instead
/// of a value to set. With any other PRAGMA, `x(v)` sets `x` like `x = v`.
const SQLITE_ARG_PRAGMAS: &[&str] = &[
    "foreign_key_check",
    "foreign_key_list",
    "index_info",
    "index_list",
    "index_xinfo",
    "integrity_check",
    "quick_check",
    "table_info",
    "table_list",
    "table_xinfo",
];

fn sqlite_writes(sql: &str) -> bool {
    sqlite_statements(sql)
        .iter()
        .any(|words| !sqlite_reads(words))
}

/// Statements as lowercase words, split at `;`, read the way SQLite tokenizes: `'…'` strings,
/// `"…"`, `` `…` `` and `[…]` names (no backslash escapes), `--` and `/* */` comments. Quoted
/// text becomes nothing, so it can neither hide nor fake a keyword; other punctuation is a word
/// of its own (`(`, `=`), which tells a PRAGMA that sets from one that reads.
pub(crate) fn sqlite_statements(sql: &str) -> Vec<Vec<String>> {
    let mut out = vec![Vec::new()];
    let mut word = String::new();
    let mut chars = sql.chars().peekable();
    let flush = |word: &mut String, out: &mut Vec<Vec<String>>| {
        if !word.is_empty()
            && let Some(last) = out.last_mut()
        {
            last.push(std::mem::take(word));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' | '`' | '[' => {
                flush(&mut word, &mut out);
                let close = if c == '[' { ']' } else { c };
                // A doubled quote closes and reopens, which reads the same.
                for d in chars.by_ref() {
                    if d == close {
                        break;
                    }
                }
            }
            '-' if chars.peek() == Some(&'-') => {
                flush(&mut word, &mut out);
                skip_line(&mut chars);
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                flush(&mut word, &mut out);
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            ';' => {
                flush(&mut word, &mut out);
                out.push(Vec::new());
            }
            c if c.is_alphanumeric() || matches!(c, '_' | '$' | '.') => {
                word.extend(c.to_lowercase());
            }
            c => {
                flush(&mut word, &mut out);
                if !c.is_whitespace()
                    && let Some(last) = out.last_mut()
                {
                    last.push(c.to_string());
                }
            }
        }
    }
    flush(&mut word, &mut out);
    out.retain(|words| !words.is_empty());
    out
}

/// One statement's words: does it only read?
fn sqlite_reads(words: &[String]) -> bool {
    let has = |w: &str| words.iter().any(|x| x == w);
    match words.first().map(String::as_str).unwrap_or_default() {
        "select" | "values" => true,
        // A CTE also leads INSERT, UPDATE, DELETE and REPLACE INTO; `replace(` is the function.
        "with" => {
            !has("insert")
                && !has("update")
                && !has("delete")
                && !words
                    .windows(2)
                    .any(|w| w[0] == "replace" && w[1] == "into")
        }
        // EXPLAIN only describes the statement; it never runs it.
        "explain" => true,
        "pragma" => sqlite_pragma_reads(&words[1..]),
        // A deferred BEGIN takes no lock until a statement needs one; IMMEDIATE and EXCLUSIVE
        // take the write lock at once.
        "begin" => !has("immediate") && !has("exclusive"),
        "commit" | "end" | "rollback" | "savepoint" | "release" => true,
        // A sqlite3 shell command (`.tables`) is not SQL; the script refuses it unrun.
        first => first.starts_with('.'),
    }
}

/// The words after `PRAGMA`: `[schema.]name` alone, or `name(argument)` for the pragmas whose
/// argument names what to report on. `name = v` and every other form set something.
fn sqlite_pragma_reads(words: &[String]) -> bool {
    let Some((name, rest)) = words.split_first() else {
        return false;
    };
    // A quoted schema name leaves `.name` behind.
    let name = name.rsplit('.').next().unwrap_or_default();
    match rest {
        [] => SQLITE_READ_PRAGMAS.contains(&name),
        [open, ..] if open == "(" => SQLITE_ARG_PRAGMAS.contains(&name),
        _ => false,
    }
}

// --- Redis ---

/// Commands that only read (Redis 8's `readonly` flag or `@read` category, modules included),
/// plus connection and introspection commands that change nothing on the server. Anything
/// else is a write. MONITOR, the subscriptions, MULTI/EXEC, AUTH, HELLO and the like are here
/// because the CLI refuses them with its own reason. Matched in uppercase.
/// shortcut: a static list, so reads of newer servers and modules count as writes until added;
/// ask `COMMAND INFO` for the `readonly` flag if that gets in the way.
const REDIS_READS: &[&str] = &[
    "AUTH",
    "BITCOUNT",
    "BITFIELD_RO",
    "BITPOS",
    // Every form of COMMAND describes the command table.
    "COMMAND",
    "DBSIZE",
    "DISCARD",
    "DUMP",
    "ECHO",
    "EVALSHA_RO",
    "EVAL_RO",
    "EXEC",
    "EXISTS",
    "EXPIRETIME",
    "FCALL_RO",
    "GEODIST",
    "GEOHASH",
    "GEOPOS",
    "GEORADIUSBYMEMBER_RO",
    "GEORADIUS_RO",
    "GEOSEARCH",
    "GET",
    "GETBIT",
    "GETRANGE",
    "HELLO",
    "HEXISTS",
    "HEXPIRETIME",
    "HGET",
    "HGETALL",
    "HKEYS",
    "HLEN",
    "HMGET",
    "HPEXPIRETIME",
    "HPTTL",
    "HRANDFIELD",
    "HSCAN",
    "HSTRLEN",
    "HTTL",
    "HVALS",
    "INFO",
    "KEYS",
    "LASTSAVE",
    "LCS",
    "LINDEX",
    "LLEN",
    "LOLWUT",
    "LPOS",
    "LRANGE",
    "MGET",
    "MONITOR",
    "MULTI",
    "PEXPIRETIME",
    "PFCOUNT",
    "PING",
    "PSUBSCRIBE",
    "PTTL",
    "PUNSUBSCRIBE",
    "QUIT",
    "RANDOMKEY",
    "READONLY",
    "READWRITE",
    "RESET",
    "ROLE",
    "SCAN",
    "SCARD",
    "SDIFF",
    "SELECT",
    "SINTER",
    "SINTERCARD",
    "SISMEMBER",
    "SMEMBERS",
    "SMISMEMBER",
    "SORT_RO",
    "SRANDMEMBER",
    "SSCAN",
    "SSUBSCRIBE",
    "STRLEN",
    "SUBSCRIBE",
    "SUBSTR",
    "SUNION",
    "SUNSUBSCRIBE",
    "TIME",
    "TOUCH",
    "TTL",
    "TYPE",
    "UNSUBSCRIBE",
    "UNWATCH",
    "VCARD",
    "VDIM",
    "VEMB",
    "VGETATTR",
    "VINFO",
    "VISMEMBER",
    "VLINKS",
    "VRANDMEMBER",
    "VSIM",
    "WAIT",
    "WAITAOF",
    "WATCH",
    "XLEN",
    "XPENDING",
    "XRANGE",
    "XREAD",
    "XREVRANGE",
    "ZCARD",
    "ZCOUNT",
    "ZDIFF",
    "ZINTER",
    "ZINTERCARD",
    "ZLEXCOUNT",
    "ZMSCORE",
    "ZRANDMEMBER",
    "ZRANGE",
    "ZRANGEBYLEX",
    "ZRANGEBYSCORE",
    "ZRANK",
    "ZREVRANGE",
    "ZREVRANGEBYLEX",
    "ZREVRANGEBYSCORE",
    "ZREVRANK",
    "ZSCAN",
    "ZSCORE",
    "ZUNION",
    // Modules: RedisJSON, RediSearch, RedisBloom, RedisTimeSeries.
    "BF.CARD",
    "BF.EXISTS",
    "BF.INFO",
    "BF.MEXISTS",
    "BF.SCANDUMP",
    "CF.COUNT",
    "CF.EXISTS",
    "CF.INFO",
    "CF.MEXISTS",
    "CF.SCANDUMP",
    "CMS.INFO",
    "CMS.QUERY",
    "FT.AGGREGATE",
    "FT.DICTDUMP",
    "FT.EXPLAIN",
    "FT.EXPLAINCLI",
    "FT.INFO",
    "FT.PROFILE",
    "FT.SEARCH",
    "FT.SPELLCHECK",
    "FT.SUGGET",
    "FT.SUGLEN",
    "FT.SYNDUMP",
    "FT.TAGVALS",
    "FT._LIST",
    "JSON.ARRINDEX",
    "JSON.ARRLEN",
    "JSON.GET",
    "JSON.MGET",
    "JSON.OBJKEYS",
    "JSON.OBJLEN",
    "JSON.RESP",
    "JSON.STRLEN",
    "JSON.TYPE",
    "TDIGEST.BYRANK",
    "TDIGEST.BYREVRANK",
    "TDIGEST.CDF",
    "TDIGEST.INFO",
    "TDIGEST.MAX",
    "TDIGEST.MIN",
    "TDIGEST.QUANTILE",
    "TDIGEST.RANK",
    "TDIGEST.REVRANK",
    "TDIGEST.TRIMMED_MEAN",
    "TOPK.COUNT",
    "TOPK.INFO",
    "TOPK.LIST",
    "TOPK.QUERY",
    "TS.GET",
    "TS.INFO",
    "TS.MGET",
    "TS.MRANGE",
    "TS.MREVRANGE",
    "TS.QUERYINDEX",
    "TS.RANGE",
    "TS.REVRANGE",
];

/// Commands whose first argument picks the read: `CONFIG GET`, `CLIENT LIST`, ... Any other
/// sub-command of theirs (`CONFIG SET`, `CLIENT KILL`, a new one) is a write.
const REDIS_READ_SUBS: &[(&str, &[&str])] = &[
    (
        "ACL",
        &[
            "CAT", "DRYRUN", "GENPASS", "GETUSER", "HELP", "LIST", "USERS", "WHOAMI",
        ],
    ),
    // Connection-local settings and lookups; KILL, PAUSE, UNPAUSE and UNBLOCK reach other clients.
    (
        "CLIENT",
        &[
            "CACHING",
            "GETNAME",
            "GETREDIR",
            "HELP",
            "ID",
            "INFO",
            "LIST",
            "NO-EVICT",
            "NO-TOUCH",
            "REPLY",
            "SETINFO",
            "SETNAME",
            "TRACKING",
            "TRACKINGINFO",
        ],
    ),
    (
        "CLUSTER",
        &[
            "COUNT-FAILURE-REPORTS",
            "COUNTKEYSINSLOT",
            "GETKEYSINSLOT",
            "HELP",
            "INFO",
            "KEYSLOT",
            "LINKS",
            "MYID",
            "MYSHARDID",
            "NODES",
            "REPLICAS",
            "SHARDS",
            "SLAVES",
            "SLOTS",
        ],
    ),
    ("CONFIG", &["GET", "HELP"]),
    ("FT.CONFIG", &["GET", "HELP"]),
    ("FUNCTION", &["DUMP", "HELP", "LIST", "STATS"]),
    ("JSON.DEBUG", &["HELP", "MEMORY"]),
    (
        "LATENCY",
        &["DOCTOR", "GRAPH", "HELP", "HISTOGRAM", "HISTORY", "LATEST"],
    ),
    (
        "MEMORY",
        &["DOCTOR", "HELP", "MALLOC-STATS", "STATS", "USAGE"],
    ),
    ("MODULE", &["HELP", "LIST"]),
    (
        "OBJECT",
        &["ENCODING", "FREQ", "HELP", "IDLETIME", "REFCOUNT"],
    ),
    (
        "PUBSUB",
        &[
            "CHANNELS",
            "HELP",
            "NUMPAT",
            "NUMSUB",
            "SHARDCHANNELS",
            "SHARDNUMSUB",
        ],
    ),
    ("SCRIPT", &["EXISTS", "HELP"]),
    ("SLOWLOG", &["GET", "HELP", "LEN"]),
    ("XGROUP", &["HELP"]),
    ("XINFO", &["CONSUMERS", "GROUPS", "HELP", "STREAM"]),
];

fn redis_writes(line: &str) -> bool {
    // Text that does not tokenize does not run either.
    let Ok(tokens) = crate::db::redis::tokenize(line) else {
        return false;
    };
    let upper = |t: &Vec<u8>| String::from_utf8_lossy(t).to_ascii_uppercase();
    let Some(name) = tokens.first().map(upper) else {
        return false;
    };
    let args: Vec<String> = tokens.iter().skip(1).map(upper).collect();
    let has = |w: &str| args.iter().any(|a| a == w);
    let sub = args.first().map_or("", String::as_str);
    match name.as_str() {
        // These write only with a destination or a mutating sub-command.
        "SORT" | "GEORADIUS" | "GEORADIUSBYMEMBER" => has("STORE") || has("STOREDIST"),
        "BITFIELD" => has("SET") || has("INCRBY"),
        "ACL" if sub == "LOG" => has("RESET"),
        _ => match REDIS_READ_SUBS.iter().find(|(n, _)| *n == name) {
            Some((_, subs)) => !subs.contains(&sub),
            None => !REDIS_READS.contains(&name.as_str()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(q: &str) -> bool {
        is_write(Kind::Mysql, q)
    }
    fn mongo(q: &str) -> bool {
        is_write(Kind::Mongodb, q)
    }
    fn redis(q: &str) -> bool {
        is_write(Kind::Redis, q)
    }

    #[test]
    fn mysql_reads_pass_and_everything_else_writes() {
        for read in [
            "SELECT * FROM t",
            "  select 1; select 2 ",
            "(SELECT 1) UNION (SELECT 2)",
            "SHOW TABLES",
            "DESCRIBE t",
            "desc t",
            "EXPLAIN SELECT * FROM t",
            "EXPLAIN ANALYZE SELECT * FROM t",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "USE shop",
            "SET NAMES utf8mb4",
            "SET CHARACTER SET utf8",
            "SET STATEMENT max_statement_time=1 FOR SELECT 1",
            "SET @x = 1",
            "SELECT 'DROP TABLE t'",
            "SELECT `delete` FROM t -- DROP TABLE t",
            "/* DROP TABLE t */ SELECT 1 # DELETE FROM t",
            "SELECT 1 /*+ MAX_EXECUTION_TIME(100) */",
            "START TRANSACTION",
            "ROLLBACK",
            "SELECT updated_at, deleted FROM t",
            "WITH c AS (SELECT * FROM u) SELECT REPLACE(n,'a','b') FROM c",
            "DESC ANALYZE SELECT 1",
            "EXPLAIN ANALYZE FORMAT=TREE SELECT 1",
            "START TRANSACTION READ ONLY",
            "/* M! DROP TABLE t */ SELECT 1",
        ] {
            assert!(!sql(read), "{read}");
        }
        for write in [
            "INSERT INTO t VALUES (1)",
            "update t set a = 1",
            "DELETE FROM t",
            "REPLACE INTO t VALUES (1)",
            "TRUNCATE t",
            "DROP TABLE t",
            "CREATE TABLE t (id INT)",
            "ALTER TABLE t ADD c INT",
            "GRANT ALL ON *.* TO x",
            "CALL p()",
            "SELECT 1; DELETE FROM t",
            "select '; '; drop table t",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "WITH c AS (SELECT 1) DELETE FROM t WHERE id IN (SELECT * FROM c)",
            "EXPLAIN ANALYZE UPDATE t SET a = 1",
            "SET GLOBAL max_connections = 10",
            "SET PERSIST x = 1",
            "SET SESSION TRANSACTION READ WRITE",
            "SET @@session.transaction_read_only = 0",
            "START TRANSACTION READ WRITE",
            "/*!50000 DROP TABLE t */",
            "PREPARE s FROM 'DELETE FROM t'",
            "KILL 5",
            "OPTIMIZE TABLE t",
            "LOCK TABLES t WRITE",
            "/*M! DELETE FROM t */",
            "/*M!100100 DROP TABLE t */",
            "/*M! SET SESSION TRANSACTION READ WRITE */; /*M! DELETE FROM t */",
            "WITH c AS (SELECT 1) SELECT * FROM c INTO OUTFILE '/tmp/x'",
            "WITH c AS (SELECT 1) UPDATE t SET a = 1",
            "DESC ANALYZE UPDATE t SET a=1",
            "DESCRIBE ANALYZE DELETE FROM t",
            "EXPLAIN ANALYZE FORMAT=TREE UPDATE t SET a = 1",
            "START REPLICA",
            "START SLAVE",
            "START GROUP_REPLICATION",
            // A changed SQL mode or client character set re-reads later strings differently.
            "SET SESSION sql_mode = ''",
            "SET sql_mode='NO_BACKSLASH_ESCAPES'",
            "SET @@session.sql_mode = 'ANSI_QUOTES'",
            "SET NAMES gbk",
            "SET NAMES 'gbk'",
            "SET CHARACTER SET big5",
            "SET character_set_client = sjis",
            "SET @@global . max_connections = 10",
            "SET STATEMENT max_statement_time=1 FOR DELETE FROM t",
            "SET STATEMENT max_statement_time=1",
        ] {
            assert!(sql(write), "{write}");
        }
    }

    #[test]
    fn mongo_names_the_read_commands() {
        for read in [
            r#"{"find": "users", "filter": {}}"#,
            r#"{"count": "users"}"#,
            r#"{"aggregate": "orders", "pipeline": [{"$match": {}}, {"$group": {"_id": 1}}], "cursor": {}}"#,
            r#"{"listCollections": 1}"#,
            r#"{"explain": {"delete": "users", "deletes": []}}"#,
            r#"{"ping": 1}"#,
        ] {
            assert!(!mongo(read), "{read}");
        }
        for write in [
            r#"{"insert": "users", "documents": [{}]}"#,
            r#"{"update": "users", "updates": []}"#,
            r#"{"delete": "users", "deletes": []}"#,
            r#"{"findAndModify": "users", "update": {}}"#,
            r#"{"drop": "users"}"#,
            r#"{"dropDatabase": 1}"#,
            r#"{"create": "c"}"#,
            r#"{"createIndexes": "c", "indexes": []}"#,
            r#"{"renameCollection": "a.b", "to": "a.c"}"#,
            r#"{"collMod": "c"}"#,
            r#"{"createUser": "u", "pwd": "x", "roles": []}"#,
            r#"{"aggregate": "orders", "pipeline": [{"$match": {}}, {"$out": "copy"}], "cursor": {}}"#,
            r#"{"aggregate": "orders", "pipeline": [{"$merge": {"into": "copy"}}], "cursor": {}}"#,
            r#"{"someFutureCommand": 1}"#,
            // Text that does not read as a command is not classified, so it asks.
            "not json",
            "{}",
        ] {
            assert!(mongo(write), "{write}");
        }
    }

    #[test]
    fn mongo_shell_syntax_is_classified_like_the_command_it_becomes() {
        for read in [
            "db.users.find({a: 1}).sort({a: 1}).limit(5)",
            "db.users.findOne()",
            "db.orders.aggregate([{$match: {}}, {$group: {_id: '$a'}}])",
            "db.users.countDocuments({a: 1})",
            "db.users.estimatedDocumentCount()",
            "db.users.distinct('a')",
            "db.users.getIndexes()",
            "db.users.find().explain('executionStats')",
            "db.runCommand({ping: 1})",
            "db.getCollection('users').find()",
            "show dbs",
            "show collections",
            "use shop",
            "db.getName()",
            "use shop;\ndb.users.find()",
        ] {
            assert!(!mongo(read), "{read}");
        }
        for write in [
            "db.users.insertOne({a: 1})",
            "db.users.insertMany([{a: 1}])",
            "db.users.updateOne({a: 1}, {$set: {a: 2}})",
            "db.users.updateMany({}, {$set: {a: 2}})",
            "db.users.replaceOne({a: 1}, {b: 1})",
            "db.users.deleteOne({a: 1})",
            "db.users.deleteMany({})",
            "db.users.createIndex({a: 1})",
            "db.users.dropIndex('a_1')",
            "db.orders.aggregate([{$match: {}}, {$out: 'copy'}])",
            "db.orders.aggregate([{$merge: {into: 'copy'}}])",
            "db.runCommand({drop: 'users'})",
            // Nothing after a statement that does not parse was classified.
            "db.users.find(; broken",
            "db.a.find({x: });\ndb.users.deleteMany({})",
            "db.getCollection('users').deleteMany({})",
            // One write anywhere in a script counts, however the rest looks.
            "db.users.find();\ndb.users.deleteMany({})",
            "use shop\ndb.users.deleteMany({})",
        ] {
            assert!(mongo(write), "{write}");
        }
    }

    #[test]
    fn redis_names_the_read_commands() {
        for read in [
            "GET k",
            "hgetall \"user:1\"",
            "SCAN 0 MATCH a*",
            "SELECT 3",
            "SORT list",
            "SORT_RO list",
            "BITFIELD k GET u8 0",
            "CONFIG GET maxmemory",
            "XGROUP HELP",
            "XREAD STREAMS s 0",
            "JSON.GET k $",
            "TS.RANGE k - +",
            "FT.SEARCH idx hello",
            "EVAL_RO \"return 1\" 0",
            "INFO",
            "CLIENT LIST",
            "CLUSTER INFO",
            "SCRIPT EXISTS abc",
            "",
            "ZRANGE z 0 -1 WITHSCORES",
            "GEORADIUS k 0 0 1 km",
            "COMMAND",
            "COMMAND INFO get",
            "ACL LOG 10",
            "object encoding k",
            "MEMORY USAGE k",
            "JSON.DEBUG MEMORY k",
            "FT.CONFIG GET *",
            // Refused by the CLI with its own reason, not by the read-only guard.
            "MONITOR",
            "SUBSCRIBE c",
            "MULTI",
        ] {
            assert!(!redis(read), "{read}");
        }
        for write in [
            "SET k v",
            "set k \"two words\"",
            "DEL a b",
            "hset h f v",
            "EXPIRE k 10",
            "FLUSHDB",
            "RENAME a b",
            "SORT list STORE dest",
            "BITFIELD k SET u8 0 1",
            "CONFIG SET maxmemory 1mb",
            "XGROUP CREATE s g $",
            "EVAL \"return 1\" 0",
            "SHUTDOWN NOSAVE",
            "JSON.SET k $ 1",
            "TS.ADD k * 1",
            "BF.RESERVE f 0.1 100",
            "GEORADIUS k 0 0 1 km STORE d",
            "SLOWLOG RESET",
            "CLIENT KILL ID 5",
            "CLIENT PAUSE 1000",
            "CLUSTER RESET HARD",
            "SCRIPT FLUSH",
            "DELEX k",
            "VADD v VALUES 2 1 2 e",
            "CF.ADDNX f item",
            // Unknown commands and sub-commands write until listed.
            "FOO.BAR x",
            "CONFIG",
            "MEMORY PURGE",
            "ACL SETUSER u on",
            "ACL LOG RESET",
            "FUNCTION LOAD \"#!lua name=l\"",
            "SCRIPT LOAD \"return 1\"",
            "ZRANGESTORE d z 0 -1",
            "XREADGROUP GROUP g c STREAMS s >",
            "HPERSIST h FIELDS 1 f",
            "PUBLISH c m",
        ] {
            assert!(redis(write), "{write}");
        }
    }

    #[test]
    fn sqlite_names_the_reads_and_pragmas_that_only_report() {
        let sqlite = |q: &str| is_write(Kind::Sqlite, q);
        for read in [
            "SELECT * FROM t",
            "select 1; select 2",
            "VALUES (1), (2)",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "WITH c AS (SELECT 'a') SELECT replace(x, 'a', 'b') FROM c",
            "EXPLAIN QUERY PLAN SELECT * FROM t",
            "EXPLAIN QUERY PLAN DELETE FROM t",
            "EXPLAIN SELECT 1",
            "PRAGMA table_info(users)",
            "PRAGMA main.table_info('users')",
            "PRAGMA \"main\".table_xinfo(users)",
            "pragma index_list([users])",
            "PRAGMA foreign_key_check",
            "PRAGMA integrity_check(10)",
            "PRAGMA user_version",
            "PRAGMA compile_options",
            "PRAGMA database_list",
            "PRAGMA journal_mode",
            "BEGIN",
            "BEGIN DEFERRED TRANSACTION",
            "COMMIT",
            "END",
            "ROLLBACK TO s",
            "SAVEPOINT s",
            "RELEASE s",
            "SELECT 'DROP TABLE t'",
            "SELECT \"delete\", [update], `insert` FROM t -- DROP TABLE t",
            "/* DELETE FROM t */ SELECT 1",
            "SELECT 'it''s; DELETE FROM t'",
            "SELECT \"a\\\"; SELECT 1",
            ".tables",
            "  .schema users",
        ] {
            assert!(!sqlite(read), "{read}");
        }
        for write in [
            "INSERT INTO t VALUES (1)",
            "INSERT INTO t VALUES (1) RETURNING *",
            "REPLACE INTO t VALUES (1)",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "CREATE TABLE t (id INTEGER)",
            "CREATE TEMP TABLE t (id INTEGER)",
            "DROP VIEW v",
            "ALTER TABLE t RENAME TO u",
            "CREATE TRIGGER tr AFTER INSERT ON t BEGIN UPDATE u SET n = n + 1; END",
            "ATTACH DATABASE '/tmp/x.db' AS x",
            "DETACH x",
            "VACUUM",
            "VACUUM INTO '/tmp/copy.db'",
            "REINDEX",
            "ANALYZE",
            "BEGIN IMMEDIATE",
            "BEGIN EXCLUSIVE TRANSACTION",
            "WITH c AS (SELECT 1) DELETE FROM t",
            "WITH c AS (SELECT 1) INSERT INTO t SELECT * FROM c",
            "WITH c AS (SELECT 1) UPDATE t SET a = 1",
            "WITH c AS (SELECT 1) REPLACE INTO t SELECT * FROM c",
            "PRAGMA user_version = 5",
            "PRAGMA main.user_version = 5",
            "PRAGMA user_version(5)",
            "PRAGMA journal_mode = WAL",
            "PRAGMA journal_mode(WAL)",
            "PRAGMA foreign_keys = OFF",
            "PRAGMA query_only = 0",
            "PRAGMA writable_schema = ON",
            "PRAGMA optimize",
            "PRAGMA wal_checkpoint",
            "PRAGMA incremental_vacuum",
            "PRAGMA some_future_pragma",
            "PRAGMA",
            "SELECT 1; DELETE FROM t",
            "select '; '; drop table t",
            "SELECT 1 -- x\n; DELETE FROM t",
            "SELECT 1 /* ; */; DELETE FROM t",
            ".tables; DELETE FROM t",
            // Backslashes escape nothing in SQLite, so the string ends at the second quote.
            "SELECT '\\'; DELETE FROM t; --'",
            "(SELECT 1)",
        ] {
            assert!(sqlite(write), "{write}");
        }
    }
}
