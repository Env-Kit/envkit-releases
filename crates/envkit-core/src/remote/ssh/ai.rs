//! Servers → SSH for AI tools (MCP's `ssh_*` tools): a deliberate, opt-in way for an assistant to
//! run commands and read, write and list files on the user's servers.
//!
//! Three gates, each set only in the window (the `ssh.*` ops that change them are window-only):
//! AI access itself (EnvKit → AI, `general.mcp_enabled`), "Let AI tools use SSH servers" under it
//! (`<data>/ssh/ai.json`), and "Let AI tools use this server" on each saved session (`aiAllowed`)
//! or server an extension lists (extensions.rs). No MCP tool reaches ai.json or the sessions file, so an
//! assistant can't open a gate itself.
//!
//! A connection signs in the way the terminal does (EnvKit's key, a key file, a saved password,
//! the agent) but never asks anything: a password or passphrase that isn't saved, or a host key
//! the user hasn't trusted in the window, is an error that says what the user does. No secret is
//! returned or logged, and these tools' failures stay out of the daemon's log and telemetry like
//! the SSH section's (ssh::private_op).
//!
//! Every call goes into an audit list the window shows (Servers → SSH → a server's ⋯ → AI
//! activity), and a command or a write raises a calm notice in the window (at most one per server
//! every 30 s).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::known_hosts::{self, Trust};
use super::manager::{self, Secrets, Target};
use super::store::{self, AuthKind};
use super::transport::{self, ChannelMsg, ConnError, SeenKey};
use super::{files, rpath};
use crate::engine::Engine;
use crate::api::ops::OpError;
use crate::services::supervisor::Event;
use crate::base::sync::Lock;

/// The MCP tools (mcp_tools::TOOLS has their schemas).
pub const TOOLS: &[&str] = &["ssh_list_servers", "ssh_run", "ssh_read_file", "ssh_write_file", "ssh_list_dir"];

pub fn is_tool(name: &str) -> bool {
    TOOLS.contains(&name)
}

/// Tools whose answer is the server's own content (command output, file text): handed to the
/// client as it is. The secret redaction the other tools get would rewrite `DB_PASSWORD=…` lines
/// to `(saved)`, and an assistant writing a read file back would then break it; the user allowed
/// this server, and `cat` would show the same bytes anyway.
pub fn returns_remote_content(name: &str) -> bool {
    matches!(name, "ssh_run" | "ssh_read_file" | "ssh_list_dir" | "ssh_write_file")
}

/// stdout and stderr are each kept up to this.
pub const MAX_OUTPUT: usize = 64 * 1024;
/// ssh_read_file returns at most this much of a file.
pub const MAX_READ: usize = 1024 * 1024;
/// ssh_write_file takes at most this much.
pub const MAX_WRITE: usize = 5 * 1024 * 1024;
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// Calls at once on one server (more wait up to 30 s, then are refused).
pub const PER_SERVER: usize = 3;
const MAX_COMMAND: usize = 100_000;
const IDLE: Duration = Duration::from_secs(300);
const NOTICE_EVERY: Duration = Duration::from_secs(30);
const ACTIVITY_KEEP: usize = 1000;
const ACTIVITY_MAX_BYTES: u64 = 1 << 20;

// ── the switches (ai.json) ───────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiFile {
    /// "Let AI tools use SSH servers".
    #[serde(default)]
    pub enabled: bool,
    /// Servers that aren't saved sessions, under their extension's key (`ai_key`). Kept as they are
    /// by a build without it.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub fn file(root: &Path) -> PathBuf {
    super::dir(root).join("ai.json")
}

fn lock() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

pub fn load(root: &Path) -> AiFile {
    std::fs::read_to_string(file(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn update(root: &Path, change: impl FnOnce(&mut AiFile)) -> Result<AiFile, String> {
    let _g = lock().guard();
    let path = file(root);
    let mut f: AiFile = crate::base::atomic::read_json_to_change(&path)?;
    change(&mut f);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Could not save the setting: {e}"))?;
    }
    let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&path, text.as_bytes(), Some(0o600)).map_err(|e| format!("Could not save the setting: {e}"))?;
    Ok(f)
}

pub fn set_enabled(root: &Path, on: bool) -> Result<AiFile, String> {
    update(root, |f| f.enabled = on)
}

/// What the window shows: {enabled, mcpEnabled}, and an extension's servers under its key.
pub fn settings_view(engine: &Engine) -> Value {
    let f = load(engine.data.root());
    let mut v = json!({ "enabled": f.enabled, "mcpEnabled": crate::api::mcp_setup::access_on(engine) });
    if let Some(x) = crate::extensions::active() {
        v[x.servers.ai_key] = f.extra.get(x.servers.ai_key).cloned().unwrap_or_else(|| json!({}));
    }
    v
}

// ── which servers ────────────────────────────────────────────────────────────

/// A server an AI tool may use.
#[derive(Debug, Clone)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub source: &'static str,
    pub target: Target,
    /// Its environment tag ({id, name, warn}), when the session has one.
    pub env: Option<Value>,
}

impl Server {
    fn view(&self) -> Value {
        let mut v = json!({ "id": self.id, "name": self.name, "host": self.target.host, "port": self.target.port, "user": self.target.user, "source": self.source });
        if let Some(e) = &self.env {
            v["env"] = e.clone();
        }
        v
    }
}

/// The servers the user allowed: saved sessions with aiAllowed, then an extension's.
pub fn allowed(root: &Path) -> Vec<Server> {
    let f = store::load(root);
    let mut out: Vec<Server> = f
        .sessions
        .iter()
        .filter(|s| s.ai_allowed)
        .map(|s| Server { id: s.id.clone(), name: s.name.clone(), source: "session", target: Target::from_session(s), env: s.env.as_deref().and_then(|e| env_view(&f, e)) })
        .collect();
    out.extend(extension_servers(root));
    out
}

fn extension_servers(root: &Path) -> Vec<Server> {
    let listed = |x: &crate::extensions::Extension| load(root).extra.get(x.servers.ai_key).map(x.servers.ai_servers);
    crate::extensions::active().and_then(listed).unwrap_or_default()
}

/// Where the user allows a server that isn't a saved session (added to the refusals).
fn hint() -> &'static str {
    crate::extensions::active().map_or("", |x| x.servers.ai_hint)
}

/// A session's environment tag as the AI tools see it: {id, name, warn}.
fn env_view(f: &store::SessionsFile, id: &str) -> Option<Value> {
    let builtin = |n: &str| match n {
        "local" => Some("Local"),
        "testing" => Some("Testing"),
        "dev" => Some("Development"),
        "staging" => Some("Staging"),
        "production" => Some("Production"),
        _ => None,
    };
    if let Some(&(b, warn)) = store::BUILTIN_ENVS.iter().find(|(b, _)| *b == id) {
        return Some(json!({ "id": b, "name": builtin(b)?, "warn": warn }));
    }
    f.envs.iter().find(|e| e.id == id).map(|e| json!({ "id": e.id, "name": e.name, "warn": e.warn }))
}

fn refused(code: &str, m: &str) -> OpError {
    OpError::new(code, m)
}

/// The two switches above the per-server one.
pub fn gate(root: &Path, mcp_on: bool) -> Result<(), OpError> {
    if !mcp_on {
        return Err(refused("AI_SSH_OFF", "EnvKit's AI access is off. The user turns it on in EnvKit → AI (\"Allow AI apps to control EnvKit\"), then \"Let AI tools use SSH servers\" below it."));
    }
    if !load(root).enabled {
        return Err(refused(
            "AI_SSH_OFF",
            &format!("AI tools can't use SSH servers yet. The user turns on \"Let AI tools use SSH servers\" in EnvKit → AI, then \"Let AI tools use this server\" on each server they want to share (Servers → SSH → Edit{}).", hint()),
        ));
    }
    Ok(())
}

fn find(root: &Path, id: &str) -> Result<Server, OpError> {
    if let Some(s) = allowed(root).into_iter().find(|s| s.id == id) {
        return Ok(s);
    }
    if store::get(root, id).is_some() || crate::extensions::active().is_some_and(|x| id.starts_with(x.servers.ai_prefix)) {
        return Err(refused(
            "NOT_ALLOWED",
            &format!("The user hasn't allowed AI tools on this server. In EnvKit: Servers → SSH → edit the server → \"Let AI tools use this server\"{}. Ask the user; don't look for another way in.", hint().strip_prefix("; ").map(|h| format!(" ({h})")).unwrap_or_default()),
        ));
    }
    Err(refused("NOT_FOUND", "No allowed server has that id: call ssh_list_servers."))
}

/// A server's display name for the audit list (also for one that isn't allowed).
fn name_of(root: &Path, id: &str) -> Option<String> {
    store::get(root, id).map(|s| s.name).or_else(|| extension_servers(root).into_iter().find(|s| s.id == id).map(|s| s.name))
}

// ── connections ──────────────────────────────────────────────────────────────

struct Conn {
    handle: Arc<russh::client::Handle<transport::Client>>,
    /// The jump hosts' connections carrying the tunnel (outermost first).
    parents: Vec<Arc<russh::client::Handle<transport::Client>>>,
    sftp: tokio::sync::OnceCell<Arc<SftpSession>>,
    last: Mutex<Instant>,
    sig: String,
}

impl Conn {
    async fn sftp(&self) -> Result<Arc<SftpSession>, OpError> {
        let s = self
            .sftp
            .get_or_try_init(|| async {
                let ch = self.handle.channel_open_session().await.map_err(|e| format!("The server refused a file channel ({e})."))?;
                ch.request_subsystem(true, "sftp").await.map_err(|e| format!("The server has no SFTP ({e})."))?;
                let cfg = russh_sftp::client::Config { request_timeout_secs: 30, ..Default::default() };
                let s = SftpSession::new_with_config(ch.into_stream(), cfg).await.map_err(super::transport::sftp_not_started)?;
                Ok::<_, String>(Arc::new(s))
            })
            .await
            .map_err(failed)?;
        Ok(s.clone())
    }
}

/// One server's connection and its limit of calls at once.
struct Slot {
    gate: Arc<tokio::sync::Semaphore>,
    conn: tokio::sync::Mutex<Option<Arc<Conn>>>,
}

fn slot(root: &Path, id: &str) -> Arc<Slot> {
    static S: OnceLock<Mutex<HashMap<String, Arc<Slot>>>> = OnceLock::new();
    S.get_or_init(Mutex::default)
        .guard()
        .entry(format!("{}\0{id}", root.display()))
        .or_insert_with(|| Arc::new(Slot { gate: Arc::new(tokio::sync::Semaphore::new(PER_SERVER)), conn: tokio::sync::Mutex::new(None) }))
        .clone()
}

/// What a connection was made for: a session (or one of its jump hosts) edited since gets a new one.
fn signature(hops: &[Target]) -> String {
    hops.iter().map(|t| format!("{}@{}:{}/{:?}/{}", t.user, t.host, t.port, t.auth, t.key_path.as_deref().unwrap_or(""))).collect::<Vec<_>>().join(" > ")
}

fn failed(m: impl Into<String>) -> OpError {
    OpError::new("FAILED", m)
}

/// A signed-in connection to `server` (reused while it lives) and a permit of its call limit.
async fn conn(root: &Path, server: &Server) -> Result<(Arc<Conn>, tokio::sync::OwnedSemaphorePermit), OpError> {
    let slot = slot(root, &server.id);
    let permit = tokio::time::timeout(Duration::from_secs(30), slot.gate.clone().acquire_owned())
        .await
        .map_err(|_| refused("BUSY", &format!("{PER_SERVER} AI calls are already running on this server; wait for one to finish.")))?
        .map_err(|e| failed(e.to_string()))?;
    let mut g = slot.conn.lock().await;
    // The jump hosts are read again for every call: the AI switch is the server's own (a jump
    // host needs none), and a jump host that is gone is said, never skipped.
    let hops = manager::chain_of(root, &server.target).map_err(|(m, _)| failed(m))?;
    let sig = signature(&hops);
    if let Some(c) = g.as_ref() {
        if !c.handle.is_closed() && c.sig == sig {
            *c.last.guard() = Instant::now();
            return Ok((c.clone(), permit));
        }
    }
    let c = Arc::new(connect(root, &hops, sig).await?);
    if let Some(old) = g.replace(c.clone()) {
        tokio::spawn(async move {
            transport::Chain::disconnect(&old.handle, &old.parents).await;
        });
    }
    drop(g);
    // Closed after IDLE without a call (checked each minute).
    let (s, mine) = (slot.clone(), c.clone());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if mine.handle.is_closed() {
                break;
            }
            if mine.last.guard().elapsed() < IDLE {
                continue;
            }
            let mut g = s.conn.lock().await;
            if !g.as_ref().is_some_and(|x| Arc::ptr_eq(x, &mine)) {
                break;
            }
            if s.gate.available_permits() == PER_SERVER {
                *g = None;
                drop(g);
                transport::Chain::disconnect(&mine.handle, &mine.parents).await;
                break;
            }
        }
    });
    Ok((c, permit))
}

async fn connect(root: &Path, hops: &[Target], sig: String) -> Result<Conn, OpError> {
    let last = hops.len() - 1;
    let mut chain = Vec::with_capacity(hops.len());
    for (i, t) in hops.iter().enumerate() {
        let whose = if i < last { format!("The jump host \"{}\"", t.name) } else { "This server's session".to_string() };
        let cred = manager::credential_for(root, t, &Secrets::default()).map_err(|(m, code)| match code {
            "needPassword" => refused(
                "NEEDS_USER",
                &format!("{whose} asks for its password each time, so an AI tool can't sign in. The user can save the password in that session (Servers → SSH → Edit) to allow it."),
            ),
            "needPassphrase" => refused(
                "NEEDS_USER",
                &format!("{whose} uses a key file with a passphrase that isn't saved, so an AI tool can't sign in. The user can save the passphrase in that session (Servers → SSH → Edit) to allow it."),
            ),
            _ => failed(if i < last { format!("Jump host \"{}\": {m}", t.name) } else { m }),
        })?;
        chain.push(transport::Hop { host: t.host.clone(), port: t.port, user: t.user.clone(), cred, label: t.name.clone() });
    }
    let files = Arc::new(known_hosts::files(root));
    let verdict: Arc<Mutex<Option<Trust>>> = Arc::default();
    let addrs: Arc<Vec<(String, u16)>> = Arc::new(hops.iter().map(|t| (t.host.clone(), t.port)).collect());
    let seen = verdict.clone();
    // Only a key the user already trusted in the window: an AI tool never accepts one (on every hop).
    let decide = move |i: usize, k: SeenKey| {
        let (host, port) = &addrs[i];
        let trust = known_hosts::check(&files, host, *port, &k.kind, &k.blob);
        let ok = trust == Trust::Known;
        *seen.guard() = Some(trust);
        async move { ok }
    };
    match transport::connect_chain(chain, decide).await {
        Ok(c) => Ok(Conn { handle: Arc::new(c.handle), parents: c.parents, sftp: tokio::sync::OnceCell::new(), last: Mutex::new(Instant::now()), sig }),
        Err(he) => {
            let i = he.hop.min(last);
            let jump = if i < last { format!(" (jump host \"{}\")", hops[i].name) } else { String::new() };
            match &he.err {
                ConnError::HostKeyRefused if !he.through => {
                    if matches!(*verdict.guard(), Some(Trust::Changed { .. })) {
                        Err(refused("HOST_KEY_CHANGED", &format!("This server's host key{jump} changed since the user trusted it, so EnvKit didn't sign in. The user opens the server in EnvKit (Servers → SSH) and checks the new key; AI tools can't accept it.")))
                    } else {
                        Err(refused("HOST_KEY_UNKNOWN", &format!("EnvKit doesn't know this server's host key{jump} yet. The user connects to it once in EnvKit (Servers → SSH) and trusts the key; AI tools never accept a key themselves.")))
                    }
                }
                ConnError::Auth(_) if hops[i].auth == AuthKind::Envkit && !he.through => Err(failed(format!("{he} EnvKit's key may not be on this server yet."))),
                _ => Err(failed(he.to_string())),
            }
        }
    }
}

// ── the tools ────────────────────────────────────────────────────────────────

/// Output kept up to a cap, with the whole size counted.
#[derive(Default)]
pub struct Capped {
    buf: Vec<u8>,
    total: usize,
    cap: usize,
}

impl Capped {
    pub fn new(cap: usize) -> Self {
        Self { buf: Vec::new(), total: 0, cap }
    }

    pub fn push(&mut self, d: &[u8]) {
        self.total += d.len();
        let room = self.cap.saturating_sub(self.buf.len());
        self.buf.extend_from_slice(&d[..d.len().min(room)]);
    }

    pub fn truncated(&self) -> bool {
        self.total > self.buf.len()
    }

    pub fn text(&self) -> String {
        utf8_prefix(&self.buf)
    }
}

/// The bytes as text; a character cut at the end (the cap) is left out rather than shown as �.
pub fn utf8_prefix(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
        Err(_) => String::from_utf8_lossy(b).into_owned(),
    }
}

fn s<'a>(a: &'a Value, k: &str) -> Result<&'a str, OpError> {
    a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {k:?}")))
}

/// The timeout asked for, within 1 s … MAX_TIMEOUT_SECS.
pub fn timeout_of(a: &Value) -> Duration {
    Duration::from_secs(a.get("timeout").and_then(Value::as_u64).unwrap_or(DEFAULT_TIMEOUT_SECS).clamp(1, MAX_TIMEOUT_SECS))
}

/// The command line run: `cd -- '<cwd>' && <command>` with a cwd.
pub fn command_line(command: &str, cwd: Option<&str>) -> String {
    match cwd.filter(|c| !c.is_empty()) {
        Some(d) => format!("cd -- {} && {command}", rpath::shell_quote(d)),
        None => command.to_string(),
    }
}

/// Runs one command on its own exec channel: no terminal, stdin closed at once.
async fn exec(handle: &russh::client::Handle<transport::Client>, line: &str, limit: Duration) -> Result<Value, OpError> {
    let started = Instant::now();
    let mut ch = handle.channel_open_session().await.map_err(|e| failed(format!("The server refused a command channel ({e}).")))?;
    ch.exec(true, line.as_bytes()).await.map_err(|e| failed(format!("The server refused to run the command ({e}).")))?;
    // EOF on stdin: a program that reads it gets nothing instead of waiting.
    let _ = ch.eof().await;
    let (mut out, mut err) = (Capped::new(MAX_OUTPUT), Capped::new(MAX_OUTPUT));
    let (mut exit, mut signal): (Option<u32>, Option<String>) = (None, None);
    let pump = async {
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => out.push(&data),
                ChannelMsg::ExtendedData { data, .. } => err.push(&data),
                ChannelMsg::ExitStatus { exit_status } => exit = Some(exit_status),
                ChannelMsg::ExitSignal { signal_name, .. } => signal = Some(format!("{signal_name:?}")),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
    };
    let timed_out = tokio::time::timeout(limit, pump).await.is_err();
    if timed_out {
        let _ = ch.close().await;
    }
    Ok(json!({
        "exitCode": exit,
        "signal": signal,
        "stdout": out.text(),
        "stderr": err.text(),
        "stdoutTruncated": out.truncated(),
        "stderrTruncated": err.truncated(),
        "timedOut": timed_out,
        "durationMs": started.elapsed().as_millis() as u64,
    }))
}

/// A path as given: absolute; `~`, `~/…` and relative ones under the login's home.
async fn remote_path(sftp: &SftpSession, p: &str) -> String {
    if p.starts_with('/') {
        return rpath::normalize(p);
    }
    let home = sftp.canonicalize(".").await.map(|h| h.to_string()).unwrap_or_else(|_| "/".into());
    let rest = if p == "~" { "" } else { p.strip_prefix("~/").unwrap_or(p) };
    rpath::join(&home, rest)
}

async fn read_file(sftp: &SftpSession, path: &str, b64: bool, max: usize) -> Result<Value, OpError> {
    use base64::Engine as _;
    use tokio::io::AsyncReadExt;
    let md = sftp.metadata(path).await.map_err(|e| failed(files::sftp_error(&e)))?;
    if md.is_dir() {
        return Err(failed("That is a folder: use ssh_list_dir."));
    }
    let f = sftp.open(path).await.map_err(|e| failed(files::sftp_error(&e)))?;
    let mut bytes = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut bytes).await.map_err(|e| failed(format!("Could not read the file ({e}).")))?;
    let truncated = bytes.len() > max;
    bytes.truncate(max);
    let mut v = json!({ "path": path, "size": md.size.unwrap_or(bytes.len() as u64), "mtime": md.mtime, "perm": md.permissions.map(|p| p & 0o7777), "truncated": truncated });
    if b64 {
        v["b64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    } else if bytes.contains(&0) {
        v["binary"] = json!(true);
        v["hint"] = json!("Not text: pass base64: true for its bytes.");
    } else {
        let text = utf8_prefix(&bytes);
        if !truncated && text.len() != bytes.len() {
            v["binary"] = json!(true);
            v["hint"] = json!("Not UTF-8 text: pass base64: true for its bytes.");
        } else {
            v["text"] = json!(text);
        }
    }
    Ok(v)
}

async fn write_file(sftp: &SftpSession, path: &str, content: &str, overwrite: bool) -> Result<Value, OpError> {
    if content.len() > MAX_WRITE {
        return Err(OpError::new("BAD_PARAMS", "That is more than 5 MB: upload big files in EnvKit's SFTP panel instead."));
    }
    let old = files::stat_opt(sftp, path).await.map_err(failed)?;
    if old.as_ref().is_some_and(|m| m.is_dir()) {
        return Err(failed("That is a folder."));
    }
    if old.is_some() && !overwrite {
        return Err(refused("EXISTS", "That file already exists. Read it first, tell the user what changes, then call again with overwrite: true."));
    }
    let mut v = files::write(sftp, path, content, None, old.is_some())
        .await
        .map_err(|m| if m == "CONFLICT" { refused("EXISTS", "The file appeared while writing: read it, then call again with overwrite: true.") } else { failed(m) })?;
    v["created"] = json!(old.is_none());
    Ok(v)
}

/// One tool call on the server (no audit, no notice: `call` adds those).
pub async fn run_tool(root: &Path, mcp_on: bool, name: &str, a: &Value) -> Result<Value, OpError> {
    gate(root, mcp_on)?;
    if name == "ssh_list_servers" {
        return Ok(json!({ "servers": allowed(root).iter().map(Server::view).collect::<Vec<_>>() }));
    }
    let server = find(root, s(a, "server")?)?;
    match name {
        "ssh_run" => {
            let command = s(a, "command")?;
            if command.len() > MAX_COMMAND {
                return Err(OpError::new("BAD_PARAMS", "That command is too long (100 KB at most): write a script with ssh_write_file and run it."));
            }
            if a.get("pty").and_then(Value::as_bool) == Some(true) {
                return Err(OpError::new("BAD_PARAMS", "ssh_run has no terminal (pty): run the command non-interactively (e.g. `apt-get -y`, `--no-pager`, `| cat`)."));
            }
            let line = command_line(command, a.get("cwd").and_then(Value::as_str));
            let (c, _permit) = conn(root, &server).await?;
            let r = exec(&c.handle, &line, timeout_of(a)).await;
            *c.last.guard() = Instant::now();
            r
        }
        "ssh_read_file" | "ssh_write_file" | "ssh_list_dir" => {
            let (c, _permit) = conn(root, &server).await?;
            let sftp = c.sftp().await?;
            let path = remote_path(&sftp, a.get("path").and_then(Value::as_str).unwrap_or("~")).await;
            let r = match name {
                "ssh_read_file" => {
                    let max = a.get("maxBytes").and_then(Value::as_u64).map(|m| (m as usize).clamp(1, MAX_READ)).unwrap_or(MAX_READ);
                    read_file(&sftp, &path, a.get("base64").and_then(Value::as_bool) == Some(true), max).await
                }
                "ssh_write_file" => {
                    let content = a.get("content").and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", "missing string parameter \"content\""))?;
                    write_file(&sftp, &path, content, a.get("overwrite").and_then(Value::as_bool) == Some(true)).await
                }
                _ => files::list(&sftp, &path).await.map_err(failed),
            };
            *c.last.guard() = Instant::now();
            r
        }
        other => Err(OpError::new("UNKNOWN_OP", format!("no tool {other:?}"))),
    }
}

/// What the audit list says a call was about: the command (and folder) or the path.
pub fn detail_of(name: &str, a: &Value) -> String {
    let t = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let d = match name {
        "ssh_run" => match a.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()) {
            Some(c) => format!("{} (in {c})", t("command")),
            None => t("command"),
        },
        "ssh_list_servers" => String::new(),
        _ => Some(t("path")).filter(|p| !p.is_empty()).unwrap_or_else(|| "~".into()),
    };
    d.chars().take(1000).collect()
}

/// An MCP tool call: run, recorded in the audit list, and (a command or a write) a notice for
/// the window.
pub async fn call(engine: &Arc<Engine>, name: &str, a: Value) -> Result<Value, OpError> {
    let root = engine.data.root().to_path_buf();
    let started = Instant::now();
    let res = Box::pin(run_tool(&root, crate::api::mcp_setup::access_on(engine), name, &a)).await;
    let server = a.get("server").and_then(Value::as_str).map(str::to_string);
    let detail = detail_of(name, &a);
    let name_shown = server.as_deref().and_then(|id| name_of(&root, id));
    let mut entry = json!({
        "at": crate::services::installer::iso_now(),
        "tool": name,
        "server": server,
        "name": name_shown,
        "detail": detail,
        "ok": res.is_ok(),
        "durationMs": started.elapsed().as_millis() as u64,
    });
    match &res {
        Ok(v) if name == "ssh_run" => {
            entry["exitCode"] = v["exitCode"].clone();
            entry["timedOut"] = v["timedOut"].clone();
        }
        Ok(_) => {}
        Err(e) => {
            entry["code"] = json!(e.code);
            entry["error"] = json!(e.message.chars().take(300).collect::<String>());
        }
    }
    record(&root, &entry);
    if res.is_ok() && matches!(name, "ssh_run" | "ssh_write_file") {
        if let Some(id) = &server {
            if notice_due(&root, id) {
                engine.emit(Event::SshAi(json!({ "server": id, "name": name_shown, "tool": name, "detail": entry["detail"].as_str().unwrap_or("").chars().take(120).collect::<String>() })));
            }
        }
    }
    res
}

/// At most one notice per server every NOTICE_EVERY.
fn notice_due(root: &Path, id: &str) -> bool {
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let mut m = LAST.get_or_init(Mutex::default).guard();
    let key = format!("{}\0{id}", root.display());
    if m.get(&key).is_some_and(|t| t.elapsed() < NOTICE_EVERY) {
        return false;
    }
    m.insert(key, Instant::now());
    true
}

// ── the audit list (`<data>/ssh/ai-activity.jsonl`) ──────────────────────────

pub fn activity_file(root: &Path) -> PathBuf {
    super::dir(root).join("ai-activity.jsonl")
}

fn activity_lock() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

/// Appends one entry (owner-only file); past 1 MB only the newest ACTIVITY_KEEP stay.
pub fn record(root: &Path, entry: &Value) {
    use std::io::Write;
    let _g = activity_lock().guard();
    let path = activity_file(root);
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > ACTIVITY_MAX_BYTES) {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        // The newest entries that fit in half the size (and ACTIVITY_KEEP at most).
        let (mut kept, mut bytes) = (Vec::new(), 0u64);
        for l in text.lines().rev().take(ACTIVITY_KEEP) {
            bytes += l.len() as u64 + 1;
            if bytes > ACTIVITY_MAX_BYTES / 2 {
                break;
            }
            kept.push(l);
        }
        kept.reverse();
        let keep = kept.join("\n") + "\n";
        let _ = crate::base::atomic::write_atomic_mode(&path, keep.as_bytes(), Some(0o600));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(&path) {
        let _ = writeln!(f, "{entry}");
    }
}

/// The audit list, newest first: every server, or one (`server` = its id).
pub fn activity(root: &Path, server: Option<&str>, limit: usize) -> Vec<Value> {
    let text = std::fs::read_to_string(activity_file(root)).unwrap_or_default();
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| server.is_none_or(|id| v["server"].as_str() == Some(id)))
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(root: &Path, id: &str, allowed: bool) {
        store::upsert(root, store::from_input(&json!({ "id": id, "name": id, "host": "127.0.0.1", "port": 2222, "auth": "password", "aiAllowed": allowed })).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn gates_refuse_before_any_connection() {
        let d = tempfile::tempdir().unwrap();
        session(d.path(), "on", true);
        session(d.path(), "off", false);
        let run = |id: &str| json!({ "server": id, "command": "uptime" });
        // AI access off, then the SSH switch off: refused, whatever the server.
        for (mcp, name) in [(false, "ssh_list_servers"), (false, "ssh_run"), (true, "ssh_run"), (true, "ssh_list_servers")] {
            let e = run_tool(d.path(), mcp, name, &run("on")).await.unwrap_err();
            assert_eq!(e.code, "AI_SSH_OFF", "{mcp} {name}");
        }
        set_enabled(d.path(), true).unwrap();
        // Both on: only allowed sessions are listed, others refused with what to do.
        let l = run_tool(d.path(), true, "ssh_list_servers", &json!({})).await.unwrap();
        assert_eq!(l["servers"], json!([{ "id": "on", "name": "on", "host": "127.0.0.1", "port": 2222, "user": "root", "source": "session" }]));
        // A tagged session says its environment.
        store::upsert(d.path(), store::from_input(&json!({ "id": "on", "name": "on", "host": "127.0.0.1", "port": 2222, "auth": "password", "aiAllowed": true, "env": "production" })).unwrap()).unwrap();
        let l = run_tool(d.path(), true, "ssh_list_servers", &json!({})).await.unwrap();
        assert_eq!(l["servers"][0]["env"], json!({ "id": "production", "name": "Production", "warn": true }));
        let e = run_tool(d.path(), true, "ssh_run", &run("off")).await.unwrap_err();
        assert_eq!(e.code, "NOT_ALLOWED");
        assert!(e.message.contains("Let AI tools use this server"));
        assert_eq!(run_tool(d.path(), true, "ssh_read_file", &json!({ "server": "nope", "path": "/etc/hosts" })).await.unwrap_err().code, "NOT_FOUND");
        // A password asked each time (none saved): the user has to save it first.
        let e = run_tool(d.path(), true, "ssh_run", &run("on")).await.unwrap_err();
        assert_eq!(e.code, "NEEDS_USER", "{}", e.message);
        // pty is refused before connecting.
        assert_eq!(run_tool(d.path(), true, "ssh_run", &json!({ "server": "on", "command": "top", "pty": true })).await.unwrap_err().code, "BAD_PARAMS");
        // The master switch off again: refused again.
        set_enabled(d.path(), false).unwrap();
        assert_eq!(run_tool(d.path(), true, "ssh_list_servers", &json!({})).await.unwrap_err().code, "AI_SSH_OFF");
    }

    #[test]
    fn sessions_default_to_not_allowed() {
        let s = store::from_input(&json!({ "host": "h" })).unwrap();
        assert!(!s.ai_allowed);
        // An old sessions file (no field) reads as not allowed.
        let old: store::Session = serde_json::from_value(json!({ "id": "a", "name": "a", "host": "h" })).unwrap();
        assert!(!old.ai_allowed);
    }

    #[test]
    fn output_is_capped_on_a_char_boundary() {
        let mut c = Capped::new(5);
        c.push("abcé".as_bytes()); // 5 bytes: fits
        assert!(!c.truncated());
        assert_eq!(c.text(), "abcé");
        let mut c = Capped::new(4);
        c.push("abcé".as_bytes());
        c.push(b"more");
        assert!(c.truncated());
        assert_eq!(c.text(), "abc");
        assert_eq!(utf8_prefix(&[0xff, b'a']), "\u{fffd}a");
    }

    #[test]
    fn timeouts_and_command_lines() {
        assert_eq!(timeout_of(&json!({})), Duration::from_secs(60));
        assert_eq!(timeout_of(&json!({ "timeout": 9999 })), Duration::from_secs(600));
        assert_eq!(timeout_of(&json!({ "timeout": 0 })), Duration::from_secs(1));
        assert_eq!(command_line("ls -la", Some("/srv/my app")), "cd -- '/srv/my app' && ls -la");
        assert_eq!(command_line("ls", Some("")), "ls");
        assert_eq!(detail_of("ssh_run", &json!({ "command": "ls", "cwd": "/srv" })), "ls (in /srv)");
        assert_eq!(detail_of("ssh_list_dir", &json!({})), "~");
    }

    #[test]
    fn audit_list_newest_first_and_bounded() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..3 {
            record(d.path(), &json!({ "server": if i == 1 { "b" } else { "a" }, "detail": format!("c{i}") }));
        }
        let all = activity(d.path(), None, 10);
        assert_eq!(all.iter().map(|v| v["detail"].as_str().unwrap()).collect::<Vec<_>>(), ["c2", "c1", "c0"]);
        assert_eq!(activity(d.path(), Some("a"), 10).len(), 2);
        assert_eq!(activity(d.path(), None, 1).len(), 1);
        // Past 1 MB the file is cut to the newest entries.
        let big = "x".repeat(2000);
        for _ in 0..600 {
            record(d.path(), &json!({ "server": "a", "detail": big }));
        }
        assert!(std::fs::metadata(activity_file(d.path())).unwrap().len() <= ACTIVITY_MAX_BYTES + 4096);
    }

    #[test]
    fn unreadable_ai_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let file = file(d.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        set_enabled(d.path(), true).unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }
}
