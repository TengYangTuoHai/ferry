//! SFTP operations for the file sidebar (Phase 0: one connection per call).

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, OnceLock};

use russh_sftp::client::SftpSession;
use tokio::sync::Mutex as AsyncMutex;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::db::{self, HostSecret};
use crate::ssh::{SshConnection, connect_authenticated};



#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: String,
    is_dir: bool,
    is_symlink: bool,
    size: u64,
    mtime: Option<u32>,
    permissions: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    path: String,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileText {
    path: String,
    content: String,
    size: u64,
    mtime: Option<u32>,
    encoding: String,
    bom: bool,
    line_ending: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileStat {
    path: String,
    size: u64,
    mtime: Option<u32>,
}

struct CachedSftp {
    secret: HostSecret,
    _connection: SshConnection,
    sftp: Arc<SftpSession>,
}

type PoolEntry = Arc<AsyncMutex<Option<CachedSftp>>>;

static SFTP_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static SFTP_POOL: OnceLock<std::sync::Mutex<HashMap<String, PoolEntry>>> = OnceLock::new();

fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    if let Some(rt) = SFTP_RUNTIME.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("无法启动 SFTP 运行时: {e}"))?;
    let _ = SFTP_RUNTIME.set(rt);
    Ok(SFTP_RUNTIME.get().expect("runtime was set"))
}

fn pool_entry(host_id: &str) -> PoolEntry {
    let pool = SFTP_POOL.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut map = pool.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(host_id.to_owned())
        .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
        .clone()
}

/// Drops a host's cached SFTP connection after its settings change.
pub fn invalidate(host_id: &str) {
    if let Some(pool) = SFTP_POOL.get() {
        let mut map = pool.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(host_id);
    }
}

fn same_secret(a: &HostSecret, b: &HostSecret) -> bool {
    a.host == b.host
        && a.port == b.port
        && a.username == b.username
        && a.auth_method == b.auth_method
        && a.password == b.password
        && a.key_path == b.key_path
        && a.passphrase == b.passphrase
}

async fn open_session(secret: &HostSecret) -> Result<(SshConnection, SftpSession), String> {
    let connection = connect_authenticated(secret, "strict", None).await?;
    let channel = connection
        .handle
        .channel_open_session()
        .await
        .map_err(|e| format!("打开 SSH 会话失败: {e}"))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| format!("启动 SFTP 子系统失败: {e}"))?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| format!("SFTP 初始化失败: {e}"))?;
    Ok((connection, sftp))
}

async fn run_sftp<T, F, Fut>(host_id: String, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<SftpSession>) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, String>>,
{
    let secret = {
        let conn = db::open_db()?;
        db::get_host_secret(&conn, &host_id)?
    };
    let entry = pool_entry(&host_id);
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<T, String>>();
    std::thread::Builder::new()
        .name("ferry-sftp".into())
        .spawn(move || {
            let result = match runtime() {
                Ok(rt) => rt.block_on(async move {
                    let sftp = {
                        let mut guard = entry.lock().await;
                        let reusable = guard
                            .as_ref()
                            .is_some_and(|cached| same_secret(&cached.secret, &secret));
                        if !reusable {
                            *guard = None;
                            let (connection, sftp) = open_session(&secret).await?;
                            *guard = Some(CachedSftp {
                                secret: secret.clone(),
                                _connection: connection,
                                sftp: Arc::new(sftp),
                            });
                        }
                        guard
                            .as_ref()
                            .expect("SFTP connection was initialized")
                            .sftp
                            .clone()
                    };
                    let result = f(sftp).await;
                    if result.is_err() {
                        *entry.lock().await = None;
                    }
                    result
                }),
                Err(e) => Err(e),
            };
            let _ = tx.send(result);
        })
        .map_err(|e| format!("无法启动 SFTP 线程: {e}"))?;
    rx.await.map_err(|_| "SFTP 线程意外退出".to_owned())?
}

/// Lists a remote directory. An empty `path` resolves to the login home.
pub async fn list(host_id: String, path: String) -> Result<String, String> {
    run_sftp(host_id, move |sftp| async move {
        let target = if path.trim().is_empty() {
            ".".to_owned()
        } else {
            path
        };
        let resolved = sftp
            .canonicalize(target.as_str())
            .await
            .map_err(|e| format!("打开目录失败: {e}"))?;
        let resolved = resolved.to_string();
        let mut entries = Vec::new();
        let dir = sftp
            .read_dir(resolved.as_str())
            .await
            .map_err(|e| format!("读取目录失败: {e}"))?;
        for entry in dir {
            let name = entry.file_name().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let meta = entry.metadata();
            entries.push(Entry {
                name,
                is_dir: meta.is_dir(),
                is_symlink: meta.is_symlink(),
                size: meta.len(),
                mtime: meta.mtime,
                permissions: meta.permissions,
            });
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        serde_json::to_string(&Listing {
            path: resolved,
            entries,
        })
        .map_err(|e| e.to_string())
    })
    .await
}

/// Reads a UTF-8 text/code file (up to 2 MB for the built-in editor).
pub async fn read(host_id: String, path: String) -> Result<String, String> {
    run_sftp(host_id, move |sftp| async move {
        if path.trim().is_empty() {
            return Err("文件路径为空".to_owned());
        }
        let meta = sftp
            .metadata(path.as_str())
            .await
            .map_err(|e| format!("读取文件信息失败: {e}"))?;
        if meta.len() > crate::text_file::MAX_EDITOR_BYTES {
            return Err(format!(
                "FILE_TOO_LARGE:文件大小 {} 字节，超过编辑器 2 MB 上限",
                meta.len()
            ));
        }
        let mut file = sftp
            .open(path.as_str())
            .await
            .map_err(|e| format!("打开文件失败: {e}"))?;
        let mut buf = Vec::with_capacity(meta.len() as usize);
        file.read_to_end(&mut buf)
            .await
            .map_err(|e| format!("读取文件失败: {e}"))?;
        let decoded = crate::text_file::decode(&buf)?;
        let size = meta.len();
        let mtime = meta.mtime;
        serde_json::to_string(&FileText {
            path,
            content: decoded.content,
            size,
            mtime,
            encoding: decoded.encoding,
            bom: decoded.bom,
            line_ending: decoded.line_ending,
        })
        .map_err(|e| e.to_string())
    })
    .await
}

/// Saves UTF-8 text atomically through a temp file and rename.
/// `expected_mtime` / `expected_size` guard against concurrent edits.
pub async fn write(
    host_id: String,
    path: String,
    content: String,
    expected_mtime: Option<u32>,
    expected_size: Option<u64>,
    options_json: Option<String>,
) -> Result<String, String> {
    run_sftp(host_id, move |sftp| async move {
        if path.trim().is_empty() {
            return Err("文件路径为空".to_owned());
        }
        let current = sftp.metadata(path.as_str()).await.ok();
        let conflict = match (&current, expected_mtime, expected_size) {
            (Some(meta), Some(em), _) if meta.mtime != Some(em) => true,
            (Some(meta), _, Some(es)) if meta.len() != es => true,
            _ => false,
        };
        if conflict {
            let meta = current.expect("conflict implies metadata");
            let info = serde_json::json!({
                "size": meta.len(),
                "mtime": meta.mtime,
            });
            return Err(format!("CONFLICT:{info}"));
        }

        let options = crate::text_file::parse_options(options_json.as_deref());
        let bytes = crate::text_file::encode(
            &content,
            options.encoding.as_deref().unwrap_or("utf-8"),
            options.bom.unwrap_or(false),
            options.line_ending.as_deref().unwrap_or("lf"),
        )?;
        let tmp = format!(
            "{}.ferry-part-{}",
            path.trim_end_matches('/'),
            Uuid::new_v4().simple()
        );
        let mut file = sftp
            .open_with_flags(
                tmp.as_str(),
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| format!("创建临时文件失败: {e}"))?;
        if let Err(e) = file.write_all(&bytes).await {
            let _ = sftp.remove_file(tmp.as_str()).await;
            return Err(format!("写入临时文件失败: {e}"));
        }
        if let Err(e) = file.flush().await {
            let _ = sftp.remove_file(tmp.as_str()).await;
            return Err(format!("写入临时文件失败: {e}"));
        }
        if let Err(e) = file.shutdown().await {
            let _ = sftp.remove_file(tmp.as_str()).await;
            return Err(format!("关闭临时文件失败: {e}"));
        }
        drop(file);

        if let Some(meta) = &current {
            if let Some(mode) = meta.permissions {
                let mut attrs = FileAttributes::empty();
                attrs.permissions = Some(mode);
                let _ = sftp.set_metadata(tmp.as_str(), attrs).await;
            }
        }
        if let Err(e) = replace_remote(sftp.as_ref(), &tmp, &path).await {
            let _ = sftp.remove_file(tmp.as_str()).await;
            return Err(format!("替换远端文件失败: {e}"));
        }

        let meta = sftp
            .metadata(path.as_str())
            .await
            .map_err(|e| format!("写入后读取信息失败: {e}"))?;
        serde_json::to_string(&FileStat {
            path,
            size: meta.len(),
            mtime: meta.mtime,
        })
        .map_err(|e| e.to_string())
    })
    .await
}

/// Creates a remote directory.
pub async fn mkdir(host_id: String, path: String) -> Result<(), String> {
    run_sftp(host_id, move |sftp| async move {
        sftp.create_dir(path.as_str())
            .await
            .map_err(|e| format!("新建目录失败: {e}"))
    })
    .await
}

/// Deletes a remote file or directory (non-recursive for directories).
pub async fn delete(host_id: String, path: String) -> Result<(), String> {
    run_sftp(host_id, move |sftp| async move {
        let meta = sftp
            .metadata(path.as_str())
            .await
            .map_err(|e| format!("读取文件信息失败: {e}"))?;
        if meta.is_dir() {
            sftp.remove_dir(path.as_str())
                .await
                .map_err(|e| format!("删除目录失败: {e}"))
        } else {
            sftp.remove_file(path.as_str())
                .await
                .map_err(|e| format!("删除文件失败: {e}"))
        }
    })
    .await
}

/// Renames / moves a remote entry, replacing an existing target.
pub async fn rename(host_id: String, from: String, to: String) -> Result<(), String> {
    run_sftp(host_id, move |sftp| async move {
        replace_remote(&sftp, &from, &to)
            .await
            .map_err(|e| format!("重命名失败: {e}"))
    })
    .await
}

/// Replaces `target` with `temp` without deleting the old target first. If the
/// server refuses to rename over an existing file, the old file is renamed to
/// a backup, the new file is moved in, and the backup is removed only after the
/// replacement succeeds (or restored on failure).
pub(crate) async fn replace_remote(
    sftp: &SftpSession,
    temp: &str,
    target: &str,
) -> Result<(), String> {
    match sftp.rename(temp, target).await {
        Ok(()) => return Ok(()),
        Err(first) => {
            let meta = match sftp.metadata(target).await {
                Ok(meta) => meta,
                Err(_) => return Err(first.to_string()),
            };
            if meta.is_dir() {
                return Err("目标是目录，无法覆盖".to_owned());
            }
            let backup = format!(
                "{}.ferry-bak-{}",
                target.trim_end_matches('/'),
                Uuid::new_v4().simple()
            );
            sftp.rename(target, backup.as_str())
                .await
                .map_err(|e| format!("{first} / 备份原文件失败: {e}"))?;
            match sftp.rename(temp, target).await {
                Ok(()) => {
                    let _ = sftp.remove_file(backup.as_str()).await;
                    Ok(())
                }
                Err(second) => {
                    let _ = sftp.rename(backup.as_str(), target).await;
                    Err(format!("{first} / {second}"))
                }
            }
        }
    }
}

/// Changes a remote entry's permission bits (octal mode, e.g. 0o644).
pub async fn chmod(host_id: String, path: String, mode: u32) -> Result<(), String> {
    run_sftp(host_id, move |sftp| async move {
        let mut meta = sftp
            .metadata(path.as_str())
            .await
            .map_err(|e| format!("读取文件信息失败: {e}"))?;
        let kind = meta.permissions.unwrap_or(0) & 0o170000;
        meta.permissions = Some(kind | (mode & 0o7777));
        sftp.set_metadata(path.as_str(), meta)
            .await
            .map_err(|e| format!("修改权限失败: {e}"))
    })
    .await
}
