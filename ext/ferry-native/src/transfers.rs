//! Upload / download queue shared by the SFTP, FTP and local file panels.
//!
//! Jobs are persisted in SQLite; on launch, transfers that were running go
//! back to the queue and resume from their `.ferry-part` temp files. Each job
//! is one file; dropping a folder expands to one job per file (the
//! remote/local parent directories are created by the worker).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db;
use crate::paths;

const MAX_CONCURRENT: usize = 2;
const MAX_BYTES_UPLOAD: usize = 64 * 1024 * 1024;
const SPEED_SETTING: &str = "transfer_speed_kbps";

/// What a transfer worker did.
pub enum Outcome {
    Done(u64),
    Skipped,
}

/// One file found under a downloaded folder, relative to its root.
pub struct ExpandedFile {
    pub rel: String,
    pub size: u64,
}

/// Stop signals shared by the queue and a running worker.
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
}

impl Control {
    fn new() -> Self {
        Self {
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
        }
    }

    fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }

    /// `None` to keep going, `"CANCELLED"` or `"PAUSED"` to stop.
    pub fn stop_reason(&self) -> Option<&'static str> {
        if self.cancel.load(Ordering::Relaxed) {
            Some("CANCELLED")
        } else if self.pause.load(Ordering::Relaxed) {
            Some("PAUSED")
        } else {
            None
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UrisPayload {
    pub backend: String,
    #[serde(default)]
    pub host_id: String,
    /// Local file URIs (`file:///...`) or absolute paths.
    #[serde(default)]
    pub uris: Vec<String>,
    /// Destination directory for uploads.
    #[serde(default)]
    pub remote_dir: String,
    /// `overwrite`, `skip` or `rename` (default).
    #[serde(default)]
    pub conflict: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BytesPayload {
    pub backend: String,
    #[serde(default)]
    pub host_id: String,
    pub remote_path: String,
    #[serde(default)]
    pub name: String,
    pub data_base64: String,
    #[serde(default)]
    pub conflict: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadPayload {
    pub backend: String,
    #[serde(default)]
    pub host_id: String,
    pub remote_path: String,
    /// Empty asks for the default downloads folder.
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub conflict: String,
}

#[derive(Clone)]
struct Job {
    id: String,
    backend: String,
    host_id: String,
    direction: String,
    name: String,
    local_path: String,
    remote_path: String,
    conflict: String,
    status: String,
    transferred: u64,
    total: u64,
    error: String,
    started_at: u64,
    finished_at: u64,
    created_at: u64,
    /// Bytes picked through a file picker are first written here, so the
    /// job survives a restart without keeping a large blob in SQLite.
    data_path: String,
    data: Option<Arc<Vec<u8>>>,
    control: Arc<Control>,
}

impl Job {
    fn view(&self) -> JobView {
        JobView {
            id: self.id.clone(),
            backend: self.backend.clone(),
            host_id: self.host_id.clone(),
            direction: self.direction.clone(),
            name: self.name.clone(),
            local_path: self.local_path.clone(),
            remote_path: self.remote_path.clone(),
            conflict: self.conflict.clone(),
            status: self.status.clone(),
            transferred: self.transferred,
            total: self.total,
            error: self.error.clone(),
            started_at: self.started_at,
            finished_at: self.finished_at,
            ephemeral: !self.data_path.is_empty(),
        }
    }

    fn record(&self) -> db::TransferRecord {
        db::TransferRecord {
            id: self.id.clone(),
            backend: self.backend.clone(),
            host_id: self.host_id.clone(),
            direction: self.direction.clone(),
            name: self.name.clone(),
            local_path: self.local_path.clone(),
            remote_path: self.remote_path.clone(),
            conflict: self.conflict.clone(),
            status: self.status.clone(),
            transferred: self.transferred,
            total: self.total,
            error: self.error.clone(),
            started_at: self.started_at,
            finished_at: self.finished_at,
            data_path: self.data_path.clone(),
            created_at: self.created_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JobView {
    id: String,
    backend: String,
    host_id: String,
    direction: String,
    name: String,
    local_path: String,
    remote_path: String,
    conflict: String,
    status: String,
    transferred: u64,
    total: u64,
    error: String,
    started_at: u64,
    finished_at: u64,
    ephemeral: bool,
}

struct Store {
    jobs: Vec<Job>,
    running: usize,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
static SPEED_KBPS: AtomicU64 = AtomicU64::new(0);
static RATE_STATE: OnceLock<Mutex<RateState>> = OnceLock::new();

struct RateState {
    start: Instant,
    bytes: u64,
}

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| {
        let mut jobs = Vec::new();
        let mut speed = 0u64;
        if let Ok(conn) = db::open_db() {
            if let Ok(rows) = db::list_transfers(&conn) {
                jobs = rows.into_iter().map(job_from_record).collect();
                // Keep active jobs and the 200 newest finished ones.
                let (mut active, mut finished): (Vec<Job>, Vec<Job>) = jobs
                    .into_iter()
                    .partition(|j| {
                        !matches!(
                            j.status.as_str(),
                            "done" | "skipped" | "error" | "cancelled"
                        )
                    });
                finished.sort_by_key(|j| j.created_at);
                while finished.len() > 200 {
                    let old = finished.remove(0);
                    let _ = db::delete_transfer(&conn, &old.id);
                    remove_data_file(&old.data_path);
                }
                active.extend(finished);
                jobs = active;
            }
            if let Ok(Some(value)) = db::get_setting(&conn, SPEED_SETTING) {
                speed = value.parse().unwrap_or(0);
            }
        }
        SPEED_KBPS.store(speed, Ordering::Relaxed);
        Mutex::new(Store {
            jobs,
            running: 0,
        })
    })
}

fn job_from_record(row: db::TransferRecord) -> Job {
    let status = if row.status == "running" || row.status == "pausing" {
        "queued".to_owned()
    } else {
        row.status
    };
    Job {
        id: row.id,
        backend: row.backend,
        host_id: row.host_id,
        direction: row.direction,
        name: row.name,
        local_path: row.local_path,
        remote_path: row.remote_path,
        conflict: row.conflict,
        status,
        transferred: row.transferred,
        total: row.total,
        error: row.error,
        started_at: row.started_at,
        finished_at: row.finished_at,
        created_at: row.created_at,
        data_path: row.data_path,
        data: None,
        control: Arc::new(Control::new()),
    }
}

fn lock_store() -> std::sync::MutexGuard<'static, Store> {
    store().lock().unwrap_or_else(|e| e.into_inner())
}

fn persist(job: &Job) {
    if let Ok(conn) = db::open_db() {
        let _ = db::save_transfer(&conn, &job.record());
    }
}

fn persist_all(jobs: &[Job]) {
    if let Ok(conn) = db::open_db() {
        for job in jobs {
            let _ = db::save_transfer(&conn, &job.record());
        }
    }
}

fn delete_row(id: &str) {
    if let Ok(conn) = db::open_db() {
        let _ = db::delete_transfer(&conn, id);
    }
}

fn remove_data_file(path: &str) {
    if !path.is_empty() {
        let _ = std::fs::remove_file(path);
    }
}

fn short_id(job: &Job) -> String {
    job.id.chars().take(8).collect()
}

/// Best-effort removal of a job's partial file (local and remote).
fn cleanup_partial(job: &Job) {
    remove_data_file(&job.data_path);
    if job.direction == "download" || (job.direction == "upload" && job.backend == "local") {
        let target = if job.direction == "download" {
            Path::new(&job.local_path)
        } else {
            Path::new(&job.remote_path)
        };
        if let Some(name) = target.file_name() {
            let parent = target.parent().unwrap_or_else(|| Path::new("."));
            let temp = parent.join(format!(
                ".{}.ferry-part-{}",
                name.to_string_lossy(),
                short_id(job)
            ));
            let _ = std::fs::remove_file(temp);
        }
    }
    if job.direction == "upload" && matches!(job.backend.as_str(), "sftp" | "ftp") {
        let temp = format!(
            "{}.ferry-part-{}",
            job.remote_path.trim_end_matches('/'),
            short_id(job)
        );
        let backend = job.backend.clone();
        let host_id = job.host_id.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                match backend.as_str() {
                    "sftp" => {
                        let _ = rt.block_on(crate::sftp::delete(host_id, temp));
                    }
                    "ftp" => {
                        let _ = rt.block_on(crate::ftp::delete(host_id, temp));
                    }
                    _ => {}
                }
            }
        });
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn conflict_or_default(value: &str) -> String {
    match value {
        "overwrite" | "skip" | "rename" => value.to_owned(),
        _ => "rename".to_owned(),
    }
}

fn base_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_owned()
}

fn join_remote(dir: &str, name: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn upload_dir(backend: &str, dir: &str) -> String {
    if backend == "local" && dir.trim().is_empty() {
        crate::local_fs::home_text().unwrap_or_default()
    } else {
        dir.to_owned()
    }
}

fn absolute_local_path(backend: &str, path: String) -> String {
    if backend == "local" && !Path::new(&path).is_absolute() {
        if let Ok(home) = crate::local_fs::home_text() {
            return PathBuf::from(home).join(path).to_string_lossy().into_owned();
        }
    }
    path
}

fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(url) = url::Url::parse(trimmed) {
        if url.scheme() == "file" {
            return url.to_file_path().ok();
        }
    }
    let path = PathBuf::from(trimmed);
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

/// The user's Downloads folder, where downloads land on platforms without a
/// save dialog (and when the caller passes no path).
pub fn default_download_root() -> Result<PathBuf, String> {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .ok();
    let root = match home {
        Some(home) => home.join("Downloads").join("Ferry"),
        None => paths::app_data_dir()?.join("Downloads"),
    };
    std::fs::create_dir_all(&root).map_err(|e| format!("无法创建下载目录: {e}"))?;
    Ok(root)
}

/// Returns an absolute download path for `name` in the default folder.
pub fn default_download_path(name: &str) -> Result<String, String> {
    let root = default_download_root()?;
    let safe = base_name(name);
    let path = unique_local_path(&root.join(&safe));
    Ok(path.to_string_lossy().into_owned())
}

pub(crate) fn unique_local_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned());
    for index in 1..10_000 {
        let name = match &ext {
            Some(ext) if !ext.is_empty() => format!("{stem} ({index}).{ext}"),
            _ => format!("{stem} ({index})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}", Uuid::new_v4().simple()))
}

fn unique_local_dir(path: &Path) -> PathBuf {
    unique_local_path(path)
}

/// Validates a path returned by a remote server before joining it to a local
/// download root. Rejects absolute paths, `..`, separators hidden inside a
/// name, NUL, and Windows device names.
fn safe_rel_path(rel: &str) -> Result<PathBuf, String> {
    if rel.trim().is_empty() {
        return Err("相对路径为空".to_owned());
    }
    let mut out = PathBuf::new();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("路径段无效：{part:?}"));
        }
        if part.contains('\\') || part.contains('\0') {
            return Err("路径包含非法字符".to_owned());
        }
        #[cfg(windows)]
        {
            if part.contains(':') || part.ends_with([' ', '.']) {
                return Err(format!("Windows 文件名无效：{part:?}"));
            }
            let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
            let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit());
            if reserved {
                return Err(format!("Windows 保留文件名：{part:?}"));
            }
        }
        out.push(part);
    }
    Ok(out)
}

fn walk_local(root: &Path, prefix: &Path, out: &mut Vec<(PathBuf, String, u64)>) -> Result<(), String> {
    walk_local_inner(root, prefix, out, 0)
}

fn walk_local_inner(
    root: &Path,
    prefix: &Path,
    out: &mut Vec<(PathBuf, String, u64)>,
    depth: usize,
) -> Result<(), String> {
    if depth > 64 {
        return Err("目录嵌套超过 64 层，已停止展开".to_owned());
    }
    let entries = std::fs::read_dir(root).map_err(|e| format!("读取目录 {} 失败: {e}", root.display()))?;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        // Use the entry's own type so symlinks are never followed (a symlink
        // loop would otherwise recurse forever or copy files outside the tree).
        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let rel = if prefix.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            prefix.join(&name)
        };
        if file_type.is_dir() {
            walk_local_inner(&entry.path(), &rel, out, depth + 1)?;
        } else if file_type.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push((entry.path(), rel.to_string_lossy().replace('\\', "/"), size));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn new_job(
    backend: &str,
    host_id: &str,
    direction: &str,
    name: String,
    local_path: String,
    remote_path: String,
    conflict: &str,
    total: u64,
) -> Job {
    Job {
        id: Uuid::new_v4().simple().to_string(),
        backend: backend.to_owned(),
        host_id: host_id.to_owned(),
        direction: direction.to_owned(),
        name,
        local_path,
        remote_path,
        conflict: conflict.to_owned(),
        status: "queued".to_owned(),
        transferred: 0,
        total,
        error: String::new(),
        started_at: 0,
        finished_at: 0,
        created_at: now_ms(),
        data_path: String::new(),
        data: None,
        control: Arc::new(Control::new()),
    }
}

fn add_jobs(mut jobs: Vec<Job>) -> Vec<JobView> {
    let views: Vec<JobView> = jobs.iter().map(Job::view).collect();
    persist_all(&jobs);
    {
        let mut store = lock_store();
        store.jobs.append(&mut jobs);
    }
    pump();
    views
}

/// Adds local files or folders (dropped / picked by native URI) as upload jobs.
pub fn enqueue_uris(payload: &str) -> Result<String, String> {
    let input: UrisPayload =
        serde_json::from_str(payload).map_err(|e| format!("传输参数格式错误: {e}"))?;
    if !matches!(input.backend.as_str(), "sftp" | "ftp" | "local") {
        return Err("未知的传输后端".to_owned());
    }
    if input.backend != "local" && input.host_id.trim().is_empty() {
        return Err("缺少主机".to_owned());
    }
    let conflict = conflict_or_default(&input.conflict);
    let remote_dir = upload_dir(&input.backend, &input.remote_dir);
    let mut jobs = Vec::new();
    for uri in &input.uris {
        let Some(path) = path_from_uri(uri) else {
            continue;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_owned());
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => return Err(format!("读取 {} 失败: {e}", path.display())),
        };
        if meta.is_dir() {
            let base_remote = if input.backend == "local" {
                PathBuf::from(&remote_dir).join(&name).to_string_lossy().into_owned()
            } else {
                join_remote(&remote_dir, &name)
            };
            let mut files = Vec::new();
            walk_local(&path, Path::new(""), &mut files)?;
            for (local, rel, size) in files {
                let remote = if input.backend == "local" {
                    PathBuf::from(&base_remote)
                        .join(rel.replace('/', std::path::MAIN_SEPARATOR_STR))
                        .to_string_lossy()
                        .into_owned()
                } else {
                    join_remote(&base_remote, &rel)
                };
                jobs.push(new_job(
                    &input.backend,
                    &input.host_id,
                    "upload",
                    base_name(&remote),
                    local.to_string_lossy().into_owned(),
                    absolute_local_path(&input.backend, remote),
                    &conflict,
                    size,
                ));
            }
        } else if meta.is_file() {
            let remote = if input.backend == "local" {
                PathBuf::from(&remote_dir).join(&name).to_string_lossy().into_owned()
            } else {
                join_remote(&remote_dir, &name)
            };
            jobs.push(new_job(
                &input.backend,
                &input.host_id,
                "upload",
                name,
                path.to_string_lossy().into_owned(),
                absolute_local_path(&input.backend, remote),
                &conflict,
                meta.len(),
            ));
        }
    }
    if jobs.is_empty() {
        return Err("没有可传输的文件".to_owned());
    }
    let count = jobs.len();
    let views = add_jobs(jobs);
    Ok(serde_json::json!({ "count": count, "jobs": views }).to_string())
}

fn data_dir() -> Result<PathBuf, String> {
    let dir = paths::app_data_dir()?.join("transfers");
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建传输数据目录: {e}"))?;
    Ok(dir)
}

/// Uploads in-memory bytes picked by the JS picker (web fallback).
pub fn enqueue_bytes(payload: &str) -> Result<String, String> {
    let input: BytesPayload =
        serde_json::from_str(payload).map_err(|e| format!("传输参数格式错误: {e}"))?;
    if !matches!(input.backend.as_str(), "sftp" | "ftp" | "local") {
        return Err("未知的传输后端".to_owned());
    }
    if input.backend != "local" && input.host_id.trim().is_empty() {
        return Err("缺少主机".to_owned());
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(input.data_base64.as_bytes())
        .map_err(|e| format!("文件内容解码失败: {e}"))?;
    if data.len() > MAX_BYTES_UPLOAD {
        return Err("FILE_TOO_LARGE:浏览器内上传的文件不能超过 64 MB，请使用“上传”按钮或直接拖入文件".to_owned());
    }
    let conflict = conflict_or_default(&input.conflict);
    let name = if input.name.trim().is_empty() {
        base_name(&input.remote_path)
    } else {
        input.name
    };
    let size = data.len() as u64;
    let mut job = new_job(
        &input.backend,
        &input.host_id,
        "upload",
        name,
        String::new(),
        absolute_local_path(&input.backend, input.remote_path),
        &conflict,
        size,
    );
    // Keep a copy on disk so the job can resume after a restart.
    let data_path = data_dir()?.join(format!("{}.bin", job.id));
    std::fs::write(&data_path, &data).map_err(|e| format!("保存待上传文件失败: {e}"))?;
    job.data_path = data_path.to_string_lossy().into_owned();
    job.data = Some(Arc::new(data));
    let views = add_jobs(vec![job]);
    Ok(serde_json::json!({ "count": 1, "jobs": views }).to_string())
}

/// Queues a download of a remote file or folder.
pub fn enqueue_download(payload: &str) -> Result<String, String> {
    let input: DownloadPayload =
        serde_json::from_str(payload).map_err(|e| format!("传输参数格式错误: {e}"))?;
    if !matches!(input.backend.as_str(), "sftp" | "ftp" | "local") {
        return Err("未知的传输后端".to_owned());
    }
    if input.backend != "local" && input.host_id.trim().is_empty() {
        return Err("缺少主机".to_owned());
    }
    if input.remote_path.trim().is_empty() {
        return Err("文件路径为空".to_owned());
    }
    let conflict = conflict_or_default(&input.conflict);
    let remote = input.remote_path.trim_end_matches('/').to_owned();
    let name = base_name(&remote);
    let is_dir = match input.backend.as_str() {
        "sftp" => crate::sftp_xfer::is_dir(&input.host_id, &remote)?,
        "ftp" => crate::ftp_xfer::is_dir(&input.host_id, &remote)?,
        _ => Path::new(&remote).is_dir(),
    };

    let chosen = if input.local_path.trim().is_empty() {
        default_download_path(&name)?
    } else {
        input.local_path
    };

    let mut jobs = Vec::new();
    if is_dir {
        let root = {
            let chosen = PathBuf::from(&chosen);
            if chosen.is_dir() {
                chosen
            } else {
                unique_local_dir(&chosen)
            }
        };
        std::fs::create_dir_all(&root).map_err(|e| format!("创建下载目录失败: {e}"))?;
        let files = match input.backend.as_str() {
            "sftp" => crate::sftp_xfer::expand_download(&input.host_id, &remote)?,
            "ftp" => crate::ftp_xfer::expand_download(&input.host_id, &remote)?,
            _ => {
                let mut out = Vec::new();
                walk_local(Path::new(&remote), Path::new(""), &mut out)?;
                out.into_iter()
                    .map(|(_, rel, size)| ExpandedFile { rel, size })
                    .collect()
            }
        };
        for file in files {
            let rel_path = safe_rel_path(&file.rel)
                .map_err(|e| format!("拒绝不安全的下载路径 {:?}：{e}", file.rel))?;
            let local = root.join(rel_path);
            jobs.push(new_job(
                &input.backend,
                &input.host_id,
                "download",
                base_name(&file.rel),
                local.to_string_lossy().into_owned(),
                join_remote(&remote, &file.rel),
                "overwrite",
                file.size,
            ));
        }
        if jobs.is_empty() {
            return Ok(serde_json::json!({ "count": 0, "jobs": [] }).to_string());
        }
    } else {
        let local = PathBuf::from(&chosen);
        let total = match input.backend.as_str() {
            "sftp" => crate::sftp_xfer::file_size(&input.host_id, &remote).unwrap_or(0),
            "ftp" => crate::ftp_xfer::file_size(&input.host_id, &remote).unwrap_or(0),
            _ => std::fs::metadata(&remote).map(|m| m.len()).unwrap_or(0),
        };
        jobs.push(new_job(
            &input.backend,
            &input.host_id,
            "download",
            name,
            local.to_string_lossy().into_owned(),
            remote,
            &conflict,
            total,
        ));
    }

    let count = jobs.len();
    let views = add_jobs(jobs);
    Ok(serde_json::json!({ "count": count, "jobs": views }).to_string())
}

pub fn list() -> String {
    pump();
    let store = lock_store();
    let views: Vec<JobView> = store.jobs.iter().map(Job::view).collect();
    serde_json::to_string(&views).unwrap_or_else(|_| "[]".to_owned())
}

pub fn cancel(id: &str) {
    let mut updated = None;
    {
        let mut store = lock_store();
        if let Some(job) = store.jobs.iter_mut().find(|j| j.id == id) {
            job.control.cancel();
            if matches!(job.status.as_str(), "queued" | "paused") {
                job.status = "cancelled".to_owned();
                job.finished_at = now_ms();
            }
            updated = Some(job.clone());
        }
    }
    if let Some(job) = updated {
        persist(&job);
    }
    pump();
}

/// Pauses a queued or running transfer; partial temp files are kept.
pub fn pause(id: &str) -> Result<(), String> {
    let mut updated = None;
    {
        let mut store = lock_store();
        let Some(job) = store.jobs.iter_mut().find(|j| j.id == id) else {
            return Err("传输任务不存在".to_owned());
        };
        match job.status.as_str() {
            "queued" => {
                job.status = "paused".to_owned();
                updated = Some(job.clone());
            }
            "running" => {
                job.control.pause();
            }
            _ => {}
        }
    }
    if let Some(job) = updated {
        persist(&job);
    }
    Ok(())
}

pub fn resume(id: &str) -> Result<(), String> {
    {
        let mut store = lock_store();
        let Some(job) = store.jobs.iter_mut().find(|j| j.id == id) else {
            return Err("传输任务不存在".to_owned());
        };
        if matches!(job.status.as_str(), "queued" | "running") {
            return Ok(());
        }
        job.control = Arc::new(Control::new());
        job.status = "queued".to_owned();
        job.transferred = 0;
        job.error.clear();
        job.started_at = 0;
        job.finished_at = 0;
        let updated = job.clone();
        persist(&updated);
    }
    pump();
    Ok(())
}

/// Retries a failed, cancelled or skipped transfer.
pub fn retry(id: &str) -> Result<(), String> {
    resume(id)
}

pub fn remove(id: &str) {
    let mut removed = None;
    {
        let mut store = lock_store();
        if let Some(job) = store.jobs.iter().find(|j| j.id == id) {
            if job.status == "running" {
                job.control.cancel();
                return;
            }
            removed = Some(job.clone());
        }
        store.jobs.retain(|j| j.id != id);
    }
    if let Some(job) = removed {
        delete_row(&job.id);
        if matches!(job.status.as_str(), "cancelled" | "error" | "paused") {
            cleanup_partial(&job);
        } else {
            remove_data_file(&job.data_path);
        }
    }
    pump();
}

pub fn clear_finished() {
    let mut data_files: Vec<Job> = Vec::new();
    {
        let mut store = lock_store();
        let finished: Vec<Job> = store
            .jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status.as_str(),
                    "done" | "skipped" | "error" | "cancelled"
                )
            })
            .cloned()
            .collect();
        for job in &finished {
            data_files.push(job.clone());
            delete_row(&job.id);
        }
        store.jobs.retain(|j| {
            !matches!(
                j.status.as_str(),
                "done" | "skipped" | "error" | "cancelled"
            )
        });
    }
    for job in data_files {
        if matches!(job.status.as_str(), "cancelled" | "error") {
            cleanup_partial(&job);
        } else {
            remove_data_file(&job.data_path);
        }
    }
}

pub fn speed_limit_kbps() -> u64 {
    store();
    SPEED_KBPS.load(Ordering::Relaxed)
}

pub fn set_speed_limit(kbps: u64) -> Result<(), String> {
    SPEED_KBPS.store(kbps, Ordering::Relaxed);
    if let Ok(conn) = db::open_db() {
        db::set_setting(&conn, SPEED_SETTING, &kbps.to_string())?;
    }
    Ok(())
}

/// Limits the whole queue to the configured rate. Called after each chunk.
pub fn throttle(bytes: u64) {
    let kbps = SPEED_KBPS.load(Ordering::Relaxed);
    if kbps == 0 || bytes == 0 {
        return;
    }
    let rate = (kbps.saturating_mul(1024)) as f64;
    if rate <= 0.0 {
        return;
    }
    let state = RATE_STATE.get_or_init(|| {
        Mutex::new(RateState {
            start: Instant::now(),
            bytes: 0,
        })
    });
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    guard.bytes = guard.bytes.saturating_add(bytes);
    for _ in 0..50 {
        let now = Instant::now();
        let elapsed = now.duration_since(guard.start).as_secs_f64();
        if elapsed > 2.0 {
            guard.start = now;
            guard.bytes = 0;
            break;
        }
        let allowed = (rate * elapsed.max(0.02)) as u64 + (rate * 0.02) as u64;
        if guard.bytes <= allowed {
            break;
        }
        let excess = guard.bytes.saturating_sub(allowed);
        let sleep = (excess as f64 / rate).clamp(0.01, 0.2);
        drop(guard);
        std::thread::sleep(Duration::from_secs_f64(sleep));
        guard = state.lock().unwrap_or_else(|e| e.into_inner());
    }
}

fn pump() {
    loop {
        let (job, data) = {
            let mut store = lock_store();
            if store.running >= MAX_CONCURRENT {
                return;
            }
            let Some(index) = store.jobs.iter().position(|j| j.status == "queued") else {
                return;
            };
            store.running += 1;
            let job = &mut store.jobs[index];
            job.status = "running".to_owned();
            job.started_at = now_ms();
            job.error.clear();
            job.finished_at = 0;
            let snapshot = job.clone();
            (snapshot, job.data.clone())
        };
        persist(&job);
        let id = job.id.clone();
        std::thread::Builder::new()
            .name(format!("ferry-xfer-{id}"))
            .spawn(move || {
                let outcome = run_job(&job, data);
                let updated = {
                    let mut store = lock_store();
                    let mut updated = None;
                    if let Some(entry) = store.jobs.iter_mut().find(|j| j.id == id) {
                        match outcome {
                            Ok(RunOutcome::Done(bytes)) => {
                                entry.status = "done".to_owned();
                                entry.transferred = bytes.max(entry.transferred);
                                if entry.total == 0 {
                                    entry.total = entry.transferred;
                                }
                            }
                            Ok(RunOutcome::Skipped) => {
                                entry.status = "skipped".to_owned();
                                entry.error = "目标已存在，已跳过".to_owned();
                            }
                            Err(err) if err == "CANCELLED" => {
                                entry.status = "cancelled".to_owned();
                            }
                            Err(err) if err == "PAUSED" => {
                                entry.status = "paused".to_owned();
                            }
                            Err(err) => {
                                entry.status = "error".to_owned();
                                entry.error = err;
                            }
                        }
                        entry.finished_at = now_ms();
                        updated = Some(entry.clone());
                    }
                    store.running = store.running.saturating_sub(1);
                    updated
                };
                if let Some(entry) = updated {
                    persist(&entry);
                    if matches!(entry.status.as_str(), "done" | "skipped") {
                        remove_data_file(&entry.data_path);
                    }
                }
                pump();
            })
            .ok();
    }
}

enum RunOutcome {
    Done(u64),
    Skipped,
}

fn report(id: &str, transferred: u64, total: u64) {
    let mut store = lock_store();
    if let Some(job) = store.jobs.iter_mut().find(|j| j.id == id) {
        job.transferred = transferred;
        if total > 0 {
            job.total = total;
        }
    }
}

fn run_job(job: &Job, data: Option<Arc<Vec<u8>>>) -> Result<RunOutcome, String> {
    let id = job.id.clone();
    let mut progress = |done: u64, total: u64| report(&id, done, total);
    let control = job.control.as_ref();
    let bytes = data.as_deref().map(|v| v.as_slice());
    let local: Option<&Path> = if !job.local_path.is_empty() {
        Some(Path::new(&job.local_path))
    } else if !job.data_path.is_empty() {
        Some(Path::new(&job.data_path))
    } else {
        None
    };
    let outcome = match (job.direction.as_str(), job.backend.as_str()) {
        ("upload", "sftp") => crate::sftp_xfer::upload(
            &job.id,
            &job.host_id,
            local,
            bytes,
            &job.remote_path,
            &job.conflict,
            control,
            &mut progress,
        ),
        ("upload", "ftp") => crate::ftp_xfer::upload(
            &job.id,
            &job.host_id,
            local,
            bytes,
            &job.remote_path,
            &job.conflict,
            control,
            &mut progress,
        ),
        ("upload", "local") => crate::local_xfer::upload(
            local,
            bytes,
            &job.id,
            &job.remote_path,
            &job.conflict,
            control,
            &mut progress,
        ),
        ("download", "sftp") => crate::sftp_xfer::download(
            &job.id,
            &job.host_id,
            &job.remote_path,
            &job.local_path,
            &job.conflict,
            control,
            &mut progress,
        ),
        ("download", "ftp") => crate::ftp_xfer::download(
            &job.id,
            &job.host_id,
            &job.remote_path,
            &job.local_path,
            &job.conflict,
            control,
            &mut progress,
        ),
        ("download", "local") => crate::local_xfer::download(
            &job.remote_path,
            &job.local_path,
            &job.id,
            &job.conflict,
            control,
            &mut progress,
        ),
        _ => return Err("不支持的传输方向".to_owned()),
    }?;
    Ok(match outcome {
        Outcome::Done(bytes) => RunOutcome::Done(bytes),
        Outcome::Skipped => RunOutcome::Skipped,
    })
}

/// Decides whether a partial temp file can be safely resumed against `total`.
/// Returns `(offset, already_complete)`. Oversized temp files (source shrunk
/// while paused) are never treated as complete and restart from 0.
pub(crate) fn resume_offset(part_len: u64, total: u64) -> (u64, bool) {
    if part_len == 0 || total == 0 || part_len > total {
        (0, false)
    } else if part_len == total {
        (total, true)
    } else {
        (part_len, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_offset_rejects_oversized_and_unknown_totals() {
        assert_eq!(resume_offset(0, 100), (0, false));
        assert_eq!(resume_offset(40, 100), (40, false));
        assert_eq!(resume_offset(100, 100), (100, true));
        assert_eq!(resume_offset(120, 100), (0, false));
        assert_eq!(resume_offset(40, 0), (0, false));
    }

    #[test]
    fn download_relative_paths_are_validated() {
        assert!(safe_rel_path("folder/file.txt").is_ok());
        for bad in ["", ".", "..", "../escape", "a/../../b", "/abs", "a//b", "a\\b", "a\0b"] {
            assert!(safe_rel_path(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[cfg(unix)]
    #[test]
    fn local_walk_skips_symlinks_and_avoids_cycles() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!(
            "ferry-walk-{}",
            Uuid::new_v4().simple()
        ));
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(root.join("top.txt"), b"top").unwrap();
        std::fs::write(sub.join("inner.txt"), b"inner").unwrap();
        let outside = root.parent().unwrap().join(format!(
            "ferry-outside-{}.txt",
            Uuid::new_v4().simple()
        ));
        std::fs::write(&outside, b"outside").unwrap();
        symlink(&root, sub.join("loop")).unwrap();
        symlink(&outside, root.join("outside-link.txt")).unwrap();

        let mut out = Vec::new();
        walk_local(&root, Path::new(""), &mut out).unwrap();
        let mut rels: Vec<String> = out.iter().map(|(_, rel, _)| rel.clone()).collect();
        rels.sort();
        assert_eq!(rels, vec!["sub/inner.txt".to_owned(), "top.txt".to_owned()]);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&outside);
    }
}
