//! PostgreSQL server tools: server info, activity with cancel and terminate, and LISTEN/NOTIFY,
//! against the `postgres` service in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Reads
//! only, besides `pg_notify` on database `dbique`.

use std::time::{Duration, Instant};

use dbique_lib::db::postgres::tools::server::{
    self, Activity, Notification, activity, database_sizes, kill, listen_poll, listen_start,
    listen_stop, notify, server_info, stop_conn_listeners,
};
use dbique_lib::db::postgres::{self, Db};
use dbique_lib::db::redis::tools::streams::StopReason;
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use tokio_postgres::{Client, NoTls};

const PASSWORD: &str = "dbique";
/// The id of the connection a listener belongs to.
const CONN: &str = "it-pg-server";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-server".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port: 35432,
        username: Some("postgres".into()),
        database: Some("dbique".into()),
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

async fn db() -> Db {
    postgres::connect(&conn(), Some(PASSWORD)).await.unwrap()
}

/// A connection that is not the app's: no `DBique` application name.
async fn other() -> Client {
    let (client, connection) = tokio_postgres::connect(
        &format!("host=127.0.0.1 port=35432 user=postgres password={PASSWORD} dbname=dbique"),
        NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(connection);
    client
}

async fn pid(c: &Client) -> i32 {
    c.query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .try_get(0)
        .unwrap()
}

async fn backend(db: &Db, pid: i32) -> Option<server::Backend> {
    let Activity { rows, .. } = activity(db).await.unwrap();
    rows.into_iter().find(|b| b.pid == pid)
}

/// Waits until `pid` shows as running `pg_sleep` in the activity list.
async fn sleeping(db: &Db, pid: i32) -> server::Backend {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(b) = backend(db, pid).await
            && b.state.as_deref() == Some("active")
            && b.query.as_deref().is_some_and(|q| q.contains("pg_sleep"))
        {
            return b;
        }
        assert!(Instant::now() < until, "{pid} never showed as sleeping");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn server_info_reads_version_settings_and_database_sizes() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let info = server_info(&db).await.unwrap();
    assert!(info.version.starts_with("PostgreSQL"), "{}", info.version);
    assert!(
        info.version.contains(&info.server_version),
        "{} in {}",
        info.server_version,
        info.version
    );
    assert!(info.uptime_seconds >= 0);
    assert!(info.connections >= 1);
    assert!(!info.truncated);

    let setting = |name: &str| info.settings.iter().find(|s| s.name == name).unwrap();
    assert!(setting("max_connections").value.parse::<u32>().unwrap() > 0);
    assert_eq!(setting("max_connections").unit, None);
    // Memory settings count in a unit the panel turns into bytes.
    assert!(setting("shared_buffers").unit.is_some());
    assert!(setting("work_mem").unit.is_some());

    // The sizes are a call of their own: reading the disk is not part of the panel's poll.
    let sizes = database_sizes(&db).await.unwrap();
    assert!(!sizes.truncated);
    assert_eq!(sizes.items.len() as i64, info.database_count);
    let size = |name: &str| sizes.items.iter().find(|d| d.name == name).unwrap().size;
    assert!(size("dbique").unwrap() > 0);
    assert!(size("shop").unwrap() > 0);
    assert!(
        sizes
            .items
            .iter()
            .all(|d| d.name != "template0" && d.name != "template1"),
        "templates are left out"
    );
}

#[tokio::test]
async fn activity_lists_backends_and_marks_the_apps_own() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let other = other().await;
    let other_pid = pid(&other).await;

    let Activity { rows, truncated } = activity(&db).await.unwrap();
    assert!(!truncated && rows.len() <= 1000);
    // The connection that lists is the app's own.
    assert!(rows.iter().any(|b| b.own));
    let theirs = rows.iter().find(|b| b.pid == other_pid).unwrap();
    assert!(!theirs.own);
    assert_eq!(theirs.user.as_deref(), Some("postgres"));
    assert_eq!(theirs.database.as_deref(), Some("dbique"));
    assert_eq!(theirs.kind, "client backend");
    assert!(theirs.client.as_deref().is_some_and(|c| c.contains(':')));
    assert!(
        theirs
            .query
            .as_deref()
            .is_some_and(|q| q.contains("pg_backend_pid"))
    );
    assert!(theirs.query_start.is_some());
    // Client backends come before the server's own processes.
    let first_other = rows.iter().position(|b| b.kind != "client backend");
    let last_client = rows.iter().rposition(|b| b.kind == "client backend");
    if let (Some(a), Some(b)) = (first_other, last_client) {
        assert!(b < a);
    }
}

#[tokio::test]
async fn cancel_stops_a_sleep_and_terminate_closes_the_connection() {
    if !enabled() {
        return;
    }
    let db = db().await;

    // Cancel: the statement fails, the connection stays usable.
    let victim = other().await;
    let victim_pid = pid(&victim).await;
    let (slept, killed) = tokio::join!(victim.simple_query("SELECT pg_sleep(30)"), async {
        let seen = sleeping(&db, victim_pid).await;
        assert!(!seen.own);
        kill(&db, victim_pid, false).await
    });
    killed.unwrap();
    let error = slept.unwrap_err();
    assert_eq!(error.code().map(|c| c.code()), Some("57014"), "{error}");
    assert!(!victim.is_closed());
    assert_eq!(pid(&victim).await, victim_pid);

    // Terminate: the connection goes away and so does its row.
    let (slept, killed) = tokio::join!(victim.simple_query("SELECT pg_sleep(30)"), async {
        sleeping(&db, victim_pid).await;
        kill(&db, victim_pid, true).await
    });
    killed.unwrap();
    assert!(slept.is_err());
    let until = Instant::now() + Duration::from_secs(5);
    while !victim.is_closed() || backend(&db, victim_pid).await.is_some() {
        assert!(
            Instant::now() < until,
            "the connection is still open or listed"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The server's own processes are not client connections: refused, and still running.
    let workers: Vec<_> = activity(&db)
        .await
        .unwrap()
        .rows
        .into_iter()
        .filter(|b| b.kind != "client backend")
        .collect();
    assert!(!workers.is_empty(), "the server runs background processes");
    for worker in &workers {
        for terminate in [false, true] {
            let refused = kill(&db, worker.pid, terminate).await.unwrap_err();
            assert!(matches!(refused, AppError::Invalid(_)), "{refused}");
        }
    }
    let still: Vec<_> = activity(&db).await.unwrap().rows;
    assert!(workers.iter().all(|w| still.iter().any(|b| b.pid == w.pid)));

    // A backend that is gone is a plain answer, not a server error.
    let gone = kill(&db, victim_pid, false).await.unwrap_err();
    assert!(matches!(gone, AppError::NotFound(_)), "{gone}");
}

/// Reads until a notification arrives; panics after 5 s.
async fn next(stream: &str, since: u64) -> (Vec<Notification>, u64) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let poll = listen_poll(stream, since).unwrap();
        if !poll.lines.is_empty() {
            return (poll.lines, poll.next);
        }
        assert!(poll.stopped.is_none(), "{:?}", poll.stopped);
        assert!(Instant::now() < until, "no notification arrived");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn listen_receives_notifications_sent_from_another_connection() {
    if !enabled() {
        return;
    }
    let db = db().await;
    // A name that needs quoting: used exactly as typed.
    let odd = "It Pg \"Server\"";
    let start = listen_start(
        &db,
        CONN,
        Some("dbique"),
        &["it_pg_server_a".into(), odd.into()],
    )
    .await
    .unwrap();
    assert_eq!((start.max_lines, start.max_seconds), (1000, 600));
    assert!(listen_poll(&start.stream, 0).unwrap().lines.is_empty());

    // From a connection that is not the listener's.
    let sender = other().await;
    let sender_pid = pid(&sender).await;
    let payload = "héllo ✓ \n second line";
    sender
        .execute("SELECT pg_notify($1, $2)", &[&"it_pg_server_a", &payload])
        .await
        .unwrap();
    let (lines, next_seq) = next(&start.stream, 0).await;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].channel, "it_pg_server_a");
    assert_eq!(lines[0].payload, payload);
    assert_eq!(lines[0].pid, sender_pid);
    assert!(lines[0].at_ms > 1_600_000_000_000);

    // The tool's own NOTIFY, on the odd channel; a channel nobody listens on stays silent.
    notify(&db, Some("dbique"), "it_pg_server_other", "nobody")
        .await
        .unwrap();
    notify(&db, Some("dbique"), odd, "").await.unwrap();
    let (lines, next_seq) = next(&start.stream, next_seq).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        (lines[0].channel.as_str(), lines[0].payload.as_str()),
        (odd, "")
    );
    assert!(lines[0].seq >= 1);
    assert!(
        listen_poll(&start.stream, next_seq)
            .unwrap()
            .lines
            .is_empty()
    );

    // Stopping closes its connection: the LISTEN backend leaves the activity list.
    let listening = |rows: &[server::Backend]| {
        rows.iter().any(|b| {
            b.query
                .as_deref()
                .is_some_and(|q| q.starts_with("LISTEN \"it_pg_server_a\""))
        })
    };
    let rows = activity(&db).await.unwrap().rows;
    assert!(listening(&rows));
    // It is the app's own connection (named `DBique`): the panel will not offer to end it.
    assert!(
        rows.iter()
            .filter(|b| b
                .query
                .as_deref()
                .is_some_and(|q| q.starts_with("LISTEN \"it_pg_server_a\"")))
            .all(|b| b.own)
    );
    listen_stop(&start.stream).await;
    assert!(matches!(
        listen_poll(&start.stream, 0),
        Err(AppError::NotFound(_))
    ));
    let until = Instant::now() + Duration::from_secs(5);
    while listening(&activity(&db).await.unwrap().rows) {
        assert!(
            Instant::now() < until,
            "the listening connection stayed open"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Stopping twice is fine.
    listen_stop(&start.stream).await;
}

#[tokio::test]
async fn listener_reports_why_it_ended() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let start = listen_start(&db, CONN, Some("dbique"), &["it_pg_server_end".into()])
        .await
        .unwrap();
    // The server ends it: terminate the listening backend, which the app itself would refuse.
    let victim = {
        let rows = activity(&db).await.unwrap().rows;
        rows.into_iter()
            .find(|b| {
                b.query
                    .as_deref()
                    .is_some_and(|q| q.starts_with("LISTEN \"it_pg_server_end\""))
            })
            .unwrap()
    };
    assert!(victim.own);
    assert!(matches!(
        kill(&db, victim.pid, true).await,
        Err(AppError::Invalid(_))
    ));
    other()
        .await
        .execute("SELECT pg_terminate_backend($1)", &[&victim.pid])
        .await
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let poll = listen_poll(&start.stream, 0).unwrap();
        if let Some(reason) = poll.stopped {
            assert_eq!(reason, StopReason::ServerClosed);
            break;
        }
        assert!(Instant::now() < until, "never noticed the close");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    listen_stop(&start.stream).await;
}

/// Over ten minutes: `DBIQUE_IT=1 cargo test --test postgres_server -- --ignored`.
#[tokio::test]
#[ignore = "waits out the ten-minute listen limit"]
async fn a_listener_ends_after_ten_minutes_and_closes_its_connection() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let started = Instant::now();
    let start = listen_start(&db, CONN, Some("dbique"), &["it_pg_server_limit".into()])
        .await
        .unwrap();
    let listening = async || {
        activity(&db).await.unwrap().rows.iter().any(|b| {
            b.query
                .as_deref()
                .is_some_and(|q| q.starts_with("LISTEN \"it_pg_server_limit\""))
        })
    };
    assert!(listening().await);
    // Read every second like the panel, so it does not end as idle.
    let reason = loop {
        if let Some(reason) = listen_poll(&start.stream, 0).unwrap().stopped {
            break reason;
        }
        assert!(
            started.elapsed() < Duration::from_secs(602),
            "still listening"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    assert_eq!(reason, StopReason::TimeLimit { seconds: 600 });
    assert!(started.elapsed() >= Duration::from_secs(600));
    let until = Instant::now() + Duration::from_secs(5);
    while listening().await {
        assert!(Instant::now() < until, "the connection stayed open");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    listen_stop(&start.stream).await;
}

#[tokio::test]
async fn listen_refuses_empty_names() {
    if !enabled() {
        return;
    }
    let db = db().await;
    assert!(matches!(
        listen_start(&db, CONN, Some("dbique"), &[]).await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        listen_start(&db, CONN, Some("dbique"), &[String::new()]).await,
        Err(AppError::Invalid(_))
    ));
}

/// Polls until the listener says why it ended.
async fn ended(stream: &str) -> StopReason {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(reason) = listen_poll(stream, 0).unwrap().stopped {
            return reason;
        }
        assert!(Instant::now() < until, "the listener never stopped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn ending_a_connection_stops_its_listeners_and_only_its_own() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let mine = listen_start(
        &db,
        "it-pg-server-a",
        Some("dbique"),
        &["it_pg_server_x".into()],
    )
    .await
    .unwrap();
    let theirs = listen_start(
        &db,
        "it-pg-server-b",
        Some("dbique"),
        &["it_pg_server_y".into()],
    )
    .await
    .unwrap();
    let listening = |rows: &[server::Backend], channel: &str| {
        rows.iter().any(|b| {
            b.query
                .as_deref()
                .is_some_and(|q| q.starts_with(&format!("LISTEN \"{channel}\"")))
        })
    };
    assert!(listening(
        &activity(&db).await.unwrap().rows,
        "it_pg_server_x"
    ));

    // Disconnect, edit or delete of connection a: its panel's next poll says "stopped", and the
    // server connection is closed, not left listening.
    stop_conn_listeners("it-pg-server-a");
    assert_eq!(ended(&mine.stream).await, StopReason::Stopped);
    let until = Instant::now() + Duration::from_secs(5);
    while listening(&activity(&db).await.unwrap().rows, "it_pg_server_x") {
        assert!(Instant::now() < until, "the connection stayed open");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Another connection's listener goes on and still receives.
    assert!(listen_poll(&theirs.stream, 0).unwrap().stopped.is_none());
    notify(&db, Some("dbique"), "it_pg_server_y", "still here")
        .await
        .unwrap();
    let (lines, _) = next(&theirs.stream, 0).await;
    assert_eq!(lines[0].payload, "still here");

    listen_stop(&mine.stream).await;
    listen_stop(&theirs.stream).await;
}

#[tokio::test]
async fn only_this_sessions_connections_are_its_own() {
    if !enabled() {
        return;
    }
    // Two DBique sessions of the same machine: same application name, same client address.
    let (a, b) = (db().await, db().await);
    let theirs = b.get(None).await.unwrap();
    let their_pid = pid(&theirs).await;
    let ours = a.get(None).await.unwrap();
    let our_pid = pid(&ours).await;
    let kept = listen_start(&a, CONN, Some("dbique"), &["it_pg_server_own".into()])
        .await
        .unwrap();

    let rows = activity(&a).await.unwrap().rows;
    let find = |pid: i32| rows.iter().find(|r| r.pid == pid).unwrap();
    assert_eq!(find(their_pid).app, "DBique");
    assert!(!find(their_pid).own, "another DBique is not ours");
    assert!(find(our_pid).own);
    assert!(
        rows.iter()
            .any(|r| r.own && r.query.as_deref().is_some_and(|q| q.starts_with("LISTEN")))
    );
    // And the other way round.
    let rows_b = activity(&b).await.unwrap().rows;
    assert!(rows_b.iter().find(|r| r.pid == their_pid).unwrap().own);
    assert!(!rows_b.iter().find(|r| r.pid == our_pid).unwrap().own);

    // Ours are refused, another session's cancel works.
    assert!(matches!(
        kill(&a, our_pid, false).await,
        Err(AppError::Invalid(_))
    ));
    kill(&a, their_pid, false).await.unwrap();

    // A connection that is closed is no longer ours.
    listen_stop(&kept.stream).await;
    theirs.release();
    ours.release();
    b.close();
    a.close();
    let until = Instant::now() + Duration::from_secs(5);
    while a.is_own_backend(our_pid) {
        assert!(Instant::now() < until, "the pid stayed marked");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_notification_sent_right_after_listen_start_returns_arrives() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let sender = other().await;
    // `listen_start` answers only once LISTEN ran, so nothing sent after it can be missed:
    // repeat it, each time notifying the moment it returns.
    for round in 0..15 {
        let channel = format!("it_pg_server_now_{round}");
        let start = listen_start(&db, CONN, Some("dbique"), std::slice::from_ref(&channel))
            .await
            .unwrap();
        sender
            .execute("SELECT pg_notify($1, $2)", &[&channel, &"now"])
            .await
            .unwrap();
        let (lines, _) = next(&start.stream, 0).await;
        assert_eq!(lines.len(), 1, "round {round}: {lines:?}");
        assert_eq!(lines[0].channel, channel);
        listen_stop(&start.stream).await;
    }
}

#[tokio::test]
async fn a_burst_arrives_whole_and_in_order_while_the_reader_is_slow() {
    if !enabled() {
        return;
    }
    let db = db().await;
    let sender = other().await;
    let start = listen_start(&db, CONN, Some("dbique"), &["it_pg_server_burst".into()])
        .await
        .unwrap();
    for i in 0..300 {
        sender
            .execute(
                "SELECT pg_notify('it_pg_server_burst', $1)",
                &[&i.to_string()],
            )
            .await
            .unwrap();
    }
    // Reads are never held up by the listener: each answers at once, and what is read adds up.
    let until = Instant::now() + Duration::from_secs(10);
    let (mut got, mut since) = (Vec::new(), 0);
    while got.len() < 300 {
        let began = Instant::now();
        let poll = listen_poll(&start.stream, since).unwrap();
        assert!(
            began.elapsed() < Duration::from_millis(250),
            "a poll waited"
        );
        assert_eq!(poll.dropped, 0);
        got.extend(poll.lines.into_iter().map(|l| l.payload));
        since = poll.next;
        assert!(Instant::now() < until, "only {} of 300 arrived", got.len());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let expected: Vec<String> = (0..300).map(|i| i.to_string()).collect();
    assert_eq!(got, expected);
    listen_stop(&start.stream).await;
}
