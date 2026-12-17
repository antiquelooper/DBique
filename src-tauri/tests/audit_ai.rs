//! AI chat behavior fixed by the audit that needs real servers or agents:
//! * which ACP agents are switched to a read-only mode when a session opens (DBIQUE_ACP_IT=1),
//! * Stop during a slow schema read before the agent is even asked (DBIQUE_ACP_IT=1),
//! * the per-chat schema cache on the OpenAI path, against a fake OpenAI server (DBIQUE_IT=1),
//! * the keyring-failure ordering of the connection commands, at the `Secrets` layer.
//!
//! Skipped unless DBIQUE_IT=1; real agents also need DBIQUE_ACP_IT=1, Node (npx) and, for Codex and
//! Claude, a signed-in CLI. No test sends a prompt: agent traffic is copied to a log by a tiny
//! Node wrapper around the agent command, and the tests assert `session/prompt` never appears.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use dbique_lib::ai::acp::Agent;
use dbique_lib::ai::{self, Chat};
use dbique_lib::db::Session;
use dbique_lib::error::AppError;
use dbique_lib::secrets::Secrets;
use dbique_lib::store::{AcpAgent, AiSettings, Connection, Kind};
use keyring::credential::{Credential, CredentialApi, CredentialBuilder, CredentialBuilderApi};
use mongodb::bson::{Document, doc};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn agents_enabled() -> bool {
    enabled() && std::env::var("DBIQUE_ACP_IT").is_ok_and(|v| v == "1")
}

fn unique(tag: &str) -> String {
    format!("{tag}_{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

fn conn(kind: Kind, port: u16, username: &str, database: Option<&str>) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-audit-ai".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: Some(username.into()),
        database: database.map(Into::into),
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

// --- agent traffic log ---

/// Runs the agent command and copies every JSON-RPC line, both ways, to a log file. Plain Node, so
/// it works for `omp acp` and the `npx` agents alike; the agent itself is untouched.
const TEE: &str = r#"
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const [log, ...argv] = process.argv.slice(2);
const child = spawn(argv.join(' '), { shell: true, stdio: ['pipe', 'pipe', 'inherit'] });
const tap = (dir, from, to) => {
  let buf = '';
  from.setEncoding('utf8');
  from.on('data', (d) => {
    to.write(d);
    buf += d;
    let i;
    while ((i = buf.indexOf('\n')) >= 0) {
      fs.appendFileSync(log, dir + ' ' + buf.slice(0, i) + '\n');
      buf = buf.slice(i + 1);
    }
  });
};
tap('>', process.stdin, child.stdin);
tap('<', child.stdout, process.stdout);
process.stdin.on('end', () => child.stdin.end());
child.on('close', (code) => process.exit(code ?? 0));
"#;

/// An agent command line that goes through the tee, and where the log ends up.
struct Tapped {
    command: String,
    log: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Tapped {
    fn new(real_command: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("tee.js");
        std::fs::write(&script, TEE).unwrap();
        let log = dir.path().join("wire.log");
        Self {
            command: format!(
                "node \"{}\" \"{}\" {real_command}",
                script.display(),
                log.display()
            ),
            log,
            _dir: dir,
        }
    }

    fn wire(&self) -> Wire {
        Wire::load(&self.log)
    }
}

/// The JSON-RPC lines the client sent (`>`) and the agent answered (`<`).
struct Wire(Vec<(char, Value)>);

impl Wire {
    fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self(
            text.lines()
                .filter_map(|l| {
                    let (dir, json) = l.split_once(' ')?;
                    Some((dir.chars().next()?, serde_json::from_str(json).ok()?))
                })
                .collect(),
        )
    }

    fn sent(&self, method: &str) -> Vec<&Value> {
        self.0
            .iter()
            .filter(|(dir, m)| *dir == '>' && m["method"] == method)
            .map(|(_, m)| m)
            .collect()
    }

    /// The agent's answer to `request` (a message from `sent`): its `result` or `error`.
    fn answer(&self, request: &Value) -> Option<&Value> {
        self.0
            .iter()
            .find(|(dir, m)| *dir == '<' && m["method"].is_null() && m["id"] == request["id"])
            .map(|(_, m)| m)
    }
}

/// Opens one session on `real_command` the way `ai_models` does (no prompt) and returns what went
/// over the wire.
async fn open_session_without_prompt(real_command: &str, preset: AcpAgent) -> Wire {
    let tapped = Tapped::new(real_command);
    let workspace = tempfile::tempdir().unwrap();
    {
        let agent = Agent::new(workspace.path().to_path_buf());
        let models = tokio::time::timeout(
            Duration::from_secs(120),
            agent.models(&tapped.command, preset),
        )
        .await
        .expect("agent did not answer within 120 s");
        match &models {
            Ok(choice) => println!("[{real_command}] models(): {choice:?}"),
            Err(e) => println!("[{real_command}] models() FAILED: {e}"),
        }
        models.unwrap();
    }
    let wire = tapped.wire();
    assert!(
        wire.sent("session/prompt").is_empty(),
        "a prompt went to the agent"
    );
    wire
}

/// What `read_only_mode` should pick from advertised mode ids: read-only, then plan.
fn expected_mode(ids: &[String]) -> Option<&String> {
    ["read-only", "readonly", "plan"]
        .iter()
        .find_map(|want| ids.iter().find(|id| id.eq_ignore_ascii_case(want)))
}

/// Logs the modes the agent advertised and checks DBique switched to the one it should have.
/// Returns whether a switch was sent.
fn check_modes(label: &str, wire: &Wire, expect_switch: bool) -> bool {
    let news = wire.sent("session/new");
    assert_eq!(news.len(), 1, "[{label}] one session/new");
    let created = wire.answer(news[0]).expect("session/new answered");
    assert!(created.get("result").is_some(), "[{label}] {created}");
    let modes = &created["result"]["modes"];
    let ids: Vec<String> = modes["availableModes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect();
    println!(
        "[{label}] advertised modes: {ids:?} (current: {})",
        modes["currentModeId"]
    );
    let switches = wire.sent("session/set_mode");
    for s in &switches {
        println!(
            "[{label}] -> {}\n[{label}] <- {}",
            s,
            wire.answer(s)
                .map_or("(no answer)".into(), Value::to_string)
        );
    }
    if !expect_switch {
        assert!(switches.is_empty(), "[{label}] no mode switch expected");
        return false;
    }
    match expected_mode(&ids) {
        None => {
            println!("[{label}] no read-only/plan mode offered: nothing to switch to");
            assert!(switches.is_empty());
            false
        }
        Some(want) => {
            assert_eq!(switches.len(), 1, "[{label}] one set_mode");
            assert_eq!(switches[0]["params"]["modeId"], json!(want));
            let answer = wire.answer(switches[0]).expect("set_mode answered");
            println!(
                "[{label}] DBique selected {want:?}; agent accepted: {}",
                answer.get("result").is_some()
            );
            assert!(
                answer.get("result").is_some(),
                "[{label}] refused: {answer}"
            );
            true
        }
    }
}

#[tokio::test]
async fn omp_is_asked_for_a_read_only_mode() {
    if !agents_enabled() {
        return;
    }
    let wire = open_session_without_prompt("omp acp", AcpAgent::Omp).await;
    check_modes("omp acp", &wire, true);
}

#[tokio::test]
async fn codex_is_asked_for_a_read_only_mode() {
    if !agents_enabled() {
        return;
    }
    let wire = open_session_without_prompt(
        "npx -y @agentclientprotocol/codex-acp@2.13.0",
        AcpAgent::Codex,
    )
    .await;
    check_modes("codex-acp", &wire, true);
}

#[tokio::test]
async fn claude_gets_no_mode_switch() {
    if !agents_enabled() {
        return;
    }
    let wire = open_session_without_prompt(
        "npx -y @agentclientprotocol/claude-agent-acp@0.115.0",
        AcpAgent::Claude,
    )
    .await;
    check_modes("claude-agent-acp", &wire, false);
}

// --- Stop during a slow schema read ---

/// A TCP relay in front of a local port that delays every chunk by `delay_ms`, both ways.
struct LatencyRelay {
    port: u16,
    delay_ms: Arc<AtomicU64>,
}

impl LatencyRelay {
    async fn to(target: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let relay = Self {
            port: listener.local_addr().unwrap().port(),
            delay_ms: Arc::default(),
        };
        let delay = relay.delay_ms.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let delay = delay.clone();
                tokio::spawn(async move {
                    let Ok(server) = TcpStream::connect(("127.0.0.1", target)).await else {
                        return;
                    };
                    let (cr, cw) = client.into_split();
                    let (sr, sw) = server.into_split();
                    tokio::select! {
                        () = delayed(cr, sw, delay.clone()) => {}
                        () = delayed(sr, cw, delay) => {}
                    }
                });
            }
        });
        relay
    }

    fn set_delay(&self, ms: u64) {
        self.delay_ms.store(ms, Ordering::SeqCst);
    }
}

async fn delayed(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, delay_ms: Arc<AtomicU64>) {
    let mut buf = [0u8; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        let ms = delay_ms.load(Ordering::SeqCst);
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

const SLOW_COLLECTIONS: usize = 8;

/// A MongoDB database of `SLOW_COLLECTIONS` collections, reached through a relay whose latency can
/// be raised once connected, so `schema_summary` (one query per collection) takes seconds.
struct SlowMongo {
    admin: mongodb::Client,
    db: String,
    relay: LatencyRelay,
    conn: Connection,
    session: Session,
}

impl SlowMongo {
    async fn new() -> Self {
        let direct = conn(Kind::Mongodb, 37017, "root", None);
        let admin = Session::connect(&direct, Some(PASSWORD))
            .await
            .unwrap()
            .mongo()
            .unwrap()
            .clone();
        // Leftovers of a run that failed before `finish`.
        for stale in admin.list_database_names().await.unwrap() {
            if stale.starts_with("it_ai_stop_") {
                admin.database(&stale).drop().await.unwrap();
            }
        }
        let db = unique("it_ai_stop");
        for i in 0..SLOW_COLLECTIONS {
            admin
                .database(&db)
                .collection::<Document>(&format!("c{i}"))
                .insert_one(doc! { "field": i as i32, "row_value": "ROW-VALUE-NEVER-IN-PROMPT" })
                .await
                .unwrap();
        }
        let relay = LatencyRelay::to(37017).await;
        let slow = conn(Kind::Mongodb, relay.port, "root", Some(&db));
        // Connected at full speed; only what follows is slow.
        let session = Session::connect(&slow, Some(PASSWORD)).await.unwrap();
        Self {
            admin,
            db,
            relay,
            conn: slow,
            session,
        }
    }

    /// The `system` future of `ai_chat`: read the schema, then build the prompt.
    async fn system(&self) -> Result<String, AppError> {
        let schema = self
            .session
            .schema_summary(&self.conn, Some(&self.db))
            .await?;
        Ok(ai::system_prompt(Kind::Mongodb, Some(&self.db), &schema))
    }

    async fn finish(self) {
        self.admin.database(&self.db).drop().await.unwrap();
    }
}

/// Starts a turn whose schema read is slow, presses Stop `after` into it, and returns when the
/// chat came back (measured from the press) with its reply.
async fn stop_during_schema_read(
    agent: &Agent,
    command: &str,
    slow: &SlowMongo,
    after: Duration,
    during: impl AsyncFnOnce(),
) -> (Duration, ai::Reply) {
    let (sender, mut stop) = watch::channel(false);
    let pressed = Arc::new(Mutex::new(None::<Instant>));
    let chat = async {
        let reply = agent
            .chat(
                command,
                AcpAgent::Claude,
                "",
                "it-stop-key",
                slow.system(),
                &[],
                "this prompt must never reach the model",
                None,
                &mut stop,
                &mut |_| {},
            )
            .await
            .unwrap();
        (Instant::now(), reply)
    };
    let press = {
        let pressed = pressed.clone();
        async move {
            let started = Instant::now();
            during().await;
            tokio::time::sleep(after.saturating_sub(started.elapsed())).await;
            *pressed.lock().unwrap() = Some(Instant::now());
            sender.send(true).unwrap();
        }
    };
    let ((returned, reply), ()) = tokio::join!(chat, press);
    let pressed = pressed.lock().unwrap().unwrap();
    (returned.duration_since(pressed), reply)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_during_a_slow_schema_read_returns_promptly_and_blocks_nobody() {
    if !agents_enabled() {
        return;
    }
    let slow = SlowMongo::new().await;
    slow.relay.set_delay(300);
    let baseline = Instant::now();
    let summary = slow.system().await.unwrap();
    let baseline = baseline.elapsed();
    println!("uninterrupted schema read through the relay: {baseline:?}");
    assert!(
        baseline > Duration::from_secs(4),
        "relay too fast: {baseline:?}"
    );
    assert!(summary.contains("c0: _id, field, row_value") && !summary.contains("ROW-VALUE-NEVER"));

    let claude = "npx -y @agentclientprotocol/claude-agent-acp@0.115.0";
    let workspace = tempfile::tempdir().unwrap();

    // Warm agent: its process is up and cached its models, so a second `models` only needs the lock.
    let warm = Tapped::new(claude);
    let agent = Agent::new(workspace.path().to_path_buf());
    agent.models(&warm.command, AcpAgent::Claude).await.unwrap();
    let blocked = Mutex::new(Vec::new());
    let (took, reply) = stop_during_schema_read(
        &agent,
        &warm.command,
        &slow,
        Duration::from_millis(1500),
        async || {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let t = Instant::now();
            agent.models(&warm.command, AcpAgent::Claude).await.unwrap();
            blocked.lock().unwrap().push(("models", t.elapsed()));
            let t = Instant::now();
            agent.reset("some-other-chat").await;
            blocked.lock().unwrap().push(("reset", t.elapsed()));
        },
    )
    .await;
    println!(
        "warm agent: returned {took:?} after Stop; concurrent calls {blocked:?}; reply {reply:?}"
    );
    assert!(reply.stopped && reply.text.is_empty(), "{reply:?}");
    assert!(took < Duration::from_secs(1), "Stop took {took:?}");
    for (what, t) in blocked.lock().unwrap().iter() {
        assert!(*t < Duration::from_millis(500), "{what} blocked for {t:?}");
    }
    drop(agent);
    let wire = warm.wire();
    assert!(
        wire.sent("session/prompt").is_empty(),
        "a prompt reached the agent"
    );
    assert_eq!(
        wire.sent("session/new").len(),
        1,
        "only `models` opened a session; the stopped chat never did"
    );

    // Cold agent: Stop before the process was ever started; no process may appear.
    let cold = Tapped::new(claude);
    let agent = Agent::new(workspace.path().to_path_buf());
    let (took, reply) = stop_during_schema_read(
        &agent,
        &cold.command,
        &slow,
        Duration::from_millis(1500),
        async || {},
    )
    .await;
    println!("cold agent: returned {took:?} after Stop; reply {reply:?}");
    assert!(reply.stopped && reply.text.is_empty(), "{reply:?}");
    assert!(took < Duration::from_secs(1), "Stop took {took:?}");
    assert!(
        !cold.log.exists(),
        "the agent was started for a stopped turn"
    );

    slow.finish().await;
}

// --- the OpenAI path's schema cache ---

/// A minimal OpenAI-compatible server: records each request body, always streams "ok".
struct FakeOpenAi {
    base_url: String,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl FakeOpenAi {
    async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let bodies = Arc::<Mutex<Vec<Value>>>::default();
        let seen = bodies.clone();
        let base_url = format!(
            "http://127.0.0.1:{}/v1",
            listener.local_addr().unwrap().port()
        );
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, seen.clone()));
            }
        });
        Self { base_url, bodies }
    }

    /// The system prompt of request `n`.
    fn system_of(&self, n: usize) -> String {
        let bodies = self.bodies.lock().unwrap();
        assert_eq!(bodies[n]["messages"][0]["role"], "system");
        bodies[n]["messages"][0]["content"].as_str().unwrap().into()
    }
}

async fn answer(mut stream: TcpStream, bodies: Arc<Mutex<Vec<Value>>>) {
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head_end, length) = loop {
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "client hung up mid-request");
        request.extend_from_slice(&chunk[..n]);
        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |v| v.trim().parse().unwrap());
            break (end + 4, length);
        }
    };
    while request.len() < head_end + length {
        let n = stream.read(&mut chunk).await.unwrap();
        request.extend_from_slice(&chunk[..n]);
    }
    bodies
        .lock()
        .unwrap()
        .push(serde_json::from_slice(&request[head_end..head_end + length]).unwrap());
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
    );
    stream.write_all(response.as_bytes()).await.unwrap();
    let _ = stream.shutdown().await;
}

/// One turn of `ai_chat` on the OpenAI provider, as the command runs it: the chat's cached schema
/// or a fresh read (kept for the next turn), the prompt, the request, the answer recorded.
async fn openai_turn(
    session: &Session,
    conn: &Connection,
    chat: &mut Chat,
    settings: &AiSettings,
    message: &str,
) {
    let database = conn.database.clone();
    let history = chat.messages.clone();
    let text = chat.turn_text(message, database.as_deref()).unwrap();
    let schema = match chat.schema(database.as_deref()).map(str::to_owned) {
        Some(schema) => schema,
        None => {
            let schema = session
                .schema_summary(conn, database.as_deref())
                .await
                .unwrap();
            chat.keep_schema(database.clone(), schema.clone());
            schema
        }
    };
    let system = ai::system_prompt(conn.kind, database.as_deref(), &schema);
    let (_sender, mut stop) = watch::channel(false);
    let reply = ai::chat(
        settings,
        None,
        &system,
        &history,
        &text,
        &mut stop,
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(reply.text, "ok");
    chat.record(text, reply.history_text(), database);
}

#[tokio::test]
async fn openai_chat_reuses_the_schema_until_it_expires() {
    if !enabled() {
        return;
    }
    let db = unique("it_ai_ttl");
    let conn = conn(Kind::Mysql, 33306, "root", Some(&db));
    let admin = Session::connect(
        &Connection {
            database: None,
            ..conn.clone()
        },
        Some(PASSWORD),
    )
    .await
    .unwrap();
    let sql = |q: String| {
        let admin = &admin;
        let c = Connection {
            database: None,
            ..conn.clone()
        };
        async move { admin.execute(&c, &q, None).await.unwrap() }
    };
    sql(format!("DROP DATABASE IF EXISTS {db}")).await;
    sql(format!("CREATE DATABASE {db}")).await;
    sql(format!(
        "CREATE TABLE {db}.it_ai_old (id INT, secret_col VARCHAR(40))"
    ))
    .await;
    sql(format!(
        "INSERT INTO {db}.it_ai_old VALUES (1, 'ROW-VALUE-NEVER-IN-PROMPT')"
    ))
    .await;

    let server = FakeOpenAi::start().await;
    let settings = AiSettings {
        base_url: server.base_url.clone(),
        model: "fake".into(),
        ..AiSettings::default()
    };
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let mut chat = Chat::default();

    openai_turn(&session, &conn, &mut chat, &settings, "first").await;
    let first_read = Instant::now();
    sql(format!("CREATE TABLE {db}.it_ai_new (id INT)")).await;
    openai_turn(&session, &conn, &mut chat, &settings, "second").await;

    // The real TTL: nothing seams it, so wait it out.
    tokio::time::sleep(
        (first_read + Duration::from_secs(121)).saturating_duration_since(Instant::now()),
    )
    .await;
    openai_turn(&session, &conn, &mut chat, &settings, "third").await;
    // Dropped before the assertions, so a failing one leaves nothing behind.
    sql(format!("DROP DATABASE {db}")).await;

    let [first, second, third] = [0, 1, 2].map(|n| server.system_of(n));
    assert!(
        first.contains("it_ai_old") && first.contains("secret_col"),
        "{first}"
    );
    assert!(!first.contains("it_ai_new"));
    assert!(
        second.contains("it_ai_old") && !second.contains("it_ai_new"),
        "turn 2 should still use the cached schema: {second}"
    );
    assert!(
        third.contains("it_ai_new") && third.contains("it_ai_old"),
        "turn 3 should have read the schema again: {third}"
    );
    let bodies = server.bodies.lock().unwrap();
    // The follow-ups carry the earlier turns as history: 1 system + 2 per earlier turn + 1.
    let sizes: Vec<usize> = bodies
        .iter()
        .map(|b| b["messages"].as_array().unwrap().len())
        .collect();
    assert_eq!(sizes, [2, 4, 6]);
    assert!(
        !bodies
            .iter()
            .any(|b| b.to_string().contains("ROW-VALUE-NEVER-IN-PROMPT")),
        "a row value reached the model request"
    );
}

// --- keyring failures in save_connection / delete_connection ---

/// An in-memory keyring in which chosen accounts fail, remembering every call made.
#[derive(Default)]
struct Vault {
    broken: Mutex<HashSet<String>>,
    calls: Mutex<Vec<String>>,
    secrets: Mutex<HashMap<String, Vec<u8>>>,
}

fn vault() -> &'static Vault {
    static VAULT: LazyLock<Vault> = LazyLock::new(Vault::default);
    &VAULT
}

struct VaultBuilder;
struct VaultEntry(String);

impl VaultEntry {
    fn call(&self, op: &str) -> keyring::Result<()> {
        vault()
            .calls
            .lock()
            .unwrap()
            .push(format!("{op} {}", self.0));
        if vault().broken.lock().unwrap().contains(&self.0) {
            return Err(keyring::Error::PlatformFailure(
                format!("{op} {} refused", self.0).into(),
            ));
        }
        Ok(())
    }
}

impl CredentialApi for VaultEntry {
    fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
        self.call("set")?;
        vault()
            .secrets
            .lock()
            .unwrap()
            .insert(self.0.clone(), secret.into());
        Ok(())
    }

    fn get_secret(&self) -> keyring::Result<Vec<u8>> {
        self.call("get")?;
        vault()
            .secrets
            .lock()
            .unwrap()
            .get(&self.0)
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn delete_credential(&self) -> keyring::Result<()> {
        self.call("delete")?;
        vault()
            .secrets
            .lock()
            .unwrap()
            .remove(&self.0)
            .map(drop)
            .ok_or(keyring::Error::NoEntry)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl CredentialBuilderApi for VaultBuilder {
    fn build(&self, _: Option<&str>, _: &str, user: &str) -> keyring::Result<Box<Credential>> {
        Ok(Box::new(VaultEntry(user.into())))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// The two keyring steps of `save_connection` and `delete_connection`, which both run before the
/// session and chat are dropped and whose first error is returned afterwards: a failing first
/// account must not stop the second from being tried, and its error is the one reported.
#[test]
fn a_failing_keyring_account_does_not_skip_the_other_nor_the_error() {
    keyring::set_default_credential_builder(Box::new(VaultBuilder) as Box<CredentialBuilder>);
    let secrets = Secrets::new("dbique-audit-ai");
    let id = "c1";
    let (conn, ssh) = (Secrets::conn_account(id), Secrets::ssh_account(id));
    let broken = |accounts: &[&str]| {
        *vault().broken.lock().unwrap() = accounts.iter().map(|a| a.to_string()).collect();
        vault().calls.lock().unwrap().clear();
    };

    // save_connection
    let save = || {
        secrets
            .apply(&conn, Some("pw"))
            .and(secrets.apply(&ssh, Some("ssh-pw")))
    };
    broken(&[&conn]);
    let err = save().unwrap_err().to_string();
    assert!(err.contains(&format!("set {conn} refused")), "{err}");
    assert_eq!(
        *vault().calls.lock().unwrap(),
        [format!("set {conn}"), format!("set {ssh}")]
    );
    assert!(
        vault().secrets.lock().unwrap().contains_key(&ssh),
        "the other secret was still saved"
    );

    broken(&[&conn, &ssh]);
    let err = save().unwrap_err().to_string();
    assert!(
        err.contains(&format!("set {conn} refused")),
        "first error wins: {err}"
    );
    assert_eq!(vault().calls.lock().unwrap().len(), 2);

    // delete_connection
    let delete = || secrets.delete(&conn).and(secrets.delete(&ssh));
    broken(&[&conn]);
    let err = delete().unwrap_err().to_string();
    assert!(err.contains(&format!("delete {conn} refused")), "{err}");
    assert_eq!(
        *vault().calls.lock().unwrap(),
        [format!("delete {conn}"), format!("delete {ssh}")]
    );
    assert!(
        !vault().secrets.lock().unwrap().contains_key(&ssh),
        "the other secret was still removed"
    );

    broken(&[&ssh]);
    let err = delete().unwrap_err().to_string();
    assert!(err.contains(&format!("delete {ssh} refused")), "{err}");
    assert_eq!(vault().calls.lock().unwrap().len(), 2);

    broken(&[]);
    delete().unwrap();
}
