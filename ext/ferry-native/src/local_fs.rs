//! Local filesystem operations for the built-in local terminal's file panel.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use uuid::Uuid;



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

fn home_dir() -> Result<PathBuf, String> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .map_err(|_| "无法确定本机用户主目录".to_owned())
}

/// The user's home directory as a display path.
pub fn home_text() -> Result<String, String> {
    Ok(home_dir()?.to_string_lossy().into_owned())
}

fn expand(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return home_dir();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return Ok(home_dir()?.join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

fn mtime_of(meta: &fs::Metadata) -> Option<u32> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
}

fn permissions_of(meta: &fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn list(path: String) -> Result<String, String> {
    let target = expand(&path)?;
    let resolved = target
        .canonicalize()
        .map_err(|e| format!("打开目录失败: {e}"))?;
    let dir = fs::read_dir(&resolved).map_err(|e| format!("读取目录失败: {e}"))?;
    let mut entries = Vec::new();
    for item in dir {
        let item = match item {
            Ok(i) => i,
            Err(_) => continue,
        };
        let name = item.file_name().to_string_lossy().into_owned();
        let file_type = match item.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        let meta = match item.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        entries.push(Entry {
            name,
            is_dir: file_type.is_dir() || (file_type.is_symlink() && meta.is_dir()),
            is_symlink: file_type.is_symlink(),
            size: meta.len(),
            mtime: mtime_of(&meta),
            permissions: permissions_of(&meta),
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    serde_json::to_string(&Listing {
        path: path_text(&resolved),
        entries,
    })
    .map_err(|e| e.to_string())
}

pub fn read(path: String) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("文件路径为空".to_owned());
    }
    let target = expand(&path)?;
    let meta = fs::metadata(&target).map_err(|e| format!("读取文件信息失败: {e}"))?;
    if meta.is_dir() {
        return Err("目标是目录，无法作为文件打开".to_owned());
    }
    if meta.len() > crate::text_file::MAX_EDITOR_BYTES {
        return Err(format!(
            "FILE_TOO_LARGE:文件大小 {} 字节，超过编辑器 2 MB 上限",
            meta.len()
        ));
    }
    let bytes = fs::read(&target).map_err(|e| format!("读取文件失败: {e}"))?;
    let decoded = crate::text_file::decode(&bytes)?;
    let canonical = target.canonicalize().unwrap_or(target);
    serde_json::to_string(&FileText {
        path: path_text(&canonical),
        content: decoded.content,
        size: meta.len(),
        mtime: mtime_of(&meta),
        encoding: decoded.encoding,
        bom: decoded.bom,
        line_ending: decoded.line_ending,
    })
    .map_err(|e| e.to_string())
}

pub fn write(
    path: String,
    content: String,
    expected_mtime: Option<u32>,
    expected_size: Option<u64>,
    options_json: Option<String>,
) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("文件路径为空".to_owned());
    }
    let target = expand(&path)?;
    let current = fs::metadata(&target).ok();

    let conflict = match (&current, expected_mtime, expected_size) {
        (Some(meta), Some(em), _) if mtime_of(meta) != Some(em) => true,
        (Some(meta), _, Some(es)) if meta.len() != es => true,
        (None, Some(_), _) | (None, _, Some(_)) => true,
        _ => false,
    };
    if conflict {
        let info = match &current {
            Some(meta) => serde_json::json!({ "size": meta.len(), "mtime": mtime_of(meta) }),
            None => serde_json::json!({ "size": null, "mtime": null }),
        };
        return Err(format!("CONFLICT:{info}"));
    }

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let tmp = parent.join(format!(".{file_name}.ferry-part-{}", Uuid::new_v4().simple()));
    let options = crate::text_file::parse_options(options_json.as_deref());
    let bytes = crate::text_file::encode(
        &content,
        options.encoding.as_deref().unwrap_or("utf-8"),
        options.bom.unwrap_or(false),
        options.line_ending.as_deref().unwrap_or("lf"),
    )?;

    if let Err(e) = fs::write(&tmp, &bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入临时文件失败: {e}"));
    }

    if let Err(first) = fs::rename(&tmp, &target) {
        // Windows rename does not replace an existing file.
        if target.exists() {
            let _ = fs::remove_file(&target);
        }
        if let Err(second) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换本机文件失败: {first} / {second}"));
        }
    }

    let meta = fs::metadata(&target).map_err(|e| format!("写入后读取信息失败: {e}"))?;
    let canonical = target.canonicalize().unwrap_or(target);
    serde_json::to_string(&FileStat {
        path: path_text(&canonical),
        size: meta.len(),
        mtime: mtime_of(&meta),
    })
    .map_err(|e| e.to_string())
}

pub fn mkdir(path: String) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("目录路径为空".to_owned());
    }
    fs::create_dir(expand(&path)?).map_err(|e| format!("新建目录失败: {e}"))
}

pub fn delete(path: String) -> Result<(), String> {
    let target = expand(&path)?;
    let meta = fs::symlink_metadata(&target).map_err(|e| format!("读取文件信息失败: {e}"))?;
    if meta.is_dir() {
        fs::remove_dir(&target).map_err(|e| format!("删除目录失败: {e}"))
    } else {
        fs::remove_file(&target).map_err(|e| format!("删除文件失败: {e}"))
    }
}

/// Renames / moves a local entry, replacing an existing file target.
pub fn rename(from: String, to: String) -> Result<(), String> {
    let source = expand(&from)?;
    let target = expand(&to)?;
    if let Err(first) = fs::rename(&source, &target) {
        if target.exists() {
            let meta = fs::symlink_metadata(&target).map_err(|e| format!("读取目标信息失败: {e}"))?;
            if meta.is_dir() {
                let _ = fs::remove_dir(&target);
            } else {
                let _ = fs::remove_file(&target);
            }
        }
        if let Err(second) = fs::rename(&source, &target) {
            return Err(format!("重命名失败: {first} / {second}"));
        }
    }
    Ok(())
}

/// Changes a local entry's permission bits on Unix.
pub fn chmod(path: String, mode: u32) -> Result<(), String> {
    let target = expand(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o7777))
            .map_err(|e| format!("修改权限失败: {e}"))
    }
    #[cfg(not(unix))]
    {
        let _ = (target, mode);
        Err("当前平台不支持修改文件权限".to_owned())
    }
}

