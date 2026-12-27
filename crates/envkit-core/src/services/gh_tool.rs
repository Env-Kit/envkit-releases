//! Tools → GitHub CLI (Electron's engine/gh.ts): the official gh release zip unpacked into
//! `<data>/tools/gh`, with `bin/gh.exe` where EnvKit looks for it. Windows only, as in Electron;
//! elsewhere the status reads the same folder (never installed) and an install is refused.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::Fetch;
use crate::base::paths::DataDir;

pub const GH_VERSION: &str = "2.108.0";
/// sha256 of gh_2.108.0_windows_amd64.zip (the mirror's copy and upstream's are the same file).
pub const GH_SHA256: &str = "fbf16c540c4c167fd0b55da15e52cd62ee47a36bdb54e3092583699eff301ef7";

/// Mirror first (the self-host policy), upstream as the fallback.
pub fn urls() -> Vec<String> {
    vec![
        format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/gh-{GH_VERSION}-windows-amd64.zip"),
        format!("https://github.com/cli/cli/releases/download/v{GH_VERSION}/gh_{GH_VERSION}_windows_amd64.zip"),
    ]
}

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("gh")
}

pub fn exe(data: &DataDir) -> PathBuf {
    dir(data).join("bin").join("gh.exe")
}

/// isRunnableExe: a Windows executable starts with "MZ". A truncated download or an antivirus
/// stub made every `gh` spawn fail while EnvKit counted gh as installed.
pub fn is_runnable_exe(file: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 2];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"MZ"
}

/// "gh version 2.95.0 (2026-06-17)" → "2.95.0".
fn parse_version(out: &str) -> Option<String> {
    let rest = out.split("gh version ").nth(1)?;
    let v: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v = v.trim_end_matches('.').to_string();
    (v.split('.').count() >= 2).then_some(v)
}

fn read_version(gh: &Path) -> Option<String> {
    let mut cmd = crate::base::process::std_command(gh);
    // No look-up of gh's own newest release on the way.
    cmd.arg("--version").env("GH_NO_UPDATE_NOTIFIER", "1").stdin(std::process::Stdio::null());
    cmd.output().ok().filter(|o| o.status.success()).and_then(|o| parse_version(&String::from_utf8_lossy(&o.stdout)))
}

/// EnvKit's own copy is older than the version it installs. A version that can't be read is
/// not called old.
fn outdated(version: Option<&str>) -> bool {
    let n = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    version.is_some_and(|v| n(v) < n(GH_VERSION))
}

/// getGhStatus: EnvKit's own copy, else (Windows) the one `where.exe gh` finds. With its version,
/// and whether EnvKit's copy has an update; a gh the user installed is theirs to update.
pub fn status(data: &DataDir) -> Value {
    let own = exe(data);
    if is_runnable_exe(&own) {
        let version = read_version(&own);
        let update = outdated(version.as_deref());
        return json!({ "installed": true, "dir": dir(data), "ghExe": own, "source": "bundled", "version": version, "bundledVersion": GH_VERSION, "updateAvailable": update });
    }
    if let Some(sys) = crate::os::windows_tools::system_gh_path().filter(|p| is_runnable_exe(p)) {
        let d = sys.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        return json!({ "installed": true, "dir": d, "ghExe": sys, "source": "system", "version": read_version(&sys), "bundledVersion": GH_VERSION, "updateAvailable": false });
    }
    json!({ "installed": false, "dir": dir(data), "ghExe": own, "source": Value::Null, "version": Value::Null, "bundledVersion": GH_VERSION, "updateAvailable": false })
}

/// Puts `new` at `target`. The gh.exe already there is moved aside first (Windows allows that
/// while it runs, and refuses to overwrite it) and put back when the new one can't be written.
fn replace_exe(new: &Path, target: &Path) -> Result<(), String> {
    let old = target.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    let had = target.exists();
    if had {
        std::fs::rename(target, &old).map_err(|e| format!("Couldn't replace {} — the file is locked. Close any terminal or app using gh, then try again. ({e})", target.display()))?;
    }
    let copied = std::fs::copy(new, target).map_err(|e| e.to_string());
    if copied.is_ok() && is_runnable_exe(target) {
        // Still running: it goes at the next update.
        let _ = std::fs::remove_file(&old);
        return Ok(());
    }
    if had {
        let _ = std::fs::remove_file(target);
        let _ = std::fs::rename(&old, target);
    }
    Err(format!("Could not extract gh.exe — antivirus may have quarantined it. Allow <data dir>\\tools\\gh through your antivirus and retry.{}", copied.err().map(|e| format!(" ({e})")).unwrap_or_default()))
}

fn find_exe(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(f) = find_exe(&p, name) {
                return Some(f);
            }
        } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            return Some(p);
        }
    }
    None
}

/// installGh: each step goes to `say` with Electron's wording. Idempotent; an older copy of
/// EnvKit's own is updated to `GH_VERSION`.
pub fn install(data: &DataDir, fetch: &dyn Fetch, say: &dyn Fn(&str)) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("GitHub CLI install is only supported on Windows.".into());
    }
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    // One install at a time, and one that waited finds the first one's gh.exe. Two at once (a
    // double click) shared the cache zip and the staging folder: one deleted or replaced what
    // the other was unpacking ("Could not find EOCD", "Invalid checksum", "corrupt deflate
    // stream", "...gh_2.95.0_windows_amd64.zip: The system cannot find the file specified").
    let _one = crate::services::installer::one_at_a_time(&d);
    let target = exe(data);
    if is_runnable_exe(&target) && !outdated(read_version(&target).as_deref()) {
        say("GitHub CLI installed.");
        return Ok(status(data));
    }
    let cache = data.root().join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let zip = cache.join(format!("gh_{GH_VERSION}_windows_amd64.zip"));
    // Electron adds a Defender exclusion for <data>/tools first; this build has no such step
    // (no elevated helper for it yet).
    say("Downloading GitHub CLI…");
    // Test seam: ENVKIT_GH_ZIP_URL (file:// works) instead of the release downloads, checked
    // against ENVKIT_GH_ZIP_SHA256.
    let art = crate::services::installer::pinned_or_seam("GitHub CLI", GH_VERSION, GH_SHA256, &urls(), "ENVKIT_GH_ZIP_URL", "ENVKIT_GH_ZIP_SHA256")?;
    crate::services::installer::download_verified(&art, fetch, &zip).map_err(|e| format!("GitHub CLI download failed ({e}). Check your internet connection."))?;
    // A broken leftover gh.exe would otherwise survive the reinstall.
    if target.exists() && !is_runnable_exe(&target) {
        let _ = std::fs::remove_file(&target);
    }
    say("Extracting GitHub CLI…");
    // The zip nests everything under gh_<ver>_windows_amd64/bin/gh.exe: unpacked beside the
    // folder, then gh.exe lifted to bin/gh.exe.
    let staging = data.root().join("tools").join(".gh-extract");
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked = crate::sites::blueprint::extract(&zip, &staging, None);
    let placed = unpacked.and_then(|_| {
        if let Some(bin) = target.parent() {
            let _ = std::fs::create_dir_all(bin);
        }
        // Not in the zip's folder (antivirus took it): the copy fails and says so.
        replace_exe(&find_exe(&staging, "gh.exe").unwrap_or_else(|| staging.join("gh.exe")), &target)
    });
    let _ = std::fs::remove_dir_all(&staging);
    placed?;
    let _ = std::fs::remove_file(&zip);
    say("GitHub CLI installed.");
    Ok(status(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    struct NoFetch;
    #[cfg(windows)]
    impl Fetch for NoFetch {
        fn fetch(&self, url: &str, _: &mut dyn std::io::Write) -> Result<u64, String> {
            panic!("downloaded {url} again");
        }
    }

    /// The second of two installs started together waits for the first and keeps its gh.exe
    /// instead of downloading over the zip the first is unpacking.
    #[cfg(windows)]
    #[test]
    fn an_install_that_finds_gh_installed_downloads_nothing() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        std::fs::create_dir_all(exe(&data).parent().unwrap()).unwrap();
        std::fs::write(exe(&data), b"MZ\x90\x00").unwrap();
        let st = install(&data, &NoFetch, &|_| {}).unwrap();
        assert_eq!(st["source"], json!("bundled"));
        assert!(exe(&data).is_file());
    }

    #[test]
    fn the_version_is_read_and_an_older_copy_has_an_update() {
        let out = "gh version 2.95.0 (2026-06-17)\nhttps://github.com/cli/cli/releases/tag/v2.95.0\n";
        assert_eq!(parse_version(out).as_deref(), Some("2.95.0"));
        assert_eq!(parse_version("gh version 2.108.0 (2026-12-16)\r\n").as_deref(), Some("2.108.0"));
        assert_eq!(parse_version("not gh"), None);
        assert!(outdated(Some("2.95.0")) && outdated(Some("2.9.0")));
        assert!(!outdated(Some(GH_VERSION)) && !outdated(Some("99.0.0")) && !outdated(None));
    }

    #[test]
    fn an_update_replaces_gh_and_a_failed_one_keeps_the_old_copy() {
        let d = tempfile::tempdir().unwrap();
        let (new, target) = (d.path().join("new.exe"), d.path().join("gh.exe"));
        std::fs::write(&target, b"MZold").unwrap();
        std::fs::write(&new, b"MZnew").unwrap();
        replace_exe(&new, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"MZnew");
        assert!(!d.path().join("gh.exe.old").exists());
        // The unpacked gh.exe is gone, or is an antivirus stub.
        let e = replace_exe(&d.path().join("gone.exe"), &target).unwrap_err();
        assert!(e.starts_with("Could not extract gh.exe — antivirus may have quarantined it. Allow <data dir>\\tools\\gh"), "{e}");
        std::fs::write(&new, b"").unwrap();
        assert!(replace_exe(&new, &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"MZnew");
    }

    /// The real 2.95.0 that earlier versions installed, updated to the pinned one.
    #[cfg(windows)]
    #[test]
    #[ignore = "downloads two GitHub CLI releases"]
    fn a_real_older_gh_is_updated() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let url = "https://github.com/cli/cli/releases/download/v2.95.0/gh_2.95.0_windows_amd64.zip".to_string();
        let art = crate::services::installer::pinned("GitHub CLI", "2.95.0", "19a7154161ada9cfaa9e57edb752ecc679b75c391a62e4f7b586eea1df30b5bb", &[url]);
        let (zip, x) = (d.path().join("old.zip"), d.path().join("x"));
        crate::services::installer::download_verified(&art, &crate::services::installer::HttpFetch, &zip).unwrap();
        crate::sites::blueprint::extract(&zip, &x, None).unwrap();
        std::fs::create_dir_all(exe(&data).parent().unwrap()).unwrap();
        std::fs::copy(find_exe(&x, "gh.exe").unwrap(), exe(&data)).unwrap();
        let st = status(&data);
        assert_eq!((&st["version"], &st["updateAvailable"]), (&json!("2.95.0"), &json!(true)), "{st}");
        let st = install(&data, &crate::services::installer::HttpFetch, &|_| {}).unwrap();
        assert_eq!((&st["version"], &st["updateAvailable"]), (&json!(GH_VERSION), &json!(false)), "{st}");
    }

    #[test]
    fn only_a_pe_file_counts() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("gh.exe");
        assert!(!is_runnable_exe(&f));
        std::fs::write(&f, b"M").unwrap();
        assert!(!is_runnable_exe(&f));
        std::fs::write(&f, b"MZ\x90\x00").unwrap();
        assert!(is_runnable_exe(&f));
        // The data dir has no gh.exe of its own: only a gh on PATH (the computer can have the
        // GitHub CLI) may make it "installed", and then as the system one.
        let data = DataDir::new(d.path());
        let st = status(&data);
        assert_ne!(st["source"], json!("bundled"));
        let system = crate::os::windows_tools::system_gh_path().filter(|p| is_runnable_exe(p));
        assert_eq!(st["installed"], json!(system.is_some()), "{st}");
        assert_eq!(st["source"], if system.is_some() { json!("system") } else { Value::Null });
    }
}
