//! Atomic file writes: temp file in the same folder, fsync, rename, fsync the folder.
//! A reader sees the old file or the new one, never half of one.

use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::base::sync::Lock;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The mode of a file only its user is to read, where a mode says so. (On Windows the data
/// folder's access list does.)
pub(crate) const USER_ONLY: Option<u32> = if cfg!(unix) { Some(0o600) } else { None };

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_mode(path, bytes, None)
}

/// Same as [`write_atomic`], with unix permissions applied before the rename
/// (a private key never exists world-readable, not even for a moment).
/// Windows: a mode with nothing for group and others (`0o600`: `ca.key`, `mcp.json`,
/// `config.toml`, `share.json`) gives the file its own protected access list (the user, SYSTEM
/// and Administrators) before anything is written into it, so a data folder that still inherits
/// `Users: read` from `C:\ProgramData` does not hand the secret on. A list that can't be set is an
/// error, except on a volume known to keep none. Any other mode: the file inherits the folder's list.
pub fn write_atomic_mode(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    write_with(path, bytes, mode, None, false)
}

/// [`write_atomic_mode`] of a secret that is never made without asking for its access list: on
/// Windows a file that can't be made with one is an error, whatever the volume says about lists.
pub(crate) fn write_atomic_secret(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    write_with(path, bytes, Some(mode), None, true)
}

/// A file with a secret that a version before the modes above left open to others: closed to them now,
/// not only at its next write. One that can't be changed (it is somebody else's) stays.
pub(crate) fn close_to_others(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(mode) = fs::metadata(path).map(|m| m.permissions().mode()) else { return };
        if mode & 0o077 != 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o700));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// The file a write to `path` belongs in: where it points when it is a link.
pub(crate) fn behind_link(path: &Path) -> PathBuf {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return path.to_path_buf();
    }
    fs::canonicalize(path).unwrap_or_else(|_| {
        // Its file is gone: made again there.
        let target = fs::read_link(path).unwrap_or_default();
        path.parent().map(|p| p.join(&target)).unwrap_or(target)
    })
}

/// Who may read a file, for the one that takes its place.
struct Rights {
    #[cfg(unix)]
    mode: u32,
    #[cfg(windows)]
    list: envkit_platform::acl::Security,
}

impl Rights {
    /// None for a file that has none of its own (new, or on Windows with its folder's list).
    fn of(path: &Path) -> Option<Rights> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            Some(Rights { mode: fs::metadata(path).ok()?.permissions().mode() & 0o7777 })
        }
        #[cfg(windows)]
        {
            envkit_platform::acl::read_security(path).ok().filter(|s| s.protected).map(|list| Rights { list })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            None
        }
    }

    fn give(&self, f: &File) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(self.mode))
        }
        #[cfg(windows)]
        {
            envkit_platform::acl::keep_own_list(f, &self.list)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = f;
            Ok(())
        }
    }
}

fn write_with(path: &Path, bytes: &[u8], mode: Option<u32>, rights: Option<&Rights>, must: bool) -> io::Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| io::Error::other("path has no file name"))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}-{}",
        name.to_string_lossy(),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode.unwrap_or(0o644));
        }
        #[cfg(windows)]
        let private = mode.is_some_and(|m| m & 0o077 == 0);
        #[cfg(windows)]
        if rights.is_some() {
            use std::os::windows::fs::OpenOptionsExt;
            const GENERIC_WRITE: u32 = 0x4000_0000;
            const WRITE_DAC: u32 = 0x0004_0000;
            opts.access_mode(GENERIC_WRITE | WRITE_DAC);
        }
        #[cfg(not(any(unix, windows)))]
        let _ = mode;
        #[cfg(windows)]
        let mut f = if private { create_private(&tmp, private_owner_sid(), must, envkit_platform::acl::folder_keeps_lists)? } else { opts.open(&tmp)? };
        #[cfg(not(windows))]
        let _ = must;
        #[cfg(not(windows))]
        let mut f = opts.open(&tmp)?;
        if let Some(r) = rights {
            // Best effort too, and before there is anything to read in it.
            let _ = r.give(&f);
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_retrying(&tmp, path)?;
        // Persist the rename itself.
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The new file of a private write, closed to others before it has a name anyone could open.
/// Without `must`, a volume that keeps no access lists gets a plain file: the write itself must not
/// fail on that. Only when `keeps_lists` (asked about the folder) says so: a question that failed is
/// no "no", and a plain file could then be open to everyone the folder is open to.
#[cfg(windows)]
fn create_private(tmp: &Path, user: Option<&str>, must: bool, keeps_lists: impl Fn(&Path) -> io::Result<bool>) -> io::Result<File> {
    let made = match user {
        Some(sid) => envkit_platform::acl::create_private_file(tmp, sid),
        None => Err(io::Error::other("this process's user could not be read, so the file can't be closed to others")),
    };
    if must || made.is_ok() || !matches!(keeps_lists(tmp.parent().unwrap_or(Path::new("."))), Ok(false)) {
        return made;
    }
    // One that was made, but whose list did not take.
    let _ = fs::remove_file(tmp);
    OpenOptions::new().write(true).create_new(true).open(tmp)
}

/// This process's user, whom a private file is for (read once).
#[cfg(windows)]
fn private_owner_sid() -> Option<&'static str> {
    static SID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SID.get_or_init(|| envkit_platform::acl::current_user_sid().ok()).as_deref()
}

/// A rename over a file another process has open (nginx reading a certificate during a reload,
/// an indexer, antivirus) fails on Windows for a moment, with access denied or, when it is the new
/// file that is open, a sharing violation: retried for up to 2 s instead of leaving one file of a
/// pair replaced and the other not.
pub(crate) fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if cfg!(windows) && (e.kind() == io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33))) && tries < 40 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

// ── reading a file that is written back ──────────────────────────────────────
//
// Only a missing file may be started afresh. One that can't be read right now, or isn't UTF-8 (a
// comment typed in Latin-1), is somebody's all the same, and "unreadable, so empty" writes over it.

/// A file's bytes; `None` only when it isn't there. Windows: one that another program holds for a
/// moment (an editor, a virus scanner) is waited for, as long as [`write_atomic`] would wait.
pub fn read_if_there(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut tries = 0;
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) && tries < 40 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
}

/// A text file EnvKit changes some lines of; `None` only when it isn't there. Bytes that aren't
/// UTF-8 come as private characters which [`edited_bytes`] turns back into the same bytes, so
/// text read here must be written with [`write_edited`] (or through `edited_bytes`). A UTF-16
/// file is an error: a line of ours in it would break the whole file.
pub fn read_to_edit_or_new(path: &Path) -> io::Result<Option<String>> {
    read_if_there(path)?.map(editable).transpose()
}

/// [`read_to_edit_or_new`] for a file that has to be there.
pub fn read_to_edit(path: &Path) -> io::Result<String> {
    // 2: "no such file" on every system, with the system's own words for it.
    read_to_edit_or_new(path)?.ok_or_else(|| io::Error::from_raw_os_error(2))
}

/// The private character that stands for a byte: the end of Unicode's last private plane, plus it.
const BYTE_CHARS: u32 = 0x10_FE00;

fn char_of(byte: u8) -> char {
    char::from_u32(BYTE_CHARS + u32::from(byte)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// The byte `c` stands for (only bytes above ASCII are ever written that way).
fn byte_of(c: char) -> Option<u8> {
    u32::from(c).checked_sub(BYTE_CHARS).and_then(|b| u8::try_from(b).ok()).filter(|b| !b.is_ascii())
}

/// The text of bytes already read, as [`read_to_edit`] gives it.
pub fn editable(bytes: Vec<u8>) -> io::Result<String> {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "it is saved as UTF-16, so EnvKit left it alone. Save it as UTF-8 in your editor"));
    }
    let bytes = match String::from_utf8(bytes) {
        Ok(text) if !text.contains(|c| byte_of(c).is_some()) => return Ok(text),
        Ok(text) => text.into_bytes(),
        Err(e) => e.into_bytes(),
    };
    let mut out = String::with_capacity(bytes.len() + 16);
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            // One of those characters itself: byte by byte too, or it would come back as a byte.
            match byte_of(c) {
                Some(_) => out.extend(c.encode_utf8(&mut [0; 4]).bytes().map(char_of)),
                None => out.push(c),
            }
        }
        out.extend(chunk.invalid().iter().map(|b| char_of(*b)));
    }
    Ok(out)
}

/// Part of a text from [`read_to_edit`], for a message.
pub fn shown(text: &str) -> String {
    String::from_utf8_lossy(&edited_bytes(text)).into_owned()
}

/// The bytes of a text from [`read_to_edit`].
pub fn edited_bytes(text: &str) -> Cow<'_, [u8]> {
    if !text.contains(|c| byte_of(c).is_some()) {
        return Cow::Borrowed(text.as_bytes());
    }
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte_of(c) {
            Some(b) => out.push(b),
            None => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    Cow::Owned(out)
}

/// [`write_atomic`] of a text from [`read_to_edit`]. The file is the user's: a link stays one, and
/// who may read it stays as it was.
pub fn write_edited(path: &Path, text: &str) -> io::Result<()> {
    write_keeping_rights(path, &edited_bytes(text))
}

/// [`write_atomic`] of a file whose link and rights stay as they are.
pub(crate) fn write_keeping_rights(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let file = behind_link(path);
    let rights = Rights::of(&file);
    // (Private until it has them.)
    #[cfg(unix)]
    let mode = rights.as_ref().map(|r| r.mode & 0o600);
    #[cfg(not(unix))]
    let mode = None;
    write_with(&file, bytes, mode, rights.as_ref(), false)
}

/// A JSON file of EnvKit's that is about to be changed: the default when it is missing or empty.
/// One that doesn't parse is moved aside (`<name>.corrupt-<ms>`) before anything is written in
/// its place; one that can't be read is an error, and the change is not made.
pub fn read_json_to_change<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T, String> {
    let Some(bytes) = read_if_there(path).map_err(|e| format!("{}: {e}", path.display()))? else { return Ok(T::default()) };
    let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if json.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(json).or_else(|e| {
        set_aside(path, &e.to_string());
        if path.exists() { Err(format!("{}: {e}", path.display())) } else { Ok(T::default()) }
    })
}

/// The data files that were damaged and moved aside since EnvKit started: the file, the copy.
/// The window names them (side_files.rs).
pub(crate) static DAMAGED: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

/// Moves an unreadable file aside (`<name>.corrupt-<ms>`) so the user can inspect it,
/// like Electron's loadConfig, instead of failing to start.
pub(crate) fn set_aside(path: &Path, why: &str) {
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".corrupt-{now_ms}"));
    let aside = PathBuf::from(name);
    match std::fs::rename(path, &aside) {
        Ok(()) => {
            tracing::warn!("{} was invalid ({why}); moved to {} and starting from defaults", path.display(), aside.display());
            DAMAGED.guard().push((path.to_path_buf(), aside));
        }
        Err(e) => tracing::warn!("{} was invalid ({why}) and could not be moved aside: {e}", path.display()),
    }
}

/// Helpers of the "a file EnvKit can't read is not replaced" tests.
#[cfg(test)]
pub(crate) mod test_files {
    use std::path::Path;

    /// Holds `file` the way an editor or a virus scanner does for a moment: nobody else can open
    /// it, then it is free again (well before EnvKit's write would give up).
    #[cfg(windows)]
    pub(crate) fn hold_for_a_moment(file: &Path) -> std::thread::JoinHandle<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(file).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        })
    }

    /// What was kept of a data file that didn't parse (`<name>.corrupt-<ms>` next to it).
    pub(crate) fn set_aside(file: &Path) -> Option<Vec<u8>> {
        let start = format!("{}.corrupt-", file.file_name().unwrap().to_string_lossy());
        let kept = std::fs::read_dir(file.parent().unwrap()).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(&start))?;
        Some(std::fs::read(kept.path()).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A virus scanner opens the new file before it has its name.
    #[cfg(windows)]
    #[test]
    fn a_rename_waits_for_a_program_that_holds_either_file() {
        let d = tempfile::tempdir().unwrap();
        let (new, old) = (d.path().join("new"), d.path().join("old"));
        for held in [&new, &old] {
            std::fs::write(&new, "new").unwrap();
            std::fs::write(&old, "old").unwrap();
            let hold = test_files::hold_for_a_moment(held);
            let r = rename_retrying(&new, &old);
            hold.join().unwrap();
            r.unwrap();
            assert_eq!(std::fs::read_to_string(&old).unwrap(), "new");
        }
    }

    #[test]
    fn unreadable_as_utf8_text_comes_back_byte_for_byte() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        assert_eq!(read_to_edit_or_new(&p).unwrap(), None);
        assert_eq!(read_to_edit(&p).unwrap_err().kind(), io::ErrorKind::NotFound);
        let every: Vec<u8> = (0..=255u8).collect();
        // The stand-in characters themselves, whole and cut short, and next to a stray byte.
        let own: Vec<u8> = "a\u{10FE80}b\u{10FEFF}\u{10FE7F}\u{10FF00}".bytes().chain([0xF4, 0x8F, 0xBA, 0xE9]).collect();
        for bytes in [every.as_slice(), &own, b"plain", b"", "\u{feff}caf\u{e9}".as_bytes()] {
            fs::write(&p, bytes).unwrap();
            let text = read_to_edit(&p).unwrap();
            write_edited(&p, &text).unwrap();
            assert_eq!(fs::read(&p).unwrap(), bytes);
            write_edited(&p, &format!("{text}\nours")).unwrap();
            assert_eq!(fs::read(&p).unwrap(), [bytes, b"\nours"].concat());
        }
        for bom in [[0xFF, 0xFE, b'a', 0], [0xFE, 0xFF, 0, b'a']] {
            fs::write(&p, bom).unwrap();
            assert!(read_to_edit(&p).unwrap_err().to_string().contains("UTF-16"));
        }
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        assert!(read_to_edit_or_new(&p).is_err(), "a folder is not a missing file");
    }

    #[test]
    fn unreadable_json_is_moved_aside_or_an_error() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("list.json");
        assert_eq!(read_json_to_change::<Vec<u8>>(&p), Ok(vec![]));
        fs::write(&p, " \n").unwrap();
        assert_eq!(read_json_to_change::<Vec<u8>>(&p), Ok(vec![]));
        fs::write(&p, "\u{feff}[1,2]").unwrap();
        assert_eq!(read_json_to_change::<Vec<u8>>(&p), Ok(vec![1, 2]));
        assert_eq!(test_files::set_aside(&p), None);
        fs::write(&p, "{\"a\":1}").unwrap();
        assert_eq!(read_json_to_change::<Vec<u8>>(&p), Ok(vec![]));
        assert_eq!(test_files::set_aside(&p).as_deref(), Some(b"{\"a\":1}".as_slice()));
        fs::create_dir(&p).unwrap();
        assert!(read_json_to_change::<Vec<u8>>(&p).unwrap_err().starts_with(&p.display().to_string()));
        assert!(p.is_dir());
    }

    #[test]
    fn writes_and_replaces() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b/config.toml");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let leftovers: Vec<_> = fs::read_dir(p.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp files left behind");
    }

    #[test]
    fn failed_write_keeps_old_file_and_no_temp() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("keep.txt");
        write_atomic(&p, b"old").unwrap();
        // Renaming a file over a non-empty directory fails.
        let target_dir = d.path().join("dir");
        fs::create_dir(&target_dir).unwrap();
        fs::write(target_dir.join("x"), b"x").unwrap();
        assert!(write_atomic(&target_dir, b"new").is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        assert!(fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().contains(".tmp-")));
    }

    #[test]
    fn concurrent_writers_never_leave_a_torn_file() {
        let d = tempfile::tempdir().unwrap();
        let p = std::sync::Arc::new(d.path().join("c.txt"));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let p = p.clone();
                std::thread::spawn(move || {
                    let body = vec![b'a' + i as u8; 64 * 1024];
                    for _ in 0..20 {
                        write_atomic(&p, &body).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let got = fs::read(&*p).unwrap();
        assert_eq!(got.len(), 64 * 1024);
        assert!(got.iter().all(|b| *b == got[0]));
    }

    /// In a folder that lets other users read (what `C:\ProgramData` hands down), a
    /// file written as private is not readable by them, a plain one inherits as before, and a
    /// private file replaced by a later write stays private.
    #[cfg(windows)]
    #[test]
    fn a_private_file_does_not_inherit_the_folders_readers() {
        use envkit_platform::acl;
        let d = match std::env::var_os("ENVKIT_ACL_SCRATCH").filter(|v| !v.is_empty()) {
            Some(s) => {
                fs::create_dir_all(&s).unwrap();
                tempfile::tempdir_in(s).unwrap()
            }
            None => tempfile::tempdir().unwrap(),
        };
        assert!(std::process::Command::new("icacls").arg(d.path()).args(["/grant", "*S-1-5-32-545:(OI)(CI)RX"]).output().unwrap().status.success());
        let me = acl::current_user_sid().unwrap();
        let key = d.path().join("certs").join("ca.key");
        for body in [&b"secret"[..], b"another secret"] {
            write_atomic_mode(&key, body, Some(0o600)).unwrap();
            assert_eq!(fs::read(&key).unwrap(), body);
            let s = acl::read_security(&key).unwrap();
            assert!(s.protected && acl::others_with_access(&s, &me).is_empty(), "{s:?}");
        }
        let plain = d.path().join("certs").join("ca.crt");
        write_atomic(&plain, b"public").unwrap();
        assert!(!acl::others_with_access(&acl::read_security(&plain).unwrap(), &me).is_empty(), "a plain file inherits the folder's list");
        write_atomic_mode(&plain, b"public", Some(0o644)).unwrap();
        assert!(!acl::read_security(&plain).unwrap().protected);
    }

    /// The temporary file has its own list whenever it can be seen, and a private file for which
    /// there is no list is not written. Only a volume known to keep none gets a plain one: not
    /// knowing is not enough, as the folder's readers could then read it.
    #[cfg(windows)]
    #[test]
    fn a_private_file_is_never_seen_open_to_others() {
        use envkit_platform::acl;
        use std::sync::atomic::AtomicBool;
        let d = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("icacls").arg(d.path()).args(["/grant", "*S-1-5-32-545:(OI)(CI)RX"]).output().unwrap().status.success());
        /// Ends the watch also when a write panics: the scope waits for it.
        struct Ended<'a>(&'a AtomicBool);
        impl Drop for Ended<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let done = AtomicBool::new(false);
        let open = std::thread::scope(|s| {
            let watch = s.spawn(|| {
                let mut open = vec![];
                while !done.load(Ordering::SeqCst) {
                    for f in fs::read_dir(d.path()).unwrap().flatten() {
                        open.extend(acl::read_security(&f.path()).ok().filter(|s| !s.protected).map(|_| f.file_name()));
                    }
                }
                open
            });
            let ended = Ended(&done);
            for _ in 0..300 {
                write_atomic_secret(&d.path().join("run.bat"), b"secret", 0o700).unwrap();
            }
            drop(ended);
            watch.join().unwrap()
        });
        assert!(open.is_empty(), "{open:?}");

        for user in [None, Some("nobody")] {
            let f = d.path().join("tmp");
            for must in [true, false] {
                assert!(create_private(&f, user, must, |_| Err(io::Error::other("no answer"))).is_err() && !f.exists());
                assert!(create_private(&f, user, must, acl::folder_keeps_lists).is_err() && !f.exists());
            }
            assert!(create_private(&f, user, true, |_| Ok(false)).is_err() && !f.exists());
            drop(create_private(&f, user, false, |_| Ok(false)).unwrap());
            fs::remove_file(&f).unwrap();
        }
    }

    /// php.ini or my.ini kept in a dotfiles folder, with a link where EnvKit looks for it.
    #[test]
    fn an_edit_goes_through_a_link_and_the_link_stays() {
        let d = tempfile::tempdir().unwrap();
        let (own, link) = (d.path().join("dotfiles").join("php.ini"), d.path().join("php.ini"));
        fs::create_dir(own.parent().unwrap()).unwrap();
        fs::write(&own, "a=1\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("dotfiles/php.ini", &link).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file("dotfiles\\php.ini", &link).is_err() {
            return; // Neither elevated nor Developer Mode.
        }
        write_edited(&link, "a=2\n").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link is still one");
        assert_eq!(fs::read_to_string(&own).unwrap(), "a=2\n");
        // One whose file is gone: made again where it points.
        fs::remove_file(&own).unwrap();
        write_edited(&link, "a=3\n").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&own).unwrap(), "a=3\n");
    }

    #[test]
    fn an_edit_keeps_who_may_read_the_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("my.ini");
        #[cfg(windows)]
        {
            use envkit_platform::acl;
            // Only its user, and (a read-only entry of its own) one group.
            let me = acl::current_user_sid().unwrap();
            fs::write(&p, "a=1").unwrap();
            assert!(std::process::Command::new("icacls").arg(&p).args(["/inheritance:r", "/grant", &format!("*{me}:F"), "*S-1-5-32-546:R"]).output().unwrap().status.success());
            let before = acl::read_security(&p).unwrap();
            write_edited(&p, "a=2").unwrap();
            let after = acl::read_security(&p).unwrap();
            assert!(after.protected, "{after:?}");
            assert_eq!(after.aces, before.aces);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
            write_edited(&p, "a=1").unwrap();
            assert_eq!(mode(&p) & 0o600, 0o600);
            for m in [0o600, 0o640, 0o664] {
                fs::set_permissions(&p, fs::Permissions::from_mode(m)).unwrap();
                write_edited(&p, "a=2").unwrap();
                assert_eq!(mode(&p), m, "{m:o}");
            }
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), "a=2");
    }

    #[cfg(unix)]
    #[test]
    fn mode_applies_before_rename() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ca.key");
        write_atomic_mode(&p, b"secret", Some(0o600)).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
