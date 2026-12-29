//! The Redis CLI's runner against the Redis in dev/docker-compose.yml.
//! Skipped unless DBIQUE_IT=1. Uses db 9 and keys named `it_redis_cli:*`, which each test removes
//! before and after it runs.

use std::collections::HashSet;

use dbique_lib::db::Session;
use dbique_lib::db::redis::cli::{CliOutput, Join, Reply, run};
use dbique_lib::db::redis::docs::{self, CommandDoc};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};

/// The tests share db 9 and clean it by key name, so they take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DB: &str = "9";
const PASSWORD: &str = "dbique";
const KEYS: &[&str] = &[
    "it_redis_cli:h",
    "it_redis_cli:small",
    "it_redis_cli:s",
    "it_redis_cli:l",
    "it_redis_cli:z",
    "it_redis_cli:str",
    "it_redis_cli:bin",
    "it_redis_cli:n",
    "it_redis_cli:big",
];
/// `it_redis_cli:k:0` … and `it_redis_cli:s:0` … (the SCAN tests).
const NUMBERED: usize = 40;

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
        ssh: None,
        auth_database: None,
        file: None,
    }
}

/// Runs a setup command the plain way.
async fn exec(session: &Session, query: &str) {
    session
        .execute(&conn(), query, Some(DB))
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"));
}

async fn clean(session: &Session) {
    let mut keys: Vec<String> = KEYS.iter().map(|k| k.to_string()).collect();
    for i in 0..NUMBERED {
        keys.push(format!("it_redis_cli:k:{i}"));
        keys.push(format!("it_redis_cli:sc:{i}"));
    }
    exec(session, &format!("UNLINK {}", keys.join(" "))).await;
}

/// A session on a clean slate: none of this file's keys exist.
async fn fresh() -> Session {
    let session = Session::connect(&conn(), Some(PASSWORD)).await.unwrap();
    clean(&session).await;
    session
}

async fn cli(session: &Session, line: &str, cursor: Option<&str>) -> CliOutput {
    cli_on(session, line, DB, cursor).await
}

async fn cli_on(session: &Session, line: &str, db: &str, cursor: Option<&str>) -> CliOutput {
    run(session.redis().unwrap(), line, Some(db), cursor)
        .await
        .unwrap_or_else(|e| panic!("{line}: {e}"))
}

async fn cli_err(session: &Session, line: &str) -> AppError {
    run(session.redis().unwrap(), line, Some(DB), None)
        .await
        .expect_err(line)
}

fn text(reply: &Reply) -> &str {
    match reply {
        Reply::Bulk { v, .. } | Reply::Status { v } | Reply::Int { v } | Reply::Double { v } => v,
        other => panic!("not a scalar: {other:?}"),
    }
}

fn items(reply: &Reply) -> &[Reply] {
    match reply {
        Reply::Array { v } | Reply::Set { v } => v,
        other => panic!("not a list: {other:?}"),
    }
}

/// Follows `more` until the command is done: every page, in order.
async fn pages(session: &Session, line: &str) -> Vec<CliOutput> {
    let mut out: Vec<CliOutput> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = cli(session, line, cursor.as_deref()).await;
        cursor = page.more.clone();
        out.push(page);
        if cursor.is_none() {
            return out;
        }
        assert!(out.len() < 100, "{line} never ends");
    }
}

#[tokio::test]
async fn hgetall_pages_through_a_big_hash() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let args: Vec<String> = (0..1000).map(|i| format!("f{i} v{i}")).collect();
    exec(&session, &format!("HSET it_redis_cli:h {}", args.join(" "))).await;

    let pages = pages(&session, "HGETALL it_redis_cli:h").await;
    assert!(
        pages.len() >= 5,
        "a thousand fields in {} pages",
        pages.len()
    );
    let mut fields = Vec::new();
    for page in &pages {
        assert_eq!(page.join, Join::Union);
        let executed = page.executed.as_deref().unwrap();
        assert!(executed.starts_with("HSCAN it_redis_cli:h "), "{executed}");
        assert!(executed.contains("COUNT 100"), "{executed}");
        let Reply::Map { v } = &page.reply else {
            panic!("{:?}", page.reply);
        };
        // About a page: a call may overshoot a little, never by a multiple.
        assert!(v.len() <= 250, "{} fields in one page", v.len());
        for (field, value) in v {
            let number = text(field).strip_prefix('f').unwrap();
            assert_eq!(text(value), format!("v{number}"));
            fields.push(text(field).to_string());
        }
    }
    let distinct: HashSet<&String> = fields.iter().collect();
    assert_eq!(distinct.len(), 1000, "every field is there");
    assert_eq!(fields.len(), 1000, "and none twice");
    // The first page is the first HSCAN from cursor 0.
    assert!(pages[0].executed.as_deref().unwrap().contains(" 0 COUNT"));

    // A small hash comes back whole, with nothing more to load.
    exec(&session, "HSET it_redis_cli:small a 1 b 2").await;
    let small = cli(&session, "hgetall it_redis_cli:small", None).await;
    assert_eq!(small.more, None);
    let Reply::Map { v } = &small.reply else {
        panic!("{:?}", small.reply);
    };
    assert_eq!(v.len(), 2);
    // A missing key is an empty hash, not an error.
    let none = cli(&session, "HGETALL it_redis_cli:nothing", None).await;
    assert_eq!(none.reply, Reply::Map { v: vec![] });
    clean(&session).await;
}

#[tokio::test]
async fn smembers_pages_through_a_big_set() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    // Member names that are not numbers, so the set is a hash table, not an intset.
    let members: Vec<String> = (0..1000).map(|i| format!("m{i}")).collect();
    exec(
        &session,
        &format!("SADD it_redis_cli:s {}", members.join(" ")),
    )
    .await;

    let pages = pages(&session, "SMEMBERS it_redis_cli:s").await;
    assert!(pages.len() >= 5, "{} pages", pages.len());
    let mut seen = Vec::new();
    for page in &pages {
        assert_eq!(page.join, Join::Union);
        assert!(
            page.executed
                .as_deref()
                .unwrap()
                .starts_with("SSCAN it_redis_cli:s ")
        );
        assert!(matches!(page.reply, Reply::Set { .. }));
        assert!(items(&page.reply).len() <= 250);
        seen.extend(items(&page.reply).iter().map(|m| text(m).to_string()));
    }
    let distinct: HashSet<&String> = seen.iter().collect();
    assert_eq!(distinct.len(), 1000);
    assert_eq!(seen.len(), 1000);
    clean(&session).await;
}

#[tokio::test]
async fn lrange_runs_in_windows_of_a_hundred() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let values: Vec<String> = (0..250).map(|i| format!("e{i}")).collect();
    exec(
        &session,
        &format!("RPUSH it_redis_cli:l {}", values.join(" ")),
    )
    .await;

    let pages = pages(&session, "LRANGE it_redis_cli:l 0 -1").await;
    let sizes: Vec<usize> = pages.iter().map(|p| items(&p.reply).len()).collect();
    assert_eq!(sizes, [100, 100, 50]);
    let sent: Vec<&str> = pages
        .iter()
        .map(|p| p.executed.as_deref().unwrap())
        .collect();
    assert_eq!(
        sent,
        [
            "LRANGE it_redis_cli:l 0 99",
            "LRANGE it_redis_cli:l 100 199",
            "LRANGE it_redis_cli:l 200 249"
        ]
    );
    assert!(pages.iter().all(|p| p.join == Join::Append));
    assert_eq!(pages[0].more.as_deref(), Some("100"));
    let all: Vec<&str> = pages
        .iter()
        .flat_map(|p| items(&p.reply))
        .map(text)
        .collect();
    assert_eq!(all, values.iter().map(String::as_str).collect::<Vec<_>>());

    // A range that starts later, and the last stretch counted from the end.
    let from_ten = cli(&session, "LRANGE it_redis_cli:l 10 -1", None).await;
    assert_eq!(
        from_ten.executed.as_deref(),
        Some("LRANGE it_redis_cli:l 10 109")
    );
    assert_eq!(text(&items(&from_ten.reply)[0]), "e10");
    let tail = pages_of(&session, "LRANGE it_redis_cli:l -150 -1").await;
    assert_eq!(tail.len(), 2, "150 elements are two windows");
    assert_eq!(text(&items(&tail[0].reply)[0]), "e100");
    // Resuming from a cursor continues where the page ended.
    let second = cli(&session, "LRANGE it_redis_cli:l 0 -1", Some("100")).await;
    assert_eq!(text(&items(&second.reply)[0]), "e100");

    // Small ranges, and ranges of a missing key, run as typed.
    let small = cli(&session, "LRANGE it_redis_cli:l 0 99", None).await;
    assert_eq!(
        (small.executed, small.more, small.join),
        (None, None, Join::Alone)
    );
    assert_eq!(items(&small.reply).len(), 100);
    let missing = cli(&session, "LRANGE it_redis_cli:nothing 0 -1", None).await;
    assert_eq!(missing.reply, Reply::Array { v: vec![] });
    assert_eq!(missing.more, None);
    clean(&session).await;
}

async fn pages_of(session: &Session, line: &str) -> Vec<CliOutput> {
    pages(session, line).await
}

#[tokio::test]
async fn zrange_withscores_pages_by_rank() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let pairs: Vec<String> = (0..250).map(|i| format!("{i} m{i}")).collect();
    exec(
        &session,
        &format!("ZADD it_redis_cli:z {}", pairs.join(" ")),
    )
    .await;

    let pages = pages(&session, "ZRANGE it_redis_cli:z 0 -1 WITHSCORES").await;
    let sizes: Vec<usize> = pages.iter().map(|p| items(&p.reply).len()).collect();
    assert_eq!(sizes, [100, 100, 50]);
    assert_eq!(
        pages[1].executed.as_deref(),
        Some("ZRANGE it_redis_cli:z 100 199 WITHSCORES")
    );
    // RESP3 pairs each member with its score.
    let first = &items(&pages[0].reply)[0];
    let [member, score] = items(first) else {
        panic!("{first:?}");
    };
    assert_eq!((text(member), text(score)), ("m0", "0"));
    assert!(matches!(score, Reply::Double { .. }));
    let members: Vec<&str> = pages
        .iter()
        .flat_map(|p| items(&p.reply))
        .map(|pair| text(&items(pair)[0]))
        .collect();
    assert_eq!(members.len(), 250);
    assert_eq!(members[249], "m249");

    // Reversed, and without scores.
    let rev = cli(&session, "ZRANGE it_redis_cli:z 0 -1 REV", None).await;
    assert_eq!(text(&items(&rev.reply)[0]), "m249");
    assert_eq!(
        rev.executed.as_deref(),
        Some("ZRANGE it_redis_cli:z 0 99 REV")
    );
    let zrev = cli(&session, "ZREVRANGE it_redis_cli:z 0 -1 WITHSCORES", None).await;
    assert_eq!(
        zrev.executed.as_deref(),
        Some("ZREVRANGE it_redis_cli:z 0 99 WITHSCORES")
    );
    // BYSCORE has no ranks to window by: it runs capped, one past the shown rows to tell truncation.
    let by_score = cli(&session, "ZRANGE it_redis_cli:z 0 9 BYSCORE", None).await;
    assert_eq!(
        (by_score.executed.as_deref(), by_score.more),
        (Some("ZRANGE it_redis_cli:z 0 9 BYSCORE LIMIT 0 1001"), None)
    );
    assert_eq!(items(&by_score.reply).len(), 10);
    clean(&session).await;
}

#[tokio::test]
async fn keys_is_translated_to_scan() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    for i in 0..30 {
        exec(&session, &format!("SET it_redis_cli:k:{i} {i}")).await;
    }
    exec(&session, "SET it_redis_cli:str x").await;

    let pages = pages(&session, "KEYS it_redis_cli:k:*").await;
    let mut keys: Vec<&str> = pages
        .iter()
        .flat_map(|p| items(&p.reply))
        .map(text)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 30, "{keys:?}");
    assert!(keys.iter().all(|k| k.starts_with("it_redis_cli:k:")));
    for page in &pages {
        assert_eq!(page.join, Join::Union);
        let executed = page.executed.as_deref().unwrap();
        assert!(executed.starts_with("SCAN "), "{executed}");
        assert!(
            executed.contains("MATCH it_redis_cli:k:* COUNT 1000"),
            "{executed}"
        );
        assert!(!executed.starts_with("KEYS"));
    }
    // No match is an empty list at the end of the scan.
    let none = pages_of(&session, "KEYS it_redis_cli:nomatch:*").await;
    assert!(items(&none.last().unwrap().reply).is_empty());
    assert!(none.iter().all(|p| items(&p.reply).is_empty()));
    clean(&session).await;
}

#[tokio::test]
async fn typed_scan_keeps_its_cursor_and_load_more_continues_it() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    for i in 0..NUMBERED {
        exec(&session, &format!("SET it_redis_cli:sc:{i} v")).await;
    }
    let line = "SCAN 0 MATCH it_redis_cli:sc:* COUNT 10";
    let pages = pages(&session, line).await;
    assert!(
        pages.len() > 1,
        "COUNT 10 cannot fit forty keys in one round"
    );
    assert_eq!(
        pages[0].executed, None,
        "the first page is the line as typed"
    );
    assert!(pages[1].executed.as_deref().unwrap().starts_with("SCAN "));
    assert!(!pages[1].executed.as_deref().unwrap().starts_with("SCAN 0 "));
    let mut keys = HashSet::new();
    for page in &pages {
        assert_eq!(page.join, Join::Alone);
        // The reply is the server's own: [cursor, [keys]].
        let [cursor, list] = items(&page.reply) else {
            panic!("{:?}", page.reply);
        };
        assert!(matches!(cursor, Reply::Bulk { .. }));
        keys.extend(items(list).iter().map(|k| text(k).to_string()));
        assert_eq!(page.more.is_some(), text(cursor) != "0");
    }
    assert_eq!(keys.len(), NUMBERED);
    clean(&session).await;
}

#[tokio::test]
async fn replies_keep_their_types_and_errors_read_like_redis_cli() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    assert_eq!(
        cli(&session, "SET it_redis_cli:str \"a b\"", None)
            .await
            .reply,
        Reply::Status { v: "OK".into() }
    );
    assert_eq!(
        cli(&session, "GET it_redis_cli:str", None).await.reply,
        Reply::Bulk {
            v: "a b".into(),
            bin: false,
            cut: None
        }
    );
    assert_eq!(
        cli(&session, "GET it_redis_cli:nothing", None).await.reply,
        Reply::Nil
    );
    assert_eq!(
        cli(&session, "INCR it_redis_cli:n", None).await.reply,
        Reply::Int { v: "1".into() }
    );
    // Not UTF-8: escaped the way redis-cli prints it, and flagged.
    exec(&session, "SET it_redis_cli:bin \"\\xff\\xfeab\"").await;
    assert_eq!(
        cli(&session, "GET it_redis_cli:bin", None).await.reply,
        Reply::Bulk {
            v: "\\xff\\xfeab".into(),
            bin: true,
            cut: None
        }
    );
    // Nested replies keep their shape.
    let eval = cli(&session, "EVAL \"return {1, 'a', false, {2}}\" 0", None).await;
    assert_eq!(
        eval.reply,
        Reply::Array {
            v: vec![
                Reply::Int { v: "1".into() },
                Reply::Bulk {
                    v: "a".into(),
                    bin: false,
                    cut: None
                },
                Reply::Nil,
                Reply::Array {
                    v: vec![Reply::Int { v: "2".into() }]
                },
            ]
        }
    );

    let wrong = cli_err(&session, "LPUSH it_redis_cli:str x").await;
    assert!(
        matches!(&wrong, AppError::Query(m) if m.starts_with("WRONGTYPE ")),
        "{wrong}"
    );
    let unknown = cli_err(&session, "NOSUCHCOMMAND 1").await;
    assert!(
        matches!(&unknown, AppError::Query(m) if m.starts_with("ERR unknown command")),
        "{unknown}"
    );
    let syntax = cli_err(&session, "SET only").await;
    assert!(
        matches!(&syntax, AppError::Query(m) if m.starts_with("ERR ")),
        "{syntax}"
    );
    let quote = cli_err(&session, "GET \"open").await;
    assert!(matches!(quote, AppError::Invalid(_)));
    clean(&session).await;
}

#[tokio::test]
async fn commands_run_in_the_database_they_are_given() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    cli_on(&session, "SET it_redis_cli:str here", "9", None).await;
    assert_eq!(
        cli_on(&session, "GET it_redis_cli:str", "9", None)
            .await
            .reply
            .clone(),
        Reply::Bulk {
            v: "here".into(),
            bin: false,
            cut: None
        }
    );
    assert_eq!(
        cli_on(&session, "GET it_redis_cli:str", "10", None)
            .await
            .reply,
        Reply::Nil
    );
    // A SELECT in a line moves nothing on the shared connection.
    cli_on(&session, "SELECT 10", "9", None).await;
    assert_eq!(
        cli_on(&session, "GET it_redis_cli:str", "9", None)
            .await
            .reply,
        Reply::Bulk {
            v: "here".into(),
            bin: false,
            cut: None
        }
    );
    let bad = run(session.redis().unwrap(), "GET k", Some("x"), None).await;
    assert!(matches!(bad, Err(AppError::Invalid(_))));
    clean(&session).await;
}

#[tokio::test]
async fn refused_commands_leave_the_shared_connection_alone() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    for line in [
        "MONITOR",
        "SUBSCRIBE news",
        "MULTI",
        "EXEC",
        "BLPOP q 0",
        "HELLO 2",
        "WATCH k",
    ] {
        assert!(
            matches!(cli_err(&session, line).await, AppError::Invalid(_)),
            "{line}"
        );
        // The old execute path refuses them too (the AI Run card uses it).
        assert!(
            session.execute(&conn(), line, Some(DB)).await.is_err(),
            "execute {line}"
        );
    }
    // Nothing was sent: the connection still answers, in RESP3 and outside any MULTI.
    assert_eq!(
        cli(&session, "PING", None).await.reply,
        Reply::Status { v: "PONG".into() }
    );
    cli(&session, "SET it_redis_cli:str ok", None).await;
    assert_eq!(
        text(&cli(&session, "GET it_redis_cli:str", None).await.reply),
        "ok"
    );
    clean(&session).await;
}

#[tokio::test]
async fn the_server_documents_its_commands_for_completion() {
    if !enabled() {
        return;
    }
    let session = Session::connect(&conn(), Some(PASSWORD)).await.unwrap();
    let docs = docs::read(session.redis().unwrap()).await.unwrap();
    let find = |docs: &'_ [CommandDoc], name: &str| docs.iter().position(|d| d.name == name);
    let get = |name: &str| &docs[find(&docs, name).unwrap_or_else(|| panic!("{name}"))];

    let set = get("SET");
    assert!(set.key);
    for option in ["NX", "XX", "EX", "KEEPTTL"] {
        assert!(set.options.iter().any(|o| o == option), "SET {option}");
    }
    let config = get("CONFIG");
    let config_get = &config.subcommands[find(&config.subcommands, "GET").unwrap()];
    assert!(!config.key && !config_get.key);
    for (command, sub) in [
        ("OBJECT", "ENCODING"),
        ("MEMORY", "USAGE"),
        ("XINFO", "STREAM"),
    ] {
        let subs = &get(command).subcommands;
        assert!(subs[find(subs, sub).unwrap()].key, "{command} {sub}");
    }
    assert!(get("MSET").key && get("CLEAR").options.is_empty());
    assert!(!get("XREAD").options.iter().any(|o| o == "BLOCK"));
    for refused in ["SUBSCRIBE", "MONITOR", "MULTI", "BLPOP"] {
        assert_eq!(find(&docs, refused), None, "{refused}");
    }
}

#[tokio::test]
async fn huge_replies_are_cut_at_the_row_limit() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    let members: Vec<String> = (0..1200).map(|i| format!("m{i}")).collect();
    exec(
        &session,
        &format!("SADD it_redis_cli:big {}", members.join(" ")),
    )
    .await;
    // SUNION has no paged form: it runs as typed and is cut.
    let union = cli(&session, "SUNION it_redis_cli:big", None).await;
    assert_eq!(items(&union.reply).len(), 1000);
    assert!(union.truncated);
    let small = cli(&session, "SCARD it_redis_cli:big", None).await;
    assert!(!small.truncated);
    clean(&session).await;
}

/// Commands that have no pages are sent with a bound, and the server accepts what is sent.
#[tokio::test]
async fn unpaged_reads_are_bounded_before_they_run() {
    if !enabled() {
        return;
    }
    let _serial = SERIAL.lock().await;
    let session = fresh().await;
    for i in 1..=1100 {
        exec(&session, &format!("XADD it_redis_cli:n 1-{i} f v")).await;
    }
    let read = cli(&session, "XREAD STREAMS it_redis_cli:n 0", None).await;
    assert_eq!(
        read.executed.as_deref(),
        Some("XREAD COUNT 1001 STREAMS it_redis_cli:n 0")
    );
    // The entries sit one level down; they are cut there too.
    let entries = match &read.reply {
        Reply::Map { v } => &v[0].1,
        Reply::Array { v } => &items(&v[0])[1],
        other => panic!("{other:?}"),
    };
    assert_eq!(items(entries).len(), 1000);
    assert!(read.truncated);

    let numbers: Vec<String> = (1..=1200).map(|i| i.to_string()).collect();
    exec(
        &session,
        &format!("RPUSH it_redis_cli:l {}", numbers.join(" ")),
    )
    .await;
    let sorted = cli(&session, "SORT it_redis_cli:l", None).await;
    assert_eq!(
        sorted.executed.as_deref(),
        Some("SORT it_redis_cli:l LIMIT 0 1001")
    );
    assert_eq!(items(&sorted.reply).len(), 1000);
    assert!(sorted.truncated);

    // A negative count repeats members, so a one-member set still fills the reply.
    exec(&session, "SADD it_redis_cli:s only").await;
    let random = cli(&session, "SRANDMEMBER it_redis_cli:s -100000", None).await;
    assert_eq!(
        random.executed.as_deref(),
        Some("SRANDMEMBER it_redis_cli:s -1001")
    );
    assert!(random.truncated);

    // A plain set is a valid input of ZUNION: the size probe falls back to SCARD.
    exec(&session, "ZADD it_redis_cli:z 1 x").await;
    exec(&session, "SADD it_redis_cli:small a b").await;
    let union = cli(&session, "ZUNION 2 it_redis_cli:z it_redis_cli:small", None).await;
    assert_eq!(items(&union.reply).len(), 3);

    exec(
        &session,
        "GEOADD it_redis_cli:big 13.361389 38.115556 Palermo 15.087269 37.502669 Catania",
    )
    .await;
    let near = cli(
        &session,
        "GEOSEARCH it_redis_cli:big FROMLONLAT 15 37 BYRADIUS 200 km ASC",
        None,
    )
    .await;
    assert_eq!(
        near.executed.as_deref(),
        Some("GEOSEARCH it_redis_cli:big FROMLONLAT 15 37 BYRADIUS 200 km ASC COUNT 1001")
    );
    assert_eq!(items(&near.reply).len(), 2);

    let scan = cli(&session, "SCAN 0 COUNT 100000000", None).await;
    assert_eq!(scan.executed.as_deref(), Some("SCAN 0 COUNT 100000"));
    clean(&session).await;
}
