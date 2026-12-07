//! Seals the saved passwords of a connections export file.
//!
//! The key comes from a passphrase the user types at export time (PBKDF2-HMAC-SHA256 over a random
//! salt) and the secrets are encrypted with ChaCha20-Poly1305, so the file is only as readable as
//! the passphrase is guessable. Nothing here is logged or put in an error message, and this
//! module's own plaintext buffers and derived key bytes are zeroed when dropped.

use std::fmt::Write;
use std::num::NonZeroU32;

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{AppError, Result};

const KDF: &str = "pbkdf2-sha256";
/// OWASP's figure for PBKDF2-HMAC-SHA256.
const ITERATIONS: u32 = 600_000;
/// What a file may ask for: the upper bound keeps a crafted file from hanging the import.
const MIN_ITERATIONS: u32 = 100_000;
const MAX_ITERATIONS: u32 = 10_000_000;
const SALT_LEN: usize = 16;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const MIN_PASSPHRASE_CHARS: usize = 8;
/// Binds the ciphertext to this file format. v2: every secret travels with the server it was
/// saved for (`store::Endpoint`), so the plaintext layout is not the one of v1.
const AAD: &[u8] = b"dbique-secrets-v2";

/// The `secrets` part of an export file: a JSON value (the store's `{connection id in the
/// file: its secrets and endpoint}`), encrypted. Salt, nonce and data are hex; `data` ends with
/// the authentication tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedSecrets {
    pub kdf: String,
    pub iterations: u32,
    pub salt: String,
    pub nonce: String,
    pub data: String,
}

struct Parts {
    salt: [u8; SALT_LEN],
    nonce: Nonce,
    data: Vec<u8>,
}

/// The passphrase of an export must be long enough to be worth asking for.
pub fn check_passphrase(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(AppError::Invalid(format!(
            "The passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
        )));
    }
    Ok(())
}

/// Encrypts `plain` under `passphrase`.
pub fn seal<T: Serialize>(passphrase: &str, plain: &T) -> Result<SealedSecrets> {
    check_passphrase(passphrase)?;
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut salt)
        .and_then(|()| rng.fill(&mut nonce))
        .map_err(|_| AppError::internal("The system random number generator failed"))?;
    let plain = Zeroizing::new(serde_json::to_vec(plain).map_err(AppError::internal)?);
    // Room for the tag up front: growing the buffer would leave a copy of the plaintext behind.
    let mut data = Vec::with_capacity(plain.len() + TAG_LEN);
    data.extend_from_slice(&plain);
    key(passphrase, &salt, ITERATIONS)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(AAD),
            &mut data,
        )
        .map_err(|_| AppError::internal("Encrypting the passwords failed"))?;
    Ok(SealedSecrets {
        kdf: KDF.into(),
        iterations: ITERATIONS,
        salt: to_hex(&salt),
        nonce: to_hex(&nonce),
        data: to_hex(&data),
    })
}

/// Decrypts what `seal` made. A wrong passphrase and a changed file look the same to the AEAD,
/// so the error names both.
pub fn open<T: DeserializeOwned>(passphrase: &str, sealed: &SealedSecrets) -> Result<T> {
    let Parts { salt, nonce, data } = sealed.parts()?;
    let mut data = Zeroizing::new(data);
    let plain = key(passphrase, &salt, sealed.iterations)?
        .open_in_place(nonce, Aad::from(AAD), &mut data)
        .map_err(|_| {
            AppError::Invalid("Wrong passphrase, or the passwords in the file were changed".into())
        })?;
    // The parse error would quote a piece of the plaintext.
    serde_json::from_slice(plain)
        .map_err(|_| AppError::Invalid("The passwords in the file are damaged".into()))
}

impl SealedSecrets {
    /// Whether this is something `open` can try: known KDF, iterations in range, well-formed hex.
    pub fn check(&self) -> Result<()> {
        self.parts().map(drop)
    }

    fn parts(&self) -> Result<Parts> {
        let damaged = || AppError::Invalid("The passwords in the file are damaged".into());
        if self.kdf != KDF {
            return Err(AppError::Invalid(format!(
                "Unsupported password encryption \"{}\"",
                self.kdf.chars().take(40).collect::<String>()
            )));
        }
        if !(MIN_ITERATIONS..=MAX_ITERATIONS).contains(&self.iterations) {
            return Err(AppError::Invalid(
                "The file asks for an unreasonable key derivation cost".into(),
            ));
        }
        let salt = from_hex(&self.salt)
            .and_then(|b| <[u8; SALT_LEN]>::try_from(b).ok())
            .ok_or_else(damaged)?;
        let nonce = from_hex(&self.nonce)
            .and_then(|b| Nonce::try_assume_unique_for_key(&b).ok())
            .ok_or_else(damaged)?;
        let data = from_hex(&self.data)
            .filter(|b| b.len() >= TAG_LEN)
            .ok_or_else(damaged)?;
        Ok(Parts { salt, nonce, data })
    }
}

fn key(passphrase: &str, salt: &[u8], iterations: u32) -> Result<LessSafeKey> {
    let iterations = NonZeroU32::new(iterations).ok_or_else(|| {
        AppError::Invalid("The file asks for an unreasonable key derivation cost".into())
    })?;
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        salt,
        passphrase.as_bytes(),
        &mut *key,
    );
    UnboundKey::new(&CHACHA20_POLY1305, &*key)
        .map(LessSafeKey::new)
        .map_err(|_| AppError::internal("Deriving the encryption key failed"))
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing to a String cannot fail.
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    s.as_bytes()
        .chunks(2)
        .map(|pair| Some((digit(pair[0])? << 4) | digit(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::secrets::ConnSecrets;

    const PASSPHRASE: &str = "correct horse";

    fn secrets() -> HashMap<String, ConnSecrets> {
        HashMap::from([
            (
                "a".to_string(),
                ConnSecrets {
                    password: Some("pw-a-\u{c9}".into()),
                    ssh: Some("ssh-a".into()),
                },
            ),
            (
                "b".to_string(),
                ConnSecrets {
                    password: None,
                    ssh: Some("ssh-b".into()),
                },
            ),
        ])
    }

    fn refused(result: Result<HashMap<String, ConnSecrets>>) -> String {
        match result {
            Err(AppError::Invalid(message)) => message,
            Err(other) => panic!("expected a refusal, got {other:?}"),
            Ok(_) => panic!("expected a refusal, got the secrets"),
        }
    }

    #[test]
    fn round_trips_and_hides_the_plaintext() {
        let sealed = seal(PASSPHRASE, &secrets()).unwrap();
        let text = serde_json::to_string(&sealed).unwrap();
        for secret in ["pw-a-", "ssh-a", "ssh-b"] {
            assert!(!text.contains(secret), "{secret} must not be readable");
        }
        assert_eq!(sealed.kdf, "pbkdf2-sha256");
        assert_eq!(sealed.iterations, 600_000);
        sealed.check().unwrap();
        assert_eq!(
            open::<HashMap<String, ConnSecrets>>(PASSPHRASE, &sealed).unwrap(),
            secrets()
        );
        // Salt and nonce are fresh each time.
        let again = seal(PASSPHRASE, &secrets()).unwrap();
        assert_ne!((&again.salt, &again.nonce), (&sealed.salt, &sealed.nonce));
    }

    #[test]
    fn a_wrong_passphrase_opens_nothing() {
        let sealed = seal(PASSPHRASE, &secrets()).unwrap();
        for wrong in ["", "correct horse ", "Correct horse", "short"] {
            let message = refused(open(wrong, &sealed));
            assert!(message.starts_with("Wrong passphrase"), "{message}");
            assert!(!message.contains("ssh-a"));
        }
    }

    #[test]
    fn a_changed_file_opens_nothing() {
        let sealed = seal(PASSPHRASE, &secrets()).unwrap();
        let flip = |hex: &str| {
            let mut bytes = from_hex(hex).unwrap();
            bytes[0] ^= 1;
            to_hex(&bytes)
        };
        for (what, tampered) in [
            (
                "data",
                SealedSecrets {
                    data: flip(&sealed.data),
                    ..sealed.clone()
                },
            ),
            (
                "salt",
                SealedSecrets {
                    salt: flip(&sealed.salt),
                    ..sealed.clone()
                },
            ),
            (
                "nonce",
                SealedSecrets {
                    nonce: flip(&sealed.nonce),
                    ..sealed.clone()
                },
            ),
            (
                "iterations",
                SealedSecrets {
                    iterations: sealed.iterations + 1,
                    ..sealed.clone()
                },
            ),
        ] {
            let message = refused(open(PASSPHRASE, &tampered));
            assert!(message.starts_with("Wrong passphrase"), "{what}: {message}");
        }
    }

    #[test]
    fn a_short_passphrase_is_refused() {
        for short in ["", "1234567", "\u{d55c}\u{ae00}\u{d55c}\u{ae00}"] {
            assert!(
                matches!(seal(short, &secrets()), Err(AppError::Invalid(_))),
                "{short:?} must be refused"
            );
        }
        // Eight characters, however many bytes.
        seal(
            "\u{d55c}\u{ae00}\u{d55c}\u{ae00}\u{d55c}\u{ae00}\u{d55c}\u{ae00}",
            &secrets(),
        )
        .unwrap();
    }

    #[test]
    fn a_file_that_is_not_ours_is_refused_before_any_key_work() {
        let good = seal(PASSPHRASE, &secrets()).unwrap();
        for (what, bad) in [
            (
                "other kdf",
                SealedSecrets {
                    kdf: "scrypt".into(),
                    ..good.clone()
                },
            ),
            (
                "zero iterations",
                SealedSecrets {
                    iterations: 0,
                    ..good.clone()
                },
            ),
            (
                "absurd iterations",
                SealedSecrets {
                    iterations: u32::MAX,
                    ..good.clone()
                },
            ),
            (
                "short salt",
                SealedSecrets {
                    salt: "00".into(),
                    ..good.clone()
                },
            ),
            (
                "not hex",
                SealedSecrets {
                    nonce: "zz".repeat(NONCE_LEN),
                    ..good.clone()
                },
            ),
            (
                "odd hex",
                SealedSecrets {
                    data: format!("{}0", good.data),
                    ..good.clone()
                },
            ),
            (
                "no room for the tag",
                SealedSecrets {
                    data: "00".repeat(TAG_LEN - 1),
                    ..good.clone()
                },
            ),
        ] {
            assert!(
                matches!(bad.check(), Err(AppError::Invalid(_))),
                "{what} must be refused"
            );
            assert!(
                matches!(
                    open::<HashMap<String, ConnSecrets>>(PASSPHRASE, &bad),
                    Err(AppError::Invalid(_))
                ),
                "{what} must not open"
            );
        }
    }
}
