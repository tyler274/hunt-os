#![forbid(unsafe_code)]

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::StoreError;

pub const VAULT_ENVELOPE_VERSION: u8 = 1;
pub const VAULT_KDF_ID: &str = "PBKDF2-SHA256";
pub const VAULT_CIPHER_ID: &str = "AES-256-GCM";
pub const VAULT_PBKDF2_ITERATIONS: u32 = 210_000;
pub const VAULT_SALT_LEN: usize = 16;
pub const VAULT_IV_LEN: usize = 12;
const AES_256_KEY_LEN: usize = 32;

/// Authenticated encrypted snapshot envelope interoperable 1-to-1 with browser `window.crypto.subtle`
/// (`PBKDF2` with `SHA-256`, `210_000` iterations, 16-byte salt, 12-byte IV, `AES-256-GCM`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedVaultEnvelope {
    pub version: u8,
    pub kdf: String,
    pub iterations: u32,
    pub cipher: String,
    pub salt_b64: String,
    pub iv_b64: String,
    pub ciphertext_b64: String,
}

/// Encrypts `plaintext_json` with a fresh 16-byte random salt and 12-byte random IV using
/// PBKDF2-HMAC-SHA256 (`210_000` iterations) + AES-256-GCM.
pub fn encrypt_vault_json(
    plaintext_json: &str,
    passphrase: &str,
) -> Result<EncryptedVaultEnvelope, StoreError> {
    let mut salt = [0_u8; VAULT_SALT_LEN];
    let mut iv = [0_u8; VAULT_IV_LEN];
    getrandom::fill(&mut salt)
        .map_err(|err| StoreError::Crypto(format!("failed to generate random salt: {err}")))?;
    getrandom::fill(&mut iv)
        .map_err(|err| StoreError::Crypto(format!("failed to generate random IV: {err}")))?;

    encrypt_vault_with_params(
        plaintext_json,
        passphrase,
        salt,
        iv,
        VAULT_PBKDF2_ITERATIONS,
    )
}

/// Deterministic encryption helper allowing exact cryptographic test-vector verification.
pub fn encrypt_vault_with_params(
    plaintext_json: &str,
    passphrase: &str,
    salt: [u8; VAULT_SALT_LEN],
    iv: [u8; VAULT_IV_LEN],
    iterations: u32,
) -> Result<EncryptedVaultEnvelope, StoreError> {
    if passphrase.is_empty() {
        return Err(StoreError::Crypto(
            "vault passphrase must be non-empty".to_owned(),
        ));
    }
    if iterations == 0 {
        return Err(StoreError::Crypto(
            "PBKDF2 iteration count must be positive".to_owned(),
        ));
    }

    let key = derive_aes256_key(passphrase, &salt, iterations);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|err| StoreError::Crypto(format!("failed to initialize AES-256-GCM: {err}")))?;
    let nonce = Nonce::from_slice(&iv);
    let ciphertext = cipher
        .encrypt(nonce, plaintext_json.as_bytes())
        .map_err(|err| StoreError::Crypto(format!("AES-256-GCM encryption failed: {err}")))?;

    Ok(EncryptedVaultEnvelope {
        version: VAULT_ENVELOPE_VERSION,
        kdf: VAULT_KDF_ID.to_owned(),
        iterations,
        cipher: VAULT_CIPHER_ID.to_owned(),
        salt_b64: BASE64_STANDARD.encode(salt),
        iv_b64: BASE64_STANDARD.encode(iv),
        ciphertext_b64: BASE64_STANDARD.encode(ciphertext),
    })
}

/// Verifies envelope parameters and decrypts `EncryptedVaultEnvelope` fail-closed.
/// Rejects empty passphrases, unsupported algorithms, wrong passphrases, and any ciphertext tamper.
pub fn decrypt_vault_json(
    envelope: &EncryptedVaultEnvelope,
    passphrase: &str,
) -> Result<String, StoreError> {
    if passphrase.is_empty() {
        return Err(StoreError::Crypto(
            "vault passphrase must be non-empty".to_owned(),
        ));
    }
    if envelope.version != VAULT_ENVELOPE_VERSION {
        return Err(StoreError::Crypto(format!(
            "unsupported vault envelope version: {}",
            envelope.version
        )));
    }
    if envelope.kdf != VAULT_KDF_ID {
        return Err(StoreError::Crypto(format!(
            "unsupported vault KDF: {}",
            envelope.kdf
        )));
    }
    if envelope.cipher != VAULT_CIPHER_ID {
        return Err(StoreError::Crypto(format!(
            "unsupported vault cipher: {}",
            envelope.cipher
        )));
    }
    if envelope.iterations == 0 {
        return Err(StoreError::Crypto(
            "vault iterations must be positive".to_owned(),
        ));
    }

    let salt = BASE64_STANDARD
        .decode(envelope.salt_b64.as_bytes())
        .map_err(|err| StoreError::Crypto(format!("invalid salt_b64: {err}")))?;
    if salt.len() != VAULT_SALT_LEN {
        return Err(StoreError::Crypto(format!(
            "salt must be {VAULT_SALT_LEN} bytes, got {}",
            salt.len()
        )));
    }

    let iv = BASE64_STANDARD
        .decode(envelope.iv_b64.as_bytes())
        .map_err(|err| StoreError::Crypto(format!("invalid iv_b64: {err}")))?;
    if iv.len() != VAULT_IV_LEN {
        return Err(StoreError::Crypto(format!(
            "iv must be {VAULT_IV_LEN} bytes, got {}",
            iv.len()
        )));
    }

    let ciphertext = BASE64_STANDARD
        .decode(envelope.ciphertext_b64.as_bytes())
        .map_err(|err| StoreError::Crypto(format!("invalid ciphertext_b64: {err}")))?;

    let key = derive_aes256_key(passphrase, &salt, envelope.iterations);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|err| StoreError::Crypto(format!("failed to initialize AES-256-GCM: {err}")))?;
    let nonce = Nonce::from_slice(&iv);
    let plaintext = cipher
        .decrypt(nonce, ciphertext.as_slice())
        .map_err(|err| {
            StoreError::Crypto(format!(
                "vault authentication failed (wrong passphrase or tampered ciphertext): {err}"
            ))
        })?;

    String::from_utf8(plaintext).map_err(|err| {
        StoreError::Crypto(format!("decrypted vault payload is not valid UTF-8: {err}"))
    })
}

/// Derives a 256-bit key using PBKDF2-HMAC-SHA256 matching WebCrypto `deriveKey`.
pub fn derive_aes256_key(passphrase: &str, salt: &[u8], iterations: u32) -> [u8; AES_256_KEY_LEN] {
    let mut key = [0_u8; AES_256_KEY_LEN];
    pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, iterations, &mut key);
    key
}
