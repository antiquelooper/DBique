//! Regression tests for the connection-layer fixes that need real servers: the MCP server
//! reconnecting after its SSH tunnel died, the session ping under a black-holed server, and an
//! import that plans, saves secrets and applies in separate steps. Runs against the databases and
//! the `sshd` bastion in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.
//!
//! Nothing here changes a shared container: a server that goes quiet or a tunnel that dies is made
//! by a TCP relay of the test's own in front of the real port, so parallel agents and tests are
//! not disturbed. The import test keeps its secrets under its own keyring service.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use dbique_lib::db::Session;
use dbique_lib::error::AppError;
use dbique_lib::mcp::Server;
use dbique_lib::secrets::Secrets;
use dbique_lib::store::{
    Connection, Folder, ImportSecrets, Kind, Ssh, SshAuth, Store, read_bundle, write_bundle,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const PASSWORD: &str = "dbique";
/// Mirrors the app's `CONNECT_TIMEOUT`, which `check_session` holds a ping to.
const PING_BOUND: Duration = Duration::from_secs(10);

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, host: &str, port: u16, username: Option<&str>, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-audit-core".into(),
        folder_id: None,
        kind,
        host: host.into(),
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

/// MySQL as the bastion at `127.0.0.1:<bastion_port>` reaches it, by its compose service name.
fn mysql_behind(bastion_port: u16) -> Connection {
    Connection {
        ssh: Some(Ssh {
            host: "127.0.0.1".into(),
            port: bastion_port,
            username: "dbique".into(),
            auth: SshAuth::Password,
            key_path: None,
            verify_host_key: false,
            host_key: None,
            routed_host: None,
        }),
        ..conn(Kind::Mysql, "mysql", 3306, Some("root"), "dbique")
    }
}

// --- a relay that can sever its connections or swallow their traffic ---

/// A TCP relay in front of a local port. `sever` closes every connection through it, which is
/// what a dying tunnel looks like to the SSH client; `black_hole` keeps the connections open but
/// stops delivering in both directions, which is what a route that drops packets looks like.
struct Relay {
    port: u16,
    black_hole: Arc<AtomicBool>,
    severed: watch::Sender<u64>,
    open: Arc<AtomicUsize>,
}

struct Open(Arc<AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Relay {
    async fn to(target: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let relay = Self {
            port: listener.local_addr().unwrap().port(),
            black_hole: Arc::default(),
            severed: watch::channel(0).0,
            open: Arc::default(),
        };
        let (black_hole, severed, open) = (
            relay.black_hole.clone(),
            relay.severed.clone(),
            relay.open.clone(),
        );
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                open.fetch_add(1, Ordering::SeqCst);
                // Subscribed here, not in the task, so a sever right after accept still counts.
                tokio::spawn(pump(
                    client,
                    target,
                    black_hole.clone(),
                    severed.subscribe(),
                    Open(open.clone()),
                ));
            }
        });
        relay
    }

    /// Closes every connection made so far and waits until they are gone.
    async fn sever(&self) {
        self.severed.send_modify(|generation| *generation += 1);
        while self.open.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn pump(
    client: TcpStream,
    target: u16,
    black_hole: Arc<AtomicBool>,
    mut severed: watch::Receiver<u64>,
    _open: Open,
) {
    let Ok(server) = TcpStream::connect(("127.0.0.1", target)).await else {
        return;
    };
    let (client_read, client_write) = client.into_split();
    let (server_read, server_write) = server.into_split();
    // Whichever ends first takes both sockets down with it.
    tokio::select! {
        _ = severed.changed() => {}
        () = copy(client_read, server_write, &black_hole) => {}
        () = copy(server_read, client_write, &black_hole) => {}
    }
}

async fn copy(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, black_hole: &AtomicBool) {
    let mut buf = [0u8; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        if !black_hole.load(Ordering::SeqCst) && to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

// --- MCP server and its SSH tunnel ---

/// One `list_databases` tool call: the result text and whether it is an error.
async fn list_databases(server: &mut Server) -> (String, bool) {
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "list_databases", "arguments": {} },
    });
    let response = server
        .handle(&request)
        .await
        .expect("a tool call is answered");
    let result = &response["result"];
    (
        result["content"][0]["text"].as_str().unwrap().to_owned(),
        result["isError"].as_bool().unwrap(),
    )
}

#[tokio::test]
async fn the_mcp_server_reconnects_after_its_ssh_tunnel_died() {
    if !enabled() {
        return;
    }
    let bastion = Relay::to(32222).await;
    let mut server = Server::new(mysql_behind(bastion.port), Some(PASSWORD.into()))
        .with_ssh_secret(Some(PASSWORD.into()));

    let (text, is_error) = list_databases(&mut server).await;
    assert!(!is_error && text.contains("dbique"), "first call: {text}");

    // The SSH session ends under the agent's feet, as when the bastion restarts or the network
    // drops. The client needs a moment to see the socket close.
    bastion.sever().await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let (text, is_error) = list_databases(&mut server).await;
    assert!(
        !is_error && text.contains("dbique"),
        "the next call must reconnect, got: {text}"
    );
}

// --- the ping bound ---

/// Connects to `target` through a relay, goes quiet, and returns how the ping that
/// `check_session` makes ended: `None` when it was still waiting at the bound.
async fn black_holed_ping(
    kind: Kind,
    target: u16,
    username: Option<&str>,
    database: &str,
) -> (Option<bool>, Duration) {
    let relay = Relay::to(target).await;
    let conn = conn(kind, "127.0.0.1", relay.port, username, database);
    let session = Session::connect(&conn, Some(PASSWORD))
        .await
        .unwrap_or_else(|e| panic!("{kind:?}: {e}"));
    session.ping().await.unwrap();

    relay.black_hole.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let outcome = tokio::time::timeout(PING_BOUND, session.ping()).await;
    let elapsed = started.elapsed();
    eprintln!("{kind:?}: ping under a black hole -> {outcome:?} after {elapsed:?}");
    (outcome.ok().map(|ping| ping.is_ok()), elapsed)
}

#[tokio::test]
async fn a_black_holed_server_fails_the_session_ping_within_the_bound() {
    if !enabled() {
        return;
    }
    let (mysql, mongo, redis) = tokio::join!(
        black_holed_ping(Kind::Mysql, 33306, Some("root"), "dbique"),
        black_holed_ping(Kind::Mongodb, 37017, Some("root"), "dbique_it_conn"),
        black_holed_ping(Kind::Redis, 36379, None, "8"),
    );
    for (kind, (ping_ok, elapsed)) in [("mysql", mysql), ("mongo", mongo), ("redis", redis)] {
        assert_ne!(ping_ok, Some(true), "{kind}: a quiet server cannot answer");
        assert!(
            elapsed < PING_BOUND + Duration::from_secs(2),
            "{kind}: the check waited {elapsed:?}"
        );
    }
}

// --- connection import ---

#[tokio::test]
async fn an_import_saves_the_secrets_between_plan_and_apply_and_a_wrong_passphrase_adds_nothing() {
    if !enabled() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // The app's own service name is never used by tests.
    let secrets = Secrets::new("dbique-it-audit-core");
    let mut source = Store::load(dir.path().join("source")).unwrap();
    let saved = source
        .save_connection(Connection {
            name: "audit-core-export".into(),
            production: true,
            ..mysql_behind(32222)
        })
        .unwrap();
    // Working credentials, so the restored values can be proven by logging in with them.
    secrets
        .set(&Secrets::conn_account(&saved.id), PASSWORD)
        .unwrap();
    secrets
        .set(&Secrets::ssh_account(&saved.id), PASSWORD)
        .unwrap();

    let passphrase = "it-audit-core passphrase";
    let file = dir.path().join("connections.json");
    let bundle = source
        .export_bundle(passphrase, |c| secrets.connection(&c.id, c.ssh.is_some()))
        .unwrap();
    write_bundle(&file, &bundle).unwrap();
    let bundle = read_bundle(&file).unwrap();

    let target_dir = dir.path().join("target");
    let mut target = Store::load(target_dir.clone()).unwrap();

    // A wrong passphrase fails at the secrets step: nothing is saved, nothing is added.
    let plan = target.plan_import(bundle.clone()).unwrap();
    let error = plan
        .secrets(Some("not the passphrase"))
        .err()
        .expect("a wrong passphrase must fail");
    assert!(!error.to_string().contains(PASSWORD), "{error}");
    assert!(target.tree().connections.is_empty());
    assert!(
        Store::load(target_dir.clone())
            .unwrap()
            .tree()
            .connections
            .is_empty()
    );

    // The right one: secrets to the keyring (outside the store's lock in the app), then apply.
    let plan = target.plan_import(bundle.clone()).unwrap();
    let restored = plan.secrets(Some(passphrase)).unwrap();
    assert_eq!(restored.items.len(), 1);
    secrets.restore(&restored.items).unwrap();
    let report = target.apply_import(plan, &restored).unwrap();
    assert_eq!((report.added, report.secrets_restored), (1, 1));

    let imported = target.tree().connections[0].clone();
    assert_ne!(imported.id, saved.id, "an import gets a new id");
    assert!(imported.production, "the protection travels");
    let password = secrets.get(&Secrets::conn_account(&imported.id)).unwrap();
    let ssh_secret = secrets.get(&Secrets::ssh_account(&imported.id)).unwrap();
    assert_eq!(password.as_deref(), Some(PASSWORD));
    assert_eq!(ssh_secret.as_deref(), Some(PASSWORD));
    let (session, _tunnel) =
        Session::connect_tunneled(&imported, password.as_deref(), ssh_secret.as_deref())
            .await
            .expect("the restored secrets log in");
    session.ping().await.unwrap();

    // A plan made before another write must not be applied over it: it would undo that write.
    let stale = target.plan_import(bundle).unwrap();
    target
        .save_folder(Folder {
            id: String::new(),
            name: "written meanwhile".into(),
            parent_id: None,
        })
        .unwrap();
    let outcome = target.apply_import(
        stale,
        &ImportSecrets {
            items: Vec::new(),
            rejected: 0,
        },
    );
    assert!(matches!(outcome, Err(AppError::Invalid(_))), "{outcome:?}");
    assert_eq!(target.tree().folders.len(), 1);

    for id in [&saved.id, &imported.id] {
        secrets.delete(&Secrets::conn_account(id)).unwrap();
        secrets.delete(&Secrets::ssh_account(id)).unwrap();
    }
}
