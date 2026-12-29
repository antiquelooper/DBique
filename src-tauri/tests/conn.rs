//! Connection features: read-only connections, the SSH tunnel and connection import/export.
//! Runs against the databases and the `sshd` bastion in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.
//!
//! The tunnel tests log in to 127.0.0.1:32222 as `dbique` (password `dbique`, or the keys that
//! the container writes to dev/sshd-keys) and reach the databases by their compose service names.

use dbique_lib::db::{QueryResult, Session, mysql};
use dbique_lib::error::AppError;
use dbique_lib::secrets::Secrets;
use dbique_lib::ssh::{self, Tunnel};
use dbique_lib::store::{
    Connection, Kind, Ssh, SshAuth, Store, import_connections, read_bundle, write_bundle,
};
use std::sync::Mutex;
use tokio::net::TcpStream;

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, port: u16, username: Option<&str>, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-conn".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: username.map(Into::into),
        database: Some(database.into()),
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

fn mysql_conn() -> Connection {
    conn(Kind::Mysql, 33306, Some("root"), "dbique")
}

fn mongo_conn() -> Connection {
    conn(Kind::Mongodb, 37017, Some("root"), "dbique_it_conn")
}

/// Redis db 8 belongs to this file's tests.
fn redis_conn() -> Connection {
    conn(Kind::Redis, 36379, None, "8")
}

async fn run(session: &Session, conn: &Connection, query: &str) -> QueryResult {
    session
        .execute(conn, query, None)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

fn refused(error: AppError) -> String {
    match error {
        AppError::Invalid(message) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// --- read-only ---

#[tokio::test]
async fn read_only_mysql_refuses_writes_in_the_app_and_in_the_server() {
    if !enabled() {
        return;
    }
    let writable = mysql_conn();
    let setup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
    run(&setup, &writable, "DROP TABLE IF EXISTS it_conn_ro").await;
    run(
        &setup,
        &writable,
        "CREATE TABLE it_conn_ro (id INT PRIMARY KEY)",
    )
    .await;
    run(&setup, &writable, "INSERT INTO it_conn_ro VALUES (1)").await;

    let read_only = Connection {
        read_only: true,
        ..mysql_conn()
    };
    let session = Session::connect(&read_only, Some(PASSWORD)).await.unwrap();
    assert_eq!(
        run(&session, &read_only, "SELECT * FROM it_conn_ro")
            .await
            .rows
            .len(),
        1
    );
    run(&session, &read_only, "SHOW TABLES").await;
    for write in [
        "INSERT INTO it_conn_ro VALUES (2)",
        "UPDATE it_conn_ro SET id = 5",
        "DELETE FROM it_conn_ro",
        "TRUNCATE it_conn_ro",
        "DROP TABLE it_conn_ro",
        "SELECT 1; DELETE FROM it_conn_ro",
        "SET SESSION TRANSACTION READ WRITE",
    ] {
        let message = refused(session.execute(&read_only, write, None).await.unwrap_err());
        assert!(message.contains("read-only"), "{write}: {message}");
    }

    // Past the app's own check the server still refuses: every pooled connection started
    // READ ONLY, so tools that do not go through `execute` cannot write either.
    let Session::MySql(pool) = &session else {
        panic!("a MySQL session");
    };
    for write in [
        "INSERT INTO it_conn_ro VALUES (3)",
        "UPDATE it_conn_ro SET id = 6",
        "DELETE FROM it_conn_ro",
        "CREATE TABLE it_conn_ro_new (id INT)",
        "DROP TABLE it_conn_ro",
    ] {
        let error = mysql::execute(pool, write, None).await.unwrap_err();
        assert!(
            error.to_string().to_lowercase().contains("read only"),
            "{write}: {error}"
        );
    }
    assert!(
        dbique_lib::db::mysql::tools::truncate_table(pool, "dbique", "it_conn_ro")
            .await
            .is_err()
    );
    assert_eq!(
        run(&setup, &writable, "SELECT * FROM it_conn_ro")
            .await
            .rows
            .len(),
        1,
        "nothing was written"
    );
    run(&setup, &writable, "DROP TABLE it_conn_ro").await;
}

/// The pool keeps a connection's `USE` when it takes it back, so a query with no database must
/// not land in the one a previous query picked, and the session setup must survive the reset.
#[tokio::test]
async fn a_query_with_no_database_does_not_run_in_a_previous_use() {
    if !enabled() {
        return;
    }
    let conn = Connection {
        database: None,
        read_only: true,
        ..mysql_conn()
    };
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let probe = "SELECT DATABASE(), @@transaction_read_only";
    for _ in 0..3 {
        run(&session, &conn, "USE mysql").await;
        // Let the pool finish resetting that connection so the probe gets it back.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let r = run(&session, &conn, probe).await;
        assert_eq!(r.rows[0], [serde_json::Value::Null, serde_json::json!(1)]);
    }
    let r = session.execute(&conn, probe, Some("dbique")).await.unwrap();
    assert_eq!(r.rows[0][0], serde_json::json!("dbique"));
}

#[tokio::test]
async fn read_only_mongo_refuses_writes() {
    if !enabled() {
        return;
    }
    let writable = mongo_conn();
    let setup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
    run(
        &setup,
        &writable,
        r#"{"insert": "it_conn_ro", "documents": [{"a": 1}]}"#,
    )
    .await;

    let read_only = Connection {
        read_only: true,
        ..mongo_conn()
    };
    let session = Session::connect(&read_only, Some(PASSWORD)).await.unwrap();
    let found = run(
        &session,
        &read_only,
        r#"{"find": "it_conn_ro", "filter": {}}"#,
    )
    .await;
    assert_eq!(found.documents.as_ref().map(Vec::len), Some(1));
    run(
        &session,
        &read_only,
        r#"{"aggregate": "it_conn_ro", "pipeline": [{"$match": {}}], "cursor": {}}"#,
    )
    .await;
    for write in [
        r#"{"insert": "it_conn_ro", "documents": [{"a": 2}]}"#,
        r#"{"update": "it_conn_ro", "updates": [{"q": {}, "u": {"$set": {"a": 9}}}]}"#,
        r#"{"delete": "it_conn_ro", "deletes": [{"q": {}, "limit": 0}]}"#,
        r#"{"findAndModify": "it_conn_ro", "update": {"$set": {"a": 9}}}"#,
        r#"{"aggregate": "it_conn_ro", "pipeline": [{"$out": "it_conn_copy"}], "cursor": {}}"#,
        r#"{"drop": "it_conn_ro"}"#,
        r#"{"dropDatabase": 1}"#,
    ] {
        let message = refused(session.execute(&read_only, write, None).await.unwrap_err());
        assert!(message.contains("read-only"), "{write}: {message}");
    }
    let after = run(&setup, &writable, r#"{"find": "it_conn_ro", "filter": {}}"#).await;
    assert_eq!(
        after.documents.as_ref().map(Vec::len),
        Some(1),
        "nothing was written"
    );
    run(&setup, &writable, r#"{"dropDatabase": 1}"#).await;
}

#[tokio::test]
async fn read_only_redis_refuses_writes() {
    if !enabled() {
        return;
    }
    let writable = redis_conn();
    let setup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
    run(&setup, &writable, "SET it:conn:k v").await;

    let read_only = Connection {
        read_only: true,
        ..redis_conn()
    };
    let session = Session::connect(&read_only, Some(PASSWORD)).await.unwrap();
    assert_eq!(
        run(&session, &read_only, "GET it:conn:k").await.rows[0][0],
        "v"
    );
    run(&session, &read_only, "SCAN 0 MATCH it:conn:*").await;
    for write in [
        "SET it:conn:k other",
        "DEL it:conn:k",
        "HSET it:conn:h f v",
        "EXPIRE it:conn:k 100",
        "RENAME it:conn:k it:conn:k2",
        "EVAL \"return redis.call('SET','it:conn:k','x')\" 0",
        "FLUSHDB",
        "CONFIG SET maxmemory 1mb",
    ] {
        let message = refused(session.execute(&read_only, write, None).await.unwrap_err());
        assert!(message.contains("read-only"), "{write}: {message}");
    }
    assert_eq!(
        run(&setup, &writable, "GET it:conn:k").await.rows[0][0],
        "v",
        "nothing was written"
    );
    run(&setup, &writable, "DEL it:conn:k").await;
}

// --- SSH tunnel ---

fn bastion(auth: SshAuth) -> Ssh {
    Ssh {
        host: "127.0.0.1".into(),
        port: 32222,
        username: "dbique".into(),
        auth,
        key_path: None,
        verify_host_key: false,
        host_key: None,
        routed_host: None,
    }
}

fn key_file(name: &str) -> String {
    let path = format!("{}/../dev/sshd-keys/{name}", env!("CARGO_MANIFEST_DIR"));
    assert!(
        std::path::Path::new(&path).exists(),
        "{path} is made by `docker compose -f dev/docker-compose.yml up -d sshd`"
    );
    path
}

/// The databases as the bastion sees them: by compose service name, on their own ports.
fn behind_bastion() -> [Connection; 3] {
    let through = |c: Connection, host: &str, port: u16| Connection {
        host: host.into(),
        port,
        ssh: Some(bastion(SshAuth::Password)),
        ..c
    };
    [
        through(mysql_conn(), "mysql", 3306),
        through(mongo_conn(), "mongo", 27017),
        through(redis_conn(), "redis", 6379),
    ]
}

/// A query that proves the session talks to the server it should.
async fn works(session: &Session, conn: &Connection) {
    match conn.kind {
        Kind::Mysql | Kind::Mariadb | Kind::Postgres => {
            let r = run(session, conn, "SELECT 1 AS one").await;
            assert_eq!(r.columns, ["one"]);
        }
        Kind::Mongodb => {
            let r = run(session, conn, r#"{"ping": 1}"#).await;
            assert!(r.documents.is_some_and(|d| !d.is_empty()));
        }
        Kind::Redis => assert_eq!(run(session, conn, "PING").await.rows[0][0], "PONG"),
        Kind::Sqlite => unreachable!("a database file has no server to tunnel to"),
    }
}

#[tokio::test]
async fn every_engine_connects_through_the_tunnel_with_a_password() {
    if !enabled() {
        return;
    }
    for target in behind_bastion() {
        let (session, tunnel) = Session::connect_tunneled(&target, Some(PASSWORD), Some(PASSWORD))
            .await
            .unwrap_or_else(|e| panic!("{:?}: {e}", target.kind));
        let tunnel = tunnel.expect("a tunnel for a connection with ssh");
        let routed = tunnel.routed(&target);
        assert_eq!(routed.host, "127.0.0.1");
        assert_ne!(routed.port, target.port, "the drivers use the local end");
        works(&session, &target).await;
    }
}

#[tokio::test]
async fn the_tunnel_logs_in_with_a_key_and_a_passphrase() {
    if !enabled() {
        return;
    }
    let keyed = |file: &str| Ssh {
        auth: SshAuth::Key,
        key_path: Some(key_file(file)),
        ..bastion(SshAuth::Key)
    };
    for (file, passphrase) in [
        ("id_ed25519", None),
        ("id_ed25519_protected", Some(PASSWORD)),
    ] {
        let target = Connection {
            host: "redis".into(),
            port: 6379,
            ssh: Some(keyed(file)),
            ..redis_conn()
        };
        let (session, tunnel) = Session::connect_tunneled(&target, Some(PASSWORD), passphrase)
            .await
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        assert!(tunnel.is_some());
        works(&session, &target).await;
    }

    // A protected key without its passphrase, and with a wrong one, never gets in.
    let protected = keyed("id_ed25519_protected");
    for passphrase in [None, Some("wrong")] {
        let error = Tunnel::open(&protected, passphrase, "redis", 6379)
            .await
            .err()
            .expect("the key cannot be used");
        assert!(matches!(error, AppError::Connection(_)), "{error:?}");
        assert!(!error.to_string().contains("wrong"), "{error}");
    }
}

#[tokio::test]
async fn the_tunnel_refuses_a_wrong_password_and_an_unknown_user() {
    if !enabled() {
        return;
    }
    for (user, password) in [("dbique", "not-the-password"), ("nobody", PASSWORD)] {
        let ssh = Ssh {
            username: user.into(),
            ..bastion(SshAuth::Password)
        };
        let error = Tunnel::open(&ssh, Some(password), "redis", 6379)
            .await
            .err()
            .expect("login must fail");
        let text = error.to_string();
        assert!(text.contains("SSH login"), "{text}");
        assert!(!text.contains(password), "no secret in errors: {text}");
    }
}

#[tokio::test]
async fn the_host_key_is_pinned_and_a_changed_key_is_refused() {
    if !enabled() {
        return;
    }
    let open = Ssh {
        verify_host_key: false,
        ..bastion(SshAuth::Password)
    };
    // Asking trusts nothing: the fingerprint comes back before any login.
    let fingerprint = ssh::host_key(&open).await.unwrap();
    assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");

    let checked = |host_key: Option<&str>| Ssh {
        verify_host_key: true,
        host_key: host_key.map(Into::into),
        routed_host: None,
        ..bastion(SshAuth::Password)
    };
    Tunnel::open(&checked(Some(&fingerprint)), Some(PASSWORD), "redis", 6379)
        .await
        .map(drop)
        .unwrap();

    let other = "SHA256:ZmFrZWZha2VmYWtlZmFrZWZha2VmYWtlZmFrZWZha2U";
    let text = Tunnel::open(&checked(Some(other)), Some(PASSWORD), "redis", 6379)
        .await
        .err()
        .expect("a different key must be refused")
        .to_string();
    assert!(text.contains("changed"), "{text}");
    assert!(
        text.contains(other) && text.contains(&fingerprint),
        "{text}"
    );

    let text = Tunnel::open(&checked(None), Some(PASSWORD), "redis", 6379)
        .await
        .err()
        .expect("an untrusted key must be refused")
        .to_string();
    assert!(text.contains("not trusted yet"), "{text}");
    assert!(text.contains(&fingerprint), "{text}");

    // Checking is optional: with it off any key is accepted.
    Tunnel::open(&open, Some(PASSWORD), "redis", 6379)
        .await
        .map(drop)
        .unwrap();
}

#[tokio::test]
async fn a_closed_tunnel_stops_listening_and_an_unreachable_target_only_ends_that_connection() {
    if !enabled() {
        return;
    }
    let target = &behind_bastion()[2];
    let (session, tunnel) = Session::connect_tunneled(target, Some(PASSWORD), Some(PASSWORD))
        .await
        .unwrap();
    let tunnel = tunnel.unwrap();
    let port = tunnel.routed(target).port;
    assert!(!tunnel.is_closed());
    works(&session, target).await;

    drop(tunnel);
    let mut listening = true;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            listening = false;
            break;
        }
    }
    assert!(!listening, "the local port closes with the tunnel");

    // A target nothing listens on: the tunnel itself stays up for the others.
    let dead = Tunnel::open(&bastion(SshAuth::Password), Some(PASSWORD), "redis", 1)
        .await
        .unwrap();
    let local = dead.routed(target).port;
    let mut stream = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
    let mut buf = [0u8; 1];
    let read = tokio::io::AsyncReadExt::read(&mut stream, &mut buf).await;
    assert!(matches!(read, Ok(0) | Err(_)), "the forward ends: {read:?}");
    assert!(!dead.is_closed());
}

// --- import and export ---

#[test]
fn export_seals_the_secrets_and_import_restores_them_with_the_passphrase() {
    if !enabled() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let secrets = Secrets::new("dbique-it-conn");
    let mut source = Store::load(dir.path().join("source")).unwrap();
    let saved = source
        .save_connection(Connection {
            name: "export-me".into(),
            ssh: Some(bastion(SshAuth::Password)),
            production: true,
            ..mysql_conn()
        })
        .unwrap();
    let (password, ssh_secret) = ("pw-it-conn-1", "ssh-it-conn-2");
    secrets
        .set(&Secrets::conn_account(&saved.id), password)
        .unwrap();
    secrets
        .set(&Secrets::ssh_account(&saved.id), ssh_secret)
        .unwrap();

    let passphrase = "it-conn passphrase";
    let file = dir.path().join("connections.json");
    let bundle = source
        .export_bundle(passphrase, |c| secrets.connection(&c.id, c.ssh.is_some()))
        .unwrap();
    write_bundle(&file, &bundle).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains(password) && !text.contains(ssh_secret) && !text.contains(passphrase),
        "{text}"
    );

    // No passphrase: the connection comes without its passwords.
    let bare = Mutex::new(Store::load(dir.path().join("bare")).unwrap());
    let report = import_connections(
        &bare,
        read_bundle(&file).unwrap(),
        None,
        |items| secrets.restore(items),
        |items| secrets.discard(items),
    )
    .unwrap();
    assert_eq!((report.added, report.secrets_restored), (1, 0));
    let bare_id = bare.lock().unwrap().tree().connections[0].id.clone();
    assert_eq!(secrets.get(&Secrets::conn_account(&bare_id)).unwrap(), None);
    assert_eq!(secrets.get(&Secrets::ssh_account(&bare_id)).unwrap(), None);

    // The passphrase brings them back, under the new id.
    let target = Store::load(dir.path().join("target")).unwrap();
    let preview = target.preview_import(read_bundle(&file).unwrap()).unwrap();
    assert_eq!(preview.items.len(), 1);
    assert!(!preview.items[0].duplicate);
    assert!(preview.has_secrets);
    let target = Mutex::new(target);
    let report = import_connections(
        &target,
        preview.bundle,
        Some(passphrase),
        |items| secrets.restore(items),
        |items| secrets.discard(items),
    )
    .unwrap();
    assert_eq!((report.added, report.secrets_restored), (1, 1));

    let target = target.into_inner().unwrap();
    let imported = &target.tree().connections[0];
    assert_ne!(imported.id, saved.id, "an import gets new ids");
    assert!(imported.production, "the protection travels");
    assert_eq!(
        secrets
            .get(&Secrets::conn_account(&imported.id))
            .unwrap()
            .as_deref(),
        Some(password)
    );
    assert_eq!(
        secrets
            .get(&Secrets::ssh_account(&imported.id))
            .unwrap()
            .as_deref(),
        Some(ssh_secret)
    );

    for id in [&saved.id, &bare_id, &imported.id] {
        secrets.delete(&Secrets::conn_account(id)).unwrap();
        secrets.delete(&Secrets::ssh_account(id)).unwrap();
    }
}

#[tokio::test]
async fn a_mysql_login_without_a_user_name_says_so() {
    if !enabled() {
        return;
    }
    let anonymous = Connection {
        username: None,
        ..mysql_conn()
    };
    let error = Session::connect_tunneled(&anonymous, Some(PASSWORD), None)
        .await
        .err()
        .expect("MySQL has no anonymous account");
    assert!(error.to_string().contains("No user name"), "{error}");
}
