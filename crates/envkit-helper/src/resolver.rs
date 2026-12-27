//! macOS split DNS: `/etc/resolver/<tld>` pointing the system resolver at EnvKit's loopback DNS
//! responder for that one TLD (the classic app's helper/dns-resolver-file.ts and
//! shared/resolver-file.ts). Written once, with one administrator prompt; after that a new site
//! name under the TLD resolves without touching /etc/hosts.
//!
//! The rules, all checked here because this runs as root:
//! - the file is always `<resolver dir>/<tld>`, and `tld` is one of [`RESOLVER_TLDS`] (reserved
//!   for local use: never `local`, `localhost`, a custom or a public TLD);
//! - the body is fixed: the marker line, `nameserver 127.0.0.1`, `port <port>`; the port is an
//!   unprivileged one and never 5353 (mDNS);
//! - a file EnvKit didn't write (Valet, Herd, dnsmasq…) is another tool's configuration: never
//!   overwritten, never removed.
//!
//! Plain file I/O on paths from the caller's [`std::path::Path`], so the tests run on every OS.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::*;

/// First line of every resolver file EnvKit writes (the classic app's RESOLVER_MARKER, byte for
/// byte, so a file it left behind is recognised as EnvKit's own).
pub const RESOLVER_MARKER: &str = "# managed by EnvKit — do not edit; removed when the EnvKit DNS resolver is disabled";
pub const SYSTEM_RESOLVER_DIR: &str = "/etc/resolver";
/// The only nameserver a resolver file EnvKit writes may name.
pub const RESOLVER_NAMESERVER: &str = "127.0.0.1";

/// TLDs EnvKit may claim in /etc/resolver: the reserved local ones a resolver file can hold.
/// Not `local` (Bonjour/mDNS owns it) or `localhost` (the OS answers it itself), and never a
/// custom TLD: a resolver file sends EVERY name under it to loopback, so `dev` or `app` (real
/// internet TLDs the hosts rules allow name by name) would take down every real site there.
pub const RESOLVER_TLDS: &[&str] = &["test", "internal", "home.arpa"];

pub fn validate_resolver_tld(tld: &str) -> Result<()> {
    if RESOLVER_TLDS.contains(&tld) {
        return Ok(());
    }
    Err(HelperError::Invalid(format!("{tld:?} can't get a resolver file (only {})", RESOLVER_TLDS.join(", "))))
}

/// An unprivileged port that isn't mDNS's.
pub fn validate_resolver_port(port: u16) -> Result<()> {
    if port < 1024 || port == 5353 {
        return Err(HelperError::Invalid(format!("{port} can't be the DNS responder's port (1024-65535, not 5353)")));
    }
    Ok(())
}

/// The whole file for `port`.
pub fn render_resolver_file(port: u16) -> Result<String> {
    validate_resolver_port(port)?;
    Ok(format!("{RESOLVER_MARKER}\nnameserver {RESOLVER_NAMESERVER}\nport {port}\n"))
}

/// (nameserver, port) of a file EnvKit wrote; None for anyone else's (the marker must be the first
/// line, whatever the rest says) or one with no nameserver.
pub fn parse_owned_resolver_file(text: &str) -> Option<(String, u16)> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(RESOLVER_MARKER) {
        return None;
    }
    let (mut ns, mut port) = (String::new(), 53u16);
    for raw in lines {
        let line = raw.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        match (it.next().map(str::to_ascii_lowercase).as_deref(), it.next()) {
            (Some("nameserver"), Some(v)) => ns = v.to_string(),
            (Some("port"), Some(v)) => {
                if let Ok(p) = v.parse::<u16>() {
                    if p > 0 {
                        port = p;
                    }
                }
            }
            _ => {}
        }
    }
    (!ns.is_empty()).then_some((ns, port))
}

fn resolver_file(dir: &Path, tld: &str) -> Result<PathBuf> {
    validate_resolver_tld(tld)?;
    Ok(dir.join(tld))
}

/// `resolver-set <tld> <port>`: writes `<dir>/<tld>` (atomic, 0644), refusing a file EnvKit
/// didn't write. Ok(false) when it already said exactly this.
pub fn resolver_set(dir: &Path, tld: &str, port: u16) -> Result<bool> {
    let file = resolver_file(dir, tld)?;
    let body = render_resolver_file(port)?;
    if let Ok(meta) = fs::symlink_metadata(&file) {
        if !meta.is_file() {
            return Err(HelperError::Invalid(format!("{} is not a plain file; leaving it untouched", file.display())));
        }
        let existing = fs::read_to_string(&file).map_err(|e| HelperError::Io(file.clone(), e))?;
        if parse_owned_resolver_file(&existing).is_none() {
            return Err(HelperError::Invalid(format!("{} exists and was not written by EnvKit; leaving it untouched", file.display())));
        }
        if existing == body {
            return Ok(false);
        }
    }
    if !dir.is_dir() {
        fs::create_dir_all(dir).map_err(|e| HelperError::Io(dir.to_path_buf(), e))?;
        set_mode(dir, 0o755);
    }
    let tmp = dir.join(format!(".{tld}.envkit-tmp"));
    let _ = fs::remove_file(&tmp);
    let written = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        set_mode(&tmp, 0o644);
        fs::rename(&tmp, &file)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(HelperError::Io(file, e));
    }
    Ok(true)
}

/// `resolver-remove <tld>`: removes `<dir>/<tld>` only when EnvKit wrote it. Ok(false) when
/// there is none; an error for someone else's.
pub fn resolver_remove(dir: &Path, tld: &str) -> Result<bool> {
    let file = resolver_file(dir, tld)?;
    let Ok(meta) = fs::symlink_metadata(&file) else { return Ok(false) };
    if !meta.is_file() {
        return Err(HelperError::Invalid(format!("{} is not a plain file; leaving it untouched", file.display())));
    }
    let text = fs::read_to_string(&file).map_err(|e| HelperError::Io(file.clone(), e))?;
    if parse_owned_resolver_file(&text).is_none() {
        return Err(HelperError::Invalid(format!("{} was not written by EnvKit; leaving it untouched", file.display())));
    }
    fs::remove_file(&file).map_err(|e| HelperError::Io(file, e))?;
    Ok(true)
}

/// `resolver-clear` (the Homebrew cask's uninstall step): removes every resolver file EnvKit
/// wrote for one of [`RESOLVER_TLDS`], leaving any other tool's alone. The TLDs it removed.
pub fn resolver_clear(dir: &Path) -> Result<Vec<String>> {
    let mut removed = vec![];
    for tld in RESOLVER_TLDS {
        let file = dir.join(tld);
        let ours = fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) && fs::read_to_string(&file).ok().and_then(|t| parse_owned_resolver_file(&t)).is_some();
        if ours && resolver_remove(dir, tld)? {
            removed.push(tld.to_string());
        }
    }
    Ok(removed)
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) {}

/// The arguments of `resolver-set <tld> <port>` / `resolver-remove <tld>`.
pub fn parse_resolver_args(verb: &str, args: &[String]) -> Result<(String, Option<u16>)> {
    match (verb, args) {
        ("resolver-set", [tld, port]) => {
            let port: u16 = port.parse().map_err(|_| HelperError::Invalid(format!("{port:?} is not a port")))?;
            validate_resolver_tld(tld)?;
            validate_resolver_port(port)?;
            Ok((tld.clone(), Some(port)))
        }
        ("resolver-remove", [tld]) => {
            validate_resolver_tld(tld)?;
            Ok((tld.clone(), None))
        }
        _ => Err(HelperError::Invalid(format!("{verb} takes <tld>{}", if verb == "resolver-set" { " <port>" } else { "" }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_dev_tlds_get_a_file() {
        for ok in ["test", "internal", "home.arpa"] {
            assert!(validate_resolver_tld(ok).is_ok(), "{ok}");
        }
        // A custom TLD (`dev`, `app` are real ones) stays on the hosts file, name by name.
        for bad in ["local", "localhost", "dev", "lan", "app", "com", "io", "net", "", "../etc", "a/b", "Test", ".test", "test.", "a..b", "x_y", "123"] {
            assert!(validate_resolver_tld(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_file_is_fixed_and_round_trips() {
        let body = render_resolver_file(15353).unwrap();
        assert_eq!(body, format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\nport 15353\n"));
        assert_eq!(parse_owned_resolver_file(&body), Some(("127.0.0.1".into(), 15353)));
        for bad in [0, 53, 1023, 5353] {
            assert!(render_resolver_file(bad).is_err(), "{bad}");
        }
        // Valet's file, the same nameserver: not ours.
        assert_eq!(parse_owned_resolver_file("nameserver 127.0.0.1\nport 15353\n"), None);
        assert_eq!(parse_owned_resolver_file(&format!("{RESOLVER_MARKER}\n# nothing\n")), None);
        assert_eq!(parse_owned_resolver_file(&format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\n")), Some(("127.0.0.1".into(), 53)));
    }

    #[test]
    fn set_writes_once_and_refuses_a_foreign_file() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("resolver");
        assert!(resolver_set(&dir, "test", 15353).unwrap());
        assert_eq!(fs::read_to_string(dir.join("test")).unwrap(), render_resolver_file(15353).unwrap());
        assert!(!resolver_set(&dir, "test", 15353).unwrap(), "same body: no write");
        assert!(resolver_set(&dir, "test", 15400).unwrap(), "a new port rewrites our own file");
        assert_eq!(parse_owned_resolver_file(&fs::read_to_string(dir.join("test")).unwrap()), Some(("127.0.0.1".into(), 15400)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join("test")).unwrap().permissions().mode() & 0o777, 0o644);
        }
        // Valet's file is left as it is, by set and by remove.
        fs::write(dir.join("internal"), "nameserver 127.0.0.1\n").unwrap();
        assert!(resolver_set(&dir, "internal", 15353).unwrap_err().to_string().contains("not written by EnvKit"));
        assert!(resolver_remove(&dir, "internal").is_err());
        assert_eq!(fs::read_to_string(dir.join("internal")).unwrap(), "nameserver 127.0.0.1\n");
        // Refused names never touch the folder.
        assert!(resolver_set(&dir, "../hosts", 15353).is_err());
        assert!(resolver_set(&dir, "local", 15353).is_err());
        assert!(resolver_set(&dir, "com", 15353).is_err());
        assert!(!d.path().join("hosts").exists());
        // Remove: ours goes, a missing one is fine.
        assert!(resolver_remove(&dir, "test").unwrap());
        assert!(!dir.join("test").exists());
        assert!(!resolver_remove(&dir, "test").unwrap());
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["internal"], "no temp file left behind");
    }

    #[test]
    fn clear_removes_only_envkits_files() {
        let d = tempfile::tempdir().unwrap();
        assert!(resolver_clear(&d.path().join("missing")).unwrap().is_empty());
        resolver_set(d.path(), "test", 15353).unwrap();
        resolver_set(d.path(), "home.arpa", 15353).unwrap();
        fs::write(d.path().join("internal"), "nameserver 127.0.0.1\n").unwrap();
        fs::write(d.path().join("dev"), format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\n")).unwrap();
        assert_eq!(resolver_clear(d.path()).unwrap(), ["test", "home.arpa"]);
        assert!(!d.path().join("test").exists() && !d.path().join("home.arpa").exists());
        assert!(d.path().join("internal").exists(), "Valet's file stays");
        assert!(d.path().join("dev").exists(), "only the TLDs EnvKit can claim");
        assert!(resolver_clear(d.path()).unwrap().is_empty());
    }

    #[test]
    fn a_folder_with_the_tld_name_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("test")).unwrap();
        assert!(resolver_set(d.path(), "test", 15353).is_err());
        assert!(resolver_remove(d.path(), "test").is_err());
        assert!(d.path().join("test").is_dir());
    }

    #[test]
    fn verb_arguments() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_resolver_args("resolver-set", &s(&["test", "15353"])).unwrap(), ("test".into(), Some(15353)));
        assert_eq!(parse_resolver_args("resolver-remove", &s(&["internal"])).unwrap(), ("internal".into(), None));
        for (verb, bad) in [("resolver-set", s(&["test"])), ("resolver-set", s(&["test", "53"])), ("resolver-set", s(&["com", "15353"])), ("resolver-set", s(&["test", "x"])), ("resolver-remove", s(&["test", "1"])), ("resolver-remove", s(&["local"])), ("resolver-set", s(&["dev", "15353"]))] {
            assert!(parse_resolver_args(verb, &bad).is_err(), "{verb} {bad:?}");
        }
    }
}
