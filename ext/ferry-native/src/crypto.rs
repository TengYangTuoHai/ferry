//! Local secret protection for Phase 0.
//!
//! The key lives in the app data directory with 0600 permissions. This is a
//! placeholder for the OS keychain (Keychain / Credential Manager / Secret
//! Service / Keystore) planned for the MVP.
//!
//! The key file is created atomically with 0600 (never written world-readable),
//! and a corrupt/short key is reported as an error instead of being replaced:
//! replacing it would silently make every stored password undecryptable.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use rand::rngs::OsRng;
use rand::RngCore;

const AAD: &[u8] = b"ferry-local-v1";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;

static KEY_LOCK: Mutex<()> = Mutex::new(());

fn data_dir() -> Result<PathBuf, String> {
    crate::paths::app_data_dir()
}

fn key_path() -> Result<PathBuf, String> {
    Ok(data_dir()?.join("local.key"))
}

fn read_key(path: &Path) -> Result<[u8; KEY_LEN], String> {
    let bytes = fs::read(path).map_err(|e| format!("读取本机密钥失败: {e}"))?;
    if bytes.len() != KEY_LEN {
        return Err(format!(
            "本机密钥文件 {} 已损坏（{} 字节，应为 {} 字节）；为避免丢失已保存的密码，Ferry 不会自动重新生成它。请从备份恢复该文件，或删除它后重新输入所有凭据。",
            path.display(),
            bytes.len(),
            KEY_LEN
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o600);
        if mode & 0o077 != 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn create_key(path: &Path) -> Result<Option<[u8; KEY_LEN]>, String> {
    let mut key = [0u8; KEY_LEN];
    OsRng.fill_bytes(&mut key);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
        Err(e) => return Err(format!("创建本机密钥失败: {e}")),
    };
    if let Err(e) = file.write_all(&key) {
        let _ = fs::remove_file(path);
        return Err(format!("写入本机密钥失败: {e}"));
    }
    if let Err(e) = file.sync_all() {
        let _ = fs::remove_file(path);
        return Err(format!("刷新本机密钥失败: {e}"));
    }
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(Some(key))
}

/// Loads the local key, creating it on first use. A concurrent first use is
/// serialized in-process, and `create_new` prevents two processes from
/// overwriting each other's key.
fn local_key_at(path: &Path) -> Result<[u8; KEY_LEN], String> {
    let _guard = KEY_LOCK.lock().map_err(|_| "本机密钥锁已损坏".to_owned())?;
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => read_key(path),
        Ok(_) => Err(format!("本机密钥路径 {} 不是文件", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match create_key(path)? {
            Some(key) => Ok(key),
            // Another process created it between our metadata check and open.
            None => read_key(path),
        },
        Err(e) => Err(format!("读取本机密钥失败: {e}")),
    }
}

fn local_key() -> Result<[u8; KEY_LEN], String> {
    local_key_at(&key_path()?)
}

fn seal_with(key: &[u8; KEY_LEN], plain: &str) -> Result<Vec<u8>, String> {
    let cipher_key = Key::from(*key);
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
        .map_err(|_| "加密凭据失败".to_owned())?;
    let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open_with(key: &[u8; KEY_LEN], blob: &[u8]) -> Result<String, String> {
    if blob.len() <= NONCE_LEN {
        return Err("凭据数据过短".to_owned());
    }
    let cipher_key = Key::from(*key);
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
        .map_err(|_| "解密凭据失败（本机密钥已更换或数据损坏）".to_owned())?;
    String::from_utf8(plain).map_err(|_| "凭据不是有效的 UTF-8".to_owned())
}

pub fn seal(plain: &str) -> Result<Vec<u8>, String> {
    seal_with(&local_key()?, plain)
}

pub fn open(blob: &[u8]) -> Result<String, String> {
    open_with(&local_key()?, blob)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ferry-crypto-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_once_and_reuses_the_same_key() {
        let dir = temp_dir("key");
        let path = dir.join("local.key");
        let first = local_key_at(&path).unwrap();
        let second = local_key_at(&path).unwrap();
        assert_eq!(first, second);
        assert_eq!(fs::read(&path).unwrap().len(), KEY_LEN);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_key_is_reported_and_not_replaced() {
        let dir = temp_dir("corrupt");
        let path = dir.join("local.key");
        fs::write(&path, b"short").unwrap();
        let err = local_key_at(&path).expect_err("corrupt key must fail closed");
        assert!(err.contains("损坏"));
        assert_eq!(fs::read(&path).unwrap(), b"short");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sealed_blob_round_trips_and_detects_tampering() {
        let key = [7u8; KEY_LEN];
        let blob = seal_with(&key, "hunter2").unwrap();
        assert_eq!(open_with(&key, &blob).unwrap(), "hunter2");
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(open_with(&key, &tampered).is_err());
        assert!(open_with(&[8u8; KEY_LEN], &blob).is_err());
    }
}
