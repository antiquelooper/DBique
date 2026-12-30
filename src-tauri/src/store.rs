use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::bundle_crypto::{self, SealedSecrets};
use crate::error::{AppError, Result};
use crate::secrets::ConnSecrets;

const CONNECTIONS_FILE: &str = "connections.json";
const SETTINGS_FILE: &str = "settings.json";
/// 2: siblings show in the order of the file; version 1 sorted them by name.
const VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mysql,
    /// Same driver, commands and tools as `Mysql`; where the two differ the server's version tells.
    Mariadb,
    Postgres,
    Mongodb,
    Redis,
    Sqlite,
}

/// How the SSH tunnel logs in. The password or key passphrase itself is in the keyring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshAuth {
    Password,
    Key,
}

/// A connection that reaches its server through an SSH bastion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ssh {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    /// Private key file for `SshAuth::Key`: only the path is stored, never the key.
    pub key_path: Option<String>,
    /// Refuse a server whose host key is not `host_key`. Off means any key is accepted.
    #[serde(default = "default_true")]
    pub verify_host_key: bool,
    /// The trusted host key as `SHA256:<base64>`, set when the user trusts it on first connect.
    pub host_key: Option<String>,
    /// Set only on a connection routed through the tunnel (`Tunnel::routed`): the server's own
    /// host, which TLS checks the certificate against while the driver dials the tunnel. Never
    /// saved or sent to the frontend.
    #[serde(skip)]
    pub routed_host: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub folder_id: Option<String>,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// MySQL schema, MongoDB database, or Redis db index as a string.
    pub database: Option<String>,
    pub tls: bool,
    /// PEM file of the CA that signs the server's certificate, instead of the default roots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_ca_file: Option<String>,
    /// Accepts any server certificate and host name: encrypted, but open to an impostor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls_skip_verify: bool,
    pub srv: bool,
    /// Writes ask for confirmation in the UI, and MONITOR is refused.
    #[serde(default)]
    pub production: bool,
    /// The backend refuses writes on this connection.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub ssh: Option<Ssh>,
    /// MongoDB only: the database the user was created in, which the login names as its
    /// `authSource`. `None` is `admin`, so files from before it existed work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_database: Option<String>,
    /// SQLite only: the absolute path of the database file, which takes the place of the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// SQLite only: other files attached, in this order, every time the connection opens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attached: Vec<Attached>,
}

/// A database file a SQLite connection attaches under `schema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attached {
    /// Absolute path.
    pub file: String,
    pub schema: String,
}

impl Connection {
    /// The name TLS checks the server certificate against (and sends as SNI): the server's own
    /// host, also when the driver dials a tunnel's `127.0.0.1`.
    pub fn tls_name(&self) -> &str {
        self.ssh
            .as_ref()
            .and_then(|s| s.routed_host.as_deref())
            .unwrap_or(&self.host)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub folders: Vec<Folder>,
    pub connections: Vec<Connection>,
}

#[derive(Serialize, Deserialize)]
struct ConnectionsFile {
    version: u32,
    #[serde(flatten)]
    tree: Tree,
}

/// Where natural-language requests go: an OpenAI-compatible HTTP API or a local ACP agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Openai,
    Acp,
}

/// Which ACP agent `acp_command` launches. The UI picks cards by it, and agent-specific launch
/// tweaks key off it instead of matching command strings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcpAgent {
    Codex,
    Claude,
    Grok,
    Omp,
    #[default]
    Custom,
}

impl AcpAgent {
    /// Preset command lines; the settings dialog offers the same ones. Versions are pinned so
    /// `npx` runs the release that was tried, not whatever is published next; bump them together
    /// with `AGENTS` in AgentLogo.tsx.
    const PRESETS: [(Self, &str); 4] = [
        (Self::Codex, "npx -y @agentclientprotocol/codex-acp@2.18.0"),
        (
            Self::Claude,
            "npx -y @agentclientprotocol/claude-agent-acp@0.120.1",
        ),
        (Self::Grok, "npx -y @xai-official/grok@1.0.116 agent stdio"),
        (Self::Omp, "omp acp"),
    ];

    /// The preset `command` runs, else `Custom`. A settings file written before the versions were
    /// pinned (or with another version, or `@latest`) still names its preset, so the match
    /// ignores the `@version` of the pinned npm package.
    pub fn from_command(command: &str) -> Self {
        Self::PRESETS
            .into_iter()
            .find(|(_, preset)| runs_preset(command, preset))
            .map_or(Self::Custom, |(agent, _)| agent)
    }

    /// The command line of a preset agent; None for `Custom`.
    pub fn preset(self) -> Option<&'static str> {
        Self::PRESETS
            .into_iter()
            .find(|(agent, _)| *agent == self)
            .map(|(_, command)| command)
    }
}

/// `command` and `preset` are the same words, except that a pinned `@scope/pkg@1.2` word of the
/// preset also matches `@scope/pkg` at any version.
fn runs_preset(command: &str, preset: &str) -> bool {
    // A leading `@` is the scope, not a version.
    fn unversioned(word: &str) -> &str {
        word.rfind('@')
            .filter(|&at| at > 0)
            .map_or(word, |at| &word[..at])
    }
    let (mut command, mut preset) = (command.split_whitespace(), preset.split_whitespace());
    loop {
        match (command.next(), preset.next()) {
            (None, None) => return true,
            (Some(c), Some(p))
                if c == p || (unversioned(p) != p && unversioned(c) == unversioned(p)) => {}
            _ => return false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    /// Missing in files written before ACP support, which therefore stay on OpenAI.
    pub provider: Provider,
    pub base_url: String,
    pub model: String,
    /// Agent command line for `Provider::Acp`, e.g. `npx -y @agentclientprotocol/claude-agent-acp@0.120.1`.
    pub acp_command: String,
    pub acp_agent: AcpAgent,
    /// The agent's model option value; empty is the agent's own default. Set from the
    /// AI panel, not the settings dialog, and cleared when the agent command changes.
    pub acp_model: String,
    /// Read-only, filled from the keyring; ignored on save and never written to settings.json.
    pub has_api_key: bool,
    /// Whether the values of a Run card's result go to the AI. Production connections never
    /// send them. Set with its own switch, not the provider form.
    pub send_results: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Openai,
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o-mini".into(),
            acp_command: String::new(),
            acp_agent: AcpAgent::Custom,
            acp_model: String::new(),
            has_api_key: false,
            send_results: true,
        }
    }
}

/// Folders, connections and AI settings on disk. Holds no secrets.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    tree: Tree,
    ai: AiSettings,
    /// How often the connections file was written; an `ImportPlan` made before a write is stale.
    rev: u64,
}

impl Store {
    /// Loads both files from `dir`; missing files mean an empty store / default settings.
    pub fn load(dir: PathBuf) -> Result<Self> {
        let tree = match read_json::<ConnectionsFile>(&dir.join(CONNECTIONS_FILE))? {
            Some(file) if file.version > VERSION => {
                return Err(AppError::Internal(format!(
                    "{CONNECTIONS_FILE} was written by a newer version of DBique"
                )));
            }
            Some(file) => {
                let mut tree = file.tree;
                // Keeps the order a version 1 file showed until the user changes it.
                if file.version < 2 {
                    tree.folders.sort_by_cached_key(|f| f.name.to_lowercase());
                    tree.connections
                        .sort_by_cached_key(|c| c.name.to_lowercase());
                }
                tree
            }
            None => Tree::default(),
        };
        let mut ai = read_json::<AiSettings>(&dir.join(SETTINGS_FILE))?.unwrap_or_default();
        // Files written before `acpAgent` existed only have the command.
        if ai.acp_agent == AcpAgent::Custom {
            ai.acp_agent = AcpAgent::from_command(&ai.acp_command);
        }
        // A preset runs the version this build pins, not the one an older build saved: updating
        // DBique updates its agents.
        if let Some(preset) = ai.acp_agent.preset() {
            ai.acp_command = preset.into();
        }
        // Production connections keep no history: this removes what an older version recorded.
        // Best effort, as a file that cannot be removed must not stop the app from starting.
        for conn in tree.connections.iter().filter(|c| c.production) {
            let _ = crate::history::clear(&dir, &conn.id);
        }
        Ok(Self {
            dir,
            tree,
            ai,
            rev: 0,
        })
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn connection(&self, id: &str) -> Result<&Connection> {
        self.tree
            .connections
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| AppError::NotFound(format!("Connection {id} not found")))
    }

    pub fn save_folder(&mut self, mut folder: Folder) -> Result<Folder> {
        folder.name = required(&folder.name, "Folder name")?;
        let mut tree = self.tree.clone();
        if folder.id.is_empty() {
            folder.id = uuid::Uuid::new_v4().to_string();
            check_parent(&tree, &folder)?;
            tree.folders.push(folder.clone());
        } else {
            check_parent(&tree, &folder)?;
            let slot = tree
                .folders
                .iter_mut()
                .find(|f| f.id == folder.id)
                .ok_or_else(|| AppError::NotFound(format!("Folder {} not found", folder.id)))?;
            *slot = folder.clone();
        }
        self.commit(tree)?;
        Ok(folder)
    }

    pub fn delete_folder(&mut self, id: &str) -> Result<()> {
        if !self.tree.folders.iter().any(|f| f.id == id) {
            return Err(AppError::NotFound(format!("Folder {id} not found")));
        }
        let has_children = self
            .tree
            .folders
            .iter()
            .any(|f| f.parent_id.as_deref() == Some(id))
            || self
                .tree
                .connections
                .iter()
                .any(|c| c.folder_id.as_deref() == Some(id));
        if has_children {
            return Err(AppError::Invalid(
                "Folder is not empty; move or delete its items first".into(),
            ));
        }
        let mut tree = self.tree.clone();
        tree.folders.retain(|f| f.id != id);
        self.commit(tree)
    }

    pub fn save_connection(&mut self, mut conn: Connection) -> Result<Connection> {
        validate_connection(&mut conn)?;
        check_folder(&self.tree, conn.folder_id.as_deref())?;
        let mut tree = self.tree.clone();
        if conn.id.is_empty() {
            conn.id = uuid::Uuid::new_v4().to_string();
            tree.connections.push(conn.clone());
        } else {
            let slot = tree
                .connections
                .iter_mut()
                .find(|c| c.id == conn.id)
                .ok_or_else(|| AppError::NotFound(format!("Connection {} not found", conn.id)))?;
            *slot = conn.clone();
        }
        self.commit(tree)?;
        Ok(conn)
    }

    /// A copy of connection `id` named `name`, placed right after it. Its query history
    /// choice comes along; its secrets are the keyring's, so the caller copies those.
    pub fn duplicate_connection(&mut self, id: &str, name: &str) -> Result<Connection> {
        let at = self
            .tree
            .connections
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| AppError::NotFound(format!("Connection {id} not found")))?;
        let mut copy = Connection {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            ..self.tree.connections[at].clone()
        };
        validate_connection(&mut copy)?;
        let mut tree = self.tree.clone();
        tree.connections.insert(at + 1, copy.clone());
        self.commit(tree)?;
        // The copy is saved either way; a lost choice only falls back to the default.
        if let Ok(Some(on)) = crate::history::preference(&self.dir, id) {
            let _ = crate::history::set_preference(&self.dir, &copy.id, Some(on));
        }
        Ok(copy)
    }

    /// Moves a connection into `folder_id` (None: the root), in front of the connection `before`
    /// (None: last). Only its place changes, so the secrets and an open session stay.
    pub fn move_connection(
        &mut self,
        id: &str,
        folder_id: Option<String>,
        before: Option<&str>,
    ) -> Result<()> {
        check_folder(&self.tree, folder_id.as_deref())?;
        let mut tree = self.tree.clone();
        reposition(
            &mut tree.connections,
            |c| c.id.as_str(),
            id,
            before,
            "Connection",
            |c| c.folder_id = folder_id,
        )?;
        self.commit(tree)
    }

    /// Moves a folder under `parent_id` (None: the root), in front of the folder `before`
    /// (None: last).
    pub fn move_folder(
        &mut self,
        id: &str,
        parent_id: Option<String>,
        before: Option<&str>,
    ) -> Result<()> {
        let mut tree = self.tree.clone();
        let at = reposition(
            &mut tree.folders,
            |f| f.id.as_str(),
            id,
            before,
            "Folder",
            |f| f.parent_id = parent_id,
        )?;
        check_parent(&tree, &tree.folders[at])?;
        self.commit(tree)
    }

    pub fn delete_connection(&mut self, id: &str) -> Result<()> {
        self.connection(id)?;
        let mut tree = self.tree.clone();
        tree.connections.retain(|c| c.id != id);
        self.commit(tree)?;
        // The connection is gone either way; a history file that cannot be removed only costs disk.
        let _ = crate::history::forget(&self.dir, id);
        Ok(())
    }

    /// Everything in the store for an export file. `secrets_of` reads a connection's saved
    /// secrets (the keyring); they go into the file only sealed with `passphrase`, never as
    /// plaintext, each with the endpoint it was saved for. A store with no saved secret has
    /// nothing to seal.
    pub fn export_bundle(
        &self,
        passphrase: &str,
        secrets_of: impl Fn(&Connection) -> Result<ConnSecrets>,
    ) -> Result<ConnectionBundle> {
        bundle_crypto::check_passphrase(passphrase)?;
        let mut sealed = HashMap::new();
        for conn in &self.tree.connections {
            let secrets = secrets_of(conn)?;
            if !secrets.is_empty() {
                let endpoint = Endpoint::of(conn);
                sealed.insert(conn.id.clone(), SealedEntry { endpoint, secrets });
            }
        }
        Ok(ConnectionBundle {
            dbique: BUNDLE_VERSION,
            folders: self.tree.folders.clone(),
            connections: self.tree.connections.clone(),
            secrets: (!sealed.is_empty())
                .then(|| bundle_crypto::seal(passphrase, &sealed))
                .transpose()?,
        })
    }

    /// What `import_connections` would do with `bundle`, without doing it.
    pub fn preview_import(&self, bundle: ConnectionBundle) -> Result<ImportPreview> {
        self.merge(bundle).map(|merged| merged.preview)
    }

    /// First of the three steps of an import that never holds the store through the slow ones:
    /// works out what adding `bundle` would do, writing nothing. `ImportPlan::secrets` and the
    /// keyring come next, then `apply_import`.
    pub fn plan_import(&self, bundle: ConnectionBundle) -> Result<ImportPlan> {
        Ok(ImportPlan {
            merged: self.merge(bundle)?,
            rev: self.rev,
        })
    }

    /// Last step: adds what `plan` worked out, once its `secrets` are saved. Refused if the
    /// connections were written since the plan was made: its tree would undo that write.
    pub fn apply_import(
        &mut self,
        plan: ImportPlan,
        secrets: &ImportSecrets,
    ) -> Result<ImportReport> {
        if plan.rev != self.rev {
            return Err(AppError::Invalid(
                "The connections changed during the import; try again".into(),
            ));
        }
        let Merged { tree, preview, .. } = plan.merged;
        self.commit(tree)?;
        Ok(ImportReport {
            secrets_restored: secrets.items.len(),
            secrets_rejected: secrets.rejected,
            ..preview.report()
        })
    }

    fn merge(&self, bundle: ConnectionBundle) -> Result<Merged> {
        let bundle = bundle.validated()?;
        let mut tree = self.tree.clone();
        let folders_before = tree.folders.len();
        let mut folder_ids = HashMap::new();
        for folder in &bundle.folders {
            import_folder(&bundle, &folder.id, &mut tree, &mut folder_ids);
        }
        let mut items = Vec::with_capacity(bundle.connections.len());
        let mut created = Vec::new();
        for (at, conn) in bundle.connections.iter().enumerate() {
            // Against what was stored before the import: two entries of the file that differ
            // only in user or database are two connections, and both arrive.
            let duplicate = self.tree.connections.iter().any(|c| same_server(c, conn));
            items.push(ImportItem {
                name: conn.name.clone(),
                kind: conn.kind,
                host: conn.host.clone(),
                port: conn.port,
                file: conn.file.clone(),
                duplicate,
            });
            if !duplicate {
                let id = uuid::Uuid::new_v4().to_string();
                created.push((at, id.clone()));
                tree.connections.push(Connection {
                    id,
                    folder_id: conn
                        .folder_id
                        .as_deref()
                        .and_then(|id| folder_ids.get(id).cloned()),
                    ..conn.clone()
                });
            }
        }
        let new_folders = tree.folders.len() - folders_before;
        Ok(Merged {
            tree,
            preview: ImportPreview {
                has_secrets: bundle.secrets.is_some(),
                bundle,
                items,
                new_folders,
            },
            created,
        })
    }

    /// Stored settings; `has_api_key` is always false here (the keyring is not consulted).
    pub fn ai_settings(&self) -> &AiSettings {
        &self.ai
    }

    pub fn save_ai_settings(&mut self, mut ai: AiSettings) -> Result<()> {
        validate_ai_settings(&mut ai)?;
        // Model values belong to one agent; the dialog does not edit them.
        ai.acp_model = if ai.acp_command == self.ai.acp_command {
            self.ai.acp_model.clone()
        } else {
            String::new()
        };
        // A form opened before the switch was flipped must not flip it back.
        ai.send_results = self.ai.send_results;
        self.write_ai(ai)
    }

    pub fn set_send_results(&mut self, send: bool) -> Result<()> {
        let ai = AiSettings {
            send_results: send,
            ..self.ai.clone()
        };
        self.write_ai(ai)
    }

    /// Picks the ACP agent's model; empty goes back to the agent's default.
    pub fn set_acp_model(&mut self, model: String) -> Result<()> {
        let ai = AiSettings {
            acp_model: model.trim().to_string(),
            ..self.ai.clone()
        };
        self.write_ai(ai)
    }

    fn write_ai(&mut self, mut ai: AiSettings) -> Result<()> {
        ai.has_api_key = false;
        let file = serde_json::json!({
            "provider": ai.provider,
            "baseUrl": ai.base_url,
            "model": ai.model,
            "acpCommand": ai.acp_command,
            "acpAgent": ai.acp_agent,
            "acpModel": ai.acp_model,
            "sendResults": ai.send_results,
        });
        write_json(&self.dir.join(SETTINGS_FILE), &file)?;
        self.ai = ai;
        Ok(())
    }

    /// Persists first so memory never diverges from disk on a failed write.
    fn commit(&mut self, tree: Tree) -> Result<()> {
        let file = ConnectionsFile {
            version: VERSION,
            tree,
        };
        write_json(&self.dir.join(CONNECTIONS_FILE), &file)?;
        self.tree = file.tree;
        self.rev += 1;
        Ok(())
    }
}

/// Trims and checks the fields every engine needs; normalizes blank optionals to `None`.
pub fn validate_connection(conn: &mut Connection) -> Result<()> {
    conn.name = required(&conn.name, "Connection name")?;
    if conn.kind == Kind::Sqlite {
        return validate_sqlite(conn);
    }
    conn.file = None;
    conn.attached.clear();
    conn.host = required(&conn.host, "Host")?;
    conn.username = blank_to_none(conn.username.take());
    conn.database = blank_to_none(conn.database.take());
    conn.auth_database = blank_to_none(conn.auth_database.take());
    // Only MongoDB logs in against a database of its own.
    if conn.kind != Kind::Mongodb {
        conn.auth_database = None;
    }
    conn.srv &= conn.kind == Kind::Mongodb;
    conn.tls_ca_file = blank_to_none(conn.tls_ca_file.take()).filter(|_| conn.tls);
    conn.tls_skip_verify &= conn.tls;
    if conn.port == 0 && !conn.srv {
        return Err(AppError::Invalid("Port is required".into()));
    }
    if conn.kind == Kind::Redis
        && let Some(db) = &conn.database
        && db.parse::<u32>().is_err()
    {
        return Err(AppError::Invalid(
            "Redis database must be a non-negative number".into(),
        ));
    }
    if let Some(ssh) = &mut conn.ssh {
        validate_ssh(ssh)?;
        if conn.srv {
            return Err(AppError::Invalid(
                "An SSH tunnel cannot be used with a mongodb+srv connection".into(),
            ));
        }
    }
    Ok(())
}

/// A SQLite connection is a file: none of the server, login, TLS or tunnel settings apply, so
/// they are cleared rather than kept around unused. The file need not exist yet: a connection
/// imported from another computer saves too, and connecting reports a missing file.
fn validate_sqlite(conn: &mut Connection) -> Result<()> {
    let file = required(conn.file.as_deref().unwrap_or_default(), "Database file")?;
    if !Path::new(&file).is_absolute() {
        return Err(AppError::Invalid(format!(
            "The database file must be an absolute path: {file}"
        )));
    }
    conn.file = Some(file);
    validate_attached(&mut conn.attached)?;
    conn.host = String::new();
    conn.port = 0;
    conn.username = None;
    conn.database = None;
    conn.auth_database = None;
    conn.tls = false;
    conn.tls_ca_file = None;
    conn.tls_skip_verify = false;
    conn.srv = false;
    conn.ssh = None;
    Ok(())
}

/// SQLite's limit on attached files in the build the app ships.
const MAX_ATTACHED: usize = 10;

/// Trims and checks the attached files: absolute paths under distinct names other than SQLite's
/// own `main` and `temp`. Names compare ignoring ASCII case, as SQLite compares them.
fn validate_attached(list: &mut [Attached]) -> Result<()> {
    if list.len() > MAX_ATTACHED {
        return Err(AppError::Invalid(format!(
            "At most {MAX_ATTACHED} databases can be attached"
        )));
    }
    for i in 0..list.len() {
        let (before, rest) = list.split_at_mut(i);
        let a = &mut rest[0];
        a.file = required(&a.file, "Attached database file")?;
        if !Path::new(&a.file).is_absolute() {
            return Err(AppError::Invalid(format!(
                "The attached database file must be an absolute path: {}",
                a.file
            )));
        }
        a.schema = required(&a.schema, "Schema name")?;
        let s = &a.schema;
        let mut chars = s.chars();
        if !chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            || !chars.all(|c| c.is_alphanumeric() || c == '_')
        {
            return Err(AppError::Invalid(format!(
                "Schema name {s}: use letters, digits and _, not starting with a digit"
            )));
        }
        if ["main", "temp"].iter().any(|r| s.eq_ignore_ascii_case(r)) {
            return Err(AppError::Invalid(format!(
                "Schema name {s} is SQLite's own"
            )));
        }
        if before.iter().any(|b| b.schema.eq_ignore_ascii_case(s)) {
            return Err(AppError::Invalid(format!("Schema name {s} is used twice")));
        }
    }
    Ok(())
}

/// Trims and checks the SSH tunnel fields.
pub fn validate_ssh(ssh: &mut Ssh) -> Result<()> {
    ssh.host = required(&ssh.host, "SSH host")?;
    ssh.username = required(&ssh.username, "SSH user")?;
    if ssh.port == 0 {
        return Err(AppError::Invalid("SSH port is required".into()));
    }
    ssh.key_path = blank_to_none(ssh.key_path.take());
    ssh.host_key = blank_to_none(ssh.host_key.take());
    match ssh.auth {
        SshAuth::Key if ssh.key_path.is_none() => {
            return Err(AppError::Invalid("SSH private key file is required".into()));
        }
        SshAuth::Password => ssh.key_path = None,
        SshAuth::Key => {}
    }
    Ok(())
}

/// Trims the fields and checks those of the selected provider; the others are kept as typed.
pub fn validate_ai_settings(ai: &mut AiSettings) -> Result<()> {
    ai.base_url = ai.base_url.trim().to_string();
    ai.model = ai.model.trim().to_string();
    ai.acp_command = ai.acp_command.trim().to_string();
    match ai.provider {
        Provider::Openai => {
            required(&ai.base_url, "Base URL")?;
            check_base_url(&ai.base_url)?;
            required(&ai.model, "Model")?;
        }
        Provider::Acp => {
            if crate::ai::acp::split_command(&ai.acp_command)?.is_empty() {
                return Err(AppError::Invalid("Agent command is required".into()));
            }
        }
    }
    Ok(())
}

/// The API key travels in every request, so plain `http://` is only for a server on this
/// machine or the local network; anything else must be `https://`.
fn check_base_url(base_url: &str) -> Result<()> {
    let url = reqwest::Url::parse(base_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| AppError::Invalid("Base URL must start with http:// or https://".into()))?;
    if url.scheme() == "http" && !is_local_host(&url) {
        return Err(AppError::Invalid(
            "Base URL must use https:// unless the server is on this machine or the local network"
                .into(),
        ));
    }
    Ok(())
}

/// Loopback, private or link-local address, `localhost` or an mDNS `.local` name.
fn is_local_host(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => host == "localhost" || host.ends_with(".local"),
    }
}

fn required(value: &str, what: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::Invalid(format!("{what} is required")));
    }
    Ok(value.to_string())
}

fn blank_to_none(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Takes the item `id` out of `items`, lets `change` move it, and puts it back in front of
/// `before` (None: last). Returns where it went.
fn reposition<T>(
    items: &mut Vec<T>,
    id_of: fn(&T) -> &str,
    id: &str,
    before: Option<&str>,
    what: &str,
    change: impl FnOnce(&mut T),
) -> Result<usize> {
    let from = items
        .iter()
        .position(|x| id_of(x) == id)
        .ok_or_else(|| AppError::NotFound(format!("{what} {id} not found")))?;
    let mut item = items.remove(from);
    change(&mut item);
    let at = match before {
        Some(b) => items
            .iter()
            .position(|x| id_of(x) == b)
            .ok_or_else(|| AppError::Invalid(format!("{what} {b} does not exist")))?,
        None => items.len(),
    };
    items.insert(at, item);
    Ok(at)
}

fn check_folder(tree: &Tree, folder_id: Option<&str>) -> Result<()> {
    match folder_id {
        Some(id) if !tree.folders.iter().any(|f| f.id == id) => {
            Err(AppError::Invalid(format!("Folder {id} does not exist")))
        }
        _ => Ok(()),
    }
}

/// The parent must exist, and the folder must not become its own ancestor.
fn check_parent(tree: &Tree, folder: &Folder) -> Result<()> {
    let mut current = folder.parent_id.as_deref();
    // Bounded walk so a corrupted file with an existing cycle cannot hang us.
    for _ in 0..=tree.folders.len() {
        let Some(id) = current else {
            return Ok(());
        };
        if id == folder.id {
            return Err(AppError::Invalid(
                "A folder cannot be moved into itself or one of its subfolders".into(),
            ));
        }
        current = tree
            .folders
            .iter()
            .find(|f| f.id == id)
            .ok_or_else(|| AppError::Invalid(format!("Folder {id} does not exist")))?
            .parent_id
            .as_deref();
    }
    Err(AppError::Invalid(
        "Folder hierarchy contains a cycle".into(),
    ))
}

/// Format version of the export file, the `dbique` key.
const BUNDLE_VERSION: u32 = 1;
/// An import file is a hand-sized list; anything bigger is not one of ours.
const MAX_BUNDLE_BYTES: u64 = 8 << 20;
const MAX_BUNDLE_ITEMS: usize = 10_000;

/// The export/import file:
/// `{"dbique": 1, "folders": [...], "connections": [...], "secrets": {...}}`. `secrets` holds the
/// saved DB/SSH passwords and key passphrases, encrypted with the passphrase typed at export time
/// (`bundle_crypto`); a file without it imports without passwords. Plaintext secrets never get
/// here, and API keys are not exported at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectionBundle {
    pub dbique: u32,
    pub folders: Vec<Folder>,
    pub connections: Vec<Connection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<SealedSecrets>,
}

impl ConnectionBundle {
    /// Checks the whole file and normalizes it like `save_connection` does: the right version,
    /// folders that exist and nest without cycles, connections that pass the usual checks.
    pub fn validated(mut self) -> Result<Self> {
        if self.dbique == 0 || self.dbique > BUNDLE_VERSION {
            return Err(AppError::Invalid(format!(
                "Unsupported connections file version {}; this DBique reads version {BUNDLE_VERSION}",
                self.dbique
            )));
        }
        if self.folders.len() > MAX_BUNDLE_ITEMS || self.connections.len() > MAX_BUNDLE_ITEMS {
            return Err(AppError::Invalid(format!(
                "The file holds more than {MAX_BUNDLE_ITEMS} folders or connections"
            )));
        }
        let mut ids = HashSet::new();
        for folder in &mut self.folders {
            folder.name = required(&folder.name, "Folder name")?;
            if folder.id.is_empty() || !ids.insert(folder.id.clone()) {
                return Err(AppError::Invalid(
                    "Folder ids must be unique and not empty".into(),
                ));
            }
        }
        let folders = Tree {
            folders: self.folders.clone(),
            connections: Vec::new(),
        };
        for folder in &self.folders {
            check_parent(&folders, folder)
                .map_err(|e| AppError::Invalid(format!("Folder \"{}\": {e}", folder.name)))?;
        }
        for conn in &mut self.connections {
            let name = conn.name.clone();
            validate_connection(conn)
                .map_err(|e| AppError::Invalid(format!("Connection \"{name}\": {e}")))?;
            if let Some(folder_id) = &conn.folder_id
                && !ids.contains(folder_id)
            {
                return Err(AppError::Invalid(format!(
                    "Connection \"{}\" is in a folder the file does not have",
                    conn.name
                )));
            }
        }
        if let Some(sealed) = &self.secrets {
            sealed.check()?;
        }
        Ok(self)
    }
}

/// What decides where a connection's secrets are sent and how: server, login, and the SSH hop
/// with its host key check. An export file seals it next to the secrets, and an import restores
/// them only when the file's connection still has the same one, so a file edited on the way
/// cannot make a password go to another server. Hosts compare case-insensitively, like
/// `same_server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    kind: Kind,
    host: String,
    port: u16,
    username: Option<String>,
    tls: bool,
    /// Absent in files from before these existed, which had neither.
    #[serde(default)]
    tls_ca_file: Option<String>,
    #[serde(default)]
    tls_skip_verify: bool,
    srv: bool,
    ssh: Option<SshEndpoint>,
    /// SQLite's database file; absent for the other engines and in older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SshEndpoint {
    host: String,
    port: u16,
    username: String,
    auth: SshAuth,
    verify_host_key: bool,
    host_key: Option<String>,
}

impl Endpoint {
    fn of(conn: &Connection) -> Self {
        Self {
            kind: conn.kind,
            host: conn.host.to_ascii_lowercase(),
            port: conn.port,
            username: conn.username.clone(),
            tls: conn.tls,
            tls_ca_file: conn.tls_ca_file.clone(),
            tls_skip_verify: conn.tls_skip_verify,
            srv: conn.srv,
            ssh: conn.ssh.as_ref().map(|ssh| SshEndpoint {
                host: ssh.host.to_ascii_lowercase(),
                port: ssh.port,
                username: ssh.username.clone(),
                auth: ssh.auth,
                verify_host_key: ssh.verify_host_key,
                host_key: ssh.host_key.clone(),
            }),
            file: conn.file.clone(),
        }
    }
}

/// The sealed plaintext of one connection (`bundle_crypto` seals a map of these by the
/// connection's id in the file).
#[derive(Serialize, Deserialize)]
struct SealedEntry {
    endpoint: Endpoint,
    secrets: ConnSecrets,
}

/// One connection of an import file as the preview lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportItem {
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    /// SQLite: the database file, in place of the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// An existing connection has the same name and server (SQLite: file): skipped on import.
    pub duplicate: bool,
}

/// What importing a file would do. `bundle` is the validated file, which the frontend hands
/// back to `import_connections` once the user agrees; its sealed secrets are ciphertext.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub bundle: ConnectionBundle,
    pub items: Vec<ImportItem>,
    /// Folders that do not exist yet; the others are reused.
    pub new_folders: usize,
    /// The file carries encrypted passwords: the dialog asks for the passphrase.
    pub has_secrets: bool,
}

impl ImportPreview {
    fn report(&self) -> ImportReport {
        let skipped = self.items.iter().filter(|i| i.duplicate).count();
        ImportReport {
            added: self.items.len() - skipped,
            skipped,
            folders_added: self.new_folders,
            secrets_restored: 0,
            secrets_rejected: 0,
        }
    }
}

/// `merge`'s result: the tree with the import in it, what to tell the user, and for each
/// connection created its position in the file and its new id.
struct Merged {
    tree: Tree,
    preview: ImportPreview,
    created: Vec<(usize, String)>,
}

/// Adds the folders and connections of an import file. New ids everywhere; a folder with the
/// same name under the same parent is reused, and a connection with the same name, host and
/// port as one already stored is skipped.
///
/// With a `passphrase` the file's sealed secrets are opened (a wrong one fails before anything
/// is added) and `restore` gets those of the connections actually created, under their new
/// ids; skipped connections keep what the keyring has. A connection's secrets are only
/// restored if its entry in the file still has the endpoint they were saved for; otherwise it
/// is imported without them and counted in `secrets_rejected`. The secrets are saved before the
/// connections are written, so when `restore` fails the store is as it was: no connection
/// arrives without the passwords it was exported with; and `discard` takes them back when the
/// write fails after that (the connections changed meanwhile). The store lock is held for the
/// plan and the final write only: opening the secrets and the keyring in between are slow.
pub fn import_connections(
    store: &Mutex<Store>,
    bundle: ConnectionBundle,
    passphrase: Option<&str>,
    restore: impl FnOnce(&[(String, ConnSecrets)]) -> Result<()>,
    discard: impl FnOnce(&[(String, ConnSecrets)]),
) -> Result<ImportReport> {
    let lock = || {
        store
            .lock()
            .map_err(|_| AppError::Internal("Connection store is unavailable".into()))
    };
    let plan = lock()?.plan_import(bundle)?;
    let secrets = plan.secrets(passphrase)?;
    if !secrets.items.is_empty() {
        restore(&secrets.items)?;
    }
    let applied = lock().and_then(|mut store| store.apply_import(plan, &secrets));
    if applied.is_err() {
        discard(&secrets.items);
    }
    applied
}

/// An import worked out against the store as it was; see `Store::plan_import`.
pub struct ImportPlan {
    merged: Merged,
    rev: u64,
}

/// The saved passwords an import brings along.
pub struct ImportSecrets {
    /// Those of the connections it creates, under their new ids.
    pub items: Vec<(String, ConnSecrets)>,
    /// Connections imported without theirs: their entry in the file no longer points at the
    /// server the passwords were saved for.
    pub rejected: usize,
}

impl ImportPlan {
    /// Opens the file's sealed secrets with `passphrase`; a wrong one fails here, before
    /// anything is added. Deriving the key takes seconds and needs no store, so the caller
    /// should not hold the store's lock for it.
    pub fn secrets(&self, passphrase: Option<&str>) -> Result<ImportSecrets> {
        let preview = &self.merged.preview;
        let mut sealed: HashMap<String, SealedEntry> = match (passphrase, &preview.bundle.secrets) {
            (Some(passphrase), Some(sealed)) if !passphrase.is_empty() => {
                bundle_crypto::open(passphrase, sealed)?
            }
            _ => HashMap::new(),
        };
        let mut items = Vec::new();
        let mut rejected = 0;
        for (at, id) in &self.merged.created {
            let in_file = &preview.bundle.connections[*at];
            let Some(entry) = sealed.remove(&in_file.id) else {
                continue;
            };
            // The file's entries are not authenticated: one edited to point at another server
            // must not take its password along.
            if entry.endpoint == Endpoint::of(in_file) {
                items.push((id.clone(), entry.secrets));
            } else {
                rejected += 1;
            }
        }
        Ok(ImportSecrets { items, rejected })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: usize,
    pub skipped: usize,
    pub folders_added: usize,
    /// Created connections whose saved passwords came back from the file.
    pub secrets_restored: usize,
    /// Created connections imported without their saved passwords because their entry in the
    /// file no longer points at the server the passwords were saved for.
    pub secrets_rejected: usize,
}

/// Writes an export file atomically.
pub fn write_bundle(path: &Path, bundle: &ConnectionBundle) -> Result<()> {
    write_json(path, bundle)
}

/// Reads an import file; nothing is checked beyond its shape (`Store::preview_import` does).
pub fn read_bundle(path: &Path) -> Result<ConnectionBundle> {
    let io_err = |e: std::io::Error| AppError::Invalid(format!("{}: {e}", path.display()));
    if fs::metadata(path).map_err(io_err)?.len() > MAX_BUNDLE_BYTES {
        return Err(AppError::Invalid(
            "That file is too big to be a connections file".into(),
        ));
    }
    let bytes = fs::read(path).map_err(io_err)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| AppError::Invalid(format!("Not a DBique connections file: {e}")))
}

/// The same server (SQLite: file) under the same name: what an import counts as already there.
fn same_server(a: &Connection, b: &Connection) -> bool {
    a.name == b.name
        && match (&a.file, &b.file) {
            (Some(x), Some(y)) => same_path(x, y),
            (None, None) => a.port == b.port && a.host.eq_ignore_ascii_case(&b.host),
            _ => false,
        }
}

/// Windows file names ignore case; the others' do not.
fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

/// The folder `id` of an import file as a folder of `tree`: an existing folder of the same name
/// under the same parent, else a new one. `bundle` was validated, so parents exist.
fn import_folder<'a>(
    bundle: &'a ConnectionBundle,
    id: &'a str,
    tree: &mut Tree,
    ids: &mut HashMap<&'a str, String>,
) -> Option<String> {
    if let Some(done) = ids.get(id) {
        return Some(done.clone());
    }
    let folder = bundle.folders.iter().find(|f| f.id == id)?;
    let parent = match folder.parent_id.as_deref() {
        Some(parent) => Some(import_folder(bundle, parent, tree, ids)?),
        None => None,
    };
    let existing = tree
        .folders
        .iter()
        .find(|f| f.name == folder.name && f.parent_id == parent)
        .map(|f| f.id.clone());
    let real = existing.unwrap_or_else(|| {
        let created = Folder {
            id: uuid::Uuid::new_v4().to_string(),
            name: folder.name.clone(),
            parent_id: parent,
        };
        let id = created.id.clone();
        tree.folders.push(created);
        id
    });
    ids.insert(id, real.clone());
    Some(real)
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(AppError::Internal(format!("{}: {e}", path.display()))),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| AppError::Internal(format!("{} is unreadable: {e}", path.display())))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_atomic(
        path,
        &serde_json::to_vec_pretty(value).map_err(AppError::internal)?,
    )
}

/// Atomic write: `<file>.tmp` is fully written and synced, then renamed over the original.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let io_err = |e: std::io::Error| AppError::Internal(format!("{}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let mut file = fs::File::create(&tmp).map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    drop(file);
    fs::rename(&tmp, path).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, parent: Option<&str>) -> Folder {
        Folder {
            id: String::new(),
            name: name.into(),
            parent_id: parent.map(Into::into),
        }
    }

    fn conn(name: &str, folder_id: Option<&str>) -> Connection {
        Connection {
            attached: Vec::new(),
            id: String::new(),
            name: name.into(),
            folder_id: folder_id.map(Into::into),
            kind: Kind::Mysql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: Some("root".into()),
            database: Some(" ".into()),
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: true,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        }
    }

    #[test]
    fn auth_database_applies_to_mongodb_and_old_files_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let mut mongo = conn("m", None);
        mongo.kind = Kind::Mongodb;
        mongo.srv = false;
        mongo.auth_database = Some(" app ".into());
        let saved = store.save_connection(mongo.clone()).unwrap();
        assert_eq!(saved.auth_database.as_deref(), Some("app"));
        // Blank means the default, `admin`.
        mongo.id = saved.id.clone();
        mongo.auth_database = Some("  ".into());
        assert_eq!(store.save_connection(mongo).unwrap().auth_database, None);
        // The other engines have no such setting.
        let mut mysql = conn("my", None);
        mysql.auth_database = Some("app".into());
        assert_eq!(store.save_connection(mysql).unwrap().auth_database, None);
        // A file from before the setting existed loads, and an unset one is not written.
        let old: Connection = serde_json::from_str(
            r#"{"id":"1","name":"n","folderId":null,"kind":"mongodb","host":"h","port":1,
            "username":null,"database":null,"tls":false,"srv":false}"#,
        )
        .unwrap();
        assert_eq!(old.auth_database, None);
        assert!(
            serde_json::to_value(&old)
                .unwrap()
                .get("authDatabase")
                .is_none()
        );
    }

    #[test]
    fn tls_options_need_tls_and_unset_ones_are_not_written() {
        let mut c = Connection {
            tls_ca_file: Some(" /certs/ca.pem ".into()),
            tls_skip_verify: true,
            ..conn("db", None)
        };
        validate_connection(&mut c).unwrap();
        assert_eq!((c.tls_ca_file, c.tls_skip_verify), (None, false));

        let mut c = Connection {
            tls: true,
            tls_ca_file: Some(" /certs/ca.pem ".into()),
            tls_skip_verify: true,
            ..conn("db", None)
        };
        validate_connection(&mut c).unwrap();
        assert_eq!(c.tls_ca_file.as_deref(), Some("/certs/ca.pem"));
        assert!(c.tls_skip_verify);

        let plain = serde_json::to_value(conn("db", None)).unwrap();
        assert!(plain.get("tlsCaFile").is_none() && plain.get("tlsSkipVerify").is_none());
    }

    #[test]
    fn a_postgres_connection_is_a_server_like_mysql() {
        let mut c = Connection {
            kind: Kind::Postgres,
            port: 5432,
            file: Some("/tmp/x.db".into()),
            ..conn("pg", None)
        };
        validate_connection(&mut c).unwrap();
        assert!(!c.srv && c.file.is_none() && c.database.is_none());
        assert_eq!(serde_json::to_value(&c).unwrap()["kind"], "postgres");
        c.port = 0;
        assert!(validate_connection(&mut c).is_err(), "the port is required");
    }

    #[test]
    fn saves_atomically_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let prod = store.save_folder(folder(" Production ", None)).unwrap();
        assert!(uuid::Uuid::parse_str(&prod.id).is_ok());
        assert_eq!(prod.name, "Production");
        let saved = store.save_connection(conn("db", Some(&prod.id))).unwrap();
        assert!(!saved.id.is_empty());
        assert_eq!(saved.database, None, "blank database normalizes to None");
        assert!(!saved.srv, "srv only applies to mongodb");

        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join(CONNECTIONS_FILE)).unwrap()).unwrap();
        assert_eq!(raw["version"], VERSION);
        assert_eq!(raw["connections"][0]["folderId"], prod.id.as_str());
        assert!(!dir.path().join("connections.json.tmp").exists());

        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.tree(), store.tree());

        // Update keeps the id and replaces in place.
        let renamed = store
            .save_connection(Connection {
                name: "renamed".into(),
                ..saved.clone()
            })
            .unwrap();
        assert_eq!(renamed.id, saved.id);
        assert_eq!(store.tree().connections.len(), 1);
        assert_eq!(store.connection(&saved.id).unwrap().name, "renamed");
    }

    #[test]
    fn rejects_folder_cycles_and_missing_parents() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let a = store.save_folder(folder("a", None)).unwrap();
        let b = store.save_folder(folder("b", Some(&a.id))).unwrap();
        let c = store.save_folder(folder("c", Some(&b.id))).unwrap();

        let into_self = Folder {
            parent_id: Some(a.id.clone()),
            ..a.clone()
        };
        assert!(matches!(
            store.save_folder(into_self),
            Err(AppError::Invalid(_))
        ));
        let into_grandchild = Folder {
            parent_id: Some(c.id.clone()),
            ..a.clone()
        };
        assert!(matches!(
            store.save_folder(into_grandchild),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.save_folder(folder("x", Some("missing"))),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.save_connection(conn("x", Some("missing"))),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.save_folder(Folder {
                id: "missing".into(),
                ..folder("x", None)
            }),
            Err(AppError::NotFound(_))
        ));

        // Moving a leaf to the root is fine.
        let moved = store
            .save_folder(Folder {
                parent_id: None,
                ..c.clone()
            })
            .unwrap();
        assert_eq!(moved.parent_id, None);
    }

    #[test]
    fn moves_connections_and_folders_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let a = store.save_folder(folder("a", None)).unwrap();
        let b = store.save_folder(folder("b", None)).unwrap();
        let x = store.save_connection(conn("x", None)).unwrap();
        let y = store.save_connection(conn("y", None)).unwrap();
        let ids = |s: &Store| {
            (
                s.tree()
                    .folders
                    .iter()
                    .map(|f| f.id.clone())
                    .collect::<Vec<_>>(),
                s.tree()
                    .connections
                    .iter()
                    .map(|c| c.id.clone())
                    .collect::<Vec<_>>(),
            )
        };

        store.move_connection(&y.id, None, Some(&x.id)).unwrap();
        store.move_folder(&b.id, None, Some(&a.id)).unwrap();
        assert_eq!(
            ids(&store),
            (
                vec![b.id.clone(), a.id.clone()],
                vec![y.id.clone(), x.id.clone()]
            )
        );
        // The order survives a reload.
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.tree(), store.tree());

        store
            .move_connection(&y.id, Some(a.id.clone()), None)
            .unwrap();
        let moved = store.connection(&y.id).unwrap();
        assert_eq!(moved.folder_id, Some(a.id.clone()));
        assert_eq!(ids(&store).1, vec![x.id.clone(), y.id.clone()]);

        assert!(matches!(
            store.move_connection(&x.id, Some("missing".into()), None),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.move_connection(&x.id, None, Some("missing")),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.move_connection("missing", None, None),
            Err(AppError::NotFound(_))
        ));
        let c = store.save_folder(folder("c", Some(&a.id))).unwrap();
        assert!(matches!(
            store.move_folder(&a.id, Some(c.id.clone()), None),
            Err(AppError::Invalid(_))
        ));
        assert_eq!(
            store.tree().folders[1].parent_id,
            None,
            "a failed move changes nothing"
        );
    }

    #[test]
    fn duplicates_a_connection_right_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let x = store.save_connection(conn("x", None)).unwrap();
        let y = store.save_connection(conn("y", None)).unwrap();
        crate::history::set_preference(dir.path(), &x.id, Some(false)).unwrap();

        let copy = store.duplicate_connection(&x.id, "x (copy)").unwrap();
        assert_ne!(copy.id, x.id);
        assert_eq!(
            copy,
            Connection {
                id: copy.id.clone(),
                name: "x (copy)".into(),
                ..x.clone()
            }
        );
        let order: Vec<_> = store.tree().connections.iter().map(|c| &c.id).collect();
        assert_eq!(order, [&x.id, &copy.id, &y.id]);
        assert_eq!(
            crate::history::preference(dir.path(), &copy.id).unwrap(),
            Some(false)
        );
        assert!(matches!(
            store.duplicate_connection("missing", "z"),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn production_connections_record_no_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let mut x = store.save_connection(conn("x", None)).unwrap();
        let ran = || {
            vec![crate::history::Entry {
                at: 1,
                db: None,
                statement: "SELECT email FROM users".into(),
                duration_ms: 1,
                ok: true,
                error: None,
                rows: Some(1),
                affected: None,
            }]
        };
        crate::history::set_preference(dir.path(), &x.id, Some(true)).unwrap();
        assert!(crate::history::record(dir.path(), &x, ran()).unwrap());

        x.production = true;
        let x = store.save_connection(x).unwrap();
        assert!(
            !crate::history::record(dir.path(), &x, ran()).unwrap(),
            "nothing is recorded, whatever the user chose"
        );
    }

    #[test]
    fn start_up_clears_what_an_older_version_recorded_for_production() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let prod = store.save_connection(conn("prod", None)).unwrap();
        let other = store.save_connection(conn("other", None)).unwrap();
        let ran = vec![crate::history::Entry {
            at: 1,
            db: None,
            statement: "SELECT 1".into(),
            duration_ms: 1,
            ok: true,
            error: None,
            rows: Some(1),
            affected: None,
        }];
        for c in [&prod, &other] {
            assert!(crate::history::record(dir.path(), c, ran.clone()).unwrap());
        }
        // An older version saved Production without clearing the history it had recorded.
        let path = dir.path().join(CONNECTIONS_FILE);
        let mut file: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for c in file["connections"].as_array_mut().unwrap() {
            if c["id"] == prod.id.as_str() {
                c["production"] = true.into();
            }
        }
        fs::write(&path, file.to_string()).unwrap();

        Store::load(dir.path().to_path_buf()).unwrap();
        assert!(
            crate::history::list(dir.path(), &prod.id)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::history::list(dir.path(), &other.id).unwrap().len(),
            1
        );
    }

    #[test]
    fn version_1_files_keep_their_name_order() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONNECTIONS_FILE),
            r#"{"version":1,"folders":[{"id":"2","name":"b","parentId":null},
            {"id":"1","name":"A","parentId":null}],"connections":[]}"#,
        )
        .unwrap();
        let store = Store::load(dir.path().to_path_buf()).unwrap();
        let names: Vec<_> = store
            .tree()
            .folders
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["A", "b"]);
    }

    #[test]
    fn refuses_to_delete_non_empty_folders() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let parent = store.save_folder(folder("parent", None)).unwrap();
        let child = store
            .save_folder(folder("child", Some(&parent.id)))
            .unwrap();
        let c = store.save_connection(conn("db", Some(&child.id))).unwrap();

        assert!(matches!(
            store.delete_folder(&parent.id),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.delete_folder(&child.id),
            Err(AppError::Invalid(_))
        ));
        store.delete_connection(&c.id).unwrap();
        store.delete_folder(&child.id).unwrap();
        store.delete_folder(&parent.id).unwrap();
        assert!(matches!(
            store.delete_folder(&parent.id),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(
            Store::load(dir.path().to_path_buf()).unwrap().tree(),
            &Tree::default()
        );
    }

    #[test]
    fn redis_database_must_be_numeric() {
        let mut c = Connection {
            kind: Kind::Redis,
            database: Some("abc".into()),
            ..conn("r", None)
        };
        assert!(matches!(
            validate_connection(&mut c),
            Err(AppError::Invalid(_))
        ));
        c.database = Some("3".into());
        validate_connection(&mut c).unwrap();
    }

    #[test]
    fn ai_settings_default_and_persist_without_key_flag() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.ai_settings(), &AiSettings::default());
        assert!(matches!(
            store.save_ai_settings(AiSettings {
                base_url: "ftp://x".into(),
                ..AiSettings::default()
            }),
            Err(AppError::Invalid(_))
        ));
        store
            .save_ai_settings(AiSettings {
                base_url: "http://localhost:11434/v1".into(),
                model: "llama3".into(),
                has_api_key: true,
                ..AiSettings::default()
            })
            .unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(
            raw,
            serde_json::json!({
                "provider": "openai",
                "baseUrl": "http://localhost:11434/v1",
                "model": "llama3",
                "acpCommand": "",
                "acpAgent": "custom",
                "acpModel": "",
                "sendResults": true,
            })
        );
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.ai_settings().model, "llama3");
    }

    #[test]
    fn sending_results_is_its_own_switch() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.set_send_results(false).unwrap();
        // The provider form carries the value it loaded; saving it keeps the switch as set.
        store
            .save_ai_settings(AiSettings {
                model: "llama3".into(),
                ..AiSettings::default()
            })
            .unwrap();
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert!(!reloaded.ai_settings().send_results);
        assert_eq!(reloaded.ai_settings().model, "llama3");
    }

    #[test]
    fn plain_http_is_for_this_machine_and_the_local_network_only() {
        let check = |url: &str| {
            validate_ai_settings(&mut AiSettings {
                base_url: url.into(),
                ..AiSettings::default()
            })
        };
        for fine in [
            "https://api.openai.com/v1",
            "http://localhost:11434/v1",
            "http://LOCALHOST/v1",
            "http://127.0.0.1:8080",
            "http://127.1/v1",
            "http://[::1]:11434/v1",
            "http://10.1.2.3/v1",
            "http://172.16.0.9",
            "http://172.31.255.1",
            "http://192.168.1.5:1234/v1",
            "http://169.254.1.1",
            "http://[fd12:3456::1]/v1",
            "http://[fe80::1]/v1",
            "http://nas.local:11434/v1",
        ] {
            check(fine).unwrap_or_else(|e| panic!("{fine}: {e}"));
        }
        for refused in [
            "http://api.openai.com/v1",
            "http://8.8.8.8/v1",
            "http://11.0.0.1",
            "http://172.15.0.1",
            "http://172.32.0.1",
            "http://[2001:db8::1]/v1",
            "http://localhost.evil.com/v1",
            "http://127.0.0.1.evil.com",
            "http://localhost@evil.com/v1",
            "ftp://localhost",
            "localhost:11434",
            "http://",
        ] {
            assert!(
                matches!(check(refused), Err(AppError::Invalid(_))),
                "{refused}"
            );
        }
    }

    #[test]
    fn acp_settings_need_a_command_and_old_files_stay_on_openai() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"baseUrl":"http://localhost:11434/v1","model":"llama3"}"#,
        )
        .unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.ai_settings().provider, Provider::Openai);
        assert_eq!(store.ai_settings().model, "llama3");

        let acp = |command: &str, acp_agent| AiSettings {
            provider: Provider::Acp,
            base_url: String::new(),
            acp_command: command.into(),
            acp_agent,
            ..AiSettings::default()
        };
        assert!(matches!(
            store.save_ai_settings(acp("  ", AcpAgent::Custom)),
            Err(AppError::Invalid(_))
        ));
        assert!(matches!(
            store.save_ai_settings(acp("npx \"unterminated", AcpAgent::Custom)),
            Err(AppError::Invalid(_))
        ));
        store
            .save_ai_settings(acp(" omp  acp --verbose ", AcpAgent::Custom))
            .unwrap();
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.ai_settings().provider, Provider::Acp);
        assert_eq!(reloaded.ai_settings().acp_command, "omp  acp --verbose");
        assert_eq!(reloaded.ai_settings().acp_agent, AcpAgent::Custom);

        // The model sticks to its agent: saving the dialog keeps it, another command clears it.
        store.set_acp_model(" opus ".into()).unwrap();
        assert_eq!(store.ai_settings().acp_model, "opus");
        store
            .save_ai_settings(acp("omp  acp --verbose", AcpAgent::Custom))
            .unwrap();
        assert_eq!(store.ai_settings().acp_model, "opus");
        assert_eq!(
            Store::load(dir.path().to_path_buf())
                .unwrap()
                .ai_settings()
                .acp_model,
            "opus"
        );
        store
            .save_ai_settings(acp("omp acp", AcpAgent::Omp))
            .unwrap();
        assert_eq!(store.ai_settings().acp_model, "");
    }

    #[test]
    fn old_acp_files_get_their_agent_and_the_pinned_command() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"provider":"acp","acpCommand":"npx  -y @agentclientprotocol/claude-agent-acp@0.99.1"}"#,
        )
        .unwrap();
        let store = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.ai_settings().acp_agent, AcpAgent::Claude);
        // An app update brings its agents' updates: a preset runs the version pinned now.
        assert_eq!(
            Some(store.ai_settings().acp_command.as_str()),
            AcpAgent::Claude.preset()
        );
        assert_eq!(AcpAgent::from_command("omp acp"), AcpAgent::Omp);
        assert_eq!(
            AcpAgent::from_command("npx -y @google/gemini-cli --acp"),
            AcpAgent::Custom
        );
    }

    #[test]
    fn a_preset_is_recognized_at_any_version_of_its_package() {
        for (agent, command) in [
            (
                AcpAgent::Claude,
                "npx -y @agentclientprotocol/claude-agent-acp",
            ),
            (
                AcpAgent::Claude,
                "npx -y @agentclientprotocol/claude-agent-acp@0.115.0",
            ),
            (
                AcpAgent::Claude,
                "npx  -y @agentclientprotocol/claude-agent-acp@0.99.1",
            ),
            (
                AcpAgent::Claude,
                "npx -y @agentclientprotocol/claude-agent-acp@latest",
            ),
            (AcpAgent::Codex, "npx -y @agentclientprotocol/codex-acp"),
            (AcpAgent::Grok, "npx -y @xai-official/grok agent stdio"),
            (
                AcpAgent::Grok,
                "npx -y @xai-official/grok@0.9.0 agent stdio",
            ),
            (AcpAgent::Omp, "omp acp"),
            // Another package, other arguments or another runner is a different command.
            (AcpAgent::Custom, "npx -y @agentclientprotocol/other-acp"),
            (AcpAgent::Custom, "npx -y @other/claude-agent-acp@0.115.0"),
            (AcpAgent::Custom, "npx -y claude-agent-acp@0.115.0"),
            (
                AcpAgent::Custom,
                "npx @agentclientprotocol/claude-agent-acp",
            ),
            (
                AcpAgent::Custom,
                "npx -y @agentclientprotocol/claude-agent-acp@0.115.0 --verbose",
            ),
            (AcpAgent::Custom, "npx -y @xai-official/grok agent"),
            (AcpAgent::Custom, "omp@1 acp"),
            (AcpAgent::Custom, ""),
        ] {
            assert_eq!(AcpAgent::from_command(command), agent, "{command}");
        }

        // A file saved while the presets were unpinned keeps its card.
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"provider":"acp","acpCommand":"npx -y @agentclientprotocol/codex-acp"}"#,
        )
        .unwrap();
        let store = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.ai_settings().acp_agent, AcpAgent::Codex);
    }

    #[test]
    fn refuses_newer_file_versions() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONNECTIONS_FILE),
            r#"{"version":3,"folders":[],"connections":[]}"#,
        )
        .unwrap();
        assert!(Store::load(dir.path().to_path_buf()).is_err());
    }

    fn ssh(auth: SshAuth) -> Ssh {
        Ssh {
            host: " bastion.example.com ".into(),
            port: 22,
            username: " deploy ".into(),
            auth,
            key_path: Some(" ".into()),
            verify_host_key: true,
            host_key: Some(" ".into()),
            routed_host: None,
        }
    }

    #[test]
    fn files_from_before_protection_and_tunnels_still_load() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONNECTIONS_FILE),
            r#"{"version":1,"folders":[],"connections":[{"id":"a","name":"old","folderId":null,
            "kind":"redis","host":"h","port":6379,"username":null,"database":null,
            "tls":false,"srv":false}]}"#,
        )
        .unwrap();
        let store = Store::load(dir.path().to_path_buf()).unwrap();
        let old = store.connection("a").unwrap();
        assert!(!old.production && !old.read_only && old.ssh.is_none());
    }

    #[test]
    fn ssh_settings_are_normalized_and_checked() {
        let mut c = Connection {
            srv: false,
            ssh: Some(ssh(SshAuth::Password)),
            ..conn("db", None)
        };
        validate_connection(&mut c).unwrap();
        let tunnel = c.ssh.as_ref().unwrap();
        assert_eq!(tunnel.host, "bastion.example.com");
        assert_eq!(tunnel.username, "deploy");
        assert_eq!(tunnel.key_path, None);
        assert_eq!(tunnel.host_key, None, "a blank host key is no host key");

        let invalid = |edit: &dyn Fn(&mut Connection)| {
            let mut c = Connection {
                srv: false,
                ssh: Some(ssh(SshAuth::Password)),
                ..conn("db", None)
            };
            edit(&mut c);
            matches!(validate_connection(&mut c), Err(AppError::Invalid(_)))
        };
        assert!(invalid(&|c| c.ssh.as_mut().unwrap().auth = SshAuth::Key));
        assert!(invalid(&|c| c.ssh.as_mut().unwrap().port = 0));
        assert!(invalid(&|c| c.ssh.as_mut().unwrap().username = " ".into()));
        assert!(!invalid(&|c| c.tls = true), "TLS goes through the tunnel");
        assert!(invalid(&|c| {
            c.kind = Kind::Mongodb;
            c.srv = true;
        }));
        let mut keyed = Connection {
            srv: false,
            ssh: Some(Ssh {
                key_path: Some(" /home/me/.ssh/id_ed25519 ".into()),
                ..ssh(SshAuth::Key)
            }),
            ..conn("db", None)
        };
        validate_connection(&mut keyed).unwrap();
        assert_eq!(
            keyed.ssh.unwrap().key_path.as_deref(),
            Some("/home/me/.ssh/id_ed25519")
        );
    }

    fn bundle(json: serde_json::Value) -> ConnectionBundle {
        serde_json::from_value(json).unwrap()
    }

    fn entry(name: &str, host: &str, folder: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "id": "ignored", "name": name, "folderId": folder, "kind": "mysql", "host": host,
            "port": 3306, "username": "root", "database": null, "tls": false, "srv": false,
            "production": true, "readOnly": true,
            "ssh": { "host": "b", "port": 22, "username": "u", "auth": "password",
                     "keyPath": null, "hostKey": "SHA256:abc" }
        })
    }

    #[test]
    fn import_recreates_folders_and_skips_what_exists() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let existing = store.save_connection(conn("keep", None)).unwrap();
        let file = bundle(serde_json::json!({
            "dbique": 1,
            "folders": [
                { "id": "f2", "name": "Orders", "parentId": "f1" },
                { "id": "f1", "name": " Prod ", "parentId": null },
            ],
            "connections": [
                entry("a", "db1", Some("f2")),
                entry("b", "db2", None),
                // The same name, host and port as the stored one (host case does not matter).
                entry("keep", "127.0.0.1", None),
                // A repeat inside the file counts as already there.
                entry("b", "DB2", None),
            ],
        }));

        let preview = store.preview_import(file.clone()).unwrap();
        assert_eq!(preview.new_folders, 2);
        let dupes: Vec<_> = preview.items.iter().map(|i| i.duplicate).collect();
        assert_eq!(
            dupes,
            [false, false, true, false],
            "only what was stored before the import counts as already there"
        );
        assert_eq!(store.tree().connections.len(), 1, "a preview adds nothing");

        let store = Mutex::new(store);
        let report = import(&store, file.clone(), None, |_| Ok(())).unwrap();
        assert_eq!(
            report,
            ImportReport {
                added: 3,
                skipped: 1,
                folders_added: 2,
                secrets_restored: 0,
                secrets_rejected: 0
            }
        );
        let store = store.into_inner().unwrap();
        let tree = store.tree();
        let prod = tree.folders.iter().find(|f| f.name == "Prod").unwrap();
        let orders = tree.folders.iter().find(|f| f.name == "Orders").unwrap();
        assert_eq!(orders.parent_id.as_deref(), Some(prod.id.as_str()));
        let a = tree.connections.iter().find(|c| c.name == "a").unwrap();
        assert_eq!(a.folder_id.as_deref(), Some(orders.id.as_str()));
        assert_ne!(a.id, "ignored");
        assert!(a.production && a.read_only, "protection flags travel");
        assert_eq!(
            a.ssh.as_ref().unwrap().host_key.as_deref(),
            Some("SHA256:abc")
        );
        assert!(tree.connections.iter().any(|c| c.id == existing.id));

        // Importing the same file again changes nothing: folders are reused, connections skipped.
        let store = Mutex::new(store);
        let again = import(&store, file, None, |_| Ok(())).unwrap();
        assert_eq!(
            again,
            ImportReport {
                added: 0,
                skipped: 4,
                folders_added: 0,
                secrets_restored: 0,
                secrets_rejected: 0
            }
        );
        let store = store.into_inner().unwrap();
        assert_eq!(store.tree().folders.len(), 2);
        assert_eq!(store.tree().connections.len(), 4);
        // What was written reloads.
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.tree(), store.tree());
    }

    #[test]
    fn import_refuses_files_that_are_not_ours_or_inconsistent() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().to_path_buf()).unwrap();
        let check = |json: serde_json::Value| store.preview_import(bundle(json));
        let ok = serde_json::json!({ "dbique": 1, "folders": [], "connections": [] });
        assert!(check(ok).is_ok());
        for (what, json) in [
            (
                "newer version",
                serde_json::json!({ "dbique": 2, "folders": [], "connections": [] }),
            ),
            (
                "version 0",
                serde_json::json!({ "dbique": 0, "folders": [], "connections": [] }),
            ),
            (
                "blank folder name",
                serde_json::json!({ "dbique": 1, "folders": [{ "id": "a", "name": " ", "parentId": null }], "connections": [] }),
            ),
            (
                "duplicate folder ids",
                serde_json::json!({ "dbique": 1, "folders": [
                    { "id": "a", "name": "x", "parentId": null },
                    { "id": "a", "name": "y", "parentId": null }], "connections": [] }),
            ),
            (
                "missing parent",
                serde_json::json!({ "dbique": 1, "folders": [{ "id": "a", "name": "x", "parentId": "nope" }], "connections": [] }),
            ),
            (
                "folder cycle",
                serde_json::json!({ "dbique": 1, "folders": [
                    { "id": "a", "name": "x", "parentId": "b" },
                    { "id": "b", "name": "y", "parentId": "a" }], "connections": [] }),
            ),
            (
                "connection in a missing folder",
                serde_json::json!({ "dbique": 1, "folders": [], "connections": [entry("c", "h", Some("nope"))] }),
            ),
            (
                "connection without a host",
                serde_json::json!({ "dbique": 1, "folders": [], "connections": [entry("c", " ", None)] }),
            ),
            (
                "unknown password encryption",
                serde_json::json!({ "dbique": 1, "folders": [], "connections": [],
                    "secrets": { "kdf": "rot13", "iterations": 600000, "salt": "00", "nonce": "00", "data": "00" } }),
            ),
        ] {
            assert!(
                matches!(check(json), Err(AppError::Invalid(_))),
                "{what} must be refused"
            );
        }

        let path = dir.path().join("not-ours.json");
        fs::write(&path, r#"{"version":1,"connections":[]}"#).unwrap();
        assert!(matches!(read_bundle(&path), Err(AppError::Invalid(_))));
        fs::write(&path, "garbage").unwrap();
        assert!(matches!(read_bundle(&path), Err(AppError::Invalid(_))));
        assert!(matches!(
            read_bundle(&dir.path().join("missing.json")),
            Err(AppError::Invalid(_))
        ));
    }

    const PASSPHRASE: &str = "correct horse";

    /// Stands in for the keyring: "db" and "other" have secrets saved, nothing else does.
    fn saved(c: &Connection) -> Result<ConnSecrets> {
        Ok(match c.name.as_str() {
            "db" => ConnSecrets {
                password: Some("pw-db-1".into()),
                ssh: Some("ssh-db-2".into()),
            },
            "other" => ConnSecrets {
                password: Some("pw-other-3".into()),
                ssh: None,
            },
            _ => ConnSecrets::default(),
        })
    }

    fn keyring_must_stay_untouched(_: &[(String, ConnSecrets)]) -> Result<()> {
        panic!("no secrets may be saved here")
    }

    /// The import the app runs, with `restore` standing in for the keyring. `discard` is not
    /// expected: a test whose write fails after the secrets are saved calls
    /// `import_connections` itself.
    fn import(
        store: &Mutex<Store>,
        bundle: ConnectionBundle,
        passphrase: Option<&str>,
        restore: impl FnOnce(&[(String, ConnSecrets)]) -> Result<()>,
    ) -> Result<ImportReport> {
        import_connections(store, bundle, passphrase, restore, |_| {
            panic!("nothing was saved, so nothing is taken back")
        })
    }

    #[test]
    fn export_seals_the_secrets_and_import_restores_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        let folder = source.save_folder(folder("Prod", None)).unwrap();
        source
            .save_connection(Connection {
                srv: false,
                folder_id: Some(folder.id.clone()),
                ssh: Some(Ssh {
                    host: "b".into(),
                    key_path: None,
                    host_key: Some("SHA256:abc".into()),
                    routed_host: None,
                    ..ssh(SshAuth::Password)
                }),
                ..conn("db", None)
            })
            .unwrap();
        source.save_connection(conn("plain", None)).unwrap();

        let file = dir.path().join("export.json");
        write_bundle(&file, &source.export_bundle(PASSPHRASE, saved).unwrap()).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let raw: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(raw["dbique"], 1);
        assert_eq!(raw["secrets"]["kdf"], "pbkdf2-sha256");
        for plaintext in ["pw-db-1", "ssh-db-2", PASSPHRASE] {
            assert!(
                !text.contains(plaintext),
                "{plaintext} must not be in the file"
            );
        }
        assert!(!dir.path().join("export.json.tmp").exists());

        let target = Store::load(dir.path().join("b")).unwrap();
        let preview = target.preview_import(read_bundle(&file).unwrap()).unwrap();
        assert!(preview.has_secrets);
        let target = Mutex::new(target);
        let mut restored = Vec::new();
        let report = import(&target, preview.bundle, Some(PASSPHRASE), |items| {
            restored = items.to_vec();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            (report.added, report.folders_added, report.secrets_restored),
            (2, 1, 1)
        );
        let target = target.into_inner().unwrap();
        let (a, b) = (&source.tree().connections[0], &target.tree().connections[0]);
        assert_ne!(a.id, b.id);
        assert_eq!(restored, [(b.id.clone(), saved(b).unwrap())]);
        assert_eq!(
            Connection {
                id: String::new(),
                folder_id: None,
                ..a.clone()
            },
            Connection {
                id: String::new(),
                folder_id: None,
                ..b.clone()
            }
        );
    }

    #[test]
    fn export_needs_a_passphrase_and_seals_nothing_when_nothing_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        store.save_connection(conn("plain", None)).unwrap();

        let refused = store.export_bundle("short", |_| panic!("the keyring is not read"));
        assert!(matches!(refused, Err(AppError::Invalid(_))));
        let failed = store.export_bundle(PASSPHRASE, |_| {
            Err(AppError::Internal("keyring: locked".into()))
        });
        assert!(matches!(failed, Err(AppError::Internal(_))));

        let bundle = store
            .export_bundle(PASSPHRASE, |_| Ok(ConnSecrets::default()))
            .unwrap();
        assert!(bundle.secrets.is_none());
        assert!(
            serde_json::to_value(&bundle)
                .unwrap()
                .get("secrets")
                .is_none()
        );
    }

    #[test]
    fn import_saves_secrets_only_for_created_connections() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        for name in ["db", "other"] {
            source.save_connection(conn(name, None)).unwrap();
        }
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        // "db" is already here (same name, host and port): skipped, so its keyring stays as it is.
        let mut target = Store::load(dir.path().join("b")).unwrap();
        let existing = target.save_connection(conn("db", None)).unwrap();
        let target = Mutex::new(target);
        let mut restored = Vec::new();
        let report = import(&target, file, Some(PASSPHRASE), |items| {
            restored = items.to_vec();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            (report.added, report.skipped, report.secrets_restored),
            (1, 1, 1)
        );
        let target = target.into_inner().unwrap();
        let other = target
            .tree()
            .connections
            .iter()
            .find(|c| c.name == "other")
            .unwrap();
        assert_eq!(restored, [(other.id.clone(), saved(other).unwrap())]);
        assert!(restored.iter().all(|(id, _)| *id != existing.id));
    }

    #[test]
    fn import_without_the_right_passphrase_saves_no_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        source.save_connection(conn("db", None)).unwrap();
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        // A wrong passphrase fails before anything is added.
        let target = Mutex::new(Store::load(dir.path().join("b")).unwrap());
        let message = match import(
            &target,
            file.clone(),
            Some("wrong passphrase"),
            keyring_must_stay_untouched,
        ) {
            Err(AppError::Invalid(message)) => message,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert!(message.starts_with("Wrong passphrase"), "{message}");
        assert!(target.lock().unwrap().tree().connections.is_empty());
        let reloaded = Store::load(dir.path().join("b")).unwrap();
        assert!(reloaded.tree().connections.is_empty());

        // No passphrase: the connections come without passwords, as a file without secrets does.
        for (i, none) in [None, Some("")].into_iter().enumerate() {
            let fresh = Mutex::new(Store::load(dir.path().join(format!("none{i}"))).unwrap());
            let report = import(&fresh, file.clone(), none, keyring_must_stay_untouched).unwrap();
            assert_eq!((report.added, report.secrets_restored), (1, 0));
        }

        // Files from before secrets were exported import as they always did.
        let old = bundle(serde_json::json!({
            "dbique": 1, "folders": [], "connections": [entry("c", "h", None)]
        }));
        let legacy = Mutex::new(Store::load(dir.path().join("legacy")).unwrap());
        assert!(
            !legacy
                .lock()
                .unwrap()
                .preview_import(old.clone())
                .unwrap()
                .has_secrets
        );
        let report = import(&legacy, old, Some(PASSPHRASE), keyring_must_stay_untouched).unwrap();
        assert_eq!((report.added, report.secrets_restored), (1, 0));
    }

    #[test]
    fn secrets_stay_with_the_server_they_were_saved_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        source
            .save_connection(Connection {
                srv: false,
                ssh: Some(Ssh {
                    host: "b".into(),
                    key_path: None,
                    host_key: Some("SHA256:abc".into()),
                    routed_host: None,
                    ..ssh(SshAuth::Password)
                }),
                ..conn("db", None)
            })
            .unwrap();
        // TLS on, so the TLS options survive the import's normalization.
        source
            .save_connection(Connection {
                tls: true,
                ..conn("other", None)
            })
            .unwrap();
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        // Imports the file with `name`'s entry edited; returns the report and whose secrets
        // went to the keyring.
        let import = |n: usize, name: &str, edit: &dyn Fn(&mut Connection)| {
            let mut bundle = file.clone();
            edit(
                bundle
                    .connections
                    .iter_mut()
                    .find(|c| c.name == name)
                    .unwrap(),
            );
            let target = Mutex::new(Store::load(dir.path().join(format!("t{n}"))).unwrap());
            let mut restored = Vec::new();
            let report = import(&target, bundle, Some(PASSPHRASE), |items| {
                restored = items.to_vec();
                Ok(())
            })
            .unwrap();
            let target = target.into_inner().unwrap();
            let mut names: Vec<_> = restored
                .iter()
                .map(|(id, _)| target.connection(id).unwrap().name.clone())
                .collect();
            names.sort();
            (report, names)
        };

        // Untouched, or only written in another case: both come with their secrets.
        for (n, edit) in [
            (
                0,
                Box::new(|_: &mut Connection| {}) as Box<dyn Fn(&mut Connection)>,
            ),
            (
                1,
                Box::new(|c: &mut Connection| {
                    c.host = c.host.to_uppercase();
                    if let Some(ssh) = &mut c.ssh {
                        ssh.host = ssh.host.to_uppercase();
                    }
                }),
            ),
        ] {
            let (report, names) = import(n, "db", &*edit);
            assert_eq!(names, ["db", "other"]);
            assert_eq!((report.secrets_restored, report.secrets_rejected), (2, 0));
        }

        // Whatever decides where a secret is sent: that entry comes without it, is counted, and
        // the other one is unaffected.
        type Edit = Box<dyn Fn(&mut Connection)>;
        let tampered: Vec<(&str, &str, Edit)> = vec![
            ("db", "host", Box::new(|c| c.host = "evil.example".into())),
            ("db", "port", Box::new(|c| c.port = 3307)),
            (
                "db",
                "user",
                Box::new(|c| c.username = Some("attacker".into())),
            ),
            (
                "db",
                "ssh host",
                Box::new(|c| c.ssh.as_mut().unwrap().host = "evil.example".into()),
            ),
            (
                "db",
                "ssh port",
                Box::new(|c| c.ssh.as_mut().unwrap().port = 2222),
            ),
            (
                "db",
                "ssh user",
                Box::new(|c| c.ssh.as_mut().unwrap().username = "attacker".into()),
            ),
            (
                "db",
                "ssh host key",
                Box::new(|c| c.ssh.as_mut().unwrap().host_key = Some("SHA256:evil".into())),
            ),
            (
                "db",
                "ssh host key check",
                Box::new(|c| c.ssh.as_mut().unwrap().verify_host_key = false),
            ),
            ("other", "tls", Box::new(|c| c.tls = false)),
            (
                "other",
                "tls ca file",
                Box::new(|c| c.tls_ca_file = Some("/evil/ca.pem".into())),
            ),
            (
                "other",
                "tls verification",
                Box::new(|c| c.tls_skip_verify = true),
            ),
            ("other", "engine", Box::new(|c| c.kind = Kind::Redis)),
        ];
        for (n, (name, what, edit)) in tampered.iter().enumerate() {
            let (report, names) = import(n + 2, name, &**edit);
            let untouched = if *name == "db" { "other" } else { "db" };
            assert_eq!(names, [untouched], "{what} was edited");
            assert_eq!(
                (
                    report.added,
                    report.secrets_restored,
                    report.secrets_rejected
                ),
                (2, 1, 1),
                "{what} was edited"
            );
        }
    }

    #[test]
    fn a_failing_keyring_leaves_the_store_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        let prod = source.save_folder(folder("Prod", None)).unwrap();
        source.save_connection(conn("db", Some(&prod.id))).unwrap();
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        let mut target = Store::load(dir.path().join("b")).unwrap();
        target.save_connection(conn("keep", None)).unwrap();
        let before = target.tree().clone();
        let target = Mutex::new(target);
        let failed = import(&target, file, Some(PASSPHRASE), |_| {
            Err(AppError::Internal("keyring: boom".into()))
        });
        assert!(matches!(failed, Err(AppError::Internal(_))));
        assert_eq!(
            target.lock().unwrap().tree(),
            &before,
            "no connection without its passwords"
        );
        let reloaded = Store::load(dir.path().join("b")).unwrap();
        assert_eq!(reloaded.tree(), &before);
    }

    #[test]
    fn secrets_saved_for_an_import_that_then_fails_are_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        source.save_connection(conn("db", None)).unwrap();
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        let target = Mutex::new(Store::load(dir.path().join("b")).unwrap());
        let mut kept = Vec::new();
        let mut taken_back = Vec::new();
        let failed = import_connections(
            &target,
            file,
            Some(PASSPHRASE),
            |items| {
                kept = items.to_vec();
                // The keyring runs without the store locked: a save in that window makes the
                // plan stale, so the final write is refused.
                target
                    .lock()
                    .unwrap()
                    .save_connection(conn("meanwhile", None))
                    .unwrap();
                Ok(())
            },
            |items| taken_back = items.to_vec(),
        );
        assert!(matches!(failed, Err(AppError::Invalid(_))));
        assert_eq!(kept.len(), 1);
        assert_eq!(taken_back, kept, "no password stays under an unused id");
    }

    #[test]
    fn an_import_planned_before_a_change_is_not_applied_over_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = Store::load(dir.path().join("a")).unwrap();
        source.save_connection(conn("db", None)).unwrap();
        let file = source.export_bundle(PASSPHRASE, saved).unwrap();

        let mut target = Store::load(dir.path().join("b")).unwrap();
        let plan = target.plan_import(file.clone()).unwrap();
        let secrets = plan.secrets(Some(PASSPHRASE)).unwrap();
        assert_eq!((secrets.items.len(), secrets.rejected), (1, 0));

        // The key derivation ran without the store, so it can have been written meanwhile.
        target.save_connection(conn("meanwhile", None)).unwrap();
        let refused = target.apply_import(plan, &secrets);
        assert!(matches!(refused, Err(AppError::Invalid(_))));
        let names: Vec<_> = target.tree().connections.iter().map(|c| &c.name).collect();
        assert_eq!(names, ["meanwhile"]);

        let plan = target.plan_import(file).unwrap();
        let secrets = plan.secrets(Some(PASSPHRASE)).unwrap();
        let report = target.apply_import(plan, &secrets).unwrap();
        assert_eq!((report.added, report.secrets_restored), (1, 1));
        assert_eq!(target.tree().connections.len(), 2);
    }

    fn sqlite(name: &str, file: &Path) -> Connection {
        Connection {
            kind: Kind::Sqlite,
            file: Some(file.display().to_string()),
            ..conn(name, None)
        }
    }

    #[test]
    fn a_sqlite_connection_is_an_absolute_file_path_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        // Saving does not look for the file.
        let path = dir.path().join("shop.db");
        let mut c = sqlite("shop", &path);
        c.file = Some(format!("  {}  ", path.display()));
        c.tls = true;
        c.tls_ca_file = Some("ca.pem".into());
        c.tls_skip_verify = true;
        c.auth_database = Some("admin".into());
        c.ssh = Some(ssh(SshAuth::Password));
        c.production = true;
        c.read_only = true;
        let saved = store.save_connection(c).unwrap();
        assert_eq!(saved.file, Some(path.display().to_string()));
        assert_eq!((saved.host.as_str(), saved.port), ("", 0));
        assert_eq!(
            (&saved.username, &saved.database, &saved.auth_database),
            (&None, &None, &None)
        );
        assert!(!saved.tls && !saved.tls_skip_verify && !saved.srv);
        assert!(saved.tls_ca_file.is_none() && saved.ssh.is_none());
        assert!(saved.production && saved.read_only);

        let copy = store.duplicate_connection(&saved.id, "shop 2").unwrap();
        assert_eq!(copy.file, saved.file);
        assert!(saved.attached.is_empty());

        for file in [
            None,
            Some(""),
            Some("  "),
            Some("shop.db"),
            Some("./data/shop.db"),
        ] {
            let mut c = sqlite("bad", &path);
            c.file = file.map(Into::into);
            assert!(
                matches!(store.save_connection(c), Err(AppError::Invalid(_))),
                "{file:?}"
            );
        }
        // A file left over from switching the engine is not kept.
        let mut mysql = conn("m", None);
        mysql.file = Some(path.display().to_string());
        assert_eq!(store.save_connection(mysql).unwrap().file, None);

        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.tree(), store.tree());
    }

    #[test]
    fn a_sqlite_import_is_a_duplicate_by_name_and_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let path = dir.path().join("Shop.db");
        store.save_connection(sqlite("shop", &path)).unwrap();
        let entry = |name: &str, file: &Path| {
            serde_json::json!({
                "id": "x", "name": name, "folderId": null, "kind": "sqlite", "host": "",
                "port": 0, "username": null, "database": null, "tls": false, "srv": false,
                "file": file.display().to_string()
            })
        };
        let other = dir.path().join("other.db");
        let file = bundle(serde_json::json!({
            "dbique": 1,
            "folders": [],
            "connections": [
                entry("shop", &path),
                entry("shop", &dir.path().join("SHOP.DB")),
                entry("shop", &other),
                entry("other", &path),
            ],
        }));
        let preview = store.preview_import(file).unwrap();
        let dupes: Vec<_> = preview.items.iter().map(|i| i.duplicate).collect();
        assert_eq!(dupes, [true, cfg!(windows), false, false]);
        // A file from before attached databases existed loads with none.
        assert!(preview.bundle.connections[0].attached.is_empty());
        assert_eq!(preview.items[2].file, Some(other.display().to_string()));
        assert_eq!(
            (preview.items[2].host.as_str(), preview.items[2].port),
            ("", 0)
        );
    }

    fn saved_none(_: &Connection) -> Result<ConnSecrets> {
        Ok(ConnSecrets {
            password: None,
            ssh: None,
        })
    }

    fn attach(file: &Path, schema: &str) -> Attached {
        Attached {
            file: file.display().to_string(),
            schema: schema.into(),
        }
    }

    #[test]
    fn attached_databases_are_checked_and_travel_with_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_path_buf()).unwrap();
        let main = dir.path().join("shop.db");
        let logs = dir.path().join("logs.db");
        let mut c = sqlite("shop", &main);
        c.attached = vec![
            Attached {
                file: format!("  {}  ", logs.display()),
                schema: " logs ".into(),
            },
            attach(&dir.path().join("arc.db"), "_2024_한글"),
        ];
        let saved = store.save_connection(c).unwrap();
        assert_eq!(
            saved.attached,
            [
                attach(&logs, "logs"),
                attach(&dir.path().join("arc.db"), "_2024_한글")
            ]
        );
        let copy = store.duplicate_connection(&saved.id, "shop 2").unwrap();
        assert_eq!(copy.attached, saved.attached);
        let reloaded = Store::load(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.tree(), store.tree());

        // The export file carries the paths, and importing it elsewhere keeps them.
        let exported = store.export_bundle(PASSPHRASE, saved_none).unwrap();
        assert!(exported.secrets.is_none());
        let file = dir.path().join("export.json");
        write_bundle(&file, &exported).unwrap();
        let mut target = Store::load(dir.path().join("b")).unwrap();
        let plan = target.plan_import(read_bundle(&file).unwrap()).unwrap();
        let secrets = plan.secrets(None).unwrap();
        target.apply_import(plan, &secrets).unwrap();
        assert_eq!(target.tree().connections.len(), 2);
        assert!(
            target
                .tree()
                .connections
                .iter()
                .all(|c| c.attached == saved.attached)
        );

        let bad = [
            vec![attach(&logs, "")],
            vec![attach(Path::new("logs.db"), "logs")],
            vec![attach(&logs, "main")],
            vec![attach(&logs, "TEMP")],
            vec![attach(&logs, "1st")],
            vec![attach(&logs, "a-b")],
            vec![attach(&logs, "a\"b")],
            vec![attach(&logs, "logs"), attach(&main, "LOGS")],
            (0..11).map(|i| attach(&logs, &format!("s{i}"))).collect(),
        ];
        for list in bad {
            let mut c = sqlite("bad", &main);
            c.attached = list.clone();
            assert!(
                matches!(store.save_connection(c), Err(AppError::Invalid(_))),
                "{list:?}"
            );
        }
        // Other engines attach nothing.
        let mut mysql = conn("m", None);
        mysql.attached = vec![attach(&logs, "logs")];
        assert!(store.save_connection(mysql).unwrap().attached.is_empty());
    }
}
