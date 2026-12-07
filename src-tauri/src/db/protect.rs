//! Which statements write: the guard of read-only connections and the question
//! production connections ask. Read off the text alone, the server is not consulted.
//!
//! The classification leans safe where it can. MySQL and MongoDB name what reads and treat
//! anything unknown as a write. Redis names what writes, so a command missing from its lists
//! counts as a read. A wrongly flagged read costs one extra confirmation, a missed write costs
//! data.

use mongodb::bson::{Bson, Document};

use super::mongo_shell::{self, Statement};
use crate::error::AppError;
use crate::store::{Connection, Kind};

/// Does `query` change data, schema, settings or locks on the server?
pub fn is_write(kind: Kind, query: &str) -> bool {
    match kind {
        Kind::Mysql => mysql_writes(query),
        Kind::Mongodb => mongo_writes(query),
        Kind::Redis => redis_writes(query),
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
        "set" => !words.iter().any(|w| {
            matches!(
                w.as_str(),
                "global" | "persist" | "persist_only" | "password" | "transaction" | "default"
            ) || w.starts_with("@@global.")
                || w.starts_with("@@persist")
                // Lifting the connection's read-only mode is a write as far as protection goes.
                || w.contains("read_only")
        }),
        "begin" => !has("write"),
        // `START TRANSACTION READ WRITE` lifts a read-only session default for one transaction;
        // any other START (`START REPLICA`, `START GROUP_REPLICATION`) changes the server.
        "start" => words.get(1).is_some_and(|w| w == "transaction") && !has("write"),
        "commit" | "rollback" | "savepoint" | "release" => true,
        _ => false,
    }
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
/// command document). Text that does not parse is not run, so there is nothing to protect.
fn mongo_writes(query: &str) -> bool {
    mongo_shell::parse_all(query)
        .0
        .iter()
        .any(mongo_statement_writes)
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
        // `$out` and `$merge` write the pipeline's result into a collection.
        return command.get_array("pipeline").is_ok_and(|stages| {
            stages.iter().any(|stage| match stage {
                Bson::Document(s) => s.contains_key("$out") || s.contains_key("$merge"),
                _ => false,
            })
        });
    }
    !MONGO_READS.contains(&name.as_str())
}

// --- Redis ---

/// Core commands with the `write` flag (Redis 8), plus the ones that change the server or run
/// code that may (`EVAL`, `FCALL`, `FLUSHALL`, `SHUTDOWN`, ...). Matched in uppercase.
/// ponytail: a static list, so commands of newer servers are missed until added; upgrade by
/// asking `COMMAND INFO` for the `write` flag when that matters.
const REDIS_WRITES: &[&str] = &[
    "APPEND",
    "BGREWRITEAOF",
    "BGSAVE",
    "BITOP",
    "BLMOVE",
    "BLMPOP",
    "BLPOP",
    "BRPOP",
    "BRPOPLPUSH",
    "BZMPOP",
    "BZPOPMAX",
    "BZPOPMIN",
    "COPY",
    "DEBUG",
    "DECR",
    "DECRBY",
    "DEL",
    "DELEX",
    "EVAL",
    "EVALSHA",
    "EXPIRE",
    "EXPIREAT",
    "FAILOVER",
    "FCALL",
    "FLUSHALL",
    "FLUSHDB",
    "GEOADD",
    "GEOSEARCHSTORE",
    "GETDEL",
    "GETEX",
    "GETSET",
    "HDEL",
    "HEXPIRE",
    "HEXPIREAT",
    "HGETDEL",
    "HGETEX",
    "HINCRBY",
    "HINCRBYFLOAT",
    "HMSET",
    "HPERSIST",
    "HPEXPIRE",
    "HPEXPIREAT",
    "HSET",
    "HSETEX",
    "HSETNX",
    "INCR",
    "INCRBY",
    "INCRBYFLOAT",
    "LINSERT",
    "LMOVE",
    "LMPOP",
    "LPOP",
    "LPUSH",
    "LPUSHX",
    "LREM",
    "LSET",
    "LTRIM",
    "MIGRATE",
    "MOVE",
    "MSET",
    "MSETEX",
    "MSETNX",
    "PERSIST",
    "PEXPIRE",
    "PEXPIREAT",
    "PFADD",
    "PFMERGE",
    "PSETEX",
    "REPLICAOF",
    "RESTORE",
    "RESTORE-ASKING",
    "RENAME",
    "RENAMENX",
    "RPOP",
    "RPOPLPUSH",
    "RPUSH",
    "RPUSHX",
    "SADD",
    "SAVE",
    "SDIFFSTORE",
    "SET",
    "SETBIT",
    "SETEX",
    "SETNX",
    "SETRANGE",
    "SHUTDOWN",
    "SINTERSTORE",
    "SLAVEOF",
    "SMOVE",
    "SPOP",
    "SREM",
    "SUNIONSTORE",
    "SWAPDB",
    "UNLINK",
    "VADD",
    "VREM",
    "VSETATTR",
    "XACK",
    "XACKDEL",
    "XADD",
    "XAUTOCLAIM",
    "XCLAIM",
    "XDEL",
    "XDELEX",
    "XREADGROUP",
    "XSETID",
    "XTRIM",
    "ZADD",
    "ZDIFFSTORE",
    "ZINCRBY",
    "ZINTERSTORE",
    "ZMPOP",
    "ZPOPMAX",
    "ZPOPMIN",
    "ZRANGESTORE",
    "ZREM",
    "ZREMRANGEBYLEX",
    "ZREMRANGEBYRANK",
    "ZREMRANGEBYSCORE",
    "ZUNIONSTORE",
];

/// Commands whose first argument picks the write: `CONFIG SET`, `XGROUP CREATE`, ...
const REDIS_WRITE_SUBS: &[(&str, &[&str])] = &[
    ("ACL", &["SETUSER", "DELUSER", "LOAD", "SAVE"]),
    ("CLIENT", &["KILL", "PAUSE", "UNPAUSE", "UNBLOCK"]),
    (
        "CLUSTER",
        &[
            "ADDSLOTS",
            "ADDSLOTSRANGE",
            "BUMPEPOCH",
            "DELSLOTS",
            "DELSLOTSRANGE",
            "FAILOVER",
            "FLUSHSLOTS",
            "FORGET",
            "MEET",
            "REPLICATE",
            "RESET",
            "SAVECONFIG",
            "SET-CONFIG-EPOCH",
            "SETSLOT",
        ],
    ),
    ("CONFIG", &["SET", "REWRITE", "RESETSTAT"]),
    ("FUNCTION", &["LOAD", "DELETE", "FLUSH", "RESTORE"]),
    ("LATENCY", &["RESET"]),
    ("MODULE", &["LOAD", "LOADEX", "UNLOAD"]),
    ("SCRIPT", &["FLUSH", "KILL"]),
    ("SLOWLOG", &["RESET"]),
    (
        "XGROUP",
        &[
            "CREATE",
            "CREATECONSUMER",
            "DELCONSUMER",
            "DESTROY",
            "SETID",
        ],
    ),
];

/// Verbs of the module command families (`JSON.SET`, `TS.ADD`, `BF.RESERVE`, ...) that write.
const MODULE_WRITES: &[&str] = &[
    "ADD",
    "ADDNX",
    "ALIASADD",
    "ALIASDEL",
    "ALIASUPDATE",
    "ALTER",
    "ARRAPPEND",
    "ARRINSERT",
    "ARRPOP",
    "ARRTRIM",
    "CLEAR",
    "CREATE",
    "CREATERULE",
    "DECRBY",
    "DEL",
    "DELETERULE",
    "DICTADD",
    "DICTDEL",
    "DROPINDEX",
    "FORGET",
    "INCRBY",
    "INITBYDIM",
    "INITBYPROB",
    "INSERT",
    "INSERTNX",
    "LOADCHUNK",
    "MADD",
    "MERGE",
    "MSET",
    "NUMINCRBY",
    "NUMMULTBY",
    "RESERVE",
    "RESET",
    "SET",
    "STRAPPEND",
    "SUGADD",
    "SUGDEL",
    "SYNUPDATE",
    "TOGGLE",
    "UPDATE",
];
const MODULE_FAMILIES: &[&str] = &["JSON", "TS", "BF", "CF", "CMS", "TOPK", "TDIGEST", "FT"];

fn redis_writes(line: &str) -> bool {
    let Ok(tokens) = crate::db::redis::tokenize(line) else {
        return false;
    };
    let upper = |t: &Vec<u8>| String::from_utf8_lossy(t).to_ascii_uppercase();
    let Some(name) = tokens.first().map(upper) else {
        return false;
    };
    let args: Vec<String> = tokens.iter().skip(1).map(upper).collect();
    let has = |w: &str| args.iter().any(|a| a == w);
    if REDIS_WRITES.contains(&name.as_str()) {
        return true;
    }
    if let Some((_, subs)) = REDIS_WRITE_SUBS.iter().find(|(n, _)| *n == name) {
        return args.first().is_some_and(|s| subs.contains(&s.as_str()));
    }
    match name.as_str() {
        // These write only with a destination or a mutating sub-command.
        "SORT" | "GEORADIUS" | "GEORADIUSBYMEMBER" => has("STORE") || has("STOREDIST"),
        "BITFIELD" => has("SET") || has("INCRBY"),
        _ => name.split_once('.').is_some_and(|(family, verb)| {
            MODULE_FAMILIES.contains(&family) && MODULE_WRITES.contains(&verb)
        }),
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
            "SET SESSION sql_mode = ''",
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
            "not json",
            "{}",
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
            "db.users.find(; broken",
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
            "db.getCollection('users').deleteMany({})",
            // One write anywhere in a script counts, however the rest looks.
            "db.users.find();\ndb.users.deleteMany({})",
            "use shop\ndb.users.deleteMany({})",
        ] {
            assert!(mongo(write), "{write}");
        }
    }

    #[test]
    fn redis_flags_the_write_commands() {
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
        ] {
            assert!(redis(write), "{write}");
        }
    }
}
