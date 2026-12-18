//! Redis TLS through the SSH tunnel: the certificate is checked against the server's own name,
//! not the tunnel's 127.0.0.1. Runs against `redis-tls` behind the `sshd` bastion in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.

use std::time::Duration;

use dbique_lib::db::Session;
use dbique_lib::db::redis::tools::streams;
use dbique_lib::error::AppError;
use dbique_lib::ssh::Tunnel;
use dbique_lib::store::{Connection, Kind, Ssh, SshAuth};
use redis::aio::ConnectionManager;

const PASSWORD: &str = "dbique";
const CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");
/// The same server by its container name, which the certificate does not list.
const UNLISTED: &str = "dbique-dev-redis-tls-1";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

/// `host:6379` as the bastion sees it, verified with the test CA.
fn target(host: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: "it-ssh-tls-redis".into(),
        name: "it-ssh-tls-redis".into(),
        folder_id: None,
        kind: Kind::Redis,
        host: host.into(),
        port: 6379,
        username: None,
        database: None,
        tls: true,
        tls_ca_file: Some(CA.into()),
        tls_skip_verify: false,
        srv: false,
        production: false,
        read_only: false,
        auth_database: None,
        file: None,
        ssh: Some(Ssh {
            host: "127.0.0.1".into(),
            port: 32222,
            username: "dbique".into(),
            auth: SshAuth::Password,
            key_path: None,
            verify_host_key: false,
            host_key: None,
            routed_host: None,
        }),
    }
}

async fn open(conn: &Connection) -> Result<(Session, Tunnel), AppError> {
    let (session, tunnel) = Session::connect_tunneled(conn, Some(PASSWORD), Some(PASSWORD)).await?;
    Ok((session, tunnel.expect("a tunnel for a connection with ssh")))
}

async fn ask<T: redis::FromRedisValue>(m: &ConnectionManager, args: &[&str]) -> T {
    try_ask(m, args)
        .await
        .unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

async fn try_ask<T: redis::FromRedisValue>(
    m: &ConnectionManager,
    args: &[&str],
) -> redis::RedisResult<T> {
    let mut cmd = redis::cmd(args[0]);
    for arg in &args[1..] {
        cmd.arg(*arg);
    }
    cmd.query_async(&mut m.clone()).await
}

fn refused(result: Result<(Session, Tunnel), AppError>) -> String {
    match result {
        Err(AppError::Connection(message)) => message,
        Err(other) => panic!("expected a connection error, got {other:?}"),
        Ok(_) => panic!("expected the certificate to be refused"),
    }
}

#[tokio::test]
async fn the_ca_file_verifies_the_servers_own_name_through_the_tunnel() {
    if !enabled() {
        return;
    }
    let (session, _tunnel) = open(&target("redis-tls")).await.unwrap();
    let m = session.redis().unwrap();
    assert_eq!(ask::<String>(m, &["PING"]).await, "PONG");
    let key = "it:ssh_tls_redis:ca";
    ask::<()>(m, &["SET", key, "through the tunnel"]).await;
    assert_eq!(ask::<String>(m, &["GET", key]).await, "through the tunnel");
    ask::<()>(m, &["DEL", key]).await;
}

#[tokio::test]
async fn a_name_the_certificate_lacks_is_refused_through_the_tunnel() {
    if !enabled() {
        return;
    }
    // The tunnel's 127.0.0.1 is in the certificate; the name the server was reached by is not.
    let message = refused(open(&target(UNLISTED)).await);
    assert!(message.contains("certificate"), "{message}");

    // The same name reaches the TLS server when no certificate is checked.
    let skip = Connection {
        tls_skip_verify: true,
        ..target(UNLISTED)
    };
    let (session, _tunnel) = open(&skip).await.unwrap();
    assert_eq!(
        ask::<String>(session.redis().unwrap(), &["PING"]).await,
        "PONG"
    );
}

#[tokio::test]
async fn the_default_roots_refuse_the_test_ca_through_the_tunnel() {
    if !enabled() {
        return;
    }
    let no_ca = Connection {
        tls_ca_file: None,
        ..target("redis-tls")
    };
    let message = refused(open(&no_ca).await);
    assert!(message.contains("certificate"), "{message}");
}

#[tokio::test]
async fn skipping_verification_connects_through_the_tunnel() {
    if !enabled() {
        return;
    }
    let skip = Connection {
        tls_ca_file: None,
        tls_skip_verify: true,
        ..target("redis-tls")
    };
    let (session, _tunnel) = open(&skip).await.unwrap();
    assert_eq!(
        ask::<String>(session.redis().unwrap(), &["PING"]).await,
        "PONG"
    );
}

#[tokio::test]
async fn a_subscription_receives_through_the_tunnel() {
    if !enabled() {
        return;
    }
    let conn = target("redis-tls");
    let (session, tunnel) = open(&conn).await.unwrap();
    let m = session.redis().unwrap();
    let channel = "it:ssh_tls_redis:chan";
    let start = streams::start_subscribe(
        &tunnel.routed(&conn),
        Some(PASSWORD),
        &[channel.to_string()],
        &[],
    )
    .await
    .unwrap();
    assert_eq!(ask::<i64>(m, &["PUBLISH", channel, "hello"]).await, 1);
    let mut lines = Vec::new();
    for _ in 0..50 {
        lines.extend(streams::poll_stream(&start.stream, 0).unwrap().lines);
        if !lines.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    streams::stop_stream(&start.stream).await;
    assert_eq!(lines.len(), 1, "the published message arrives");
    assert_eq!(lines[0].channel.as_deref(), Some(channel));
    assert_eq!(lines[0].text, "hello");
}

#[tokio::test]
async fn the_session_reconnects_through_the_tunnel_after_the_server_drops_it() {
    if !enabled() {
        return;
    }
    let conn = target("redis-tls");
    let (session, _tunnel) = open(&conn).await.unwrap();
    let m = session.redis().unwrap();
    let before: i64 = ask(m, &["CLIENT", "ID"]).await;

    // Only this session's connection: the other tests here share the server.
    let (other, _other_tunnel) = open(&conn).await.unwrap();
    let killed: i64 = ask(
        other.redis().unwrap(),
        &["CLIENT", "KILL", "ID", &before.to_string()],
    )
    .await;
    assert_eq!(killed, 1);

    // A command may still meet the dropped connection; the manager then dials the relay again.
    let mut after = None;
    for _ in 0..20 {
        if let Ok(id) = try_ask::<i64>(m, &["CLIENT", "ID"]).await {
            after = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let after = after.expect("the session reconnects");
    assert_ne!(after, before, "a new connection");
    let key = "it:ssh_tls_redis:reconnect";
    ask::<()>(m, &["SET", key, "again"]).await;
    assert_eq!(ask::<String>(m, &["GET", key]).await, "again");
    ask::<()>(m, &["DEL", key]).await;
}
