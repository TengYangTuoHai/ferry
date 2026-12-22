//! SSH terminal backend: russh client, session worker thread, byte bridge.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use nsh_core::prelude::*;
use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, load_secret_key};
use russh::{ChannelMsg, client::Handler};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::db::{self, HostSecret};

pub(crate) enum SessionCmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

pub(crate) enum OutEvent {
    Data(String),
    Cwd(String),
    Title(String),
    Exit(String),
    AuthPrompt(String),
}

#[derive(Default)]
pub(crate) struct SessionEvents {
    data_listeners: RefCell<Vec<Callback<String>>>,
    cwd_listeners: RefCell<Vec<Callback<String>>>,
    title_listeners: RefCell<Vec<Callback<String>>>,
    exit_listeners: RefCell<Vec<Callback<String>>>,
    pending_data: RefCell<Vec<String>>,
    pending_cwd: RefCell<Vec<String>>,
    pending_title: RefCell<Vec<String>>,
    pending_exit: RefCell<Option<String>>,
}

impl SessionEvents {
    pub(crate) fn emit(&self, event: OutEvent) {
        match event {
            OutEvent::Data(s) => {
                let listeners = self.data_listeners.borrow();
                if listeners.is_empty() {
                    let mut pending = self.pending_data.borrow_mut();
                    if pending.len() < 512 {
                        pending.push(s);
                    }
                } else {
                    for l in listeners.iter() {
                        l.post(s.clone());
                    }
                }
            }
            OutEvent::Cwd(s) => {
                let listeners = self.cwd_listeners.borrow();
                if listeners.is_empty() {
                    let mut pending = self.pending_cwd.borrow_mut();
                    if pending.len() < 64 {
                        pending.push(s);
                    }
                } else {
                    for l in listeners.iter() {
                        l.post(s.clone());
                    }
                }
            }
            OutEvent::Title(s) => {
                let listeners = self.title_listeners.borrow();
                if listeners.is_empty() {
                    let mut pending = self.pending_title.borrow_mut();
                    if pending.len() < 64 {
                        pending.push(s);
                    }
                } else {
                    for l in listeners.iter() {
                        l.post(s.clone());
                    }
                }
            }
            OutEvent::AuthPrompt(_) => {}
            OutEvent::Exit(s) => {
                let listeners = self.exit_listeners.borrow();
                if listeners.is_empty() {
                    *self.pending_exit.borrow_mut() = Some(s);
                } else {
                    for l in listeners.iter() {
                        l.post(s.clone());
                    }
                }
            }
        }
    }

    pub(crate) fn on_data(&self, listener: Callback<String>) {
        let mut listeners = self.data_listeners.borrow_mut();
        if listeners.is_empty() {
            let pending: Vec<String> = self.pending_data.borrow_mut().drain(..).collect();
            for chunk in pending {
                listener.post(chunk);
            }
        }
        listeners.push(listener);
    }

    pub(crate) fn on_cwd(&self, listener: Callback<String>) {
        let mut listeners = self.cwd_listeners.borrow_mut();
        if listeners.is_empty() {
            let pending: Vec<String> = self.pending_cwd.borrow_mut().drain(..).collect();
            for chunk in pending {
                listener.post(chunk);
            }
        }
        listeners.push(listener);
    }

    pub(crate) fn on_title(&self, listener: Callback<String>) {
        let mut listeners = self.title_listeners.borrow_mut();
        if listeners.is_empty() {
            let pending: Vec<String> = self.pending_title.borrow_mut().drain(..).collect();
            for chunk in pending {
                listener.post(chunk);
            }
        }
        listeners.push(listener);
    }

    pub(crate) fn on_exit(&self, listener: Callback<String>) {
        let mut listeners = self.exit_listeners.borrow_mut();
        if listeners.is_empty() {
            if let Some(pending) = self.pending_exit.borrow_mut().take() {
                listener.post(pending);
            }
        }
        listeners.push(listener);
    }
}

enum BrokerCmd {
    Open {
        secret: HostSecret,
        cols: u32,
        rows: u32,
        trust: String,
        evt_tx: UnboundedSender<OutEvent>,
        ready: tokio::sync::oneshot::Sender<Result<UnboundedSender<SessionCmd>, String>>,
    },
}

static BROKERS: OnceLock<Mutex<HashMap<String, UnboundedSender<BrokerCmd>>>> = OnceLock::new();

fn same_secret(a: &HostSecret, b: &HostSecret) -> bool {
    a.host == b.host
        && a.port == b.port
        && a.username == b.username
        && a.auth_method == b.auth_method
        && a.password == b.password
        && a.key_path == b.key_path
        && a.passphrase == b.passphrase
        && a.jump_ids == b.jump_ids
}

fn broker_for(host_id: &str) -> Option<UnboundedSender<BrokerCmd>> {
    let brokers = BROKERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = brokers.lock().ok()?;
    if let Some(tx) = map.get(host_id) {
        if !tx.is_closed() {
            return Some(tx.clone());
        }
    }
    let (tx, rx) = unbounded_channel::<BrokerCmd>();
    let host = host_id.to_owned();
    std::thread::Builder::new()
        .name(format!("ferry-ssh-broker-{host}"))
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(_) => return,
            };
            rt.block_on(broker_loop(rx));
        })
        .ok()?;
    map.insert(host_id.to_owned(), tx.clone());
    Some(tx)
}

/// Drops a host's shared connection after its settings change.
pub(crate) fn invalidate_shared(host_id: &str) {
    if let Some(brokers) = BROKERS.get() {
        if let Ok(mut map) = brokers.lock() {
            map.remove(host_id);
        }
    }
}

async fn broker_loop(mut rx: UnboundedReceiver<BrokerCmd>) {
    let mut cached: Option<(HostSecret, SshConnection)> = None;
    while let Some(cmd) = rx.recv().await {
        let BrokerCmd::Open {
            secret,
            cols,
            rows,
            trust,
            evt_tx,
            ready,
        } = cmd;
        let mut ready = Some(ready);
        let mut opened = None;
        for attempt in 0..2 {
            let reusable = cached
                .as_ref()
                .is_some_and(|(old, _)| same_secret(old, &secret));
            if !reusable {
                cached = None;
                match connect_authenticated(&secret, &trust, Some(&evt_tx)).await {
                    Ok(connection) => cached = Some((secret.clone(), connection)),
                    Err(e) => {
                        if attempt == 1 {
                            if let Some(tx) = ready.take() {
                                let _ = tx.send(Err(e));
                            }
                        }
                        continue;
                    }
                }
            }
            let Some((_, connection)) = cached.as_ref() else {
                continue;
            };
            let result = async {
                let channel = connection
                    .handle
                    .channel_open_session()
                    .await
                    .map_err(|e| format!("打开 SSH 会话失败: {e}"))?;
                channel
                    .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
                    .await
                    .map_err(|e| format!("请求 PTY 失败: {e}"))?;
                channel
                    .request_shell(true)
                    .await
                    .map_err(|e| format!("启动 shell 失败: {e}"))?;
                let (cmd_tx, cmd_rx) = unbounded_channel::<SessionCmd>();
                tokio::spawn(run_loop(channel, cmd_rx, evt_tx.clone()));
                Ok::<_, String>(cmd_tx)
            }
            .await;
            match result {
                Ok(tx) => {
                    opened = Some(tx);
                    break;
                }
                Err(e) => {
                    cached = None;
                    if attempt == 1 {
                        if let Some(tx) = ready.take() {
                            let _ = tx.send(Err(e));
                        }
                    }
                }
            }
        }
        if let Some(tx) = opened {
            if let Some(ready) = ready.take() {
                let _ = ready.send(Ok(tx));
            }
        }
    }
}

/// A connected SSH terminal session. Obtain one with `await SshSession.connect(...)`.
#[class]
pub struct SshSession {
    cmd: UnboundedSender<SessionCmd>,
    events: Rc<SessionEvents>,
}

#[class]
impl SshSession {
    /// Opens an SSH connection, starts a PTY shell and resolves once the shell is ready.
    /// `trust` is `"strict"`, `"once"` (accept a changed host key for this connection)
    /// or `"update"` (accept and save the changed host key).
    pub async fn connect(
        host_id: String,
        cols: u32,
        rows: u32,
        trust: String,
        terminal_id: f64,
    ) -> Result<SshSession, String> {
        let secret = {
            let conn = db::open_db()?;
            db::get_host_secret(&conn, &host_id)?
        };
        let cols = cols.max(2);
        let rows = rows.max(1);

        let (evt_tx, evt_rx) = unbounded_channel::<OutEvent>();
        let (ready_tx, ready_rx) =
            tokio::sync::oneshot::channel::<Result<UnboundedSender<SessionCmd>, String>>();
        let broker = broker_for(&host_id)
            .ok_or_else(|| "无法启动共享 SSH 连接线程".to_owned())?;
        broker
            .send(BrokerCmd::Open {
                secret,
                cols,
                rows,
                trust,
                evt_tx,
                ready: ready_tx,
            })
            .map_err(|_| "共享 SSH 连接已关闭".to_owned())?;

        let events = Rc::new(SessionEvents::default());
        let pump_events = events.clone();
        let attach = terminal_id.max(0.0) as u64;
        spawn(async move {
            let mut evt_rx: UnboundedReceiver<OutEvent> = evt_rx;
            while let Some(ev) = evt_rx.recv().await {
                match ev {
                    OutEvent::Data(chunk)
                        if attach != 0 && crate::terminal_ui::feed_terminal(attach, &chunk) => {}
                    OutEvent::AuthPrompt(payload) => {
                        let _ = crate::auth::emit_prompt(payload);
                    }
                    other => pump_events.emit(other),
                }
            }
        });

        match ready_rx.await {
            Ok(Ok(cmd)) => Ok(SshSession { cmd, events }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("共享 SSH 连接线程意外退出".to_owned()),
        }
    }

    /// Sends user input (text and escape sequences) to the remote shell.
    pub fn write(&self, data: String) {
        let _ = self.cmd.send(SessionCmd::Data(data.into_bytes()));
    }

    /// Tells the remote PTY its new size, in cells.
    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.cmd.send(SessionCmd::Resize(cols.max(2), rows.max(1)));
    }

    /// Ends the shell and closes the SSH channel.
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

pub(crate) type RemoteForwardMap = Arc<Mutex<HashMap<u32, (String, u16)>>>;

pub(crate) struct ClientHandler {
    host: String,
    port: u16,
    trust: String,
    db: Arc<Mutex<rusqlite::Connection>>,
    mismatch: Arc<Mutex<Option<String>>>,
    remote_forwards: RemoteForwardMap,
}

impl Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKey,
    ) -> Result<bool, Self::Error> {
        let pk = server_public_key;
        let fingerprint = pk.fingerprint(HashAlg::Sha256).to_string();
        let key_type = pk.algorithm().to_string();
        let public_key = pk.to_openssh().unwrap_or_default();
        let check = {
            let conn = match self.db.lock() {
                Ok(c) => c,
                Err(_) => return Ok(false),
            };
            db::host_key_check(
                &conn,
                &self.host,
                self.port,
                &key_type,
                &public_key,
                &fingerprint,
                &self.trust,
            )
        };
        match check {
            Ok(()) => Ok(true),
            Err(e) => {
                if let Some(info) = e.strip_prefix("HOST_KEY_CHANGED:") {
                    if let Ok(mut slot) = self.mismatch.lock() {
                        *slot = Some(info.to_owned());
                    }
                }
                Ok(false)
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<russh::client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self
            .remote_forwards
            .lock()
            .ok()
            .and_then(|map| map.get(&connected_port).cloned());
        if let Some((host, port)) = target {
            tokio::spawn(async move {
                match tokio::net::TcpStream::connect((host.as_str(), port)).await {
                    Ok(mut tcp) => {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    }
                    Err(_) => {
                        let _ = channel.close().await;
                    }
                }
            });
        } else {
            let _ = channel.close().await;
        }
        Ok(())
    }
}

type Channel = russh::Channel<russh::client::Msg>;

/// A live SSH connection: the final hop's handle, plus the handles of every
/// jump host that must stay open while the final session runs.
pub(crate) struct SshConnection {
    pub(crate) handle: client::Handle<ClientHandler>,
    _jumps: Vec<client::Handle<ClientHandler>>,
}

async fn connect_over<S>(
    secret: &HostSecret,
    trust: &str,
    evt_tx: Option<&UnboundedSender<OutEvent>>,
    config: Arc<client::Config>,
    stream: S,
    remote_forwards: &RemoteForwardMap,
) -> Result<client::Handle<ClientHandler>, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let conn = db::open_db()?;
    let mismatch: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handler = ClientHandler {
        host: secret.host.clone(),
        port: secret.port,
        trust: trust.to_owned(),
        db: Arc::new(Mutex::new(conn)),
        mismatch: mismatch.clone(),
        remote_forwards: remote_forwards.clone(),
    };
    let connect = client::connect_stream(config, stream, handler);
    let mut handle = match tokio::time::timeout(Duration::from_secs(15), connect).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            if let Ok(m) = mismatch.lock() {
                if let Some(info) = m.as_ref() {
                    return Err(format!("HOST_KEY_CHANGED:{info}"));
                }
            }
            return Err(format!("连接 {}:{} 失败: {e}", secret.host, secret.port));
        }
        Err(_) => return Err(format!("连接 {}:{} 超时", secret.host, secret.port)),
    };
    let ok = authenticate_handle(&mut handle, secret, evt_tx).await?;
    if !ok {
        return Err("认证失败：请检查用户名、密码或私钥".to_owned());
    }
    Ok(handle)
}

type DynAgent = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>,
>;

async fn connect_agent() -> Result<DynAgent, String> {
    #[cfg(unix)]
    {
        return russh::keys::agent::client::AgentClient::connect_env()
            .await
            .map(|client| client.dynamic())
            .map_err(|e| format!("连接 SSH agent 失败（SSH_AUTH_SOCK）: {e}"));
    }
    #[cfg(windows)]
    {
        let pipe = r"\\.\pipe\openssh-ssh-agent";
        return russh::keys::agent::client::AgentClient::connect_named_pipe(pipe)
            .await
            .map(|client| client.dynamic())
            .map_err(|e| format!("连接 Windows OpenSSH agent 失败: {e}"));
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err("当前平台不支持 SSH agent".to_owned())
    }
}

async fn authenticate_agent(
    handle: &mut client::Handle<ClientHandler>,
    secret: &HostSecret,
) -> Result<bool, String> {
    let mut agent = connect_agent().await?;
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| format!("读取 SSH agent 身份失败: {e}"))?;
    if identities.is_empty() {
        return Err("SSH agent 中没有可用身份，请先 ssh-add".to_owned());
    }
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|e| format!("协商 RSA 签名算法失败: {e}"))?
        .flatten();
    let mut last_error = None;
    for key in identities {
        match handle
            .authenticate_publickey_with(secret.username.clone(), key, hash, &mut agent)
            .await
        {
            Ok(result) if result.success() => return Ok(true),
            Ok(_) => {}
            Err(e) => last_error = Some(e.to_string()),
        }
    }
    if let Some(error) = last_error {
        Err(format!("SSH agent 认证失败: {error}"))
    } else {
        Ok(false)
    }
}

async fn authenticate_handle(
    handle: &mut client::Handle<ClientHandler>,
    secret: &HostSecret,
    evt_tx: Option<&UnboundedSender<OutEvent>>,
) -> Result<bool, String> {
    let authenticated = match secret.auth_method.as_str() {
        "agent" => authenticate_agent(handle, secret).await?,
        "key" => {
            let key_path = secret
                .key_path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| "未指定私钥文件".to_owned())?;
            let key_path = expand_tilde(key_path);
            let key = load_secret_key(&key_path, secret.passphrase.as_deref())
                .map_err(|e| format!("读取私钥失败: {e}"))?;
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| format!("协商 RSA 签名算法失败: {e}"))?
                .flatten();
            let res = handle
                .authenticate_publickey(
                    secret.username.clone(),
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                )
                .await
                .map_err(|e| format!("公钥认证失败: {e}"))?;
            res.success()
        }
        _ => {
            // Try keyboard-interactive first when a prompt bridge is attached
            // (servers with 2FA/OTP often only offer this method). Fall back to
            // plain password auth when the server declines it.
            let mut ok = false;
            let mut tried_kbd = false;
            if let Some(tx) = evt_tx {
                tried_kbd = true;
                match keyboard_interactive(handle, &secret.username, tx).await {
                    Ok(true) => ok = true,
                    Ok(false) => {}
                    Err(e) => return Err(e),
                }
            }
            if !ok {
                let password = secret.password.clone().unwrap_or_default();
                let res = handle
                    .authenticate_password(secret.username.clone(), password)
                    .await
                    .map_err(|e| format!("密码认证失败: {e}"))?;
                ok = res.success();
            }
            let _ = tried_kbd;
            ok
        }
    };
    Ok(authenticated)
}

pub(crate) async fn connect_authenticated(
    secret: &HostSecret,
    trust: &str,
    evt_tx: Option<&UnboundedSender<OutEvent>>,
) -> Result<SshConnection, String> {
    connect_authenticated_with_remote(secret, trust, evt_tx, None).await
}

pub(crate) async fn connect_authenticated_with_remote(
    secret: &HostSecret,
    trust: &str,
    evt_tx: Option<&UnboundedSender<OutEvent>>,
    remote_forwards: Option<RemoteForwardMap>,
) -> Result<SshConnection, String> {
    let remote_map: RemoteForwardMap = remote_forwards
        .unwrap_or_else(|| Arc::new(Mutex::new(HashMap::new())));
    let config = Arc::new(client::Config {
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    });

    // Resolve jump hosts in order; each jump host's own jump_ids are ignored.
    let mut hops: Vec<HostSecret> = Vec::new();
    if !secret.jump_ids.is_empty() {
        let conn = db::open_db()?;
        let mut seen = std::collections::HashSet::new();
        for id in &secret.jump_ids {
            if id == "__self__" || !seen.insert(id.clone()) {
                continue;
            }
            if let Ok(jump) = db::get_host_secret(&conn, id) {
                hops.push(jump);
            }
            if hops.len() >= 8 {
                break;
            }
        }
    }
    hops.push(secret.clone());

    let mut jump_handles: Vec<client::Handle<ClientHandler>> = Vec::new();
    let mut current: Option<client::Handle<ClientHandler>> = None;

    for (index, hop) in hops.iter().enumerate() {
        // Only the final hop inherits the user's TOFU decision. A changed key
        // on a jump host must never be accepted silently just because the
        // user accepted a change on the target.
        let hop_trust = hop_trust(index, hops.len(), trust);
        let handle = if index == 0 {
            let stream = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::net::TcpStream::connect((hop.host.as_str(), hop.port)),
            )
            .await
            .map_err(|_| format!("连接 {}:{} 超时", hop.host, hop.port))?
            .map_err(|e| format!("连接 {}:{} 失败: {e}", hop.host, hop.port))?;
            connect_over(hop, hop_trust, evt_tx, config.clone(), stream, &remote_map).await?
        } else {
            let prev = current
                .as_ref()
                .ok_or_else(|| "跳板机状态异常".to_owned())?;
            let channel = tokio::time::timeout(
                Duration::from_secs(15),
                prev.channel_open_direct_tcpip(hop.host.clone(), hop.port as u32, "127.0.0.1", 0),
            )
            .await
            .map_err(|_| format!("通过跳板机连接 {}:{} 超时", hop.host, hop.port))?
            .map_err(|e| format!("跳板机转发到 {}:{} 失败: {e}", hop.host, hop.port))?;
            connect_over(hop, hop_trust, evt_tx, config.clone(), channel.into_stream(), &remote_map).await?
        };
        if let Some(prev) = current.replace(handle) {
            jump_handles.push(prev);
        }
    }

    let handle = current.ok_or_else(|| "没有可用的 SSH 连接".to_owned())?;
    Ok(SshConnection {
        handle,
        _jumps: jump_handles,
    })
}

/// Trust policy for hop `index` of `len`: only the final hop inherits the
/// caller's `once`/`update` decision; jump hosts always require their stored
/// key to match.
fn hop_trust(index: usize, len: usize, trust: &str) -> &str {
    if index + 1 >= len {
        trust
    } else {
        "strict"
    }
}

/// Runs the keyboard-interactive (2FA / OTP) authentication loop, asking the
/// UI for each server prompt.
async fn keyboard_interactive(
    handle: &mut client::Handle<ClientHandler>,
    username: &str,
    evt_tx: &UnboundedSender<OutEvent>,
) -> Result<bool, String> {
    use russh::client::KeyboardInteractiveAuthResponse as Resp;
    let mut reply = handle
        .authenticate_keyboard_interactive_start(username.to_owned(), None::<String>)
        .await
        .map_err(|e| format!("交互式认证失败: {e}"))?;
    loop {
        match reply {
            Resp::Success => return Ok(true),
            Resp::Failure { .. } => return Ok(false),
            Resp::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let id = crate::auth::next_id();
                let rx = crate::auth::register(id);
                let payload = serde_json::json!({
                    "id": id,
                    "name": name,
                    "instructions": instructions,
                    "prompts": prompts.iter().map(|p| serde_json::json!({
                        "prompt": p.prompt,
                        "echo": p.echo,
                    })).collect::<Vec<_>>(),
                })
                .to_string();
                let _ = evt_tx.send(OutEvent::AuthPrompt(payload));
                let mut answers = match tokio::time::timeout(Duration::from_secs(300), rx).await {
                    Ok(Ok(Some(values))) => values,
                    Ok(Ok(None)) | Ok(Err(_)) => return Err("已取消交互式认证".to_owned()),
                    Err(_) => {
                        crate::auth::finish(id, None);
                        return Err("交互式认证超时".to_owned());
                    }
                };
                answers.resize(prompts.len(), String::new());
                reply = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|e| format!("提交交互式认证响应失败: {e}"))?;
            }
        }
    }
}

async fn run_loop(
    channel: Channel,
    mut cmd_rx: UnboundedReceiver<SessionCmd>,
    evt_tx: UnboundedSender<OutEvent>,
) {
    let (mut read_half, write_half) = channel.split();
    let mut processor = OutputProcessor::new();
    let mut exit_code: Option<u32> = None;
    let mut end_error: Option<String> = None;

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(SessionCmd::Data(bytes)) => {
                        if let Err(e) = write_half.data(&bytes[..]).await {
                            end_error = Some(format!("写入 SSH 通道失败: {e}"));
                            break;
                        }
                    }
                    Some(SessionCmd::Resize(cols, rows)) => {
                        let _ = write_half.window_change(cols, rows, 0, 0).await;
                    }
                    Some(SessionCmd::Close) | None => {
                        let _ = write_half.eof().await;
                        let _ = write_half.close().await;
                        break;
                    }
                }
            }
            msg = read_half.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data }) => {
                        processor.feed(&data, &evt_tx);
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        processor.feed(&data, &evt_tx);
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(exit_status);
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
        }
    }

    let exit = serde_json::json!({ "code": exit_code, "error": end_error }).to_string();
    let _ = evt_tx.send(OutEvent::Exit(exit));
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    if path == "~" {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(path)
}

/// Turns raw PTY bytes into valid UTF-8 chunks and watches OSC 7 / OSC 0 / OSC 2.
pub(crate) struct OutputProcessor {
    pending: Vec<u8>,
    utf8: Vec<u8>,
}

impl OutputProcessor {
    pub(crate) fn new() -> Self {
        Self {
            pending: Vec::new(),
            utf8: Vec::new(),
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8], tx: &UnboundedSender<OutEvent>) {
        let mut pending = std::mem::take(&mut self.pending);
        pending.extend_from_slice(bytes);
        let mut start = 0usize;
        loop {
            let rest = &pending[start..];
            if rest.is_empty() {
                break;
            }
            match find_subslice(rest, b"\x1b]") {
                Some(i) => {
                    if i > 0 {
                        let text = decode_chunk(&mut self.utf8, &rest[..i]);
                        if !text.is_empty() {
                            let _ = tx.send(OutEvent::Data(text));
                        }
                    }
                    let after = &rest[i + 2..];
                    match find_osc_end(after) {
                        Some((body_len, term_len)) => {
                            let seq = &rest[i..i + 2 + body_len + term_len];
                            let body = &rest[i + 2..i + 2 + body_len];
                            let seq_text = String::from_utf8_lossy(seq).into_owned();
                            let _ = tx.send(OutEvent::Data(seq_text));
                            self.handle_osc(body, tx);
                            start += i + 2 + body_len + term_len;
                        }
                        None => {
                            start += i;
                            break;
                        }
                    }
                }
                None => {
                    // Keep a trailing ESC in case the next byte is ']'.
                    let cut = if rest.last() == Some(&0x1b) {
                        rest.len() - 1
                    } else {
                        rest.len()
                    };
                    if cut > 0 {
                        let text = decode_chunk(&mut self.utf8, &rest[..cut]);
                        if !text.is_empty() {
                            let _ = tx.send(OutEvent::Data(text));
                        }
                    }
                    start += cut;
                    break;
                }
            }
        }
        if start > 0 {
            pending.drain(..start);
        }
        self.pending = pending;
    }

    fn handle_osc(&self, body: &[u8], tx: &UnboundedSender<OutEvent>) {
        let s = String::from_utf8_lossy(body);
        if let Some(rest) = s.strip_prefix("7;") {
            if let Some(path) = parse_osc7_path(rest) {
                let _ = tx.send(OutEvent::Cwd(path));
            }
        } else if let Some(rest) = s.strip_prefix("0;").or_else(|| s.strip_prefix("2;")) {
            let _ = tx.send(OutEvent::Title(rest.to_owned()));
        }
    }

}

/// Decodes as much valid UTF-8 as possible, keeping an incomplete tail.
fn decode_chunk(utf8: &mut Vec<u8>, bytes: &[u8]) -> String {
    utf8.extend_from_slice(bytes);
    let mut out = String::new();
    loop {
        match std::str::from_utf8(utf8) {
            Ok(s) => {
                out.push_str(s);
                utf8.clear();
                break;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    out.push_str(&String::from_utf8_lossy(&utf8[..valid]));
                }
                match e.error_len() {
                    Some(bad) => {
                        out.push('\u{fffd}');
                        utf8.drain(..valid + bad);
                    }
                    None => {
                        if valid > 0 {
                            utf8.drain(..valid);
                        }
                        break;
                    }
                }
            }
        }
    }
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Returns (body length, terminator length) for an OSC body after `ESC ]`.
fn find_osc_end(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x07 {
            return Some((i, 1));
        }
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
            return Some((i, 2));
        }
        i += 1;
    }
    None
}

fn parse_osc7_path(rest: &str) -> Option<String> {
    let after_scheme = rest.strip_prefix("file://")?;
    let slash = after_scheme.find('/')?;
    let encoded = &after_scheme[slash..];
    Some(percent_decode(encoded))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::hop_trust;

    #[test]
    fn only_the_final_hop_inherits_trust() {
        assert_eq!(hop_trust(0, 1, "update"), "update");
        assert_eq!(hop_trust(0, 3, "update"), "strict");
        assert_eq!(hop_trust(1, 3, "once"), "strict");
        assert_eq!(hop_trust(2, 3, "once"), "once");
        assert_eq!(hop_trust(2, 3, "strict"), "strict");
    }
}
