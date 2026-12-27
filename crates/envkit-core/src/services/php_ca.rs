//! PHP's CA bundle (classic EnvKit's php-ca-bundle.ts + #183): `<data>/certs/cacert.pem`, named
//! by `curl.cainfo` and `openssl.cafile` in every php.ini EnvKit writes. The Windows PHP build has
//! no CA store of its own, so without them every outbound HTTPS request from PHP failed with
//! "unable to get local issuer certificate (20)" (classic users whose php.ini
//! was replaced by one that never set them).
//!
//! - A valid bundle already there (classic downloaded curl.se's) is kept as it is.
//! - A missing or broken one is written from Mozilla's root store compiled into EnvKit
//!   (webpki-root-certs, the same CCADB list curl.se's bundle is made from): no download, so
//!   nothing upstream can break it and it works offline.
//! - EnvKit's own local CA is kept in it between the `# BEGIN/END EnvKit Local CA` markers
//!   (classic's format, so a switch back finds the same file), so a site can call another
//!   site over https://*.test (#183: cURL error 60).
//! - In php.ini a user's own non-empty value naming another file that exists is never touched;
//!   an empty value, a missing key, EnvKit's own path, or a path to a file that is gone is
//!   (re)set to EnvKit's bundle on the next apply/start.

use crate::base::paths::DataDir;
use std::path::{Path, PathBuf};

pub const INI_KEYS: [&str; 2] = ["curl.cainfo", "openssl.cafile"];
const MIN_BUNDLE_BYTES: u64 = 1024;
const LOCAL_CA_BEGIN: &str = "# BEGIN EnvKit Local CA";
const LOCAL_CA_END: &str = "# END EnvKit Local CA";

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn bundle_path(data: &DataDir) -> PathBuf {
    data.certs().join("cacert.pem")
}

/// Classic's isValidCaBundle: at least 1 KB and a PEM certificate (or curl.se's `##` header)
/// in its first 8 KB.
pub fn is_valid(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || meta.len() < MIN_BUNDLE_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else { return false };
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(8192)]);
    if head.contains("-----BEGIN CERTIFICATE-----") {
        return true;
    }
    head.lines().any(|l| l.starts_with("## ")) && head.to_lowercase().contains("certificate")
}

/// Mozilla's roots as a PEM bundle (curl.se's layout: a `##` header, then the certificates).
pub fn builtin_bundle() -> String {
    let cfg = pem::EncodeConfig::new().set_line_ending(pem::LineEnding::LF);
    let mut out = String::from(
        "##\n## Bundle of CA Root Certificates\n##\n## Written by EnvKit from Mozilla's root store (CCADB, webpki-root-certs).\n## PHP reads it through curl.cainfo and openssl.cafile.\n##\n\n",
    );
    for der in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        out.push_str(&pem::encode_config(&pem::Pem::new("CERTIFICATE", der.as_ref().to_vec()), cfg));
        out.push('\n');
    }
    out
}

/// Classic's syncLocalCaIntoBundle: the bundle without any earlier local-CA block, plus the
/// current CA (when there is one) between the markers.
pub fn with_local_ca(bundle: &str, ca_pem: Option<&str>) -> String {
    let mut base = String::with_capacity(bundle.len());
    let mut rest = bundle;
    while let Some(start) = rest.find(LOCAL_CA_BEGIN) {
        base.push_str(&rest[..start]);
        match rest[start..].find(LOCAL_CA_END) {
            Some(end) => rest = &rest[start + end + LOCAL_CA_END.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    base.push_str(rest);
    let base = base.trim_end();
    match ca_pem.map(str::trim).filter(|c| c.contains("-----BEGIN CERTIFICATE-----")) {
        Some(ca) => format!("{base}\n\n{LOCAL_CA_BEGIN}\n{ca}\n{LOCAL_CA_END}\n"),
        None => format!("{base}\n"),
    }
}

/// The bundle PHP should use, written or refreshed when needed; None when it can't be written
/// (php.ini is then left as it is: a bad bundle never replaces a working setting).
pub fn ensure(data: &DataDir) -> Option<PathBuf> {
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = bundle_path(data);
    let current = if is_valid(&path) { std::fs::read(&path).ok().map(|b| String::from_utf8_lossy(&b).into_owned()) } else { None };
    let base = current.clone().unwrap_or_else(builtin_bundle);
    let ca = std::fs::read_to_string(crate::os::ca::ca_paths(data).0).ok();
    let next = with_local_ca(&base, ca.as_deref());
    if current.as_deref() != Some(next.as_str()) {
        if let Err(e) = std::fs::create_dir_all(data.certs()).and_then(|_| crate::base::atomic::write_atomic(&path, next.as_bytes())) {
            tracing::warn!("PHP CA bundle {}: {e}", path.display());
            return is_valid(&path).then_some(path);
        }
    }
    Some(path)
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().trim_matches('"').trim_matches('\'').replace('\\', "/");
        let s = s.trim_start_matches("//?/").to_string();
        if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// The `curl.cainfo` / `openssl.cafile` lines to upsert into `text` for `bundle`: a key that is
/// missing, empty, already EnvKit's, or names a file that is gone. A user's own value naming a
/// file that exists is kept (left out here).
pub fn ini_values(text: &str, bundle: &Path) -> Vec<(&'static str, String)> {
    let ours = crate::services::render::config_path(bundle);
    INI_KEYS
        .iter()
        .filter(|key| match crate::services::php_ini::get(text, key) {
            None => true,
            Some(v) => {
                let v = v.trim();
                v.is_empty() || same_path(v, &ours) || !Path::new(v).is_file()
            }
        })
        .map(|key| (*key, format!("\"{ours}\"")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_bundle_is_a_valid_pem_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("cacert.pem");
        let b = builtin_bundle();
        std::fs::write(&p, &b).unwrap();
        assert!(is_valid(&p));
        let certs = pem::parse_many(&b).unwrap();
        assert!(certs.len() > 100, "{}", certs.len());
        assert!(certs.iter().all(|c| c.tag() == "CERTIFICATE"));
        assert!(!b.contains('\r'));
        std::fs::write(&p, "-----BEGIN CERTIFICATE-----\n").unwrap();
        assert!(!is_valid(&p), "too small");
        std::fs::write(&p, "<html>".repeat(500)).unwrap();
        assert!(!is_valid(&p), "an HTML page");
    }

    #[test]
    fn the_local_ca_block_is_replaced_in_place() {
        let ca = "-----BEGIN CERTIFICATE-----\nAAA\n-----END CERTIFICATE-----";
        let once = with_local_ca("## bundle\nroots\n", Some(ca));
        assert_eq!(once, format!("## bundle\nroots\n\n{LOCAL_CA_BEGIN}\n{ca}\n{LOCAL_CA_END}\n"));
        let ca2 = ca.replace("AAA", "BBB");
        let twice = with_local_ca(&once, Some(&ca2));
        assert_eq!(twice, format!("## bundle\nroots\n\n{LOCAL_CA_BEGIN}\n{ca2}\n{LOCAL_CA_END}\n"));
        assert_eq!(with_local_ca(&twice, None), "## bundle\nroots\n");
        // Classic's CRLF block.
        let classic = format!("roots\r\n\r\n{LOCAL_CA_BEGIN}\r\n{ca}\r\n{LOCAL_CA_END}\r\n");
        assert_eq!(with_local_ca(&classic, None), "roots\n");
    }

    #[test]
    fn ensure_writes_a_missing_bundle_keeps_a_valid_one_and_adds_the_local_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let p = ensure(&data).unwrap();
        assert_eq!(p, data.certs().join("cacert.pem"));
        assert!(is_valid(&p));
        assert!(!std::fs::read_to_string(&p).unwrap().contains(LOCAL_CA_BEGIN));
        // Classic's downloaded bundle is kept; the local CA is added to it.
        let classic = format!("##\n## Bundle of CA Root Certificates\n##\n{}", "-----BEGIN CERTIFICATE-----\nX\n-----END CERTIFICATE-----\n".repeat(40));
        std::fs::write(&p, &classic).unwrap();
        let ca = "-----BEGIN CERTIFICATE-----\nLOCAL\n-----END CERTIFICATE-----\n";
        std::fs::write(crate::os::ca::ca_paths(&data).0, ca).unwrap();
        ensure(&data).unwrap();
        let got = std::fs::read_to_string(&p).unwrap();
        assert!(got.starts_with(classic.trim_end()), "classic's roots kept");
        assert!(got.ends_with(&format!("{LOCAL_CA_BEGIN}\n{}\n{LOCAL_CA_END}\n", ca.trim())), "{got}");
        // A broken file is replaced by the built-in roots.
        std::fs::write(&p, "oops").unwrap();
        ensure(&data).unwrap();
        let got = std::fs::read_to_string(&p).unwrap();
        assert!(got.contains("Mozilla") && got.contains("LOCAL"));
    }

    #[test]
    fn ini_values_set_empty_missing_and_stale_values_and_keep_a_users_own() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("certs").join("cacert.pem");
        let ours = format!("\"{}\"", crate::services::render::config_path(&bundle));
        // Missing keys (the new app's seed) and empty ones.
        assert_eq!(ini_values("[PHP]\n", &bundle), vec![("curl.cainfo", ours.clone()), ("openssl.cafile", ours.clone())]);
        assert_eq!(ini_values("curl.cainfo =\nopenssl.cafile = \"\"\n", &bundle).len(), 2);
        // A commented-out line is not a value.
        assert_eq!(ini_values(";curl.cainfo = C:/mine.pem\n", &bundle).len(), 2);
        // A user's own bundle that exists is kept.
        let mine = tmp.path().join("corp.pem");
        std::fs::write(&mine, "x").unwrap();
        let text = format!("curl.cainfo = \"{}\"\nopenssl.cafile =\n", mine.display());
        assert_eq!(ini_values(&text, &bundle), vec![("openssl.cafile", ours.clone())]);
        // A value naming a file that is gone is repaired.
        let gone = tmp.path().join("old").join("cacert.pem");
        assert_eq!(ini_values(&format!("curl.cainfo = {}\nopenssl.cafile = {}\n", gone.display(), mine.display()), &bundle), vec![("curl.cainfo", ours.clone())]);
    }
}
