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
    // Keep the original file's permission bits when replacing it.
    if let Some(meta) = &current {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    if let Err(e) = replace_local(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("替换本机文件失败: {e}"));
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
    replace_local(&source, &target).map_err(|e| format!("重命名失败: {e}"))
}

fn remove_any(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let _ = fs::remove_dir(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Atomically replaces `target` with `source`. If the platform/filesystem
/// refuses to rename over an existing file, the old target is moved aside
/// first and restored if the second rename fails, so the destination is never
/// deleted only to lose both copies.
pub(crate) fn replace_local(source: &Path, target: &Path) -> Result<(), String> {
    let first = match fs::rename(source, target) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    // Only do the backup dance when both paths exist; otherwise the failure
    // is about the source or parent directory and deleting the target would
    // make things worse.
    if fs::symlink_metadata(source).is_err() || fs::symlink_metadata(target).is_err() {
        return Err(first.to_string());
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let backup = parent.join(format!(".{name}.ferry-bak-{}", Uuid::new_v4().simple()));
    fs::rename(target, &backup).map_err(|e| format!("{first} / 备份原文件失败: {e}"))?;
    match fs::rename(source, target) {
        Ok(()) => {
            remove_any(&backup);
            Ok(())
        }
        Err(second) => {
            if let Err(restore) = fs::rename(&backup, target) {
                return Err(format!(
                    "{first} / {second}（原文件备份保留在 {}，恢复失败: {restore}）",
                    backup.display()
                ));
            }
            Err(format!("{first} / {second}"))
        }
    }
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


#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ferry-local-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_preserves_permissions_and_leaves_no_temp_files() {
        let dir = temp_dir("write");
        let target = dir.join("notes.txt");
        fs::write(&target, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let result = write(
            target.to_string_lossy().into_owned(),
            "new content".to_owned(),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(result.contains("notes.txt"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "new content");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["notes.txt".to_owned()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_missing_source_never_deletes_destination() {
        let dir = temp_dir("rename");
        let source = dir.join("missing.txt");
        let target = dir.join("keep.txt");
        fs::write(&target, "keep me").unwrap();
        let err = rename(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .expect_err("missing source must fail");
        assert!(!err.is_empty());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep me");
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("ferry-bak"))
            .collect();
        assert!(backups.is_empty(), "failed rename must not create backups");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_replaces_existing_file() {
        let dir = temp_dir("rename-ok");
        let source = dir.join("new.txt");
        let target = dir.join("old.txt");
        fs::write(&source, "new").unwrap();
        fs::write(&target, "old").unwrap();
        rename(
            source.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert!(!source.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
