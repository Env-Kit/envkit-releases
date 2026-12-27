//! Host keys for the SSH section: `<data>/ssh/known_hosts` (OpenSSH format, so it can be read
//! and edited by hand). The known_hosts of an extension (extensions.rs) is read too: a server it
//! already trusted opens without a question. The user's own `~/.ssh` files are never written.
//!
//! A key the files don't have for the server is asked about (trust on first use). A key of the
//! same type that differs from the trusted one is a hard stop: never accepted automatically,
//! also not on a reconnect; only "Replace key" (typed confirmation in the window) changes it.

use std::path::{Path, PathBuf};

use crate::base::ssh_keys::{fingerprint, host_pattern, keys_for, HostKey};

pub fn path(data_root: &Path) -> PathBuf {
    super::dir(data_root).join("known_hosts")
}

/// The files read when checking a key (ours first).
pub fn files(data_root: &Path) -> Vec<PathBuf> {
    std::iter::once(path(data_root)).chain(crate::extensions::active().map(|x| data_root.join(x.data_folder).join("known_hosts"))).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Trust {
    Known,
    /// No key of this type is trusted for the server (maybe keys of other types are).
    Unknown,
    /// A different key of the same type was trusted: the server's identity changed.
    Changed { old: Vec<HostKey> },
}

/// Checks the key the server presented (`kind`, base64 `blob`) against `files`.
pub fn check(files: &[PathBuf], host: &str, port: u16, kind: &str, blob: &str) -> Trust {
    let pattern = host_pattern(host, port);
    let known: Vec<HostKey> = files.iter().filter_map(|f| crate::base::atomic::read_to_edit(f).ok()).flat_map(|t| keys_for(&t, &pattern)).collect();
    if known.iter().any(|k| k.kind == kind && k.blob == blob) {
        return Trust::Known;
    }
    let same_kind: Vec<HostKey> = known.into_iter().filter(|k| k.kind == kind).collect();
    if same_kind.is_empty() {
        Trust::Unknown
    } else {
        Trust::Changed { old: same_kind }
    }
}

/// Trusts the key in our file. `replace`: earlier keys of the same type for the server go
/// (the answer to a changed key); otherwise they stay next to it.
pub fn trust(file: &Path, host: &str, port: u16, kind: &str, blob: &str, replace: bool) -> Result<(), String> {
    if fingerprint(blob).is_none() || kind.is_empty() || kind.contains(char::is_whitespace) {
        return Err("The server's key could not be read.".into());
    }
    let pattern = host_pattern(host, port);
    let failed = |e: std::io::Error| format!("Could not save the server's key: {}: {e}", file.display());
    let old = crate::base::atomic::read_to_edit_or_new(file).map_err(failed)?.unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| {
            let mut p = l.split_whitespace();
            let (Some(hosts), Some(k)) = (p.next(), p.next()) else { return true };
            let ours = hosts.split(',').any(|h| h == pattern);
            !(ours && (k == kind && (replace || p.next() == Some(blob))))
        })
        .map(str::to_string)
        .collect();
    lines.push(format!("{pattern} {kind} {blob}"));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the server's key: {e}"))?;
    }
    crate::base::atomic::write_atomic_mode(file, &crate::base::atomic::edited_bytes(&format!("{}\n", lines.join("\n"))), Some(0o600)).map_err(|e| format!("Could not save the server's key: {e}"))
}

/// The line to remove from a known_hosts file by hand (shown with a changed key).
pub fn remove_hint(host: &str, port: u16) -> String {
    format!("ssh-keygen -R {}", host_pattern(host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
    const B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6Vn9F4V6r8OHfNH9lJqgH4ZiS2u0Pq5mN3Jc1gTcXz";
    const E: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBEmKSENjQEezOmxkZMy7opKgwFB9nkt5YRrYMjNuG5N87uRgg6CLrbo5wAdT/y6v0mKV0U2w9WZ2WXBuXzRPTCM=";

    #[test]
    fn unknown_then_trusted_then_known() {
        let d = tempfile::tempdir().unwrap();
        let ours = d.path().join("ssh/known_hosts");
        let files = vec![ours.clone(), d.path().join("other/known_hosts")];
        assert_eq!(check(&files, "10.0.0.5", 22, "ssh-ed25519", A), Trust::Unknown);
        trust(&ours, "10.0.0.5", 22, "ssh-ed25519", A, false).unwrap();
        assert_eq!(check(&files, "10.0.0.5", 22, "ssh-ed25519", A), Trust::Known);
        // Another port is another server.
        assert_eq!(check(&files, "10.0.0.5", 2222, "ssh-ed25519", A), Trust::Unknown);
        assert_eq!(std::fs::read_to_string(&ours).unwrap(), format!("10.0.0.5 ssh-ed25519 {A}\n"));
    }

    #[test]
    fn changed_key_is_reported_with_the_old_one() {
        let d = tempfile::tempdir().unwrap();
        let ours = d.path().join("known_hosts");
        trust(&ours, "box", 2222, "ssh-ed25519", A, false).unwrap();
        match check(std::slice::from_ref(&ours), "box", 2222, "ssh-ed25519", B) {
            Trust::Changed { old } => assert_eq!(old[0].blob, A),
            other => panic!("{other:?}"),
        }
        // A key of another type only: asked about, not a hard stop.
        assert_eq!(check(std::slice::from_ref(&ours), "box", 2222, "ecdsa-sha2-nistp256", E), Trust::Unknown);
        // Replace: the old ed25519 line goes.
        trust(&ours, "box", 2222, "ssh-ed25519", B, true).unwrap();
        assert_eq!(check(std::slice::from_ref(&ours), "box", 2222, "ssh-ed25519", B), Trust::Known);
        assert_eq!(check(std::slice::from_ref(&ours), "box", 2222, "ssh-ed25519", A), Trust::Changed { old: vec![keys_for(&format!("[box]:2222 ssh-ed25519 {B}"), "[box]:2222")[0].clone()] });
        assert_eq!(std::fs::read_to_string(&ours).unwrap().lines().count(), 1);
    }

    #[test]
    fn bad_key_refused() {
        let d = tempfile::tempdir().unwrap();
        assert!(trust(&d.path().join("k"), "h", 22, "ssh-ed25519", "not base64!", false).is_err());
        assert_eq!(remove_hint("h", 2222), "ssh-keygen -R [h]:2222");
    }

    #[test]
    fn unreadable_as_utf8_known_hosts_keeps_the_other_servers() {
        let d = tempfile::tempdir().unwrap();
        let ours = d.path().join("known_hosts");
        let mine = [b"# caf\xe9\n10.0.0.9 ssh-ed25519 ".as_slice(), A.as_bytes(), b"\n"].concat();
        std::fs::write(&ours, &mine).unwrap();
        assert_eq!(check(std::slice::from_ref(&ours), "10.0.0.9", 22, "ssh-ed25519", A), Trust::Known);
        trust(&ours, "10.0.0.5", 22, "ssh-ed25519", A, false).unwrap();
        assert!(std::fs::read(&ours).unwrap().starts_with(&mine));
    }
}
