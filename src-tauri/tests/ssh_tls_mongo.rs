//! MongoDB with TLS through the SSH tunnel: the certificate is checked against the server's
//! real name, not the tunnel's local end. Runs against the `sshd` bastion and the `mongo-tls`
//! service in dev/docker-compose.yml (see tests/conn.rs). Skipped unless DBIQUE_IT=1.

use dbique_lib::db::{Session, mongo};
use dbique_lib::error::AppError;
use dbique_lib::ssh::Tunnel;
use dbique_lib::store::{Connection, Kind, Ssh, SshAuth};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PASSWORD: &str = "dbique";
const CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn bastion() -> Ssh {
    Ssh {
        host: "127.0.0.1".into(),
        port: 32222,
        username: "dbique".into(),
        auth: SshAuth::Password,
        key_path: None,
        verify_host_key: false,
        host_key: None,
        routed_host: None,
    }
}

/// `mongo-tls` as the bastion sees it, with the test CA trusted.
fn mongo_tls() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-ssh-tls-mongo".into(),
        folder_id: None,
        kind: Kind::Mongodb,
        host: "mongo-tls".into(),
        port: 27017,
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
        ssh: Some(bastion()),
    }
}

async fn connect(conn: &Connection) -> Result<(Session, Option<Tunnel>), AppError> {
    Session::connect_tunneled(conn, None, Some(PASSWORD)).await
}

fn refusal(result: Result<(Session, Option<Tunnel>), AppError>) -> String {
    match result {
        Err(AppError::Connection(message)) => message,
        Err(other) => panic!("expected a connection error, got {other:?}"),
        Ok(_) => panic!("expected the certificate to be refused"),
    }
}

#[tokio::test]
async fn the_ca_file_verifies_the_real_server_name() {
    if !enabled() {
        return;
    }
    let conn = mongo_tls();
    let (session, tunnel) = connect(&conn).await.unwrap();
    assert!(tunnel.is_some());
    let ping = session
        .execute(&conn, r#"{"ping": 1}"#, Some("admin"))
        .await
        .unwrap();
    assert!(ping.documents.is_some_and(|d| !d.is_empty()));
    let names = mongo::list_databases(session.mongo().unwrap())
        .await
        .unwrap();
    assert!(names.iter().any(|n| n == "admin"), "{names:?}");
}

#[tokio::test]
async fn without_the_ca_the_certificate_is_refused() {
    if !enabled() {
        return;
    }
    let conn = Connection {
        tls_ca_file: None,
        ..mongo_tls()
    };
    let message = refusal(connect(&conn).await);
    assert!(message.contains("UnknownIssuer"), "{message}");
}

/// The bastion reaches the same server by its container name, which the certificate does not
/// list: the check is against the name the user gave, not the tunnel's `127.0.0.1`.
#[tokio::test]
async fn a_name_the_certificate_does_not_list_is_refused() {
    if !enabled() {
        return;
    }
    let conn = Connection {
        host: "dbique-dev-mongo-tls-1".into(),
        ..mongo_tls()
    };
    let message = refusal(connect(&conn).await);
    assert!(
        message.contains("certificate not valid for name"),
        "{message}"
    );
}

#[tokio::test]
async fn skipping_verification_connects_without_the_ca() {
    if !enabled() {
        return;
    }
    let conn = Connection {
        tls_ca_file: None,
        tls_skip_verify: true,
        ..mongo_tls()
    };
    let (session, _tunnel) = connect(&conn).await.unwrap();
    let ping = session
        .execute(&conn, r#"{"ping": 1}"#, Some("admin"))
        .await
        .unwrap();
    assert!(ping.documents.is_some_and(|d| !d.is_empty()));
}

/// The SOCKS5 reply code to a no-auth CONNECT to `host:port`.
async fn socks_connect(proxy: u16, host: &str, port: u16) -> u8 {
    let mut stream = TcpStream::connect(("127.0.0.1", proxy)).await.unwrap();
    stream.write_all(&[5, 1, 0]).await.unwrap();
    let mut method = [0; 2];
    stream.read_exact(&mut method).await.unwrap();
    assert_eq!(method, [5, 0]);
    let mut request = vec![5, 1, 0, 3, u8::try_from(host.len()).unwrap()];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await.unwrap();
    let mut reply = [0; 10];
    stream.read_exact(&mut reply).await.unwrap();
    reply[1]
}

#[tokio::test]
async fn the_socks_proxy_reaches_only_its_own_target() {
    if !enabled() {
        return;
    }
    let tunnel = Tunnel::open_socks(&bastion(), Some(PASSWORD), "mongo-tls", 27017)
        .await
        .unwrap();
    let proxy = tunnel.port();
    assert_eq!(socks_connect(proxy, "mongo-tls", 27017).await, 0);
    // 2: connection not allowed by ruleset.
    assert_eq!(socks_connect(proxy, "mongo", 27017).await, 2);
    assert_eq!(socks_connect(proxy, "mongo-tls", 22).await, 2);
    assert_eq!(socks_connect(proxy, "127.0.0.1", 27017).await, 2);
}
