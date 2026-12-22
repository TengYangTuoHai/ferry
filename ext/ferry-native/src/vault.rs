//! Encrypted `.ferryvault` export / import.
//!
//! A random 32-byte vault key encrypts the payload. The key is wrapped twice:
//! with an Argon2id key from the user's passphrase, and with one from a
//! generated recovery key. Either secret can open the file.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::Argon2;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::db;

const MAGIC: &str = "FERRYVAULT1";
const VERSION: u32 = 1;
const NONCE_LEN: usize = 24;
const SALT_LEN: usize = 16;
const AAD_WRAP_PASS: &[u8] = b"ferryvault-wrap-passphrase-v1";
const AAD_WRAP_RECOVERY: &[u8] = b"ferryvault-wrap-recovery-v1";
const AAD_PAYLOAD: &[u8] = b"ferryvault-payload-v1";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wrap {
    nonce: String,
    data: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultFile {
    magic: String,
    version: u32,
    salt: String,
    passphrase_wrap: Wrap,
    recovery_wrap: Wrap,
    payload: Wrap,
    created_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultHost {
    id: String,
    name: String,
    host: String,
    port: u16,
    username: String,
    protocol: String,
    auth_method: String,
    key_path: Option<String>,
    jump_ids: Vec<String>,
    #[serde(default)]
    group: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    favorite: bool,
    password: Option<String>,
    passphrase: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultForward {
    id: String,
    host_id: String,
    kind: String,
    bind_host: String,
    bind_port: u16,
    target_host: Option<String>,
    target_port: Option<u16>,
    auto_start: bool,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultKnownHost {
    host: String,
    port: u16,
    key_type: String,
    public_key: String,
    fingerprint: String,
    updated_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultPayload {
    version: u32,
    exported_at: i64,
    hosts: Vec<VaultHost>,
    forwards: Vec<VaultForward>,
    known_hosts: Vec<VaultKnownHost>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub path: String,
    pub passphrase: String,
    /// Optional host ids: export only these hosts, their forwards and no
    /// known_hosts (used by automation and future selective export).
    #[serde(default)]
    pub host_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub path: String,
    pub secret: String,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportResult {
    path: String,
    recovery_key: String,
    hosts: usize,
    forwards: usize,
    known_hosts: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResult {
    hosts: usize,
    forwards: usize,
    known_hosts: usize,
    skipped: usize,
    warnings: Vec<String>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    OsRng.fill_bytes(&mut out);
    out
}

fn derive_key(secret: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(secret.as_bytes(), salt, &mut key)
        .map_err(|e| format!("派生密钥失败: {e}"))?;
    Ok(key)
}

fn seal(key: &[u8; 32], plain: &[u8], aad: &[u8]) -> Result<Wrap, String> {
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let nonce = random_bytes::<NONCE_LEN>();
    let xnonce = XNonce::from(nonce);
    let ciphertext = cipher
        .encrypt(
            &xnonce,
            Payload {
                msg: plain,
                aad,
            },
        )
        .map_err(|_| "加密失败".to_owned())?;
    Ok(Wrap {
        nonce: B64.encode(nonce),
        data: B64.encode(ciphertext),
    })
}

fn open(key: &[u8; 32], wrap: &Wrap, aad: &[u8]) -> Result<Vec<u8>, String> {
    let nonce = B64
        .decode(wrap.nonce.as_bytes())
        .map_err(|_| "保险库 nonce 格式错误".to_owned())?;
    if nonce.len() != NONCE_LEN {
        return Err("保险库 nonce 长度错误".to_owned());
    }
    let mut nonce_arr = [0u8; NONCE_LEN];
    nonce_arr.copy_from_slice(&nonce);
    let ciphertext = B64
        .decode(wrap.data.as_bytes())
        .map_err(|_| "保险库密文格式错误".to_owned())?;
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let xnonce = XNonce::from(nonce_arr);
    cipher
        .decrypt(
            &xnonce,
            Payload {
                msg: &ciphertext,
                aad,
            },
        )
        .map_err(|_| "解密失败".to_owned())
}

fn format_recovery(bytes: &[u8]) -> String {
    let raw = B64URL.encode(bytes);
    raw.as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("-")
}

fn normalize_recovery(secret: &str) -> String {
    secret
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

fn expand_path(path: &str) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

fn read_payload(
    conn: &rusqlite::Connection,
    filter: Option<&std::collections::HashSet<String>>,
) -> Result<VaultPayload, String> {
    let mut hosts = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, host, port, username, protocol, auth_method, key_path, jump_ids_json,
                        password_enc, passphrase_enc, group_name, tags_json, favorite, created_at, updated_at
                 FROM hosts WHERE deleted_at IS NULL ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, u16>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<Vec<u8>>>(9)?,
                    r.get::<_, Option<Vec<u8>>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<i64>>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Some(filter) = filter {
                if !filter.contains(&row.0) {
                    continue;
                }
            }
            let password = match row.9.as_deref() {
                Some(blob) => Some(crypto::open(blob).map_err(|e| {
                    format!("无法解密主机 {} 的密码，已中止导出以保护凭据：{e}", row.0)
                })?),
                None => None,
            };
            let passphrase = match row.10.as_deref() {
                Some(blob) => Some(crypto::open(blob).map_err(|e| {
                    format!("无法解密主机 {} 的私钥口令，已中止导出以保护凭据：{e}", row.0)
                })?),
                None => None,
            };
            hosts.push(VaultHost {
                id: row.0,
                name: row.1,
                host: row.2,
                port: row.3,
                username: row.4,
                protocol: row.5.unwrap_or_else(|| "ssh".to_owned()),
                auth_method: row.6,
                key_path: row.7,
                jump_ids: row
                    .8
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default(),
                group: row.11.unwrap_or_default(),
                tags: row
                    .12
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default(),
                favorite: row.13.unwrap_or(0) != 0,
                password,
                passphrase,
                created_at: row.14,
                updated_at: row.15,
            });
        }
    }
    let mut forwards = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at
                 FROM port_forwards WHERE deleted_at IS NULL ORDER BY created_at ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(VaultForward {
                    id: r.get(0)?,
                    host_id: r.get(1)?,
                    kind: r.get(2)?,
                    bind_host: r.get(3)?,
                    bind_port: r.get(4)?,
                    target_host: r.get(5)?,
                    target_port: r.get(6)?,
                    auto_start: r.get::<_, i64>(7)? != 0,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for forward in rows.flatten() {
            if let Some(filter) = filter {
                if !filter.contains(&forward.host_id) {
                    continue;
                }
            }
            forwards.push(forward);
        }
    }
    let mut known_hosts = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT host, port, key_type, public_key, fingerprint, updated_at FROM known_hosts ORDER BY host, port")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(VaultKnownHost {
                    host: r.get(0)?,
                    port: r.get(1)?,
                    key_type: r.get(2)?,
                    public_key: r.get(3)?,
                    fingerprint: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        if filter.is_none() {
            known_hosts.extend(rows.flatten());
        }
    }
    Ok(VaultPayload {
        version: VERSION,
        exported_at: now(),
        hosts,
        forwards,
        known_hosts,
    })
}

pub fn export(payload: &str) -> Result<String, String> {
    let request: ExportRequest =
        serde_json::from_str(payload).map_err(|e| format!("导出参数格式错误: {e}"))?;
    if request.passphrase.trim().len() < 8 {
        return Err("主口令至少 8 个字符".to_owned());
    }
    let path = expand_path(&request.path);
    if path.as_os_str().is_empty() {
        return Err("导出路径为空".to_owned());
    }
    let conn = db::open_db()?;
    let filter: Option<std::collections::HashSet<String>> = request
        .host_ids
        .as_ref()
        .map(|ids| ids.iter().cloned().collect());
    let data = read_payload(&conn, filter.as_ref())?;
    let json = serde_json::to_vec(&data).map_err(|e| e.to_string())?;

    let salt = random_bytes::<SALT_LEN>();
    let mut vault_key = [0u8; 32];
    OsRng.fill_bytes(&mut vault_key);
    let pass_key = derive_key(request.passphrase.trim(), &salt)?;
    let mut recovery_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut recovery_bytes);
    let recovery_key = format_recovery(&recovery_bytes);
    let recovery_norm = normalize_recovery(&recovery_key);
    let recovery_kek = derive_key(&recovery_norm, &salt)?;

    let file = VaultFile {
        magic: MAGIC.to_owned(),
        version: VERSION,
        salt: B64.encode(salt),
        passphrase_wrap: seal(&pass_key, &vault_key, AAD_WRAP_PASS)?,
        recovery_wrap: seal(&recovery_kek, &vault_key, AAD_WRAP_RECOVERY)?,
        payload: seal(&vault_key, &json, AAD_PAYLOAD)?,
        created_at: now(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败: {e}"))?;
        }
    }
    fs::write(&path, bytes).map_err(|e| format!("写入保险库失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    let result = ExportResult {
        path: path.to_string_lossy().into_owned(),
        recovery_key,
        hosts: data.hosts.len(),
        forwards: data.forwards.len(),
        known_hosts: data.known_hosts.len(),
    };
    serde_json::to_string(&result).map_err(|e| e.to_string())
}

pub fn import(payload: &str) -> Result<String, String> {
    let request: ImportRequest =
        serde_json::from_str(payload).map_err(|e| format!("导入参数格式错误: {e}"))?;
    let path = expand_path(&request.path);
    let bytes = fs::read(&path).map_err(|e| format!("读取保险库失败: {e}"))?;
    let file: VaultFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("保险库文件格式错误: {e}"))?;
    if file.magic != MAGIC {
        return Err("不是 Ferry 保险库文件".to_owned());
    }
    if file.version > VERSION {
        return Err("保险库版本过新，请升级 Ferry".to_owned());
    }
    let salt = B64
        .decode(file.salt.as_bytes())
        .map_err(|_| "保险库 salt 格式错误".to_owned())?;
    let secret = request.secret.trim();
    if secret.is_empty() {
        return Err("请输入主口令或恢复密钥".to_owned());
    }

    let pass_key = derive_key(secret, &salt)?;
    let mut vault_key = open(&pass_key, &file.passphrase_wrap, AAD_WRAP_PASS).ok();
    if vault_key.is_none() {
        let recovery = normalize_recovery(secret);
        if !recovery.is_empty() {
            let recovery_key = derive_key(&recovery, &salt)?;
            vault_key = open(&recovery_key, &file.recovery_wrap, AAD_WRAP_RECOVERY).ok();
        }
    }
    let Some(vault_key) = vault_key else {
        return Err("主口令或恢复密钥不正确".to_owned());
    };
    if vault_key.len() != 32 {
        return Err("保险库密钥长度错误".to_owned());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&vault_key);
    let plain = open(&key, &file.payload, AAD_PAYLOAD)?;
    let data: VaultPayload =
        serde_json::from_slice(&plain).map_err(|e| format!("保险库内容格式错误: {e}"))?;

    let conn = db::open_db()?;
    let mut warnings = Vec::new();
    let mut imported_hosts = 0usize;
    let mut imported_forwards = 0usize;
    let mut imported_known = 0usize;
    let mut skipped = 0usize;

    for host in &data.hosts {
        let exists: Option<String> = conn
            .query_row("SELECT id FROM hosts WHERE id = ?1", [&host.id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_some() && !request.overwrite {
            skipped += 1;
            continue;
        }
        let input = db::HostInput {
            id: Some(host.id.clone()),
            name: host.name.clone(),
            host: host.host.clone(),
            port: Some(host.port),
            username: host.username.clone(),
            protocol: Some(host.protocol.clone()),
            auth_method: host.auth_method.clone(),
            password: host.password.clone(),
            key_path: host.key_path.clone(),
            passphrase: host.passphrase.clone(),
            jump_ids: Some(host.jump_ids.clone()),
            group: Some(host.group.clone()),
            tags: Some(host.tags.clone()),
            favorite: Some(host.favorite),
        };
        match db::save_host(&conn, input) {
            Ok(_) => imported_hosts += 1,
            Err(e) => warnings.push(format!("导入主机 {} 失败：{e}", host.name)),
        }
    }

    for forward in &data.forwards {
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM port_forwards WHERE id = ?1",
                [&forward.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_some() && !request.overwrite {
            skipped += 1;
            continue;
        }
        let input = db::PortForwardInput {
            id: Some(forward.id.clone()),
            host_id: forward.host_id.clone(),
            kind: forward.kind.clone(),
            bind_host: Some(forward.bind_host.clone()),
            bind_port: forward.bind_port,
            target_host: forward.target_host.clone(),
            target_port: forward.target_port,
            auto_start: Some(forward.auto_start),
        };
        match db::save_port_forward(&conn, input) {
            Ok(_) => imported_forwards += 1,
            Err(e) => warnings.push(format!("导入转发失败：{e}")),
        }
    }

    for known in &data.known_hosts {
        let exists: Option<String> = conn
            .query_row(
                "SELECT fingerprint FROM known_hosts WHERE host = ?1 AND port = ?2",
                rusqlite::params![known.host, known.port as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_some() && !request.overwrite {
            skipped += 1;
            continue;
        }
        let result = if exists.is_some() {
            db::restore_known_host(
                &conn,
                &known.host,
                known.port,
                &known.key_type,
                &known.public_key,
                &known.fingerprint,
            )
        } else {
            db::import_known_host(
                &conn,
                &known.host,
                known.port,
                &known.key_type,
                &known.public_key,
                &known.fingerprint,
            )
            .map(|inserted| inserted)
        };
        match result {
            Ok(true) => imported_known += 1,
            Ok(false) => {}
            Err(e) => warnings.push(format!("导入 known_hosts 失败：{e}")),
        }
    }

    let result = ImportResult {
        hosts: imported_hosts,
        forwards: imported_forwards,
        known_hosts: imported_known,
        skipped,
        warnings,
    };
    serde_json::to_string(&result).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_unwraps_with_both_secrets() {
        let salt = random_bytes::<SALT_LEN>();
        let vault_key = random_bytes::<32>();
        let pass = derive_key("correct horse battery", &salt).unwrap();
        let recovery = format_recovery(&random_bytes::<24>());
        let recovery_key = derive_key(&normalize_recovery(&recovery), &salt).unwrap();
        let a = seal(&pass, &vault_key, AAD_WRAP_PASS).unwrap();
        let b = seal(&recovery_key, &vault_key, AAD_WRAP_RECOVERY).unwrap();
        assert_eq!(open(&pass, &a, AAD_WRAP_PASS).unwrap(), vault_key);
        assert_eq!(open(&recovery_key, &b, AAD_WRAP_RECOVERY).unwrap(), vault_key);
        assert!(open(&pass, &b, AAD_WRAP_RECOVERY).is_err());
    }

    #[test]
    fn payload_round_trip() {
        let key = random_bytes::<32>();
        let data = VaultPayload {
            version: VERSION,
            exported_at: 1,
            hosts: vec![VaultHost {
                id: "h1".to_owned(),
                name: "box".to_owned(),
                host: "example.com".to_owned(),
                port: 22,
                username: "root".to_owned(),
                protocol: "ssh".to_owned(),
                auth_method: "password".to_owned(),
                key_path: None,
                jump_ids: vec![],
                group: "Prod".to_owned(),
                tags: vec!["web".to_owned()],
                favorite: true,
                password: Some("secret".to_owned()),
                passphrase: None,
                created_at: 1,
                updated_at: 2,
            }],
            forwards: vec![],
            known_hosts: vec![],
        };
        let json = serde_json::to_vec(&data).unwrap();
        let wrap = seal(&key, &json, AAD_PAYLOAD).unwrap();
        let plain = open(&key, &wrap, AAD_PAYLOAD).unwrap();
        let back: VaultPayload = serde_json::from_slice(&plain).unwrap();
        assert_eq!(back.hosts[0].name, "box");
        assert_eq!(back.hosts[0].group, "Prod");
        assert!(back.hosts[0].favorite);
    }

    #[test]
    fn recovery_key_normalization() {
        let key = format_recovery(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(normalize_recovery(&key), key.replace('-', ""));
    }
}
