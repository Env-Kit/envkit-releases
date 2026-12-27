//! Windows: the verbs the elevated helper runs (Electron's src/helper/hosts.ts and cert.ts).
//! The hosts file is `<system directory>\drivers\etc\hosts` (GetSystemDirectoryW, never the
//! `SystemRoot` environment variable: the caller sets the environment); the CA goes into the machine
//! (LocalMachine) Root store with certutil, as Electron's installRootCert does, and is removed
//! by its thumbprint (the exact certificate, never every cert with EnvKit's name).
//!
//! Test seam: with the `test-seams` feature (test builds only, never a shipped helper),
//! `ENVKIT_HOSTS_FILE` replaces the hosts file. The real CA store has no seam: the test on Windows uses
//! a throwaway CA and removes it by thumbprint.

use std::fs;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The hosts file this helper writes.
pub fn hosts_path() -> PathBuf {
    #[cfg(feature = "test-seams")]
    if let Some(p) = std::env::var_os("ENVKIT_HOSTS_FILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    system_dir().join("drivers").join("etc").join("hosts")
}

/// `C:\Windows\System32`, asked of the system. The helper runs elevated with the environment its
/// caller chose, so `%SystemRoot%` could point the write at any file.
pub(crate) fn system_dir() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    // SAFETY: a buffer of the length passed; the call writes at most that many UTF-16 units.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]))
}

fn is_read_only(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.permissions().readonly()).unwrap_or(false)
}

fn clear_read_only(p: &Path) -> bool {
    let Ok(meta) = fs::metadata(p) else { return false };
    let mut perm = meta.permissions();
    if !perm.readonly() {
        return false;
    }
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(p, perm).is_ok() && !is_read_only(p)
}

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "hosts".into());
    path.with_file_name(format!("{name}{suffix}"))
}

/// The one-time copy of the hosts file as it was before EnvKit first changed it.
pub fn hosts_backup_path(path: &Path) -> PathBuf {
    sibling(path, ".envkit.bak")
}

/// Puts `tmp` in `path`'s place in one step. An existing file is swapped with ReplaceFileW, which
/// keeps its ACL and attributes (a hosts file the user opened up for another tool stays that
/// way); otherwise, and when that is refused for another reason than a lock, MoveFileExW.
fn swap_in(tmp: &Path, path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, REPLACEFILE_IGNORE_MERGE_ERRORS};
    let (t, p) = (wide(tmp), wide(path));
    if path.exists() {
        // SAFETY: two NUL-terminated paths; no backup file, the reserved pointers null.
        if unsafe { ReplaceFileW(p.as_ptr(), t.as_ptr(), std::ptr::null(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null()) } != 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33)) {
            return Err(e);
        }
    }
    // SAFETY: two NUL-terminated paths.
    if unsafe { MoveFileExW(t.as_ptr(), p.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The new content in a sibling temp file, flushed to disk. None when the folder takes no new
/// file (the caller then writes the hosts file itself, as before).
fn write_temp(path: &Path, data: &[u8]) -> Option<PathBuf> {
    let tmp = sibling(path, ".envkit.tmp");
    let _ = fs::remove_file(&tmp);
    let done = fs::OpenOptions::new().write(true).create_new(true).open(&tmp).and_then(|mut f| {
        f.write_all(data)?;
        f.sync_all()
    });
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
        return None;
    }
    Some(tmp)
}

/// writeHostsFile, without ever leaving half a hosts file: the bytes go to a sibling temp file
/// that then replaces the hosts file in one step. Five tries 120 ms apart on a lock (antivirus,
/// Herd/Laragon), and a read-only flag cleared once instead of waited on.
fn write_hosts(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = write_temp(path, data);
    let put = || match &tmp {
        Some(t) => swap_in(t, path),
        None => fs::write(path, data),
    };
    let res = write_hosts_with(path, put);
    if let Some(t) = &tmp {
        let _ = fs::remove_file(t);
    }
    res
}

fn write_hosts_with(path: &Path, put: impl Fn() -> io::Result<()>) -> Result<()> {
    let mut tried_read_only = false;
    let mut i = 0;
    while i < 5 {
        match put() {
            Ok(()) => return Ok(()),
            Err(e) => {
                let locked = matches!(e.kind(), io::ErrorKind::PermissionDenied) || matches!(e.raw_os_error(), Some(32) | Some(33));
                if e.kind() == io::ErrorKind::PermissionDenied && !tried_read_only {
                    tried_read_only = true;
                    if clear_read_only(path) {
                        continue;
                    }
                }
                if !locked || i == 4 {
                    if locked && is_read_only(path) {
                        return Err(HelperError::Command(format!(
                            "Couldn't write the hosts file ({}) — it is marked read-only and EnvKit couldn't clear that flag. Open its Properties, untick \"Read-only\", then try Sync again. ({e})",
                            path.display()
                        )));
                    }
                    if locked {
                        return Err(HelperError::Command(format!(
                            "Couldn't write the hosts file ({}) — it's locked or read-only. Close apps that may lock it (antivirus, or another dev tool like Herd/Laragon/XAMPP), make sure the file isn't marked read-only, then try Sync again. ({e})",
                            path.display()
                        )));
                    }
                    return Err(HelperError::Io(path.to_path_buf(), e));
                }
                std::thread::sleep(Duration::from_millis(120 * (i as u64 + 1)));
                i += 1;
            }
        }
    }
    Ok(())
}

/// Writes the managed block. A missing hosts file reads as empty, as in hostsAdd. No write when
/// nothing changes.
pub fn hosts_set(path: &Path, names: &[String], electron: bool) -> Result<bool> {
    hosts_set_req(path, &HostsRequest { names, electron, ..Default::default() })
}

/// [`hosts_set`] for a full request. The file is handled as bytes: an ANSI hosts file (a comment
/// in the system code page) is not UTF-8, and every line outside EnvKit's block goes back exactly
/// as it was, its line ending included. The lines this writes end in CRLF, the Windows convention.
/// The first change keeps a copy of the original next to it (`hosts.envkit.bak`).
pub fn hosts_set_req(path: &Path, req: &HostsRequest) -> Result<bool> {
    let bytes = match fs::read(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(HelperError::Io(path.to_path_buf(), e)),
    };
    let original = bytes.as_deref().unwrap_or_default();
    if original.starts_with(&[0xFF, 0xFE]) || original.starts_with(&[0xFE, 0xFF]) {
        return Err(HelperError::Command(format!(
            "The hosts file ({}) is saved as UTF-16, which Windows itself can't read. Save it as ANSI or UTF-8, then try Sync again.",
            path.display()
        )));
    }
    // One char per byte: everything the renderer looks for or writes is ASCII, so any encoding
    // that keeps ASCII (UTF-8, the ANSI code pages) passes through unchanged.
    let text: String = original.iter().map(|&b| b as char).collect();
    let next = render_hosts_req(&text, req, false, "\r\n")?;
    if next == text {
        return Ok(false);
    }
    let data: Vec<u8> = next.chars().map(|c| u8::try_from(c as u32)).collect::<std::result::Result<_, _>>().map_err(|_| HelperError::Invalid("a hostname is not ASCII".into()))?;
    let backup = hosts_backup_path(path);
    if bytes.is_some() && !backup.exists() {
        // Best effort: a folder that takes no new file must not stop the sync it allowed before.
        if let Err(e) = fs::write(&backup, original) {
            eprintln!("envkit-helper: no backup of the hosts file at {}: {e}", backup.display());
        }
    }
    write_hosts(path, &data)?;
    Ok(true)
}

fn certutil(args: &[&str]) -> Result<String> {
    let out = Command::new("certutil").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| HelperError::Command(format!("certutil: {e}")))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok(text)
    } else {
        Err(HelperError::Command(format!("certutil {} failed: {}", args.first().copied().unwrap_or(""), text.trim())))
    }
}

/// A thumbprint as certutil takes it: 40 hex characters.
pub fn validate_thumbprint(t: &str) -> Result<()> {
    if t.len() == 40 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(HelperError::Invalid(format!("{t:?} is not a certificate thumbprint")))
    }
}

/// installRootCert: `certutil -f -addstore Root <file>` (LocalMachine; `-f` before the verb).
/// The PEM is validated and written to a private temp file first.
pub fn ca_install(pem: &str) -> Result<()> {
    validate_ca_pem(pem)?;
    let dir = std::env::temp_dir().join(format!("envkit-helper-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| HelperError::Io(dir.clone(), e))?;
    let file = dir.join("ca.crt");
    let res = fs::write(&file, pem).map_err(|e| HelperError::Io(file.clone(), e)).and_then(|_| certutil(&["-f", "-addstore", "Root", &file.to_string_lossy()]).map(|_| ()));
    let _ = fs::remove_dir_all(&dir);
    res
}

/// Whether the machine Root store holds the certificate with this thumbprint.
pub fn ca_present(thumbprint: &str) -> Result<bool> {
    validate_thumbprint(thumbprint)?;
    Ok(certutil(&["-store", "Root", thumbprint]).is_ok())
}

/// `certutil -delstore Root <thumbprint>`: only that certificate. Ok(false) when it wasn't there.
pub fn ca_remove(thumbprint: &str) -> Result<bool> {
    if !ca_present(thumbprint)? {
        return Ok(false);
    }
    certutil(&["-delstore", "Root", thumbprint])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_set_writes_crlf_and_keeps_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hosts");
        fs::write(&p, "# Copyright (c) Microsoft\r\n127.0.0.1 localhost\r\n").unwrap();
        assert!(hosts_set(&p, &["a.test".into()], false).unwrap());
        let t = fs::read_to_string(&p).unwrap();
        assert!(t.starts_with("# Copyright (c) Microsoft\r\n127.0.0.1 localhost\r\n# BEGIN envkit-next") && !t.replace("\r\n", "").contains('\n'), "{t:?}");
        assert!(!hosts_set(&p, &["a.test".into()], false).unwrap(), "no change, no write");
        assert!(hosts_set(&p, &[], false).unwrap());
        assert_eq!(fs::read_to_string(&p).unwrap(), "# Copyright (c) Microsoft\r\n127.0.0.1 localhost\r\n");
    }

    #[test]
    fn a_read_only_hosts_file_is_cleared_once() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hosts");
        fs::write(&p, "127.0.0.1 localhost\r\n").unwrap();
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        assert!(hosts_set(&p, &["a.test".into()], true).unwrap());
        assert!(fs::read_to_string(&p).unwrap().contains("\r\n# BEGIN envkit\r\n127.0.0.1 a.test\r\n# END envkit\r\n"));
    }

    #[test]
    fn an_ansi_hosts_file_syncs_and_its_other_lines_stay_byte_for_byte() {
        // Windows-1252 "café" in a comment (0xE9: not UTF-8), a lone-LF line, no final newline.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hosts");
        let base: Vec<u8> = [&b"# caf\xE9 du coin\r\n127.0.0.1 localhost\n# BEGIN envkit\r\n127.0.0.1 old.test\r\n127.0.0.1 api.example.com\r\n# END envkit\r\n10.0.0.5 nas # \xFC"[..]].concat();
        fs::write(&p, &base).unwrap();
        let (names, keep) = (["my_app.test".to_string()], ["api.example.com".to_string()]);
        let req = HostsRequest { names: &names, keep: &keep, tld: None, electron: true, ..Default::default() };
        assert!(hosts_set_req(&p, &req).unwrap());
        let want: Vec<u8> = [&b"# caf\xE9 du coin\r\n127.0.0.1 localhost\n# BEGIN envkit\r\n127.0.0.1 my_app.test\r\n127.0.0.1 api.example.com\r\n# END envkit\r\n10.0.0.5 nas # \xFC"[..]].concat();
        assert_eq!(fs::read(&p).unwrap(), want);
        assert!(!hosts_set_req(&p, &req).unwrap(), "no change, no write");
        // UTF-8 outside the block is bytes like any other.
        let utf8 = "# caf\u{e9} \u{2014} ok\r\n".as_bytes().to_vec();
        fs::write(&p, &utf8).unwrap();
        assert!(hosts_set(&p, &["a.test".into()], false).unwrap());
        assert!(fs::read(&p).unwrap().starts_with(&utf8));
        assert!(hosts_set(&p, &[], false).unwrap());
        assert_eq!(fs::read(&p).unwrap(), utf8);
        // UTF-16 is refused with the reason, and left alone.
        let utf16 = vec![0xFF, 0xFE, b'#', 0, b'\r', 0, b'\n', 0];
        fs::write(&p, &utf16).unwrap();
        assert!(hosts_set(&p, &["a.test".into()], false).unwrap_err().to_string().contains("UTF-16"));
        assert_eq!(fs::read(&p).unwrap(), utf16);
    }

    #[test]
    fn the_first_change_keeps_a_backup_and_leaves_no_temp_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hosts");
        let original = b"# mine \xE9\r\n127.0.0.1 localhost\r\n".to_vec();
        fs::write(&p, &original).unwrap();
        let bak = hosts_backup_path(&p);
        assert_eq!(bak, d.path().join("hosts.envkit.bak"));
        assert!(!hosts_set(&p, &[], false).unwrap() && !bak.exists(), "nothing written, nothing backed up");
        assert!(hosts_set(&p, &["a.test".into()], false).unwrap());
        assert_eq!(fs::read(&bak).unwrap(), original);
        assert!(hosts_set(&p, &["b.test".into()], false).unwrap());
        assert_eq!(fs::read(&bak).unwrap(), original, "one time only: never the EnvKit-edited file");
        let left: Vec<String> = fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        // No hosts file yet: created, and nothing to back up.
        let fresh = d.path().join("sub");
        fs::create_dir(&fresh).unwrap();
        assert!(hosts_set(&fresh.join("hosts"), &["a.test".into()], true).unwrap());
        assert_eq!(fs::read_to_string(fresh.join("hosts")).unwrap(), "\r\n# BEGIN envkit\r\n127.0.0.1 a.test\r\n# END envkit\r\n");
        assert!(!hosts_backup_path(&fresh.join("hosts")).exists());
    }

    #[test]
    fn a_locked_hosts_file_is_never_truncated() {
        // Another program holds the file without sharing it: the swap is refused, and the file
        // still has every byte (the old in-place write could leave it empty when it died midway).
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hosts");
        fs::write(&p, "127.0.0.1 localhost\r\n").unwrap();
        let hold = fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let err = write_hosts(&p, b"new").unwrap_err().to_string();
        assert!(err.contains("locked or read-only"), "{err}");
        drop(hold);
        assert_eq!(fs::read_to_string(&p).unwrap(), "127.0.0.1 localhost\r\n");
        assert!(!sibling(&p, ".envkit.tmp").exists());
    }

    #[test]
    fn the_hosts_path_ignores_the_environment() {
        let sys = system_dir();
        assert!(sys.is_absolute() && sys.join("drivers").join("etc").is_dir(), "{}", sys.display());
        // Not built from %SystemRoot%: the elevated helper runs with the caller's environment.
        assert!(!cfg!(feature = "test-seams") || std::env::var_os("ENVKIT_HOSTS_FILE").is_some() || hosts_path() == sys.join("drivers").join("etc").join("hosts"));
    }

    #[test]
    fn thumbprints_are_hex_only() {
        assert!(validate_thumbprint(&"a".repeat(40)).is_ok());
        for bad in ["", "abc", &"g".repeat(40), "EnvKit Local CA"] {
            assert!(validate_thumbprint(bad).is_err(), "{bad}");
        }
    }
}
