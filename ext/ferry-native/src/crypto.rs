//! Local secret protection for Phase 0.
//!
//! The key lives in the app data directory with 0600 permissions. This is a
//! placeholder for the OS keychain (Keychain / Credential Manager / Secret
//! Service / Keystore) planned for the MVP.

use std::fs;
use std::path::PathBuf;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use rand::rngs::OsRng;
use rand::RngCore;

const AAD: &[u8] = b"ferry-local-v1";
const NONCE_LEN: usize = 24;

fn data_dir() -> Result<PathBuf, String> {
    crate::paths::app_data_dir()
}

fn local_key() -> Result<[u8; 32], String> {
    let path = data_dir()?.join("local.key");
    if path.exists() {
        let bytes = fs::read(&path).map_err(|e| format!("read key: {e}"))?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    fs::write(&path, key).map_err(|e| format!("write key: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

pub fn seal(plain: &str) -> Result<Vec<u8>, String> {
    let key = local_key()?;
    let cipher_key = Key::from(key);
    let cipher = XChaCha20Poly1305::new(&cipher_key);
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let xnonce = XNonce::from(nonce);
    let ciphertext = cipher
        .encrypt(
            &xnonce,
            Payload {
                msg: plain.as_bytes(),
                aad: AAD,
            },
        )
        .map_err(|_| "encrypt secret failed".to_owned())?;
    let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn open(blob: &[u8]) -> Result<String, String> {
    if blob.len() <= NONCE_LEN {
        return Err("secret blob is too short".to_owned());
    }
    let key = local_key()?;
    let cipher_key = Key::from(key);
    let cipher = XChaCha20Poly1305::new(&cipher_key);
    let (nonce, ciphertext) = blob.split_at(NONCE_LEN);
    let mut nonce_arr = [0u8; NONCE_LEN];
    nonce_arr.copy_from_slice(nonce);
    let xnonce = XNonce::from(nonce_arr);
    let plain = cipher
        .decrypt(
            &xnonce,
            Payload {
                msg: ciphertext,
                aad: AAD,
            },
        )
        .map_err(|_| "decrypt secret failed".to_owned())?;
    String::from_utf8(plain).map_err(|_| "secret is not UTF-8".to_owned())
}
