//! Where Ferry keeps its local data.

use std::fs;
use std::path::PathBuf;

pub fn app_data_dir() -> Result<PathBuf, String> {
    if let Ok(dir) = std::env::var("FERRY_DATA_DIR") {
        if !dir.trim().is_empty() {
            let path = PathBuf::from(dir);
            fs::create_dir_all(&path).map_err(|e| format!("create data dir: {e}"))?;
            return Ok(path);
        }
    }
    if let Some(dir) = nsh_core::data_dir() {
        fs::create_dir_all(&dir).map_err(|e| format!("create data dir: {e}"))?;
        return Ok(dir);
    }
    // Headless runners and unusual hosts have no app data dir: fall back to a
    // stable per-user directory.
    let base = if cfg!(target_os = "windows") {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("Ferry")
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/Ferry"))
            .unwrap_or_else(|_| std::env::temp_dir().join("ferry"))
    } else {
        std::env::var("HOME")
            .map(|h| PathBuf::from(h).join(".ferry"))
            .unwrap_or_else(|_| std::env::temp_dir().join("ferry"))
    };
    fs::create_dir_all(&base).map_err(|e| format!("create data dir: {e}"))?;
    Ok(base)
}
