//! Ferry native core (Phase 0): hosts, SSH terminal sessions and SFTP files.
//! TSX imports these from `ferry-native`.

mod auth;
mod crypto;
mod db;
mod ftp;
mod ftp_xfer;
mod local;
mod local_fs;
mod local_xfer;
mod paths;
mod sftp;
mod sftp_xfer;
mod ssh_config;
mod ssh;
mod sync;
mod terminal_ui;
mod text_file;
mod transfers;
mod tunnels;
mod vault;
mod webdav;

use nsh_core::prelude::*;

fn blocked_tunnel_stop(id: &str) {
    let _ = tunnels::stop(id);
}

pub use local::LocalSession;
pub use ssh::SshSession;
pub use terminal_ui::{FerryTerminal, FerryTerminalApi, FerryTerminalEvent, FerryTerminalProps};

#[native_module("ferry-native")]
fn native(registry: &mut Registry) {
    registry
        .module::<Ferry>()
        .register::<FerryTerminal>()
        .class::<SshSession>()
        .class::<LocalSession>();
}

/// Host vault and remote file operations.
#[module]
pub struct Ferry;

#[module]
impl Ferry {
    /// Lists saved hosts as a JSON array (no secrets).
    pub async fn list_hosts() -> Result<String, String> {
        blocking(move || {
            let conn = db::open_db()?;
            let hosts = db::list_hosts(&conn)?;
            serde_json::to_string(&hosts).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Lists trusted host keys (`known_hosts`) as JSON, including fingerprints.
    pub async fn list_known_hosts() -> Result<String, String> {
        blocking(move || {
            let conn = db::open_db()?;
            let list = db::list_known_hosts(&conn)?;
            serde_json::to_string(&list).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Removes a trusted host key so the next connection performs TOFU again.
    pub async fn delete_known_host(host: String, port: f64) -> Result<(), String> {
        let port = port.max(0.0).min(65535.0) as u16;
        blocking(move || {
            let conn = db::open_db()?;
            db::delete_known_host(&conn, &host, port)
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Reads the current `app_settings` value for `key`, or an empty string.
    pub async fn get_setting(key: String) -> Result<String, String> {
        blocking(move || {
            let conn = db::open_db()?;
            Ok::<_, String>(db::get_setting(&conn, &key)?.unwrap_or_default())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Stores an `app_settings` value (empty removes it).
    pub async fn set_setting(key: String, value: String) -> Result<(), String> {
        blocking(move || {
            let conn = db::open_db()?;
            if value.is_empty() {
                conn.execute("DELETE FROM app_settings WHERE key = ?1", [&key])
                    .map_err(|e| format!("删除设置失败: {e}"))?;
                Ok(())
            } else {
                db::set_setting(&conn, &key, &value)
            }
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Creates or updates a host from a JSON payload and returns the saved view.
    pub async fn save_host(host_json: String) -> Result<String, String> {
        blocking(move || {
            let input: db::HostInput =
                serde_json::from_str(&host_json).map_err(|e| format!("主机数据格式错误: {e}"))?;
            let conn = db::open_db()?;
            let host = db::save_host(&conn, input)?;
            sftp::invalidate(&host.id);
            ssh::invalidate_shared(&host.id);
            serde_json::to_string(&host).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Marks a host as recently used (local only).
    pub async fn touch_host(id: String) -> Result<(), String> {
        blocking(move || {
            let conn = db::open_db()?;
            db::touch_host(&conn, &id)
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Sets a host's favorite flag.
    pub async fn set_host_favorite(id: String, favorite: bool) -> Result<(), String> {
        blocking(move || {
            let conn = db::open_db()?;
            db::set_host_favorite(&conn, &id, favorite)
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Deletes a host by id and stops any running port forwards attached to it.
    pub async fn delete_host(id: String) -> Result<(), String> {
        blocking(move || {
            let conn = db::open_db()?;
            let forwards = db::list_port_forwards(&conn, &id).unwrap_or_default();
            for pf in forwards {
                blocked_tunnel_stop(&pf.id);
            }
            db::delete_host(&conn, &id)?;
            sftp::invalidate(&id);
            ssh::invalidate_shared(&id);
            Ok(())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Lists a remote directory over SFTP; returns `{path, entries}` JSON.
    pub async fn sftp_list(host_id: String, path: String) -> Result<String, String> {
        sftp::list(host_id, path).await
    }

    /// Reads a remote text file for the editor (UTF-8/UTF-16/GBK); returns text and encoding metadata.
    pub async fn sftp_read(host_id: String, path: String) -> Result<String, String> {
        sftp::read(host_id, path).await
    }

    /// Saves a remote text file with the requested encoding/line endings.
    pub async fn sftp_write(
        host_id: String,
        path: String,
        content: String,
        expected_mtime: Option<u32>,
        expected_size: Option<u64>,
        options_json: Option<String>,
    ) -> Result<String, String> {
        sftp::write(host_id, path, content, expected_mtime, expected_size, options_json).await
    }

    /// Creates a remote directory.
    pub async fn sftp_mkdir(host_id: String, path: String) -> Result<(), String> {
        sftp::mkdir(host_id, path).await
    }

    /// Deletes a remote file or empty directory.
    pub async fn sftp_delete(host_id: String, path: String) -> Result<(), String> {
        sftp::delete(host_id, path).await
    }
    /// Registers the handler called when an SSH connection needs
    /// keyboard-interactive input (2FA / OTP). Payload is JSON:
    /// `{ id, name, instructions, prompts: [{ prompt, echo }] }`.
    pub fn on_auth_prompt(#[args(payload)] listener: Callback<String>, _cx: &mut ModuleCx) {
        auth::set_handler(listener);
    }

    /// Submits answers (JSON array of strings) for prompt request `id`.
    pub fn respond_auth(id: f64, responses_json: String) {
        let responses: Vec<String> = serde_json::from_str(&responses_json).unwrap_or_default();
        auth::finish(id.max(0.0) as u64, Some(responses));
    }

    /// Cancels a pending keyboard-interactive prompt request.
    pub fn cancel_auth(id: f64) {
        auth::finish(id.max(0.0) as u64, None);
    }

    /// Lists an FTP/FTPS directory; returns `{path, entries}` JSON.
    pub async fn ftp_list(host_id: String, path: String) -> Result<String, String> {
        ftp::list(host_id, path).await
    }

    /// Reads an FTP/FTPS text file (UTF-8/UTF-16/GBK) with encoding metadata.
    pub async fn ftp_read(host_id: String, path: String) -> Result<String, String> {
        ftp::read(host_id, path).await
    }

    /// Saves an FTP/FTPS text file with conflict detection and encoding options.
    pub async fn ftp_write(
        host_id: String,
        path: String,
        content: String,
        expected_mtime: Option<u32>,
        expected_size: Option<u64>,
        options_json: Option<String>,
    ) -> Result<String, String> {
        ftp::write(host_id, path, content, expected_mtime, expected_size, options_json).await
    }

    /// Creates an FTP/FTPS directory.
    pub async fn ftp_mkdir(host_id: String, path: String) -> Result<(), String> {
        ftp::mkdir(host_id, path).await
    }

    /// Deletes an FTP/FTPS file or empty directory.
    pub async fn ftp_delete(host_id: String, path: String) -> Result<(), String> {
        ftp::delete(host_id, path).await
    }

    /// Lists saved port forwards for a host as JSON.
    pub async fn list_port_forwards(host_id: String) -> Result<String, String> {
        blocking(move || {
            let conn = db::open_db()?;
            let list = db::list_port_forwards(&conn, &host_id)?;
            serde_json::to_string(&list).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Creates or updates a port forward from JSON and returns the saved row.
    /// Editing an existing forward stops its running tunnel so stale config
    /// cannot keep listening.
    pub async fn save_port_forward(forward_json: String) -> Result<String, String> {
        blocking(move || {
            let input: db::PortForwardInput =
                serde_json::from_str(&forward_json).map_err(|e| format!("转发配置格式错误: {e}"))?;
            let conn = db::open_db()?;
            let editing_id = input.id.clone().filter(|s| !s.trim().is_empty());
            let saved = db::save_port_forward(&conn, input)?;
            if let Some(id) = editing_id {
                blocked_tunnel_stop(&id);
            }
            serde_json::to_string(&saved).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Stops (if running) and deletes a port forward.
    pub async fn delete_port_forward(id: String) -> Result<(), String> {
        blocked_tunnel_stop(&id);
        blocking(move || {
            let conn = db::open_db()?;
            db::delete_port_forward(&conn, &id)
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Starts a configured port forward; resolves with `"running"` or an error.
    pub async fn start_tunnel(id: String) -> Result<String, String> {
        blocking(move || tunnels::start(&id))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Stops a running port forward.
    pub async fn stop_tunnel(id: String) -> Result<String, String> {
        blocking(move || Ok::<_, String>(tunnels::stop(&id)))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Current status of a port forward (`stopped`, `starting`, `running`, `error: ...`).
    pub async fn tunnel_status(id: String) -> Result<String, String> {
        blocking(move || Ok::<_, String>(tunnels::status(&id)))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Returns local sync configuration status as JSON (never secrets).
    pub async fn sync_status() -> Result<String, String> {
        blocking(move || sync::status_json())
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Initializes (mode `"create"`) or joins (mode `"join"`) an encrypted
    /// WebDAV vault, then runs a first sync. Payload JSON:
    /// `{ url, username, password, passphrase, vaultId?, mode }`.
    pub async fn sync_setup(payload_json: String) -> Result<String, String> {
        blocking(move || sync::setup(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Whether local records changed since the last pushed segment.
    pub async fn sync_pending() -> Result<bool, String> {
        blocking(sync::pending)
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Runs a WebDAV sync now (pull other devices' segments, push local state).
    pub async fn sync_now() -> Result<String, String> {
        blocking(move || sync::sync_now())
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Clears local sync configuration (remote data is untouched).
    pub async fn sync_reset() -> Result<String, String> {
        blocking(move || sync::reset_local())
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Verifies WebDAV basics (PROPFIND / MKCOL / PUT / GET / MOVE / DELETE)
    /// against `url` and returns a JSON summary.
    pub async fn webdav_probe(url: String, username: String, password: String) -> Result<String, String> {
        blocking(move || webdav::probe(&url, &username, &password))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Lists a local directory; returns `{path, entries}` JSON.
    pub async fn local_list(path: String) -> Result<String, String> {
        blocking(move || local_fs::list(path))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Reads a local text file (UTF-8/UTF-16/GBK) with encoding metadata.
    pub async fn local_read(path: String) -> Result<String, String> {
        blocking(move || local_fs::read(path))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Saves a local text file with conflict detection and encoding options.
    pub async fn local_write(
        path: String,
        content: String,
        expected_mtime: Option<u32>,
        expected_size: Option<u64>,
        options_json: Option<String>,
    ) -> Result<String, String> {
        blocking(move || local_fs::write(path, content, expected_mtime, expected_size, options_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Creates a local directory.
    pub async fn local_mkdir(path: String) -> Result<(), String> {
        blocking(move || local_fs::mkdir(path))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Deletes a local file or empty directory.
    pub async fn local_delete(path: String) -> Result<(), String> {
        blocking(move || local_fs::delete(path))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Renames / moves a remote SFTP file or directory.
    pub async fn sftp_rename(host_id: String, from: String, to: String) -> Result<(), String> {
        sftp::rename(host_id, from, to).await
    }

    /// Changes SFTP permission bits (octal, e.g. 420 for 0644).
    pub async fn sftp_chmod(host_id: String, path: String, mode: f64) -> Result<(), String> {
        sftp::chmod(host_id, path, mode.max(0.0) as u32).await
    }

    /// Renames / moves an FTP or FTPS file or directory.
    pub async fn ftp_rename(host_id: String, from: String, to: String) -> Result<(), String> {
        ftp::rename(host_id, from, to).await
    }

    /// Changes FTP permissions with SITE CHMOD.
    pub async fn ftp_chmod(host_id: String, path: String, mode: f64) -> Result<(), String> {
        ftp::chmod(host_id, path, mode.max(0.0) as u32).await
    }

    /// Renames / moves a local file or directory.
    pub async fn local_rename(from: String, to: String) -> Result<(), String> {
        blocking(move || local_fs::rename(from, to))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Changes local permission bits on Unix.
    pub async fn local_chmod(path: String, mode: f64) -> Result<(), String> {
        blocking(move || local_fs::chmod(path, mode.max(0.0) as u32))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Previews hosts, forwards and known_hosts parsed from OpenSSH files.
    pub async fn ssh_import_preview(payload_json: String) -> Result<String, String> {
        blocking(move || ssh_config::preview(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Imports hosts, forwards and known_hosts from OpenSSH files.
    pub async fn ssh_import_apply(payload_json: String) -> Result<String, String> {
        blocking(move || ssh_config::apply(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Exports an encrypted `.ferryvault` file; returns its path and a
    /// generated recovery key.
    pub async fn vault_export(payload_json: String) -> Result<String, String> {
        blocking(move || vault::export(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Imports an encrypted `.ferryvault` file.
    pub async fn vault_import(payload_json: String) -> Result<String, String> {
        blocking(move || vault::import(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Shows the system's open dialog filtered to `.ferryvault` files.
    pub async fn pick_vault_file() -> Result<String, String> {
        let picked = nsh_core::element::pick_paths(
            nsh_core::file_dialog::OpenDialog::files()
                .filter(nsh_core::file_dialog::FileFilter::new(
                    "Ferry Vault",
                    ["ferryvault"],
                ))
                .multiple(false),
        )
        .await;
        match picked {
            Ok(Some(paths)) => Ok(paths
                .into_iter()
                .next()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()),
            Ok(None) => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    /// Shows the system's open dialog and returns the chosen paths as JSON
    /// (no size limit and no bytes through the JS bridge).
    pub async fn pick_upload_paths() -> Result<String, String> {
        let picked = nsh_core::element::pick_paths(
            nsh_core::file_dialog::OpenDialog::files_and_folders().multiple(true),
        )
        .await;
        match picked {
            Ok(Some(paths)) => {
                let list: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                serde_json::to_string(&list).map_err(|e| e.to_string())
            }
            Ok(None) => Ok("[]".to_owned()),
            Err(e) => Err(e),
        }
    }

    /// Enqueues uploads from dropped/picked local file URIs (folders expand).
    pub async fn transfer_enqueue_uris(payload_json: String) -> Result<String, String> {
        blocking(move || transfers::enqueue_uris(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Enqueues an upload of in-memory bytes (system picker).
    pub async fn transfer_enqueue_bytes(payload_json: String) -> Result<String, String> {
        blocking(move || transfers::enqueue_bytes(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Enqueues a download of one remote file or folder.
    pub async fn transfer_enqueue_download(payload_json: String) -> Result<String, String> {
        blocking(move || transfers::enqueue_download(&payload_json))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Returns the current transfer queue as JSON.
    pub async fn transfer_list() -> Result<String, String> {
        blocking(transfers::list)
            .await
            .map_err(|e| format!("后台任务失败: {e}"))
    }

    /// Cancels a queued or running transfer.
    pub async fn transfer_cancel(id: String) -> Result<(), String> {
        blocking(move || {
            transfers::cancel(&id);
            Ok::<_, String>(())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Retries a failed, cancelled or skipped transfer.
    pub async fn transfer_retry(id: String) -> Result<(), String> {
        blocking(move || transfers::retry(&id))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Pauses a queued or running transfer (partial temp files are kept).
    pub async fn transfer_pause(id: String) -> Result<(), String> {
        blocking(move || transfers::pause(&id))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Resumes a paused transfer.
    pub async fn transfer_resume(id: String) -> Result<(), String> {
        blocking(move || transfers::resume(&id))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Current global speed limit in KB/s (0: unlimited).
    pub async fn transfer_speed_limit() -> Result<f64, String> {
        let kbps = blocking(move || Ok::<_, String>(transfers::speed_limit_kbps()))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))??;
        Ok(kbps as f64)
    }

    /// Sets the global speed limit in KB/s (0: unlimited).
    pub async fn transfer_set_speed_limit(kbps: f64) -> Result<(), String> {
        blocking(move || transfers::set_speed_limit(kbps.max(0.0).min(1_000_000.0) as u64))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Removes a finished transfer from the queue.
    pub async fn transfer_remove(id: String) -> Result<(), String> {
        blocking(move || {
            transfers::remove(&id);
            Ok::<_, String>(())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// Removes done, skipped, failed and cancelled transfers.
    pub async fn transfer_clear_finished() -> Result<(), String> {
        blocking(move || {
            transfers::clear_finished();
            Ok::<_, String>(())
        })
        .await
        .map_err(|e| format!("后台任务失败: {e}"))?
    }

    /// A default path in the user's Downloads folder for fallback downloads.
    pub async fn default_download_path(name: String) -> Result<String, String> {
        blocking(move || transfers::default_download_path(&name))
            .await
            .map_err(|e| format!("后台任务失败: {e}"))?
    }
}

