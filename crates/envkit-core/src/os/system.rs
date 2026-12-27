//! System integration on Linux: /etc/hosts, CA trust, ports below 1024.
//!
//! Anything that needs root goes through `envkit-helper` via an elevation
//! command (`pkexec` by default; `ENVKIT_ELEVATE` overrides it, tests use
//! `sudo -n`). Browser trust in NSS databases is per user and needs no root.
//! None of this exists on macOS/Windows builds (`cfg(target_os = "linux")` in lib.rs).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{json, Value};

pub const NSS_NICK: &str = crate::base::identity::IDENTITY.ca_name;
pub const BIND_DIR: &str = "/usr/local/lib/envkit/bin";
const CA_FILE_NAME: &str = "envkit-local-ca.crt";
const SYSTEM_CA_DIRS: &[&str] = &[
    "/usr/local/share/ca-certificates",
    "/etc/pki/ca-trust/source/anchors",
    "/etc/ca-certificates/trust-source/anchors",
];

fn helper_path() -> PathBuf {
    if let Some(p) = std::env::var_os("ENVKIT_HELPER") {
        return p.into();
    }
    let installed = PathBuf::from("/usr/lib/envkit/envkit-helper");
    let own = std::env::current_exe().map(|e| e.with_file_name("envkit-helper")).unwrap_or_else(|_| installed.clone());
    // The package's helper belongs to the official EnvKit: a development build brings its own.
    if installed.exists() && (crate::base::identity::OFFICIAL || !own.exists()) {
        return installed;
    }
    own
}

/// True when `helper` sits inside a running AppImage's FUSE mount (`$APPDIR`, `/tmp/.mount_*`).
/// That mount is readable by the user only, so pkexec (root) can't open it:
/// "Error accessing /tmp/.mount_…/usr/bin/envkit-helper: Permission denied".
fn in_appimage_mount(helper: &Path, appdir: Option<&Path>) -> bool {
    appdir.is_some_and(|d| !d.as_os_str().is_empty() && helper.starts_with(d))
        || helper.strip_prefix("/tmp").ok().and_then(|p| p.components().next()).is_some_and(|c| c.as_os_str().to_string_lossy().starts_with(".mount_"))
}

/// Copies the helper into `dir` (made 0700, the user's own) so root can run it. Copied each time,
/// so the copy always matches the running AppImage.
fn stage_helper(helper: &Path, dir: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join("envkit-helper");
    let tmp = dir.join(format!(".envkit-helper.{}", std::process::id()));
    std::fs::copy(helper, &tmp).map_err(|e| format!("copy {}: {e}", helper.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// The helper path to hand to the elevation command: outside an AppImage mount as is, inside one
/// a copy in `$XDG_RUNTIME_DIR/envkit` (or `~/.cache/envkit`), which root can read.
fn runnable_helper() -> Result<PathBuf, String> {
    let helper = helper_path();
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    if std::env::var_os("ENVKIT_HELPER").is_some() || !in_appimage_mount(&helper, appdir.as_deref()) {
        return Ok(helper);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .ok_or("no runtime or home folder to copy envkit-helper to")?;
    stage_helper(&helper, &base.join("envkit"))
}

/// Runs one helper verb with root rights. `stdin` is passed through (the CA PEM).
pub fn elevate(args: &[&str], stdin: Option<&str>) -> Result<String, String> {
    let elevate = std::env::var("ENVKIT_ELEVATE").unwrap_or_else(|_| "pkexec".into());
    let mut parts = elevate.split_whitespace();
    let prog = parts.next().ok_or("ENVKIT_ELEVATE is empty")?;
    let helper = runnable_helper()?;
    let mut cmd = crate::base::process::std_command(prog);
    cmd.args(parts).arg(helper).args(args);
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{prog}: {e}"))?;
    if let (Some(text), Some(mut sin)) = (stdin, child.stdin.take()) {
        sin.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = crate::os::elevated_wait::output(child, crate::os::elevated_wait::limit(args.first().copied()), !nix::unistd::geteuid().is_root())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    Err(crate::os::pkexec::error_message(out.status.code(), &String::from_utf8_lossy(&out.stderr), &out.status.to_string()))
}

/// `electron`: this build runs on the Electron app's data (migration.rs), so the helper writes
/// Electron's own `# BEGIN envkit` block instead of a second one.
/// `plan.keep`: wanted names the helper won't write; their lines in the block stay (`--keep`).
/// `plan.tld`: the configured TLD when it isn't a reserved local one (`--tld`).
pub fn hosts_sync(plan: &crate::os::hosts_file::HostsPlan, electron: bool) -> Result<String, String> {
    elevate(&crate::os::hosts_file::helper_args(plan, electron).iter().map(String::as_str).collect::<Vec<_>>(), None)
}

/// Names in /etc/hosts that resolve to loopback (checks before asking for a prompt).
pub fn hosts_has_all(hosts_text: &str, names: &[String]) -> bool {
    names.iter().all(|n| {
        hosts_text.lines().any(|l| {
            let mut it = l.split('#').next().unwrap_or("").split_whitespace();
            matches!(it.next(), Some("127.0.0.1")) && it.any(|h| h == n)
        })
    })
}

// ── trust ────────────────────────────────────────────────────────────────

pub fn system_trusted(pem: &str) -> bool {
    SYSTEM_CA_DIRS.iter().any(|d| std::fs::read_to_string(Path::new(d).join(CA_FILE_NAME)).map(|t| t.trim() == pem.trim()).unwrap_or(false))
}

/// EnvKit Dev only: the system store holds another EnvKit's CA (ca.rs).
fn other_ca_installed() -> bool {
    let dirs: Vec<&Path> = SYSTEM_CA_DIRS.iter().map(Path::new).collect();
    crate::os::ca::another_envkits(crate::base::identity::OFFICIAL, &dirs, CA_FILE_NAME)
}
const OTHER_CA: &str = "The system store holds the installed EnvKit's certificate, and this development build leaves it alone.";

fn have(cmd: &str) -> bool {
    crate::base::process::std_command("sh").arg("-c").arg(format!("command -v {cmd}")).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

/// The user's NSS databases: Chromium/GNOME's ~/.pki/nssdb and each Firefox profile.
pub fn nss_databases(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![home.join(".pki/nssdb")];
    for base in [home.join(".mozilla/firefox"), home.join("snap/firefox/common/.mozilla/firefox")] {
        if let Ok(rd) = std::fs::read_dir(&base) {
            let mut profiles: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("cert9.db").exists()).collect();
            profiles.sort();
            out.extend(profiles);
        }
    }
    out
}

fn certutil(args: &[&str]) -> Result<(), String> {
    let out = crate::base::process::std_command("certutil").args(args).output().map_err(|e| format!("certutil: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn nss_has(db: &Path) -> bool {
    db.join("cert9.db").exists() && certutil(&["-L", "-d", &format!("sql:{}", db.display()), "-n", NSS_NICK]).is_ok()
}

pub fn trust_status(home: &Path, pem: &str) -> Value {
    let nss: Vec<Value> = if have("certutil") {
        nss_databases(home).iter().filter(|d| d.join("cert9.db").exists()).map(|d| json!({ "db": d, "trusted": nss_has(d) })).collect()
    } else {
        vec![]
    };
    json!({
        "system": system_trusted(pem),
        "nss": nss,
        "certutil": have("certutil"),
    })
}

/// System store via the helper, then every NSS database (creating ~/.pki/nssdb
/// when missing, as Chromium would). Each part reports on its own.
pub fn trust(home: &Path, pem: &str, ca_path: &Path) -> Value {
    let system = if other_ca_installed() { Err(OTHER_CA.into()) } else { elevate(&["ca-install"], Some(pem)) };
    let mut nss = vec![];
    if have("certutil") {
        for db in nss_databases(home) {
            let spec = format!("sql:{}", db.display());
            let res = (|| {
                if !db.join("cert9.db").exists() {
                    if db.ends_with(".pki/nssdb") {
                        std::fs::create_dir_all(&db).map_err(|e| e.to_string())?;
                        certutil(&["-N", "-d", &spec, "--empty-password"])?;
                    } else {
                        return Ok(());
                    }
                }
                certutil(&["-A", "-d", &spec, "-n", NSS_NICK, "-t", "C,,", "-i", &ca_path.to_string_lossy()])
            })();
            nss.push(json!({ "db": db, "ok": res.is_ok(), "error": res.err() }));
        }
    }
    json!({ "system": { "ok": system.is_ok(), "error": system.err() }, "nss": nss, "certutil": have("certutil") })
}

pub fn untrust(home: &Path) -> Value {
    let system = if other_ca_installed() { Err(OTHER_CA.into()) } else { elevate(&["ca-remove"], None) };
    let mut nss = vec![];
    if have("certutil") {
        for db in nss_databases(home) {
            if nss_has(&db) {
                let res = certutil(&["-D", "-d", &format!("sql:{}", db.display()), "-n", NSS_NICK]);
                nss.push(json!({ "db": db, "ok": res.is_ok(), "error": res.err() }));
            }
        }
    }
    json!({ "system": { "ok": system.is_ok(), "error": system.err() }, "nss": nss })
}

// ── ports below 1024 ─────────────────────────────────────────────────────

/// The capped copy of `name`, if the helper installed one.
pub fn bind_binary(name: &str) -> Option<PathBuf> {
    let p = Path::new(BIND_DIR).join(name);
    p.is_file().then_some(p)
}

pub fn enable_low_ports(name: &str, source: &Path) -> Result<String, String> {
    elevate(&["bind-install", name, &source.to_string_lossy()], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_check_reads_loopback_entries_only() {
        let hosts = "127.0.0.1 localhost\n# 127.0.0.1 off.test\n127.0.0.1\thello.test blog.test\n10.0.0.1 lan.test\n";
        assert!(hosts_has_all(hosts, &["hello.test".into(), "blog.test".into()]));
        assert!(!hosts_has_all(hosts, &["off.test".into()]));
        assert!(!hosts_has_all(hosts, &["lan.test".into()]));
    }

    #[test]
    fn nss_dbs_include_firefox_profiles() {
        let d = tempfile::tempdir().unwrap();
        let prof = d.path().join(".mozilla/firefox/abc.default-release");
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(prof.join("cert9.db"), "").unwrap();
        std::fs::create_dir_all(d.path().join(".mozilla/firefox/no-db")).unwrap();
        let dbs = nss_databases(d.path());
        assert_eq!(dbs, vec![d.path().join(".pki/nssdb"), prof]);
    }

    // A real message (AppImage), verbatim: "Error occurred in handler for
    // 'envkit:ports:enableLow': Error: not authorised: Error accessing
    // /tmp/.mount_EnvKitHEpbFD/usr/bin/envkit-helper: Permission denied"
    #[test]
    fn helper_in_appimage_mount_is_staged_where_root_can_read_it() {
        let reported = Path::new("/tmp/.mount_EnvKitHEpbFD/usr/bin/envkit-helper");
        assert!(in_appimage_mount(reported, Some(Path::new("/tmp/.mount_EnvKitHEpbFD"))));
        assert!(in_appimage_mount(reported, None));
        assert!(!in_appimage_mount(Path::new("/usr/lib/envkit/envkit-helper"), None));
        assert!(!in_appimage_mount(Path::new("/usr/lib/envkit/envkit-helper"), Some(Path::new(""))));
        assert!(!in_appimage_mount(Path::new("/tmp/build/envkit-helper"), None));

        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("mount/usr/bin/envkit-helper");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, "v1").unwrap();
        let staged = stage_helper(&src, &d.path().join("run/envkit")).unwrap();
        assert_eq!(staged, d.path().join("run/envkit/envkit-helper"));
        assert_eq!(std::fs::read_to_string(&staged).unwrap(), "v1");
        assert_eq!(std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(d.path().join("run/envkit")).unwrap().permissions().mode() & 0o777, 0o700);
        // A newer AppImage replaces the copy.
        std::fs::write(&src, "v2").unwrap();
        assert_eq!(std::fs::read_to_string(stage_helper(&src, &d.path().join("run/envkit")).unwrap()).unwrap(), "v2");
    }

    #[test]
    fn elevation_failure_is_reported() {
        std::env::set_var("ENVKIT_HELPER", "/nonexistent/helper");
        std::env::set_var("ENVKIT_ELEVATE", "false");
        assert!(elevate(&["hosts-clear"], None).is_err());
        std::env::remove_var("ENVKIT_ELEVATE");
        std::env::remove_var("ENVKIT_HELPER");
    }
}
