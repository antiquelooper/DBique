//! TLS through the SSH tunnel for MySQL and PostgreSQL: the server certificate is checked against
//! the server's own name, not the tunnel's 127.0.0.1 that the driver dials. Runs against the
//! `mysql-tls`, `postgres-tls` and `sshd` services in dev/docker-compose.yml. Skipped unless
//! DBIQUE_IT=1.
//!
//! The test certificate names the services (`postgres-tls`) and 127.0.0.1, but not the
//! containers' own names (`dbique-dev-postgres-tls-1`), which the bastion resolves to the same
//! servers: the wrong-name case.

use std::time::Duration;

use dbique_lib::db::Session;
use dbique_lib::db::mysql::exec::{Runs, ScriptOptions, Status, run_with};
use dbique_lib::db::postgres::exec::{cancel, run_script};
use dbique_lib::db::postgres::session::Setup;
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind, Ssh, SshAuth};

const PASSWORD: &str = "dbique";
const CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

/// `host:port` as the bastion sees it, over TLS with the test CA.
fn behind_bastion(kind: Kind, host: &str, port: u16, username: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-ssh-tls".into(),
        folder_id: None,
        kind,
        host: host.into(),
        port,
        username: Some(username.into()),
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

/// Connects through the tunnel and runs a query.
async fn works(conn: &Connection) {
    let (session, tunnel) = Session::connect_tunneled(conn, Some(PASSWORD), Some(PASSWORD))
        .await
        .unwrap_or_else(|e| panic!("{:?} {}: {e}", conn.kind, conn.host));
    let r = session
        .execute(conn, "SELECT 1 AS one", None)
        .await
        .unwrap();
    assert_eq!(r.columns, ["one"]);
    if conn.kind == Kind::Postgres {
        cancels(&session, conn).await;
    }
    if conn.kind == Kind::Mysql {
        keeps(&session, conn).await;
    }
    session.close().await;
    drop(tunnel);
}

/// Stop's cancel request goes through the tunnel over TLS too, checked against the same name.
async fn cancels(session: &Session, conn: &Connection) {
    let db = session.postgres().unwrap();
    let runs = Runs::default();
    let statements = ["SELECT pg_sleep(10)".to_string()];
    let options = ScriptOptions {
        continue_on_error: false,
        page_size: 100,
        page: 0,
    };
    let (ran, stopped) = tokio::join!(
        run_script(db, &runs, conn, "sleep", None, &statements, options),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(db, &runs, "sleep").await.unwrap()
        }
    );
    assert!(stopped);
    assert_eq!(ran.unwrap().outcomes[0].status, Status::Cancelled);
}

/// The connection a MySQL tab keeps goes through the tunnel over TLS like the pool's.
async fn keeps(session: &Session, conn: &Connection) {
    let db = session.mysql_db().unwrap();
    let runs = Runs::default();
    let setup = Setup {
        keep: Some("tab".into()),
        ..Default::default()
    };
    let options = ScriptOptions {
        continue_on_error: false,
        page_size: 100,
        page: 0,
    };
    let run = async |sql: &str| {
        let statements = [sql.to_string()];
        let ran = run_with(db, &runs, conn, "keep", None, &statements, options, &setup)
            .await
            .unwrap();
        ran.script.outcomes[0].result.clone().unwrap()
    };
    run("SET @x = 1").await;
    assert_eq!(run("SELECT @x").await.rows[0][0], 1);
    let cipher = run("SHOW SESSION STATUS LIKE 'Ssl_cipher'").await;
    assert_ne!(cipher.rows[0][1], "", "not encrypted");
}

async fn refusal(conn: &Connection) -> String {
    match Session::connect_tunneled(conn, Some(PASSWORD), Some(PASSWORD)).await {
        Err(AppError::Connection(message)) => message,
        Err(e) => panic!(
            "{:?} {}: not a refused connection: {e:?}",
            conn.kind, conn.host
        ),
        Ok(_) => panic!("{:?} {}: connected", conn.kind, conn.host),
    }
}

async fn check(kind: Kind, service: &str, port: u16, username: &str) {
    let conn = behind_bastion(kind, service, port, username);
    works(&conn).await;

    let no_ca = Connection {
        tls_ca_file: None,
        ..conn.clone()
    };
    let message = refusal(&no_ca).await;
    assert!(message.contains("UnknownIssuer"), "{kind:?}: {message}");

    // Checked against the 127.0.0.1 the driver dials, which the certificate names, this would
    // connect.
    let container = format!("dbique-dev-{service}-1");
    let unnamed = Connection {
        host: container.clone(),
        ..conn.clone()
    };
    let message = refusal(&unnamed).await;
    assert!(
        message.contains(&format!("certificate not valid for name \"{container}\"")),
        "{kind:?}: {message}"
    );

    // Skipping verification needs no CA, and shows the refusal above was the name only.
    for host in [service, &container] {
        works(&Connection {
            host: host.into(),
            tls_ca_file: None,
            tls_skip_verify: true,
            ..conn.clone()
        })
        .await;
    }
}

#[tokio::test]
async fn mysql_checks_the_certificate_against_the_server_name() {
    if enabled() {
        check(Kind::Mysql, "mysql-tls", 3306, "root").await;
    }
}

#[tokio::test]
async fn postgres_checks_the_certificate_against_the_server_name() {
    if enabled() {
        check(Kind::Postgres, "postgres-tls", 5432, "postgres").await;
    }
}
