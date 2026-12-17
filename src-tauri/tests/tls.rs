//! TLS options: a private CA and skipping verification. Runs against the `*-tls` services in
//! dev/docker-compose.yml, whose certificates come from dev/tls (a test CA nobody else trusts).
//! Skipped unless DBIQUE_IT=1.

use dbique_lib::db::Session;
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};

const PASSWORD: &str = "dbique";
const CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, port: u16, username: Option<&str>) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-tls".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: username.map(Into::into),
        database: None,
        tls: true,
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

/// Default roots refuse the test CA, the CA file is accepted, and skipping verification
/// connects without it; a file that is not PEM fails before any network I/O.
async fn check(base: Connection) {
    let kind = base.kind;
    let refused = Session::connect(&base, Some(PASSWORD)).await;
    assert!(
        matches!(refused, Err(AppError::Connection(_))),
        "{kind:?}: default roots must refuse the test CA"
    );

    let with_ca = Connection {
        tls_ca_file: Some(CA.into()),
        ..base.clone()
    };
    if let Err(e) = Session::connect(&with_ca, Some(PASSWORD)).await {
        panic!("{kind:?} with the CA file: {e}");
    }

    let skip = Connection {
        tls_skip_verify: true,
        ..base.clone()
    };
    if let Err(e) = Session::connect(&skip, Some(PASSWORD)).await {
        panic!("{kind:?} without verification: {e}");
    }

    let not_pem = Connection {
        tls_ca_file: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").into()),
        ..base
    };
    assert!(matches!(
        Session::connect(&not_pem, Some(PASSWORD)).await,
        Err(AppError::Invalid(_))
    ));
}

#[tokio::test]
async fn mysql_trusts_the_given_ca() {
    if enabled() {
        check(conn(Kind::Mysql, 33307, Some("root"))).await;
    }
}

#[tokio::test]
async fn mongodb_trusts_the_given_ca() {
    if enabled() {
        check(conn(Kind::Mongodb, 37018, None)).await;
    }
}

#[tokio::test]
async fn redis_trusts_the_given_ca() {
    if enabled() {
        check(conn(Kind::Redis, 36380, None)).await;
    }
}
