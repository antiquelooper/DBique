//! Redis workspace features against the Redis in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Uses db 7 and keys named
//! `it_redis_ui:*`, which each test removes before and after it runs.

use dbique_lib::db::redis::{KeyEdit, command_info, create_key_items, key_info, key_page};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

/// The tests share db 7 and clean it by key name, so they take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DB: &str = "7";
const PASSWORD: &str = "dbique";
const KEYS: &[&str] = &[
    "it_redis_ui:h",
    "it_redis_ui:l",
    "it_redis_ui:s",
    "it_redis_ui:z",
    "it_redis_ui:x",
    "it_redis_ui:str",
    "it_redis_ui:ttl",
    "it_redis_ui:taken",
    "it_redis_ui:bad",
    "it_redis_ui:mixed",
    "it_redis_ui:long",
    "it_redis_ui:cmd",
    "it_redis_ui:cmd2",
    "it_redis_ui:other",
    "it_redis_ui:sel",
];

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Redis,
        host: "127.0.0.1".into(),
        port: 36379,
        username: None,
        database: Some(DB.into()),
        tls: false,
        tls_ca_file: None,
        tls_skip_verify: false,
        srv: false,
        production: false,
        read_only: false,
        auth_database: None,
        file: None,
        ssh: None,
    }
}

async fn run(session: &Session, query: &str, db: &str) -> QueryResult {
    session
        .execute(&conn(), query, Some(db))
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

/// A session on a clean slate: none of this file's keys exist.
async fn fresh() -> Session {
    let session = Session::connect(&conn(), Some(PASSWORD)).await.unwrap();
    clean(&session).await;
    session
}

async fn clean(session: &Session) {
    run(session, &format!("UNLINK {}", KEYS.join(" ")), DB).await;
}

fn items(values: Value) -> Vec<KeyEdit> {
    serde_json::from_value(values).unwrap()
}

async fn create(session: &Session, key: &str, values: Value, ttl_ms: Option<i64>) {
    create_key_items(session.redis().unwrap(), DB, key, &items(values), ttl_ms)
        .await
        .unwrap_or_else(|e| panic!("create {key}: {e}"));
}

async fn refused(session: &Session, key: &str, values: Value, ttl_ms: Option<i64>) -> AppError {
    create_key_items(session.redis().unwrap(), DB, key, &items(values), ttl_ms)
        .await
        .expect_err(key)
}

/// Every element of a key, as `(key, value, score)`.
async fn all(session: &Session, key: &str) -> Vec<(Option<String>, String, Option<String>)> {
    let page = key_page(session.redis().unwrap(), DB, key, "0", 1000, None)
        .await
        .unwrap();
    assert!(page.done, "{key} should fit one page");
    page.items
        .into_iter()
        .map(|i| (i.key, i.value, i.score))
        .collect()
}

async fn exists(session: &Session, key: &str) -> bool {
    let r = run(session, &format!("EXISTS {key}"), DB).await;
    r.rows[0][0] == json!(1)
}

#[tokio::test]
async fn creates_keys_from_many_rows() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;

    // A hash field repeated later keeps its last value.
    create(
        &session,
        "it_redis_ui:h",
        json!([
            { "op": "hashSet", "field": "a", "value": "1" },
            { "op": "hashSet", "field": "b", "value": "2" },
            { "op": "hashSet", "field": "a", "value": "3" },
        ]),
        None,
    )
    .await;
    let mut hash = all(&session, "it_redis_ui:h").await;
    hash.sort();
    assert_eq!(
        hash,
        [
            (Some("a".into()), "3".into(), None),
            (Some("b".into()), "2".into(), None)
        ]
    );

    // List rows keep their order.
    create(
        &session,
        "it_redis_ui:l",
        json!([
            { "op": "listPush", "value": "x", "head": false },
            { "op": "listPush", "value": "y", "head": false },
            { "op": "listPush", "value": "x", "head": false },
        ]),
        None,
    )
    .await;
    let list: Vec<_> = all(&session, "it_redis_ui:l")
        .await
        .into_iter()
        .map(|i| i.1)
        .collect();
    assert_eq!(list, ["x", "y", "x"]);

    create(
        &session,
        "it_redis_ui:s",
        json!([
            { "op": "setAdd", "member": "m1" },
            { "op": "setAdd", "member": "m2" },
            { "op": "setAdd", "member": "m1" },
        ]),
        None,
    )
    .await;
    assert_eq!(
        key_info(session.redis().unwrap(), DB, "it_redis_ui:s")
            .await
            .unwrap()
            .size,
        Some(2)
    );

    // Sorted by score; a repeated member keeps its last score; -inf sorts first.
    create(
        &session,
        "it_redis_ui:z",
        json!([
            { "op": "zsetAdd", "member": "b", "score": "2" },
            { "op": "zsetAdd", "member": "a", "score": "9" },
            { "op": "zsetAdd", "member": "c", "score": "-inf" },
            { "op": "zsetAdd", "member": "a", "score": "1.5" },
        ]),
        None,
    )
    .await;
    let zset: Vec<_> = all(&session, "it_redis_ui:z")
        .await
        .into_iter()
        .map(|i| (i.1, i.2.unwrap()))
        .collect();
    assert_eq!(
        zset,
        [
            ("c".to_string(), "-inf".to_string()),
            ("a".into(), "1.5".into()),
            ("b".into(), "2".into())
        ]
    );

    // A stream's rows are the fields of its first entry.
    create(
        &session,
        "it_redis_ui:x",
        json!([{ "op": "streamAdd", "id": null, "fields": [["f1", "v1"], ["f2", "v2"]] }]),
        None,
    )
    .await;
    let entries = all(&session, "it_redis_ui:x").await;
    assert_eq!(entries.len(), 1);
    let fields: Value = serde_json::from_str(&entries[0].1).unwrap();
    assert_eq!(fields, json!({ "f1": "v1", "f2": "v2" }));

    // A string is still one value.
    create(
        &session,
        "it_redis_ui:str",
        json!([{ "op": "stringSet", "value": "hello" }]),
        None,
    )
    .await;
    assert_eq!(
        all(&session, "it_redis_ui:str").await[0].1,
        "hello".to_string()
    );

    clean(&session).await;
}

#[tokio::test]
async fn sets_the_ttl_with_the_rows() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    create(
        &session,
        "it_redis_ui:ttl",
        json!([
            { "op": "setAdd", "member": "a" },
            { "op": "setAdd", "member": "b" },
        ]),
        Some(60_000),
    )
    .await;
    let info = key_info(session.redis().unwrap(), DB, "it_redis_ui:ttl")
        .await
        .unwrap();
    assert_eq!(info.size, Some(2));
    assert!((1..=60_000).contains(&info.ttl_ms), "ttl {}", info.ttl_ms);

    // No TTL: the key never expires.
    create(
        &session,
        "it_redis_ui:long",
        json!([{ "op": "stringSet", "value": "v" }]),
        None,
    )
    .await;
    let info = key_info(session.redis().unwrap(), DB, "it_redis_ui:long")
        .await
        .unwrap();
    assert_eq!(info.ttl_ms, -1);
    clean(&session).await;
}

#[tokio::test]
async fn refuses_without_writing_anything() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let invalid = |e: AppError| matches!(e, AppError::Invalid(_));

    // A name that exists keeps its value.
    create(
        &session,
        "it_redis_ui:taken",
        json!([{ "op": "hashSet", "field": "old", "value": "1" }]),
        None,
    )
    .await;
    let taken = refused(
        &session,
        "it_redis_ui:taken",
        json!([
            { "op": "hashSet", "field": "new", "value": "2" },
            { "op": "hashSet", "field": "old", "value": "3" },
        ]),
        Some(60_000),
    )
    .await;
    assert!(invalid(taken));
    assert_eq!(
        all(&session, "it_redis_ui:taken").await,
        [(Some("old".into()), "1".into(), None)]
    );
    assert_eq!(
        key_info(session.redis().unwrap(), DB, "it_redis_ui:taken")
            .await
            .unwrap()
            .ttl_ms,
        -1,
        "a refused create must not set a TTL either"
    );

    // Rejected before anything is sent.
    let bad = "it_redis_ui:bad";
    for (values, ttl) in [
        (json!([]), None),
        (
            json!([{ "op": "zsetAdd", "member": "a", "score": "1" }, { "op": "zsetAdd", "member": "b", "score": "x" }]),
            None,
        ),
        (
            json!([{ "op": "setAdd", "member": "a" }, { "op": "hashSet", "field": "f", "value": "v" }]),
            None,
        ),
        (
            json!([{ "op": "stringSet", "value": "a" }, { "op": "stringSet", "value": "b" }]),
            None,
        ),
        (json!([{ "op": "persist" }]), None),
        (json!([{ "op": "setAdd", "member": "a" }]), Some(0)),
        (json!([{ "op": "setAdd", "member": "a" }]), Some(-5)),
        // 101 years: the server would refuse the expiry after queueing the SADD.
        (
            json!([{ "op": "setAdd", "member": "a" }]),
            Some(101 * 366 * 24 * 3600 * 1000),
        ),
        (json!([{ "op": "setAdd", "member": "a" }]), Some(i64::MAX)),
    ] {
        let e = refused(&session, bad, values.clone(), ttl).await;
        assert!(invalid(e), "{values} ttl {ttl:?}");
        assert!(!exists(&session, bad).await, "{values} ttl {ttl:?}");
    }

    // The server refuses these scores (overflow, underflow) only when the MULTI runs, after the
    // first row was queued: they are refused before anything is sent.
    for score in ["1e999", "-1e999", "1e-999"] {
        let e = refused(
            &session,
            "it_redis_ui:mixed",
            json!([
                { "op": "zsetAdd", "member": "a", "score": "1" },
                { "op": "zsetAdd", "member": "b", "score": score },
            ]),
            Some(60_000),
        )
        .await;
        assert!(invalid(e), "{score}");
        assert!(!exists(&session, "it_redis_ui:mixed").await);
    }
    clean(&session).await;
}

/// The command table agrees with a real server: what `command_info` says a command creates is
/// the type the key has afterwards, and a `SELECT` in one command moves nothing shared.
#[tokio::test]
async fn command_info_matches_the_server() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let key = "it_redis_ui:cmd";
    for line in [
        format!("SET {key} v"),
        format!("SETEX {key} 100 v"),
        format!("APPEND {key} v"),
        format!("INCR {key}"),
        format!("INCRBYFLOAT {key} 1.5"),
        format!("MSET {key} v it_redis_ui:other v"),
        format!("PFADD {key} a"),
        format!("HSET {key} f v"),
        format!("HMSET {key} f v"),
        format!("HINCRBY {key} f 1"),
        format!("LPUSH {key} a"),
        format!("RPUSH {key} a"),
        format!("SADD {key} a"),
        format!("ZADD {key} 1 a"),
        format!("ZINCRBY {key} 1 a"),
        format!("GEOADD {key} 13.4 52.5 berlin"),
        format!("XADD {key} * f v"),
    ] {
        let info = command_info(&line).unwrap();
        assert_eq!(info.key.as_deref(), Some(key), "{line}");
        let expected = info
            .creates
            .unwrap_or_else(|| panic!("{line} creates a key"));

        run(&session, &line, DB).await;
        let actual = key_info(session.redis().unwrap(), DB, key)
            .await
            .unwrap_or_else(|e| panic!("{line}: {e}"))
            .kind;
        assert_eq!(actual, expected, "{line}");
        run(&session, &format!("UNLINK {key} it_redis_ui:other"), DB).await;
    }

    // Commands that take a subcommand first, and the ones that only read, point at the key.
    run(&session, &format!("SET {key} v"), DB).await;
    for line in [
        format!("OBJECT ENCODING {key}"),
        format!("MEMORY USAGE {key}"),
        format!("TTL {key}"),
        format!("TYPE {key}"),
        format!("GETRANGE {key} 0 1"),
        format!("EXPIRE {key} 100"),
    ] {
        let info = command_info(&line).unwrap();
        assert_eq!(info.key.as_deref(), Some(key), "{line}");
        assert_eq!(info.creates, None, "{line}");
        run(&session, &line, DB).await;
    }

    // DEL reports every key it removed.
    run(&session, &format!("SET {key}2 v"), DB).await;
    let del = format!("DEL {key} {key}2");
    assert_eq!(
        command_info(&del).unwrap().removes,
        [key.to_string(), format!("{key}2")]
    );
    run(&session, &del, DB).await;
    assert!(!exists(&session, key).await);
    clean(&session).await;
}

#[tokio::test]
async fn select_in_a_command_leaves_other_commands_alone() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    run(&session, "SET it_redis_ui:sel here", DB).await;
    assert_eq!(
        command_info("SELECT 3").unwrap().select.as_deref(),
        Some("3")
    );

    // The tab that runs `SELECT 3` follows it on its own; the shared connection does not.
    run(&session, "SELECT 3", DB).await;
    let still = run(&session, "GET it_redis_ui:sel", DB).await;
    assert_eq!(still.rows[0][0], json!("here"));
    let elsewhere = run(&session, "GET it_redis_ui:sel", "3").await;
    assert_eq!(elsewhere.rows[0][0], Value::Null);
    clean(&session).await;
}
