//! PIE, the PHP Installer for Extensions (Electron's engine/pie.ts): `pie.phar` from the
//! envkit-releases mirror (php/pie as the fallback), checked, into `<data>/tools/pie`, with a
//! `pie` / `pie.bat` launcher next to it.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::{Artifact, Fetch, Format};
use crate::base::paths::DataDir;

pub const VERSION: &str = "1.4.9";
/// The GitHub digest of the mirrored `pie-1.4.9.phar` on the `services` release.
const SHA256: &str = "19a31ddd4bfd08b9eb5eaad2e5f63e76e7919cae7683852da41c80da704ad6c0";

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("pie")
}

pub fn phar(data: &DataDir) -> PathBuf {
    dir(data).join("pie.phar")
}

pub fn launcher(data: &DataDir) -> PathBuf {
    dir(data).join(if cfg!(windows) { "pie.bat" } else { "pie" })
}

pub fn windows_launcher() -> &'static str {
    "@echo off\r\nphp \"%~dp0pie.phar\" %*\r\n"
}

pub fn unix_launcher() -> &'static str {
    "#!/bin/sh\nexec php \"$(dirname \"$0\")/pie.phar\" \"$@\"\n"
}

/// ensurePieLauncher: a phar without its launcher gets one.
fn ensure_launcher(data: &DataDir) {
    let l = launcher(data);
    if !phar(data).is_file() || l.is_file() {
        return;
    }
    if cfg!(windows) {
        let _ = std::fs::write(&l, windows_launcher());
        // The Git Bash twin of pie.bat (posix-launcher.ts renderWindowsPharShLauncher).
        let p = phar(data).to_string_lossy().replace('\\', "/").replace('\'', r"'\''");
        let _ = std::fs::write(dir(data).join("pie"), format!("#!/bin/sh\nexec 'php' '{p}' \"$@\"\n"));
    } else {
        write_exec(&l, unix_launcher());
    }
}

fn write_exec(p: &Path, body: &str) {
    let _ = std::fs::write(p, body);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
    }
}

/// getPieStatus.
pub fn status(data: &DataDir) -> Value {
    json!({ "installed": phar(data).is_file() && launcher(data).is_file(), "dir": dir(data), "pharPath": phar(data) })
}

/// installPie: the checked phar, then the launcher.
pub fn install(data: &DataDir, fetch: &dyn Fetch) -> Result<Value, String> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let art = Artifact {
        id: "pie".into(),
        version: VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: Format::Raw,
        sha256: SHA256.into(),
        mirror: format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/pie-{VERSION}.phar"),
        urls: vec![format!("https://github.com/php/pie/releases/download/{VERSION}/pie.phar")],
    };
    let tmp = d.join("pie.phar.download");
    crate::services::installer::download_verified(&art, fetch, &tmp)?;
    std::fs::rename(&tmp, phar(data)).map_err(|e| format!("{}: {e}", phar(data).display()))?;
    let _ = std::fs::remove_file(launcher(data));
    ensure_launcher(data);
    Ok(status(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launchers_match_electron() {
        assert_eq!(windows_launcher(), ["@echo off", "php \"%~dp0pie.phar\" %*", ""].join("\r\n"));
        assert_eq!(unix_launcher(), ["#!/bin/sh", "exec php \"$(dirname \"$0\")/pie.phar\" \"$@\"", ""].join("\n"));
    }

    #[test]
    fn status_needs_phar_and_launcher() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        assert_eq!(status(&data)["installed"], json!(false));
        std::fs::create_dir_all(dir(&data)).unwrap();
        std::fs::write(phar(&data), "x").unwrap();
        ensure_launcher(&data);
        assert_eq!(status(&data)["installed"], json!(true));
    }
}
