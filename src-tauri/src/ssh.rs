//! SSH local port forwarding. A connection behind a bastion gets a listener on
//! 127.0.0.1; every connection to it is carried over one SSH session to the real host and
//! port, so the database drivers just connect to localhost. MongoDB with TLS dials through a
//! SOCKS5 listener instead, so its driver checks the certificate against the real host name.
//!
//! `russh` is pure Rust and async like the rest of the app. The host key is checked in the
//! handshake, before any password or key signature leaves the machine.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, Handle, Handler};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
    login_within(handle, ssh, secret, SSH_TIMEOUT).await
}

/// The login steps that wait for the server: a password, or a signature with the best hash it
/// takes (RSA keys sign with SHA-2 only when the server says so).
async fn authenticate(
    handle: &mut Handle<HostKeys>,
    user: String,
    secret: Option<&str>,
    key: Option<PrivateKey>,
) -> Result<AuthResult, russh::Error> {
    let Some(key) = key else {
        return handle
            .authenticate_password(user, secret.unwrap_or_default())
            .await;
    };
    let hash = if key.algorithm().is_rsa() {
        handle.best_supported_rsa_hash().await?.flatten()
    } else {
        None
    };
    handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await
}

/// `login` with a limit on how long the server may take. The keepalive only runs once a session
/// is authenticated, so a server that finishes the key exchange and then never answers the
/// login would otherwise hang every caller.
async fn login_within(
    handle: &mut Handle<HostKeys>,
    ssh: &Ssh,
    secret: Option<&str>,
    limit: Duration,
) -> Result<()> {
    // Decrypting the key is work on this machine, not the server's: outside the limit.
    let key = match ssh.auth {
        SshAuth::Password => None,
        SshAuth::Key => Some(read_key(ssh, secret).await?),
    };
    let user = ssh.username.clone();
    let outcome = tokio::time::timeout(limit, authenticate(handle, user, secret, key))
        .await
        .map_err(|_| {
            AppError::Connection(format!(
                "Timed out logging in to the SSH server {}:{}",
                ssh.host, ssh.port
            ))
        })?
        .map_err(|e| AppError::Connection(format!("SSH login failed: {e}")))?;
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
        Self::start(ssh, secret, host, port, false).await
    }

    /// Like `open`, but the local listener is a SOCKS5 proxy that carries a CONNECT to `host:port`
    /// only and refuses any other. A driver dialing through it names the real server, so its TLS
    /// checks the certificate against that name instead of `127.0.0.1`.
    pub async fn open_socks(
        ssh: &Ssh,
        secret: Option<&str>,
        host: &str,
        port: u16,
    ) -> Result<Self> {
        Self::start(ssh, secret, host, port, true).await
    }

    async fn start(
        ssh: &Ssh,
        secret: Option<&str>,
        host: &str,
        port: u16,
        socks: bool,
    ) -> Result<Self> {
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
                    let (session, target) = (Arc::clone(&session), target.clone());
                    if socks {
                        tokio::spawn(proxy(session, stream, peer, target));
                    } else {
                        tokio::spawn(forward(session, stream, peer, target));
                    }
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
        let mut routed = Connection {
            host: "127.0.0.1".into(),
            port: self.port,
            ..conn.clone()
        };
        if let Some(ssh) = &mut routed.ssh {
            ssh.routed_host = Some(conn.host.clone());
        }
        routed
    }

    /// The port of the local listener on 127.0.0.1.
    pub fn port(&self) -> u16 {
        self.port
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

/// Answers one SOCKS5 client: a CONNECT to the tunnel's own target is forwarded, anything else
/// is refused before the SSH server hears of it. The target dialed is always the tunnel's.
async fn proxy(
    session: Arc<Handle<HostKeys>>,
    mut local: TcpStream,
    peer: SocketAddr,
    target: (String, u16),
) {
    let Ok(requested) = socks_request(&mut local).await else {
        return;
    };
    let allowed = requested
        .is_some_and(|(host, port)| port == target.1 && host.eq_ignore_ascii_case(&target.0));
    // Succeeded or "not allowed by ruleset"; clients ignore the bound address, so it is zeros.
    let reply = [5, if allowed { 0 } else { 2 }, 0, 1, 0, 0, 0, 0, 0, 0];
    if local.write_all(&reply).await.is_ok() && allowed {
        forward(session, local, peer, target).await;
    }
}

/// The host and port of a SOCKS5 CONNECT request, after agreeing on no authentication: the
/// listener is on loopback only, like the plain tunnel's. `None` for other commands.
async fn socks_request(local: &mut TcpStream) -> std::io::Result<Option<(String, u16)>> {
    let mut head = [0; 2];
    local.read_exact(&mut head).await?;
    let mut methods = vec![0; usize::from(head[1])];
    local.read_exact(&mut methods).await?;
    if head[0] != 5 || !methods.contains(&0) {
        local.write_all(&[5, 0xFF]).await?;
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    local.write_all(&[5, 0]).await?;
    let mut request = [0; 4];
    local.read_exact(&mut request).await?;
    let host = match request {
        [5, 1, _, 1] => {
            let mut ip = [0; 4];
            local.read_exact(&mut ip).await?;
            Ipv4Addr::from(ip).to_string()
        }
        [5, 1, _, 3] => {
            let mut name = vec![0; usize::from(local.read_u8().await?)];
            local.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        [5, 1, _, 4] => {
            let mut ip = [0; 16];
            local.read_exact(&mut ip).await?;
            Ipv6Addr::from(ip).to_string()
        }
        _ => return Ok(None),
    };
    Ok(Some((host, local.read_u16().await?)))
}

#[cfg(test)]
mod tests {
    use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
    use russh::server::{self, Auth};

    use super::*;

    /// Finishes the key exchange like any server, then never answers a login.
    struct Stalls;

    impl server::Handler for Stalls {
        type Error = russh::Error;

        async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn a_server_that_never_answers_the_login_times_out() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // A fixed seed: the key only has to exist, nothing trusts it.
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[7; 32])),
            "",
        )
        .unwrap();
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(session) = server::run_stream(config, stream, Stalls).await {
                let _ = session.await;
            }
        });

        let ssh = Ssh {
            host: "127.0.0.1".into(),
            port,
            username: "u".into(),
            auth: SshAuth::Password,
            key_path: None,
            verify_host_key: false,
            host_key: None,
            routed_host: None,
        };
        let (mut handle, _) = dial(&ssh, false).await.unwrap();
        let started = std::time::Instant::now();
        let err = login_within(&mut handle, &ssh, Some("pw"), Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Timed out logging in"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
