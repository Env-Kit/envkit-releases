//! Files → a storage connection (FTP / FTPS, S3) while it is open: its state as the window shows
//! it (the shape of an SSH connection's: connecting / hostKey / connected / failed / closed, a
//! `code` for a password to type), and its backend once signed in.
//!
//! The password comes from the credential store, or the window (typed, saved only when asked).
//! An FTPS certificate the system doesn't trust is asked about like an SSH host key: `hostKey`
//! with its SHA-256; trusting it keeps it in `<data>/files/known_certs.json` and connects again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::ftp::{ConnectError, FtpConfig, FtpVfs};
use super::s3::{S3Config, S3Vfs};
use super::store::{self, StorageDef, StorageKind};
use super::{Vfs, VfsError};
use crate::base::sync::Lock;

pub struct StorageConn {
    root: PathBuf,
    conn: String,
    state: Mutex<Value>,
    vfs: Mutex<Option<Arc<dyn Vfs>>>,
    home: Mutex<Option<String>>,
    gen: AtomicU64,
    /// The certificate asked about: its host, port and fingerprint.
    cert: Mutex<Option<(String, u16, String)>>,
    /// A password typed for the attempt a certificate question interrupted (and whether to save it).
    typed: Mutex<Option<(String, bool)>>,
    /// One sign-in at a time; a transfer waits for one under way.
    signing: tokio::sync::Mutex<()>,
    bump: Arc<dyn Fn() + Send + Sync>,
}

/// The roots an FTPS certificate is checked against: the system's, plus EnvKit's own CA (its FTP
/// server's certificate) when there is one.
pub fn roots(data_root: &Path) -> rustls::RootCertStore {
    let mut r = crate::base::http_client::trusted_roots();
    if let Ok(pem_text) = std::fs::read_to_string(data_root.join("certs").join("ca.crt")) {
        if let Ok(p) = pem::parse(pem_text) {
            let _ = r.add(rustls::pki_types::CertificateDer::from(p.contents().to_vec()));
        }
    }
    r
}

impl StorageConn {
    pub fn new(root: &Path, conn: &str, bump: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            root: root.to_path_buf(),
            conn: conn.to_string(),
            state: Mutex::new(json!({ "phase": "closed" })),
            vfs: Mutex::default(),
            home: Mutex::default(),
            gen: AtomicU64::new(0),
            cert: Mutex::default(),
            typed: Mutex::default(),
            signing: tokio::sync::Mutex::new(()),
            bump,
        })
    }

    fn set_state(&self, v: Value) {
        *self.state.guard() = v;
        (self.bump)();
    }

    pub fn phase(&self) -> String {
        self.state.guard()["phase"].as_str().unwrap_or("closed").to_string()
    }

    /// The window's view (`FilesConnView`); None when the connection was deleted.
    pub fn view(&self) -> Option<Value> {
        let d = store::of_conn(&self.root, &self.conn)?;
        Some(json!({
            "conn": self.conn, "sessionId": self.conn, "kind": d.kind, "name": d.name, "host": d.host, "port": d.port_or_default(),
            "user": d.user, "state": *self.state.guard(), "via": [], "home": self.home(),
        }))
    }

    pub fn home(&self) -> Option<String> {
        self.home.guard().clone()
    }

    /// The backend while connected.
    pub fn vfs(&self) -> Option<Arc<dyn Vfs>> {
        self.vfs.guard().clone()
    }

    /// Signed in with `v` (for tests: no server and no saved connection).
    #[cfg(test)]
    pub fn set_open(&self, v: Arc<dyn Vfs>) {
        *self.vfs.guard() = Some(v);
    }

    /// Connects in the background (the window follows files.conns).
    pub fn connect(self: &Arc<Self>, typed: Option<String>, save: bool) {
        if matches!(self.phase().as_str(), "connecting" | "connected") {
            return;
        }
        self.set_state(json!({ "phase": "connecting" }));
        let me = self.clone();
        tokio::spawn(async move {
            let _ = me.establish(typed, save).await;
        });
    }

    /// The backend for a transfer: connected already, or signed in now with the saved password.
    /// What only the user can answer (a password, a certificate) fails as AUTH.
    pub async fn ensure(self: &Arc<Self>) -> Result<Arc<dyn Vfs>, VfsError> {
        if let Some(v) = self.vfs() {
            return Ok(v);
        }
        self.establish(None, false).await
    }

    /// Closes the connection (a later use signs in again).
    pub fn close(&self) {
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.vfs.guard().take();
        self.typed.guard().take();
        self.set_state(json!({ "phase": "closed" }));
    }

    /// The user's answer to the certificate question.
    pub fn answer_cert(self: &Arc<Self>, trust: bool) -> Result<(), String> {
        let Some((host, port, fp)) = self.cert.guard().take() else { return Err("There is no certificate to check.".into()) };
        let typed = self.typed.guard().take();
        if !trust {
            self.set_state(json!({ "phase": "failed", "code": "hostKey", "reason": "The server's certificate wasn't trusted, so EnvKit didn't connect." }));
            return Ok(());
        }
        store::trust_cert(&self.root, &host, port, &fp)?;
        let (pw, save) = typed.map(|(p, s)| (Some(p), s)).unwrap_or((None, false));
        self.set_state(json!({ "phase": "closed" }));
        self.connect(pw, save);
        Ok(())
    }

    async fn establish(self: &Arc<Self>, typed: Option<String>, save: bool) -> Result<Arc<dyn Vfs>, VfsError> {
        let _one = self.signing.lock().await;
        if let Some(v) = self.vfs() {
            return Ok(v);
        }
        let gen = self.gen.load(Ordering::SeqCst);
        if self.phase() != "connecting" {
            self.set_state(json!({ "phase": "connecting" }));
        }
        let r = self.sign_in(typed.clone(), save).await;
        if self.gen.load(Ordering::SeqCst) != gen {
            return Err(VfsError::Network("The connection was closed.".into()));
        }
        match r {
            Ok((v, home)) => {
                *self.vfs.guard() = Some(v.clone());
                *self.home.guard() = Some(home);
                self.set_state(json!({ "phase": "connected" }));
                Ok(v)
            }
            Err(Fail::Cert { host, port, fingerprint, changed, old }) => {
                *self.cert.guard() = Some((host, port, fingerprint.clone()));
                *self.typed.guard() = typed.map(|t| (t, save));
                self.set_state(json!({ "phase": "hostKey", "hostKey": { "kind": "TLS SHA-256", "fingerprint": fingerprint, "changed": changed, "old": old } }));
                Err(VfsError::Auth("The server's certificate needs a check: open it in Files, then try again.".into()))
            }
            Err(Fail::Code(code, e)) => {
                self.set_state(json!({ "phase": "failed", "code": code, "reason": e.message() }));
                Err(if code == "needPassword" || code == "badPassword" { VfsError::Auth(e.message().to_string()) } else { e })
            }
        }
    }

    async fn sign_in(&self, typed: Option<String>, save: bool) -> Result<(Arc<dyn Vfs>, String), Fail> {
        let d = store::of_conn(&self.root, &self.conn).ok_or_else(|| Fail::Code("failed", VfsError::NotFound("That connection no longer exists.".into())))?;
        let saved = if typed.is_some() { None } else { store::secret(&self.root, &d).map_err(|m| Fail::Code("failed", VfsError::Other(m)))? };
        let secret = typed.clone().or(saved);
        match d.kind {
            StorageKind::Ftp => self.sign_in_ftp(&d, secret, typed.is_some() && save).await,
            StorageKind::S3 => self.sign_in_s3(&d, secret, typed.is_some() && save).await,
        }
    }

    async fn sign_in_ftp(&self, d: &StorageDef, secret: Option<String>, save: bool) -> Result<(Arc<dyn Vfs>, String), Fail> {
        let anonymous = d.user.is_empty() || d.user.eq_ignore_ascii_case("anonymous");
        if secret.is_none() && !anonymous {
            return Err(Fail::Code("needPassword", VfsError::Auth("Type the password.".into())));
        }
        let port = d.port_or_default();
        let pinned = store::trusted_cert(&self.root, &d.host, port);
        let cfg = FtpConfig {
            host: d.host.clone(),
            port,
            user: d.user.clone(),
            password: secret.clone().unwrap_or_default(),
            tls: d.tls,
            passive: d.passive,
            pinned: pinned.clone(),
            roots: Arc::new(roots(&self.root)),
        };
        match FtpVfs::connect(cfg).await {
            Ok(v) => {
                if let (true, Some(pw)) = (save, secret.as_deref()) {
                    if crate::base::secret_store::set(&self.root, crate::base::secret_store::Scope::Files, &d.secret_key(), pw).is_ok() {
                        store::set_has_secret(&self.root, &d.id, true);
                    }
                }
                let home = if d.root.is_empty() { v.home().to_string() } else { d.root.clone() };
                Ok((Arc::new(v), home))
            }
            Err(ConnectError::Cert { fingerprint, changed }) => Err(Fail::Cert { host: d.host.clone(), port, fingerprint, changed, old: pinned.into_iter().collect() }),
            Err(ConnectError::Vfs(VfsError::Auth(m))) => Err(Fail::Code(if anonymous && secret.is_none() { "needPassword" } else { "badPassword" }, VfsError::Auth(m))),
            Err(ConnectError::Vfs(e @ VfsError::Network(_))) => Err(Fail::Code("unreachable", e)),
            Err(ConnectError::Vfs(e)) => Err(Fail::Code("failed", e)),
        }
    }
}

impl StorageConn {
    async fn sign_in_s3(&self, d: &StorageDef, secret: Option<String>, save: bool) -> Result<(Arc<dyn Vfs>, String), Fail> {
        let Some(secret) = secret else { return Err(Fail::Code("needPassword", VfsError::Auth("Type the secret key.".into()))) };
        let port = d.port_or_default();
        let endpoint = if port == if d.insecure_http { 80 } else { 443 } { d.host.clone() } else { format!("{}:{port}", d.host) };
        let region = if d.region.is_empty() { "us-east-1".to_string() } else { d.region.clone() };
        let v = S3Vfs::new(S3Config { endpoint, https: !d.insecure_http, path_style: d.path_style, region, access_key: d.user.clone(), secret_key: secret.clone() });
        let home = if d.root.is_empty() { "/".to_string() } else { d.root.trim_end_matches('/').to_string() };
        let home = if home.is_empty() { "/".to_string() } else { home };
        match v.check(&home).await {
            Ok(()) => {
                if save && crate::base::secret_store::set(&self.root, crate::base::secret_store::Scope::Files, &d.secret_key(), &secret).is_ok() {
                    store::set_has_secret(&self.root, &d.id, true);
                }
                Ok((Arc::new(v), home))
            }
            Err(e @ VfsError::Auth(_)) => Err(Fail::Code("badPassword", e)),
            Err(e @ VfsError::Network(_)) => Err(Fail::Code("unreachable", e)),
            Err(e) => Err(Fail::Code("failed", e)),
        }
    }
}

enum Fail {
    Cert { host: String, port: u16, fingerprint: String, changed: bool, old: Vec<String> },
    Code(&'static str, VfsError),
}
