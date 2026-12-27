//! Tools → GitHub CLI (Electron's engine/gh.ts): the official gh release zip unpacked into
//! `<data>/tools/gh`, with `bin/gh.exe` where EnvKit looks for it. Windows only, as in Electron;
//! elsewhere the status reads the same folder (never installed) and an install is refused.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::Fetch;
use crate::base::paths::DataDir;

pub const GH_VERSION: &str = "2.95.0";
/// sha256 of gh_2.95.0_windows_amd64.zip (the mirror's copy and upstream's are the same file).
pub const GH_SHA256: &str = "19a7154161ada9cfaa9e57edb752ecc679b75c391a62e4f7b586eea1df30b5bb";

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

/// getGhStatus: EnvKit's own copy, else (Windows) the one `where.exe gh` finds.
pub fn status(data: &DataDir) -> Value {
    let own = exe(data);
    if is_runnable_exe(&own) {
        return json!({ "installed": true, "dir": dir(data), "ghExe": own, "source": "bundled" });
    }
    if let Some(sys) = crate::os::windows_tools::system_gh_path().filter(|p| is_runnable_exe(p)) {
        let d = sys.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        return json!({ "installed": true, "dir": d, "ghExe": sys, "source": "system" });
    }
    json!({ "installed": false, "dir": dir(data), "ghExe": own, "source": Value::Null })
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

/// installGh: each step goes to `say` with Electron's wording. Idempotent.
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
    if is_runnable_exe(&exe(data)) {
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
    let target = exe(data);
    if target.exists() && !is_runnable_exe(&target) {
        let _ = std::fs::remove_file(&target);
    }
    say("Extracting GitHub CLI…");
    // The zip nests everything under gh_<ver>_windows_amd64/bin/gh.exe: unpacked beside the
    // folder, then gh.exe lifted to bin/gh.exe (a locked copy, an antivirus scan, falls through
    // to the check below).
    let staging = data.root().join("tools").join(".gh-extract");
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked = crate::sites::blueprint::extract(&zip, &staging, None);
    if unpacked.is_ok() {
        if let Some(found) = find_exe(&staging, "gh.exe") {
            if let Some(bin) = target.parent() {
                let _ = std::fs::create_dir_all(bin);
            }
            let _ = std::fs::copy(found, &target);
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    unpacked?;
    if !is_runnable_exe(&target) {
        return Err("Could not extract gh.exe — antivirus may have quarantined it. Allow <data dir>\\tools\\gh through your antivirus and retry.".into());
    }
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
