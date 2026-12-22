//! SQLite persistence for hosts and known_hosts (Phase 0).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::crypto;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS hosts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL DEFAULT 22,
    username TEXT NOT NULL,
    protocol TEXT NOT NULL DEFAULT 'ssh',
    auth_method TEXT NOT NULL DEFAULT 'password',
    password_enc BLOB,
    key_path TEXT,
    passphrase_enc BLOB,
    jump_ids_json TEXT,
    group_name TEXT NOT NULL DEFAULT '',
    tags_json TEXT NOT NULL DEFAULT '[]',
    favorite INTEGER NOT NULL DEFAULT 0,
    last_used_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    hlc TEXT,
    deleted_at INTEGER
);

CREATE TABLE IF NOT EXISTS port_forwards (
    id TEXT PRIMARY KEY,
    host_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    bind_host TEXT NOT NULL DEFAULT '127.0.0.1',
    bind_port INTEGER NOT NULL,
    target_host TEXT,
    target_port INTEGER,
    auto_start INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    hlc TEXT,
    deleted_at INTEGER
);

CREATE TABLE IF NOT EXISTS sync_config (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS transfers (
    id TEXT PRIMARY KEY,
    backend TEXT NOT NULL,
    host_id TEXT NOT NULL DEFAULT '',
    direction TEXT NOT NULL,
    name TEXT NOT NULL,
    local_path TEXT NOT NULL DEFAULT '',
    remote_path TEXT NOT NULL,
    conflict TEXT NOT NULL DEFAULT 'rename',
    status TEXT NOT NULL,
    transferred INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT '',
    started_at INTEGER NOT NULL DEFAULT 0,
    finished_at INTEGER NOT NULL DEFAULT 0,
    data_path TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS known_hosts (
    host TEXT NOT NULL,
    port INTEGER NOT NULL,
    key_type TEXT NOT NULL,
    public_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    hlc TEXT,
    PRIMARY KEY (host, port)
);
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub protocol: String,
    pub auth_method: String,
    pub has_password: bool,
    pub key_path: Option<String>,
    pub jump_ids: Vec<String>,
    pub group: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub last_used_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub username: String,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default = "default_auth")]
    pub auth_method: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
    /// Ordered jump host ids used to reach this host.
    #[serde(default)]
    pub jump_ids: Option<Vec<String>>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub favorite: Option<bool>,
}

fn default_auth() -> String {
    "password".to_owned()
}

#[derive(Debug, Clone)]
pub struct HostSecret {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub protocol: String,
    pub auth_method: String,
    pub password: Option<String>,
    pub key_path: Option<String>,
    pub passphrase: Option<String>,
    pub jump_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyInfo {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub old_fingerprint: Option<String>,
    pub new_fingerprint: Option<String>,
}

pub fn db_path() -> Result<PathBuf, String> {
    Ok(crate::paths::app_data_dir()?.join("ferry.db"))
}

pub fn open_db() -> Result<Connection, String> {
    let path = db_path()?;
    let conn = Connection::open(path).map_err(|e| format!("open database: {e}"))?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=3000;")
        .map_err(|e| format!("configure database: {e}"))?;
    conn.execute_batch(SCHEMA).map_err(|e| format!("migrate database: {e}"))?;
    // Older databases lack hosts.jump_ids_json.
    let has_jump_col = conn
        .prepare("PRAGMA table_info(hosts)")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in rows.flatten() {
                if name == "jump_ids_json" {
                    found = true;
                }
            }
            Ok(found)
        })
        .unwrap_or(false);
    if !has_jump_col {
        let _ = conn.execute("ALTER TABLE hosts ADD COLUMN jump_ids_json TEXT", []);
    }
    let has_protocol_col = conn
        .prepare("PRAGMA table_info(hosts)")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in rows.flatten() {
                if name == "protocol" {
                    found = true;
                }
            }
            Ok(found)
        })
        .unwrap_or(false);
    if !has_protocol_col {
        let _ = conn.execute("ALTER TABLE hosts ADD COLUMN protocol TEXT NOT NULL DEFAULT 'ssh'", []);
    }
    ensure_column(&conn, "hosts", "hlc", "TEXT");
    ensure_column(&conn, "hosts", "deleted_at", "INTEGER");
    ensure_column(&conn, "hosts", "group_name", "TEXT NOT NULL DEFAULT ''");
    ensure_column(&conn, "hosts", "tags_json", "TEXT NOT NULL DEFAULT '[]'");
    ensure_column(&conn, "hosts", "favorite", "INTEGER NOT NULL DEFAULT 0");
    ensure_column(&conn, "hosts", "last_used_at", "INTEGER");
    ensure_column(&conn, "port_forwards", "hlc", "TEXT");
    ensure_column(&conn, "port_forwards", "deleted_at", "INTEGER");
    ensure_column(&conn, "known_hosts", "hlc", "TEXT");
    Ok(conn)
}

fn ensure_column(conn: &Connection, table: &str, column: &str, decl: &str) {
    let sql = format!("PRAGMA table_info({table})");
    let exists = conn
        .prepare(&sql)
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in rows.flatten() {
                if name == column {
                    found = true;
                }
            }
            Ok(found)
        })
        .unwrap_or(false);
    if !exists {
        let _ = conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"), []);
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_jump_ids(raw: Option<String>) -> Vec<String> {
    raw.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

fn row_to_view(row: &rusqlite::Row<'_>) -> rusqlite::Result<HostView> {
    let password_enc: Option<Vec<u8>> = row.get(5)?;
    let jump_raw: Option<String> = row.get(10)?;
    let protocol: Option<String> = row.get(11)?;
    let group: Option<String> = row.get(12)?;
    let tags_raw: Option<String> = row.get(13)?;
    let favorite: Option<i64> = row.get(14)?;
    let last_used_at: Option<i64> = row.get(15)?;
    Ok(HostView {
        id: row.get(0)?,
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        username: row.get(4)?,
        protocol: protocol.unwrap_or_else(|| "ssh".to_owned()),
        auth_method: row.get(6)?,
        has_password: password_enc.is_some(),
        key_path: row.get(7)?,
        jump_ids: parse_jump_ids(jump_raw),
        group: group.unwrap_or_default(),
        tags: tags_raw
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default(),
        favorite: favorite.unwrap_or(0) != 0,
        last_used_at,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub fn list_hosts(conn: &Connection) -> Result<Vec<HostView>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, host, port, username, password_enc, auth_method, key_path, created_at, updated_at, jump_ids_json, protocol,
                    group_name, tags_json, favorite, last_used_at
             FROM hosts WHERE deleted_at IS NULL
             ORDER BY favorite DESC, last_used_at DESC, lower(name) ASC, updated_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row_to_view(row))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn save_host(conn: &Connection, input: HostInput) -> Result<HostView, String> {
    let host = input.host.trim().to_owned();
    let username = input.username.trim().to_owned();
    if host.is_empty() {
        return Err("主机地址不能为空".to_owned());
    }
    if username.is_empty() {
        return Err("用户名不能为空".to_owned());
    }
    let port = input.port.unwrap_or(22);
    if port == 0 {
        return Err("端口必须在 1–65535 之间".to_owned());
    }
    let protocol = match input.protocol.as_deref().unwrap_or("ssh") {
        "ftp" => "ftp",
        "ftps" => "ftps",
        "ftpsi" => "ftpsi",
        _ => "ssh",
    };
    let auth_method = if protocol != "ssh" {
        "password"
    } else if input.auth_method == "key" {
        "key"
    } else if input.auth_method == "agent" {
        "agent"
    } else {
        "password"
    }
    .to_owned();
    let name = if input.name.trim().is_empty() {
        host.clone()
    } else {
        input.name.trim().to_owned()
    };

    let existing: Option<(
        String,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    )> = if let Some(id) = &input.id {
        conn.query_row(
            "SELECT id, password_enc, passphrase_enc, created_at, jump_ids_json, group_name, tags_json, favorite FROM hosts WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?
    } else {
        None
    };

    let id = input
        .id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let created_at = existing.as_ref().map(|e| e.3).unwrap_or_else(now);
    let ts = now();

    let password_enc = match input.password.as_deref() {
        Some(p) if !p.is_empty() => Some(crypto::seal(p)?),
        _ => existing.as_ref().and_then(|e| e.1.clone()),
    };
    let passphrase_enc = match input.passphrase.as_deref() {
        Some(p) if !p.is_empty() => Some(crypto::seal(p)?),
        _ => existing.as_ref().and_then(|e| e.2.clone()),
    };
    let key_path = input
        .key_path
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let jump_ids: Vec<String> = match input.jump_ids {
        Some(ids) => ids.into_iter().filter(|jump| !jump.trim().is_empty() && jump != &id).collect(),
        None => existing
            .as_ref()
            .map(|e| parse_jump_ids(e.4.clone()))
            .unwrap_or_default(),
    };
    let jump_json = serde_json::to_string(&jump_ids).unwrap_or_else(|_| "[]".to_owned());
    let group_name = match input.group {
        Some(g) => g.trim().to_owned(),
        None => existing
            .as_ref()
            .and_then(|e| e.5.clone())
            .unwrap_or_default(),
    };
    let tags = match input.tags {
        Some(tags) => {
            let mut clean = Vec::new();
            for tag in tags {
                let tag = tag.trim().to_owned();
                if !tag.is_empty() && !clean.contains(&tag) {
                    clean.push(tag);
                }
            }
            clean
        }
        None => existing
            .as_ref()
            .and_then(|e| e.6.as_deref())
            .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
            .unwrap_or_default(),
    };
    let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".to_owned());
    let favorite = input.favorite.map(|f| f as i64).unwrap_or_else(|| {
        existing.as_ref().map(|e| e.7).unwrap_or(0)
    });

    conn.execute(
        "INSERT INTO hosts (id, name, host, port, username, protocol, auth_method, password_enc, key_path, passphrase_enc, created_at, updated_at, jump_ids_json, group_name, tags_json, favorite, hlc, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, NULL)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name, host = excluded.host, port = excluded.port,
           username = excluded.username, protocol = excluded.protocol,
           auth_method = excluded.auth_method,
           password_enc = excluded.password_enc, key_path = excluded.key_path,
           passphrase_enc = excluded.passphrase_enc, updated_at = excluded.updated_at,
           jump_ids_json = excluded.jump_ids_json, group_name = excluded.group_name,
           tags_json = excluded.tags_json, favorite = excluded.favorite,
           hlc = excluded.hlc, deleted_at = NULL",
        params![id, name, host, port as i64, username, protocol, auth_method, password_enc, key_path, passphrase_enc, created_at, ts, jump_json, group_name, tags_json, favorite, crate::sync::next_hlc()],
    )
    .map_err(|e| format!("保存主机失败: {e}"))?;

    let view: HostView = conn
        .query_row(
            "SELECT id, name, host, port, username, password_enc, auth_method, key_path, created_at, updated_at, jump_ids_json, protocol,
                    group_name, tags_json, favorite, last_used_at
             FROM hosts WHERE id = ?1",
            params![id],
            |row| row_to_view(row),
        )
        .map_err(|e| e.to_string())?;
    Ok(view)
}

/// Marks a host as just used (local only; not synced).
pub fn touch_host(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE hosts SET last_used_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, now()],
    )
    .map(|_| ())
    .map_err(|e| format!("更新最近使用失败: {e}"))
}

/// Sets a host's favorite flag (synced via HLC).
pub fn set_host_favorite(conn: &Connection, id: &str, favorite: bool) -> Result<(), String> {
    conn.execute(
        "UPDATE hosts SET favorite = ?2, updated_at = ?3, hlc = ?4 WHERE id = ?1 AND deleted_at IS NULL",
        params![id, favorite as i64, now(), crate::sync::next_hlc()],
    )
    .map(|_| ())
    .map_err(|e| format!("更新收藏失败: {e}"))
}

pub fn delete_host(conn: &Connection, id: &str) -> Result<(), String> {
    let ts = now();
    let hlc = crate::sync::next_hlc();
    conn.execute(
        "UPDATE hosts SET deleted_at = ?2, hlc = ?3, updated_at = ?2 WHERE id = ?1",
        params![id, ts, hlc],
    )
    .map_err(|e| format!("删除主机失败: {e}"))?;
    let pf_hlc = crate::sync::next_hlc();
    let _ = conn.execute(
        "UPDATE port_forwards SET deleted_at = ?2, hlc = ?3, updated_at = ?2 WHERE host_id = ?1 AND deleted_at IS NULL",
        params![id, ts, pf_hlc],
    );
    Ok(())
}

pub fn get_host_secret(conn: &Connection, id: &str) -> Result<HostSecret, String> {
    type Row = (
        String,
        u16,
        String,
        Option<String>,
        String,
        Option<Vec<u8>>,
        Option<String>,
        Option<Vec<u8>>,
        Option<String>,
    );
    let row: Option<Row> = conn
        .query_row(
            "SELECT host, port, username, protocol, auth_method, password_enc, key_path, passphrase_enc, jump_ids_json FROM hosts WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let (host, port, username, protocol, auth_method, password_enc, key_path, passphrase_enc, jump_raw) =
        row.ok_or_else(|| "主机不存在".to_owned())?;
    let password = match password_enc {
        Some(blob) => Some(crypto::open(&blob)?),
        None => None,
    };
    let passphrase = match passphrase_enc {
        Some(blob) => Some(crypto::open(&blob)?),
        None => None,
    };
    Ok(HostSecret {
        host,
        port,
        username,
        protocol: protocol.unwrap_or_else(|| "ssh".to_owned()),
        auth_method,
        password,
        key_path,
        passphrase,
        jump_ids: parse_jump_ids(jump_raw),
    })
}

pub fn host_key_check(
    conn: &Connection,
    host: &str,
    port: u16,
    key_type: &str,
    public_key: &str,
    fingerprint: &str,
    trust: &str,
) -> Result<(), String> {
    let mut existing: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM known_hosts WHERE host = ?1 AND port = ?2",
            params![host, port as i64],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("读取 known_hosts 失败: {e}"))?;

    if existing.is_none() {
        // Two channels may race on first contact: the first key wins.
        conn.execute(
            "INSERT OR IGNORE INTO known_hosts (host, port, key_type, public_key, fingerprint, updated_at, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![host, port as i64, key_type, public_key, fingerprint, now(), crate::sync::next_hlc()],
        )
        .map_err(|e| format!("写入 known_hosts 失败: {e}"))?;
        existing = conn
            .query_row(
                "SELECT fingerprint FROM known_hosts WHERE host = ?1 AND port = ?2",
                params![host, port as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("读取 known_hosts 失败: {e}"))?;
    }

    match existing {
        Some(old_fp) if old_fp == fingerprint => Ok(()),
        Some(old_fp) => match trust {
            "once" => Ok(()),
            "update" => {
                conn.execute(
                    "UPDATE known_hosts SET key_type = ?3, public_key = ?4, fingerprint = ?5, updated_at = ?6, hlc = ?7 WHERE host = ?1 AND port = ?2",
                    params![host, port as i64, key_type, public_key, fingerprint, now(), crate::sync::next_hlc()],
                )
                .map_err(|e| format!("更新 known_hosts 失败: {e}"))?;
                Ok(())
            }
            _ => {
                let info = HostKeyInfo {
                    host: host.to_owned(),
                    port,
                    key_type: key_type.to_owned(),
                    fingerprint: fingerprint.to_owned(),
                    old_fingerprint: Some(old_fp),
                    new_fingerprint: Some(fingerprint.to_owned()),
                };
                Err(format!(
                    "HOST_KEY_CHANGED:{}",
                    serde_json::to_string(&info).unwrap_or_default()
                ))
            }
        },
        None => Err("写入 known_hosts 后未能读回".to_owned()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForward {
    pub id: String,
    pub host_id: String,
    pub kind: String,
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub auto_start: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForwardInput {
    #[serde(default)]
    pub id: Option<String>,
    pub host_id: String,
    pub kind: String,
    #[serde(default)]
    pub bind_host: Option<String>,
    pub bind_port: u16,
    #[serde(default)]
    pub target_host: Option<String>,
    #[serde(default)]
    pub target_port: Option<u16>,
    #[serde(default)]
    pub auto_start: Option<bool>,
}

fn row_to_forward(row: &rusqlite::Row<'_>) -> rusqlite::Result<PortForward> {
    let auto: i64 = row.get(7)?;
    Ok(PortForward {
        id: row.get(0)?,
        host_id: row.get(1)?,
        kind: row.get(2)?,
        bind_host: row.get(3)?,
        bind_port: row.get(4)?,
        target_host: row.get(5)?,
        target_port: row.get(6)?,
        auto_start: auto != 0,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub fn list_port_forwards(conn: &Connection, host_id: &str) -> Result<Vec<PortForward>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at
             FROM port_forwards WHERE host_id = ?1 AND deleted_at IS NULL ORDER BY created_at ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![host_id], |row| row_to_forward(row))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn save_port_forward(conn: &Connection, input: PortForwardInput) -> Result<PortForward, String> {
    let kind = match input.kind.as_str() {
        "local" => "local",
        "remote" => "remote",
        "dynamic" => "dynamic",
        _ => return Err("转发类型无效".to_owned()),
    };
    if input.bind_port == 0 {
        return Err("监听端口必须在 1–65535 之间".to_owned());
    }
    let bind_host = input
        .bind_host
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    let target_host = input
        .target_host
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let target_port = input.target_port;
    if kind != "dynamic" {
        if target_host.is_none() {
            return Err("目标主机不能为空".to_owned());
        }
        if target_port.unwrap_or(0) == 0 {
            return Err("目标端口必须在 1–65535 之间".to_owned());
        }
    }
    let id = input
        .id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let ts = now();
    let existing_created: Option<i64> = conn
        .query_row(
            "SELECT created_at FROM port_forwards WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let created_at = existing_created.unwrap_or(ts);
    let auto = if input.auto_start.unwrap_or(false) { 1i64 } else { 0i64 };
    conn.execute(
        "INSERT INTO port_forwards (id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at, hlc, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL)
         ON CONFLICT(id) DO UPDATE SET
           host_id = excluded.host_id, kind = excluded.kind, bind_host = excluded.bind_host,
           bind_port = excluded.bind_port, target_host = excluded.target_host,
           target_port = excluded.target_port, auto_start = excluded.auto_start,
           updated_at = excluded.updated_at, hlc = excluded.hlc, deleted_at = NULL",
        params![
            id,
            input.host_id,
            kind,
            bind_host,
            input.bind_port as i64,
            target_host,
            target_port.map(|p| p as i64),
            auto,
            created_at,
            ts,
            crate::sync::next_hlc()
        ],
    )
    .map_err(|e| format!("保存端口转发失败: {e}"))?;
    let pf = conn
        .query_row(
            "SELECT id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at FROM port_forwards WHERE id = ?1",
            params![id],
            |row| row_to_forward(row),
        )
        .map_err(|e| e.to_string())?;
    Ok(pf)
}

pub fn delete_port_forward(conn: &Connection, id: &str) -> Result<(), String> {
    let ts = now();
    conn.execute(
        "UPDATE port_forwards SET deleted_at = ?2, hlc = ?3, updated_at = ?2 WHERE id = ?1",
        params![id, ts, crate::sync::next_hlc()],
    )
    .map_err(|e| format!("删除端口转发失败: {e}"))?;
    Ok(())
}

pub fn get_port_forward(conn: &Connection, id: &str) -> Result<PortForward, String> {
    conn.query_row(
        "SELECT id, host_id, kind, bind_host, bind_port, target_host, target_port, auto_start, created_at, updated_at FROM port_forwards WHERE id = ?1",
        params![id],
        |row| row_to_forward(row),
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "端口转发配置不存在".to_owned())
}

/// One row of the persistent transfer queue.
#[derive(Debug, Clone, Default)]
pub struct TransferRecord {
    pub id: String,
    pub backend: String,
    pub host_id: String,
    pub direction: String,
    pub name: String,
    pub local_path: String,
    pub remote_path: String,
    pub conflict: String,
    pub status: String,
    pub transferred: u64,
    pub total: u64,
    pub error: String,
    pub started_at: u64,
    pub finished_at: u64,
    pub data_path: String,
    pub created_at: u64,
}

pub fn save_transfer(conn: &Connection, r: &TransferRecord) -> Result<(), String> {
    conn.execute(
        "INSERT INTO transfers (id, backend, host_id, direction, name, local_path, remote_path, conflict, status, transferred, total, error, started_at, finished_at, data_path, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT(id) DO UPDATE SET backend=excluded.backend, host_id=excluded.host_id, direction=excluded.direction,
           name=excluded.name, local_path=excluded.local_path, remote_path=excluded.remote_path, conflict=excluded.conflict,
           status=excluded.status, transferred=excluded.transferred, total=excluded.total, error=excluded.error,
           started_at=excluded.started_at, finished_at=excluded.finished_at, data_path=excluded.data_path",
        params![
            r.id,
            r.backend,
            r.host_id,
            r.direction,
            r.name,
            r.local_path,
            r.remote_path,
            r.conflict,
            r.status,
            r.transferred as i64,
            r.total as i64,
            r.error,
            r.started_at as i64,
            r.finished_at as i64,
            r.data_path,
            r.created_at as i64,
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("save transfer: {e}"))
}

pub fn list_transfers(conn: &Connection) -> Result<Vec<TransferRecord>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, backend, host_id, direction, name, local_path, remote_path, conflict, status,
                    transferred, total, error, started_at, finished_at, data_path, created_at
             FROM transfers ORDER BY created_at ASC",
        )
        .map_err(|e| format!("list transfers: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(TransferRecord {
                id: row.get(0)?,
                backend: row.get(1)?,
                host_id: row.get(2)?,
                direction: row.get(3)?,
                name: row.get(4)?,
                local_path: row.get(5)?,
                remote_path: row.get(6)?,
                conflict: row.get(7)?,
                status: row.get(8)?,
                transferred: row.get::<_, i64>(9)?.max(0) as u64,
                total: row.get::<_, i64>(10)?.max(0) as u64,
                error: row.get(11)?,
                started_at: row.get::<_, i64>(12)?.max(0) as u64,
                finished_at: row.get::<_, i64>(13)?.max(0) as u64,
                data_path: row.get(14)?,
                created_at: row.get::<_, i64>(15)?.max(0) as u64,
            })
        })
        .map_err(|e| format!("list transfers: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read transfers: {e}"))
}

pub fn delete_transfer(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM transfers WHERE id = ?1", params![id])
        .map(|_| ())
        .map_err(|e| format!("delete transfer: {e}"))
}

pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| format!("read setting: {e}"))
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(|e| format!("save setting: {e}"))
}

/// Restores a known_hosts entry, replacing an existing fingerprint.
pub fn restore_known_host(
    conn: &Connection,
    host: &str,
    port: u16,
    key_type: &str,
    public_key: &str,
    fingerprint: &str,
) -> Result<bool, String> {
    conn.execute(
        "INSERT INTO known_hosts (host, port, key_type, public_key, fingerprint, updated_at, hlc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(host, port) DO UPDATE SET
           key_type = excluded.key_type, public_key = excluded.public_key,
           fingerprint = excluded.fingerprint, updated_at = excluded.updated_at, hlc = excluded.hlc",
        params![host, port as i64, key_type, public_key, fingerprint, now(), crate::sync::next_hlc()],
    )
    .map_err(|e| format!("恢复 known_hosts 失败: {e}"))?;
    Ok(true)
}

/// A trusted host key as shown in the host-key manager.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostView {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
    pub updated_at: i64,
}

pub fn list_known_hosts(conn: &Connection) -> Result<Vec<KnownHostView>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT host, port, key_type, public_key, fingerprint, updated_at
             FROM known_hosts ORDER BY lower(host) ASC, port ASC",
        )
        .map_err(|e| format!("读取 known_hosts 失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(KnownHostView {
                host: row.get(0)?,
                port: row.get(1)?,
                key_type: row.get(2)?,
                public_key: row.get(3)?,
                fingerprint: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })
        .map_err(|e| format!("读取 known_hosts 失败: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("读取 known_hosts 失败: {e}"))?);
    }
    Ok(out)
}

pub fn delete_known_host(conn: &Connection, host: &str, port: u16) -> Result<(), String> {
    conn.execute(
        "DELETE FROM known_hosts WHERE host = ?1 AND port = ?2",
        params![host, port as i64],
    )
    .map_err(|e| format!("删除 known_hosts 失败: {e}"))?;
    Ok(())
}

/// Imports a known_hosts entry; keeps an existing entry for the same host/port.
pub fn import_known_host(
    conn: &Connection,
    host: &str,
    port: u16,
    key_type: &str,
    public_key: &str,
    fingerprint: &str,
) -> Result<bool, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM known_hosts WHERE host = ?1 AND port = ?2",
            params![host, port as i64],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("读取 known_hosts 失败: {e}"))?;
    if existing.is_some() {
        return Ok(false);
    }
    conn.execute(
        "INSERT OR IGNORE INTO known_hosts (host, port, key_type, public_key, fingerprint, updated_at, hlc) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![host, port as i64, key_type, public_key, fingerprint, now(), crate::sync::next_hlc()],
    )
    .map_err(|e| format!("导入 known_hosts 失败: {e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(SCHEMA).expect("schema");
        conn
    }

    #[test]
    fn host_key_tofu_change_and_manager() {
        let conn = memory_db();
        db_host_key(&conn, "example.test", 22, "ssh-ed25519", "AAAA", "SHA256:one", "strict")
            .expect("first contact records the key");
        // Same key is accepted again.
        db_host_key(&conn, "example.test", 22, "ssh-ed25519", "AAAA", "SHA256:one", "strict")
            .expect("same key accepted");

        let listed = list_known_hosts(&conn).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].fingerprint, "SHA256:one");

        // A changed key is refused unless the caller opts in.
        let err = db_host_key(&conn, "example.test", 22, "ssh-ed25519", "BBBB", "SHA256:two", "strict")
            .expect_err("mismatch must block");
        assert!(err.starts_with("HOST_KEY_CHANGED:"));
        assert!(err.contains("SHA256:one"));
        assert!(err.contains("SHA256:two"));

        db_host_key(&conn, "example.test", 22, "ssh-ed25519", "BBBB", "SHA256:two", "update")
            .expect("explicit update");
        assert_eq!(list_known_hosts(&conn).unwrap()[0].fingerprint, "SHA256:two");

        delete_known_host(&conn, "example.test", 22).expect("delete");
        assert!(list_known_hosts(&conn).unwrap().is_empty());
        // After deletion the next connection trusts the presented key again.
        db_host_key(&conn, "example.test", 22, "ssh-ed25519", "CCCC", "SHA256:three", "strict")
            .expect("fresh TOFU after delete");
        assert_eq!(list_known_hosts(&conn).unwrap()[0].fingerprint, "SHA256:three");
    }

    fn db_host_key(
        conn: &Connection,
        host: &str,
        port: u16,
        key_type: &str,
        public_key: &str,
        fingerprint: &str,
        trust: &str,
    ) -> Result<(), String> {
        host_key_check(conn, host, port, key_type, public_key, fingerprint, trust)
    }

    #[test]
    fn host_crud_filters_and_settings() {
        let conn = memory_db();
        let input = HostInput {
            id: None,
            name: "Box".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: Some(2222),
            username: "tester".to_owned(),
            protocol: Some("ssh".to_owned()),
            auth_method: "password".to_owned(),
            password: None,
            key_path: None,
            passphrase: None,
            jump_ids: None,
            group: Some("Prod".to_owned()),
            tags: Some(vec!["web".to_owned(), "web".to_owned(), " db ".to_owned()]),
            favorite: Some(true),
        };
        let saved = save_host(&conn, input).expect("save");
        assert_eq!(saved.name, "Box");
        assert_eq!(saved.group, "Prod");
        assert_eq!(saved.tags, vec!["web".to_owned(), "db".to_owned()]);
        assert!(saved.favorite);
        assert!(!saved.has_password);

        let listed = list_hosts(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);

        set_host_favorite(&conn, &saved.id, false).unwrap();
        assert!(!list_hosts(&conn).unwrap()[0].favorite);

        touch_host(&conn, &saved.id).unwrap();
        assert!(list_hosts(&conn).unwrap()[0].last_used_at.is_some());

        delete_host(&conn, &saved.id).unwrap();
        assert!(list_hosts(&conn).unwrap().is_empty());
        assert!(get_host_secret(&conn, &saved.id).is_ok(), "tombstone keeps credentials for sync");

        set_setting(&conn, "ftps_ca_file", "/tmp/ca.pem").unwrap();
        assert_eq!(
            get_setting(&conn, "ftps_ca_file").unwrap().as_deref(),
            Some("/tmp/ca.pem")
        );
        set_setting(&conn, "ftps_ca_file", "/tmp/other.pem").unwrap();
        assert_eq!(
            get_setting(&conn, "ftps_ca_file").unwrap().as_deref(),
            Some("/tmp/other.pem")
        );
    }

    #[test]
    fn port_forward_validation() {
        let conn = memory_db();
        let base = PortForwardInput {
            id: None,
            host_id: "h1".to_owned(),
            kind: "local".to_owned(),
            bind_host: None,
            bind_port: 8080,
            target_host: Some("localhost".to_owned()),
            target_port: Some(80),
            auto_start: Some(true),
        };
        let saved = save_port_forward(&conn, base).expect("save forward");
        assert_eq!(saved.bind_host, "127.0.0.1");
        assert!(saved.auto_start);
        assert_eq!(list_port_forwards(&conn, "h1").unwrap().len(), 1);

        let bad_kind = PortForwardInput {
            id: None,
            host_id: "h1".to_owned(),
            kind: "bogus".to_owned(),
            bind_host: None,
            bind_port: 8080,
            target_host: None,
            target_port: None,
            auto_start: None,
        };
        assert!(save_port_forward(&conn, bad_kind).is_err());

        let missing_target = PortForwardInput {
            id: None,
            host_id: "h1".to_owned(),
            kind: "remote".to_owned(),
            bind_host: None,
            bind_port: 8080,
            target_host: Some(" ".to_owned()),
            target_port: Some(80),
            auto_start: None,
        };
        assert!(save_port_forward(&conn, missing_target).is_err());

        delete_port_forward(&conn, &saved.id).unwrap();
        assert!(list_port_forwards(&conn, "h1").unwrap().is_empty());
    }
}
