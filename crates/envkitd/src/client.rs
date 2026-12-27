//! Client for the daemon socket, shared by the CLI and the Tauri shell.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use envkit_core::base::sync::Lock;

#[derive(Debug, Clone, serde::Serialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    /// A service that limits EnvKit's requests: ask again in this many seconds.
    #[serde(skip_serializing_if = "Option::is_none", rename = "retryInS")]
    pub retry_in_s: Option<u64>,
    /// It went to EnvKit's error telemetry.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reported: bool,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}
impl std::error::Error for RpcError {}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

/// One connection; requests are multiplexed by id, events go to `events`.
pub struct Client {
    tx: mpsc::Sender<String>,
    pending: Pending,
    next: AtomicU64,
}

impl Client {
    /// Connects; `events` receives pushed events if `subscribe()` is called.
    pub async fn connect(socket: &Path, events: Option<mpsc::Sender<Value>>) -> std::io::Result<Self> {
        #[cfg(unix)]
        let stream = tokio::net::UnixStream::connect(socket).await?;
        #[cfg(windows)]
        let stream = open_pipe(socket).await?;
        let (read, mut write) = tokio::io::split(stream);
        let (tx, mut rx) = mpsc::channel::<String>(1024);
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let p2 = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                match msg.get("method").and_then(Value::as_str) {
                    Some(m) if m == crate::EVENT => {
                        if let Some(ev) = &events {
                            let _ = ev.send(msg["params"].clone()).await;
                        }
                        continue;
                    }
                    // Another notification (an SSH attach connection's `ssh.data` / `ssh.event`):
                    // the whole message, so the receiver sees its method.
                    Some(_) => {
                        if let Some(ev) = &events {
                            let _ = ev.send(msg).await;
                        }
                        continue;
                    }
                    None => {}
                }
                let Some(id) = msg.get("id").and_then(Value::as_u64) else { continue };
                let Some(waiter) = p2.guard().remove(&id) else { continue };
                let res = if let Some(err) = msg.get("error") {
                    Err(RpcError {
                        code: err["data"]["code"].as_str().unwrap_or("RPC").to_string(),
                        message: err["message"].as_str().unwrap_or("error").to_string(),
                        retry_in_s: err["data"]["retryInS"].as_u64(),
                        reported: err["data"]["reported"] == true,
                    })
                } else {
                    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = waiter.send(res);
            }
            // Connection gone: fail everyone still waiting.
            for (_, w) in p2.guard().drain() {
                let _ = w.send(Err(RpcError { code: "DISCONNECTED".into(), message: "envkitd closed the connection".into(), retry_in_s: None, reported: false }));
            }
        });
        Ok(Self { tx, pending, next: AtomicU64::new(1) })
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.guard().insert(id, tx);
        let mut line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        let disconnected = || RpcError { code: "DISCONNECTED".into(), message: "envkitd is not running".into(), retry_in_s: None, reported: false };
        if self.tx.send(line).await.is_err() {
            self.pending.guard().remove(&id);
            return Err(disconnected());
        }
        rx.await.map_err(|_| disconnected())?
    }

    /// A notification (no id, no reply), sent in order after the ones before it. False when the
    /// connection is gone or its queue is full.
    pub fn notify(&self, method: &str, params: Value) -> bool {
        let mut line = json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string();
        line.push('\n');
        self.tx.try_send(line).is_ok()
    }

    pub async fn subscribe(&self) -> Result<Value, RpcError> {
        self.call(crate::SUBSCRIBE, Value::Null).await
    }
}

/// Opens the daemon's named pipe. Every instance can be busy for a moment (the
/// server creates the next one right after a connect), so that is retried briefly.
#[cfg(windows)]
async fn open_pipe(name: &Path) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut tries = 0;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(name) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 50 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}
