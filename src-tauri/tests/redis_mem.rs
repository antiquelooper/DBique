//! Redis memory analysis against the Redis in dev/docker-compose.yml. Skipped
//! unless DBIQUE_IT=1. Uses db 13 and keys named `it_redis_mem:*`, which each test removes
//! before and after it runs; other keys in db 13 are only read.

use std::time::Duration;

use dbique_lib::db::Session;
use dbique_lib::db::redis::mem::{self as redis_mem, MemReport, Progress, scan_sample};
use dbique_lib::db::redis::tools::delete_keys;
use dbique_lib::error::AppError;
use dbique_lib::store::Connection;
use redis::aio::ConnectionManager;
use serde_json::json;

/// The tests share db 13, so they take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DB: &str = "13";
const PASSWORD: &str = "dbique";
const PREFIX: &str = "it_redis_mem:";
const BULK: usize = 5000;

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    // Built from JSON so fields added to `Connection` later take their defaults.
    serde_json::from_value(json!({
        "id": "",
        "name": "it",
        "folderId": null,
        "kind": "redis",
        "host": "127.0.0.1",
        "port": 36379,
        "username": null,
        "database": DB,
        "tls": false,
        "srv": false,
    }))
    .unwrap()
}

/// A session on a clean slate: none of this file's keys exist.
async fn fresh() -> (Session, ConnectionManager) {
    let session = Session::connect(&conn(), Some(PASSWORD)).await.unwrap();
    let manager = session.redis().unwrap().clone();
    delete_keys(&manager, DB, PREFIX).await.unwrap();
    (session, manager)
}

async fn clean(manager: &ConnectionManager) {
    delete_keys(manager, DB, PREFIX).await.unwrap();
}

/// Runs `commands` in db 13 as one pipeline.
async fn send(manager: &ConnectionManager, fill: impl FnOnce(&mut redis::Pipeline)) {
    let mut pipe = redis::pipe();
    pipe.cmd("SELECT").arg(DB).ignore();
    fill(&mut pipe);
    pipe.query_async::<()>(&mut manager.clone()).await.unwrap();
}

async fn usage(manager: &ConnectionManager, key: &str) -> u64 {
    let (n,): (u64,) = redis::pipe()
        .cmd("SELECT")
        .arg(DB)
        .ignore()
        .cmd("MEMORY")
        .arg("USAGE")
        .arg(key)
        .arg("SAMPLES")
        .arg(5)
        .query_async(&mut manager.clone())
        .await
        .unwrap();
    n
}

/// Known keys: strings of known lengths under `big:`, a hash, a list and a key with a TTL.
const BIG: &[(&str, usize)] = &[
    ("it_redis_mem:big:a", 200_000),
    ("it_redis_mem:big:b", 100_000),
    ("it_redis_mem:big:c", 50_000),
    ("it_redis_mem:small:x", 2_000),
    ("it_redis_mem:small:y:z", 1_000),
];

async fn fill_known(manager: &ConnectionManager) {
    send(manager, |p| {
        for (key, len) in BIG {
            p.cmd("SET").arg(*key).arg("x".repeat(*len));
        }
        p.cmd("HSET")
            .arg("it_redis_mem:h")
            .arg("a")
            .arg("1")
            .arg("b")
            .arg("2")
            .arg("c")
            .arg("3");
        p.cmd("RPUSH")
            .arg("it_redis_mem:l")
            .arg("1")
            .arg("2")
            .arg("3")
            .arg("4")
            .arg("5")
            .arg("6")
            .arg("7");
        p.cmd("EXPIRE").arg("it_redis_mem:big:b").arg(1000);
    })
    .await;
}

fn group<'a>(groups: &'a [redis_mem::Group], name: &str) -> &'a redis_mem::Group {
    groups
        .iter()
        .find(|g| g.name == name)
        .unwrap_or_else(|| panic!("no group {name:?} in {groups:?}"))
}

async fn full_scan(manager: &ConnectionManager) -> MemReport {
    scan_sample(manager, DB, redis_mem::MAX_SAMPLE, |_| true)
        .await
        .unwrap()
}

#[tokio::test]
async fn memory_scan_reports_known_keys() {
    if !enabled() {
        return;
    }
    let _turn = SERIAL.lock().await;
    let (_session, manager) = fresh().await;
    fill_known(&manager).await;
    let report = full_scan(&manager).await;
    // What the server says about the known keys, read before the cleanup.
    let mut usages = Vec::new();
    for (key, _) in BIG {
        usages.push(usage(&manager, key).await);
    }
    clean(&manager).await;

    assert!(report.complete && !report.cancelled);
    assert_eq!(report.sampled, report.db_size);
    assert_eq!(report.estimated_bytes, report.bytes);

    // Biggest first, and the known keys come out in size order with their own counts.
    assert!(report.top.windows(2).all(|w| w[0].bytes >= w[1].bytes));
    let mine: Vec<_> = report
        .top
        .iter()
        .filter(|k| k.key.starts_with(PREFIX))
        .collect();
    let names: Vec<&str> = mine.iter().take(3).map(|k| k.key.as_str()).collect();
    assert_eq!(
        names,
        [
            "it_redis_mem:big:a",
            "it_redis_mem:big:b",
            "it_redis_mem:big:c"
        ]
    );
    for ((key, len), bytes) in BIG.iter().zip(&usages).take(3) {
        let k = mine.iter().find(|k| k.key == *key).unwrap();
        assert_eq!(k.kind, "string");
        assert_eq!(k.elements, Some(*len as u64));
        assert_eq!(k.bytes, *bytes);
    }
    let ttl = mine[1].ttl_ms.expect("big:b expires");
    assert!((990_000..=1_000_000).contains(&ttl), "ttl {ttl}");
    assert_eq!(mine[0].ttl_ms, None);
    let hash = mine.iter().find(|k| k.key == "it_redis_mem:h").unwrap();
    assert_eq!((hash.kind.as_str(), hash.elements), ("hash", Some(3)));
    let list = mine.iter().find(|k| k.key == "it_redis_mem:l").unwrap();
    assert_eq!((list.kind.as_str(), list.elements), ("list", Some(7)));

    // Prefix totals equal the sum of MEMORY USAGE of the keys under them.
    let big = group(&report.prefixes[1], "it_redis_mem:big:");
    assert_eq!((big.keys, big.bytes), (3, usages[..3].iter().sum::<u64>()));
    let small = group(&report.prefixes[1], "it_redis_mem:small:");
    assert_eq!((small.keys, small.bytes), (2, usages[3] + usages[4]));
    // Depth 3 splits `small:y:z` out of `small:`; depth 1 holds everything of this file.
    let deep = group(&report.prefixes[2], "it_redis_mem:small:y:");
    assert_eq!((deep.keys, deep.bytes), (1, usages[4]));
    assert_eq!(group(&report.prefixes[0], PREFIX).keys, 7);
    assert!(group(&report.types, "string").keys >= 5);
    assert!(group(&report.types, "hash").keys >= 1);
    assert!(group(&report.types, "list").keys >= 1);
    // Totals agree at every depth and with the type table.
    for depth in &report.prefixes {
        assert_eq!(depth.iter().map(|g| g.bytes).sum::<u64>(), report.bytes);
    }
    assert_eq!(
        report.types.iter().map(|g| g.bytes).sum::<u64>(),
        report.bytes
    );
}

#[tokio::test]
async fn sample_size_caps_the_scan() {
    if !enabled() {
        return;
    }
    let _turn = SERIAL.lock().await;
    let (_session, manager) = fresh().await;
    send(&manager, |p| {
        for i in 0..BULK {
            p.cmd("SET").arg(format!("{PREFIX}bulk:{i}")).arg("v");
        }
    })
    .await;
    let capped = scan_sample(&manager, DB, 100, |_| true).await.unwrap();
    let all = full_scan(&manager).await;
    clean(&manager).await;

    assert_eq!(capped.sampled, 100);
    assert!(!capped.complete && !capped.cancelled);
    assert!(capped.db_size >= BULK as u64);
    // The estimate scales the sample up to the whole database.
    assert!(capped.estimated_bytes > capped.bytes);
    assert!(all.complete);
    assert_eq!(all.sampled, all.db_size);
    assert!(group(&all.prefixes[1], "it_redis_mem:bulk:").keys == BULK as u64);

    let too_many = scan_sample(&manager, DB, redis_mem::MAX_SAMPLE + 1, |_| true).await;
    assert!(matches!(too_many, Err(AppError::Invalid(_))));
}

#[tokio::test]
async fn stopping_returns_what_was_measured() {
    if !enabled() {
        return;
    }
    let _turn = SERIAL.lock().await;
    let (_session, manager) = fresh().await;
    send(&manager, |p| {
        for i in 0..BULK {
            p.cmd("SET").arg(format!("{PREFIX}bulk:{i}")).arg("v");
        }
    })
    .await;
    let mut pages = 0;
    let stopped = scan_sample(&manager, DB, redis_mem::MAX_SAMPLE, |_: &Progress| {
        pages += 1;
        pages < 2
    })
    .await
    .unwrap();
    clean(&manager).await;

    assert!(stopped.cancelled && !stopped.complete);
    assert_eq!(pages, 2);
    assert!(stopped.sampled > 0 && stopped.sampled < stopped.db_size);
    assert_eq!(
        stopped.prefixes[0].iter().map(|g| g.keys).sum::<u64>(),
        stopped.sampled
    );
}

#[tokio::test]
async fn background_job_runs_and_stops() {
    if !enabled() {
        return;
    }
    let _turn = SERIAL.lock().await;
    let (_session, manager) = fresh().await;
    send(&manager, |p| {
        for i in 0..BULK {
            p.cmd("SET").arg(format!("{PREFIX}bulk:{i}")).arg("v");
        }
    })
    .await;

    let finished = async |job: &str| {
        for _ in 0..100 {
            let poll = redis_mem::poll(job).unwrap();
            if !poll.running {
                return poll;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the analysis did not end");
    };

    let started = redis_mem::start(&manager, DB, 100).await.unwrap();
    assert!(started.total >= BULK as u64);
    let done = finished(&started.job).await;
    assert!(done.error.is_none());
    let report = done.report.unwrap();
    assert_eq!(report.sampled, 100);
    assert_eq!(done.progress.scanned, 100);

    // Stopped right away: it ends either way, with a report for what it measured.
    let started = redis_mem::start(&manager, DB, redis_mem::MAX_SAMPLE)
        .await
        .unwrap();
    redis_mem::stop(&started.job);
    let done = finished(&started.job).await;
    let report = done.report.unwrap();
    assert!(report.cancelled || report.complete);

    assert!(matches!(
        redis_mem::poll("no-such-job"),
        Err(AppError::NotFound(_))
    ));
    assert!(redis_mem::start(&manager, DB, 0).await.is_err());
    clean(&manager).await;
}
