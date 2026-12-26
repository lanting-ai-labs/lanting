//! Envelope encryption for BYOK provider credentials.
//!
//! `provider_credentials` only ever stores the output of [`Cipher::encrypt`]:
//! a ChaCha20-Poly1305 ciphertext plus the 12 byte nonce it was sealed with.
//! The key that opens it comes from the environment (`LANTING_MASTER_KEY`), never
//! from the database, so a dump of the table is useless without the process
//! environment.
//!
//! # Key material
//!
//! `LANTING_MASTER_KEY` holds exactly 32 bytes, encoded either as 64 hex
//! characters or as base64 (standard or URL-safe, padding optional). A value
//! that is missing, unset or the wrong length is a configuration error, and
//! BYOK is *disabled* rather than the process refusing to boot: see
//! [`Cipher::from_env`] and the `byok_enabled` flag of the gateway backend.
//!
//! # Authenticated encryption
//!
//! Every ciphertext is bound to the constant [`AAD`] (associated data). The
//! AEAD tag therefore authenticates both the ciphertext and the context it was
//! created in, so a value copied from another table or another version of the
//! format fails to decrypt instead of silently decrypting to something else.
//!
//! # Rotating the key
//!
//! There is one key per deployment in M1. Rotating means decrypting every live
//! row with the old key and re-encrypting it with the new one; the `nonce` is
//! stored per row so a rotation can be done row by row.

use std::fmt;

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use thiserror::Error;

/// Environment variable holding the 32 byte master key.
pub const ENV_MASTER_KEY: &str = "LANTING_MASTER_KEY";

/// Length of the AES-GCM style nonce ChaCha20-Poly1305 uses (96 bits).
pub const NONCE_LEN: usize = 12;

/// Length of the master key in bytes.
pub const KEY_LEN: usize = 32;

/// Associated data every ciphertext is bound to.
///
/// Changing this string invalidates every stored credential, which is exactly
/// what a format version bump should do.
const AAD: &[u8] = b"lanting:provider_credentials:v1";

/// Why a credential could not be encrypted or decrypted.
#[derive(Debug, Error)]
pub enum CryptoError {
    /// `LANTING_MASTER_KEY` is not set (or empty), so BYOK is disabled.
    #[error("LANTING_MASTER_KEY is not set; BYOK credentials are disabled")]
    MissingKey,

    /// `LANTING_MASTER_KEY` is set but is not a 32 byte hex/base64 value.
    #[error("LANTING_MASTER_KEY is invalid: {0}")]
    InvalidKey(String),

    /// Encryption failed (in practice only on an allocation failure).
    #[error("could not encrypt the credential")]
    Encrypt,

    /// Decryption failed: the ciphertext or nonce was tampered with, or the
    /// key is not the one the value was sealed with.
    #[error("could not decrypt the credential: the ciphertext, nonce or key is wrong")]
    Decrypt,
}

/// Holds the master key and seals/opens credential values with it.
///
/// The key bytes are zeroed on drop and `Debug` never prints them.
#[derive(Clone)]
pub struct Cipher {
    key: [u8; KEY_LEN],
}

impl fmt::Debug for Cipher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cipher")
            .field("key", &"<redacted>")
            .finish()
    }
}

impl Drop for Cipher {
    fn drop(&mut self) {
        self.key.fill(0);
    }
}

impl Cipher {
    /// Reads `LANTING_MASTER_KEY` from the process environment.
    ///
    /// Returns [`CryptoError::MissingKey`] when the variable is unset or empty;
    /// callers use that to disable BYOK instead of crashing.
    pub fn from_env() -> Result<Self, CryptoError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Same as [`from_env`](Self::from_env), with an injectable lookup so the
    /// behaviour can be tested without touching the process environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, CryptoError> {
        match lookup(ENV_MASTER_KEY).filter(|value| !value.trim().is_empty()) {
            Some(raw) => Self::from_master_key(&raw),
            None => Err(CryptoError::MissingKey),
        }
    }

    /// Parses a master key from its encoded form (hex or base64).
    pub fn from_master_key(encoded: &str) -> Result<Self, CryptoError> {
        let raw = encoded.trim();
        let bytes = decode_hex(raw)
            .or_else(|| decode_base64(raw))
            .ok_or_else(|| {
                CryptoError::InvalidKey(
                    "expected 32 bytes encoded as 64 hex characters or as base64".to_owned(),
                )
            })?;

        Self::from_bytes(&bytes)
    }

    /// Wraps exactly 32 raw key bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        let key: [u8; KEY_LEN] = bytes.try_into().map_err(|_| {
            CryptoError::InvalidKey(format!("expected {KEY_LEN} bytes, got {}", bytes.len()))
        })?;

        Ok(Self { key })
    }

    /// Seals `plaintext`, returning `(ciphertext, nonce)`.
    ///
    /// A fresh random nonce is generated for every call, so encrypting the same
    /// key twice yields different ciphertexts.
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        let cipher = self.aead();
        let mut nonce = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce);

        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: AAD,
                },
            )
            .map_err(|_| CryptoError::Encrypt)?;

        Ok((ciphertext, nonce.to_vec()))
    }

    /// Opens a `(ciphertext, nonce)` pair produced by [`encrypt`](Self::encrypt).
    ///
    /// Any modification of the ciphertext, the nonce or the key makes the AEAD
    /// tag check fail and returns [`CryptoError::Decrypt`].
    pub fn decrypt(&self, ciphertext: &[u8], nonce: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if nonce.len() != NONCE_LEN {
            return Err(CryptoError::Decrypt);
        }

        let cipher = self.aead();
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: AAD,
                },
            )
            .map_err(|_| CryptoError::Decrypt)
    }

    fn aead(&self) -> ChaCha20Poly1305 {
        ChaCha20Poly1305::new(Key::from_slice(&self.key))
    }
}

fn decode_hex(raw: &str) -> Option<Vec<u8>> {
    if raw.len() != KEY_LEN * 2 {
        return None;
    }
    hex::decode(raw).ok()
}

fn decode_base64(raw: &str) -> Option<Vec<u8>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(raw).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic placeholder key for the tests: 32 bytes of 0x11.
    fn test_key() -> Cipher {
        Cipher::from_bytes(&[0x11; KEY_LEN]).expect("32 bytes is a valid key")
    }

    #[test]
    fn encrypt_then_decrypt_roundtrips() {
        let cipher = test_key();
        let plaintext = b"sk-placeholder-not-a-real-key";

        let (ciphertext, nonce) = cipher.encrypt(plaintext).expect("encrypts");
        assert_ne!(ciphertext, plaintext);
        assert_eq!(nonce.len(), NONCE_LEN);

        let opened = cipher.decrypt(&ciphertext, &nonce).expect("decrypts");
        assert_eq!(opened, plaintext);
    }

    #[test]
    fn every_encryption_uses_a_fresh_nonce() {
        let cipher = test_key();
        let (first, first_nonce) = cipher.encrypt(b"same input").unwrap();
        let (second, second_nonce) = cipher.encrypt(b"same input").unwrap();

        assert_ne!(first_nonce, second_nonce);
        assert_ne!(first, second);
    }

    #[test]
    fn a_tampered_ciphertext_fails_to_decrypt() {
        let cipher = test_key();
        let (mut ciphertext, nonce) = cipher.encrypt(b"secret").unwrap();
        ciphertext[0] ^= 0xff;

        assert!(matches!(
            cipher.decrypt(&ciphertext, &nonce),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn a_tampered_nonce_fails_to_decrypt() {
        let cipher = test_key();
        let (ciphertext, mut nonce) = cipher.encrypt(b"secret").unwrap();
        nonce[0] ^= 0xff;

        assert!(matches!(
            cipher.decrypt(&ciphertext, &nonce),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn a_truncated_ciphertext_fails_to_decrypt() {
        let cipher = test_key();
        let (ciphertext, nonce) = cipher.encrypt(b"secret").unwrap();

        assert!(matches!(
            cipher.decrypt(&ciphertext[..ciphertext.len() - 1], &nonce),
            Err(CryptoError::Decrypt)
        ));
        assert!(matches!(
            cipher.decrypt(&ciphertext, &nonce[..NONCE_LEN - 1]),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn another_key_cannot_open_the_ciphertext() {
        let (ciphertext, nonce) = test_key().encrypt(b"secret").unwrap();
        let other = Cipher::from_bytes(&[0x22; KEY_LEN]).unwrap();

        assert!(matches!(
            other.decrypt(&ciphertext, &nonce),
            Err(CryptoError::Decrypt)
        ));
    }

    #[test]
    fn a_missing_master_key_disables_byok_instead_of_panicking() {
        let err = Cipher::from_lookup(|_| None).expect_err("no key means no cipher");
        assert!(matches!(err, CryptoError::MissingKey));
        assert!(err.to_string().contains("disabled"));

        // An empty value is the same as an unset one.
        let err = Cipher::from_lookup(|_| Some("   ".to_owned())).expect_err("blank key");
        assert!(matches!(err, CryptoError::MissingKey));
    }

    #[test]
    fn hex_and_base64_master_keys_are_accepted() {
        let bytes = [0xab; KEY_LEN];

        let from_hex = Cipher::from_master_key(&hex::encode(bytes)).expect("64 hex chars");
        let from_b64 =
            Cipher::from_master_key(&base64::engine::general_purpose::STANDARD.encode(bytes))
                .expect("base64 of 32 bytes");
        let from_b64_url = Cipher::from_master_key(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes),
        )
        .expect("url-safe base64 of 32 bytes");

        let (ciphertext, nonce) = from_hex.encrypt(b"secret").unwrap();
        assert_eq!(from_b64.decrypt(&ciphertext, &nonce).unwrap(), b"secret");
        assert_eq!(
            from_b64_url.decrypt(&ciphertext, &nonce).unwrap(),
            b"secret"
        );
    }

    #[test]
    fn a_wrong_length_or_garbage_key_is_rejected() {
        assert!(matches!(
            Cipher::from_master_key("too-short"),
            Err(CryptoError::InvalidKey(_))
        ));
        // 16 bytes is a valid hex string but the wrong key length.
        assert!(matches!(
            Cipher::from_master_key(&hex::encode([0u8; 16])),
            Err(CryptoError::InvalidKey(_))
        ));
        assert!(matches!(
            Cipher::from_master_key(&hex::encode([0u8; 33])),
            Err(CryptoError::InvalidKey(_))
        ));
        assert!(matches!(
            Cipher::from_bytes(&[0u8; 31]),
            Err(CryptoError::InvalidKey(_))
        ));
    }

    #[test]
    fn the_master_key_never_appears_in_debug_output() {
        let cipher = Cipher::from_master_key(&hex::encode([0xab; KEY_LEN])).unwrap();
        let rendered = format!("{cipher:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("abababab"));
    }

    #[test]
    fn the_lookup_reads_the_documented_variable() {
        let cipher = Cipher::from_lookup(|key| {
            (key == ENV_MASTER_KEY).then(|| hex::encode([0x33; KEY_LEN]))
        })
        .expect("the lookup supplies the key");
        let (ciphertext, nonce) = cipher.encrypt(b"secret").unwrap();
        assert_eq!(cipher.decrypt(&ciphertext, &nonce).unwrap(), b"secret");
    }
}
