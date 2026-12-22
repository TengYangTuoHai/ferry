//! FTP / FTPS transfers used by the transfer queue.

use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::str::FromStr;

use suppaftp::list::File as ListFile;

use crate::db;
use crate::ftp::{self, Client};
use crate::transfers::{Control, ExpandedFile, Outcome};

const CHUNK: usize = 256 * 1024;

fn secret(host_id: &str) -> Result<db::HostSecret, String> {
    let conn = db::open_db()?;
    db::get_host_secret(&conn, host_id)
}

pub fn is_dir(host_id: &str, path: &str) -> Result<bool, String> {
    let secret = secret(host_id)?;
    let mut client = ftp::connect(&secret)?;
    let info = ftp::file_info(&mut client, path);
    client.quit();
    Ok(info?.map(|(is_dir, _)| is_dir).unwrap_or(false))
}

pub fn file_size(host_id: &str, path: &str) -> Result<u64, String> {
    let secret = secret(host_id)?;
    let mut client = ftp::connect(&secret)?;
    let info = ftp::file_info(&mut client, path);
    let size = match info? {
        Some((_, size)) => size,
        None => 0,
    };
    client.quit();
    Ok(size)
}

pub fn expand_download(host_id: &str, remote: &str) -> Result<Vec<ExpandedFile>, String> {
    let secret = secret(host_id)?;
    let mut client = ftp::connect(&secret)?;
    let mut out = Vec::new();
    let result = walk_download(&mut client, remote, "", &mut out);
    client.quit();
    result?;
    Ok(out)
}

fn walk_download(
    client: &mut Client,
    remote: &str,
    rel: &str,
    out: &mut Vec<ExpandedFile>,
) -> Result<(), String> {
    let lines = ftp::list_lines(client, remote)?;
    for line in lines {
        let Ok(file) = ListFile::from_str(&line) else {
            continue;
        };
        let name = file.name().to_owned();
        if name == "." || name == ".." || name.is_empty() {
            continue;
        }
        let child_remote = format!("{}/{}", remote.trim_end_matches('/'), name);
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if file.is_directory() {
            walk_download(client, &child_remote, &child_rel, out)?;
        } else {
            out.push(ExpandedFile {
                rel: child_rel,
                size: file.size() as u64,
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
    let mut client = ftp::connect(&secret)?;
    let result = (|| {
        let Some(target) = resolve_remote(&mut client, target, conflict)? else {
            return Ok(Outcome::Skipped);
        };
        ensure_parent(&mut client, &target);
        let total = if let Some(bytes) = data {
            bytes.len() as u64
        } else if let Some(path) = local {
            fs::metadata(path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        let temp = format!("{target}.ferry-part-{}", job_id.chars().take(8).collect::<String>());
        let offset = ftp::file_info(&mut client, &temp)?
            .map(|(_, size)| size)
            .unwrap_or(0)
            .min(total);
        if total > 0 && offset >= total {
            replace_remote(&mut client, &temp, &target)?;
            progress(total, total);
            return Ok(Outcome::Done(total));
        }

        let mut source_file = None;
        let mut source_data = None;
        if let Some(bytes) = data {
            if offset > 0 {
                source_data = Some(Cursor::new(bytes[offset as usize..].to_vec()));
            } else {
                source_data = Some(Cursor::new(bytes.to_vec()));
            }
        } else {
            let path = local.ok_or_else(|| "缺少源文件".to_owned())?;
            let mut file = File::open(path).map_err(|e| format!("打开本地文件失败: {e}"))?;
            if offset > 0 {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("定位本地文件失败: {e}"))?;
            }
            source_file = Some(file);
        }

        let resume = offset > 0;
        let copied = match &mut client {
            Client::Plain(f) => {
                if resume {
                    let mut stream = f
                        .append_with_stream(temp.as_str())
                        .map_err(|e| format!("FTP APPE 失败: {e}"))?;
                    let copied = copy_to_stream(&mut stream, &mut source_file, &mut source_data, offset, total, control, progress)?;
                    stream.finish().map_err(|e| format!("FTP 传输完成失败: {e}"))?;
                    copied
                } else {
                    let mut stream = f
                        .put_with_stream(temp.as_str())
                        .map_err(|e| format!("FTP STOR 失败: {e}"))?;
                    let copied = copy_to_stream(&mut stream, &mut source_file, &mut source_data, offset, total, control, progress)?;
                    stream.finish().map_err(|e| format!("FTP 传输完成失败: {e}"))?;
                    copied
                }
            }
            Client::Tls(f) => {
                if resume {
                    let mut stream = f
                        .append_with_stream(temp.as_str())
                        .map_err(|e| format!("FTPS APPE 失败: {e}"))?;
                    let copied = copy_to_stream(&mut stream, &mut source_file, &mut source_data, offset, total, control, progress)?;
                    stream.finish().map_err(|e| format!("FTPS 传输完成失败: {e}"))?;
                    copied
                } else {
                    let mut stream = f
                        .put_with_stream(temp.as_str())
                        .map_err(|e| format!("FTPS STOR 失败: {e}"))?;
                    let copied = copy_to_stream(&mut stream, &mut source_file, &mut source_data, offset, total, control, progress)?;
                    stream.finish().map_err(|e| format!("FTPS 传输完成失败: {e}"))?;
                    copied
                }
            }
        };
        replace_remote(&mut client, &temp, &target)?;
        progress(copied, total.max(copied));
        Ok(Outcome::Done(copied))
    })();
    client.quit();
    result
}

fn copy_to_stream<W: Write>(
    stream: &mut W,
    file: &mut Option<File>,
    data: &mut Option<Cursor<Vec<u8>>>,
    base: u64,
    total: u64,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, String> {
    let mut buffer = vec![0u8; CHUNK];
    let mut copied = base;
    loop {
        if let Some(reason) = control.stop_reason() {
            return Err(reason.to_owned());
        }
        let read = if let Some(file) = file.as_mut() {
            file.read(&mut buffer).map_err(|e| format!("读取本地文件失败: {e}"))?
        } else if let Some(data) = data.as_mut() {
            data.read(&mut buffer).map_err(|e| format!("读取本地数据失败: {e}"))?
        } else {
            0
        };
        if read == 0 {
            break;
        }
        stream
            .write_all(&buffer[..read])
            .map_err(|e| format!("写入 FTP 数据流失败: {e}"))?;
        copied += read as u64;
        progress(copied, total.max(copied));
        crate::transfers::throttle(read as u64);
    }
    Ok(copied)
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
    let mut client = ftp::connect(&secret)?;
    let result = (|| {
        let info = ftp::file_info(&mut client, remote)?;
        let Some((is_dir, total)) = info else {
            return Err("远端文件不存在".to_owned());
        };
        if is_dir {
            return Err("目标是目录".to_owned());
        }
        let Some(target) = resolve_local(Path::new(local), conflict)? else {
            return Ok(Outcome::Skipped);
        };
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("创建本地目录失败: {e}"))?;
            }
        }
        let temp = local_temp_path(&target, job_id);
        let mut offset = fs::metadata(&temp).map(|m| m.len()).unwrap_or(0).min(total);
        if total > 0 && offset >= total {
            replace_local(&temp, &target)?;
            progress(total, total);
            return Ok(Outcome::Done(total));
        }
        if offset > 0 {
            if client.resume_transfer(offset).is_err() {
                offset = 0;
            }
        }
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(offset > 0)
            .truncate(offset == 0)
            .open(&temp)
            .map_err(|e| format!("创建本地临时文件失败: {e}"))?;
        let copied = match &mut client {
            Client::Plain(f) => {
                let mut stream = f
                    .retr_as_stream(remote)
                    .map_err(|e| format!("FTP RETR 失败: {e}"))?;
                let copied = copy_from_stream(&mut stream, &mut out, offset, total, control, progress)?;
                stream.finish().map_err(|e| format!("FTP 传输完成失败: {e}"))?;
                copied
            }
            Client::Tls(f) => {
                let mut stream = f
                    .retr_as_stream(remote)
                    .map_err(|e| format!("FTPS RETR 失败: {e}"))?;
                let copied = copy_from_stream(&mut stream, &mut out, offset, total, control, progress)?;
                stream.finish().map_err(|e| format!("FTPS 传输完成失败: {e}"))?;
                copied
            }
        };
        out.flush().map_err(|e| format!("刷新本地文件失败: {e}"))?;
        drop(out);
        replace_local(&temp, &target)?;
        progress(copied, total.max(copied));
        Ok(Outcome::Done(copied))
    })();
    client.quit();
    result
}

fn copy_from_stream<R: Read>(
    stream: &mut R,
    out: &mut File,
    base: u64,
    total: u64,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, String> {
    let mut buffer = vec![0u8; CHUNK];
    let mut copied = base;
    loop {
        if let Some(reason) = control.stop_reason() {
            return Err(reason.to_owned());
        }
        let read = stream
            .read(&mut buffer)
            .map_err(|e| format!("读取 FTP 数据流失败: {e}"))?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])
            .map_err(|e| format!("写入本地文件失败: {e}"))?;
        copied += read as u64;
        progress(copied, total.max(copied));
        crate::transfers::throttle(read as u64);
    }
    Ok(copied)
}

fn resolve_remote(
    client: &mut Client,
    target: &str,
    conflict: &str,
) -> Result<Option<String>, String> {
    if ftp::file_info(client, target)?.is_none() {
        return Ok(Some(target.to_owned()));
    }
    match conflict {
        "skip" => Ok(None),
        "rename" => Ok(Some(unique_remote(client, target)?)),
        _ => Ok(Some(target.to_owned())),
    }
}

fn unique_remote(client: &mut Client, target: &str) -> Result<String, String> {
    let (parent, name) = ftp::split_parent(target);
    let (stem, ext) = split_extension(&name);
    for index in 1..10_000 {
        let candidate = if ext.is_empty() {
            format!("{stem} ({index})")
        } else {
            format!("{stem} ({index}).{ext}")
        };
        let full = if parent == "." {
            candidate
        } else {
            format!("{}/{}", parent.trim_end_matches('/'), candidate)
        };
        if ftp::file_info(client, &full)?.is_none() {
            return Ok(full);
        }
    }
    Ok(format!("{target}-{}", uuid::Uuid::new_v4().simple()))
}

fn split_extension(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), ext.to_owned()),
        _ => (name.to_owned(), String::new()),
    }
}

fn ensure_parent(client: &mut Client, target: &str) {
    let (parent, _) = ftp::split_parent(target);
    if parent == "." || parent.is_empty() {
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
        let _ = client.mkdir(&current);
    }
}

fn replace_remote(client: &mut Client, temp: &str, target: &str) -> Result<(), String> {
    if let Some((is_dir, _)) = ftp::file_info(client, target)? {
        if is_dir {
            return Err("目标是目录，无法覆盖".to_owned());
        }
        let _ = client.rm(target);
    }
    client
        .rename(temp, target)
        .map_err(|e| format!("替换 FTP 文件失败: {e}"))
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

fn local_temp_path(target: &Path, job_id: &str) -> std::path::PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    parent.join(format!(
        ".{name}.ferry-part-{}",
        job_id.chars().take(8).collect::<String>()
    ))
}

fn replace_local(temp: &Path, target: &Path) -> Result<(), String> {
    if let Err(first) = fs::rename(temp, target) {
        if target.exists() {
            let _ = fs::remove_file(target);
        }
        if let Err(second) = fs::rename(temp, target) {
            let _ = fs::remove_file(temp);
            return Err(format!("替换本地文件失败: {first} / {second}"));
        }
    }
    Ok(())
}
