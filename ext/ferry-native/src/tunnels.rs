//! SSH port forwarding: local (-L), remote (-R) and dynamic SOCKS5 (-D).
//!
//! Each running forward owns a dedicated thread with a current-thread tokio
//! runtime and a separate SSH connection (key/password auth; jump hosts are
//! honored when configured on the host).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

use crate::db::{self, HostSecret, PortForward};
use crate::ssh::{self, RemoteForwardMap};

static STATUS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static STOPPERS: OnceLock<Mutex<HashMap<String, oneshot::Sender<()>>>> = OnceLock::new();

fn statuses() -> &'static Mutex<HashMap<String, String>> {
    STATUS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stoppers() -> &'static Mutex<HashMap<String, oneshot::Sender<()>>> {
    STOPPERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_status(id: &str, status: &str) {
    if let Ok(mut map) = statuses().lock() {
        map.insert(id.to_owned(), status.to_owned());
    }
}

pub fn status(id: &str) -> String {
    statuses()
        .lock()
        .ok()
        .and_then(|map| map.get(id).cloned())
        .unwrap_or_else(|| "stopped".to_owned())
}

pub fn stop(id: &str) -> String {
    if let Ok(mut map) = stoppers().lock() {
        if let Some(tx) = map.remove(id) {
            let _ = tx.send(());
        }
    }
    set_status(id, "stopped");
    "stopped".to_owned()
}

pub fn start(id: &str) -> Result<String, String> {
    if status(id) == "running" {
        return Ok("running".to_owned());
    }
    let (forward, secret) = {
        let conn = db::open_db()?;
        let forward = db::get_port_forward(&conn, id)?;
        let secret = db::get_host_secret(&conn, &forward.host_id)?;
        (forward, secret)
    };
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    if let Ok(mut map) = stoppers().lock() {
        map.insert(id.to_owned(), stop_tx);
    }
    set_status(id, "starting");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let id_owned = id.to_owned();
    std::thread::Builder::new()
        .name("ferry-tunnel".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("无法启动端口转发运行时: {e}")));
                    set_status(&id_owned, "error");
                    return;
                }
            };
            let result = rt.block_on(async move {
                match forward.kind.as_str() {
                    "dynamic" => run_dynamic(forward, secret, stop_rx, Some(ready_tx)).await,
                    "remote" => run_remote(forward, secret, stop_rx, Some(ready_tx)).await,
                    _ => run_local(forward, secret, stop_rx, Some(ready_tx)).await,
                }
            });
            if let Err(e) = result {
                set_status(&id_owned, &format!("error: {e}"));
            } else {
                set_status(&id_owned, "stopped");
            }
            if let Ok(mut map) = stoppers().lock() {
                map.remove(&id_owned);
            }
        })
        .map_err(|e| {
            set_status(id, "error");
            format!("无法启动端口转发线程: {e}")
        })?;

    match ready_rx.recv_timeout(Duration::from_secs(25)) {
        Ok(Ok(())) => {
            set_status(id, "running");
            Ok("running".to_owned())
        }
        Ok(Err(e)) => {
            let _ = stop(id);
            set_status(id, &format!("error: {e}"));
            Err(e)
        }
        Err(_) => {
            let _ = stop(id);
            let msg = "启动端口转发超时".to_owned();
            set_status(id, &format!("error: {msg}"));
            Err(msg)
        }
    }
}

fn send_ready(
    ready: &Option<std::sync::mpsc::Sender<Result<(), String>>>,
    result: Result<(), String>,
) {
    if let Some(tx) = ready {
        let _ = tx.send(result);
    }
}

async fn run_local(
    forward: PortForward,
    secret: HostSecret,
    mut stop_rx: oneshot::Receiver<()>,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
) -> Result<(), String> {
    let conn = match ssh::connect_authenticated(&secret, "strict", None).await {
        Ok(c) => c,
        Err(e) => {
            send_ready(&ready, Err(e.clone()));
            return Err(e);
        }
    };
    let listener = match TcpListener::bind((forward.bind_host.as_str(), forward.bind_port)).await {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("监听 {}:{} 失败: {e}", forward.bind_host, forward.bind_port);
            send_ready(&ready, Err(msg.clone()));
            return Err(msg);
        }
    };
    let target_host = forward.target_host.clone().unwrap_or_default();
    let target_port = forward.target_port.unwrap_or(0) as u32;
    send_ready(&ready, Ok(()));

    loop {
        tokio::select! {
            _ = &mut stop_rx => return Ok(()),
            res = listener.accept() => {
                let Ok((mut tcp, _)) = res else { continue };
                match conn.handle.channel_open_direct_tcpip(target_host.clone(), target_port, "127.0.0.1", 0).await {
                    Ok(channel) => {
                        let mut stream = channel.into_stream();
                        tokio::spawn(async move {
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                        });
                    }
                    Err(_) => {
                        drop(tcp);
                    }
                }
            }
        }
    }
}

async fn run_dynamic(
    forward: PortForward,
    secret: HostSecret,
    mut stop_rx: oneshot::Receiver<()>,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
) -> Result<(), String> {
    let conn = match ssh::connect_authenticated(&secret, "strict", None).await {
        Ok(c) => c,
        Err(e) => {
            send_ready(&ready, Err(e.clone()));
            return Err(e);
        }
    };
    let listener = match TcpListener::bind((forward.bind_host.as_str(), forward.bind_port)).await {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("监听 {}:{} 失败: {e}", forward.bind_host, forward.bind_port);
            send_ready(&ready, Err(msg.clone()));
            return Err(msg);
        }
    };
    send_ready(&ready, Ok(()));

    let (request_tx, mut request_rx) = mpsc::unbounded_channel::<(String, u16, TcpStream)>();
    loop {
        tokio::select! {
            _ = &mut stop_rx => return Ok(()),
            res = listener.accept() => {
                let Ok((tcp, _)) = res else { continue };
                let tx = request_tx.clone();
                tokio::spawn(async move {
                    let _ = handle_socks5(tcp, tx).await;
                });
            }
            Some((host, port, mut tcp)) = request_rx.recv() => {
                match conn.handle.channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0).await {
                    Ok(channel) => {
                        let mut stream = channel.into_stream();
                        tokio::spawn(async move {
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                        });
                    }
                    Err(_) => {
                        drop(tcp);
                    }
                }
            }
        }
    }
}

async fn run_remote(
    forward: PortForward,
    secret: HostSecret,
    stop_rx: oneshot::Receiver<()>,
    ready: Option<std::sync::mpsc::Sender<Result<(), String>>>,
) -> Result<(), String> {
    let map: RemoteForwardMap = Arc::new(Mutex::new(HashMap::new()));
    let mut conn = match ssh::connect_authenticated_with_remote(&secret, "strict", None, Some(map.clone())).await {
        Ok(c) => c,
        Err(e) => {
            send_ready(&ready, Err(e.clone()));
            return Err(e);
        }
    };
    let allocated = match conn.handle.tcpip_forward(forward.bind_host.clone(), forward.bind_port as u32).await {
        Ok(p) => p,
        Err(e) => {
            let msg = format!("远端拒绝转发 {}:{}: {e}", forward.bind_host, forward.bind_port);
            send_ready(&ready, Err(msg.clone()));
            return Err(msg);
        }
    };
    let target_host = forward.target_host.clone().unwrap_or_else(|| "127.0.0.1".to_owned());
    let target_port = forward.target_port.unwrap_or(0);
    // tcpip_forward returns 0 when the requested port is nonzero; the
    // forwarded channel reports the requested port back.
    let bound_port = if allocated == 0 { forward.bind_port as u32 } else { allocated };
    if let Ok(mut map) = map.lock() {
        map.insert(bound_port, (target_host, target_port));
    }
    send_ready(&ready, Ok(()));

    let _ = stop_rx.await;
    let _ = conn
        .handle
        .cancel_tcpip_forward(forward.bind_host.clone(), bound_port)
        .await;
    Ok(())
}

async fn handle_socks5(
    mut tcp: TcpStream,
    tx: mpsc::UnboundedSender<(String, u16, TcpStream)>,
) -> std::io::Result<()> {
    let ver = tcp.read_u8().await?;
    if ver != 5 {
        return Ok(());
    }
    let n = tcp.read_u8().await?;
    let mut methods = vec![0u8; n as usize];
    tcp.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        tcp.write_all(&[5, 0xff]).await?;
        return Ok(());
    }
    tcp.write_all(&[5, 0]).await?;

    let mut head = [0u8; 4];
    tcp.read_exact(&mut head).await?;
    if head[0] != 5 || head[1] != 1 {
        tcp.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Ok(());
    }
    let host = match head[3] {
        1 => {
            let mut b = [0u8; 4];
            tcp.read_exact(&mut b).await?;
            Ipv4Addr::from(b).to_string()
        }
        3 => {
            let len = tcp.read_u8().await? as usize;
            let mut b = vec![0u8; len];
            tcp.read_exact(&mut b).await?;
            String::from_utf8_lossy(&b).into_owned()
        }
        4 => {
            let mut b = [0u8; 16];
            tcp.read_exact(&mut b).await?;
            Ipv6Addr::from(b).to_string()
        }
        _ => {
            tcp.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Ok(());
        }
    };
    let port = tcp.read_u16().await?;
    tcp.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    let _ = tx.send((host, port, tcp));
    Ok(())
}
