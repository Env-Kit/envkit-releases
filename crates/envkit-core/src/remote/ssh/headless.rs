//! Files → a saved SSH session opened for its files only: no terminal, just the connection (through
//! its jump hosts) and an SFTP session on it. The sign-in is the terminal tabs' (manager.rs
//! `sign_in`): the same secrets, host-key questions and saved passwords; the questions go to the
//! Files page through this connection's state (`files.conns`) instead of a tab's stream.
//!
//! One connection per session, keyed `ssh:<session id>`: the transfer queue keeps that id in its
//! store file, so a transfer restored after a restart continues once the session is open again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use russh_sftp::client::SftpSession;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use super::manager::{self, PromptSink, Secrets, Target};
use super::transport;
use crate::base::sync::Lock;

type Handle = russh::client::Handle<transport::Client>;

struct Live {
    handle: Arc<Handle>,
    parents: Vec<Arc<Handle>>,
    sftp: tokio::sync::OnceCell<Arc<SftpSession>>,
    home: Mutex<Option<String>>,
    forwards: transport::Forwards,
}

pub struct FilesConn {
    /// `ssh:<session id>`.
    pub id: String,
    root: PathBuf,
    target: Mutex<Target>,
    state: Mutex<Value>,
    answer: Mutex<Option<oneshot::Sender<(bool, bool)>>>,
    given: Mutex<HashMap<String, Secrets>>,
    via: Mutex<Vec<String>>,
    gen: AtomicU64,
    closed: AtomicBool,
    live: Mutex<Option<Arc<Live>>>,
    /// Open SFTP as part of connecting (Files); off for a connection that only carries port
    /// forwards (tunnels.rs), which works on a server without SFTP too.
    sftp_on_connect: bool,
    /// Called on every state change (the Files page's watch wakes up).
    changed: Arc<dyn Fn() + Send + Sync>,
}

/// The connection id of a saved session.
pub fn conn_id(session_id: &str) -> String {
    format!("ssh:{session_id}")
}

/// The session id of a connection id (None: not an SSH connection).
pub fn session_of(conn: &str) -> Option<&str> {
    conn.strip_prefix("ssh:").filter(|s| !s.is_empty())
}

impl PromptSink for FilesConn {
    fn root(&self) -> &Path {
        &self.root
    }
    fn set_state(&self, phase: &str, extra: Value) {
        let mut v = json!({ "phase": phase });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            for (k, x) in e {
                o.insert(k.clone(), x.clone());
            }
        }
        *self.state.guard() = v;
        (self.changed)();
    }
    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    fn gen(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }
    fn park_answer(&self, tx: oneshot::Sender<(bool, bool)>) {
        *self.answer.guard() = Some(tx);
    }
    fn given(&self) -> &Mutex<HashMap<String, Secrets>> {
        &self.given
    }
    fn set_via(&self, via: Vec<String>) {
        *self.via.guard() = via;
    }
}

impl FilesConn {
    pub fn new(root: &Path, target: Target, changed: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Self::with_sftp(root, target, changed, true)
    }

    /// A connection that opens no SFTP session (the port forwards' own, tunnels.rs).
    pub fn plain(root: &Path, target: Target, changed: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Self::with_sftp(root, target, changed, false)
    }

    fn with_sftp(root: &Path, target: Target, changed: Arc<dyn Fn() + Send + Sync>, sftp_on_connect: bool) -> Arc<Self> {
        let id = conn_id(target.session_id.as_deref().unwrap_or_default());
        Arc::new(Self {
            id,
            root: root.to_path_buf(),
            target: Mutex::new(target),
            state: Mutex::new(json!({ "phase": "closed" })),
            answer: Mutex::new(None),
            given: Mutex::new(HashMap::new()),
            via: Mutex::new(Vec::new()),
            gen: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            live: Mutex::new(None),
            sftp_on_connect,
            changed,
        })
    }

    /// The phase, with a connection that dropped by itself read as `closed`.
    pub fn phase(&self) -> String {
        self.check_alive();
        self.state.guard()["phase"].as_str().unwrap_or("").to_string()
    }

    /// A connection that dropped (the server went away, a jump host's link broke) is `closed`.
    fn check_alive(&self) {
        let dead = self.live.guard().as_ref().is_some_and(|l| l.handle.is_closed() || l.parents.iter().any(|p| p.is_closed()));
        if dead {
            *self.live.guard() = None;
            PromptSink::set_state(self, "closed", json!({ "reason": "The connection was lost." }));
        }
    }

    /// The state as `files.conns` shows it (`phase`, and `reason` / `code` after a failure).
    pub fn state(&self) -> Value {
        self.check_alive();
        self.state.guard().clone()
    }

    pub fn view(&self) -> Value {
        self.check_alive();
        let t = self.target.guard().clone();
        json!({
            "conn": self.id, "sessionId": t.session_id, "name": t.name, "host": t.host, "port": t.port, "user": t.user,
            "state": *self.state.guard(), "via": *self.via.guard(),
            "home": self.live.guard().as_ref().and_then(|l| l.home.guard().clone()),
        })
    }

    /// Connects (again) unless it is connected or on its way. The target is read again from the
    /// sessions file (an edit since counts).
    pub fn connect(self: &Arc<Self>, target: Target, secrets: Secrets) {
        if matches!(self.phase().as_str(), "connecting" | "hostKey" | "authenticating" | "connected") {
            // A password typed while it waits is a new attempt only after a failure.
            return;
        }
        *self.target.guard() = target.clone();
        self.closed.store(false, Ordering::SeqCst);
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        // At once, not when the task starts: a second caller (another transfer of this server)
        // waits for this attempt instead of starting its own, and never reads the old failure.
        PromptSink::set_state(&**self, "connecting", json!({}));
        let me = self.clone();
        tokio::spawn(async move {
            let Some(chain) = manager::sign_in(me.clone(), &target, secrets).await else { return };
            if me.closed() || me.gen.load(Ordering::SeqCst) != gen {
                transport::Chain::disconnect(&chain.handle, &chain.parents).await;
                return;
            }
            let live = Arc::new(Live { handle: Arc::new(chain.handle), parents: chain.parents, sftp: tokio::sync::OnceCell::new(), home: Mutex::new(None), forwards: chain.forwards });
            *me.live.guard() = Some(live);
            if !me.sftp_on_connect {
                PromptSink::set_state(&*me, "connected", json!({ "hostKey": chain.key.as_ref().map(|k| json!({ "kind": k.kind, "fingerprint": k.fingerprint })) }));
                return;
            }
            // The SFTP session at once: a server without SFTP fails here, not at the first click.
            match me.sftp().await {
                Ok(_) => PromptSink::set_state(&*me, "connected", json!({ "hostKey": chain.key.as_ref().map(|k| json!({ "kind": k.kind, "fingerprint": k.fingerprint })) })),
                Err(m) => {
                    me.drop_live().await;
                    PromptSink::set_state(&*me, "failed", json!({ "reason": m, "code": "failed" }));
                }
            }
        });
    }

    pub fn answer_host_key(&self, trust: bool, replace: bool) -> Result<(), String> {
        let a = self.answer.guard().take().ok_or("Nothing is waiting for an answer on this connection.")?;
        let _ = a.send((trust, replace));
        Ok(())
    }

    async fn drop_live(&self) {
        let live = self.live.guard().take();
        if let Some(l) = live {
            transport::Chain::disconnect(&l.handle, &l.parents).await;
        }
    }

    /// Ends the connection (a host-key question still open is answered "no").
    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.gen.fetch_add(1, Ordering::SeqCst);
        if let Some(a) = self.answer.guard().take() {
            let _ = a.send((false, false));
        }
        self.given.guard().clear();
        self.drop_live().await;
        PromptSink::set_state(self, "closed", json!({}));
    }

    /// Drops a connection whose SFTP session stopped answering (the next connect starts over).
    pub async fn reset(&self) {
        self.drop_live().await;
        PromptSink::set_state(self, "closed", json!({ "reason": "The connection was lost." }));
    }

    pub fn handle(&self) -> Option<Arc<Handle>> {
        self.live.guard().as_ref().map(|l| l.handle.clone())
    }

    /// The remote forwards' routes of the live connection.
    pub fn forwards(&self) -> Option<transport::Forwards> {
        self.live.guard().as_ref().map(|l| l.forwards.clone())
    }

    pub fn home(&self) -> Option<String> {
        self.live.guard().as_ref().and_then(|l| l.home.guard().clone())
    }

    /// The SFTP session (opened once per connection).
    pub async fn sftp(&self) -> Result<Arc<SftpSession>, String> {
        self.check_alive();
        let live = self.live.guard().clone().ok_or("Not connected: open the server in Files again.")?;
        let s = live
            .sftp
            .get_or_try_init(|| async {
                let ch = live.handle.channel_open_session().await.map_err(|e| format!("The server refused a file channel ({e})."))?;
                ch.request_subsystem(true, "sftp").await.map_err(|e| format!("The server has no SFTP ({e})."))?;
                let cfg = russh_sftp::client::Config { request_timeout_secs: 30, ..Default::default() };
                let s = SftpSession::new_with_config(ch.into_stream(), cfg).await.map_err(super::transport::sftp_not_started)?;
                Ok::<_, String>(Arc::new(s))
            })
            .await?;
        if live.home.guard().is_none() {
            if let Ok(h) = s.canonicalize(".").await {
                *live.home.guard() = Some(h.to_string());
            }
        }
        Ok(s.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_ids_name_their_session() {
        assert_eq!(conn_id("s1"), "ssh:s1");
        assert_eq!(session_of("ssh:s1"), Some("s1"));
        assert_eq!(session_of("ssh:"), None);
        assert_eq!(session_of("local"), None);
    }
}
