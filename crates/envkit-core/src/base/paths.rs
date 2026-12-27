//! The engine's data folder. Since 0.34 it is EnvKit's own: resolved as
//! the Electron app's getDataDir does (`ENVKIT_DATA_DIR`, the `envkit.datadir` pointer, the
//! installer's `datadir.txt`, `<base>/envkit`), so an update from the Electron app finds the
//! same data in place. Tests always set `ENVKIT_DATA_DIR`.

use std::path::{Path, PathBuf};

/// The user's home folder: `HOME`, else `USERPROFILE` (Windows), else the temp folder.
pub fn home_dir() -> PathBuf {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

#[derive(Debug, Clone)]
pub struct DataDir {
    root: PathBuf,
}

/// Longest unix socket path every OS we run on accepts (macOS sun_path is 104 bytes).
#[cfg(not(windows))]
pub const SOCKET_PATH_MAX: usize = 100;

impl DataDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        if let Some(p) = std::env::var_os("ENVKIT_DATA_DIR").filter(|v| !v.is_empty()) {
            return Self::new(p);
        }
        // Settings → Move data directory / Use existing (data_dir.rs): Electron's pointer, then
        // the installer's datadir.txt, then the default folder.
        Self::new(crate::app::data_dir::default_dir())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }
    pub fn run(&self) -> PathBuf {
        self.root.join("run")
    }
    /// The daemon's endpoint: a unix socket in `run/`, or on Windows a named pipe
    /// whose name is derived from the data folder, so two data folders (a test's and
    /// the real one, or two users on a shared machine) never share a pipe.
    /// A unix socket path holds at most 104 bytes on macOS (108 on Linux); a data folder
    /// deep enough to pass that gets `/tmp/envkitd-<uid>/<hash>.sock` instead, in a
    /// folder only this user can open (`server::bind` checks it).
    pub fn socket(&self) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(format!(r"\\.\pipe\envkitd-{:016x}", self.key_hash()))
        }
        #[cfg(not(windows))]
        {
            let p = self.run().join("envkitd.sock");
            if p.as_os_str().len() <= SOCKET_PATH_MAX {
                return p;
            }
            PathBuf::from(format!("/tmp/envkitd-{}", nix::unistd::getuid())).join(format!("{:016x}.sock", self.key_hash()))
        }
    }

    /// FNV-1a of the data folder: stable across builds (std's hasher is not).
    fn key_hash(&self) -> u64 {
        let key = self.root.to_string_lossy();
        let key = if cfg!(windows) { key.to_lowercase() } else { key.into_owned() };
        key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
    }
    pub fn lock_file(&self) -> PathBuf {
        self.run().join("envkitd.lock")
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn log_for(&self, service: &str) -> PathBuf {
        self.logs().join(format!("{service}.log"))
    }
    pub fn conf(&self, service: &str) -> PathBuf {
        self.root.join("conf").join(service)
    }
    pub fn certs(&self) -> PathBuf {
        self.root.join("certs")
    }
    pub fn pid_file(&self, service: &str) -> PathBuf {
        self.run().join(format!("{service}.pid"))
    }

    /// Whether this process can write where the daemon must: the folder itself, `run/`, `logs/`
    /// and the files every start rewrites or opens for writing. The first place it can't, with the
    /// error. A data folder the classic EnvKit created as administrator (`C:\ProgramData\envkit`,
    /// the classic installer's default for a new install) lets a normal user add files but not
    /// change the ones it wrote; the lock or a config write then failed and was misread as
    /// "another envkitd already runs".
    /// Windows only: there the classic app ran elevated; elsewhere the lock alone says it.
    pub fn write_access_problem(&self) -> Option<(PathBuf, std::io::Error)> {
        if !cfg!(windows) {
            return None;
        }
        let probe_name = format!(".envkit-write-check-{}", std::process::id());
        for dir in [self.root.clone(), self.run(), self.logs()] {
            if !dir.is_dir() {
                continue;
            }
            let probe = dir.join(&probe_name);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
                Ok(f) => {
                    drop(f);
                    let _ = std::fs::remove_file(&probe);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = std::fs::remove_file(&probe);
                }
                Err(e) => return Some((dir, e)),
            }
        }
        // Existing files only (opened for writing, never created or truncated here). The lock is
        // left out: a running daemon holds it, which is not a permission problem.
        for f in [self.config_file(), self.root.join("sites.json"), self.log_for("envkitd")] {
            if !f.is_file() {
                continue;
            }
            if let Err(e) = std::fs::OpenOptions::new().append(true).open(&f) {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    return Some((f, e));
                }
            }
        }
        None
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [self.run(), self.logs(), self.certs(), self.run().join("nginx")] {
            std::fs::create_dir_all(d)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(self.run(), std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

/// envkitd's exit code when its data folder can't be written ([`DataDir::write_access_problem`]):
/// the window tells it from other failed starts and offers the repair (EX_CANTCREAT).
pub const EXIT_DATA_DIR_NOT_WRITABLE: i32 = 73;

/// What the window and envkitd say when the data folder can't be written.
pub fn not_writable_message(root: &Path, path: &Path, e: &std::io::Error) -> String {
    let admin = if cfg!(windows) {
        " It was most likely created by the classic EnvKit, which ran as administrator, so only an administrator may change it. EnvKit can repair this: allow the administrator prompt when it asks, or reinstall EnvKit."
    } else {
        " Check the folder's owner and permissions."
    };
    format!("EnvKit can't write to its data folder {} ({}: {e}).{admin}", root.display(), path.display())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn a_deep_data_folder_gets_a_short_socket_path() {
        let short = DataDir::new("/home/u/.local/share/envkit");
        assert_eq!(short.socket(), PathBuf::from("/home/u/.local/share/envkit/run/envkitd.sock"));
        let deep = DataDir::new(format!("/Users/someone/{}/envkit", "x".repeat(90)));
        let s = deep.socket();
        assert!(s.as_os_str().len() <= SOCKET_PATH_MAX, "{}", s.display());
        assert!(s.starts_with(format!("/tmp/envkitd-{}", nix::unistd::getuid())));
        // Stable for one folder, different for another.
        assert_eq!(s, DataDir::new(format!("/Users/someone/{}/envkit", "x".repeat(90))).socket());
        assert_ne!(s, DataDir::new(format!("/Users/someone/{}/envkit2", "x".repeat(90))).socket());
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;

    #[test]
    fn a_writable_data_folder_has_no_problem() {
        let t = tempfile::tempdir().unwrap();
        let d = DataDir::new(t.path());
        d.ensure().unwrap();
        std::fs::write(d.config_file(), "x").unwrap();
        assert!(d.write_access_problem().is_none());
        // The probe leaves nothing behind.
        let probes = std::fs::read_dir(t.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".envkit-write-check")).count();
        assert_eq!(probes, 0);
    }

    /// A config.toml this user may not change is reported with its path.
    #[test]
    fn a_read_only_config_is_reported() {
        let t = tempfile::tempdir().unwrap();
        let d = DataDir::new(t.path());
        d.ensure().unwrap();
        std::fs::write(d.config_file(), "x").unwrap();
        if !cfg!(windows) {
            assert!(d.write_access_problem().is_none(), "checked on Windows only");
            return;
        }
        #[cfg(windows)]
        {
            // A deny-write entry for this user: what an Administrators-owned file is to a normal user.
            let user = std::env::var("USERNAME").unwrap();
            let out = std::process::Command::new("icacls").arg(d.config_file()).args(["/deny", &format!("{user}:(W,AD,WD)")]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        }
        let (path, e) = d.write_access_problem().expect("problem found");
        assert_eq!(path, d.config_file());
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        let msg = not_writable_message(d.root(), &path, &e);
        assert!(msg.contains("can't write to its data folder") && msg.contains("config.toml"), "{msg}");
        #[cfg(windows)]
        {
            let user = std::env::var("USERNAME").unwrap();
            let _ = std::process::Command::new("icacls").arg(d.config_file()).args(["/remove:d", &user]).output();
        }
    }
}
