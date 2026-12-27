use std::path::Path;
use std::sync::Arc;

use envkit_core::api::ops;
use envkit_core::Engine;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use envkit_core::base::sync::Lock;
use tokio::sync::{broadcast, mpsc, oneshot};

#[cfg(unix)]
pub type Listener = tokio::net::UnixListener;

/// Binds the socket. A leftover socket file from a crashed daemon is replaced;
/// the caller must already hold the single-instance lock.
#[cfg(unix)]
pub fn bind(path: &Path) -> std::io::Result<Listener> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // The short fallback for a deep data folder lives in /tmp: its folder must be ours alone.
    if let Some(dir) = path.parent().filter(|d| d.to_string_lossy().starts_with("/tmp/envkitd-")) {
        let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() || meta.uid() != nix::unistd::getuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(std::io::Error::other(format!("{} is not a private folder of this user; remove it", dir.display())));
        }
    }
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(unix)]
pub async fn serve(listener: Listener, engine: Arc<Engine>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => spawn_connection(stream, engine.clone()),
            Err(e) => {
                tracing::warn!("accept failed: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// Windows: a named pipe (see `DataDir::socket`). A pipe server is one instance per
/// client, so the next instance is created before the connected one is handed off.
#[cfg(windows)]
pub struct Listener {
    name: std::ffi::OsString,
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

/// Creates the first pipe instance. `first_pipe_instance` fails when another daemon
/// already serves this data dir, and the pipe only lets this user (and SYSTEM) in,
/// like the 0600 socket on unix.
#[cfg(windows)]
pub fn bind(path: &Path) -> std::io::Result<Listener> {
    let name = path.as_os_str().to_os_string();
    let next = pipe::create(&name, true)?;
    Ok(Listener { name, next })
}

#[cfg(windows)]
pub async fn serve(mut listener: Listener, engine: Arc<Engine>) {
    loop {
        if let Err(e) = listener.next.connect().await {
            tracing::warn!("accept failed: {e}");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            continue;
        }
        let fresh = match pipe::create(&listener.name, false) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("could not create the next pipe instance: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        let connected = std::mem::replace(&mut listener.next, fresh);
        spawn_connection(connected, engine.clone());
    }
}

#[cfg(windows)]
mod pipe {
    use std::ffi::{c_void, OsStr};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// `D:P(A;;GA;;;SY)(A;;GA;;;<current user>)`: protected, SYSTEM and this user only.
    fn sddl() -> std::io::Result<Vec<u16>> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut buf = vec![0u64; 64];
            let mut len = 0u32;
            let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut len);
            CloseHandle(token);
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let n = (0..).take_while(|i| *sid.add(*i) != 0).count();
            let sid_str = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
            LocalFree(sid as *mut c_void);
            Ok(format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid_str})").encode_utf16().chain(Some(0)).collect())
        }
    }

    pub fn create(name: &OsStr, first: bool) -> std::io::Result<NamedPipeServer> {
        let text = sddl()?;
        unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut attrs = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
            let server = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, &mut attrs as *mut _ as *mut c_void);
            LocalFree(sd);
            server
        }
    }
}

/// Runs one request on a thread of its own (the blocking pool, driven by `block_on`), not on
/// one of the runtime's few worker threads. Ops still block now and then: a status read stats
/// every site's folder, a probe waits on a child. A block that lasted (macOS: a
/// privacy prompt for the sites on an external volume, unanswered for 12 minutes, held every
/// file call into it) then parked one worker per window poll until none was left, and the
/// daemon answered nothing, not even `version`. Here such a request only holds its own thread;
/// everything else, the accept loop and the connections' readers and writers stay answerable.
///
/// None: the daemon is ending, and the request was dropped where it waited (`runtime_exit`).
pub fn spawn_request<F>(fut: F) -> tokio::task::JoinHandle<Option<F::Output>>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let rt = tokio::runtime::Handle::current();
    let exit = envkit_core::base::runtime_exit::shared();
    let running = exit.enter();
    tokio::task::spawn_blocking(move || exit.block_on(running, &rt, fut))
}

type OpResult = Result<Value, ops::OpError>;

/// The status reads of one engine: the one running and, when asked for meanwhile, the one that
/// runs right after it. With a read stuck on a privacy prompt, each 4 s window poll otherwise
/// held one more blocking-pool thread, until the pool (512) was full and every request queued
/// again.
///
/// A read never answers a request that came after it began: it may have looked at a service
/// before that service changed. The window asks once per change and keeps the answer until the
/// next one, so an answer from before the change showed a running service as Stopped for good.
struct StatusSlot {
    running: (u64, StatusRx),
    next: Option<(u64, StatusRx)>,
}

type StatusRx = tokio::sync::watch::Receiver<Option<OpResult>>;

static STATUS_IN_FLIGHT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<usize, StatusSlot>>> = std::sync::LazyLock::new(Default::default);
static STATUS_READ_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

enum StatusRead {
    /// Runs the read and hands its answer to the ones that joined it. With a receiver, only
    /// once that read (the one running now) has ended ([`status_read_ended`]).
    Leader(StatusLeader, Option<StatusRx>),
    /// Waits for the read that starts next.
    Follower(StatusRx),
}

struct StatusLeader {
    key: usize,
    id: u64,
    tx: Option<tokio::sync::watch::Sender<Option<OpResult>>>,
}

impl StatusLeader {
    fn finish(mut self, res: &OpResult) {
        self.leave();
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(res.clone()));
        }
    }

    /// Out of the slot; the read waiting behind this one is the running one from here on.
    fn leave(&self) {
        let mut m = STATUS_IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = m.get_mut(&self.key) else { return };
        if slot.running.0 == self.id {
            match slot.next.take() {
                Some(next) => slot.running = next,
                None => {
                    m.remove(&self.key);
                }
            }
        } else if slot.next.as_ref().is_some_and(|n| n.0 == self.id) {
            slot.next = None;
        }
    }
}

impl Drop for StatusLeader {
    /// A read that ended without an answer (a panic) frees the slot; its followers get an error.
    fn drop(&mut self) {
        if self.tx.is_some() {
            self.leave();
        }
    }
}

fn join_status_read(key: usize) -> StatusRead {
    let mut m = STATUS_IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(next) = m.get(&key).and_then(|s| s.next.as_ref()) {
        return StatusRead::Follower(next.1.clone());
    }
    let id = STATUS_READ_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = tokio::sync::watch::channel(None);
    let leader = StatusLeader { key, id, tx: Some(tx) };
    let after = match m.get_mut(&key) {
        Some(slot) => {
            slot.next = Some((id, rx));
            Some(slot.running.1.clone())
        }
        None => {
            m.insert(key, StatusSlot { running: (id, rx), next: None });
            None
        }
    };
    StatusRead::Leader(leader, after)
}

/// Until that read has answered, or died.
async fn status_read_ended(mut rx: StatusRx) {
    let _ = rx.wait_for(Option::is_some).await;
}

async fn await_status_read(mut rx: StatusRx) -> OpResult {
    match rx.wait_for(Option::is_some).await {
        Ok(v) => v.clone().unwrap_or_else(|| Err(ops::OpError::new("STATUS_FAILED", "The status read ended without an answer."))),
        Err(_) => Err(ops::OpError::new("STATUS_FAILED", "The status read ended without an answer.")),
    }
}

fn spawn_connection<S>(stream: S, engine: Arc<Engine>)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    tokio::spawn(async move {
        if let Err(e) = handle(stream, engine).await {
            tracing::debug!("connection closed: {e}");
        }
    });
}

fn reply(id: &Value, res: Result<Value, ops::OpError>) -> Value {
    match res {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => {
            let mut data = json!({ "code": e.code });
            if let Some(s) = e.retry_in_s {
                data["retryInS"] = json!(s);
            }
            if e.reported {
                data["reported"] = json!(true);
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": e.message, "data": data } })
        }
    }
}

/// A window that gets the events, counted while it is there (`Engine::windows_listening`).
struct WindowListening(Arc<std::sync::atomic::AtomicUsize>);

impl WindowListening {
    fn new(engine: &Engine) -> Self {
        engine.windows_listening.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(engine.windows_listening.clone())
    }
}

/// A connection, counted while it is open (`Engine::clients`).
struct Connected(Arc<std::sync::atomic::AtomicUsize>);

impl Connected {
    fn new(engine: &Engine) -> Self {
        engine.clients.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(engine.clients.clone())
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for WindowListening {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn handle<S>(stream: S, engine: Arc<Engine>) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let _connected = Connected::new(&engine);
    let (read, mut write) = tokio::io::split(stream);
    let (out_tx, mut out_rx) = mpsc::channel::<Value>(256);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let mut line = msg.to_string();
            line.push('\n');
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    // A subscribed connection's flush barrier: the events forwarder answers it once it has
    // written every event already broadcast, so an op's progress lines reach this connection
    // before its reply.
    let barrier: Arc<std::sync::Mutex<Option<mpsc::Sender<oneshot::Sender<()>>>>> = Arc::default();
    // The window proved itself (`shell.hello` with the daemon's window token): only then the
    // SSH section's and the Secrets vault's ops (envkit_core::remote::ssh::window_only) are answered on this connection.
    let mut window = false;
    let mut listening: Option<WindowListening> = None;
    // A terminal tab this connection is attached to (`ssh.attach`): its output goes out here.
    let mut attached: Option<(Arc<envkit_core::remote::ssh::manager::Tab>, u64)> = None;
    // An `envkit-mcp` (stdio MCP) connection: its AI client's session (mcp_agents.rs). Its tool
    // calls are recorded there (name, time, outcome; never arguments or answers), and the
    // session ends when this connection closes.
    let mut mcp_session: Option<String> = None;
    let mut lines = BufReader::new(read).lines();
    // A read error still runs the cleanup below (the MCP session ends, the tab detaches).
    let mut read_err = None;
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                read_err = Some(e);
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = out_tx.send(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })).await;
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
        let params = req.get("params").cloned().unwrap_or(Value::Null);
        if method == "shell.hello" {
            window |= params.get("token").and_then(Value::as_str).is_some_and(|t| envkit_core::remote::ssh::token_matches(engine.data.root(), t));
            if window {
                engine.window_is_here();
            }
            let res = if window { Ok(json!({ "ok": true })) } else { Err(ops::OpError::new("NOT_FOR_THIS_CLIENT", "This token isn't the window's.")) };
            let _ = out_tx.send(reply(&id, res)).await;
            continue;
        }
        if method == crate::MCP_AGENT_HELLO {
            let sid = engine.mcp_agents.open(mcp_session.as_deref(), "stdio", params.get("clientInfo").unwrap_or(&Value::Null));
            mcp_session = Some(sid.clone());
            if !id.is_null() {
                let _ = out_tx.send(reply(&id, Ok(json!({ "session": sid })))).await;
            }
            continue;
        }
        // AI access off: an assistant's connection gets nothing. Here, before anything below can
        // answer it: a `status` read shares its answer with the window (`join_status_read`), and a
        // subscription streams the window's events. `dispatch_mcp` asks once more.
        if mcp_session.is_some() {
            if let Err(e) = envkit_core::api::mcp_setup::refuse_if_off(&engine) {
                let _ = out_tx.send(reply(&id, Err(e))).await;
                continue;
            }
        }
        if envkit_core::remote::ssh::window_only(&method) {
            if !window {
                let what = if envkit_core::app::vault::is_op(&method) { "Secrets are" } else { "The SSH section is" };
                let _ = out_tx.send(reply(&id, Err(ops::OpError::new("NOT_FOR_THIS_CLIENT", format!("{what} only for the EnvKit window."))))).await;
                continue;
            }
            match ssh_stream(&engine, &method, &params, &id, &out_tx, &mut attached).await {
                SshStream::Handled => continue,
                SshStream::End => break,
                SshStream::Op => {}
            }
        }
        if method == crate::SUBSCRIBE {
            let mut rx = engine.subscribe();
            if window {
                listening.get_or_insert_with(|| WindowListening::new(&engine));
            }
            // An assistant that listens hears nothing while AI access is off, whenever that was
            // switched. Weak: this task must not keep the engine alive.
            let ai = mcp_session.is_some().then(|| Arc::downgrade(&engine));
            let allowed = move || ai.as_ref().is_none_or(|e| e.upgrade().is_some_and(|e| envkit_core::api::mcp_setup::access_on(&e)));
            let tx = out_tx.clone();
            let (flush_tx, mut flush_rx) = mpsc::channel::<oneshot::Sender<()>>(16);
            *barrier.guard() = Some(flush_tx);
            let _ = tx.send(reply(&id, Ok(json!({ "subscribed": true })))).await;
            tokio::spawn(async move {
                let event = |ev: Value| json!({ "jsonrpc": "2.0", "method": crate::EVENT, "params": ev });
                // A slow reader missed events: tell it to refetch status.
                let lagged = |n: u64| event(json!({ "type": "lagged", "data": n }));
                loop {
                    tokio::select! {
                        r = rx.recv() => match r {
                            Ok(_) if !allowed() => {}
                            Ok(ev) => {
                                if tx.send(event(json!(ev))).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(n)) => {
                                let _ = tx.send(lagged(n)).await;
                            }
                            Err(_) => break,
                        },
                        Some(ack) = flush_rx.recv() => {
                            loop {
                                match rx.try_recv() {
                                    Ok(_) if !allowed() => {}
                                    Ok(ev) => {
                                        let _ = tx.send(event(json!(ev))).await;
                                    }
                                    Err(broadcast::error::TryRecvError::Lagged(n)) => {
                                        let _ = tx.send(lagged(n)).await;
                                    }
                                    Err(_) => break,
                                }
                            }
                            let _ = ack.send(());
                        }
                    }
                }
            });
            continue;
        }
        // Each request runs on its own task so a slow start doesn't block a status read, and off
        // the runtime's worker threads ([`spawn_request`]).
        let engine = engine.clone();
        let tx = out_tx.clone();
        let flush = barrier.guard().clone();
        let mcp_call = mcp_session.as_ref().and_then(|sid| engine.mcp_agents.begin(sid, &envkit_core::api::mcp_setup::tool_name(&method)).map(|c| (sid.clone(), c)));
        let from_mcp = mcp_session.is_some();
        // A status read sent while one runs shares the one that follows it ([`StatusSlot`]).
        let mut status = (method == "status").then(|| join_status_read(Arc::as_ptr(&engine) as usize));
        let follows = matches!(status, Some(StatusRead::Follower(_)));
        let after = match status.as_mut() {
            Some(StatusRead::Leader(_, after)) => after.take(),
            _ => None,
        };
        let run = async move {
            let mut res = match status {
                Some(StatusRead::Follower(rx)) => await_status_read(rx).await,
                leader => {
                    // Live progress lines carry the caller's opId, so a client can pick out its own.
                    let sink = engine.progress_sink(&method, params.get("opId").and_then(Value::as_str).map(str::to_string));
                    let run = async {
                        if from_mcp {
                            ops::dispatch_mcp(&engine, &method, params).await
                        } else {
                            ops::dispatch(&engine, &method, params).await
                        }
                    };
                    let res = envkit_core::base::progress::scope(sink, run).await;
                    if let Some(StatusRead::Leader(l, _)) = leader {
                        l.finish(&res);
                    }
                    res
                }
            };
            if let Some((sid, call)) = mcp_call {
                engine.mcp_agents.finish(&sid, call, res.is_ok(), res.as_ref().err().map(|e| e.message.as_str()));
            }
            // A failed op is what Electron logs as a rejected IPC handler (console.error). Once
            // per status read, not once per request that joined it.
            if let Err(e) = &mut res {
                if !follows && !envkit_core::remote::ssh::private_op(&method) {
                    e.reported = envkit_core::app::error_report::op_failed(&method, &e.code, &e.message);
                }
            }
            // On a subscribed connection the events sent so far go out first. A writer stuck on
            // a slow reader doesn't hold the reply for long (the result carries the lines too).
            if let Some(flush) = flush {
                let (ack, done) = oneshot::channel();
                if flush.send(ack).await.is_ok() {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), done).await;
                }
            }
            let _ = tx.send(reply(&id, res)).await;
        };
        if follows {
            // Only waits: no thread of its own.
            tokio::spawn(run);
        } else if let Some(after) = after {
            // No thread of its own while it waits its turn.
            tokio::spawn(async move {
                status_read_ended(after).await;
                spawn_request(run);
            });
        } else {
            spawn_request(run);
        }
    }
    if let Some(sid) = mcp_session.take() {
        engine.mcp_agents.close(&sid);
    }
    if let Some((tab, gen)) = attached.take() {
        envkit_core::remote::ssh::manager::manager(engine.data.root()).detach(&tab, gen);
    }
    drop(listening);
    drop(out_tx);
    let _ = writer.await;
    read_err.map_or(Ok(()), Err)
}

enum SshStream {
    /// Answered here (an attach, or a notification on the attach connection).
    Handled,
    /// `ssh.detach`: the window is done with this connection.
    End,
    /// An ordinary op: dispatched like any other.
    Op,
}

/// The terminal stream of an attach connection: `ssh.attach {tab}` makes this connection the
/// tab's output (`ssh.data {tab, b64}` and `ssh.event` notifications); then `ssh.input {data |
/// b64}`, `ssh.resize {cols, rows}` and `ssh.ack {bytes}` are taken in order, inline (keystrokes
/// must not overtake each other), with no reply.
async fn ssh_stream(engine: &Arc<Engine>, method: &str, params: &Value, id: &Value, out: &mpsc::Sender<Value>, attached: &mut Option<(Arc<envkit_core::remote::ssh::manager::Tab>, u64)>) -> SshStream {
    use base64::Engine as _;
    let mgr = envkit_core::remote::ssh::manager::manager(engine.data.root());
    match method {
        "ssh.attach" => {
            let tab = params.get("tab").and_then(Value::as_str).unwrap_or_default();
            let res = match mgr.attach(tab) {
                Ok(mut a) => {
                    if let Some((old, gen)) = attached.replace((a.tab.clone(), a.gen)) {
                        mgr.detach(&old, gen);
                    }
                    let (tx, tab_id) = (out.clone(), a.tab.id.clone());
                    tokio::spawn(async move {
                        while let Some(o) = a.rx.recv().await {
                            let msg = match o {
                                envkit_core::remote::ssh::manager::Out::Data(b) => json!({ "jsonrpc": "2.0", "method": "ssh.data", "params": { "tab": tab_id, "b64": base64::engine::general_purpose::STANDARD.encode(b) } }),
                                envkit_core::remote::ssh::manager::Out::Event(v) => json!({ "jsonrpc": "2.0", "method": "ssh.event", "params": { "tab": tab_id, "event": v } }),
                            };
                            if tx.send(msg).await.is_err() {
                                break;
                            }
                        }
                    });
                    Ok(json!({ "ok": true }))
                }
                Err(m) => Err(ops::OpError::new("NOT_FOUND", m)),
            };
            let _ = out.send(reply(id, res)).await;
            SshStream::Handled
        }
        "ssh.input" | "ssh.resize" | "ssh.ack" => {
            if let Some((tab, _)) = attached.as_ref() {
                match method {
                    "ssh.input" => {
                        let bytes = match (params.get("data").and_then(Value::as_str), params.get("b64").and_then(Value::as_str)) {
                            (Some(d), _) => Some(d.as_bytes().to_vec()),
                            (None, Some(b)) => base64::engine::general_purpose::STANDARD.decode(b).ok(),
                            _ => None,
                        };
                        if let Some(b) = bytes.filter(|b| !b.is_empty()) {
                            tab.input(b);
                        }
                    }
                    "ssh.resize" => {
                        let n = |k: &str| params.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
                        if n("cols") > 0 && n("rows") > 0 {
                            tab.resize(n("cols"), n("rows"));
                        }
                    }
                    _ => tab.ack(params.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize),
                }
            }
            SshStream::Handled
        }
        "ssh.detach" => SshStream::End,
        _ => SshStream::Op,
    }
}

#[cfg(test)]
mod tests {
    use super::{await_status_read, join_status_read, reply, spawn_request, status_read_ended, StatusRead};
    use std::time::{Duration, Instant};

    /// The window says "our team has been notified" by this flag only.
    #[test]
    fn an_error_answer_says_when_it_was_reported() {
        let mut e = envkit_core::api::ops::OpError::new("FAILED", "boom");
        assert!(reply(&serde_json::json!(1), Err(e.clone()))["error"]["data"].get("reported").is_none());
        e.reported = true;
        assert_eq!(reply(&serde_json::json!(1), Err(e))["error"]["data"]["reported"], true);
    }

    /// Requests that block their thread (a stat waiting on a privacy prompt, a probe waiting on a
    /// child) outnumber the runtime's workers many times over, and a status read sent after them
    /// is still answered at once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn requests_that_block_do_not_hold_up_a_status_read() {
        let at = Instant::now();
        let stuck: Vec<_> = (0..16)
            .map(|_| {
                spawn_request(async {
                    std::thread::sleep(Duration::from_secs(3));
                })
            })
            .collect();
        // Not a tokio timer: with every worker blocked, no timer fires (that was the symptom).
        std::thread::sleep(Duration::from_millis(100));
        let status = spawn_request(async {
            // An async op on the same runtime: timers (and I/O) still run.
            tokio::time::sleep(Duration::from_millis(10)).await;
            "status"
        });
        assert_eq!(status.await.unwrap(), Some("status"));
        // Before: answered only after all 16 (16 × 3 s over 2 workers, 24 s).
        assert!(at.elapsed() < Duration::from_secs(2), "answered after {:?}", at.elapsed());
        for s in stuck {
            s.await.unwrap();
        }
    }

    /// Status reads sent while one runs share the one that runs after it, and take no thread
    /// while they wait: a read stuck on a privacy prompt costs no thread per 4 s window poll.
    #[tokio::test]
    async fn status_reads_sent_while_one_runs_share_the_next_one() {
        let key = usize::MAX - 1;
        let StatusRead::Leader(first, None) = join_status_read(key) else { panic!("the first read runs") };
        let StatusRead::Leader(second, Some(after)) = join_status_read(key) else { panic!("the second waits its turn") };
        let waiting: Vec<_> = (0..3)
            .map(|_| match join_status_read(key) {
                StatusRead::Follower(rx) => tokio::spawn(await_status_read(rx)),
                StatusRead::Leader(..) => panic!("a third read was queued"),
            })
            .collect();
        let turn = tokio::spawn(status_read_ended(after));
        tokio::task::yield_now().await;
        assert!(!turn.is_finished(), "the second read started while the first one ran");
        first.finish(&Ok(serde_json::json!("before the change")));
        turn.await.unwrap();
        // The second is the running one now: a request from here on needs a newer read.
        let StatusRead::Leader(third, Some(_)) = join_status_read(key) else { panic!("queued behind the second") };
        second.finish(&Ok(serde_json::json!("after the change")));
        // Before: the ones that joined were answered with "before the change".
        for w in waiting {
            assert_eq!(w.await.unwrap().unwrap(), serde_json::json!("after the change"));
        }
        third.finish(&Ok(serde_json::json!(null)));
        assert!(matches!(join_status_read(key), StatusRead::Leader(_, None)));
    }

    /// A read that ended without an answer (a panic) frees the slot: the next one gets its turn,
    /// and the ones waiting on a read that died get an error instead of waiting for ever.
    #[tokio::test]
    async fn a_status_read_that_dies_frees_its_followers() {
        let key = usize::MAX - 2;
        let StatusRead::Leader(first, None) = join_status_read(key) else { panic!("the first read runs") };
        let StatusRead::Leader(second, Some(after)) = join_status_read(key) else { panic!("queued") };
        let StatusRead::Follower(rx) = join_status_read(key) else { panic!("joined") };
        drop(first);
        status_read_ended(after).await;
        drop(second);
        assert_eq!(await_status_read(rx).await.unwrap_err().code, "STATUS_FAILED");
        assert!(matches!(join_status_read(key), StatusRead::Leader(_, None)));
    }

    /// The op's task-local scope (its progress sink, its create operation) and `block_in_place`
    /// both work on a request's own thread.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_keeps_its_task_locals_and_may_block_in_place() {
        tokio::task_local! { static ID: u32; }
        let r = spawn_request(ID.scope(7, async { tokio::task::block_in_place(|| ID.with(|id| *id)) })).await.unwrap();
        assert_eq!(r, Some(7));
    }
}
