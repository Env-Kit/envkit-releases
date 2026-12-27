//! Files → storage connections: FTP / FTPS servers (and S3-compatible storage), saved in
//! `<data>/files/connections.json`. The file holds names, hosts, users and folders only; a
//! password lives in the OS credential store (secret_store `Scope::Files`, key
//! `conn:<id>:password`), the file just says whether one is kept (`hasSecret`).
//!
//! The certificates a user trusted for an FTPS server that the system doesn't (a self-signed
//! one, like SSH host keys) are in `<data>/files/known_certs.json`: `"host:port"` → SHA-256 of the
//! server's certificate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::base::secret_store::{self, Scope};
use crate::base::sync::Lock;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    #[default]
    Ftp,
    S3,
}

impl StorageKind {
    /// The connection id's prefix (`ftp:<id>`).
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Ftp => "ftp",
            Self::S3 => "s3",
        }
    }
}

/// How an FTP connection is protected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FtpTls {
    /// FTPS: plain connect, then `AUTH TLS` (port 21).
    #[default]
    Explicit,
    /// FTPS on its own port (990): TLS from the first byte.
    Implicit,
    /// Plain FTP: the password and the files cross the network readable.
    None,
}

/// One saved storage connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageDef {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: StorageKind,
    #[serde(default)]
    pub host: String,
    /// 0: the kind's default (21, 990 for implicit FTPS; 443 / 80 for S3).
    #[serde(default)]
    pub port: u16,
    /// The FTP user (empty: anonymous), or the S3 access key id.
    #[serde(default)]
    pub user: String,
    /// The folder the connection opens in (FTP), or `bucket[/prefix]` (S3; empty: the buckets).
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub tls: FtpTls,
    /// FTP passive mode (the client opens the data connections); off: active.
    #[serde(default = "yes")]
    pub passive: bool,
    /// S3: the preset it was made from (aws, gcs, r2, spaces, b2, wasabi, minio, custom).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    /// S3: `https://host/bucket` instead of `https://bucket.host`.
    #[serde(default)]
    pub path_style: bool,
    /// S3: plain http (a local MinIO / SILO).
    #[serde(default)]
    pub insecure_http: bool,
    #[serde(default)]
    pub has_secret: bool,
}

fn yes() -> bool {
    true
}

impl StorageDef {
    pub fn conn_id(&self) -> String {
        format!("{}:{}", self.kind.prefix(), self.id)
    }

    pub fn port_or_default(&self) -> u16 {
        if self.port != 0 {
            return self.port;
        }
        match (self.kind, self.tls) {
            (StorageKind::Ftp, FtpTls::Implicit) => 990,
            (StorageKind::Ftp, _) => 21,
            (StorageKind::S3, _) if self.insecure_http => 80,
            (StorageKind::S3, _) => 443,
        }
    }

    /// The credential store key of its password / secret key.
    pub fn secret_key(&self) -> String {
        secret_key(&self.id, self.kind)
    }

    /// The window's view (no secret, ever).
    pub fn view(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        v["conn"] = json!(self.conn_id());
        v
    }
}

pub fn secret_key(id: &str, kind: StorageKind) -> String {
    match kind {
        StorageKind::Ftp => format!("conn:{id}:password"),
        StorageKind::S3 => format!("conn:{id}:secret_key"),
    }
}

/// `<data>/files/connections.json`.
pub fn path(root: &Path) -> PathBuf {
    root.join("files").join("connections.json")
}

/// `<data>/files/known_certs.json`.
pub fn certs_path(root: &Path) -> PathBuf {
    root.join("files").join("known_certs.json")
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    connections: Vec<StorageDef>,
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.guard()
}

fn read(root: &Path) -> Vec<StorageDef> {
    std::fs::read_to_string(path(root)).ok().and_then(|t| serde_json::from_str::<File>(&t).ok()).map(|f| f.connections).unwrap_or_default()
}

/// The connections, to be changed and written back.
fn read_to_change(root: &Path) -> Result<Vec<StorageDef>, String> {
    crate::base::atomic::read_json_to_change::<File>(&path(root)).map(|f| f.connections)
}

fn write(root: &Path, list: &[StorageDef]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&File { connections: list.to_vec() }).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&path(root), text.as_bytes(), Some(0o600)).map_err(|e| format!("Couldn't save the connections: {e}"))
}

pub fn list(root: &Path) -> Vec<StorageDef> {
    let mut v = read(root);
    v.sort_by_key(|d| d.name.to_lowercase());
    v
}

pub fn get(root: &Path, id: &str) -> Option<StorageDef> {
    read(root).into_iter().find(|d| d.id == id)
}

/// The saved connection behind a connection id (`ftp:<id>` / `s3:<id>`).
pub fn of_conn(root: &Path, conn: &str) -> Option<StorageDef> {
    let (kind, id) = parse_conn(conn)?;
    get(root, id).filter(|d| d.kind == kind)
}

/// `ftp:<id>` / `s3:<id>` → its kind and id.
pub fn parse_conn(conn: &str) -> Option<(StorageKind, &str)> {
    let (k, id) = conn.split_once(':')?;
    let kind = match k {
        "ftp" => StorageKind::Ftp,
        "s3" => StorageKind::S3,
        _ => return None,
    };
    (!id.is_empty()).then_some((kind, id))
}

pub fn is_storage_conn(conn: &str) -> bool {
    parse_conn(conn).is_some()
}

fn new_id() -> String {
    let mut b = [0u8; 8];
    // ring's system random never fails in practice; a time-based id is the fallback.
    if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).is_err() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b = (n as u64).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn has_ctrl(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// A host name or address as typed: no scheme, path, port or spaces.
pub fn valid_host(h: &str) -> bool {
    let h = h.trim_start_matches('[').trim_end_matches(']');
    !h.is_empty() && h.len() <= 253 && !h.contains("://") && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

/// Checks and tidies what the window sent (trimmed, defaults filled).
pub fn validate(mut d: StorageDef) -> Result<StorageDef, String> {
    d.name = d.name.trim().to_string();
    d.host = d.host.trim().to_string();
    d.user = d.user.trim().to_string();
    d.root = d.root.trim().to_string();
    d.region = d.region.trim().to_string();
    d.preset = d.preset.trim().to_string();
    if d.name.is_empty() || d.name.chars().count() > 80 || has_ctrl(&d.name) {
        return Err("Give the connection a name (up to 80 characters).".into());
    }
    if let Some(rest) = d.host.strip_prefix("ftp://").or_else(|| d.host.strip_prefix("ftps://")) {
        d.host = rest.trim_end_matches('/').to_string();
    }
    if d.kind == StorageKind::S3 {
        if let Some(rest) = d.host.strip_prefix("https://") {
            d.host = rest.trim_end_matches('/').to_string();
            d.insecure_http = false;
        } else if let Some(rest) = d.host.strip_prefix("http://") {
            d.host = rest.trim_end_matches('/').to_string();
            d.insecure_http = true;
        }
        if d.region.is_empty() {
            d.region = "us-east-1".into();
        }
        if d.user.is_empty() {
            return Err("Type the access key.".into());
        }
    }
    if !valid_host(&d.host) {
        return Err("Type the server's host name or IP address, without ftp:// or a path.".into());
    }
    if d.user.chars().count() > 256 || has_ctrl(&d.user) {
        return Err("That user name can't be used.".into());
    }
    if d.root.len() > 1024 || has_ctrl(&d.root) {
        return Err("That folder can't be used.".into());
    }
    if d.region.len() > 64 || has_ctrl(&d.region) || d.preset.len() > 32 {
        return Err("That region can't be used.".into());
    }
    if !d.root.is_empty() && !d.root.starts_with('/') {
        d.root = format!("/{}", d.root);
    }
    Ok(d)
}

/// Saves a new connection (empty id) or replaces one; the saved connection. `secret`: Some(text)
/// keeps a new password (empty: forgets it), None leaves it as it is.
pub fn save(root: &Path, def: StorageDef, secret: Option<&str>) -> Result<StorageDef, String> {
    let mut d = validate(def)?;
    let _g = lock();
    let mut list = read_to_change(root)?;
    let old = list.iter().position(|x| x.id == d.id && !d.id.is_empty());
    if old.is_none() {
        d.id = new_id();
    }
    d.has_secret = old.map(|i| list[i].has_secret && list[i].kind == d.kind).unwrap_or(false);
    if let Some(i) = old {
        // A kind change leaves the other kind's secret behind: forget it.
        if list[i].kind != d.kind && list[i].has_secret {
            let _ = secret_store::delete(root, Scope::Files, &list[i].secret_key());
        }
    }
    match secret {
        Some("") => {
            secret_store::delete(root, Scope::Files, &d.secret_key())?;
            d.has_secret = false;
        }
        Some(s) => {
            secret_store::set(root, Scope::Files, &d.secret_key(), s)?;
            d.has_secret = true;
        }
        None => {}
    }
    match old {
        Some(i) => list[i] = d.clone(),
        None => list.push(d.clone()),
    }
    write(root, &list)?;
    Ok(d)
}

/// Marks whether a password is kept (after a sign-in saved one).
pub fn set_has_secret(root: &Path, id: &str, has: bool) {
    let _g = lock();
    let Ok(mut list) = read_to_change(root) else { return };
    if let Some(d) = list.iter_mut().find(|d| d.id == id) {
        if d.has_secret != has {
            d.has_secret = has;
            let _ = write(root, &list);
        }
    }
}

/// Deletes a connection and its kept password; whether there was one.
pub fn remove(root: &Path, id: &str) -> Result<bool, String> {
    let _g = lock();
    let mut list = read_to_change(root)?;
    let Some(i) = list.iter().position(|d| d.id == id) else { return Ok(false) };
    let d = list.remove(i);
    write(root, &list)?;
    let _ = secret_store::delete(root, Scope::Files, &d.secret_key());
    // Its trusted FTPS certificate goes too, unless another connection still uses that host:port.
    if d.kind == StorageKind::Ftp {
        let key = cert_key(&d.host, d.port_or_default());
        if !list.iter().any(|x| x.kind == StorageKind::Ftp && cert_key(&x.host, x.port_or_default()) == key) {
            let _ = forget_cert(root, &key);
        }
    }
    Ok(true)
}

/// A copy named "<name> copy", with the same kept password.
pub fn duplicate(root: &Path, id: &str) -> Result<StorageDef, String> {
    let src = get(root, id).ok_or("That connection no longer exists.")?;
    let secret = if src.has_secret { secret_store::get(root, Scope::Files, &src.secret_key()).ok().flatten() } else { None };
    let names: Vec<String> = read(root).into_iter().map(|d| d.name).collect();
    let mut name = format!("{} copy", src.name);
    let mut n = 2;
    while names.contains(&name) {
        name = format!("{} copy {n}", src.name);
        n += 1;
    }
    let copy = StorageDef { id: String::new(), name: name.chars().take(80).collect(), has_secret: false, ..src };
    save(root, copy, secret.as_deref())
}

/// The kept password / secret key.
pub fn secret(root: &Path, def: &StorageDef) -> Result<Option<String>, String> {
    if !def.has_secret {
        return Ok(None);
    }
    secret_store::get(root, Scope::Files, &def.secret_key())
}

// ── trusted certificates ──────────────────────────────────────────────────────────────────

fn certs(root: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(certs_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn cert_key(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_lowercase())
}

/// The certificate fingerprint trusted for `host:port`.
pub fn trusted_cert(root: &Path, host: &str, port: u16) -> Option<String> {
    certs(root).get(&cert_key(host, port)).cloned()
}

/// Trusts `fingerprint` for `host:port` (replacing an earlier one).
pub fn trust_cert(root: &Path, host: &str, port: u16, fingerprint: &str) -> Result<(), String> {
    let _g = lock();
    let mut c: BTreeMap<String, String> = crate::base::atomic::read_json_to_change(&certs_path(root))?;
    c.insert(cert_key(host, port), fingerprint.to_string());
    let text = serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&certs_path(root), text.as_bytes(), Some(0o600)).map_err(|e| format!("Couldn't save the certificate: {e}"))
}

/// Forgets the certificate trusted for a `host:port` key (the lock is held by the caller).
fn forget_cert(root: &Path, key: &str) -> Result<(), String> {
    let mut c: BTreeMap<String, String> = crate::base::atomic::read_json_to_change(&certs_path(root))?;
    if c.remove(key).is_none() {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&certs_path(root), text.as_bytes(), Some(0o600)).map_err(|e| format!("Couldn't save the certificates: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftp(name: &str) -> StorageDef {
        serde_json::from_value(json!({ "name": name, "host": "ftp.example.com", "user": "bob" })).unwrap()
    }

    #[test]
    fn saved_connections_keep_their_secret_out_of_the_file() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let d = save(r, ftp("Shop"), Some("hunter2-pass")).unwrap();
        assert_eq!((d.kind, d.tls, d.passive, d.has_secret), (StorageKind::Ftp, FtpTls::Explicit, true, true));
        assert_eq!(d.conn_id(), format!("ftp:{}", d.id));
        let text = std::fs::read_to_string(path(r)).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert_eq!(secret(r, &d).unwrap().as_deref(), Some("hunter2-pass"));
        // An edit without a password keeps it; an empty one forgets it.
        let mut e = d.clone();
        e.name = "Shop 2".into();
        let e = save(r, e, None).unwrap();
        assert_eq!((e.id.as_str(), e.has_secret), (d.id.as_str(), true));
        let dup = duplicate(r, &d.id).unwrap();
        assert_eq!(dup.name, "Shop 2 copy");
        assert_ne!(dup.id, d.id);
        assert_eq!(secret(r, &dup).unwrap().as_deref(), Some("hunter2-pass"));
        let e = save(r, e, Some("")).unwrap();
        assert!(!e.has_secret);
        assert_eq!(secret_store::get(r, Scope::Files, &e.secret_key()).unwrap(), None);
        assert!(remove(r, &dup.id).unwrap());
        assert_eq!(secret_store::get(r, Scope::Files, &dup.secret_key()).unwrap(), None);
        assert_eq!(list(r).len(), 1);
        assert_eq!(of_conn(r, &format!("ftp:{}", d.id)).unwrap().name, "Shop 2");
        assert!(of_conn(r, &format!("s3:{}", d.id)).is_none());
    }

    #[test]
    fn what_is_typed_is_checked() {
        let mut d = ftp("x");
        d.host = "ftp://files.example.com/".into();
        d.root = "www".into();
        let v = validate(d).unwrap();
        assert_eq!((v.host.as_str(), v.root.as_str()), ("files.example.com", "/www"));
        for bad in ["", "a b", "http://x", "x/y"] {
            let mut d = ftp("x");
            d.host = bad.into();
            assert!(validate(d).is_err(), "{bad}");
        }
        assert!(validate(ftp("  ")).is_err());
        assert!(valid_host("[::1]") && valid_host("192.168.1.10"));
        let mut d = ftp("x");
        d.tls = FtpTls::Implicit;
        assert_eq!(d.port_or_default(), 990);
        d.tls = FtpTls::None;
        assert_eq!(d.port_or_default(), 21);
    }

    #[test]
    fn trusted_certs_are_per_host_and_port() {
        let t = tempfile::tempdir().unwrap();
        trust_cert(t.path(), "FTP.example.com", 21, "aa").unwrap();
        assert_eq!(trusted_cert(t.path(), "ftp.example.com", 21).as_deref(), Some("aa"));
        assert_eq!(trusted_cert(t.path(), "ftp.example.com", 990), None);
        trust_cert(t.path(), "ftp.example.com", 21, "bb").unwrap();
        assert_eq!(trusted_cert(t.path(), "ftp.example.com", 21).as_deref(), Some("bb"));
    }

    // 1.0.12-test.6: deleting an FTPS connection left its pin in known_certs.json.
    #[test]
    fn deleting_a_connection_forgets_its_certificate_unless_another_uses_it() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let mut a = ftp("A");
        a.host = "ftps.example.com".into();
        a.tls = FtpTls::Implicit;
        let a = save(r, a, None).unwrap();
        let b = duplicate(r, &a.id).unwrap();
        trust_cert(r, "ftps.example.com", 990, "aa").unwrap();
        trust_cert(r, "other.example.com", 21, "bb").unwrap();
        // Another connection still uses ftps.example.com:990: the pin stays.
        assert!(remove(r, &a.id).unwrap());
        assert_eq!(trusted_cert(r, "ftps.example.com", 990).as_deref(), Some("aa"));
        // The last one goes: so does the pin; other hosts' pins stay.
        assert!(remove(r, &b.id).unwrap());
        assert_eq!(trusted_cert(r, "ftps.example.com", 990), None);
        assert_eq!(trusted_cert(r, "other.example.com", 21).as_deref(), Some("bb"));
    }

    #[test]
    fn unreadable_connections_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let file = path(d.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        save(d.path(), ftp("Shop"), None).unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }

    #[test]
    fn unreadable_certificates_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let file = certs_path(d.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        trust_cert(d.path(), "ftp.example.com", 21, "aa").unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }
}
