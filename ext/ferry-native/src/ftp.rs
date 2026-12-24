//! FTP / FTPS (explicit TLS) file backend.
//!
//! Uses one connection per operation (Phase 1), like the SFTP backend.

use std::io::Cursor;
use std::net::ToSocketAddrs;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use suppaftp::list::{File as ListFile, PosixPexQuery};
use suppaftp::{FtpStream, RustlsConnector, RustlsFtpStream};

use crate::db::{self, HostSecret};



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

pub(crate) enum Client {
    Plain(FtpStream),
    Tls(RustlsFtpStream),
}

impl Client {
    pub(crate) fn pwd(&mut self) -> Result<String, String> {
        match self {
            Client::Plain(f) => f.pwd(),
            Client::Tls(f) => f.pwd(),
        }
        .map_err(|e| format!("FTP PWD 失败: {e}"))
    }

    pub(crate) fn cwd(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.cwd(path),
            Client::Tls(f) => f.cwd(path),
        }
        .map_err(|e| format!("FTP CWD 失败: {e}"))
    }

    pub(crate) fn list(&mut self, path: Option<&str>) -> Result<Vec<String>, String> {
        match self {
            Client::Plain(f) => f.list(path),
            Client::Tls(f) => f.list(path),
        }
        .map_err(|e| format!("FTP LIST 失败: {e}"))
    }

    pub(crate) fn size(&mut self, path: &str) -> Result<u64, String> {
        match self {
            Client::Plain(f) => f.size(path),
            Client::Tls(f) => f.size(path),
        }
        .map(|n| n as u64)
        .map_err(|e| format!("FTP SIZE 失败: {e}"))
    }

    fn retr(&mut self, path: &str) -> Result<Vec<u8>, String> {
        let mut cursor = match self {
            Client::Plain(f) => f.retr_as_buffer(path),
            Client::Tls(f) => f.retr_as_buffer(path),
        }
        .map_err(|e| format!("FTP RETR 失败: {e}"))?;
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut cursor, &mut buf).map_err(|e| format!("读取 FTP 数据失败: {e}"))?;
        Ok(buf)
    }

    fn put(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        let mut cursor = Cursor::new(data);
        match self {
            Client::Plain(f) => f.put_file(path, &mut cursor),
            Client::Tls(f) => f.put_file(path, &mut cursor),
        }
        .map(|_| ())
        .map_err(|e| format!("FTP STOR 失败: {e}"))
    }

    pub(crate) fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.rename(from, to),
            Client::Tls(f) => f.rename(from, to),
        }
        .map_err(|e| format!("FTP 重命名失败: {e}"))
    }

    pub(crate) fn rm(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.rm(path),
            Client::Tls(f) => f.rm(path),
        }
        .map_err(|e| format!("FTP 删除文件失败: {e}"))
    }

    pub(crate) fn rmdir(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.rmdir(path),
            Client::Tls(f) => f.rmdir(path),
        }
        .map_err(|e| format!("FTP 删除目录失败: {e}"))
    }

    pub(crate) fn mkdir(&mut self, path: &str) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.mkdir(path),
            Client::Tls(f) => f.mkdir(path),
        }
        .map_err(|e| format!("FTP MKD 失败: {e}"))
    }

    pub(crate) fn quit(&mut self) {
        match self {
            Client::Plain(f) => {
                let _ = f.quit();
            }
            Client::Tls(f) => {
                let _ = f.quit();
            }
        }
    }

    pub(crate) fn resume_transfer(&mut self, offset: u64) -> Result<(), String> {
        match self {
            Client::Plain(f) => f.resume_transfer(offset as usize),
            Client::Tls(f) => f.resume_transfer(offset as usize),
        }
        .map_err(|e| format!("FTP REST 失败: {e}"))
    }
}

/// A remote entry: whether it is a directory and its size.
pub(crate) fn file_info(client: &mut Client, path: &str) -> Result<Option<(bool, u64)>, String> {
    let (parent, name) = split_parent(path);
    let lines = list_lines(client, &parent)?;
    for line in lines {
        if let Ok(file) = ListFile::from_str(&line) {
            if file.name() == name {
                return Ok(Some((file.is_directory(), file.size() as u64)));
            }
        }
    }
    Ok(None)
}

pub(crate) fn connect(secret: &HostSecret) -> Result<Client, String> {
    let addr = (secret.host.as_str(), secret.port)
        .to_socket_addrs()
        .map_err(|e| format!("解析 FTP 地址失败: {e}"))?
        .next()
        .ok_or_else(|| "无法解析 FTP 地址".to_owned())?;
    let timeout = Duration::from_secs(15);
    let password = secret.password.clone().unwrap_or_default();
    let mut client = if secret.protocol == "ftps" || secret.protocol == "ftpsi" {
        let mut roots = suppaftp::rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Extra CA for private FTPS servers (app_settings `ftps_ca_file` or env `FERRY_FTPS_CA_FILE`).
        let ca_path = configured_ftps_ca_file();
        if let Some(path) = ca_path {
            load_extra_ca(&mut roots, &path)?;
        }
        let config = suppaftp::rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = RustlsConnector::from(Arc::new(config));
        if secret.protocol == "ftpsi" {
            let ftp = RustlsFtpStream::connect_secure_implicit(
                addr,
                connector,
                secret.host.as_str(),
            )
            .map_err(|e| format!("连接隐式 FTPS {}:{} 失败: {e}", secret.host, secret.port))?;
            Client::Tls(ftp)
        } else {
            let ftp = RustlsFtpStream::connect_timeout(addr, timeout)
                .map_err(|e| format!("连接 FTPS {}:{} 失败: {e}", secret.host, secret.port))?;
            let ftp = ftp
                .into_secure(connector, secret.host.as_str())
                .map_err(|e| format!("FTPS 显式 TLS 握手失败: {e}"))?;
            Client::Tls(ftp)
        }
    } else {
        let ftp = FtpStream::connect_timeout(addr, timeout)
            .map_err(|e| format!("连接 FTP {}:{} 失败: {e}", secret.host, secret.port))?;
        Client::Plain(ftp)
    };
    match &mut client {
        Client::Plain(f) => f
            .login(&secret.username, &password)
            .map_err(|e| format!("FTP 登录失败: {e}"))?,
        Client::Tls(f) => f
            .login(&secret.username, &password)
            .map_err(|e| format!("FTPS 登录失败: {e}"))?,
    }
    // Binary transfer keeps bytes unchanged and lets SIZE work.
    match &mut client {
        Client::Plain(f) => f.transfer_type(suppaftp::types::FileType::Binary),
        Client::Tls(f) => f.transfer_type(suppaftp::types::FileType::Binary),
    }
    .map_err(|e| format!("FTP TYPE I 失败: {e}"))?;
    Ok(client)
}

fn mode_of(file: &ListFile) -> Option<u32> {
    let mut mode = 0u32;
    for (who, shift) in [
        (PosixPexQuery::Owner, 6),
        (PosixPexQuery::Group, 3),
        (PosixPexQuery::Others, 0),
    ] {
        if file.can_read(who) {
            mode |= 4 << shift;
        }
        if file.can_write(who) {
            mode |= 2 << shift;
        }
        if file.can_execute(who) {
            mode |= 1 << shift;
        }
    }
    Some(mode)
}

fn mtime_of(time: std::time::SystemTime) -> Option<u32> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
}

pub(crate) fn list_lines(client: &mut Client, path: &str) -> Result<Vec<String>, String> {
    match client.list(Some(path)) {
        Ok(lines) => Ok(lines),
        Err(_) => {
            let prev = client.pwd()?;
            client.cwd(path)?;
            let lines = client.list(None);
            let _ = client.cwd(&prev);
            lines
        }
    }
}

pub(crate) fn split_parent(path: &str) -> (String, String) {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((parent, name)) => {
            let parent = if parent.is_empty() { "/" } else { parent };
            (parent.to_owned(), name.to_owned())
        }
        None => (".".to_owned(), trimmed.to_owned()),
    }
}

pub(crate) fn stat_file(client: &mut Client, path: &str) -> Result<Option<(u64, Option<u32>)>, String> {
    let (parent, name) = split_parent(path);
    let lines = list_lines(client, &parent)?;
    for line in lines {
        if let Ok(file) = ListFile::from_str(&line) {
            if file.name() == name {
                return Ok(Some((file.size() as u64, mtime_of(file.modified()))));
            }
        }
    }
    Ok(None)
}

async fn run_ftp<T, F>(host_id: String, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut Client) -> Result<T, String> + Send + 'static,
{
    let secret = {
        let conn = db::open_db()?;
        db::get_host_secret(&conn, &host_id)?
    };
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<T, String>>();
    std::thread::Builder::new()
        .name("ferry-ftp".into())
        .spawn(move || {
            let result = match connect(&secret) {
                Ok(mut client) => {
                    let out = f(&mut client);
                    client.quit();
                    out
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(result);
        })
        .map_err(|e| format!("无法启动 FTP 线程: {e}"))?;
    rx.await.map_err(|_| "FTP 线程意外退出".to_owned())?
}

pub async fn list(host_id: String, path: String) -> Result<String, String> {
    run_ftp(host_id, move |client| {
        let resolved = if path.trim().is_empty() {
            client.pwd()?
        } else {
            path
        };
        let lines = list_lines(client, &resolved)?;
        let mut entries = Vec::new();
        for line in lines {
            let Ok(file) = ListFile::from_str(&line) else {
                continue;
            };
            let name = file.name().to_owned();
            if name == "." || name == ".." || name.is_empty() {
                continue;
            }
            entries.push(Entry {
                name,
                is_dir: file.is_directory(),
                is_symlink: file.is_symlink(),
                size: file.size() as u64,
                mtime: mtime_of(file.modified()),
                permissions: mode_of(&file),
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

pub async fn read(host_id: String, path: String) -> Result<String, String> {
    run_ftp(host_id, move |client| {
        if path.trim().is_empty() {
            return Err("文件路径为空".to_owned());
        }
        let stat = stat_file(client, &path)?;
        let size = client.size(&path)?;
        if size > crate::text_file::MAX_EDITOR_BYTES {
            return Err(format!(
                "FILE_TOO_LARGE:文件大小 {size} 字节，超过编辑器 2 MB 上限"
            ));
        }
        let bytes = client.retr(&path)?;
        let decoded = crate::text_file::decode(&bytes)?;
        let mtime = stat.and_then(|(_, m)| m);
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

pub async fn write(
    host_id: String,
    path: String,
    content: String,
    expected_mtime: Option<u32>,
    expected_size: Option<u64>,
    options_json: Option<String>,
) -> Result<String, String> {
    run_ftp(host_id, move |client| {
        if path.trim().is_empty() {
            return Err("文件路径为空".to_owned());
        }
        let current = stat_file(client, &path)?;
        let conflict = match (&current, expected_mtime, expected_size) {
            (Some((size, mtime)), em, _) if em.is_some() && *mtime != em => {
                let _ = size;
                true
            }
            (Some((size, _)), _, Some(es)) if *size != es => true,
            (None, Some(_), _) | (None, _, Some(_)) => true,
            _ => false,
        };
        if conflict {
            let info = serde_json::json!({
                "size": current.as_ref().map(|(s, _)| *s),
                "mtime": current.as_ref().and_then(|(_, m)| *m),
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
            uuid::Uuid::new_v4().simple()
        );
        client.put(&tmp, &bytes)?;
        if let Err(e) = replace_remote(client, &tmp, &path) {
            let _ = client.rm(&tmp);
            return Err(format!("替换 FTP 文件失败: {e}"));
        }
        let stat = stat_file(client, &path)?;
        let size = stat.as_ref().map(|(s, _)| *s).unwrap_or(bytes.len() as u64);
        let mtime = stat.and_then(|(_, m)| m);
        serde_json::to_string(&FileStat { path, size, mtime }).map_err(|e| e.to_string())
    })
    .await
}

pub async fn mkdir(host_id: String, path: String) -> Result<(), String> {
    run_ftp(host_id, move |client| client.mkdir(&path)).await
}

pub async fn delete(host_id: String, path: String) -> Result<(), String> {
    run_ftp(host_id, move |client| {
        if client.rm(&path).is_ok() {
            Ok(())
        } else {
            client.rmdir(&path)
        }
    })
    .await
}

/// Renames / moves an FTP entry, replacing an existing target.
pub async fn rename(host_id: String, from: String, to: String) -> Result<(), String> {
    run_ftp(host_id, move |client| {
        replace_remote(client, &from, &to)
    })
    .await
}

/// Replaces `target` with `temp` without deleting the old target first. FTP
/// servers often refuse to rename over a file, so the old file is moved to a
/// backup and restored if the second rename fails.
pub(crate) fn replace_remote(client: &mut Client, temp: &str, target: &str) -> Result<(), String> {
    match client.rename(temp, target) {
        Ok(()) => return Ok(()),
        Err(first) => {
            match file_info(client, target)
                .map_err(|e| format!("{first} / 读取目标信息失败: {e}"))?
            {
                Some((true, _)) => return Err("目标是目录，无法覆盖".to_owned()),
                None => return Err(first.to_string()),
                Some((false, _)) => {}
            }
            let backup = format!(
                "{}.ferry-bak-{}",
                target.trim_end_matches('/'),
                uuid::Uuid::new_v4().simple()
            );
            client
                .rename(target, &backup)
                .map_err(|e| format!("{first} / 备份原文件失败: {e}"))?;
            match client.rename(temp, target) {
                Ok(()) => {
                    let _ = client.rm(&backup);
                    Ok(())
                }
                Err(second) => {
                    let _ = client.rename(&backup, target);
                    Err(format!("{first} / {second}"))
                }
            }
        }
    }
}

/// Resolves the optional custom CA file path from `app_settings` (`ftps_ca_file`)
/// or the `FERRY_FTPS_CA_FILE` environment variable.
fn configured_ftps_ca_file() -> Option<String> {
    if let Ok(conn) = db::open_db() {
        if let Ok(Some(path)) = db::get_setting(&conn, "ftps_ca_file") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    std::env::var("FERRY_FTPS_CA_FILE")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Loads one or more PEM certificates from `path` into `roots`.
pub(crate) fn load_extra_ca(
    roots: &mut suppaftp::rustls::RootCertStore,
    path: &str,
) -> Result<usize, String> {
    let pem = std::fs::read(path).map_err(|e| format!("读取 FTPS CA 证书失败 ({path}): {e}"))?;
    let mut added = 0usize;
    for cert in rustls_pemfile::certs(&mut &pem[..]) {
        let cert = cert.map_err(|e| format!("解析 FTPS CA 证书失败 ({path}): {e}"))?;
        roots
            .add(cert)
            .map_err(|e| format!("加载 FTPS CA 证书失败 ({path}): {e}"))?;
        added += 1;
    }
    if added == 0 {
        return Err(format!("FTPS CA 证书文件不包含有效的 PEM 证书 ({path})"));
    }
    Ok(added)
}

/// Changes permissions with `SITE CHMOD` (servers may not support it).
pub async fn chmod(host_id: String, path: String, mode: u32) -> Result<(), String> {
    run_ftp(host_id, move |client| {
        let command = format!("CHMOD {mode:o} {path}");
        match client {
            Client::Plain(f) => f.site(command),
            Client::Tls(f) => f.site(command),
        }
        .map(|_| ())
        .map_err(|e| format!("FTP CHMOD 失败（服务器可能不支持）: {e}"))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_extra_ca_rejects_missing_and_empty_files() {
        let mut roots = suppaftp::rustls::RootCertStore::empty();
        assert!(load_extra_ca(&mut roots, "/nonexistent-ferry-ca.pem").is_err());

        let path = std::env::temp_dir().join(format!("ferry-empty-ca-{}.pem", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"not a pem cert").unwrap();
        let res = load_extra_ca(&mut roots, path.to_str().unwrap());
        let _ = std::fs::remove_file(&path);
        assert!(res.is_err());
    }
}
