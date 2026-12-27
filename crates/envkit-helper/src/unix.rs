//! Linux/macOS: the verbs as root (pkexec), on the fixed system paths in [`Roots`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::*;

fn io_err(p: &Path) -> impl FnOnce(io::Error) -> HelperError + '_ {
    move |e| HelperError::Io(p.to_path_buf(), e)
}

/// Where each verb writes. `Roots::system()` in production.
#[derive(Debug, Clone)]
pub struct Roots {
    pub hosts: PathBuf,
    pub hosts_backup: PathBuf,
    /// Debian/Ubuntu: /usr/local/share/ca-certificates; Fedora: /etc/pki/ca-trust/source/anchors.
    pub ca_dirs: Vec<(PathBuf, &'static str)>,
    pub bind_dir: PathBuf,
}

impl Roots {
    pub fn system() -> Self {
        Self {
            hosts: "/etc/hosts".into(),
            hosts_backup: "/etc/hosts.envkit.bak".into(),
            ca_dirs: vec![
                ("/usr/local/share/ca-certificates".into(), "update-ca-certificates"),
                ("/etc/pki/ca-trust/source/anchors".into(), "update-ca-trust"),
                ("/etc/ca-certificates/trust-source/anchors".into(), "trust extract-compat"),
            ],
            bind_dir: "/usr/local/lib/envkit/bin".into(),
        }
    }
}


/// Replaces `path` keeping its mode and owner. Rename when possible; when the
/// file is a mount point (Docker bind-mounts /etc/hosts, rename gives EBUSY)
/// fall back to rewriting the same inode.
pub fn replace_file(path: &Path, body: &[u8]) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = fs::metadata(path).map_err(io_err(path))?;
    let dir = path.parent().unwrap_or(Path::new("/"));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let tmp = dir.join(format!(".{name}.envkit-tmp"));
    let attempt = (|| -> io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(meta.mode() & 0o7777))?;
        let _ = nix::unistd::chown(&tmp, Some(meta.uid().into()), Some(meta.gid().into()));
        fs::rename(&tmp, path)
    })();
    match attempt {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(nix::libc::EBUSY) | Some(nix::libc::EXDEV)) => {
            let _ = fs::remove_file(&tmp);
            let mut f = fs::OpenOptions::new().write(true).truncate(true).open(path).map_err(io_err(path))?;
            f.write_all(body).map_err(io_err(path))?;
            f.sync_all().map_err(io_err(path))
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(HelperError::Io(path.to_path_buf(), e))
        }
    }
}

/// Writes the managed block; keeps a one-time backup of the original file.
pub fn hosts_set(roots: &Roots, names: &[String], electron: bool) -> Result<bool> {
    hosts_set_req(roots, &HostsRequest { names, electron, ..Default::default() })
}

/// [`hosts_set`] for a full request (names to keep, the configured TLD).
pub fn hosts_set_req(roots: &Roots, req: &HostsRequest) -> Result<bool> {
    let text = fs::read_to_string(&roots.hosts).map_err(io_err(&roots.hosts))?;
    let next = render_hosts_req(&text, req, cfg!(target_os = "macos"), "\n")?;
    if next == text {
        return Ok(false);
    }
    if !roots.hosts_backup.exists() {
        fs::write(&roots.hosts_backup, &text).map_err(io_err(&roots.hosts_backup))?;
    }
    replace_file(&roots.hosts, next.as_bytes())?;
    Ok(true)
}

fn run(cmdline: &str) -> Result<()> {
    let mut parts = cmdline.split_whitespace();
    let prog = parts.next().ok_or_else(|| HelperError::Command("empty command".into()))?;
    let out = std::process::Command::new(prog)
        .args(parts)
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .output()
        .map_err(|e| HelperError::Command(format!("{prog}: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(HelperError::Command(format!("{cmdline} failed: {}", String::from_utf8_lossy(&out.stderr).trim())))
    }
}

/// The first trust-store folder that exists on this distro, with its refresh command.
fn trust_store(roots: &Roots) -> Result<&(PathBuf, &'static str)> {
    roots
        .ca_dirs
        .iter()
        .find(|(d, _)| d.is_dir())
        .ok_or_else(|| HelperError::Command("no supported system trust store found (ca-certificates / ca-trust / p11-kit)".into()))
}

pub fn ca_install(roots: &Roots, pem: &str, refresh: bool) -> Result<PathBuf> {
    validate_ca_pem(pem)?;
    let (dir, cmd) = trust_store(roots)?;
    let dest = dir.join(CA_FILE_NAME);
    let tmp = dir.join(format!(".{CA_FILE_NAME}.tmp"));
    fs::write(&tmp, pem).map_err(io_err(&tmp))?;
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).map_err(io_err(&tmp))?;
    }
    fs::rename(&tmp, &dest).map_err(io_err(&dest))?;
    if refresh {
        run(cmd)?;
    }
    Ok(dest)
}

pub fn ca_remove(roots: &Roots, refresh: bool) -> Result<bool> {
    let mut removed = false;
    for (dir, cmd) in &roots.ca_dirs {
        let p = dir.join(CA_FILE_NAME);
        if p.exists() {
            fs::remove_file(&p).map_err(io_err(&p))?;
            removed = true;
            if refresh {
                // Debian keeps a symlink + bundle entry until --fresh.
                if cmd.starts_with("update-ca-certificates") {
                    run("update-ca-certificates --fresh")?;
                } else {
                    run(cmd)?;
                }
            }
        }
    }
    Ok(removed)
}

// ── low ports ─────────────────────────────────────────────────────────────

pub fn validate_bind_name(name: &str) -> Result<()> {
    let ok = !name.is_empty() && name.len() <= 32 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(HelperError::Invalid(format!("bad binary name {name:?}")))
    }
}

/// Copies `src` to a root-owned folder and grants it `cap_net_bind_service`
/// only. The copy, not the distro binary, is capped: a package upgrade can't
/// silently drop it, other users' nginx isn't affected, and the user can't swap
/// the file (any write to it would also clear the capability).
///
/// The source must be a system binary: owned by root, not writable by group or
/// others, world-readable and executable. Otherwise root would be copying (and
/// exposing) a file the caller can't read themselves.
pub fn bind_install(roots: &Roots, src: &Path, name: &str, setcap: bool) -> Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    validate_bind_name(name)?;
    let meta = fs::metadata(src).map_err(io_err(src))?;
    let mode = meta.permissions().mode();
    if !meta.is_file() || mode & 0o111 == 0 {
        return Err(HelperError::Invalid(format!("{} is not an executable file", src.display())));
    }
    if setcap && (meta.uid() != 0 || mode & 0o022 != 0 || mode & 0o005 != 0o005) {
        return Err(HelperError::Invalid(format!("{} must be a root-owned, world-readable system binary", src.display())));
    }
    fs::create_dir_all(&roots.bind_dir).map_err(io_err(&roots.bind_dir))?;
    let dest = roots.bind_dir.join(name);
    let tmp = roots.bind_dir.join(format!(".{name}.tmp"));
    fs::copy(src, &tmp).map_err(io_err(&tmp))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(io_err(&tmp))?;
    if setcap {
        run(&format!("setcap cap_net_bind_service=+ep {}", tmp.display()))?;
    }
    fs::rename(&tmp, &dest).map_err(io_err(&dest))?;
    Ok(dest)
}

pub fn bind_remove(roots: &Roots, name: &str) -> Result<bool> {
    validate_bind_name(name)?;
    let p = roots.bind_dir.join(name);
    if p.exists() {
        fs::remove_file(&p).map_err(io_err(&p))?;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(d: &Path) -> Roots {
        fs::create_dir_all(d.join("etc")).unwrap();
        fs::create_dir_all(d.join("ca")).unwrap();
        Roots {
            hosts: d.join("etc/hosts"),
            hosts_backup: d.join("etc/hosts.envkit.bak"),
            ca_dirs: vec![(d.join("ca"), "true")],
            bind_dir: d.join("bin"),
        }
    }

    #[test]
    fn bad_name_refuses_whole_write() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        fs::write(&r.hosts, "127.0.0.1 localhost\n").unwrap();
        assert!(hosts_set(&r, &["ok.test".into(), "bank.com".into()], false).is_err());
        assert_eq!(fs::read_to_string(&r.hosts).unwrap(), "127.0.0.1 localhost\n");
    }

    #[test]
    fn hosts_set_backs_up_once_and_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        fs::write(&r.hosts, "127.0.0.1 localhost\n").unwrap();
        fs::set_permissions(&r.hosts, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(hosts_set(&r, &["hello.test".into()], false).unwrap());
        assert!(!hosts_set(&r, &["hello.test".into()], false).unwrap(), "no change, no write");
        hosts_set(&r, &["other.test".into()], false).unwrap();
        assert_eq!(fs::read_to_string(&r.hosts_backup).unwrap(), "127.0.0.1 localhost\n");
        assert_eq!(fs::metadata(&r.hosts).unwrap().permissions().mode() & 0o777, 0o644);
    }

    #[test]
    fn ca_install_and_remove() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        assert!(ca_install(&r, &test_cert("Example Root CA", true), false).is_err(), "not EnvKit's");
        let pem = test_cert("EnvKit Local CA", true);
        let dest = ca_install(&r, &pem, false).unwrap();
        assert_eq!(fs::read_to_string(&dest).unwrap(), pem);
        assert!(ca_remove(&r, false).unwrap());
        assert!(!dest.exists());
        assert!(!ca_remove(&r, false).unwrap());
    }

    #[test]
    fn bind_copy_is_a_separate_file() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        let src = d.path().join("nginx");
        fs::write(&src, "#!/bin/sh\n").unwrap();
        assert!(bind_install(&r, &src, "nginx", false).is_err(), "not executable");
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        let dest = bind_install(&r, &src, "nginx", false).unwrap();
        assert_eq!(dest, r.bind_dir.join("nginx"));
        assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(bind_install(&r, &src, "../etc/passwd", false).is_err());
        assert!(bind_remove(&r, "nginx").unwrap());
    }
}
