//! Personal encrypted WebDAV sync.
//!
//! Remote layout:
//!   ferry/<vault_id>/vault.json
//!   ferry/<vault_id>/devices/<device_id>/op-<seq20>-<uuid>.fseg
//!
//! Each sync pushes one immutable segment containing the full current state
//! (encrypted, records carry HLCs for last-write-wins). Pulling reads segments
//! from other devices in sequence order and applies any record newer than the
//! local one. Deletions are soft tombstones.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

use crate::crypto;
use crate::db;
use crate::webdav::WebDav;

const NONCE_LEN: usize = 24;
const WRAP_AAD: &[u8] = b"ferry-vault-key-v1";

static HLC: OnceLock<Mutex<(u64, u32)>> = OnceLock::new();
static SYNC_RUN: OnceLock<Mutex<()>> = OnceLock::new();

fn hlc_state() -> &'static Mutex<(u64, u32)> {
    HLC.get_or_init(|| Mutex::new((0, 0)))
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A monotonically increasing hybrid logical clock string (sortable).
pub fn next_hlc() -> String {
    let now = now_millis();
    let mut st = hlc_state().lock().unwrap_or_else(|e| e.into_inner());
    if now > st.0 {
        *st = (now, 0);
    } else {
        st.1 = st.1.saturating_add(1);
    }
    format!("{:013}-{:04}", st.0, st.1)
}

fn observe_hlc(hlc: &str) {
    if let Some((ms, ctr)) = parse_hlc(hlc) {
        let mut st = hlc_state().lock().unwrap_or_else(|e| e.into_inner());
        if (ms, ctr) > *st {
            *st = (ms, ctr);
        }
    }
}

fn parse_hlc(hlc: &str) -> Option<(u64, u32)> {
    let (ms, ctr) = hlc.split_once('-')?;
    Some((ms.parse().ok()?, ctr.parse().ok()?))
}

// ---------------------------------------------------------------------------
// Crypto

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    OsRng.fill_bytes(&mut buf);
    buf
}

fn encrypt(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let cipher_key = Key::from(*key);
    let cipher = XChaCha20Poly1305::new(&cipher_key);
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
    Ok((nonce.to_vec(), ciphertext))
}

fn decrypt(key: &[u8; 32], aad: &[u8], nonce: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if nonce.len() != NONCE_LEN {
        return Err("加密数据 nonce 长度无效".to_owned());
    }
    let mut nonce_arr = [0u8; NONCE_LEN];
    nonce_arr.copy_from_slice(nonce);
    let cipher_key = Key::from(*key);
    let cipher = XChaCha20Poly1305::new(&cipher_key);
    let xnonce = XNonce::from(nonce_arr);
    cipher
        .decrypt(
            &xnonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| "解密失败（密码错误或数据损坏）".to_owned())
}

fn derive_kek(passphrase: &str, salt: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut out)
        .map_err(|e| format!("派生密钥失败: {e}"))?;
    Ok(out)
}

fn derive_segment_key(vault_key: &[u8; 32], vault_id: &str, device_id: &str, seq: u64) -> Result<[u8; 32], String> {
    let hk = Hkdf::<Sha256>::new(Some(vault_id.as_bytes()), vault_key);
    let info = format!("ferry-seg-v1:{vault_id}:{device_id}:{seq}");
    let mut okm = [0u8; 32];
    hk.expand(info.as_bytes(), &mut okm).map_err(|_| "派生分段密钥失败".to_owned())?;
    Ok(okm)
}

// ---------------------------------------------------------------------------
// Remote metadata

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultFile {
    version: u32,
    vault_id: String,
    created_at: i64,
    kdf: String,
    salt: String,
    nonce: String,
    wrapped_key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SegmentEnvelope {
    magic: String,
    vault_id: String,
    device_id: String,
    seq: u64,
    created_at: i64,
    nonce: String,
    data: String,
    /// A full snapshot rather than an incremental delta.
    #[serde(default)]
    full: bool,
}

// ---------------------------------------------------------------------------
// Records

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct SyncHost {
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
    hlc: String,
    deleted_at: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct SyncForward {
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
    hlc: String,
    deleted_at: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct SyncKnownHost {
    host: String,
    port: u16,
    key_type: String,
    public_key: String,
    fingerprint: String,
    updated_at: i64,
    hlc: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SegmentPayload {
    hosts: Vec<SyncHost>,
    forwards: Vec<SyncForward>,
    known_hosts: Vec<SyncKnownHost>,
}

// ---------------------------------------------------------------------------
// Local config storage

fn get_config(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM sync_config WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn set_config(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO sync_config (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| format!("写入同步配置失败: {e}"))?;
    Ok(())
}

struct SyncConfig {
    url: String,
    username: String,
    password: String,
    vault_key: [u8; 32],
    vault_id: String,
    device_id: String,
    local_seq: u64,
    last_push_hlc: String,
    cursors: HashMap<String, u64>,
}

fn load_config(conn: &Connection) -> Result<SyncConfig, String> {
    let url = get_config(conn, "url").ok_or_else(|| "尚未配置同步".to_owned())?;
    let username = get_config(conn, "username").unwrap_or_default();
    let password = match get_config(conn, "password_enc") {
        Some(raw) => {
            let blob = B64.decode(raw).map_err(|_| "同步密码数据损坏".to_owned())?;
            crypto::open(&blob)?
        }
        None => String::new(),
    };
    let vault_key_b64 = match get_config(conn, "vault_key_enc") {
        Some(raw) => {
            let blob = B64.decode(raw).map_err(|_| "保险库密钥数据损坏".to_owned())?;
            crypto::open(&blob)?
        }
        None => return Err("尚未解锁保险库".to_owned()),
    };
    let key_bytes = B64.decode(vault_key_b64.trim()).map_err(|_| "保险库密钥格式错误".to_owned())?;
    if key_bytes.len() != 32 {
        return Err("保险库密钥长度错误".to_owned());
    }
    let mut vault_key = [0u8; 32];
    vault_key.copy_from_slice(&key_bytes);
    let vault_id = get_config(conn, "vault_id").ok_or_else(|| "缺少 vault_id".to_owned())?;
    let device_id = get_config(conn, "device_id").ok_or_else(|| "缺少 device_id".to_owned())?;
    let local_seq = get_config(conn, "local_seq").and_then(|s| s.parse().ok()).unwrap_or(0);
    let last_push_hlc = get_config(conn, "last_push_hlc").unwrap_or_default();
    let cursors = get_config(conn, "cursors")
        .and_then(|s| serde_json::from_str::<HashMap<String, u64>>(&s).ok())
        .unwrap_or_default();
    // Seed the clock from previously seen stamps so a clock rollback or a
    // restart cannot produce HLCs that are older than what was already
    // pushed or applied (which would make new edits invisible to sync).
    observe_hlc(&last_push_hlc);
    for table in ["hosts", "port_forwards", "known_hosts"] {
        if let Ok(Some(max)) = conn.query_row(
            &format!("SELECT MAX(hlc) FROM {table}"),
            [],
            |r| r.get::<_, Option<String>>(0),
        ) {
            observe_hlc(&max);
        }
    }
    Ok(SyncConfig {
        url,
        username,
        password,
        vault_key,
        vault_id,
        device_id,
        local_seq,
        last_push_hlc,
        cursors,
    })
}

fn save_password(conn: &Connection, password: &str) -> Result<(), String> {
    let sealed = crypto::seal(password)?;
    set_config(conn, "password_enc", &B64.encode(sealed))
}

fn save_vault_key(conn: &Connection, vault_key: &[u8; 32]) -> Result<(), String> {
    let sealed = crypto::seal(&B64.encode(vault_key))?;
    set_config(conn, "vault_key_enc", &B64.encode(sealed))
}

// ---------------------------------------------------------------------------
// Export / apply

fn export_payload(conn: &Connection, since: &str) -> Result<SegmentPayload, String> {
    // Give rows written before HLC tracking a stamp so incremental pushes include them once.
    let stamp = next_hlc();
    let _ = conn.execute("UPDATE hosts SET hlc = ?1 WHERE hlc IS NULL", params![stamp]);
    let _ = conn.execute("UPDATE port_forwards SET hlc = ?1 WHERE hlc IS NULL", params![stamp]);
    let _ = conn.execute("UPDATE known_hosts SET hlc = ?1 WHERE hlc IS NULL", params![stamp]);
    let mut hosts = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, host, port, username, protocol, auth_method, key_path, jump_ids_json, password_enc, passphrase_enc, created_at, updated_at, hlc, deleted_at, group_name, tags_json, favorite FROM hosts WHERE hlc > ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![since], |r| {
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
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<i64>>(14)?,
                    r.get::<_, Option<String>>(15)?,
                    r.get::<_, Option<String>>(16)?,
                    r.get::<_, Option<i64>>(17)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let deleted = row.14.is_some();
            let password = if deleted {
                None
            } else {
                match row.9.as_deref() {
                    Some(blob) => Some(crypto::open(blob).map_err(|e| {
                        format!("无法解密主机 {} 的密码，已中止同步以保护凭据：{e}", row.0)
                    })?),
                    None => None,
                }
            };
            let passphrase = if deleted {
                None
            } else {
                match row.10.as_deref() {
                    Some(blob) => Some(crypto::open(blob).map_err(|e| {
                        format!("无法解密主机 {} 的私钥口令，已中止同步以保护凭据：{e}", row.0)
                    })?),
                    None => None,
                }
            };
            hosts.push(SyncHost {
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
                group: row.15.clone().unwrap_or_default(),
                tags: row
                    .16
                    .as_deref()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default(),
                favorite: row.17.unwrap_or(0) != 0,
                password,
                passphrase,
                created_at: row.11,
                updated_at: row.12,
                hlc: row.13.unwrap_or_else(|| "0000000000000-0000".to_owned()),
                deleted_at: row.14,
            });
        }
    }
    let mut forwards = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at, hlc, deleted_at FROM port_forwards WHERE hlc > ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![since], |r| {
                let auto: i64 = r.get(7)?;
                Ok(SyncForward {
                    id: r.get(0)?,
                    host_id: r.get(1)?,
                    kind: r.get(2)?,
                    bind_host: r.get(3)?,
                    bind_port: r.get(4)?,
                    target_host: r.get(5)?,
                    target_port: r.get(6)?,
                    auto_start: auto != 0,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                    hlc: r.get::<_, Option<String>>(10)?.unwrap_or_else(|| "0000000000000-0000".to_owned()),
                    deleted_at: r.get(11)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            forwards.push(row);
        }
    }
    let mut known_hosts = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT host, port, key_type, public_key, fingerprint, updated_at, hlc FROM known_hosts WHERE hlc > ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![since], |r| {
                Ok(SyncKnownHost {
                    host: r.get(0)?,
                    port: r.get(1)?,
                    key_type: r.get(2)?,
                    public_key: r.get(3)?,
                    fingerprint: r.get(4)?,
                    updated_at: r.get(5)?,
                    hlc: r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "0000000000000-0000".to_owned()),
                })
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            known_hosts.push(row);
        }
    }
    Ok(SegmentPayload {
        hosts,
        forwards,
        known_hosts,
    })
}

fn apply_payload(conn: &Connection, payload: &SegmentPayload) -> Result<(), String> {
    for h in &payload.hosts {
        observe_hlc(&h.hlc);
        let existing: Option<Option<String>> = conn
            .query_row("SELECT hlc FROM hosts WHERE id = ?1", params![h.id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(Some(old)) = existing {
            if old >= h.hlc {
                continue;
            }
        }
        let password_enc = match h.password.as_deref() {
            Some(p) if !p.is_empty() => Some(crypto::seal(p)?),
            _ => None,
        };
        let passphrase_enc = match h.passphrase.as_deref() {
            Some(p) if !p.is_empty() => Some(crypto::seal(p)?),
            _ => None,
        };
        let jump_json = serde_json::to_string(&h.jump_ids).unwrap_or_else(|_| "[]".to_owned());
        let tags_json = serde_json::to_string(&h.tags).unwrap_or_else(|_| "[]".to_owned());
        conn.execute(
            "INSERT INTO hosts (id, name, host, port, username, protocol, auth_method, password_enc, key_path, passphrase_enc, jump_ids_json, created_at, updated_at, hlc, deleted_at, group_name, tags_json, favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name, host = excluded.host, port = excluded.port, username = excluded.username,
               protocol = excluded.protocol, auth_method = excluded.auth_method, password_enc = excluded.password_enc,
               key_path = excluded.key_path, passphrase_enc = excluded.passphrase_enc, jump_ids_json = excluded.jump_ids_json,
               created_at = excluded.created_at, updated_at = excluded.updated_at, hlc = excluded.hlc, deleted_at = excluded.deleted_at,
               group_name = excluded.group_name, tags_json = excluded.tags_json, favorite = excluded.favorite",
            params![
                h.id,
                h.name,
                h.host,
                h.port as i64,
                h.username,
                h.protocol,
                h.auth_method,
                password_enc,
                h.key_path,
                passphrase_enc,
                jump_json,
                h.created_at,
                h.updated_at,
                h.hlc,
                h.deleted_at,
                h.group,
                tags_json,
                if h.favorite { 1i64 } else { 0i64 }
            ],
        )
        .map_err(|e| format!("应用远端主机失败: {e}"))?;
    }
    for f in &payload.forwards {
        observe_hlc(&f.hlc);
        let existing: Option<Option<String>> = conn
            .query_row("SELECT hlc FROM port_forwards WHERE id = ?1", params![f.id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(Some(old)) = existing {
            if old >= f.hlc {
                continue;
            }
        }
        let auto = if f.auto_start { 1i64 } else { 0i64 };
        conn.execute(
            "INSERT INTO port_forwards (id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at, hlc, deleted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
               host_id = excluded.host_id, kind = excluded.kind, bind_host = excluded.bind_host, bind_port = excluded.bind_port,
               target_host = excluded.target_host, target_port = excluded.target_port, auto_start = excluded.auto_start,
               created_at = excluded.created_at, updated_at = excluded.updated_at, hlc = excluded.hlc, deleted_at = excluded.deleted_at",
            params![
                f.id,
                f.host_id,
                f.kind,
                f.bind_host,
                f.bind_port as i64,
                f.target_host,
                f.target_port.map(|p| p as i64),
                auto,
                f.created_at,
                f.updated_at,
                f.hlc,
                f.deleted_at
            ],
        )
        .map_err(|e| format!("应用远端转发失败: {e}"))?;
    }
    for k in &payload.known_hosts {
        observe_hlc(&k.hlc);
        let existing: Option<Option<String>> = conn
            .query_row(
                "SELECT hlc FROM known_hosts WHERE host = ?1 AND port = ?2",
                params![k.host, k.port as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(Some(old)) = existing {
            if old >= k.hlc {
                continue;
            }
        }
        conn.execute(
            "INSERT INTO known_hosts (host, port, key_type, public_key, fingerprint, updated_at, hlc)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(host, port) DO UPDATE SET
               key_type = excluded.key_type, public_key = excluded.public_key, fingerprint = excluded.fingerprint,
               updated_at = excluded.updated_at, hlc = excluded.hlc",
            params![k.host, k.port as i64, k.key_type, k.public_key, k.fingerprint, k.updated_at, k.hlc],
        )
        .map_err(|e| format!("应用远端主机指纹失败: {e}"))?;
    }
    Ok(())
}

fn max_payload_hlc(payload: &SegmentPayload) -> String {
    let mut max = String::new();
    for h in &payload.hosts {
        if h.hlc > max {
            max = h.hlc.clone();
        }
    }
    for f in &payload.forwards {
        if f.hlc > max {
            max = f.hlc.clone();
        }
    }
    for k in &payload.known_hosts {
        if k.hlc > max {
            max = k.hlc.clone();
        }
    }
    max
}

// ---------------------------------------------------------------------------
// Segment encode / decode

fn encode_segment(
    config: &SyncConfig,
    seq: u64,
    payload: &SegmentPayload,
    full: bool,
) -> Result<Vec<u8>, String> {
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let key = derive_segment_key(&config.vault_key, &config.vault_id, &config.device_id, seq)?;
    let aad = format!("FSEG1:{}:{}:{}", config.vault_id, config.device_id, seq);
    let (nonce, ciphertext) = encrypt(&key, aad.as_bytes(), &plain)?;
    let env = SegmentEnvelope {
        magic: "FSEG1".to_owned(),
        vault_id: config.vault_id.clone(),
        device_id: config.device_id.clone(),
        seq,
        created_at: now_secs(),
        full,
        nonce: B64.encode(nonce),
        data: B64.encode(ciphertext),
    };
    serde_json::to_vec(&env).map_err(|e| e.to_string())
}

fn decode_segment(vault_key: &[u8; 32], expected_vault: &str, bytes: &[u8]) -> Result<(SegmentEnvelope, SegmentPayload), String> {
    let env: SegmentEnvelope =
        serde_json::from_slice(bytes).map_err(|e| format!("解析同步分段文失败: {e}"))?;
    if env.magic != "FSEG1" || env.vault_id != expected_vault {
        return Err("同步分段不属于当前保险库".to_owned());
    }
    let key = derive_segment_key(vault_key, &env.vault_id, &env.device_id, env.seq)?;
    let aad = format!("FSEG1:{}:{}:{}", env.vault_id, env.device_id, env.seq);
    let nonce = B64.decode(env.nonce.trim()).map_err(|_| "nonce 无效".to_owned())?;
    let data = B64.decode(env.data.trim()).map_err(|_| "分段密文无效".to_owned())?;
    let plain = decrypt(&key, aad.as_bytes(), &nonce, &data)?;
    let payload: SegmentPayload =
        serde_json::from_slice(&plain).map_err(|e| format!("解析同步记录失败: {e}"))?;
    Ok((env, payload))
}

// ---------------------------------------------------------------------------
// Public API

pub fn status_json() -> Result<String, String> {
    let conn = db::open_db()?;
    let configured = get_config(&conn, "vault_key_enc").is_some();
    let status = serde_json::json!({
        "configured": configured,
        "url": get_config(&conn, "url").unwrap_or_default(),
        "username": get_config(&conn, "username").unwrap_or_default(),
        "vaultId": get_config(&conn, "vault_id").unwrap_or_default(),
        "deviceId": get_config(&conn, "device_id").unwrap_or_default(),
        "lastSync": get_config(&conn, "last_sync").unwrap_or_default(),
    });
    Ok(status.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupInput {
    url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    passphrase: String,
    #[serde(default)]
    vault_id: Option<String>,
    mode: String,
}

pub fn setup(input_json: &str) -> Result<String, String> {
    let input: SetupInput =
        serde_json::from_str(input_json).map_err(|e| format!("同步配置格式错误: {e}"))?;
    if input.passphrase.trim().is_empty() {
        return Err("保险库主口令不能为空".to_owned());
    }
    let dav = WebDav::new(&input.url, &input.username, &input.password)?;
    let conn = db::open_db()?;

    if input.mode == "join" {
        let vault_id = input
            .vault_id
            .clone()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "加入保险库需要填写 vault ID".to_owned())?;
        let bytes = dav.get(&["ferry", &vault_id, "vault.json"])?;
        let vf: VaultFile = serde_json::from_slice(&bytes).map_err(|e| format!("vault.json 格式错误: {e}"))?;
        if vf.vault_id != vault_id {
            return Err("vault.json 的 vault id 不匹配".to_owned());
        }
        let salt = B64.decode(vf.salt.trim()).map_err(|_| "salt 无效".to_owned())?;
        let nonce = B64.decode(vf.nonce.trim()).map_err(|_| "wrapped key nonce 无效".to_owned())?;
        let wrapped = B64.decode(vf.wrapped_key.trim()).map_err(|_| "wrapped key 无效".to_owned())?;
        let kek = derive_kek(&input.passphrase, &salt)?;
        let key_bytes = decrypt(&kek, WRAP_AAD, &nonce, &wrapped).map_err(|_| "主口令错误，无法解开保险库".to_owned())?;
        if key_bytes.len() != 32 {
            return Err("保险库密钥长度错误".to_owned());
        }
        let mut vault_key = [0u8; 32];
        vault_key.copy_from_slice(&key_bytes);
        let device_id = Uuid::new_v4().to_string();
        dav.ensure_dirs(&["ferry", &vault_id, "devices", &device_id])?;
        set_config(&conn, "url", input.url.trim())?;
        set_config(&conn, "username", &input.username)?;
        save_password(&conn, &input.password)?;
        set_config(&conn, "vault_id", &vault_id)?;
        set_config(&conn, "device_id", &device_id)?;
        save_vault_key(&conn, &vault_key)?;
        set_config(&conn, "local_seq", "0")?;
        set_config(&conn, "last_push_hlc", "")?;
        set_config(&conn, "cursors", "{}")?;
    } else {
        let vault_id = input
            .vault_id
            .clone()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let device_id = Uuid::new_v4().to_string();
        let salt = random_bytes::<16>();
        let kek = derive_kek(&input.passphrase, &salt)?;
        let vault_key = random_bytes::<32>();
        let (nonce, wrapped) = encrypt(&kek, WRAP_AAD, &vault_key)?;
        let vf = VaultFile {
            version: 1,
            vault_id: vault_id.clone(),
            created_at: now_secs(),
            kdf: "argon2id".to_owned(),
            salt: B64.encode(salt),
            nonce: B64.encode(nonce),
            wrapped_key: B64.encode(wrapped),
        };
        dav.ensure_dirs(&["ferry", &vault_id, "devices", &device_id])?;
        let vf_bytes = serde_json::to_vec(&vf).map_err(|e| e.to_string())?;
        dav.put(&["ferry", &vault_id, "vault.json"], vf_bytes)?;
        set_config(&conn, "url", input.url.trim())?;
        set_config(&conn, "username", &input.username)?;
        save_password(&conn, &input.password)?;
        set_config(&conn, "vault_id", &vault_id)?;
        set_config(&conn, "device_id", &device_id)?;
        save_vault_key(&conn, &vault_key)?;
        set_config(&conn, "local_seq", "0")?;
        set_config(&conn, "last_push_hlc", "")?;
        set_config(&conn, "cursors", "{}")?;
    }
    sync_now()
}

pub fn reset_local() -> Result<String, String> {
    let conn = db::open_db()?;
    conn.execute("DELETE FROM sync_config", []).map_err(|e| e.to_string())?;
    Ok("{}".to_owned())
}

fn file_seq(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("op-")?.strip_suffix(".fseg")?;
    rest.split('-').next()?.parse().ok()
}

/// Whether local records changed since the last pushed segment.
pub fn pending() -> Result<bool, String> {
    let conn = db::open_db()?;
    if get_config(&conn, "vault_key_enc").is_none() {
        return Ok(false);
    }
    let since = get_config(&conn, "last_push_hlc").unwrap_or_default();
    let count: i64 = conn
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM hosts WHERE hlc IS NULL OR hlc > ?1) +
                (SELECT COUNT(*) FROM port_forwards WHERE hlc IS NULL OR hlc > ?1) +
                (SELECT COUNT(*) FROM known_hosts WHERE hlc IS NULL OR hlc > ?1)",
            params![since],
            |row| row.get(0),
        )
        .map_err(|e| format!("检查同步变更失败: {e}"))?;
    Ok(count > 0)
}

pub fn sync_now() -> Result<String, String> {
    let _running = SYNC_RUN
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let conn = db::open_db()?;
    let mut config = load_config(&conn)?;
    let dav = WebDav::new(&config.url, &config.username, &config.password)?;
    let mut pulled = 0usize;
    let mut errors: Vec<String> = Vec::new();

    // 1. Pull new segments from other devices.
    let device_names = match dav.propfind_names(&["ferry", &config.vault_id, "devices"], "1") {
        Ok(list) => list,
        Err(e) => return Err(format!("读取远端设备目录失败: {e}")),
    };
    for dev in device_names {
        if dev.is_empty() || dev == config.device_id || dev.contains('/') {
            continue;
        }
        let files = match dav.propfind_names(&["ferry", &config.vault_id, "devices", &dev], "1") {
            Ok(list) => list,
            Err(_) => continue,
        };
        let mut segs: Vec<(u64, String)> = files
            .into_iter()
            .filter_map(|name| file_seq(&name).map(|seq| (seq, name)))
            .collect();
        segs.sort_by_key(|(seq, _)| *seq);
        let cursor = config.cursors.get(&dev).copied().unwrap_or(0);
        for (seq, name) in segs {
            if seq <= cursor {
                continue;
            }
            match dav
                .get(&["ferry", &config.vault_id, "devices", &dev, &name])
                .and_then(|bytes| decode_segment(&config.vault_key, &config.vault_id, &bytes))
            {
                Ok((env, payload)) => {
                    if env.device_id != dev || env.seq != seq {
                        errors.push(format!("分段 {name} 元数据不一致，已跳过"));
                        continue;
                    }
                    match apply_payload(&conn, &payload) {
                        Ok(()) => {
                            let _ = observe_hlc(&max_payload_hlc(&payload));
                            config.cursors.insert(dev.clone(), seq);
                            pulled += 1;
                        }
                        Err(e) => errors.push(format!("应用分段 {name} 失败: {e}")),
                    }
                }
                Err(e) => errors.push(format!("读取分段 {name} 失败: {e}")),
            }
        }
    }

    // 2. Push an incremental segment (a full snapshot every 20 pushes). A
    // full snapshot also lets us compact this device's older segments.
    let seq = config.local_seq + 1;
    let full = seq == 1 || seq % 20 == 0;
    let since = if full {
        String::new()
    } else {
        config.last_push_hlc.clone()
    };
    let payload = export_payload(&conn, &since)?;
    let changed = payload.hosts.len() + payload.forwards.len() + payload.known_hosts.len();
    let mut pushed = 0usize;
    if full || changed > 0 {
        let seg = encode_segment(&config, seq, &payload, full)?;
        let name = format!("op-{:020}-{}.fseg", seq, Uuid::new_v4().simple());
        dav.ensure_dirs(&["ferry", &config.vault_id, "devices", &config.device_id])?;
        dav.put(
            &["ferry", &config.vault_id, "devices", &config.device_id, &name],
            seg,
        )?;
        config.local_seq = seq;
        pushed = 1;
        let max = max_payload_hlc(&payload);
        if max > config.last_push_hlc {
            config.last_push_hlc = max;
        }
        if full {
            // Older segments are covered by this snapshot. Best-effort.
            if let Ok(files) =
                dav.propfind_names(&["ferry", &config.vault_id, "devices", &config.device_id], "1")
            {
                for file in files {
                    if let Some(old) = file_seq(&file) {
                        if old < seq {
                            let _ = dav.delete(&[
                                "ferry",
                                &config.vault_id,
                                "devices",
                                &config.device_id,
                                &file,
                            ]);
                        }
                    }
                }
            }
        }
    }

    set_config(&conn, "local_seq", &config.local_seq.to_string())?;
    set_config(&conn, "last_push_hlc", &config.last_push_hlc)?;
    set_config(
        &conn,
        "cursors",
        &serde_json::to_string(&config.cursors).map_err(|e| e.to_string())?,
    )?;
    let last_sync = now_secs();
    set_config(&conn, "last_sync", &last_sync.to_string())?;

    let summary = serde_json::json!({
        "ok": true,
        "pulled": pulled,
        "pushed": pushed,
        "changed": changed,
        "full": full,
        "vaultId": config.vault_id,
        "lastSync": last_sync,
        "warnings": errors,
    });
    Ok(summary.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlc_is_monotonic_and_tracks_seen_stamps() {
        let a = next_hlc();
        let b = next_hlc();
        assert!(b > a, "{b} should sort after {a}");
        let seen = format!("{:013}-0007", now_millis() + 5000);
        observe_hlc(&seen);
        let next = next_hlc();
        assert!(next > seen, "{next} should sort after observed {seen}");
    }
}
