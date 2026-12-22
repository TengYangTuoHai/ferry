//! SFTP file transfers used by the transfer queue.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::db::{self, HostSecret};
use crate::ssh::connect_authenticated;
use crate::transfers::{Control, ExpandedFile, Outcome};

const CHUNK: usize = 256 * 1024;

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("无法启动传输运行时: {e}"))
}

fn secret(host_id: &str) -> Result<HostSecret, String> {
    let conn = db::open_db()?;
    db::get_host_secret(&conn, host_id)
}

async fn open(secret: &HostSecret) -> Result<SftpSession, String> {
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
    SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| format!("SFTP 初始化失败: {e}"))
}

pub fn file_size(host_id: &str, path: &str) -> Result<u64, String> {
    let secret = secret(host_id)?;
    let rt = runtime()?;
    rt.block_on(async move {
        let sftp = open(&secret).await?;
        let meta = sftp
            .metadata(path)
            .await
            .map_err(|e| format!("读取文件信息失败: {e}"))?;
        Ok(meta.len())
    })
}

pub fn is_dir(host_id: &str, path: &str) -> Result<bool, String> {
    let secret = secret(host_id)?;
    let rt = runtime()?;
    rt.block_on(async move {
        let sftp = open(&secret).await?;
        let meta = sftp
            .metadata(path)
            .await
            .map_err(|e| format!("读取文件信息失败: {e}"))?;
        Ok(meta.is_dir())
    })
}

pub fn expand_download(host_id: &str, remote: &str) -> Result<Vec<ExpandedFile>, String> {
    let secret = secret(host_id)?;
    let rt = runtime()?;
    let remote = remote.to_owned();
    rt.block_on(async move {
        let sftp = open(&secret).await?;
        let mut out = Vec::new();
        walk_download(&sftp, &remote, "", &mut out).await?;
        Ok(out)
    })
}

async fn walk_download(
    sftp: &SftpSession,
    remote: &str,
    rel: &str,
    out: &mut Vec<ExpandedFile>,
) -> Result<(), String> {
    let dir = sftp
        .read_dir(remote)
        .await
        .map_err(|e| format!("读取目录失败: {e}"))?;
    for entry in dir {
        let name = entry.file_name().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let child_remote = format!("{}/{}", remote.trim_end_matches('/'), name);
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let meta = entry.metadata();
        if meta.is_dir() && !meta.is_symlink() {
            Box::pin(walk_download(sftp, &child_remote, &child_rel, out)).await?;
        } else if !meta.is_dir() {
            out.push(ExpandedFile {
                rel: child_rel,
                size: meta.len(),
            });
        }
    }
    Ok(())
}

pub fn upload(
    job_id: &str,
    host_id: &str,
    local: Option<&Path>,
    data: Option<&[u8]>,
    target: &str,
    conflict: &str,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Outcome, String> {
    let secret = secret(host_id)?;
    let rt = runtime()?;
    let target = target.to_owned();
    let conflict = conflict.to_owned();
    let temp_suffix = job_id.chars().take(8).collect::<String>();
    rt.block_on(async move {
        let sftp = open(&secret).await?;
        let Some(target) = resolve_remote(&sftp, &target, &conflict).await? else {
            return Ok(Outcome::Skipped);
        };
        ensure_remote_parent(&sftp, &target).await;

        let total = if let Some(bytes) = data {
            bytes.len() as u64
        } else if let Some(path) = local {
            std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };

        let temp = format!("{target}.ferry-part-{temp_suffix}");
        let mut offset = sftp
            .metadata(&temp)
            .await
            .map(|m| m.len())
            .unwrap_or(0)
            .min(total);
        if total > 0 && offset >= total {
            replace_remote(&sftp, &temp, &target).await?;
            progress(total, total);
            return Ok(Outcome::Done(total));
        }

        let flags = if offset > 0 {
            OpenFlags::CREATE | OpenFlags::WRITE
        } else {
            OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE
        };
        let mut remote_file = sftp
            .open_with_flags(temp.as_str(), flags)
            .await
            .map_err(|e| format!("创建远端临时文件失败: {e}"))?;
        if offset > 0 {
            remote_file
                .seek(SeekFrom::Start(offset))
                .await
                .map_err(|e| format!("定位远端临时文件失败: {e}"))?;
        }

        if let Some(bytes) = data {
            if offset < bytes.len() as u64 {
                remote_file
                    .write_all(&bytes[offset as usize..])
                    .await
                    .map_err(|e| format!("写入远端文件失败: {e}"))?;
                crate::transfers::throttle((bytes.len() as u64).saturating_sub(offset));
            }
            offset = total;
            progress(offset, total);
        } else {
            let path = local.ok_or_else(|| "缺少源文件".to_owned())?;
            let mut input = std::fs::File::open(path).map_err(|e| format!("打开本地文件失败: {e}"))?;
            if offset > 0 {
                input
                    .seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("定位本地文件失败: {e}"))?;
            }
            let mut buffer = vec![0u8; CHUNK];
            loop {
                if let Some(reason) = control.stop_reason() {
                    let _ = remote_file.shutdown().await;
                    return Err(reason.to_owned());
                }
                let read = input.read(&mut buffer).map_err(|e| format!("读取本地文件失败: {e}"))?;
                if read == 0 {
                    break;
                }
                remote_file
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|e| format!("写入远端文件失败: {e}"))?;
                offset += read as u64;
                progress(offset, total.max(offset));
                crate::transfers::throttle(read as u64);
            }
        }
        let _ = remote_file.flush().await;
        let _ = remote_file.shutdown().await;
        drop(remote_file);
        replace_remote(&sftp, &temp, &target).await?;
        progress(offset, total.max(offset));
        Ok(Outcome::Done(offset))
    })
}

pub fn download(
    job_id: &str,
    host_id: &str,
    remote: &str,
    local: &str,
    conflict: &str,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Outcome, String> {
    let secret = secret(host_id)?;
    let rt = runtime()?;
    let remote = remote.to_owned();
    let local = local.to_owned();
    let conflict = conflict.to_owned();
    let temp_suffix = job_id.chars().take(8).collect::<String>();
    rt.block_on(async move {
        let sftp = open(&secret).await?;
        let meta = sftp
            .metadata(&remote)
            .await
            .map_err(|e| format!("读取远端文件信息失败: {e}"))?;
        if meta.is_dir() {
            return Err("目标是目录".to_owned());
        }
        let total = meta.len();
        let target = resolve_local(Path::new(&local), &conflict)?;
        let Some(target) = target else {
            return Ok(Outcome::Skipped);
        };
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| format!("创建本地目录失败: {e}"))?;
            }
        }
        let temp = local_temp_path(&target, &temp_suffix);
        let mut offset = std::fs::metadata(&temp).map(|m| m.len()).unwrap_or(0).min(total);
        if total > 0 && offset >= total {
            replace_local(&temp, &target)?;
            progress(total, total);
            return Ok(Outcome::Done(total));
        }

        let mut remote_file = sftp
            .open(remote.as_str())
            .await
            .map_err(|e| format!("打开远端文件失败: {e}"))?;
        if offset > 0 {
            remote_file
                .seek(SeekFrom::Start(offset))
                .await
                .map_err(|e| format!("定位远端文件失败: {e}"))?;
        }
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(&temp)
            .map_err(|e| format!("创建本地临时文件失败: {e}"))?;
        let mut buffer = vec![0u8; CHUNK];
        loop {
            if let Some(reason) = control.stop_reason() {
                let _ = std::fs::remove_file(&temp);
                return Err(reason.to_owned());
            }
            let read = remote_file
                .read(&mut buffer)
                .await
                .map_err(|e| format!("读取远端文件失败: {e}"))?;
            if read == 0 {
                break;
            }
            std::io::Write::write_all(&mut out, &buffer[..read])
                .map_err(|e| format!("写入本地文件失败: {e}"))?;
            offset += read as u64;
            progress(offset, total.max(offset));
            crate::transfers::throttle(read as u64);
        }
        std::io::Write::flush(&mut out).map_err(|e| format!("刷新本地文件失败: {e}"))?;
        drop(out);
        drop(remote_file);
        replace_local(&temp, &target)?;
        progress(offset, total.max(offset));
        Ok(Outcome::Done(offset))
    })
}

async fn resolve_remote(
    sftp: &SftpSession,
    target: &str,
    conflict: &str,
) -> Result<Option<String>, String> {
    if !remote_exists(sftp, target).await {
        return Ok(Some(target.to_owned()));
    }
    match conflict {
        "skip" => Ok(None),
        "rename" => Ok(Some(unique_remote(sftp, target).await)),
        _ => Ok(Some(target.to_owned())),
    }
}

async fn remote_exists(sftp: &SftpSession, path: &str) -> bool {
    sftp.metadata(path).await.is_ok()
}

async fn unique_remote(sftp: &SftpSession, target: &str) -> String {
    let (parent, name) = match target.rsplit_once('/') {
        Some((parent, name)) => (parent.to_owned(), name.to_owned()),
        None => (String::new(), target.to_owned()),
    };
    let (stem, ext) = split_extension(&name);
    for index in 1..10_000 {
        let candidate = if ext.is_empty() {
            format!("{stem} ({index})")
        } else {
            format!("{stem} ({index}).{ext}")
        };
        let full = if parent.is_empty() {
            candidate
        } else {
            format!("{parent}/{candidate}")
        };
        if !remote_exists(sftp, &full).await {
            return full;
        }
    }
    format!("{target}-{}", uuid::Uuid::new_v4().simple())
}

fn split_extension(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), ext.to_owned()),
        _ => (name.to_owned(), String::new()),
    }
}

async fn ensure_remote_parent(sftp: &SftpSession, target: &str) {
    let parent = match target.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => return,
    };
    if parent.is_empty() || parent == "." {
        return;
    }
    let absolute = parent.starts_with('/');
    let mut current = if absolute { "/".to_owned() } else { String::new() };
    for part in parent.split('/').filter(|p| !p.is_empty()) {
        if current.is_empty() {
            current = part.to_owned();
        } else if current == "/" {
            current = format!("/{part}");
        } else {
            current = format!("{current}/{part}");
        }
        let _ = sftp.create_dir(&current).await;
    }
}

async fn replace_remote(sftp: &SftpSession, temp: &str, target: &str) -> Result<(), String> {
    if let Ok(meta) = sftp.metadata(target).await {
        if meta.is_dir() {
            return Err("目标是目录，无法覆盖".to_owned());
        }
        let _ = sftp.remove_file(target).await;
    }
    sftp.rename(temp, target)
        .await
        .map_err(|e| format!("替换远端文件失败: {e}"))
}

fn resolve_local(target: &Path, conflict: &str) -> Result<Option<std::path::PathBuf>, String> {
    if !target.exists() {
        return Ok(Some(target.to_path_buf()));
    }
    match conflict {
        "skip" => Ok(None),
        "rename" => Ok(Some(crate::transfers::unique_local_path(target))),
        _ => Ok(Some(target.to_path_buf())),
    }
}

fn local_temp_path(target: &Path, suffix: &str) -> std::path::PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    parent.join(format!(".{name}.ferry-part-{suffix}"))
}

fn replace_local(temp: &Path, target: &Path) -> Result<(), String> {
    if let Err(first) = std::fs::rename(temp, target) {
        if target.exists() {
            let _ = std::fs::remove_file(target);
        }
        if let Err(second) = std::fs::rename(temp, target) {
            let _ = std::fs::remove_file(temp);
            return Err(format!("替换本地文件失败: {first} / {second}"));
        }
    }
    Ok(())
}
