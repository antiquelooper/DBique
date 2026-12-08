//! Redis behavior fixed by the audit, against the Redis in dev/docker-compose.yml: replies the
//! AI Run path may not hold whole, key names kept out of the MCP key sample, copying from a
//! read-only connection, an overwrite import that fails half way, and the key tree's listing
//! (each key once, why it stops short). Skipped unless DBIQUE_IT=1. Uses db 15 (db 12 for the
//! copy target); every test removes its keys before and after it runs.

use std::collections::HashSet;
use std::time::Duration;

use dbique_lib::db::redis::tools::transfer::{ImportReport, export_keys, import_keys};
use dbique_lib::db::redis::tools::{copy_to, delete_keys};
use dbique_lib::db::redis::{self as db_redis, KEY_LIMIT, LIST_BUDGET, Truncation};
use dbique_lib::db::{QueryResult, ROW_LIMIT, Session};
use dbique_lib::error::AppError;
use dbique_lib::mcp::Server;
use dbique_lib::store::Connection;
use redis::aio::ConnectionManager;
use serde_json::{Value, json};

/// The tests share db 15, so they take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DB: &str = "15";
const TARGET_DB: &str = "12";
const PASSWORD: &str = "dbique";
const PREFIX: &str = "it_audit_redis:";
/// Keys that name people, to check they never reach an AI agent.
const PEOPLE: &[&str] = &["user:alice:profile", "user:alice:prefs", "user:bob:profile"];

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(db: &str, read_only: bool) -> Connection {
    // Built from JSON so fields added to `Connection` later take their defaults.
    serde_json::from_value(json!({
        "id": "",
        "name": "it",
        "folderId": null,
        "kind": "redis",
        "host": "127.0.0.1",
        "port": 36379,
        "username": null,
        "database": db,
        "tls": false,
        "srv": false,
        "readOnly": read_only,
    }))
    .unwrap()
}

/// Everything these tests may leave in db 15 and db 12.
async fn clean(manager: &ConnectionManager) {
    delete_keys(manager, DB, PREFIX).await.unwrap();
    delete_keys(manager, DB, "dbique-import:").await.unwrap();
    delete_keys(manager, DB, "user:").await.unwrap();
    delete_keys(manager, TARGET_DB, PREFIX).await.unwrap();
}

/// A session on a clean slate.
async fn fresh() -> (Session, ConnectionManager) {
    let session = Session::connect(&conn(DB, false), Some(PASSWORD))
        .await
        .unwrap();
    let manager = session.redis().unwrap().clone();
    clean(&manager).await;
    (session, manager)
}

/// Runs `fill` as one pipeline in db 15.
async fn send(manager: &ConnectionManager, fill: impl FnOnce(&mut redis::Pipeline)) {
    let mut pipe = redis::pipe();
    pipe.cmd("SELECT").arg(DB).ignore();
    fill(&mut pipe);
    pipe.query_async::<()>(&mut manager.clone()).await.unwrap();
}

/// `count` string keys named `{PREFIX}k:{i}`, in pipelines of a thousand.
async fn fill_keys(manager: &ConnectionManager, count: usize) {
    for start in (0..count).step_by(1000) {
        send(manager, |p| {
            for i in start..count.min(start + 1000) {
                p.cmd("SET").arg(format!("{PREFIX}k:{i}")).arg("v").ignore();
            }
        })
        .await;
    }
}

async fn run(session: &Session, query: &str) -> QueryResult {
    session
        .execute(&conn(DB, false), query, Some(DB))
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

async fn refused(session: &Session, query: &str) -> String {
    match session.execute(&conn(DB, false), query, Some(DB)).await {
        Err(AppError::Invalid(message)) => message,
        other => panic!("{query} should be refused, got {other:?}"),
    }
}

/// The first cell of a reply that is one number.
async fn number(session: &Session, query: &str) -> i64 {
    run(session, query).await.rows[0][0].as_i64().unwrap()
}

/// The single cells of a reply that is a list of strings.
async fn column(session: &Session, query: &str) -> Vec<String> {
    run(session, query)
        .await
        .rows
        .iter()
        .map(|row| row[0].as_str().unwrap().to_string())
        .collect()
}

async fn exists(session: &Session, key: &str) -> bool {
    number(session, &format!("EXISTS {key}")).await == 1
}

/// A scratch key an import leaves behind is a leak; none may exist after it, failed or not.
async fn scratch_keys(manager: &ConnectionManager) -> usize {
    db_redis::list_keys(manager, DB, Some("dbique-import:*"), LIST_BUDGET)
        .await
        .unwrap()
        .keys
        .len()
}

#[tokio::test]
async fn ai_run_reads_are_bounded() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;

    // KEYS walks the whole keyspace in one blocking command.
    for query in ["KEYS *", "keys it_audit_redis:*"] {
        let message = refused(&session, query).await;
        assert!(message.contains("SCAN"), "{message}");
    }

    // 3000 members: a read by score returns the cap and says there was more.
    let zset = format!("{PREFIX}z");
    let members: Vec<String> = (1..=3000).map(|i| format!("{i} m{i}")).collect();
    run(&session, &format!("ZADD {zset} {}", members.join(" "))).await;
    for query in [
        format!("ZRANGEBYSCORE {zset} -inf +inf"),
        // A LIMIT of the user's own is cut to the cap too.
        format!("ZRANGEBYSCORE {zset} -inf +inf LIMIT 0 100000"),
        format!("ZRANGE {zset} -inf +inf BYSCORE"),
    ] {
        let reply = run(&session, &query).await;
        assert_eq!(reply.rows.len(), ROW_LIMIT, "{query}");
        assert!(reply.truncated, "{query}");
    }
    // A range inside the cap comes back whole.
    let reply = run(&session, &format!("ZRANGEBYSCORE {zset} 1 5")).await;
    assert_eq!(reply.rows.len(), 5);
    assert!(!reply.truncated);

    // A hash over 100k fields is refused before the server builds the reply.
    let hash = format!("{PREFIX}h");
    for chunk in 0..10 {
        send(&manager, |p| {
            let cmd = p.cmd("HSET").arg(&hash);
            for i in chunk * 10_001..(chunk + 1) * 10_001 {
                cmd.arg(format!("f{i}")).arg("v");
            }
            cmd.ignore();
        })
        .await;
    }
    run(&session, &format!("HSET {hash} f_last v")).await;
    assert_eq!(number(&session, &format!("HLEN {hash}")).await, 100_011);
    for query in [format!("HKEYS {hash}"), format!("HGETALL {hash}")] {
        let message = refused(&session, &query).await;
        assert!(message.contains("HSCAN"), "{message}");
    }
    // The same command on a small hash runs as typed.
    let small = format!("{PREFIX}small");
    run(&session, &format!("HSET {small} a 1 b 2")).await;
    let mut fields = column(&session, &format!("HKEYS {small}")).await;
    fields.sort();
    assert_eq!(fields, ["a", "b"]);
    let mut pairs = run(&session, &format!("HGETALL {small}")).await.rows;
    pairs.sort_by_key(|row| row[0].to_string());
    assert_eq!(pairs, [[json!("a"), json!("1")], [json!("b"), json!("2")]]);

    // A whole rank range of a collection under the size cap runs, cut at the row limit.
    for query in [
        format!("ZRANGE {zset} 0 -1 WITHSCORES"),
        format!("ZREVRANGE {zset} 0 -1"),
    ] {
        let reply = run(&session, &query).await;
        assert_eq!(reply.rows.len(), ROW_LIMIT, "{query}");
        assert!(reply.truncated, "{query}");
    }
    let list = format!("{PREFIX}l");
    let items: Vec<String> = (0..1500).map(|i| i.to_string()).collect();
    run(&session, &format!("RPUSH {list} {}", items.join(" "))).await;
    let reply = run(&session, &format!("LRANGE {list} 0 -1")).await;
    assert_eq!((reply.rows.len(), reply.truncated), (ROW_LIMIT, true));
    assert_eq!(reply.rows[999][0], json!("999"));

    // A huge value is cut for display and says so.
    let blob = format!("{PREFIX}blob");
    send(&manager, |p| {
        p.cmd("SET").arg(&blob).arg("가".repeat(1 << 20)).ignore();
    })
    .await;
    let reply = run(&session, &format!("GET {blob}")).await;
    let shown = reply.rows[0][0].as_str().unwrap();
    assert!(
        shown.ends_with('…') && shown.len() < 1 << 21,
        "{}",
        shown.len()
    );

    // On a list over the size cap, a range whose bounds cap the reply runs; a whole one does not.
    let big = format!("{PREFIX}big");
    for chunk in 0..10 {
        send(&manager, |p| {
            let cmd = p.cmd("RPUSH").arg(&big);
            for i in chunk * 10_001..(chunk + 1) * 10_001 {
                cmd.arg(i);
            }
            cmd.ignore();
        })
        .await;
    }
    let reply = run(&session, &format!("LRANGE {big} 0 500")).await;
    assert_eq!((reply.rows.len(), reply.truncated), (501, false));
    let message = refused(&session, &format!("LRANGE {big} 0 -1")).await;
    assert!(message.contains("smaller range"), "{message}");

    clean(&manager).await;
}

#[tokio::test]
async fn key_patterns_never_show_key_names() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;
    for key in PEOPLE {
        run(&session, &format!("SET {key} secretvalue")).await;
    }

    let sample = db_redis::key_patterns(&manager, Some(DB)).await.unwrap();
    let shown = format!("{:?}", sample.patterns);
    for hidden in ["alice", "bob", "profile", "prefs"] {
        assert!(!shown.contains(hidden), "{hidden} leaked: {shown}");
    }
    let people = sample
        .patterns
        .iter()
        .find(|p| p.pattern == "user:*:*")
        .unwrap_or_else(|| panic!("no user:*:* in {shown}"));
    assert_eq!(people.count, PEOPLE.len());

    // And the text an MCP client reads.
    let mut server = Server::new(conn(DB, false), Some(PASSWORD.into()));
    let reply = server
        .handle(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "key_patterns", "arguments": {} },
        }))
        .await
        .unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert_ne!(reply["result"]["isError"], json!(true), "{text}");
    for hidden in ["alice", "bob", "profile", "prefs", "secretvalue"] {
        assert!(!text.contains(hidden), "{hidden} leaked:\n{text}");
    }
    assert!(
        text.lines()
            .any(|l| l.trim() == "user:*:* (string, 3 keys)"),
        "{text}"
    );

    clean(&manager).await;
}

#[tokio::test]
async fn a_key_copies_from_a_read_only_connection() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;
    let read_only = conn(DB, true);
    let source = Session::connect(&read_only, Some(PASSWORD)).await.unwrap();
    // The connection really is read-only: it refuses a write of its own.
    let write = source.execute(&read_only, "SET it_audit_redis:x 1", Some(DB));
    assert!(write.await.is_err());
    assert!(!exists(&session, "it_audit_redis:x").await);

    let key = format!("{PREFIX}src");
    run(&session, &format!("HSET {key} a 1 b 2")).await;
    run(&session, &format!("PEXPIRE {key} 100000")).await;

    let target = Session::connect(&conn(TARGET_DB, false), Some(PASSWORD))
        .await
        .unwrap();
    let to = format!("{PREFIX}copy");
    copy_to(
        source.redis().unwrap(),
        DB,
        &key,
        target.redis().unwrap(),
        TARGET_DB,
        &to,
        false,
    )
    .await
    .unwrap();
    let on_target = |query: String| {
        let target = &target;
        async move {
            target
                .execute(&conn(TARGET_DB, false), &query, Some(TARGET_DB))
                .await
                .unwrap()
        }
    };
    let copied = on_target(format!("HGETALL {to}")).await;
    let pairs: HashSet<(String, String)> = copied
        .rows
        .iter()
        .map(|r| (r[0].as_str().unwrap().into(), r[1].as_str().unwrap().into()))
        .collect();
    assert_eq!(
        pairs,
        HashSet::from([("a".into(), "1".into()), ("b".into(), "2".into())])
    );
    let ttl = on_target(format!("PTTL {to}")).await.rows[0][0]
        .as_i64()
        .unwrap();
    assert!((1..=100_000).contains(&ttl), "ttl {ttl}");
    // The source is untouched.
    assert!(exists(&session, &key).await);

    // An existing name is refused unless it is to be replaced.
    let again = copy_to(
        source.redis().unwrap(),
        DB,
        &key,
        target.redis().unwrap(),
        TARGET_DB,
        &to,
        false,
    )
    .await;
    assert!(
        matches!(&again, Err(AppError::Invalid(m)) if m.contains("already exists")),
        "{again:?}"
    );
    run(&session, &format!("HSET {key} c 3")).await;
    copy_to(
        source.redis().unwrap(),
        DB,
        &key,
        target.redis().unwrap(),
        TARGET_DB,
        &to,
        true,
    )
    .await
    .unwrap();
    let len = on_target(format!("HLEN {to}")).await.rows[0][0].as_i64();
    assert_eq!(len, Some(3));

    clean(&manager).await;
}

/// Imports `lines` as an export file over db 15, replacing existing keys.
async fn overwrite_import(manager: &ConnectionManager, lines: &[Value]) -> ImportReport {
    let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
    overwrite_import_text(manager, &lines.join("\n")).await
}

/// Same, for a body that may hold a line that is not valid JSON.
async fn overwrite_import_text(manager: &ConnectionManager, body: &str) -> ImportReport {
    let path = std::env::temp_dir().join(format!(
        "dbique_audit_redis_{}.jsonl",
        uuid::Uuid::new_v4().simple()
    ));
    let header = json!({ "format": "dbique-redis-jsonl", "version": 1 });
    std::fs::write(&path, format!("{header}\n{body}\n")).unwrap();
    let report = import_keys(manager, DB, &path, true).await;
    let _ = std::fs::remove_file(&path);
    report.unwrap()
}

#[tokio::test]
async fn a_failed_overwrite_import_keeps_the_old_value() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;
    let zset = format!("{PREFIX}zs");
    let stream = format!("{PREFIX}st");
    let list = format!("{PREFIX}ls");
    run(&session, &format!("ZADD {zset} 1 old")).await;
    run(&session, &format!("XADD {stream} 1-1 f old")).await;
    run(&session, &format!("RPUSH {list} old")).await;

    // A later chunk whose score is not a number.
    let report = overwrite_import(
        &manager,
        &[
            json!({ "key": zset, "type": "zset", "ttlMs": null, "value": [["m1", "1"]] }),
            json!({ "key": zset, "type": "zset", "cont": true, "value": [["m2", "abc"]] }),
            json!({ "key": zset, "type": "zset", "cont": true, "value": [["m3", "3"]] }),
        ],
    )
    .await;
    assert!(report.failed >= 1, "{report:?}");
    assert_eq!(report.written, 0, "{report:?}");
    assert_eq!(
        column(&session, &format!("ZRANGE {zset} 0 -1")).await,
        ["old"]
    );
    assert_eq!(scratch_keys(&manager).await, 0);

    // A later chunk with a stream entry id the server refuses.
    let entry = |id: &str| json!([{ "id": id, "fields": [["f", "new"]] }]);
    let report = overwrite_import(
        &manager,
        &[
            json!({ "key": stream, "type": "stream", "ttlMs": null, "value": entry("5-1") }),
            json!({ "key": stream, "type": "stream", "cont": true, "value": entry("not-an-id") }),
        ],
    )
    .await;
    assert!(report.failed >= 1, "{report:?}");
    assert_eq!(report.written, 0, "{report:?}");
    let ids = run(&session, &format!("XRANGE {stream} - +")).await;
    assert_eq!(ids.rows.len(), 1, "{ids:?}");
    assert_eq!(ids.rows[0][0][0], json!("1-1"));
    assert_eq!(scratch_keys(&manager).await, 0);

    // A continuation line that is cut off abandons its key; the next key still imports.
    let body = [
        json!({ "key": list, "type": "list", "ttlMs": null, "value": ["a"] }).to_string(),
        format!(r#"{{"key":"{list}","type":"list","cont":true,"value":["b""#),
        json!({ "key": list, "type": "list", "cont": true, "value": ["c"] }).to_string(),
        json!({ "key": format!("{PREFIX}ok"), "type": "list", "ttlMs": null, "value": ["x", "y"] })
            .to_string(),
    ]
    .join("\n");
    let report = overwrite_import_text(&manager, &body).await;
    assert!(report.failed >= 1, "{report:?}");
    assert_eq!(report.written, 1, "{report:?}");
    assert_eq!(
        column(&session, &format!("LRANGE {list} 0 -1")).await,
        ["old"]
    );
    assert_eq!(
        column(&session, &format!("LRANGE {PREFIX}ok 0 -1")).await,
        ["x", "y"]
    );
    assert_eq!(scratch_keys(&manager).await, 0);

    // And a file that is fine replaces the key whole, with its TTL.
    let report = overwrite_import(
        &manager,
        &[
            json!({ "key": list, "type": "list", "ttlMs": 60000, "value": ["a", "b"] }),
            json!({ "key": list, "type": "list", "cont": true, "value": ["c"] }),
        ],
    )
    .await;
    assert_eq!(report.failed, 0, "{report:?}");
    assert_eq!(report.written, 1, "{report:?}");
    assert_eq!(
        column(&session, &format!("LRANGE {list} 0 -1")).await,
        ["a", "b", "c"]
    );
    let ttl = number(&session, &format!("PTTL {list}")).await;
    assert!((1..=60_000).contains(&ttl), "ttl {ttl}");
    assert_eq!(scratch_keys(&manager).await, 0);

    clean(&manager).await;
}

#[tokio::test]
async fn the_tree_lists_each_key_once() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;
    fill_keys(&manager, 3000).await;

    let list = db_redis::list_keys(&manager, DB, Some("it_audit_redis:k:"), LIST_BUDGET)
        .await
        .unwrap();
    let names: HashSet<&str> = list.keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(list.keys.len(), 3000);
    assert_eq!(names.len(), 3000, "a key was listed twice");
    assert_eq!(list.truncated, None);
    assert!(
        list.keys
            .iter()
            .all(|k| k.meta.as_deref() == Some("string"))
    );
    // The tree's own entry point lists the same.
    let nodes = session
        .list_objects(&conn(DB, false), &[DB.into()], Some("it_audit_redis:k:"))
        .await
        .unwrap();
    assert_eq!(nodes.len(), 3000);

    clean(&manager).await;
}

#[tokio::test]
async fn the_tree_says_why_a_listing_is_short() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (_, manager) = fresh().await;

    // Exactly the cap is a complete listing; one more key is not.
    fill_keys(&manager, KEY_LIMIT).await;
    let list = db_redis::list_keys(&manager, DB, None, LIST_BUDGET)
        .await
        .unwrap();
    assert_eq!(list.keys.len(), KEY_LIMIT);
    assert_eq!(list.truncated, None);
    send(&manager, |p| {
        p.cmd("SET")
            .arg(format!("{PREFIX}one-more"))
            .arg("v")
            .ignore();
    })
    .await;
    let list = db_redis::list_keys(&manager, DB, None, LIST_BUDGET)
        .await
        .unwrap();
    assert_eq!(list.keys.len(), KEY_LIMIT);
    assert_eq!(list.truncated, Some(Truncation::Limit));
    assert_eq!(
        serde_json::to_value(list.truncated).unwrap(),
        json!("limit")
    );

    // A budget that is gone after the first SCAN round cuts the listing short, with what that
    // round found.
    clean(&manager).await;
    fill_keys(&manager, 4000).await;
    let list = db_redis::list_keys(&manager, DB, None, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(list.truncated, Some(Truncation::Time));
    assert!(
        !list.keys.is_empty() && list.keys.len() < 4000,
        "{} keys",
        list.keys.len()
    );
    assert_eq!(serde_json::to_value(list.truncated).unwrap(), json!("time"));

    // A search that finds nothing when the budget is gone is an error, not an empty list.
    let none =
        db_redis::list_keys(&manager, DB, Some("it_audit_redis:none:*"), Duration::ZERO).await;
    assert!(
        matches!(&none, Err(AppError::Query(m)) if m.contains("No key matched")),
        "{none:?}"
    );
    // With time to finish, the same search is an empty, complete list.
    let none = db_redis::list_keys(&manager, DB, Some("it_audit_redis:none:*"), LIST_BUDGET)
        .await
        .unwrap();
    assert!(none.keys.is_empty());
    assert_eq!(none.truncated, None);
    assert_eq!(serde_json::to_value(none.truncated).unwrap(), Value::Null);

    clean(&manager).await;
}

/// A temporary file name for an export.
fn temp_file() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "dbique_audit_redis_{}.jsonl",
        uuid::Uuid::new_v4().simple()
    ))
}

#[tokio::test]
async fn an_export_writes_only_lines_an_import_reads() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (_, manager) = fresh().await;
    // 40 fields of 300 KB: one read of the hash is more than a line holds.
    let hash = format!("{PREFIX}big");
    let value = |i: usize| format!("{i}:{}", "v".repeat(300_000));
    send(&manager, |p| {
        let cmd = p.cmd("HSET").arg(&hash);
        for i in 0..40 {
            cmd.arg(format!("f{i}")).arg(value(i));
        }
        cmd.ignore();
    })
    .await;
    // A field no import line could hold.
    send(&manager, |p| {
        p.cmd("HSET")
            .arg(format!("{PREFIX}huge"))
            .arg("f")
            .arg("h".repeat(64 << 20))
            .ignore();
    })
    .await;

    let file = temp_file();
    let report = export_keys(&manager, DB, PREFIX, &file).await.unwrap();
    assert_eq!((report.keys, report.skipped), (1, 1), "{report:?}");
    assert!(
        report.errors[0].contains("huge") && report.errors[0].contains("64 MiB"),
        "{report:?}"
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.lines().count() > 2, "the hash takes several lines");
    assert!(text.lines().all(|line| line.len() <= 4 << 20));

    let imported = import_keys(&manager, TARGET_DB, &file, false).await;
    let _ = std::fs::remove_file(&file);
    let imported = imported.unwrap();
    assert_eq!((imported.written, imported.failed), (1, 0), "{imported:?}");
    let mut pipe = redis::pipe();
    pipe.cmd("SELECT").arg(TARGET_DB).ignore();
    pipe.cmd("HGETALL").arg(&hash);
    let (copied,): (std::collections::HashMap<String, String>,) =
        pipe.query_async(&mut manager.clone()).await.unwrap();
    assert_eq!(copied.len(), 40);
    assert!((0..40).all(|i| copied[&format!("f{i}")] == value(i)));

    clean(&manager).await;
}

#[tokio::test]
async fn an_import_that_stops_leaves_no_half_key() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (session, manager) = fresh().await;
    let list = format!("{PREFIX}ls");
    let header = json!({ "format": "dbique-redis-jsonl", "version": 1 });
    let first = json!({ "key": list, "type": "list", "ttlMs": null, "value": ["a"] });
    let long =
        json!({ "key": list, "type": "list", "cont": true, "value": ["x".repeat(64 << 20)] });
    let file = temp_file();
    std::fs::write(&file, format!("{header}\n{first}\n{long}\n")).unwrap();

    // Replacing a key: the old value stays.
    run(&session, &format!("RPUSH {list} old")).await;
    let stopped = import_keys(&manager, DB, &file, true).await;
    assert!(
        matches!(&stopped, Err(AppError::Invalid(m)) if m.contains("Line 3") && m.contains("64 MiB")),
        "{stopped:?}"
    );
    assert_eq!(
        column(&session, &format!("LRANGE {list} 0 -1")).await,
        ["old"]
    );
    assert_eq!(scratch_keys(&manager).await, 0);

    // A new key: nothing of it stays.
    run(&session, &format!("DEL {list}")).await;
    assert!(import_keys(&manager, DB, &file, false).await.is_err());
    let _ = std::fs::remove_file(&file);
    assert!(!exists(&session, &list).await);

    clean(&manager).await;
}

#[tokio::test]
async fn a_binary_key_name_says_how_to_reach_it() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let (_, manager) = fresh().await;
    // A Java-serialized name, as Spring's default RedisTemplate writes it.
    let key = [PREFIX.as_bytes(), b"\xac\xed\x00\x05t\x00\x04user"].concat();
    send(&manager, |p| {
        p.cmd("SET").arg(key.as_slice()).arg("v").ignore();
    })
    .await;

    // The tree shows its bytes the way redis-cli prints them, not as replacement characters.
    let list = db_redis::list_keys(&manager, DB, Some(PREFIX), LIST_BUDGET)
        .await
        .unwrap();
    let names: Vec<&str> = list.keys.iter().map(|k| k.name.as_str()).collect();
    let name = format!(r"{PREFIX}\xac\xed\x00\x05t\x00\x04user");
    assert_eq!(names, [name.as_str()]);

    // Opening it says how to reach it, and that way works in the CLI.
    let opened = db_redis::key_info(&manager, DB, &name).await;
    let command = format!("TYPE \"{name}\"");
    assert!(
        matches!(&opened, Err(AppError::NotFound(m)) if m.contains(&command)),
        "{opened:?}"
    );
    let typed = db_redis::cli::run(&manager, &command, Some(DB), None)
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(typed.reply).unwrap()["v"], "string");

    // Deleting it or removing its TTL from the app says the same, and leaves it alone.
    for edit in [db_redis::KeyEdit::Delete, db_redis::KeyEdit::Persist] {
        let result = db_redis::edit_key(&manager, DB, &name, edit).await;
        assert!(
            matches!(&result, Err(AppError::NotFound(m)) if m.contains(&command)),
            "{result:?}"
        );
    }
    let exists = db_redis::cli::run(&manager, &format!("EXISTS \"{name}\""), Some(DB), None)
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(exists.reply).unwrap()["v"], "1");

    clean(&manager).await;
}
