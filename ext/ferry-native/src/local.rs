//! Local desktop terminal backed by a real PTY.

use std::rc::Rc;

use nsh_core::prelude::*;
use tokio::sync::mpsc::UnboundedSender;

use crate::ssh::{OutEvent, SessionCmd, SessionEvents};

/// A local shell session in a PTY (desktop only). Obtain one with
/// `await LocalSession.connect(cols, rows, "")`.
#[class]
pub struct LocalSession {
    cmd: UnboundedSender<SessionCmd>,
    events: Rc<SessionEvents>,
}

#[class]
impl LocalSession {
    /// Starts the user's local shell. `shell` may be empty to pick the default
    /// (`$SHELL`, zsh, or `/bin/sh` on Unix; PowerShell on Windows).
    pub async fn connect(
        cols: u32,
        rows: u32,
        shell: String,
        terminal_id: f64,
    ) -> Result<LocalSession, String> {
        #[cfg(any(target_os = "ios", target_os = "android", target_arch = "wasm32"))]
        {
            let _ = (cols, rows, shell, terminal_id);
            Err("本机终端仅支持桌面端（macOS / Windows / Linux）".to_owned())
        }

        #[cfg(not(any(target_os = "ios", target_os = "android", target_arch = "wasm32")))]
        {
            desktop::connect(cols.max(2), rows.max(1), shell, terminal_id).await
        }
    }

    /// Sends user input (text and escape sequences) to the local shell.
    pub fn write(&self, data: String) {
        let _ = self.cmd.send(SessionCmd::Data(data.into_bytes()));
    }

    /// Tells the PTY its new size, in cells.
    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.cmd.send(SessionCmd::Resize(cols.max(2), rows.max(1)));
    }

    /// Ends the shell process.
    pub fn close(&self) {
        let _ = self.cmd.send(SessionCmd::Close);
    }

    /// Output for the terminal emulator (ANSI/VT bytes decoded as UTF-8).
    pub fn on_data(&self, listener: Callback<String>) {
        self.events.on_data(listener);
    }

    /// Current working directory reported by OSC 7.
    pub fn on_cwd(&self, listener: Callback<String>) {
        self.events.on_cwd(listener);
    }

    /// Window title reported by OSC 0 / OSC 2.
    pub fn on_title(&self, listener: Callback<String>) {
        self.events.on_title(listener);
    }

    /// Session ended. Payload is JSON: `{"code": number|null, "error": string|null}`.
    pub fn on_exit(&self, listener: Callback<String>) {
        self.events.on_exit(listener);
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android", target_arch = "wasm32")))]
mod desktop {
    use std::io::{Read, Write};

    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::ssh::OutputProcessor;

    pub(super) async fn connect(
        cols: u32,
        rows: u32,
        shell: String,
        terminal_id: f64,
    ) -> Result<LocalSession, String> {
        let (cmd_tx, cmd_rx) = unbounded_channel::<SessionCmd>();
        let (evt_tx, evt_rx) = unbounded_channel::<OutEvent>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();

        std::thread::Builder::new()
            .name("ferry-local".into())
            .spawn(move || run_worker(cols, rows, shell, cmd_rx, evt_tx, ready_tx))
            .map_err(|e| format!("无法启动本机终端线程: {e}"))?;

        let events = Rc::new(SessionEvents::default());
        let pump_events = events.clone();
        let attach = terminal_id.max(0.0) as u64;
        spawn(async move {
            let mut evt_rx: UnboundedReceiver<OutEvent> = evt_rx;
            while let Some(ev) = evt_rx.recv().await {
                match ev {
                    OutEvent::Data(chunk)
                        if attach != 0 && crate::terminal_ui::feed_terminal(attach, &chunk) => {}
                    other => pump_events.emit(other),
                }
            }
        });

        match ready_rx.await {
            Ok(Ok(())) => Ok(LocalSession {
                cmd: cmd_tx,
                events,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("本机终端线程意外退出".to_owned()),
        }
    }

    fn resolve_shell(requested: &str) -> String {
        let requested = requested.trim();
        if !requested.is_empty() {
            return requested.to_owned();
        }
        #[cfg(windows)]
        {
            "powershell.exe".to_owned()
        }
        #[cfg(not(windows))]
        {
            if let Ok(s) = std::env::var("SHELL") {
                if !s.trim().is_empty() {
                    return s;
                }
            }
            if std::path::Path::new("/bin/zsh").exists() {
                "/bin/zsh".to_owned()
            } else {
                "/bin/sh".to_owned()
            }
        }
    }

    fn run_worker(
        cols: u32,
        rows: u32,
        shell: String,
        mut cmd_rx: UnboundedReceiver<SessionCmd>,
        evt_tx: tokio::sync::mpsc::UnboundedSender<OutEvent>,
        ready_tx: tokio::sync::oneshot::Sender<Result<(), String>>,
    ) {
        let pty_system = native_pty_system();
        let pair = match pty_system.openpty(PtySize {
            rows: rows.min(u16::MAX as u32) as u16,
            cols: cols.min(u16::MAX as u32) as u16,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(p) => p,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("打开本机 PTY 失败: {e}")));
                return;
            }
        };

        let shell_path = resolve_shell(&shell);
        let mut cmd = CommandBuilder::new(&shell_path);
        cmd.env("TERM", "xterm-256color");
        #[cfg(not(windows))]
        cmd.env("COLORTERM", "truecolor");

        let mut child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("启动本机 shell 失败（{shell_path}）: {e}")));
                return;
            }
        };
        drop(pair.slave);

        let master = pair.master;
        let mut reader = match master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("读取本机 PTY 失败: {e}")));
                let _ = child.kill();
                return;
            }
        };
        let mut writer = match master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("写入本机 PTY 失败: {e}")));
                let _ = child.kill();
                return;
            }
        };

        let mut killer = child.clone_killer();
        let _ = ready_tx.send(Ok(()));

        // Reader thread: PTY bytes -> UTF-8 chunks and OSC events.
        let reader_evt = evt_tx.clone();
        let _ = std::thread::Builder::new()
            .name("ferry-local-reader".into())
            .spawn(move || {
                let mut processor = OutputProcessor::new();
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => processor.feed(&buf[..n], &reader_evt),
                        Err(_) => break,
                    }
                }
            });

        // Waiter thread: report the child's exit status.
        let wait_evt = evt_tx.clone();
        let _ = std::thread::Builder::new()
            .name("ferry-local-wait".into())
            .spawn(move || {
                let payload = match child.wait() {
                    Ok(status) => {
                        let code = status.exit_code();
                        let error = status.signal().map(|s| format!("进程被信号结束: {s}"));
                        serde_json::json!({ "code": code, "error": error }).to_string()
                    }
                    Err(e) => serde_json::json!({ "code": null, "error": format!("等待本机 shell 结束失败: {e}") }).to_string(),
                };
                let _ = wait_evt.send(OutEvent::Exit(payload));
            });

        // Command loop on this thread: writes, resizes, close.
        while let Some(cmd) = cmd_rx.blocking_recv() {
            match cmd {
                SessionCmd::Data(bytes) => {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                    let _ = writer.flush();
                }
                SessionCmd::Resize(cols, rows) => {
                    let _ = master.resize(PtySize {
                        rows: rows.min(u16::MAX as u32) as u16,
                        cols: cols.min(u16::MAX as u32) as u16,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
                SessionCmd::Close => {
                    let _ = killer.kill();
                    break;
                }
            }
        }
        drop(writer);
        let _ = killer.kill();
    }
}
