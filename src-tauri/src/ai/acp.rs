//! Minimal Agent Client Protocol client: DBique is the client and talks newline-delimited
//! JSON-RPC 2.0 to a local coding agent (Codex, Claude, Grok, OMP, ...) over its stdio.
//! Only the subset needed for a chat per connection is implemented.

use std::collections::HashMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::future::{Either, select};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, OnceCell, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

use super::{Chunk, Message, Reply, Role, stopped, strip_think};
use crate::error::{AppError, Result};
use crate::store::AcpAgent;

const PROTOCOL_VERSION: u64 = 1;
const GENERATE_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a cancelled or closed turn may take to wind down before the agent is dropped.
const GRACE: Duration = Duration::from_secs(5);
/// How long one message to the agent may take to be written. An agent that stops reading its
/// input fills the pipe, and the write would hold the agent (and every chat on it) for good.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const STDERR_TAIL: usize = 1000;
const METHOD_NOT_FOUND: i64 = -32601;
const AUTH_REQUIRED: i64 = -32000;
/// The Claude Code binary the user installed and signed in with.
const CLAUDE_BIN: &str = if cfg!(windows) {
    "claude.exe"
} else {
    "claude"
};
/// Shell asked for the user's PATH when `$SHELL` is unset; macOS's default shell is zsh.
const FALLBACK_SHELL: &str = if cfg!(target_os = "macos") {
    "/bin/zsh"
} else {
    "/bin/sh"
};
/// Printed around the PATH so banners from the user's shell startup files cannot be mistaken for it.
const PATH_MARK: &str = "__DBIQUE_PATH__";
/// Shell startup files can be slow or wait for input; the PATH is not worth more than this.
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// DBique's own read-only MCP server (`dbique mcp <config dir> <connection id>`), handed to the
/// agent so it can look up schema metadata itself.
#[derive(Debug, Clone)]
pub struct McpServer {
    pub command: PathBuf,
    pub args: Vec<String>,
}

impl McpServer {
    pub fn for_connection(config_dir: &Path, conn_id: &str) -> Result<Self> {
        let command = env::current_exe().map_err(AppError::internal)?;
        Ok(Self {
            command,
            args: vec![
                "mcp".into(),
                config_dir.to_string_lossy().into_owned(),
                conn_id.into(),
            ],
        })
    }

    fn to_json(&self) -> Value {
        json!({ "name": "dbique", "command": self.command, "args": self.args, "env": [] })
    }
}

/// The agent's model picker: its `configOptions` entry of category `model`. OMP,
/// claude-agent-acp and codex-acp all report one at `session/new`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    /// The option's id for `session/set_config_option`.
    #[serde(skip)]
    config_id: String,
    /// What a new session starts with: the agent's own default.
    pub default: String,
    pub options: Vec<ModelOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelOption {
    pub value: String,
    pub name: String,
    pub description: String,
}

impl ModelChoice {
    /// From a `session/new` (or `set_config_option`) result; options may come in groups.
    fn from_session(result: &Value) -> Option<Self> {
        let option = result["configOptions"]
            .as_array()?
            .iter()
            .find(|o| o["category"] == "model" && o["type"] == "select")?;
        let mut options = Vec::new();
        for entry in option["options"].as_array()? {
            let group = entry["options"].as_array();
            for o in group.map_or(std::slice::from_ref(entry), Vec::as_slice) {
                let Some(value) = o["value"].as_str() else {
                    continue;
                };
                options.push(ModelOption {
                    value: value.into(),
                    name: o["name"].as_str().unwrap_or(value).into(),
                    description: o["description"].as_str().unwrap_or_default().into(),
                });
            }
        }
        Some(Self {
            config_id: option["id"].as_str()?.into(),
            default: option["currentValue"].as_str().unwrap_or_default().into(),
            options,
        })
    }

    /// The value to set for the user's pick (`""` is the agent's default), if it is offered.
    fn value_for<'a>(&'a self, pick: &'a str) -> Option<&'a str> {
        let value = if pick.is_empty() { &self.default } else { pick };
        self.options
            .iter()
            .any(|o| o.value == value)
            .then_some(value)
    }
}

/// One long-lived agent process, started on first use and shared by all chats.
pub struct Agent {
    /// Empty DBique-owned directory used as the agent's cwd, so it sees no user files.
    workspace: PathBuf,
    process: Mutex<Option<Process>>,
    /// Set by `restart` while a turn holds the agent: the next request starts a new one.
    restart: AtomicBool,
}

impl Agent {
    pub fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            process: Mutex::new(None),
            restart: AtomicBool::new(false),
        }
    }

    /// Drops a restart-pending agent, so the request about to use `slot` starts a new one.
    fn take_restart(&self, slot: &mut Option<Process>) {
        if self.restart.swap(false, Ordering::Relaxed) {
            *slot = None;
        }
    }

    /// Runs one turn of the chat `key` (a connection id), streaming the answer to `on_chunk`.
    /// Stop cancels the turn, and the reply is then the answer so far. The chat's session stays
    /// open for the next turn. A chat without a session (first turn, or the agent was
    /// restarted) gets the system prompt (`system`, awaited only then, and before the agent
    /// is locked so a slow schema read blocks neither Stop nor other chats) and `history`
    /// first, so context survives, and is switched to `model` (empty: the agent's default)
    /// when the agent offers it. Turns are serialized; the process is (re)started when
    /// missing, dead or reconfigured.
    #[allow(clippy::too_many_arguments)]
    pub async fn chat(
        &self,
        command: &str,
        agent: AcpAgent,
        model: &str,
        key: &str,
        system: impl Future<Output = Result<String>>,
        history: &[Message],
        text: &str,
        mcp: Option<&McpServer>,
        stop: &mut watch::Receiver<bool>,
        on_chunk: &mut (dyn FnMut(Chunk) + Send),
    ) -> Result<Reply> {
        let mut system = pin!(system);
        // Another chat's turn may hold the agent; Stop need not wait for it.
        let Some(slot) = unless_stopped(self.process.lock(), stop).await else {
            return Ok(stopped_reply());
        };
        let known = slot.as_ref().is_some_and(|p| p.sessions.contains_key(key));
        drop(slot);
        let mut prompt = None;
        if !known {
            match unless_stopped(system.as_mut(), stop).await {
                Some(system) => prompt = Some(system?),
                None => return Ok(stopped_reply()),
            }
        }
        let Some(mut slot) = unless_stopped(self.process.lock(), stop).await else {
            return Ok(stopped_reply());
        };
        self.take_restart(&mut slot);
        let deadline = Instant::now() + GENERATE_TIMEOUT;
        let process = running(&mut slot, command, agent, &self.workspace, deadline).await?;
        let result = match process.sessions.get(key) {
            Some(session) => {
                process
                    .rpc
                    .prompt(session, text, deadline, stop, on_chunk)
                    .await
            }
            // Before the session opens, so a session never goes without the system prompt. The
            // session may be gone since the check above (agent restarted): then read it now.
            None => {
                let system = match prompt {
                    Some(system) => system,
                    None => match unless_stopped(system.as_mut(), stop).await {
                        Some(system) => system?,
                        None => return Ok(stopped_reply()),
                    },
                };
                let servers = json!(mcp.into_iter().map(McpServer::to_json).collect::<Vec<_>>());
                match process
                    .open(&self.workspace, servers, model, deadline)
                    .await
                {
                    Ok(session) => {
                        let first = first_turn(&system, history, text, mcp.is_some());
                        first_prompt(
                            &mut process.rpc,
                            &mut process.sessions,
                            key,
                            session,
                            &first,
                            deadline,
                            stop,
                            on_chunk,
                        )
                        .await
                    }
                    Err(e) => Err(e),
                }
            }
        };
        settle(&mut slot, result).await
    }

    /// The models the agent offers, or None when it reports no model option. Starts the agent
    /// if needed and, the first time, opens and closes a session to learn them; no prompt.
    pub async fn models(&self, command: &str, agent: AcpAgent) -> Result<Option<ModelChoice>> {
        let mut slot = self.process.lock().await;
        self.take_restart(&mut slot);
        let deadline = Instant::now() + GENERATE_TIMEOUT;
        let process = running(&mut slot, command, agent, &self.workspace, deadline).await?;
        let result = if let Some(known) = process.model.clone() {
            Ok(known)
        } else {
            match process.open(&self.workspace, json!([]), "", deadline).await {
                Ok(session) => {
                    process.rpc.close_session(&session).await;
                    Ok(process.model.clone().flatten())
                }
                Err(e) => Err(e),
            }
        };
        settle(&mut slot, result).await
    }

    /// Switches the open chats to `model` (empty: the agent's default); new chats pick it up
    /// from the settings. Nothing to do while no agent runs.
    pub async fn set_model(&self, model: &str) -> Result<()> {
        let mut slot = self.process.lock().await;
        let deadline = Instant::now() + GENERATE_TIMEOUT;
        let Some(process) = slot.as_mut() else {
            return Ok(());
        };
        let Some(Some(choice)) = process.model.clone() else {
            return Ok(());
        };
        let Some(value) = choice.value_for(model) else {
            return Ok(());
        };
        let mut result = Ok(());
        for session in process.sessions.values() {
            result = process
                .rpc
                .set_config_option(session, &choice.config_id, value, deadline)
                .await;
            if result.is_err() {
                break;
            }
        }
        settle(&mut slot, result).await
    }

    /// Forgets the chat `key`: closes its session so the next turn starts fresh. An agent that
    /// did not answer the close in time is out of sync, so it goes too.
    pub async fn reset(&self, key: &str) {
        let mut slot = self.process.lock().await;
        if let Some(process) = slot.as_mut()
            && let Some(session) = process.sessions.remove(key)
        {
            process.rpc.close_session(&session).await;
            if process.rpc.broken {
                *slot = None;
            }
        }
    }

    /// Starts a separate, throwaway agent and opens one session without prompting: checks the
    /// command, the protocol and the sign-in without spending tokens.
    pub async fn test(&self, command: &str, agent: AcpAgent) -> Result<String> {
        let deadline = Instant::now() + GENERATE_TIMEOUT;
        let mut process = Process::start(command, agent, &self.workspace, deadline).await?;
        let result = process.rpc.check(&self.workspace, deadline).await;
        if process.rpc.broken {
            let tail = process.stderr_tail().await;
            return result.map_err(|e| with_tail(e, &tail));
        }
        result
    }

    /// Stops the agent so changed settings apply; its sessions go with it, and the next turn
    /// of each chat catches the new agent up from the chat history. A busy agent is left to
    /// finish its turn; `chat` replaces it on the next request if the command changed.
    pub fn stop(&self) {
        if let Ok(mut slot) = self.process.try_lock() {
            *slot = None;
        }
    }

    /// Ends the agent process so the next request starts a new one, which picks up an agent
    /// the user updated meanwhile (and frees its executable for the update on Windows). Other
    /// chats carry on from their history, as after `stop`. A busy agent finishes its turn
    /// first; the request after it starts the new one.
    pub fn restart(&self) {
        match self.process.try_lock() {
            Ok(mut slot) => *slot = None,
            Err(_) => self.restart.store(true, Ordering::Relaxed),
        }
    }

    /// The running agent's name and version as it reported them; None when none runs (or one
    /// is busy answering).
    pub fn info(&self) -> Option<String> {
        let slot = self.process.try_lock().ok()?;
        slot.as_ref().map(|p| p.rpc.agent_info.clone())
    }
}

/// What `work` returns, or None when the user pressed Stop first.
async fn unless_stopped<T>(
    work: impl Future<Output = T>,
    stop: &mut watch::Receiver<bool>,
) -> Option<T> {
    match select(pin!(work), pin!(stopped(stop))).await {
        Either::Left((done, _)) => Some(done),
        Either::Right(_) => None,
    }
}

fn stopped_reply() -> Reply {
    Reply {
        text: String::new(),
        stopped: true,
    }
}

/// The agent for `command`, (re)started when missing, dead or reconfigured.
async fn running<'a>(
    slot: &'a mut Option<Process>,
    command: &str,
    agent: AcpAgent,
    workspace: &Path,
    deadline: Instant,
) -> Result<&'a mut Process> {
    if let Some(p) = slot.as_mut()
        && (p.command != command || p.agent != agent || !matches!(p.child.try_wait(), Ok(None)))
    {
        *slot = None;
    }
    let process = match slot.take() {
        Some(p) => p,
        None => Process::start(command, agent, workspace, deadline).await?,
    };
    Ok(slot.insert(process))
}

/// Drops an agent whose stream broke (the next request starts a new one), adding its last
/// words to the error.
async fn settle<T>(slot: &mut Option<Process>, result: Result<T>) -> Result<T> {
    if let Some(process) = slot.as_mut()
        && process.rpc.broken
    {
        let tail = process.stderr_tail().await;
        *slot = None;
        return result.map_err(|e| with_tail(e, &tail));
    }
    result
}

/// Runs the first turn of a new session `session` for chat `key`. The session is kept for the
/// next turn, except when the turn fails: the caller does not record a failed turn, so the next
/// one starts over with the system prompt, and an agent that may have half taken this one in
/// must not carry it along. The failed session is closed, not left in the agent.
#[allow(clippy::too_many_arguments)]
async fn first_prompt<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    rpc: &mut Rpc<R, W>,
    sessions: &mut HashMap<String, String>,
    key: &str,
    session: String,
    first: &str,
    deadline: Instant,
    stop: &mut watch::Receiver<bool>,
    on_chunk: &mut (dyn FnMut(Chunk) + Send),
) -> Result<Reply> {
    let result = rpc.prompt(&session, first, deadline, stop, on_chunk).await;
    if result.is_ok() {
        sessions.insert(key.to_string(), session);
    } else {
        rpc.close_session(&session).await;
    }
    result
}

/// The first prompt of a session: instructions, the chat so far (when an earlier session was
/// lost), then the user's message.
fn first_turn(system: &str, history: &[Message], text: &str, mcp: bool) -> String {
    let tools = if mcp {
        "Look up schema details with the dbique MCP tools when you need them; they return \
         metadata only. Do not use any other tools, read files or run commands."
    } else {
        "Do not use tools, read files or run commands: answer from the information above only."
    };
    let mut prompt = format!("{system}{tools}\n\n");
    if !history.is_empty() {
        prompt.push_str("Conversation so far:\n");
        for m in history {
            let who = match m.role {
                Role::User => "User",
                Role::Assistant => "Assistant",
            };
            prompt.push_str(&format!("{who}: {}\n\n", m.text));
        }
    }
    prompt.push_str(&format!("User: {text}"));
    prompt
}

struct Process {
    command: String,
    agent: AcpAgent,
    /// `kill_on_drop`; agents also exit on stdin EOF, which covers `npx`/`cmd.exe` wrappers.
    child: Child,
    rpc: Rpc<ChildStdout, ChildStdin>,
    /// Open session per chat key; they die with the process.
    sessions: HashMap<String, String>,
    /// The model option its sessions report; None until a session has opened.
    model: Option<Option<ModelChoice>>,
    tail: Arc<std::sync::Mutex<Vec<u8>>>,
    tail_task: JoinHandle<()>,
}

impl Process {
    async fn start(
        command: &str,
        agent: AcpAgent,
        workspace: &Path,
        deadline: Instant,
    ) -> Result<Self> {
        let argv = split_command(command)?;
        let Some((program, args)) = argv.split_first() else {
            return Err(AppError::Invalid("Agent command is required".into()));
        };
        std::fs::create_dir_all(workspace)
            .map_err(|e| AppError::Ai(format!("Could not create the AI agent workspace: {e}")))?;
        let path = agent_path().await;
        // Command searches PATH for `.exe` only, so resolve shims like `npx.cmd` ourselves.
        let resolved = if program.contains(std::path::is_separator) {
            None
        } else {
            find_program(program, path.as_deref())
        };
        let mut cmd = Command::new(resolved.unwrap_or_else(|| program.into()));
        cmd.args(args)
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(path) = &path {
            cmd.env("PATH", path);
        }
        // claude-agent-acp runs this binary instead of the copy bundled with its SDK, so the
        // user's own Claude Code and sign-in are used.
        if agent == AcpAgent::Claude
            && env::var_os("CLAUDE_CODE_EXECUTABLE").is_none()
            && let Some(claude) = find_program(CLAUDE_BIN, path.as_deref())
        {
            cmd.env("CLAUDE_CODE_EXECUTABLE", claude);
        }
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::Ai(format!("Could not start the AI agent `{program}`: {e}")))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(AppError::Internal("AI agent stdio is not piped".into()));
        };
        let tail = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut process = Self {
            command: command.to_string(),
            agent,
            child,
            rpc: Rpc::new(stdout, stdin),
            sessions: HashMap::new(),
            model: None,
            tail: tail.clone(),
            tail_task: tokio::spawn(keep_tail(stderr, tail)),
        };
        if let Err(e) = process.rpc.initialize(deadline).await {
            return Err(with_tail(e, &process.stderr_tail().await));
        }
        Ok(process)
    }

    /// Opens a session and switches it to `model` (empty: the agent's default) when the agent
    /// offers that model and does not start with it.
    async fn open(
        &mut self,
        cwd: &Path,
        mcp_servers: Value,
        model: &str,
        deadline: Instant,
    ) -> Result<String> {
        let (session, choice) = self
            .rpc
            .open_session(cwd, mcp_servers, model, self.agent, deadline)
            .await?;
        self.model = Some(choice);
        Ok(session)
    }

    async fn stderr_tail(&mut self) -> String {
        // A dying agent may still be flushing its last words.
        let _ = timeout(Duration::from_secs(1), &mut self.tail_task).await;
        self.tail
            .lock()
            .map(|t| String::from_utf8_lossy(&t).trim().to_string())
            .unwrap_or_default()
    }
}

/// Keeps the last `STDERR_TAIL` bytes of the agent's stderr for error messages.
async fn keep_tail(mut stderr: ChildStderr, tail: Arc<std::sync::Mutex<Vec<u8>>>) {
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = stderr.read(&mut chunk).await {
        let Ok(mut buf) = tail.lock() else { return };
        buf.extend_from_slice(&chunk[..n]);
        let excess = buf.len().saturating_sub(STDERR_TAIL);
        buf.drain(..excess);
    }
}

fn with_tail(e: AppError, tail: &str) -> AppError {
    match e {
        AppError::Ai(message) if !tail.is_empty() => {
            AppError::Ai(format!("{message}\nAgent output:\n{tail}"))
        }
        e => e,
    }
}

/// The PATH to find and run the agent with. An app started from the macOS Dock or a Linux launcher
/// gets a bare PATH without Homebrew, nvm or `~/.local/bin`, where `npx` and `claude` live, so
/// the login shell's PATH (asked once) goes first and the inherited one after it.
async fn agent_path() -> Option<OsString> {
    let current = env::var_os("PATH");
    if cfg!(windows) {
        return current;
    }
    static LOGIN: OnceCell<Option<OsString>> = OnceCell::const_new();
    let Some(login) = LOGIN.get_or_init(login_shell_path).await else {
        return current;
    };
    let inherited = current.iter().flat_map(|p| env::split_paths(p));
    env::join_paths(env::split_paths(login).chain(inherited)).ok()
}

/// `$PATH` as an interactive login shell sees it, which is where `.zprofile`, `.zshrc` and
/// `.bashrc` put Homebrew and version managers. None when the shell fails or takes too long.
async fn login_shell_path() -> Option<OsString> {
    let shell = env::var_os("SHELL").unwrap_or_else(|| FALLBACK_SHELL.into());
    let script = format!("printf '{PATH_MARK}%s{PATH_MARK}' \"$PATH\"");
    let output = Command::new(shell)
        .args(["-ilc", &script])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(LOGIN_SHELL_TIMEOUT, output).await.ok()?.ok()?;
    marked_path(&String::from_utf8_lossy(&output.stdout)).map(OsString::from)
}

/// The text between the two `PATH_MARK`s, if there is any.
fn marked_path(output: &str) -> Option<&str> {
    let (_, rest) = output.split_once(PATH_MARK)?;
    let (path, _) = rest.split_once(PATH_MARK)?;
    (!path.is_empty()).then_some(path)
}

/// Finds `name` on `path`. On Windows, names without an extension are tried with each
/// PATHEXT extension, which is how `npx` resolves to `npx.cmd`.
fn find_program(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let exts: Vec<String> = match env::var("PATHEXT") {
        Ok(exts) if cfg!(windows) && Path::new(name).extension().is_none() => {
            exts.split(';').map(str::to_owned).collect()
        }
        _ => vec![String::new()],
    };
    env::split_paths(path?).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|path| path.is_file())
    })
}

/// Splits a command line on whitespace; "double" or 'single' quotes group words.
/// Backslashes are literal so Windows paths need no escaping.
pub fn split_command(line: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut quote = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_arg = true;
            }
            None if c.is_whitespace() => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            None => {
                current.push(c);
                in_arg = true;
            }
        }
    }
    if quote.is_some() {
        return Err(AppError::Invalid(
            "Agent command has an unterminated quote".into(),
        ));
    }
    if in_arg {
        args.push(current);
    }
    Ok(args)
}

/// JSON-RPC connection to an agent, generic over the transport so tests can fake the agent.
struct Rpc<R, W> {
    reader: BufReader<R>,
    writer: W,
    /// Survives cancelled reads so a partially received line is never lost.
    line: Vec<u8>,
    next_id: u64,
    auth_methods: Vec<String>,
    can_close: bool,
    /// Name and version from `agentInfo`, for `check`.
    agent_info: String,
    /// Session whose `agent_message_chunk`s are collected into `reply` (the current turn's).
    session: String,
    reply: String,
    /// The stream is out of sync or closed; the owner must drop this connection.
    broken: bool,
    /// The current turn was cancelled; permission requests still coming get `cancelled`.
    cancelling: bool,
    /// Limit of one message write; a field so tests can shorten it.
    write_timeout: Duration,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Rpc<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            line: Vec::new(),
            next_id: 0,
            auth_methods: Vec::new(),
            can_close: false,
            agent_info: String::new(),
            session: String::new(),
            reply: String::new(),
            broken: false,
            cancelling: false,
            write_timeout: WRITE_TIMEOUT,
        }
    }

    async fn initialize(&mut self, deadline: Instant) -> Result<()> {
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            // DBique lends the agent no file system or terminal.
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
            },
            "clientInfo": { "name": "dbique", "title": "DBique", "version": env!("CARGO_PKG_VERSION") },
        });
        let init = self.call("initialize", params, deadline).await?;
        if init["protocolVersion"] != PROTOCOL_VERSION {
            self.broken = true;
            return Err(AppError::Ai(format!(
                "AI agent speaks ACP version {}, DBique supports {PROTOCOL_VERSION}",
                init["protocolVersion"]
            )));
        }
        self.auth_methods = init["authMethods"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["name"].as_str().map(str::to_owned))
            .collect();
        self.can_close = !init["agentCapabilities"]["sessionCapabilities"]["close"].is_null();
        let info = &init["agentInfo"];
        let name = info["title"].as_str().or(info["name"].as_str());
        self.agent_info = match (name, info["version"].as_str()) {
            (Some(name), Some(version)) => format!("{name} {version}"),
            (Some(name), None) => name.to_string(),
            _ => "The AI agent".into(),
        };
        Ok(())
    }

    /// Opens a session; also returns the model option the agent reports for it, if any.
    async fn new_session(
        &mut self,
        cwd: &Path,
        mcp_servers: Value,
        deadline: Instant,
    ) -> Result<(String, Option<ModelChoice>)> {
        let (session, created) = self.create_session(cwd, mcp_servers, deadline).await?;
        Ok((session, ModelChoice::from_session(&created)))
    }

    /// Opens a session and switches it to `model` (empty: the agent's default) when the agent
    /// offers that model and does not start with it. A session that cannot be switched is
    /// closed again, not left in the agent. Also returns the model option the agent reports.
    async fn open_session(
        &mut self,
        cwd: &Path,
        mcp_servers: Value,
        model: &str,
        agent: AcpAgent,
        deadline: Instant,
    ) -> Result<(String, Option<ModelChoice>)> {
        let (session, created) = self.create_session(cwd, mcp_servers, deadline).await?;
        let choice = ModelChoice::from_session(&created);
        if let Some(choice) = &choice
            && let Some(value) = choice.value_for(model)
            && value != choice.default
            && let Err(e) = self
                .set_config_option(&session, &choice.config_id, value, deadline)
                .await
        {
            self.close_session(&session).await;
            return Err(e);
        }
        // claude-agent-acp has no built-in tools to restrict, and its plan mode would get its
        // MCP calls refused; every other agent is only asked to be read-only, best effort.
        if agent != AcpAgent::Claude
            && let Some(mode) = read_only_mode(&created)
        {
            let _ = self.set_mode(&session, mode, deadline).await;
        }
        Ok((session, choice))
    }

    /// `session/new`: the session id and the agent's whole result.
    async fn create_session(
        &mut self,
        cwd: &Path,
        mcp_servers: Value,
        deadline: Instant,
    ) -> Result<(String, Value)> {
        let params = json!({
            "cwd": cwd,
            "mcpServers": mcp_servers,
            // claude-agent-acp then exposes no built-in tools, only MCP ones; others ignore it.
            "_meta": { "disableBuiltInTools": true },
        });
        let created = self.call("session/new", params, deadline).await?;
        let Some(session_id) = created["sessionId"].as_str() else {
            return Err(AppError::Ai("AI agent did not return a session id".into()));
        };
        Ok((session_id.to_string(), created))
    }

    async fn set_config_option(
        &mut self,
        session: &str,
        config_id: &str,
        value: &str,
        deadline: Instant,
    ) -> Result<()> {
        let params = json!({ "sessionId": session, "configId": config_id, "value": value });
        self.call("session/set_config_option", params, deadline)
            .await
            .map(drop)
    }

    async fn set_mode(&mut self, session: &str, mode: &str, deadline: Instant) -> Result<()> {
        let params = json!({ "sessionId": session, "modeId": mode });
        self.call("session/set_mode", params, deadline)
            .await
            .map(drop)
    }

    async fn close_session(&mut self, session: &str) {
        if self.can_close && !self.broken {
            // Agents may keep a model process per session; failing to close is not fatal.
            let close = json!({ "sessionId": session });
            let _ = self
                .call("session/close", close, Instant::now() + GRACE)
                .await;
        }
    }

    /// Agents ask for sign-in at `session/new`, so a session that opens proves the agent works.
    async fn check(&mut self, cwd: &Path, deadline: Instant) -> Result<String> {
        let (session, _) = self.new_session(cwd, json!([]), deadline).await?;
        self.close_session(&session).await;
        Ok(format!("{} is ready", self.agent_info))
    }

    /// Runs one prompt turn in `session`, streaming the answer to `on_chunk`. Stop, or the
    /// deadline, sends `session/cancel` and lets the turn wind down; a stopped turn's reply is
    /// the answer so far.
    async fn prompt(
        &mut self,
        session: &str,
        text: &str,
        deadline: Instant,
        stop: &mut watch::Receiver<bool>,
        on_chunk: &mut (dyn FnMut(Chunk) + Send),
    ) -> Result<Reply> {
        enum Event {
            Message(Result<Value>),
            Stop,
            Late,
        }
        self.session = session.to_string();
        self.reply.clear();
        self.cancelling = false;
        let request = self.request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
        );
        // The write can block on an agent that does not read: Stop and the deadline apply to it
        // too. A write cut off half way leaves the stream out of sync.
        let id = match cut_in(request, deadline, stop).await {
            Ok(id) => id?,
            Err(Cut::Stopped) => {
                self.broken = true;
                return Ok(Reply {
                    text: String::new(),
                    stopped: true,
                });
            }
            Err(Cut::Late) => {
                self.broken = true;
                return Err(deadline_error());
            }
        };
        // Once `session/cancel` went out: whether the user asked for it, and until when the turn
        // may wind down. Waiting for its end keeps late messages out of the next turn.
        let mut cancel: Option<(bool, Instant)> = None;
        let outcome = loop {
            let end = cancel.map_or(deadline, |(_, until)| until);
            let event = {
                // Reads are cancel-safe: a partly read line stays in `self.line`.
                let read = pin!(self.next_message());
                let user = pin!(async {
                    match cancel {
                        None => stopped(stop).await,
                        Some(_) => std::future::pending().await,
                    }
                });
                match timeout_at(end, select(read, user)).await {
                    Ok(Either::Left((msg, _))) => Event::Message(msg),
                    Ok(Either::Right(_)) => Event::Stop,
                    Err(_) => Event::Late,
                }
            };
            let by_user = match event {
                Event::Message(msg) => match self.handle(msg?, id, on_chunk).await.transpose() {
                    Some(outcome) => break outcome,
                    None => continue,
                },
                Event::Stop => true,
                Event::Late if cancel.is_none() => false,
                Event::Late => {
                    self.broken = true;
                    // The outcome of a cancelled turn is not looked at.
                    break Ok(Value::Null);
                }
            };
            cancel = Some((by_user, Instant::now() + GRACE));
            self.cancelling = true;
            let sent = timeout(
                GRACE,
                self.notify("session/cancel", json!({ "sessionId": session })),
            )
            .await;
            if !matches!(sent, Ok(Ok(()))) {
                // The agent takes no more input: nothing is left to wait for, and the
                // connection is dropped by the owner.
                self.broken = true;
                break Ok(Value::Null);
            }
        };
        match cancel {
            // Whatever the agent made of the cancel, the user gets what came so far.
            Some((true, _)) => {
                return Ok(Reply {
                    text: strip_think(&self.reply),
                    stopped: true,
                });
            }
            Some((false, _)) => return Err(deadline_error()),
            None => {}
        }
        let reason = outcome?["stopReason"].as_str().unwrap_or("").to_string();
        if reason == "refusal" {
            return Err(AppError::Ai("AI agent refused the request".into()));
        }
        let answer = strip_think(&self.reply);
        if answer.is_empty() {
            return Err(AppError::Ai(format!(
                "AI agent returned an empty answer (stop reason: {reason})"
            )));
        }
        Ok(Reply {
            text: answer,
            stopped: false,
        })
    }

    async fn call(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        let exchange = async {
            let id = self.request(method, params).await?;
            self.wait(id).await
        };
        match timeout_at(deadline, exchange).await {
            Ok(result) => result,
            Err(_) => {
                self.broken = true;
                Err(AppError::Ai(format!(
                    "AI agent did not answer {method} in time"
                )))
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        Ok(id)
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    /// Reads until the response to `id`, serving agent requests and notifications meanwhile.
    async fn wait(&mut self, id: u64) -> Result<Value> {
        loop {
            let msg = self.next_message().await?;
            if let Some(result) = self.handle(msg, id, &mut |_: Chunk| {}).await? {
                return Ok(result);
            }
        }
    }

    /// Serves one message from the agent; returns the result when it is the response to `id`.
    async fn handle(
        &mut self,
        mut msg: Value,
        id: u64,
        on_chunk: &mut (dyn FnMut(Chunk) + Send),
    ) -> Result<Option<Value>> {
        match (msg["method"].as_str(), msg.get("id")) {
            (Some(method), Some(request_id)) => {
                self.answer(request_id.clone(), method, &msg["params"])
                    .await?;
            }
            (Some(method), None) => {
                if let Some(chunk) = self.on_notification(method, &msg["params"]) {
                    on_chunk(chunk);
                }
            }
            (None, Some(reply_id)) if *reply_id == id => {
                if !msg["error"].is_null() {
                    return Err(self.rpc_error(&msg["error"]));
                }
                return Ok(Some(msg["result"].take()));
            }
            // Late replies to requests abandoned by a timeout.
            _ => {}
        }
        Ok(None)
    }

    async fn answer(&mut self, id: Value, method: &str, params: &Value) -> Result<()> {
        let reply = if method == "session/request_permission" {
            // ACP asks clients to answer what a cancelled turn still asks with `cancelled`.
            let outcome = if self.cancelling {
                json!({ "outcome": "cancelled" })
            } else {
                reject(params)
            };
            json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } })
        } else {
            // fs/*, terminal/* and anything else: DBique offers agents no client services.
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": METHOD_NOT_FOUND, "message": format!("{method} is not supported") },
            })
        };
        self.send(reply).await
    }

    /// Collects the current turn's answer; returns what the panel should see of it.
    fn on_notification(&mut self, method: &str, params: &Value) -> Option<Chunk> {
        if method != "session/update" || params["sessionId"] != self.session {
            return None;
        }
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let text = update["content"]["text"].as_str()?;
                self.reply.push_str(text);
                Some(Chunk::Text { text: text.into() })
            }
            // Text before a tool call is preamble ("Let me check..."); the answer follows it.
            Some("tool_call") => {
                self.reply.clear();
                Some(Chunk::Clear)
            }
            _ => None,
        }
    }

    fn rpc_error(&self, error: &Value) -> AppError {
        let message = error["message"].as_str().unwrap_or("unknown error");
        let message = message.trim_end_matches('.');
        if error["code"] == AUTH_REQUIRED {
            let methods = if self.auth_methods.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.auth_methods.join(", "))
            };
            return AppError::Ai(format!(
                "The AI agent requires sign-in{methods}: {message}. Sign in with the agent's \
                 own CLI in a terminal first (e.g. `claude` then /login, `codex login`, `grok` \
                 or `omp`), then try again."
            ));
        }
        AppError::Ai(format!("AI agent error: {message}"))
    }

    async fn send(&mut self, msg: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&msg).map_err(AppError::internal)?;
        bytes.push(b'\n');
        let limit = self.write_timeout;
        let write = async {
            self.writer.write_all(&bytes).await?;
            self.writer.flush().await
        };
        let written = match timeout(limit, write).await {
            Ok(written) => written,
            Err(_) => Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "it stopped reading its input",
            )),
        };
        written.map_err(|e| self.broke(format!("Lost connection to the AI agent: {e}")))
    }

    async fn next_message(&mut self) -> Result<Value> {
        loop {
            let n = self
                .reader
                .read_until(b'\n', &mut self.line)
                .await
                .map_err(|e| self.broke(format!("Lost connection to the AI agent: {e}")))?;
            if n == 0 {
                return Err(self.broke("The AI agent exited unexpectedly".into()));
            }
            if self.line.last() != Some(&b'\n') {
                continue;
            }
            let msg = serde_json::from_slice::<Value>(&self.line);
            self.line.clear();
            // Some agents print banners to stdout; only JSON-RPC objects matter.
            if let Ok(msg @ Value::Object(_)) = msg {
                return Ok(msg);
            }
        }
    }

    fn broke(&mut self, message: String) -> AppError {
        self.broken = true;
        AppError::Ai(message)
    }
}

enum Cut {
    Stopped,
    Late,
}

/// `work`, unless the user presses Stop or `until` passes first.
async fn cut_in<T>(
    work: impl Future<Output = T>,
    until: Instant,
    stop: &mut watch::Receiver<bool>,
) -> std::result::Result<T, Cut> {
    match timeout_at(until, unless_stopped(work, stop)).await {
        Ok(Some(done)) => Ok(done),
        Ok(None) => Err(Cut::Stopped),
        Err(_) => Err(Cut::Late),
    }
}

fn deadline_error() -> AppError {
    AppError::Ai(format!(
        "AI agent did not answer within {} seconds",
        GENERATE_TIMEOUT.as_secs()
    ))
}

/// Picks a reject option so the agent never runs tools on the user's machine through DBique.
fn reject(params: &Value) -> Value {
    let options = params["options"].as_array().map_or(&[][..], Vec::as_slice);
    let option = ["reject_once", "reject_always"]
        .iter()
        .find_map(|kind| options.iter().find(|o| o["kind"] == *kind));
    match option.map(|o| &o["optionId"]) {
        Some(id) if !id.is_null() => json!({ "outcome": "selected", "optionId": id }),
        _ => json!({ "outcome": "cancelled" }),
    }
}

/// The id of a read-only or plan-style mode among the `modes` a `session/new` result
/// advertises, safest first. Only claude-agent-acp honours `disableBuiltInTools`, so this is
/// the one other lever DBique has over an agent's own tools.
fn read_only_mode(created: &Value) -> Option<&str> {
    let modes = created["modes"]["availableModes"].as_array()?;
    ["read-only", "readonly", "plan"].iter().find_map(|want| {
        modes
            .iter()
            .filter_map(|m| m["id"].as_str())
            .find(|id| id.eq_ignore_ascii_case(want))
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{DuplexStream, Lines, ReadHalf, WriteHalf, duplex, split};

    use super::*;

    type FakeRpc = Rpc<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;

    /// The agent end of the pipe, driven by each test's script.
    struct FakeAgent {
        lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
        out: WriteHalf<DuplexStream>,
    }

    impl FakeAgent {
        async fn recv(&mut self) -> Value {
            let line = self.lines.next_line().await.unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        }

        async fn send(&mut self, msg: Value) {
            let line = format!("{msg}\n");
            self.out.write_all(line.as_bytes()).await.unwrap();
        }

        async fn reply(&mut self, request: &Value, result: Value) {
            self.send(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }))
                .await;
        }

        async fn update(&mut self, session: &str, update: Value) {
            let params = json!({ "sessionId": session, "update": update });
            self.send(json!({ "jsonrpc": "2.0", "method": "session/update", "params": params }))
                .await;
        }

        async fn chunk(&mut self, session: &str, text: &str) {
            let update = json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": text },
            });
            self.update(session, update).await;
        }

        /// Answers `initialize` and `session/new` after checking what the client sent.
        async fn handshake(&mut self, init: Value) -> Value {
            let req = self.recv().await;
            assert_eq!(req["method"], "initialize");
            assert_eq!(req["params"]["protocolVersion"], 1);
            assert_eq!(
                req["params"]["clientCapabilities"],
                json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false })
            );
            self.reply(&req, init).await;
            let req = self.recv().await;
            assert_eq!(req["method"], "session/new");
            assert_eq!(req["params"]["mcpServers"], json!([]));
            assert_eq!(req["params"]["cwd"], "/work");
            req
        }
    }

    fn pair() -> (FakeRpc, FakeAgent) {
        let (client, agent) = duplex(64 * 1024);
        let (client_read, client_write) = split(client);
        let (agent_read, agent_write) = split(agent);
        let fake = FakeAgent {
            lines: BufReader::new(agent_read).lines(),
            out: agent_write,
        };
        (Rpc::new(client_read, client_write), fake)
    }

    fn deadline(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    /// A turn nobody stops; the streamed chunks go to `chunks`.
    async fn ask(
        rpc: &mut FakeRpc,
        session: &str,
        text: &str,
        deadline: Instant,
        chunks: &mut Vec<Chunk>,
    ) -> Result<String> {
        let (_sender, mut stop) = watch::channel(false);
        let mut sink = |chunk: Chunk| chunks.push(chunk);
        let reply = rpc
            .prompt(session, text, deadline, &mut stop, &mut sink)
            .await?;
        assert!(!reply.stopped);
        Ok(reply.text)
    }

    async fn generate(
        rpc: &mut FakeRpc,
        deadline: Instant,
        chunks: &mut Vec<Chunk>,
    ) -> Result<String> {
        rpc.initialize(deadline).await?;
        let (session, _) = rpc
            .new_session(Path::new("/work"), json!([]), deadline)
            .await?;
        ask(rpc, &session, "count users", deadline, chunks).await
    }

    #[tokio::test]
    async fn chats_in_one_session_and_refuses_tools() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let init = json!({
                "protocolVersion": 1,
                "agentCapabilities": { "sessionCapabilities": { "close": {} } },
                "authMethods": [],
            });
            let req = agent.handshake(init).await;
            agent.reply(&req, json!({ "sessionId": "s1" })).await;

            let prompt = agent.recv().await;
            assert_eq!(prompt["method"], "session/prompt");
            assert_eq!(prompt["params"]["sessionId"], "s1");
            assert_eq!(prompt["params"]["prompt"][0]["text"], "count users");

            agent.chunk("s1", "Let me look at the schema.").await;
            agent
                .update(
                    "s1",
                    json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read" }),
                )
                .await;
            let options = json!([
                { "optionId": "yes", "name": "Allow", "kind": "allow_once" },
                { "optionId": "never", "name": "Reject always", "kind": "reject_always" },
                { "optionId": "no", "name": "Reject", "kind": "reject_once" },
            ]);
            let params = json!({ "sessionId": "s1", "toolCall": { "toolCallId": "t1" }, "options": options });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": 100, "method": "session/request_permission", "params": params }))
                .await;
            let answer = agent.recv().await;
            assert_eq!(answer["id"], 100);
            assert_eq!(
                answer["result"]["outcome"],
                json!({ "outcome": "selected", "optionId": "no" })
            );

            let params = json!({ "sessionId": "s1", "toolCall": { "toolCallId": "t2" }, "options": [
                { "optionId": "yes", "name": "Allow", "kind": "allow_once" },
            ] });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": "p2", "method": "session/request_permission", "params": params }))
                .await;
            let answer = agent.recv().await;
            assert_eq!(answer["id"], "p2");
            assert_eq!(
                answer["result"]["outcome"],
                json!({ "outcome": "cancelled" })
            );

            let params = json!({ "sessionId": "s1", "path": "/etc/passwd" });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": 101, "method": "fs/read_text_file", "params": params }))
                .await;
            let answer = agent.recv().await;
            assert_eq!(answer["id"], 101);
            assert_eq!(answer["error"]["code"], METHOD_NOT_FOUND);
            assert!(answer.get("result").is_none());

            agent.chunk("s0", "SELECT 'other session';").await;
            agent.chunk("s1", "```sql\nSELECT COUNT(*)").await;
            agent.chunk("s1", " FROM users;\n```").await;
            agent
                .reply(&prompt, json!({ "stopReason": "end_turn" }))
                .await;

            // The follow-up goes to the same session, as typed: no new session, no close.
            let prompt = agent.recv().await;
            assert_eq!(prompt["method"], "session/prompt");
            assert_eq!(prompt["params"]["sessionId"], "s1");
            assert_eq!(prompt["params"]["prompt"][0]["text"], "only active ones");
            agent.chunk("s1", "Add a filter:\n```sql\n…\n```").await;
            agent
                .reply(&prompt, json!({ "stopReason": "end_turn" }))
                .await;
        };
        let mut chunks = Vec::new();
        let client = async {
            let first = generate(&mut rpc, deadline(5000), &mut chunks).await?;
            let second = ask(
                &mut rpc,
                "s1",
                "only active ones",
                deadline(5000),
                &mut Vec::new(),
            )
            .await?;
            Ok::<_, AppError>((first, second))
        };
        let (result, ()) = tokio::join!(client, script);
        let (first, second) = result.unwrap();
        // The preamble before the tool call is dropped; the answer keeps its code fence.
        assert_eq!(first, "```sql\nSELECT COUNT(*) FROM users;\n```");
        assert_eq!(second, "Add a filter:\n```sql\n…\n```");
        // The panel saw the preamble as it came, then was told to drop it.
        let text = |t: &str| Chunk::Text { text: t.into() };
        assert_eq!(
            chunks,
            [
                text("Let me look at the schema."),
                Chunk::Clear,
                text("```sql\nSELECT COUNT(*)"),
                text(" FROM users;\n```"),
            ]
        );
        assert!(!rpc.broken);
    }

    #[tokio::test]
    async fn stop_cancels_the_turn_and_keeps_the_answer_so_far() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let req = agent.handshake(json!({ "protocolVersion": 1 })).await;
            agent.reply(&req, json!({ "sessionId": "s1" })).await;
            let prompt = agent.recv().await;
            agent.chunk("s1", "SELECT").await;
            let cancel = agent.recv().await;
            assert_eq!(cancel["method"], "session/cancel");
            assert_eq!(cancel["params"]["sessionId"], "s1");
            assert!(cancel.get("id").is_none());
            // A permission asked for after the cancel ends cancelled, not with a choice.
            let params = json!({ "sessionId": "s1", "toolCall": { "toolCallId": "t1" }, "options": [
                { "optionId": "no", "name": "Reject", "kind": "reject_once" },
            ] });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": params }))
                .await;
            let answer = agent.recv().await;
            assert_eq!(answer["id"], 7);
            assert_eq!(
                answer["result"]["outcome"],
                json!({ "outcome": "cancelled" })
            );
            // Updates sent before the response still belong to the stopped answer.
            agent.chunk("s1", " 1").await;
            agent
                .reply(&prompt, json!({ "stopReason": "cancelled" }))
                .await;

            // The next turn starts clean, in the same session.
            let prompt = agent.recv().await;
            assert_eq!(prompt["method"], "session/prompt");
            assert_eq!(prompt["params"]["sessionId"], "s1");
            agent.chunk("s1", "Done.").await;
            agent
                .reply(&prompt, json!({ "stopReason": "end_turn" }))
                .await;
        };
        let client = async {
            rpc.initialize(deadline(5000)).await?;
            let (session, _) = rpc
                .new_session(Path::new("/work"), json!([]), deadline(5000))
                .await?;
            let (sender, mut stop) = watch::channel(false);
            // The user presses Stop once the first words are in.
            let mut sink = |_: Chunk| {
                sender.send(true).unwrap();
            };
            let stopped = rpc
                .prompt(
                    &session,
                    "count users",
                    deadline(5000),
                    &mut stop,
                    &mut sink,
                )
                .await?;
            let next = ask(&mut rpc, &session, "again", deadline(5000), &mut Vec::new()).await?;
            Ok::<_, AppError>((stopped, next))
        };
        let (result, ()) = tokio::join!(client, script);
        let (stopped, next) = result.unwrap();
        assert_eq!(
            stopped,
            Reply {
                text: "SELECT 1".into(),
                stopped: true
            }
        );
        assert_eq!(next, "Done.");
        assert!(!rpc.broken);
    }

    #[test]
    fn first_turn_carries_instructions_history_and_message() {
        let history = [
            Message {
                role: Role::User,
                text: "count users".into(),
            },
            Message {
                role: Role::Assistant,
                text: "```sql\nSELECT COUNT(*) FROM users;\n```".into(),
            },
        ];
        let text = first_turn("SYSTEM\n", &history, "only active ones", true);
        assert!(text.starts_with("SYSTEM\nLook up schema details with the dbique MCP tools"));
        assert!(text.contains(
            "Conversation so far:\nUser: count users\n\nAssistant: ```sql\nSELECT COUNT(*) FROM users;\n```\n\n"
        ));
        assert!(text.ends_with("User: only active ones"));

        let text = first_turn("SYSTEM\n", &[], "hi", false);
        assert_eq!(
            text,
            "SYSTEM\nDo not use tools, read files or run commands: answer from the information \
             above only.\n\nUser: hi"
        );
    }

    #[tokio::test]
    async fn maps_error_responses() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let init = json!({
                "protocolVersion": 1,
                "authMethods": [{ "id": "claude-login", "name": "Claude Subscription" }],
            });
            let req = agent.handshake(init).await;
            let error = json!({ "code": -32000, "message": "Authentication required" });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": req["id"], "error": error }))
                .await;
            let req = agent.recv().await;
            assert_eq!(req["method"], "session/new");
            let error = json!({ "code": -32603, "message": "boom" });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": req["id"], "error": error }))
                .await;
        };
        let client = async {
            let auth = generate(&mut rpc, deadline(5000), &mut Vec::new()).await;
            let other = rpc
                .new_session(Path::new("/work"), json!([]), deadline(5000))
                .await;
            (auth, other)
        };
        let ((auth, other), ()) = tokio::join!(client, script);
        let Err(AppError::Ai(auth)) = auth else {
            panic!("expected an ai error, got {auth:?}");
        };
        assert!(auth.contains("requires sign-in (Claude Subscription)"));
        assert!(auth.contains("Authentication required"));
        assert!(matches!(other, Err(AppError::Ai(m)) if m == "AI agent error: boom"));
        assert!(!rpc.broken);
    }

    #[tokio::test]
    async fn timeout_cancels_the_turn() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let req = agent.handshake(json!({ "protocolVersion": 1 })).await;
            agent.reply(&req, json!({ "sessionId": "s1" })).await;
            let prompt = agent.recv().await;
            assert_eq!(prompt["method"], "session/prompt");
            let cancel = agent.recv().await;
            assert_eq!(cancel["method"], "session/cancel");
            assert_eq!(cancel["params"]["sessionId"], "s1");
            assert!(cancel.get("id").is_none());
            agent
                .reply(&prompt, json!({ "stopReason": "cancelled" }))
                .await;
        };
        let mut chunks = Vec::new();
        let turn = generate(&mut rpc, deadline(300), &mut chunks);
        let (result, ()) = tokio::join!(turn, script);
        assert!(matches!(result, Err(AppError::Ai(m)) if m.contains("did not answer")));
        // The cancelled turn was drained, so the connection stays reusable.
        assert!(!rpc.broken);
    }

    #[tokio::test]
    async fn reads_the_model_option_and_switches_it() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let req = agent.handshake(json!({ "protocolVersion": 1 })).await;
            // As OMP sends it, plus a grouped list the protocol also allows.
            let options = json!([
                { "id": "mode", "category": "mode", "type": "select", "currentValue": "default",
                  "options": [{ "value": "default", "name": "Default" }] },
                { "id": "model", "category": "model", "type": "select", "currentValue": "opus",
                  "options": [
                      { "value": "opus", "name": "Opus", "description": "Big" },
                      { "group": "small", "name": "Small", "options": [
                          { "value": "haiku", "name": "Haiku" },
                      ] },
                  ] },
            ]);
            agent
                .reply(&req, json!({ "sessionId": "s1", "configOptions": options }))
                .await;
            let set = agent.recv().await;
            assert_eq!(set["method"], "session/set_config_option");
            assert_eq!(
                set["params"],
                json!({ "sessionId": "s1", "configId": "model", "value": "haiku" })
            );
            agent.reply(&set, json!({ "configOptions": [] })).await;
        };
        let client = async {
            rpc.initialize(deadline(5000)).await?;
            let (session, choice) = rpc
                .new_session(Path::new("/work"), json!([]), deadline(5000))
                .await?;
            let choice = choice.expect("a model option");
            rpc.set_config_option(&session, &choice.config_id, "haiku", deadline(5000))
                .await?;
            Ok::<_, AppError>(choice)
        };
        let (choice, ()) = tokio::join!(client, script);
        let choice = choice.unwrap();
        assert_eq!(choice.default, "opus");
        let values: Vec<_> = choice.options.iter().map(|o| o.value.as_str()).collect();
        assert_eq!(values, ["opus", "haiku"]);
        assert_eq!(choice.options[0].description, "Big");
        assert_eq!(choice.options[1].name, "Haiku");
        // The user's pick, the agent's default for "", nothing for a model it does not offer.
        assert_eq!(choice.value_for("haiku"), Some("haiku"));
        assert_eq!(choice.value_for(""), Some("opus"));
        assert_eq!(choice.value_for("gpt"), None);
        assert_eq!(
            ModelChoice::from_session(&json!({ "sessionId": "s" })),
            None
        );
    }

    #[tokio::test]
    async fn check_opens_a_session_without_prompting() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let init = json!({
                "protocolVersion": 1,
                "agentInfo": { "name": "claude-agent-acp", "title": "Claude Agent", "version": "0.1.0" },
                "agentCapabilities": { "sessionCapabilities": { "close": {} } },
            });
            let req = agent.handshake(init).await;
            agent.reply(&req, json!({ "sessionId": "s1" })).await;
            let close = agent.recv().await;
            assert_eq!(close["method"], "session/close");
            agent.reply(&close, json!({})).await;
        };
        let client = async {
            rpc.initialize(deadline(5000)).await?;
            rpc.check(Path::new("/work"), deadline(5000)).await
        };
        let (result, ()) = tokio::join!(client, script);
        assert_eq!(result.unwrap(), "Claude Agent 0.1.0 is ready");
    }

    #[tokio::test]
    async fn a_failed_first_turn_closes_its_session_and_a_good_one_keeps_it() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let init = json!({
                "protocolVersion": 1,
                "agentCapabilities": { "sessionCapabilities": { "close": {} } },
            });
            let req = agent.handshake(init).await;
            agent.reply(&req, json!({ "sessionId": "s1" })).await;
            let prompt = agent.recv().await;
            let error = json!({ "code": -32603, "message": "boom" });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": prompt["id"], "error": error }))
                .await;
            // The turn is not recorded by the caller, so its session must not stay open.
            let close = agent.recv().await;
            assert_eq!(close["method"], "session/close");
            assert_eq!(close["params"]["sessionId"], "s1");
            agent.reply(&close, json!({})).await;

            let req = agent.recv().await;
            assert_eq!(req["method"], "session/new");
            agent.reply(&req, json!({ "sessionId": "s2" })).await;
            let prompt = agent.recv().await;
            agent.chunk("s2", "ok").await;
            agent
                .reply(&prompt, json!({ "stopReason": "end_turn" }))
                .await;
        };
        let client = async {
            let (_stop_sender, mut stop) = watch::channel(false);
            let mut sessions = HashMap::new();
            rpc.initialize(deadline(5000)).await?;
            let (session, _) = rpc
                .new_session(Path::new("/work"), json!([]), deadline(5000))
                .await?;
            let failed = first_prompt(
                &mut rpc,
                &mut sessions,
                "chat",
                session,
                "hi",
                deadline(5000),
                &mut stop,
                &mut |_: Chunk| {},
            )
            .await;
            assert!(failed.is_err());
            assert!(sessions.is_empty(), "no session for a failed first turn");

            let (session, _) = rpc
                .new_session(Path::new("/work"), json!([]), deadline(5000))
                .await?;
            first_prompt(
                &mut rpc,
                &mut sessions,
                "chat",
                session,
                "hi",
                deadline(5000),
                &mut stop,
                &mut |_: Chunk| {},
            )
            .await?;
            Ok::<_, AppError>(sessions)
        };
        let (sessions, ()) = tokio::join!(client, script);
        assert_eq!(sessions.unwrap()["chat"], "s2");
        assert!(!rpc.broken);
    }

    #[tokio::test]
    async fn a_session_that_cannot_switch_model_is_closed() {
        let (mut rpc, mut agent) = pair();
        let script = async {
            let init = json!({
                "protocolVersion": 1,
                "agentCapabilities": { "sessionCapabilities": { "close": {} } },
            });
            let req = agent.handshake(init).await;
            let options = json!([
                { "id": "model", "category": "model", "type": "select", "currentValue": "opus",
                  "options": [
                      { "value": "opus", "name": "Opus" },
                      { "value": "haiku", "name": "Haiku" },
                  ] },
            ]);
            agent
                .reply(&req, json!({ "sessionId": "s1", "configOptions": options }))
                .await;
            let set = agent.recv().await;
            assert_eq!(set["method"], "session/set_config_option");
            let error = json!({ "code": -32602, "message": "no such model" });
            agent
                .send(json!({ "jsonrpc": "2.0", "id": set["id"], "error": error }))
                .await;
            let close = agent.recv().await;
            assert_eq!(close["method"], "session/close");
            assert_eq!(close["params"]["sessionId"], "s1");
            agent.reply(&close, json!({})).await;
        };
        let client = async {
            rpc.initialize(deadline(5000)).await?;
            rpc.open_session(
                Path::new("/work"),
                json!([]),
                "haiku",
                AcpAgent::Custom,
                deadline(5000),
            )
            .await
        };
        let (result, ()) = tokio::join!(client, script);
        assert!(matches!(result, Err(AppError::Ai(_))));
        assert!(!rpc.broken);
    }

    /// An agent that never reads its input: the pipe fills and writes stall.
    fn deaf() -> (FakeRpc, DuplexStream) {
        let (client, agent) = duplex(16);
        let (client_read, client_write) = split(client);
        let mut rpc = Rpc::new(client_read, client_write);
        rpc.write_timeout = Duration::from_millis(100);
        (rpc, agent)
    }

    #[tokio::test]
    async fn a_write_the_agent_never_reads_fails_instead_of_hanging() {
        let (mut rpc, _agent) = deaf();
        let big = "x".repeat(10_000);
        let sent = rpc.notify("session/cancel", json!({ "pad": big })).await;
        assert!(matches!(sent, Err(AppError::Ai(_))));
        assert!(rpc.broken);

        // Inside a call too.
        let (mut rpc, _agent) = deaf();
        let called = rpc
            .call("session/new", json!({ "pad": big }), deadline(5000))
            .await;
        assert!(matches!(called, Err(AppError::Ai(_))));
        assert!(rpc.broken);
    }

    #[tokio::test]
    async fn stop_beats_a_prompt_the_agent_does_not_read() {
        let (mut rpc, _agent) = deaf();
        rpc.write_timeout = Duration::from_secs(60);
        let (stop_sender, mut stop) = watch::channel(false);
        let pressed = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            stop_sender.send(true).unwrap();
        };
        let big = "x".repeat(10_000);
        let mut sink = |_: Chunk| {};
        let turn = rpc.prompt("s1", &big, deadline(5000), &mut stop, &mut sink);
        let (reply, ()) = tokio::join!(turn, pressed);
        let reply = reply.unwrap();
        assert!(reply.stopped && reply.text.is_empty());
        assert!(
            rpc.broken,
            "a half written message leaves the stream unusable"
        );
    }

    #[tokio::test]
    async fn agent_exit_breaks_the_connection() {
        let (mut rpc, agent) = pair();
        drop(agent);
        let result = rpc.initialize(deadline(5000)).await;
        assert!(matches!(result, Err(AppError::Ai(_))));
        assert!(rpc.broken);
    }

    #[test]
    fn splits_command_lines() {
        assert_eq!(
            split_command("  npx -y @agentclientprotocol/claude-agent-acp ").unwrap(),
            ["npx", "-y", "@agentclientprotocol/claude-agent-acp"]
        );
        assert_eq!(
            split_command(r#""C:\Program Files\nodejs\npx.cmd" --flag='a b' "" x"#).unwrap(),
            [r"C:\Program Files\nodejs\npx.cmd", "--flag=a b", "", "x"]
        );
        assert!(split_command("   ").unwrap().is_empty());
        assert!(matches!(
            split_command("gemini \"--acp"),
            Err(AppError::Invalid(_))
        ));
    }

    #[test]
    fn finds_programs_on_the_given_path() {
        let dir = tempfile::tempdir().unwrap();
        // PATHEXT is what lets `tool` find `tool.cmd`, but only on Windows.
        let file = if cfg!(windows) { "tool.cmd" } else { "tool" };
        std::fs::write(dir.path().join(file), "").unwrap();
        let path = env::join_paths([dir.path()]).unwrap();
        let path = Some(path.as_os_str());
        assert!(find_program("tool", path).is_some());
        assert!(find_program("other", path).is_none());
        assert!(find_program("tool", None).is_none());
    }

    #[test]
    fn login_shell_path_is_read_between_the_marks() {
        let out = format!("Last login: today\n{PATH_MARK}/opt/homebrew/bin:/usr/bin{PATH_MARK}\n");
        assert_eq!(marked_path(&out), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!(marked_path("no marks"), None);
        assert_eq!(marked_path(&format!("{PATH_MARK}{PATH_MARK}")), None);
    }

    #[test]
    fn picks_the_read_only_mode_an_agent_offers() {
        let modes = |ids: &[&str]| {
            let list: Vec<_> = ids.iter().map(|id| json!({ "id": id })).collect();
            json!({ "modes": { "availableModes": list } })
        };
        assert_eq!(
            read_only_mode(&modes(&["auto", "Read-Only", "full-access"])),
            Some("Read-Only")
        );
        assert_eq!(read_only_mode(&modes(&["default", "plan"])), Some("plan"));
        assert_eq!(
            read_only_mode(&modes(&["plan", "read-only"])),
            Some("read-only")
        );
        assert_eq!(read_only_mode(&modes(&["default", "yolo"])), None);
        assert_eq!(read_only_mode(&json!({ "sessionId": "s" })), None);
    }

    #[tokio::test]
    async fn stop_beats_slow_work() {
        let (sender, mut stop) = watch::channel(false);
        let pending = std::future::pending::<()>();
        sender.send(true).unwrap();
        assert_eq!(unless_stopped(pending, &mut stop).await, None);
        let (_sender, mut stop) = watch::channel(false);
        assert_eq!(unless_stopped(async { 7 }, &mut stop).await, Some(7));
    }
}
