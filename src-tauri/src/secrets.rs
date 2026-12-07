use std::fmt;

use keyring::Entry;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// What the keyring holds for one connection: the database password and the SSH password or key
/// passphrase. This is the plaintext of a connections export file, which only leaves the backend
/// sealed, so it is never printed.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnSecrets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
}

impl ConnSecrets {
    pub fn is_empty(&self) -> bool {
        self.password.is_none() && self.ssh.is_none()
    }
}

impl fmt::Debug for ConnSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConnSecrets { .. }")
    }
}

/// Keyring service used by the app. Tests use their own service name.
pub const SERVICE: &str = "dbique";
/// Keyring account holding the AI API key.
pub const AI_ACCOUNT: &str = "ai";

/// OS keyring wrapper. Secrets live only here and in memory while a session uses them.
pub struct Secrets {
    service: String,
}

impl Secrets {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    pub fn conn_account(id: &str) -> String {
        format!("conn:{id}")
    }

    /// The SSH tunnel's password, or its private key's passphrase.
    pub fn ssh_account(id: &str) -> String {
        format!("ssh:{id}")
    }

    fn entry(&self, account: &str) -> Result<Entry> {
        Entry::new(&self.service, account).map_err(keyring_err)
    }

    pub fn get(&self, account: &str) -> Result<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keyring_err(e)),
        }
    }

    pub fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.entry(account)?
            .set_password(secret)
            .map_err(keyring_err)
    }

    pub fn delete(&self, account: &str) -> Result<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keyring_err(e)),
        }
    }

    /// IPC semantics for secrets on save: `None` keeps the stored value, `""` clears it.
    pub fn apply(&self, account: &str, secret: Option<&str>) -> Result<()> {
        match secret {
            None => Ok(()),
            Some("") => self.delete(account),
            Some(secret) => self.set(account, secret),
        }
    }

    /// What the keyring holds for connection `id`; the SSH secret only if it has a tunnel.
    pub fn connection(&self, id: &str, has_ssh: bool) -> Result<ConnSecrets> {
        Ok(ConnSecrets {
            password: self.get(&Self::conn_account(id))?,
            ssh: if has_ssh {
                self.get(&Self::ssh_account(id))?
            } else {
                None
            },
        })
    }

    /// Saves the secrets of just imported connections, all or none: when one fails,
    /// what was written is removed again. The ids are new, so nothing of the user's is in the way.
    pub fn restore(&self, items: &[(String, ConnSecrets)]) -> Result<()> {
        let saved = items.iter().try_for_each(|(id, secrets)| {
            self.apply(&Self::conn_account(id), secrets.password.as_deref())?;
            self.apply(&Self::ssh_account(id), secrets.ssh.as_deref())
        });
        if saved.is_err() {
            self.discard(items);
        }
        saved
    }

    /// Removes what `restore` saved for `items`, for a caller whose import failed after it.
    /// Best effort: an entry that cannot be removed is only an unused one under a new id.
    pub fn discard(&self, items: &[(String, ConnSecrets)]) {
        for (id, _) in items {
            let _ = self.delete(&Self::conn_account(id));
            let _ = self.delete(&Self::ssh_account(id));
        }
    }
}

fn keyring_err(e: keyring::Error) -> AppError {
    AppError::Internal(format!("keyring: {e}"))
}
