//! SSH local port forwarding. A connection behind a bastion gets a listener on
//! 127.0.0.1; every connection to it is carried over one SSH session to the real host and
//! port, so the database drivers just connect to localhost.
//!
//! `russh` is pure Rust and async like the rest of the app. The host key is checked in the
//! handshake, before any password or key signature leaves the machine.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle, Handler};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::error::{AppError, Result};
use crate::store::{Connection, Ssh, SshAuth};

const SSH_TIMEOUT: Duration = Duration::from_secs(10);
/// Quiet tunnels (an idle query tab) would otherwise be dropped by NAT boxes.
const KEEPALIVE: Duration = Duration::from_secs(30);

/// Judges the server's host key during the handshake and remembers what it saw, so the error
/// can name the fingerprint the handshake refused.
struct HostKeys {
    pinned: Option<String>,
    verify: bool,
    seen: Arc<Mutex<Option<String>>>,
}

impl Handler for HostKeys {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fingerprint = fingerprint(key);
        let trusted = !self.verify || self.pinned.as_deref() == Some(fingerprint.as_str());
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(fingerprint);
        }
        Ok(trusted)
    }
}

/// `SHA256:<base64>`, what `ssh-keygen -l` and OpenSSH's first-connect prompt print.
fn fingerprint(key: &PublicKeyOrCertificate) -> String {
    match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256),
        PublicKeyOrCertificate::Certificate(cert) => cert.public_key().fingerprint(HashAlg::Sha256),
    }
    .to_string()
}

/// Connects and does the key exchange. `verify` off accepts any host key. Returns the session
/// and the fingerprint the server presented.
async fn dial(ssh: &Ssh, verify: bool) -> Result<(Handle<HostKeys>, String)> {
    let presented = Arc::new(Mutex::new(None));
    let handler = HostKeys {
        pinned: ssh.host_key.clone(),
        verify,
        seen: Arc::clone(&presented),
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE),
        nodelay: true,
        ..Default::default()
    });
    let connecting = client::connect(config, (ssh.host.as_str(), ssh.port), handler);
    let seen = || presented.lock().ok().and_then(|s| s.clone());
    let handle = match tokio::time::timeout(SSH_TIMEOUT, connecting).await {
        Err(_) => {
            return Err(AppError::Connection(format!(
                "Timed out connecting to the SSH server {}:{}",
                ssh.host, ssh.port
            )));
        }
        Ok(Err(russh::Error::UnknownKey)) => return Err(untrusted(ssh, seen())),
        Ok(Err(e)) => {
            return Err(AppError::Connection(format!(
                "SSH server {}:{}: {e}",
                ssh.host, ssh.port
            )));
        }
        Ok(Ok(handle)) => handle,
    };
    Ok((handle, seen().unwrap_or_default()))
}

/// Why the handshake refused the server's key: a different one than trusted, or none trusted yet.
fn untrusted(ssh: &Ssh, seen: Option<String>) -> AppError {
    let seen = seen.unwrap_or_else(|| "unknown".into());
    AppError::Connection(match &ssh.host_key {
        Some(pinned) => format!(
            "The SSH host key of {} changed: it was {pinned}, the server now presents {seen}. \
             Refusing to connect. If the server was reinstalled on purpose, trust the new key \
             in the connection settings.",
            ssh.host
        ),
        None => format!(
            "The SSH host key of {} ({seen}) is not trusted yet. Open the connection settings \
             and trust it first.",
            ssh.host
        ),
    })
}

/// The fingerprint of the SSH server's host key, for the first-connect trust question. Nothing
/// is trusted and no login is tried.
pub async fn host_key(ssh: &Ssh) -> Result<String> {
    let (handle, fingerprint) = dial(ssh, false).await?;
    // Best effort: dropping the session closes the socket anyway.
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    Ok(fingerprint)
}

async fn read_key(ssh: &Ssh, passphrase: Option<&str>) -> Result<PrivateKey> {
    let path = ssh
        .key_path
        .clone()
        .ok_or_else(|| AppError::Invalid("SSH private key file is required".into()))?;
    let passphrase = passphrase.filter(|p| !p.is_empty()).map(str::to_owned);
    // Decrypting a protected key spends a noticeable amount of CPU.
    tokio::task::spawn_blocking(move || {
        russh::keys::load_secret_key(&path, passphrase.as_deref())
            .map_err(|e| AppError::Connection(format!("Cannot use the SSH key {path}: {e}")))
    })
    .await
    .map_err(AppError::internal)?
}

async fn login(handle: &mut Handle<HostKeys>, ssh: &Ssh, secret: Option<&str>) -> Result<()> {
    let refused = |e: russh::Error| AppError::Connection(format!("SSH login failed: {e}"));
    let user = ssh.username.clone();
    let outcome = match ssh.auth {
        SshAuth::Password => handle
            .authenticate_password(user, secret.unwrap_or_default())
            .await
            .map_err(refused)?,
        SshAuth::Key => {
            let key = read_key(ssh, secret).await?;
            // RSA keys sign with SHA-2 only when the server says it takes it.
            let hash = if key.algorithm().is_rsa() {
                handle
                    .best_supported_rsa_hash()
                    .await
                    .map_err(refused)?
                    .flatten()
            } else {
                None
            };
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(refused)?
        }
    };
    if outcome.success() {
        return Ok(());
    }
    Err(AppError::Connection(format!(
        "SSH login as {}@{} was refused: wrong password or key, or the server wants another login method",
        ssh.username, ssh.host
    )))
}

/// A running tunnel. Dropping it closes the listener, so no new connection gets through;
/// connections already forwarded finish, and the SSH session ends with the last of them.
pub struct Tunnel {
    port: u16,
    session: Arc<Handle<HostKeys>>,
    accept: JoinHandle<()>,
}

impl Tunnel {
    /// Logs in to the SSH server and starts forwarding `127.0.0.1:<free port>` to `host:port`
    /// as the server sees it. `secret` is the SSH password or the key's passphrase.
    pub async fn open(ssh: &Ssh, secret: Option<&str>, host: &str, port: u16) -> Result<Self> {
        let (mut session, _) = dial(ssh, ssh.verify_host_key).await?;
        login(&mut session, ssh, secret).await?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(AppError::internal)?;
        let local = listener.local_addr().map_err(AppError::internal)?.port();
        let session = Arc::new(session);
        let target = (host.to_owned(), port);
        let accept = tokio::spawn({
            let session = Arc::clone(&session);
            async move {
                while let Ok((stream, peer)) = listener.accept().await {
                    tokio::spawn(forward(Arc::clone(&session), stream, peer, target.clone()));
                }
            }
        });
        Ok(Self {
            port: local,
            session,
            accept,
        })
    }

    /// `conn` as the drivers must connect to reach it through this tunnel. The SSH settings
    /// stay on it, which tells the drivers that the address is a stand-in.
    pub fn routed(&self, conn: &Connection) -> Connection {
        Connection {
            host: "127.0.0.1".into(),
            port: self.port,
            ..conn.clone()
        }
    }

    /// The SSH session is gone (network drop, server restart); the tunnel must be opened again.
    pub fn is_closed(&self) -> bool {
        self.session.is_closed()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Carries one local connection to the target. A target that refuses only ends this one.
async fn forward(
    session: Arc<Handle<HostKeys>>,
    mut local: TcpStream,
    peer: SocketAddr,
    target: (String, u16),
) {
    let Ok(channel) = session
        .channel_open_direct_tcpip(
            target.0,
            u32::from(target.1),
            peer.ip().to_string(),
            u32::from(peer.port()),
        )
        .await
    else {
        return;
    };
    let mut remote = channel.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
}
