//! Local-to-local copy used by the local terminal's file panel.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};


use crate::transfers::{Control, Outcome};

const CHUNK: usize = 256 * 1024;

pub fn upload(
    source: Option<&Path>,
    data: Option<&[u8]>,
    job_id: &str,
    target: &str,
    conflict: &str,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Outcome, String> {
    let (target, skip) = resolve_local(Path::new(target), conflict)?;
    if skip {
        return Ok(Outcome::Skipped);
    }
    ensure_parent(&target)?;
    let temp = temp_path(&target, job_id);
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&temp)
        .map_err(|e| format!("创建临时文件失败: {e}"))?;

    let total;
    let copied;
    if let Some(bytes) = data {
        total = bytes.len() as u64;
        copied = total;
        for chunk in bytes.chunks(CHUNK) {
            if let Some(reason) = control.stop_reason() {
                let _ = fs::remove_file(&temp);
                return Err(reason.to_owned());
            }
            out.write_all(chunk).map_err(|e| format!("写入失败: {e}"))?;
            crate::transfers::throttle(chunk.len() as u64);
        }
        progress(copied, total);
    } else {
        let source = source.ok_or_else(|| "缺少源文件".to_owned())?;
        let mut input = File::open(source).map_err(|e| format!("打开源文件失败: {e}"))?;
        total = input.metadata().map(|m| m.len()).unwrap_or(0);
        copied = copy_stream(&mut input, &mut out, total, control, progress)?;
    }
    out.flush().map_err(|e| format!("刷新失败: {e}"))?;
    drop(out);
    replace_file(&temp, &target)?;
    progress(copied, total);
    Ok(Outcome::Done(copied))
}

pub fn download(
    source: &str,
    target: &str,
    job_id: &str,
    conflict: &str,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Outcome, String> {
    let (target, skip) = resolve_local(Path::new(target), conflict)?;
    if skip {
        return Ok(Outcome::Skipped);
    }
    ensure_parent(&target)?;
    let temp = temp_path(&target, job_id);
    let mut input = File::open(source).map_err(|e| format!("打开源文件失败: {e}"))?;
    let total = input.metadata().map(|m| m.len()).unwrap_or(0);
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&temp)
        .map_err(|e| format!("创建临时文件失败: {e}"))?;
    let copied = copy_stream(&mut input, &mut out, total, control, progress)?;
    out.flush().map_err(|e| format!("刷新失败: {e}"))?;
    drop(out);
    replace_file(&temp, &target)?;
    progress(copied, total);
    Ok(Outcome::Done(copied))
}

fn copy_stream(
    input: &mut File,
    out: &mut File,
    total: u64,
    control: &Control,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, String> {
    let mut buffer = vec![0u8; CHUNK];
    let mut copied = 0u64;
    loop {
        if let Some(reason) = control.stop_reason() {
            return Err(reason.to_owned());
        }
        let read = input.read(&mut buffer).map_err(|e| format!("读取失败: {e}"))?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read]).map_err(|e| format!("写入失败: {e}"))?;
        copied += read as u64;
        progress(copied, total);
        crate::transfers::throttle(read as u64);
    }
    Ok(copied)
}

fn ensure_parent(target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
    }
    Ok(())
}

fn resolve_local(target: &Path, conflict: &str) -> Result<(PathBuf, bool), String> {
    if !target.exists() {
        return Ok((target.to_path_buf(), false));
    }
    match conflict {
        "skip" => Ok((target.to_path_buf(), true)),
        "rename" => Ok((crate::transfers::unique_local_path(target), false)),
        _ => Ok((target.to_path_buf(), false)),
    }
}

fn temp_path(target: &Path, job_id: &str) -> PathBuf {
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

fn replace_file(temp: &Path, target: &Path) -> Result<(), String> {
    if let Err(first) = fs::rename(temp, target) {
        if target.exists() {
            let _ = fs::remove_file(target);
        }
        if let Err(second) = fs::rename(temp, target) {
            let _ = fs::remove_file(temp);
            return Err(format!("替换文件失败: {first} / {second}"));
        }
    }
    Ok(())
}
