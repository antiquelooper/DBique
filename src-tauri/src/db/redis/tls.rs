//! TLS for a Redis connection behind an SSH tunnel. The driver can reach the server only through
//! the tunnel's local end, and redis-rs checks the certificate against the host it dials, with no
//! way to dial one address and check another name. So the TLS runs here instead, against the
//! server's own name and with the trust a direct connection gets, and the driver talks plain Redis
//! to a relay on 127.0.0.1 that gives each of its connections (reconnects too) a TLS session.

use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::db::{CONNECT_TIMEOUT, tls_ca_pem};
use crate::error::{AppError, Result};
use crate::store::Connection;

/// A running relay. Dropping it stops new connections; those already relayed run on until either
/// end closes.
pub struct Relay {
    /// Where the driver connects, on 127.0.0.1.
    pub port: u16,
    accept: JoinHandle<()>,
}

impl Relay {
    /// A relay for `conn` when the driver cannot check the certificate itself: a verified TLS
    /// connection that dials something other than the server's own name. Skipping verification
    /// checks no name, so the driver's own TLS serves then.
    pub async fn start(conn: &Connection) -> Result<Option<Self>> {
        if !conn.tls || conn.tls_skip_verify || conn.tls_name() == conn.host {
            return Ok(None);
        }
        let connector = TlsConnector::from(Arc::new(config(conn)?));
        let name =
            ServerName::try_from(conn.tls_name().to_owned()).map_err(AppError::connection)?;
        let target = (conn.host.clone(), conn.port);
        // The first session opens now, so a refused certificate is reported as such instead of
        // as a connection the driver saw close.
        let first = handshake(&connector, &name, &target).await?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(AppError::internal)?;
        let port = listener.local_addr().map_err(AppError::internal)?.port();
        let accept = tokio::spawn(async move {
            let mut first = Some(first);
            while let Ok((mut local, _)) = listener.accept().await {
                let ready = first.take();
                let (connector, name, target) = (connector.clone(), name.clone(), target.clone());
                tokio::spawn(async move {
                    let remote = match ready {
                        Some(remote) => Ok(remote),
                        None => handshake(&connector, &name, &target).await,
                    };
                    // A failed handshake closes the driver's connection, which it reports.
                    if let Ok(mut remote) = remote {
                        let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
                    }
                });
            }
        });
        Ok(Some(Self { port, accept }))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// What redis-rs trusts on a direct connection: only the CA file when there is one, else the
/// operating system's roots.
fn config(conn: &Connection) -> Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    match tls_ca_pem(conn)? {
        Some(pem) => {
            for cert in CertificateDer::pem_slice_iter(&pem) {
                roots.add(cert.map_err(AppError::invalid)?).map_err(|e| {
                    AppError::Invalid(format!("The CA certificate is not usable: {e}"))
                })?;
            }
        }
        None => {
            let native = rustls_native_certs::load_native_certs();
            if let Some(e) = native.errors.into_iter().next() {
                return Err(AppError::connection(e));
            }
            roots.add_parsable_certificates(native.certs);
        }
    }
    Ok(ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth())
}

/// A TLS session with the server through `host:port`, its certificate checked against `name`.
async fn handshake(
    connector: &TlsConnector,
    name: &ServerName<'static>,
    (host, port): &(String, u16),
) -> Result<TlsStream<TcpStream>> {
    let attempt = async {
        let tcp = TcpStream::connect((host.as_str(), *port)).await?;
        connector.connect(name.clone(), tcp).await
    };
    tokio::time::timeout(CONNECT_TIMEOUT, attempt)
        .await
        .map_err(|_| AppError::Connection("Timed out connecting to the server".into()))?
        .map_err(AppError::connection)
}
