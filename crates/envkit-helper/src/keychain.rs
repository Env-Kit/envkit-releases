//! macOS: the System keychain verbs (Electron's src/helper/cert.ts installRootCert /
//! removeRootCert on darwin), run as root through the admin prompt.
//!
//! Plain `security` commands, so the module builds on every unix and its tests run on Linux with
//! a fake `security`; only the throwaway-keychain test needs a Mac. Paths come from
//! [`MacRoots`]: production uses the fixed system ones. With the `test-seams` feature (test
//! builds only, never a shipped helper) `ENVKIT_HOSTS_FILE`, `ENVKIT_MAC_SYSTEM_KEYCHAIN` and
//! `ENVKIT_SECURITY` replace the hosts file, the keychain and the `security` binary.
//!
//! Removal is by SHA-1 (`delete-certificate -Z`), never by common name as Electron does: the
//! System keychain also holds the Electron app's own "EnvKit Local CA", and only this exact
//! certificate may go.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;

pub const SYSTEM_KEYCHAIN: &str = "/Library/Keychains/System.keychain";

/// Where the macOS verbs read and write.
#[derive(Debug, Clone)]
pub struct MacRoots {
    pub hosts: PathBuf,
    pub hosts_backup: PathBuf,
    pub keychain: PathBuf,
    pub security: PathBuf,
    /// `/etc/resolver` (the `resolver-set` / `resolver-remove` verbs).
    pub resolver_dir: PathBuf,
}

impl MacRoots {
    pub fn system() -> Self {
        #[allow(unused_mut)]
        let mut r = Self {
            hosts: "/etc/hosts".into(),
            hosts_backup: "/etc/hosts.envkit.bak".into(),
            keychain: SYSTEM_KEYCHAIN.into(),
            security: "/usr/bin/security".into(),
            resolver_dir: SYSTEM_RESOLVER_DIR.into(),
        };
        #[cfg(feature = "test-seams")]
        {
            let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
            if let Some(h) = var("ENVKIT_HOSTS_FILE") {
                r.hosts_backup = h.with_extension("envkit.bak");
                r.hosts = h;
            }
            if let Some(k) = var("ENVKIT_MAC_SYSTEM_KEYCHAIN") {
                r.keychain = k;
            }
            if let Some(s) = var("ENVKIT_SECURITY") {
                r.security = s;
            }
            if let Some(d) = var("ENVKIT_RESOLVER_DIR") {
                r.resolver_dir = d;
            }
        }
        r
    }

    /// The hosts part as the shared unix [`Roots`] (hosts_set).
    pub fn hosts_roots(&self) -> Roots {
        Roots { hosts: self.hosts.clone(), hosts_backup: self.hosts_backup.clone(), ca_dirs: vec![], bind_dir: PathBuf::new() }
    }
}

/// `security <args>`: Ok(stdout) or Err(stdout + stderr).
fn security(roots: &MacRoots, args: &[&str]) -> std::result::Result<String, String> {
    let out = Command::new(&roots.security)
        .args(args)
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .output()
        .map_err(|e| format!("{}: {e}", roots.security.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr)).trim().to_string())
    }
}

/// A SHA-1 thumbprint: 40 hex digits (colons and spaces allowed, as Keychain Access shows it).
pub fn normalize_sha1(s: &str) -> Result<String> {
    let hex: String = s.chars().filter(|c| *c != ':' && !c.is_whitespace()).collect::<String>().to_ascii_uppercase();
    if hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex)
    } else {
        Err(HelperError::Invalid(format!("{s:?} is not a SHA-1 thumbprint")))
    }
}

/// What a failed `security delete-certificate` means (cert.ts classifyCertRemovalOutput).
#[derive(Debug, PartialEq, Eq)]
pub enum RemovalOutcome {
    NotFound,
    Denied,
    Failed,
}

pub fn classify_removal_output(out: &str) -> RemovalOutcome {
    let l = out.to_lowercase();
    if l.contains("unable to delete certificate matching") && !l.contains("seckeychain") {
        return RemovalOutcome::NotFound;
    }
    // isNotFoundOutput
    let not_found = ["cannot find", "0x80092004", "no certificates", "not found", "does not exist", "could not be found", "itemnotfound", "errsecitemnotfound"];
    if not_found.iter().any(|n| l.contains(n)) {
        return RemovalOutcome::NotFound;
    }
    let denied = [
        "write permissions error",
        "user interaction is not allowed",
        "authorization was denied",
        "authorization was canceled",
        "authorization was cancelled",
        "user canceled",
        "user cancelled",
        "ui canceled",
        "ui cancelled",
        "errauthorization",
        "operation not permitted",
        "permission denied",
        "access is denied",
    ];
    if denied.iter().any(|d| l.contains(d)) {
        return RemovalOutcome::Denied;
    }
    RemovalOutcome::Failed
}

/// The `add-trusted-cert` arguments (cert.ts runSecurityAddTrustedCert): `-d` = the admin trust
/// domain, for the System keychain.
pub fn add_trusted_cert_args(keychain: &Path, cert: &Path, admin_domain: bool) -> Vec<String> {
    let mut a = vec!["add-trusted-cert".to_string()];
    if admin_domain {
        a.push("-d".into());
    }
    a.extend(["-r".into(), "trustRoot".into(), "-k".into(), keychain.to_string_lossy().into_owned(), cert.to_string_lossy().into_owned()]);
    a
}

/// Re-adding an already-trusted cert is success (`/already|exists|duplicate/i`).
pub fn is_already_output(out: &str) -> bool {
    let l = out.to_lowercase();
    ["already", "exists", "duplicate"].iter().any(|w| l.contains(w))
}

/// Writes the managed hosts block, then flushes the resolver cache (dns-cache.ts: a stale
/// negative answer for a `.test` name otherwise survives the sync, issue #111).
pub fn mac_hosts_set(roots: &MacRoots, names: &[String], electron: bool, flush: bool) -> Result<bool> {
    mac_hosts_set_req(roots, &HostsRequest { names, electron, ..Default::default() }, flush)
}

/// [`mac_hosts_set`] for a full request (names to keep, the configured TLD).
pub fn mac_hosts_set_req(roots: &MacRoots, req: &HostsRequest, flush: bool) -> Result<bool> {
    let changed = hosts_set_req(&roots.hosts_roots(), req)?;
    if changed && flush {
        let _ = flush_dns();
    }
    Ok(changed)
}

/// dns-cache.ts flushDnsCache on darwin: dscacheutil, then the HUP that empties mDNSResponder.
pub fn flush_dns() -> Result<Vec<String>> {
    let run = |prog: &str, args: &[&str]| Command::new(prog).args(args).env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").output().is_ok_and(|o| o.status.success());
    let mut steps = vec![];
    if run("/usr/bin/dscacheutil", &["-flushcache"]) {
        steps.push("dscacheutil -flushcache".to_string());
    }
    for p in ["mDNSResponder", "mDNSResponderHelper"] {
        if run("/usr/bin/killall", &["-HUP", p]) {
            steps.push(format!("killall -HUP {p}"));
            return Ok(steps);
        }
    }
    Err(HelperError::Command("Could not flush the DNS cache: killall -HUP mDNSResponder failed".into()))
}

/// The CA file the caller named, read by root (at most 16 KB) and checked ([`validate_ca_pem`]),
/// then written to a root-only temp file: `security` reads that copy, never a
/// path the user could swap between the check and the import.
pub fn mac_ca_install(roots: &MacRoots, ca_file: &Path) -> Result<()> {
    let f = fs::File::open(ca_file).map_err(|e| HelperError::Io(ca_file.to_path_buf(), e))?;
    let mut buf = Vec::new();
    f.take(16 * 1024 + 1).read_to_end(&mut buf).map_err(|e| HelperError::Io(ca_file.to_path_buf(), e))?;
    if buf.len() > 16 * 1024 {
        return Err(HelperError::Invalid("certificate file too large".into()));
    }
    let pem = String::from_utf8(buf).map_err(|_| HelperError::Invalid("expected exactly one PEM certificate".into()))?;
    validate_ca_pem(&pem)?;
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = std::env::temp_dir().join(format!(".envkit-ca-{}-{}.crt", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = fs::remove_file(&tmp);
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(|e| HelperError::Io(tmp.clone(), e))?;
        out.write_all(pem.as_bytes()).map_err(|e| HelperError::Io(tmp.clone(), e))?;
    }
    let args = add_trusted_cert_args(&roots.keychain, &tmp, true);
    let res = security(roots, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let _ = fs::remove_file(&tmp);
    match res {
        Ok(_) => Ok(()),
        Err(e) if is_already_output(&e) => Ok(()),
        Err(e) => Err(HelperError::Command(if e.is_empty() { "security failed to add trusted certificate".into() } else { e })),
    }
}

/// Every copy of the certificate with this SHA-1 out of the keychain (`delete-certificate`
/// removes one match per call; bounded as runSecurityDeleteCertificate is). Ok(removed count);
/// nothing to remove is success.
pub fn mac_ca_remove(roots: &MacRoots, sha1: &str) -> Result<usize> {
    let sha1 = normalize_sha1(sha1)?;
    let keychain = roots.keychain.to_string_lossy().into_owned();
    let mut removed = 0;
    for _ in 0..32 {
        match security(roots, &["delete-certificate", "-Z", &sha1, &keychain]) {
            Ok(_) => removed += 1,
            Err(out) => {
                let outcome = classify_removal_output(&out);
                if outcome == RemovalOutcome::NotFound {
                    break;
                }
                let why = if outcome == RemovalOutcome::Denied { "removing it was not allowed" } else { "removing it failed" };
                let head = if removed > 0 {
                    format!("CA {sha1}: removed {removed} from {keychain}, but another copy is still there")
                } else {
                    format!("CA {sha1} is still in {keychain}")
                };
                return Err(HelperError::Command(format!("{head}: {why} ({})", out.trim())));
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_security(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        // A new file per script: rewriting one another test thread just forked with gives ETXTBSY.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let p = dir.join(format!("security-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        fs::write(&p, format!("#!/bin/sh\n[ -n \"$ENVKIT_FAKE_PROBE\" ] && exit 0\necho \"$@\" >> \"{}/calls\"\n{script}\n", dir.display())).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        // A child another test thread forked while the file was open for writing holds that
        // handle until it execs (ETXTBSY). Our handle is closed, so once one start succeeds no
        // later one can fail: wait for that first.
        for _ in 0..200 {
            match std::process::Command::new(&p).env("ENVKIT_FAKE_PROBE", "1").status() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(std::time::Duration::from_millis(5)),
                _ => break,
            }
        }
        p
    }

    fn roots(d: &Path, security: PathBuf) -> MacRoots {
        MacRoots { hosts: d.join("hosts"), hosts_backup: d.join("hosts.bak"), keychain: d.join("System.keychain"), security, resolver_dir: d.join("resolver") }
    }

    #[test]
    fn sha1_is_checked() {
        assert_eq!(normalize_sha1("01:23 456789abcdef0123456789abcdef01234567").unwrap(), "0123456789ABCDEF0123456789ABCDEF01234567");
        for bad in ["", "abc", "zz23456789abcdef0123456789abcdef01234567", "-c EnvKit"] {
            assert!(normalize_sha1(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn removal_output_classes() {
        // Real texts from cert.ts's comment (macOS 27, scratch keychain).
        assert_eq!(classify_removal_output("Unable to delete certificate matching \"X\""), RemovalOutcome::NotFound);
        assert_eq!(classify_removal_output("security: SecKeychainItemDelete: Write permissions error."), RemovalOutcome::Denied);
        assert_eq!(classify_removal_output("SecKeychainSearchCopyNext: The specified item could not be found in the keychain."), RemovalOutcome::NotFound);
        assert_eq!(classify_removal_output("boom"), RemovalOutcome::Failed);
    }

    #[test]
    fn install_uses_the_admin_domain_and_a_private_copy() {
        let d = tempfile::tempdir().unwrap();
        let sec = fake_security(d.path(), "exit 0");
        let r = roots(d.path(), sec);
        let ca = d.path().join("ca.crt");
        fs::write(&ca, test_cert("EnvKit Local CA", true)).unwrap();
        mac_ca_install(&r, &ca).unwrap();
        let calls = fs::read_to_string(d.path().join("calls")).unwrap();
        assert!(calls.starts_with(&format!("add-trusted-cert -d -r trustRoot -k {} ", r.keychain.display())), "{calls}");
        assert!(!calls.contains(&ca.display().to_string()), "security reads the root-only copy: {calls}");
        // Not one PEM certificate: refused before security runs.
        fs::write(&ca, test_cert("EnvKit Local CA", true).repeat(2)).unwrap();
        assert!(mac_ca_install(&r, &ca).is_err());
        fs::write(&ca, test_cert("Example Root CA", true)).unwrap();
        assert!(mac_ca_install(&r, &ca).is_err());
        fs::write(&ca, vec![b'a'; 20 * 1024]).unwrap();
        assert!(mac_ca_install(&r, &ca).is_err());
        assert_eq!(fs::read_to_string(d.path().join("calls")).unwrap().lines().count(), 1);
    }

    #[test]
    fn install_already_trusted_is_success_and_errors_come_back() {
        let d = tempfile::tempdir().unwrap();
        let ca = d.path().join("ca.crt");
        fs::write(&ca, test_cert("EnvKit Local CA", true)).unwrap();
        let r = roots(d.path(), fake_security(d.path(), "echo 'The specified item already exists in the keychain.' >&2; exit 1"));
        mac_ca_install(&r, &ca).unwrap();
        let r = roots(d.path(), fake_security(d.path(), "echo 'SecTrustSettingsSetTrustSettings: denied' >&2; exit 1"));
        assert!(mac_ca_install(&r, &ca).unwrap_err().to_string().contains("denied"));
    }

    #[test]
    fn remove_loops_until_none_left() {
        let d = tempfile::tempdir().unwrap();
        // Two copies: the third call finds none.
        let sec = fake_security(
            d.path(),
            &format!("n=$(wc -l < \"{0}/calls\"); [ \"$n\" -le 2 ] && exit 0; echo 'Unable to delete certificate matching \"x\"' >&2; exit 1", d.path().display()),
        );
        let r = roots(d.path(), sec);
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(mac_ca_remove(&r, sha).unwrap(), 2);
        let calls = fs::read_to_string(d.path().join("calls")).unwrap();
        assert!(calls.lines().all(|l| l == format!("delete-certificate -Z {} {}", sha.to_uppercase(), r.keychain.display())), "{calls}");
        let denied = roots(d.path(), fake_security(d.path(), "echo 'security: SecKeychainItemDelete: Write permissions error.' >&2; exit 1"));
        let e = mac_ca_remove(&denied, sha).unwrap_err().to_string();
        assert!(e.contains("is still in") && e.contains("not allowed"), "{e}");
        assert!(mac_ca_remove(&r, "-c EnvKit Local CA").is_err(), "never by name");
    }

    #[test]
    fn hosts_set_writes_the_seam_file() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path(), PathBuf::from("/bin/false"));
        fs::write(&r.hosts, "127.0.0.1 localhost\n").unwrap();
        assert!(mac_hosts_set(&r, &["a.test".into()], false, false).unwrap());
        let text = fs::read_to_string(&r.hosts).unwrap();
        assert!(text.contains("127.0.0.1\ta.test\n"), "{text}");
        assert_eq!(text.contains("::1\ta.test\n"), cfg!(target_os = "macos"));
        assert!(mac_hosts_set(&r, &[], false, false).unwrap());
        assert_eq!(fs::read_to_string(&r.hosts).unwrap(), "127.0.0.1 localhost\n");
    }

    /// The real `security` on a throwaway keychain file (never the login or System keychain, and
    /// no trust settings: `add-certificates`, not `add-trusted-cert`, which writes the user's
    /// trust settings whatever `-k` says).
    #[cfg(target_os = "macos")]
    #[test]
    fn remove_by_sha1_on_a_throwaway_keychain() {
        let d = tempfile::tempdir().unwrap();
        let kc = d.path().join("throwaway.keychain-db");
        let sec = |args: &[&str]| Command::new("/usr/bin/security").args(args).output().unwrap();
        assert!(sec(&["create-keychain", "-p", "throwaway", kc.to_str().unwrap()]).status.success());
        // create-keychain also puts it on the user's search list; delete-keychain (on drop, even
        // after a failed assert) takes it off again. The list itself is never rewritten here.
        struct Gone(PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = Command::new("/usr/bin/security").arg("delete-keychain").arg(&self.0).output();
            }
        }
        let _gone = Gone(kc.clone());
        // A throwaway self-signed CA.
        let key = d.path().join("k.pem");
        let crt = d.path().join("c.pem");
        let ok = Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=EnvKit Next Keychain Test", "-keyout"])
            .arg(&key)
            .arg("-out")
            .arg(&crt)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        assert!(sec(&["add-certificates", "-k", kc.to_str().unwrap(), crt.to_str().unwrap()]).status.success());
        let listing = String::from_utf8_lossy(&sec(&["find-certificate", "-a", "-Z", kc.to_str().unwrap()]).stdout).into_owned();
        let sha = listing.lines().find_map(|l| l.strip_prefix("SHA-1 hash: ")).unwrap().trim().to_string();
        let r = MacRoots { hosts: d.path().join("hosts"), hosts_backup: d.path().join("hosts.bak"), keychain: kc.clone(), security: "/usr/bin/security".into(), resolver_dir: d.path().join("resolver") };
        // Another SHA-1: nothing removed, nothing failed.
        assert_eq!(mac_ca_remove(&r, "0123456789abcdef0123456789abcdef01234567").unwrap(), 0);
        assert_eq!(mac_ca_remove(&r, &sha).unwrap(), 1);
        let after = String::from_utf8_lossy(&sec(&["find-certificate", "-a", "-Z", kc.to_str().unwrap()]).stdout).into_owned();
        assert!(!after.contains(&sha), "{after}");
    }
}
