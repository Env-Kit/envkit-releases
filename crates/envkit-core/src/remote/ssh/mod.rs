//! Servers → the SSH section (MobaXterm-like): saved sessions, terminal tabs over one russh
//! connection each, the SFTP panel that follows the terminal's folder, transfers.
//!
//! Window-only: every `ssh.*` / `sftp.*` op is refused on any envkitd connection that hasn't
//! shown the window's per-launch token (`shell.hello`, envkitd server.rs): not the CLI, not MCP,
//! not an AI agent. None is in MCP's published list (a test pins it), none is sent to telemetry,
//! failures aren't error-reported, and the daemon's log doesn't get their messages (host names
//! identify customers).
//!
//! The one way in for AI tools is ai.rs: MCP's own `ssh_*` tools, each refused unless the user
//! allowed that server (and AI access to SSH at all) here in the window.

pub mod ai;
pub mod ekx;
pub mod files;
pub mod find;
pub mod headless;
pub mod known_hosts;
pub mod layout;
pub mod manager;
pub mod osc7;
pub mod ring;
pub mod rpath;
pub mod secrets;
pub mod snippets;
pub mod stats;
pub mod store;
pub mod transfer;
pub mod transport;
pub mod tunnels;
pub mod wrapper;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::services::supervisor::Event;

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("ssh.sessions", "Servers (SSH): the saved sessions (no secrets) and their groups", false, &[]),
    op("ssh.saveSession", "Servers (SSH): add or edit a session (name, host, port, user = root by default, auth envkit | keyFile | password | agent, group, jumpId = connect through that saved session first, …); a password/passphrase given is kept only in the OS credential store, null forgets it", true, &["session:json", "password:string|null?", "passphrase:string|null?"]),
    op("ssh.deleteSession", "Servers (SSH): forget a session, its saved password/passphrase and the snippets only it had", true, &["id"]),
    op("ssh.moveSessions", "Servers (SSH): move sessions (dragged, or Move to group…) into a group (null = ungrouped), in the given order, just before beforeId there (at the end without it; shown = the group's ids as drawn); the group's sessions keep that order from then on: {moved}", true, &["ids:array", "group:string|null", "beforeId?", "shown:array?"]),
    op("ssh.saveEnv", "Servers (SSH): add or edit a custom environment tag (name up to 40 characters, color, warn = mark its tabs and confirm before a snippet runs)", true, &["env:json"]),
    op("ssh.deleteEnv", "Servers (SSH): delete a custom environment tag; its sessions get none (built-ins can't be deleted)", true, &["id"]),
    op("ssh.snippets", "Servers (SSH): the saved command snippets ({snippets}: name, body, description, scope global | group | session, run)", false, &[]),
    op("ssh.saveSnippet", "Servers (SSH): add or edit a command snippet (name up to 80 characters, body up to 16 KB, scope {kind: global | group + group | session + sessionId}, run = press Enter after inserting)", true, &["snippet:json"]),
    op("ssh.deleteSnippet", "Servers (SSH): delete a command snippet", true, &["id"]),
    op("ssh.importConfig", "Servers (SSH): add the Host blocks of ~/.ssh/config that aren't sessions yet, linking ProxyJump (and a basic ProxyCommand ssh -W %h:%p) to jump host sessions: {added, skipped, jumpsLinked?, unsupportedProxy?}", true, &[]),
    op("ssh.importSessions", "Servers (SSH): add the sessions of a file ssh.exportSessions wrote (the path from the window's Open dialog). An encrypted file needs passphrase (NEEDS_PASSPHRASE without one; a wrong one and a damaged file give the same message). Without onConflict and with sessions already here (same host, port, user) nothing is added: {conflicts, needsChoice}. onConflict skip | replace | copy: {added, replaced?, skipped, secretsSaved?, secretsNotSaved?, snippetsAdded?, snippetsSkipped?}", true, &["path", "passphrase?", "onConflict?"]),
    op("ssh.exportSessions", "Servers (SSH): write the sessions and snippets to a file (the path from the window's Save dialog). Without passphrase: JSON without any secret. With passphrase (10 characters or more): encrypted (.ekx, argon2id + XChaCha20-Poly1305), with includeSecrets the saved passwords and passphrases, with includeKeys the private key files' contents: {ok, path, encrypted, withoutSecret?}", true, &["path", "passphrase?", "includeSecrets:boolean?", "includeKeys:boolean?"]),
    op("ssh.tunnels", "Servers (SSH): the port forwards that run now ({runs: [{sessionId, tunnelId, phase waiting | starting | listening | failed, error, lastError, clients, served}], conns: [{sessionId, state}]}); the saved ones are each session's tunnels in ssh.sessions", false, &[]),
    op("ssh.saveTunnel", "Servers (SSH): add or edit a session's port forward (kind local | remote | dynamic, name, bindHost = 127.0.0.1 by default, bindPort, targetHost, targetPort; a running one must be stopped first). A bindHost other than loopback needs allowNonLoopback: true (after the user confirmed)", true, &["sessionId", "tunnel:json", "allowNonLoopback:boolean?"]),
    op("ssh.deleteTunnel", "Servers (SSH): stop and forget a session's port forward", true, &["sessionId", "tunnelId"]),
    op("ssh.startTunnel", "Servers (SSH): start a port forward: the session's tunnel connection signs in (the progress and its questions in ssh.tunnels conns), then it listens", true, &["sessionId", "tunnelId", "password?", "passphrase?", "save:boolean?", "hop:integer?"]),
    op("ssh.stopTunnel", "Servers (SSH): stop a port forward (the session's tunnel connection closes with its last one)", true, &["sessionId", "tunnelId"]),
    op("ssh.tunnelHostKey", "Servers (SSH): trust (or not) the host key a session's tunnel connection asks about; a changed key needs replace", true, &["sessionId", "trust:boolean", "replace:boolean?"]),
    op("ssh.connect", "Servers (SSH): open a terminal tab on a session (or quick-connect fields) and start connecting: {tab}; progress comes on the tab's attach stream", true, &["sessionId?", "quick:json?", "password?", "passphrase?", "save:boolean?", "hop:integer?", "cols:integer?", "rows:integer?"]),
    op("ssh.reconnect", "Servers (SSH): connect a closed tab again (a new shell)", true, &["tab", "password?", "passphrase?", "save:boolean?", "hop:integer?"]),
    op("ssh.tabs", "Servers (SSH): the open terminal tabs and their state", false, &[]),
    op("ssh.close", "Servers (SSH): close a terminal tab (its connection and transfers end)", true, &["tab"]),
    op("ssh.layout", "Servers (SSH): how the open tabs are arranged: {rev, groups: [{id, tree, focus, zoom?}], windows: {label: [groupId]}, titles: {tab: name}}; a tree is {pane: tab} or {dir: row|col, ratio, a, b}; a tab in no group is a group of its own", false, &[]),
    op("ssh.setLayout", "Servers (SSH): store the window's arrangement of the tabs (same shape as ssh.layout); CONFLICT when rev is not the current one (read it again and re-apply)", true, &["rev:integer", "groups:array", "windows:object?", "titles:object?"]),
    op("ssh.hostKeyAnswer", "Servers (SSH): trust (or not) the host key a connecting tab asks about; a changed key needs replace", true, &["tab", "trust:boolean", "replace:boolean?"]),
    op("ssh.ping", "Servers (SSH): the connection's round-trip time in ms", false, &["tab"]),
    op("ssh.stats", "Servers (SSH): the server status row's numbers for a tab (Linux servers; one short read-only command on its connection, never the terminal): {supported, reason?, os, host, user, cpu, cpuHistory, load1, mem: {used, total}, swap, net: {rx, tx} bytes/s, uptimeS, disks: [{mount, usedPct, usedKb, sizeKb}], at}; nulls until known; supported false with reason notLinux | noExec | failed | off", false, &["tab"]),
    op("ssh.prefs", "Servers (SSH): the section's switches ({serverStats})", false, &[]),
    op("ssh.setPrefs", "Servers (SSH): change the section's switches (serverStats: the server status row under each terminal)", true, &["serverStats:boolean?"]),
    op("ssh.cd", "Servers (SSH): type `cd -- '<path>'` into the tab's terminal", true, &["tab", "path"]),
    op("sftp.list", "Servers (SSH): a remote folder's entries over the tab's SFTP (default: the terminal's folder, else home)", false, &["tab", "path?"]),
    op("sftp.mkdir", "Servers (SSH): make a folder", true, &["tab", "dir", "name"]),
    op("sftp.rename", "Servers (SSH): rename or move a file or folder (never over an existing one)", true, &["tab", "from", "to"]),
    op("sftp.remove", "Servers (SSH): delete a file, link or folder tree; a system folder or home needs typed = its path", true, &["tab", "path", "typed?"]),
    op("sftp.upload", "Servers (SSH): upload local files/folders into a remote folder; existing names come back as conflicts unless overwrite", true, &["tab", "paths:array", "dir", "overwrite:boolean?"]),
    op("sftp.download", "Servers (SSH): download a remote file to the local path picked in the Save dialog, or a file or folder into the local folder localDir (under a free name there)", true, &["tab", "path", "localPath?", "localDir?"]),
    op("sftp.read", "Servers (SSH): a remote file for the editor: its text (UTF-8, up to 5 MB), or with image its bytes in base64 (up to 15 MB); binary/tooLarge otherwise; with size, mtime, perm", false, &["tab", "path", "image:boolean?"]),
    op("sftp.readRange", "Servers (SSH): a part of a remote file's bytes for the viewer (media, PDF, fonts, hex): base64 from offset, at most length (4 MB per call); with size, mtime, perm, eof", false, &["tab", "path", "offset:integer?", "length:integer?"]),
    op("sftp.archive", "Servers (SSH): the entries of a zip / tar(.gz/.bz2/.xz) / .gz archive on the server (unzip -l, tar -tvf, gzip -l over the tab's connection; read-only): {kind, entries: [{name, size, dir}], truncated}", false, &["tab", "path"]),
    op("sftp.extract", "Servers (SSH): extract a zip / tar / .gz archive into its own folder on the server, never over an existing file: {dir, output}", true, &["tab", "path"]),
    op("sftp.write", "Servers (SSH): save the editor's text over a remote file (temp file + rename, or in place when it would lose its owner or group; permissions kept); CONFLICT when it changed since mtime/size unless force; a new file passes isNew", true, &["tab", "path", "text", "mtime:integer|null?", "size:integer?", "isNew:boolean?", "force:boolean?"]),
    op("sftp.newFile", "Servers (SSH): make an empty file (never over an existing one)", true, &["tab", "dir", "name"]),
    op("sftp.duplicate", "Servers (SSH): copy a file next to itself as `name copy.ext`", true, &["tab", "path"]),
    op("sftp.chmod", "Servers (SSH): change the mode (and owner/group: numeric ids) of files and folders; recursive applies fileMode/dirMode to what is inside the folders; symlinks are skipped", true, &["tab", "paths:array", "mode:integer?", "recursive:boolean?", "fileMode:integer?", "dirMode:integer?", "uid:integer?", "gid:integer?"]),
    op("sftp.owners", "Servers (SSH): the server's users and groups (names and ids) and whether the login is root, for the Permissions dialog", false, &["tab"]),
    op("sftp.copy", "Servers (SSH): copy files and folders into a folder on the same server (cp -a there, else over SFTP); an existing name gets `name copy`", true, &["tab", "paths:array", "dir"]),
    op("sftp.transfers", "Servers (SSH): the transfer list", false, &[]),
    op("sftp.cancel", "Servers (SSH): cancel a transfer (its partial file is deleted)", true, &["id"]),
    op("sftp.pause", "Servers (SSH): pause a queued or running transfer (the partial file stays)", true, &["id"]),
    op("sftp.resume", "Servers (SSH): continue a paused transfer where it stopped", true, &["id"]),
    op("sftp.retry", "Servers (SSH): try a failed or cancelled transfer again (continues a partial file where it can)", true, &["id"]),
    op("sftp.clearTransfers", "Servers (SSH): drop finished transfers from the list", true, &[]),
    op("ssh.publicKey", "Servers (SSH): the public line of EnvKit's own key, for a server's authorized_keys (the key is made the first time): {publicKey}", true, &[]),
    op("ssh.aiSettings", "Servers (SSH): whether AI tools may use SSH servers over MCP ({enabled, mcpEnabled}), and the servers allowed one by one that aren't saved sessions", false, &[]),
    op("ssh.setAiAccess", "Servers (SSH): turn \"Let AI tools use SSH servers\" on or off (each server is allowed on its own as well)", true, &["enabled:boolean"]),
    op("ssh.aiActivity", "Servers (SSH): what AI tools did on the servers (newest first; one server's with server = its id)", false, &["server?", "limit:integer?"]),
];

pub fn handles(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

/// Ops only the window's own connection may call (and which never reach logs or telemetry):
/// the SSH section's, the Files page's (vfs/ops.rs) and the Secrets vault's (vault.rs).
pub fn window_only(name: &str) -> bool {
    name.starts_with("ssh.") || name.starts_with("sftp.") || name.starts_with("files.") || name.starts_with("xfer.") || crate::app::vault::is_op(name)
}

/// Ops whose parameters and failures name the user's servers (or carry their commands): the SSH
/// section's and the AI tools'. Kept out of the daemon's log, telemetry and error reports.
pub fn private_op(name: &str) -> bool {
    window_only(name) || ai::is_tool(name)
}

/// `<data>/ssh`.
pub fn dir(data_root: &Path) -> PathBuf {
    data_root.join("ssh")
}

fn token_file(data_root: &Path) -> PathBuf {
    crate::DataDir::new(data_root).run().join("window.token")
}

/// This daemon's window token: made at start, written owner-only to `<data>/run/window.token`
/// for the window (which runs as the same user) to present with `shell.hello`.
pub fn window_token(data_root: &Path) -> String {
    static T: OnceLock<String> = OnceLock::new();
    T.get_or_init(|| {
        let t = crate::base::broker_protocol::random_hex(24);
        let f = token_file(data_root);
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = crate::base::atomic::write_atomic_mode(&f, t.as_bytes(), Some(0o600)) {
            tracing::warn!("could not write the window token: {e}");
        }
        t
    })
    .clone()
}

/// The token a window reads (None before the daemon wrote one).
pub fn read_window_token(data_root: &Path) -> Option<String> {
    std::fs::read_to_string(token_file(data_root)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn token_matches(data_root: &Path, presented: &str) -> bool {
    let ours = window_token(data_root);
    // Constant-time enough for a local token: compare all bytes.
    ours.len() == presented.len() && ours.bytes().zip(presented.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

fn s<'a>(p: &'a Value, k: &str) -> Result<&'a str, OpError> {
    p.get(k).and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {k:?}")))
}

fn failed(m: impl Into<String>) -> OpError {
    OpError::new("FAILED", m)
}

/// A list of strings (`paths`), the empty ones dropped.
fn str_list(p: &Value, k: &str) -> Vec<String> {
    p.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

fn opt_str(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string)
}

fn secrets_of(p: &Value) -> manager::Secrets {
    manager::Secrets {
        password: opt_str(p, "password"),
        passphrase: opt_str(p, "passphrase"),
        save: p.get("save").and_then(Value::as_bool).unwrap_or(false),
        hop: p.get("hop").and_then(Value::as_u64).map(|h| h.min(store::MAX_JUMPS as u64) as usize),
    }
}

pub(crate) fn sessions_view(root: &Path) -> Value {
    let extra = crate::extensions::active().map(|x| (x.servers.list)(root)).unwrap_or_default();
    let f = store::load(root);
    let mut groups: Vec<String> = f.sessions.iter().filter_map(|s| s.group.clone()).collect();
    groups.sort_by_key(|g| g.to_lowercase());
    groups.dedup();
    // A jump host that is gone (`jumpMissing`), and the sessions connecting through this one
    // (`usedAsJumpBy`, names), so the window can say so before a delete.
    let sessions: Vec<Value> = f
        .sessions
        .iter()
        .map(|s| {
            let mut v = json!(s);
            if s.jump_id.as_ref().is_some_and(|j| !f.sessions.iter().any(|x| &x.id == j)) {
                v["jumpMissing"] = json!(true);
            }
            let users: Vec<&str> = f.sessions.iter().filter(|x| x.jump_id.as_deref() == Some(s.id.as_str())).map(|x| x.name.as_str()).collect();
            if !users.is_empty() {
                v["usedAsJumpBy"] = json!(users);
            }
            v
        })
        .collect();
    let mut view = json!({ "sessions": sessions, "groups": groups, "envs": f.envs });
    if let Some(v) = view.as_object_mut() {
        v.extend(extra);
    }
    view
}

/// What an encrypted export is written with (tiny in unit tests, which run unoptimised).
#[cfg(not(test))]
const EXPORT_KDF: ekx::Kdf = ekx::DEFAULT_KDF;
#[cfg(test)]
const EXPORT_KDF: ekx::Kdf = ekx::Kdf { m: 64, t: 1, p: 1 };

/// A non-empty string parameter, kept in a buffer that is wiped when dropped.
fn secret_param(p: &Value, k: &str) -> Option<zeroize::Zeroizing<String>> {
    p.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(|x| zeroize::Zeroizing::new(x.to_string()))
}

/// Servers → ⋯ → Export: plain JSON, or encrypted with the passphrase (and then, if asked, the
/// saved passwords/passphrases and the private key files). Written atomically, 0600.
async fn export_sessions(root: &Path, p: &Value) -> Result<Value, OpError> {
    let path = PathBuf::from(s(p, "path")?);
    let flag = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
    let (with_secrets, with_keys) = (flag("includeSecrets"), flag("includeKeys"));
    let passphrase = secret_param(p, "passphrase");
    if passphrase.is_none() && (with_secrets || with_keys) {
        return Err(failed("Passwords and keys are only exported encrypted: enter a passphrase."));
    }
    if passphrase.as_ref().is_some_and(|x| x.chars().count() < ekx::MIN_PASSPHRASE) {
        return Err(failed(format!("Use a passphrase of at least {} characters.", ekx::MIN_PASSPHRASE)));
    }
    let snips = snippets::load(root).map_err(failed)?.snippets;
    let f = store::load(root);
    let mut without = 0usize;
    let mut v = store::export_with(&f, &snips, &mut |sess, v| {
        let mut missing = false;
        if with_secrets {
            for (has, kind, key) in [(sess.has_password, secrets::Kind::Password, "password"), (sess.has_passphrase, secrets::Kind::Passphrase, "passphrase")] {
                if !has {
                    continue;
                }
                match secrets::get(root, &sess.id, kind) {
                    Ok(Some(x)) if !x.is_empty() => v[key] = json!(x),
                    _ => missing = true,
                }
            }
        }
        if with_keys && sess.auth == store::AuthKind::KeyFile {
            let key = sess.key_path.as_deref().map(Path::new);
            let text = key.and_then(|k| std::fs::metadata(k).ok().filter(|m| m.len() <= store::MAX_KEY_FILE as u64).and_then(|_| std::fs::read_to_string(k).ok()));
            match (key, text.map(zeroize::Zeroizing::new)) {
                (Some(k), Some(pem)) if store::looks_like_private_key(&pem) => {
                    let name = k.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    v["keyFile"] = json!({ "name": name, "pem": pem.as_str() });
                }
                _ => missing = true,
            }
        }
        without += usize::from(missing);
    });
    let bytes: zeroize::Zeroizing<Vec<u8>> = match passphrase {
        None => zeroize::Zeroizing::new(serde_json::to_vec_pretty(&v).map_err(|e| failed(e.to_string()))?),
        Some(pass) => {
            let plain = zeroize::Zeroizing::new(serde_json::to_vec(&v).map_err(|e| failed(e.to_string()))?);
            ekx::wipe(&mut v);
            let text = tokio::task::spawn_blocking(move || ekx::seal(&plain, &pass, EXPORT_KDF)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)?;
            zeroize::Zeroizing::new(text.into_bytes())
        }
    };
    crate::base::atomic::write_atomic_mode(&path, &bytes, Some(0o600)).map_err(|e| failed(format!("Could not write the file ({e}).")))?;
    let encrypted = p.get("passphrase").and_then(Value::as_str).is_some_and(|x| !x.is_empty());
    let mut out = json!({ "ok": true, "path": path, "encrypted": encrypted });
    if with_secrets || with_keys {
        out["withoutSecret"] = json!(without);
    }
    Ok(out)
}

/// Servers → ⋯ → Import: a plain or encrypted export. Asks (needsChoice) before touching
/// sessions already here unless onConflict says what to do.
async fn import_sessions(root: &Path, p: &Value) -> Result<Value, OpError> {
    let path = PathBuf::from(s(p, "path")?);
    if std::fs::metadata(&path).map(|m| m.len() > ekx::MAX_FILE).unwrap_or(false) {
        return Err(failed("That file is too big for an EnvKit SSH sessions export."));
    }
    let text = zeroize::Zeroizing::new(std::fs::read_to_string(&path).map_err(|e| failed(format!("Could not read the file ({e}).")))?);
    let mode = match p.get("onConflict").and_then(Value::as_str) {
        None | Some("") => None,
        Some(m) => Some(store::OnConflict::parse(m).ok_or_else(|| failed("onConflict is skip, replace or copy."))?),
    };
    let encrypted = ekx::looks_encrypted(&text);
    let mut v: Value = if encrypted {
        let Some(pass) = secret_param(p, "passphrase") else {
            return Err(OpError::new("NEEDS_PASSPHRASE", "This export is encrypted: enter its passphrase."));
        };
        let plain = tokio::task::spawn_blocking(move || ekx::open(&text, &pass)).await.map_err(|e| failed(e.to_string()))?.map_err(|m| OpError::new("BAD_PASSPHRASE", m))?;
        serde_json::from_slice(&plain).map_err(|_| OpError::new("BAD_PASSPHRASE", ekx::DAMAGED))?
    } else {
        serde_json::from_str(&text).map_err(|_| failed("That file isn't an EnvKit SSH sessions export (envkit-ssh-sessions.json)."))?
    };
    let conflicts = if mode.is_none() { store::import_conflicts(root, &v) } else { 0 };
    let res = match mode {
        None if conflicts > 0 => Ok(json!({ "conflicts": conflicts, "needsChoice": true })),
        _ => {
            let mut save = |id: &str, kind: secrets::Kind, x: &str| secrets::set(root, id, kind, x);
            let saver: Option<store::SaveSecret<'_>> = if encrypted { Some(&mut save) } else { None };
            let r = store::import_export_with(root, &v, mode.unwrap_or(store::OnConflict::Skip), saver).map_err(failed);
            // A replaced session's running tunnels that the file removed or changed stop.
            if r.is_ok() && mode == Some(store::OnConflict::Replace) {
                let t = tunnels::tunnels(root);
                for sid in t.running_sessions() {
                    t.stop_unsaved(&sid).await;
                }
            }
            r
        }
    };
    ekx::wipe(&mut v);
    res
}

/// The ops that change the saved sessions list (sessions, groups, environment tags, snippets):
/// each one that succeeds tells every window (`servers.sshSessions`), so a window shows a
/// session added in another window, by the CLI or by an AI client without a reload.
pub fn changes_sessions(name: &str) -> bool {
    matches!(
        name,
        "ssh.saveSession" | "ssh.deleteSession" | "ssh.moveSessions" | "ssh.saveEnv" | "ssh.deleteEnv" | "ssh.saveSnippet" | "ssh.deleteSnippet" | "ssh.importConfig" | "ssh.importSessions" | "ssh.saveTunnel" | "ssh.deleteTunnel"
    )
}

pub async fn call(engine: &Arc<Engine>, name: &str, p: Value) -> Result<Value, OpError> {
    let res = call_op(engine, name, p).await;
    if res.is_ok() && changes_sessions(name) {
        engine.emit(Event::SshSessions(json!({ "op": name })));
    }
    res
}

async fn call_op(engine: &Arc<Engine>, name: &str, p: Value) -> Result<Value, OpError> {
    let root = engine.data.root().to_path_buf();
    let mgr = manager::manager(&root);
    // A sign-in (here or in Files) writes "Last connected": the windows list the sessions again.
    mgr.set_sessions_hook(|| {
        let weak = Arc::downgrade(engine);
        Arc::new(move || {
            if let Some(e) = weak.upgrade() {
                e.emit(Event::SshSessions(json!({ "op": "connected" })));
            }
        })
    });
    let tab = |p: &Value| -> Result<Arc<manager::Tab>, OpError> { mgr.tab(s(p, "tab")?).map_err(|m| OpError::new("NOT_FOUND", m)) };
    let sftp_of = |t: Arc<manager::Tab>| async move { t.sftp().await.map_err(failed) };
    // The editor, viewer and Permissions dialog serve the Files page too: there `tab` is a Files
    // connection (`ssh:<session id>`, headless.rs).
    let any_sftp = |p: &Value| {
        let id = p.get("tab").and_then(Value::as_str).unwrap_or_default().to_string();
        let (mgr, root) = (mgr.clone(), root.clone());
        async move {
            if headless::session_of(&id).is_some() {
                let c = crate::remote::vfs::ops::hub(&root).conn(&id).ok_or_else(|| OpError::new("NOT_CONNECTED", "The server isn't open in Files."))?;
                return c.sftp().await.map_err(failed);
            }
            mgr.tab(&id).map_err(|m| OpError::new("NOT_FOUND", m))?.sftp().await.map_err(failed)
        }
    };
    match name {
        "ssh.sessions" => Ok(sessions_view(&root)),
        "ssh.saveSession" => {
            let input = p.get("session").cloned().unwrap_or(Value::Null);
            let sess = store::upsert(&root, store::from_input(&input).map_err(failed)?).map_err(failed)?;
            for (key, kind) in [("password", secrets::Kind::Password), ("passphrase", secrets::Kind::Passphrase)] {
                match p.get(key) {
                    Some(Value::String(v)) if !v.is_empty() => {
                        secrets::set(&root, &sess.id, kind, v).map_err(failed)?;
                        store::set_flags(&root, &sess.id, |x| if kind == secrets::Kind::Password { x.has_password = true } else { x.has_passphrase = true }).map_err(failed)?;
                    }
                    Some(Value::Null) => {
                        secrets::delete(&root, &sess.id, kind).map_err(failed)?;
                        store::set_flags(&root, &sess.id, |x| if kind == secrets::Kind::Password { x.has_password = false } else { x.has_passphrase = false }).map_err(failed)?;
                    }
                    _ => {}
                }
            }
            Ok(json!(store::get(&root, &sess.id)))
        }
        "ssh.deleteSession" => {
            let id = s(&p, "id")?;
            let _ = secrets::delete(&root, id, secrets::Kind::Password);
            let _ = secrets::delete(&root, id, secrets::Kind::Passphrase);
            tunnels::tunnels(&root).stop_session(id).await;
            let removed = store::remove(&root, id).map_err(failed)?;
            // Its own snippets go too (an unreadable snippets file is left as it is).
            let _ = snippets::remove_for_session(&root, id);
            Ok(json!({ "removed": removed }))
        }
        "ssh.tunnels" => Ok(tunnels::tunnels(&root).view()),
        "ssh.saveTunnel" => {
            let t = tunnels::from_input(p.get("tunnel").unwrap_or(&Value::Null)).map_err(failed)?;
            // 0.0.0.0 / :: only after the window's confirm box said yes.
            let allow = p.get("allowNonLoopback").and_then(Value::as_bool).unwrap_or(false);
            Ok(json!(tunnels::save(&root, s(&p, "sessionId")?, t, allow).map_err(failed)?))
        }
        "ssh.deleteTunnel" => Ok(json!({ "removed": tunnels::delete(&root, s(&p, "sessionId")?, s(&p, "tunnelId")?).await.map_err(failed)? })),
        "ssh.startTunnel" => {
            tunnels::tunnels(&root).start(s(&p, "sessionId")?, s(&p, "tunnelId")?, secrets_of(&p)).await.map_err(failed)?;
            Ok(json!({ "ok": true }))
        }
        "ssh.stopTunnel" => {
            tunnels::tunnels(&root).stop(s(&p, "sessionId")?, s(&p, "tunnelId")?).await;
            Ok(json!({ "ok": true }))
        }
        "ssh.tunnelHostKey" => {
            let replace = p.get("replace").and_then(Value::as_bool).unwrap_or(false);
            tunnels::tunnels(&root).answer_host_key(s(&p, "sessionId")?, p.get("trust").and_then(Value::as_bool).unwrap_or(false), replace).map_err(failed)?;
            Ok(json!({ "ok": true }))
        }
        "ssh.moveSessions" => {
            let ids = str_list(&p, "ids");
            if ids.is_empty() {
                return Err(OpError::new("BAD_PARAMS", "missing parameter \"ids\""));
            }
            let group = match p.get("group") {
                Some(Value::String(g)) => Some(g.as_str()),
                Some(Value::Null) => None,
                _ => return Err(OpError::new("BAD_PARAMS", "missing parameter \"group\" (a name, or null for ungrouped)")),
            };
            let before = p.get("beforeId").and_then(Value::as_str).filter(|b| !b.is_empty());
            Ok(json!({ "moved": store::move_sessions(&root, &ids, group, before, &str_list(&p, "shown")).map_err(failed)? }))
        }
        "ssh.saveEnv" => Ok(json!(store::save_env(&root, store::env_from_input(p.get("env").unwrap_or(&Value::Null)).map_err(failed)?).map_err(failed)?)),
        "ssh.deleteEnv" => Ok(json!({ "removed": store::delete_env(&root, s(&p, "id")?).map_err(failed)? })),
        "ssh.snippets" => Ok(json!({ "snippets": snippets::load(&root).map_err(failed)?.snippets })),
        "ssh.saveSnippet" => {
            let snip = snippets::from_input(p.get("snippet").unwrap_or(&Value::Null)).map_err(failed)?;
            if let snippets::Scope::Session { session_id } = &snip.scope {
                if store::get(&root, session_id).is_none() {
                    return Err(failed("That session no longer exists: pick another place for the snippet."));
                }
            }
            Ok(json!(snippets::upsert(&root, snip).map_err(failed)?))
        }
        "ssh.deleteSnippet" => Ok(json!({ "removed": snippets::remove(&root, s(&p, "id")?).map_err(failed)? })),
        "ssh.importConfig" => {
            let home = crate::base::paths::home_dir();
            let text = std::fs::read_to_string(home.join(".ssh").join("config")).map_err(|_| failed("There is no ~/.ssh/config to import."))?;
            store::import_ssh_config(&root, &store::parse_ssh_config(&text, &home)).map_err(failed)
        }
        "ssh.importSessions" => import_sessions(&root, &p).await,
        "ssh.exportSessions" => export_sessions(&root, &p).await,
        "ssh.connect" => {
            let target = manager::target_from(&root, &p).map_err(failed)?;
            let n = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d) as u32;
            Ok(json!({ "tab": mgr.open(target, secrets_of(&p), n("cols", 120), n("rows", 32)) }))
        }
        "ssh.reconnect" => mgr.reconnect(s(&p, "tab")?, secrets_of(&p)).map(|_| json!({ "ok": true })).map_err(failed),
        "ssh.tabs" => Ok(json!(mgr.tabs())),
        "ssh.close" => {
            let closed = mgr.close(s(&p, "tab")?).await;
            // Its pane goes from the layout (a split with one side left becomes that side).
            let (doc, changed) = layout::get(&root, &|t| mgr.tab(t).is_ok());
            if changed {
                engine.emit(Event::SshLayout(json!(doc)));
            }
            Ok(json!({ "closed": closed }))
        }
        "ssh.layout" => {
            let (doc, changed) = layout::get(&root, &|t| mgr.tab(t).is_ok());
            if changed {
                engine.emit(Event::SshLayout(json!(doc)));
            }
            Ok(json!(doc))
        }
        "ssh.setLayout" => {
            let doc = json!(layout::set(&root, &p, &|t| mgr.tab(t).is_ok())?);
            engine.emit(Event::SshLayout(doc.clone()));
            Ok(doc)
        }
        "ssh.hostKeyAnswer" => {
            let b = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
            mgr.answer_host_key(s(&p, "tab")?, b("trust"), b("replace")).map(|_| json!({ "ok": true })).map_err(failed)
        }
        "ssh.ping" => Ok(json!({ "ms": tab(&p)?.ping().await })),
        "ssh.stats" => {
            let on = store::prefs(&root).server_stats;
            tab(&p)?.stats(on).await.map_err(failed)
        }
        "ssh.prefs" => Ok(json!(store::prefs(&root))),
        "ssh.setPrefs" => Ok(json!(store::set_prefs(&root, &p).map_err(failed)?)),
        "ssh.cd" => {
            tab(&p)?.cd(s(&p, "path")?);
            Ok(json!({ "ok": true }))
        }
        "sftp.list" => {
            let t = tab(&p)?;
            let path = opt_str(&p, "path").or_else(|| t.cwd());
            let sftp = sftp_of(t.clone()).await?;
            let path = path.or_else(|| t.home()).unwrap_or_else(|| ".".into());
            let mut v = files::list(&sftp, &path).await.map_err(failed)?;
            v["home"] = json!(t.home());
            Ok(v)
        }
        "sftp.mkdir" => {
            let sftp = sftp_of(tab(&p)?).await?;
            files::mkdir(&sftp, s(&p, "dir")?, s(&p, "name")?).await.map_err(failed)
        }
        "sftp.rename" => {
            let sftp = sftp_of(tab(&p)?).await?;
            files::rename(&sftp, s(&p, "from")?, s(&p, "to")?).await.map_err(failed)
        }
        "sftp.remove" => {
            let t = tab(&p)?;
            let sftp = sftp_of(t.clone()).await?;
            files::remove(&sftp, s(&p, "path")?, t.home().as_deref(), p.get("typed").and_then(Value::as_str)).await.map_err(|m| if m == "PROTECTED" { OpError::new("PROTECTED", "This is a system folder or the home folder: type its path to delete it.") } else { failed(m) })
        }
        "sftp.upload" => {
            let t = tab(&p)?;
            let sftp = sftp_of(t.clone()).await?;
            let dir = rpath::normalize(s(&p, "dir")?);
            let locals: Vec<PathBuf> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect()).unwrap_or_default();
            if locals.is_empty() {
                return Err(OpError::new("BAD_PARAMS", "Nothing to upload."));
            }
            if p.get("overwrite").and_then(Value::as_bool) != Some(true) {
                let mut conflicts = Vec::new();
                for l in &locals {
                    if let Some(n) = l.file_name().map(|n| n.to_string_lossy().to_string()) {
                        if sftp.try_exists(rpath::join(&dir, &n).as_str()).await.unwrap_or(false) {
                            conflicts.push(n);
                        }
                    }
                }
                if !conflicts.is_empty() {
                    return Ok(json!({ "conflicts": conflicts, "ids": [] }));
                }
            }
            let (mkdirs, jobs) = tokio::task::spawn_blocking(move || transfer::plan_upload(&locals, &dir)).await.map_err(|e| failed(e.to_string()))?;
            for d in &mkdirs {
                let _ = sftp.create_dir(d.as_str()).await;
            }
            Ok(json!({ "conflicts": [], "ids": mgr.transfers.start(t, true, jobs) }))
        }
        "sftp.download" => {
            let t = tab(&p)?;
            let sftp = sftp_of(t.clone()).await?;
            let remote = rpath::normalize(s(&p, "path")?);
            let md = sftp.metadata(remote.as_str()).await.map_err(|e| failed(files::sftp_error(&e)))?;
            // Into a picked folder (a multi-item download): a free name there, folders too.
            if let Some(dir) = opt_str(&p, "localDir") {
                let local = files::unique_local(&PathBuf::from(dir).join(rpath::local_file_name(&remote)), |x| x.exists());
                if !md.is_dir() {
                    let job = transfer::Job { local, remote, size: md.size.unwrap_or(0) };
                    return Ok(json!({ "ids": mgr.transfers.start(t, false, vec![job]) }));
                }
                let (dirs, jobs, truncated) = files::plan_download(&sftp, &remote, &local).await;
                for d in &dirs {
                    std::fs::create_dir_all(d).map_err(|e| failed(format!("Could not make the folder {} ({e}).", d.display())))?;
                }
                return Ok(json!({ "ids": mgr.transfers.start(t, false, jobs), "local": local.to_string_lossy(), "truncated": truncated }));
            }
            if md.is_dir() {
                return Err(failed("Pick a folder to download a folder into."));
            }
            let job = transfer::Job { local: PathBuf::from(s(&p, "localPath")?), remote, size: md.size.unwrap_or(0) };
            Ok(json!({ "ids": mgr.transfers.start(t, false, vec![job]) }))
        }
        "sftp.read" => {
            let sftp = any_sftp(&p).await?;
            files::read(&sftp, s(&p, "path")?, p.get("image").and_then(Value::as_bool).unwrap_or(false)).await.map_err(failed)
        }
        "sftp.readRange" => {
            let sftp = any_sftp(&p).await?;
            let offset = p.get("offset").and_then(Value::as_u64).unwrap_or(0);
            let length = p.get("length").and_then(Value::as_u64).unwrap_or(files::MAX_RANGE);
            files::read_range(&sftp, s(&p, "path")?, offset, length).await.map_err(failed)
        }
        "sftp.archive" | "sftp.extract" => {
            let t = tab(&p)?;
            let path = rpath::normalize(s(&p, "path")?);
            if !path.starts_with('/') {
                return Err(OpError::new("BAD_PARAMS", "The archive's path must be absolute."));
            }
            let kind = files::archive_kind(&path).ok_or_else(|| failed("That isn't an archive EnvKit can open (zip, tar, tar.gz, tgz, gz)."))?;
            let h = t.handle().ok_or_else(|| failed("The tab is not connected."))?;
            let tool = match kind {
                files::ArchiveKind::Zip => "unzip",
                files::ArchiveKind::Tar => "tar",
                files::ArchiveKind::Gzip => "gzip",
            };
            if name == "sftp.archive" {
                let (status, out) = transport::exec_status(&h, &files::archive_list_command(kind, &path), std::time::Duration::from_secs(30), 2 * 1024 * 1024)
                    .await
                    .ok_or_else(|| failed("The server didn't list the archive in time."))?;
                if files::tool_missing(status, &out) {
                    return Err(failed(format!("{tool} isn't installed on the server.")));
                }
                if status.is_some_and(|c| c != 0) {
                    let first = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                    return Err(failed(format!("The archive couldn't be read ({first}).")));
                }
                let (entries, truncated) = files::parse_archive_list(kind, &out);
                let kind_name = format!("{kind:?}").to_ascii_lowercase();
                return Ok(json!({ "kind": kind_name, "entries": entries, "truncated": truncated }));
            }
            let dir = rpath::parent(&path).unwrap_or_else(|| "/".into());
            let (status, out) = transport::exec_status(&h, &files::archive_extract_command(kind, &path, &dir), std::time::Duration::from_secs(600), 64 * 1024)
                .await
                .ok_or_else(|| failed("The extraction is taking long and goes on on the server: refresh in a while."))?;
            if files::tool_missing(status, &out) {
                return Err(failed(format!("{tool} isn't installed on the server.")));
            }
            Ok(json!({ "dir": dir, "ok": status == Some(0), "output": out.chars().take(4000).collect::<String>() }))
        }
        "sftp.write" => {
            let sftp = any_sftp(&p).await?;
            let expected = if p.get("isNew").and_then(Value::as_bool) == Some(true) {
                None
            } else {
                Some((p.get("mtime").and_then(Value::as_u64).map(|m| m as u32), p.get("size").and_then(Value::as_u64).unwrap_or(0)))
            };
            let force = p.get("force").and_then(Value::as_bool).unwrap_or(false);
            files::write(&sftp, s(&p, "path")?, s(&p, "text")?, expected, force)
                .await
                .map_err(|m| if m == "CONFLICT" { OpError::new("CONFLICT", "The file changed on the server since you opened it.") } else { failed(m) })
        }
        "sftp.newFile" => {
            let sftp = sftp_of(tab(&p)?).await?;
            files::new_file(&sftp, s(&p, "dir")?, s(&p, "name")?).await.map_err(failed)
        }
        "sftp.duplicate" => {
            let sftp = sftp_of(tab(&p)?).await?;
            files::duplicate(&sftp, s(&p, "path")?).await.map_err(failed)
        }
        "sftp.chmod" => {
            let change = files::PermChange::from_params(&p).map_err(|m| OpError::new("BAD_PARAMS", m))?;
            let paths = str_list(&p, "paths");
            let sftp = any_sftp(&p).await?;
            files::chmod(&sftp, &paths, &change).await.map_err(failed)
        }
        "sftp.owners" => {
            let id = s(&p, "tab")?;
            let h = if headless::session_of(id).is_some() { crate::remote::vfs::ops::hub(&root).conn(id).and_then(|c| c.handle()) } else { tab(&p)?.handle() };
            let h = h.ok_or_else(|| failed("The tab is not connected."))?;
            let out = transport::exec_output(&h, &files::owners_command(), std::time::Duration::from_secs(15)).await.unwrap_or_default();
            Ok(files::parse_owners(&out))
        }
        "sftp.copy" => {
            let t = tab(&p)?;
            let paths = str_list(&p, "paths");
            let dir = s(&p, "dir")?.to_string();
            let sftp = sftp_of(t.clone()).await?;
            let h = t.handle();
            files::copy(&sftp, h.as_deref(), &paths, &dir).await.map_err(failed)
        }
        "sftp.transfers" => Ok(json!(mgr.transfers.list())),
        "sftp.cancel" => Ok(json!({ "ok": mgr.transfers.cancel(s(&p, "id")?) })),
        "sftp.pause" => Ok(json!({ "ok": mgr.transfers.pause(s(&p, "id")?) })),
        "sftp.resume" => Ok(json!({ "ok": mgr.transfers.resume(s(&p, "id")?) })),
        "sftp.retry" => Ok(json!({ "ok": mgr.transfers.retry(s(&p, "id")?) })),
        "sftp.clearTransfers" => {
            mgr.transfers.clear_finished();
            Ok(json!({ "ok": true }))
        }
        "ssh.publicKey" => Ok(json!({ "publicKey": crate::base::ssh_keys::ensure_key(&root).map_err(failed)? })),
        "ssh.aiSettings" => Ok(ai::settings_view(engine)),
        "ssh.setAiAccess" => {
            ai::set_enabled(&root, p.get("enabled").and_then(Value::as_bool) == Some(true)).map_err(failed)?;
            Ok(ai::settings_view(engine))
        }
        "ssh.aiActivity" => {
            let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(200).clamp(1, 1000) as usize;
            Ok(json!({ "entries": ai::activity(&root, opt_str(&p, "server").as_deref(), limit) }))
        }
        _ => Err(OpError::new("UNKNOWN_OP", format!("no operation {name:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_list_changes_are_told_to_every_window() {
        for name in ["ssh.saveSession", "ssh.deleteSession", "ssh.moveSessions", "ssh.saveEnv", "ssh.deleteEnv", "ssh.saveSnippet", "ssh.deleteSnippet", "ssh.importConfig", "ssh.importSessions"] {
            assert!(changes_sessions(name), "{name}");
        }
        // Reads, tabs and the layout (it has its own event) are not session-list changes.
        for name in ["ssh.sessions", "ssh.snippets", "ssh.connect", "ssh.close", "ssh.setLayout", "ssh.exportSessions", "ssh.tabs"] {
            assert!(!changes_sessions(name), "{name}");
        }
    }

    #[test]
    fn ssh_ops_are_window_only_and_never_published() {
        for o in OPS {
            assert!(window_only(o.name), "{}", o.name);
            assert!(crate::api::ops::find(o.name).is_some(), "{} not in the registry", o.name);
        }
        assert!(crate::api::mcp_setup::published().all(|o| !window_only(o.name)));
        assert!(crate::api::mcp_tools::TOOLS.iter().all(|o| !window_only(o.name)));
        assert!(crate::ai::aiops::OPS.iter().all(|o| !window_only(o.name)));
        assert!(!window_only("servers.list"));
        // The AI tools are MCP tools (not window-only), but just as private.
        for t in ai::TOOLS {
            assert!(!window_only(t) && private_op(t), "{t}");
            assert!(crate::api::mcp_tools::is_tool(t), "{t} is a curated tool");
        }
    }

    #[test]
    fn the_export_ops_stay_private() {
        // Their params (passphrase, password, key contents) never reach the daemon's log,
        // telemetry or error reports (ops::dispatch, envkitd server.rs), and only the window
        // may call them.
        for o in ["ssh.exportSessions", "ssh.importSessions"] {
            assert!(window_only(o) && private_op(o), "{o}");
            assert!(crate::api::mcp_setup::published().all(|p| p.name != o));
        }
    }

    #[tokio::test]
    async fn encrypted_export_round_trip_through_files() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let key = a.path().join("id_prod");
        std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n").unwrap();
        let prod = store::upsert(a.path(), store::from_input(&json!({ "host": "10.2.2.2", "name": "prod", "auth": "keyFile", "keyPath": key.to_string_lossy() })).unwrap()).unwrap();
        let web = store::upsert(a.path(), store::from_input(&json!({ "host": "10.2.2.3", "name": "web", "auth": "password" })).unwrap()).unwrap();
        store::upsert(a.path(), store::from_input(&json!({ "host": "10.2.2.4", "name": "lost", "auth": "password" })).unwrap()).unwrap();
        secrets::set(a.path(), &prod.id, secrets::Kind::Passphrase, "key-pass").unwrap();
        store::set_flags(a.path(), &prod.id, |x| x.has_passphrase = true).unwrap();
        secrets::set(a.path(), &web.id, secrets::Kind::Password, "web-pass").unwrap();
        store::set_flags(a.path(), &web.id, |x| x.has_password = true).unwrap();
        // "lost" says it has a password the store no longer has.
        let lost = store::load(a.path()).sessions[2].id.clone();
        store::set_flags(a.path(), &lost, |x| x.has_password = true).unwrap();

        let out = a.path().join("servers.ekx");
        let path = out.to_string_lossy().to_string();
        let pass = "a long passphrase";
        // Secrets need a passphrase of 10 or more.
        assert!(export_sessions(a.path(), &json!({ "path": path, "includeSecrets": true })).await.is_err());
        assert!(export_sessions(a.path(), &json!({ "path": path, "passphrase": "short", "includeSecrets": true })).await.is_err());
        let r = export_sessions(a.path(), &json!({ "path": path, "passphrase": pass, "includeSecrets": true, "includeKeys": true })).await.unwrap();
        assert_eq!((r["encrypted"].clone(), r["withoutSecret"].clone()), (json!(true), json!(1)));
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(ekx::looks_encrypted(&text) && !text.contains("web-pass") && !text.contains("10.2.2.2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
        }

        // No passphrase: asked for; a wrong one and a cut file: the same message.
        let e = import_sessions(b.path(), &json!({ "path": path })).await.unwrap_err();
        assert_eq!(e.code, "NEEDS_PASSPHRASE");
        let wrong = import_sessions(b.path(), &json!({ "path": path, "passphrase": "a long passphrasf" })).await.unwrap_err();
        let cut = b.path().join("cut.ekx");
        std::fs::write(&cut, &text[..text.len() - 40]).unwrap();
        let cut_err = import_sessions(b.path(), &json!({ "path": cut.to_string_lossy(), "passphrase": pass })).await.unwrap_err();
        assert_eq!((wrong.code.as_str(), wrong.message.as_str()), ("BAD_PASSPHRASE", ekx::DAMAGED));
        assert_eq!((cut_err.code, cut_err.message), (wrong.code, wrong.message));
        assert!(store::load(b.path()).sessions.is_empty());

        // A conflict is asked about first; nothing is added until the choice comes.
        store::upsert(b.path(), store::from_input(&json!({ "host": "10.2.2.3", "name": "mine" })).unwrap()).unwrap();
        let r = import_sessions(b.path(), &json!({ "path": path, "passphrase": pass })).await.unwrap();
        assert_eq!(r, json!({ "conflicts": 1, "needsChoice": true }));
        assert_eq!(store::load(b.path()).sessions.len(), 1);
        let r = import_sessions(b.path(), &json!({ "path": path, "passphrase": pass, "onConflict": "replace" })).await.unwrap();
        assert_eq!(r, json!({ "added": 2, "replaced": 1, "skipped": 0, "secretsSaved": 2, "secretsNotSaved": 0 }));
        let f = store::load(b.path());
        let by = |h: &str| f.sessions.iter().find(|s| s.host == h).unwrap().clone();
        assert_eq!(secrets::get(b.path(), &by("10.2.2.3").id, secrets::Kind::Password).unwrap().as_deref(), Some("web-pass"));
        assert_eq!(secrets::get(b.path(), &by("10.2.2.2").id, secrets::Kind::Passphrase).unwrap().as_deref(), Some("key-pass"));
        assert!(by("10.2.2.2").key_path.unwrap().starts_with(&*dir(b.path()).join("keys").to_string_lossy()));
        assert!(!by("10.2.2.4").has_password);
        assert!(import_sessions(b.path(), &json!({ "path": path, "passphrase": pass, "onConflict": "merge" })).await.is_err());
    }

    #[tokio::test]
    async fn plain_files_still_import() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let bastion = store::upsert(a.path(), store::from_input(&json!({ "host": "bastion" })).unwrap()).unwrap();
        store::upsert(a.path(), store::from_input(&json!({ "host": "db", "jumpId": bastion.id })).unwrap()).unwrap();
        let path = a.path().join("plain.json");
        let r = export_sessions(a.path(), &json!({ "path": path.to_string_lossy() })).await.unwrap();
        assert_eq!(r, json!({ "ok": true, "path": path, "encrypted": false }));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["envkitSshSessions"], 2);
        let r = import_sessions(b.path(), &json!({ "path": path.to_string_lossy() })).await.unwrap();
        assert_eq!(r, json!({ "added": 2, "skipped": 0, "jumpsLinked": 1, "jumpsDropped": 0 }));
        // A format 1 file (no jumps), as older builds wrote it; a passphrase given is ignored.
        let v1 = b.path().join("v1.json");
        std::fs::write(&v1, r#"{"envkitSshSessions":1,"sessions":[{"name":"x","host":"10.9.9.9","port":22,"user":"root","auth":"envkit"}]}"#).unwrap();
        let r = import_sessions(b.path(), &json!({ "path": v1.to_string_lossy(), "passphrase": "whatever it is" })).await.unwrap();
        assert_eq!(r, json!({ "added": 1, "skipped": 0 }));
        // Too big: refused before reading.
        let big = b.path().join("big.json");
        std::fs::write(&big, vec![b' '; (ekx::MAX_FILE + 1) as usize]).unwrap();
        assert!(import_sessions(b.path(), &json!({ "path": big.to_string_lossy() })).await.unwrap_err().message.contains("too big"));
    }

    #[test]
    fn token_file_and_match() {
        let d = tempfile::tempdir().unwrap();
        let t = window_token(d.path());
        assert_eq!(t.len(), 48);
        assert!(token_matches(d.path(), &t));
        assert!(!token_matches(d.path(), "nope"));
        assert!(!token_matches(d.path(), &t.replace(&t[..1], if &t[..1] == "a" { "b" } else { "a" })));
    }
}
