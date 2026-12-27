//! The SFTP panel's file operations, on a tab's SFTP session. Paths are SFTP protocol fields
//! (never a shell); a symlink is never followed by a delete (the link goes, the target stays).

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::{File, Metadata};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};

use super::rpath;

/// At most this many entries of a folder are listed (`/usr/lib` can hold 10k+).
pub const MAX_ENTRIES: usize = 20_000;

pub fn sftp_error(e: &SftpError) -> String {
    match e {
        SftpError::Status(s) => match s.status_code {
            StatusCode::NoSuchFile => "No such file or folder.".into(),
            StatusCode::PermissionDenied => "Permission denied.".into(),
            StatusCode::Failure if !s.error_message.trim().is_empty() => format!("The server refused it ({}).", s.error_message.trim()),
            StatusCode::Failure => "The server refused it (a folder that isn't empty, or a name that exists?).".into(),
            StatusCode::OpUnsupported => "The server doesn't support that.".into(),
            other => format!("The server refused it ({other}: {}).", s.error_message.trim()),
        },
        SftpError::Timeout => "The server didn't answer in time.".into(),
        other => format!("File transfer error ({other})."),
    }
}

/// `sftp_error` for a read or write of an open file. russh-sftp gives the server's refusal (a full
/// disk) as its text alone, a lost connection as its own error.
fn stream_error(e: std::io::Error) -> String {
    match e.downcast::<SftpError>() {
        Ok(e) => sftp_error(&e),
        Err(e) if e.kind() == std::io::ErrorKind::Other && !e.to_string().trim().is_empty() => format!("The server refused it ({}).", e.to_string().trim()),
        Err(e) => sftp_error(&e.into()),
    }
}

fn kind(md: &russh_sftp::client::fs::Metadata) -> &'static str {
    if md.is_symlink() {
        "link"
    } else if md.is_dir() {
        "dir"
    } else {
        "file"
    }
}

/// A folder's entries (`.`/`..` left out), with the canonical path: {path, entries, truncated}.
/// Symlinks say where they point and whether that is a folder (for the first 200 links).
pub async fn list(sftp: &SftpSession, path: &str) -> Result<Value, String> {
    let canon = sftp.canonicalize(path).await.map(|s| s.to_string()).unwrap_or_else(|_| rpath::normalize(path));
    let rd = sftp.read_dir(canon.as_str()).await.map_err(|e| sftp_error(&e))?;
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut links = 0;
    for e in rd {
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        let name = e.file_name().to_string();
        let md = e.metadata();
        let k = kind(&md);
        let mut v = json!({
            "name": name, "kind": k, "size": md.size.unwrap_or(0), "mtime": md.mtime,
            "perm": md.permissions.map(|p| p & 0o7777), "uid": md.uid, "gid": md.gid,
            "owner": md.user, "group": md.group,
        });
        if k == "link" && links < 200 {
            links += 1;
            let full = rpath::join(&canon, &name);
            if let Ok(t) = sftp.read_link(full.as_str()).await {
                v["target"] = json!(t.to_string());
            }
            v["targetDir"] = json!(sftp.metadata(full.as_str()).await.map(|m| m.is_dir()).unwrap_or(false));
        }
        entries.push(v);
    }
    Ok(json!({ "path": canon, "entries": entries, "truncated": truncated }))
}

pub async fn mkdir(sftp: &SftpSession, dir: &str, name: &str) -> Result<Value, String> {
    if !rpath::valid_name(name) {
        return Err("That name can't be used.".into());
    }
    let p = rpath::join(dir, name);
    sftp.create_dir(p.as_str()).await.map_err(|e| sftp_error(&e))?;
    Ok(json!({ "path": p }))
}

/// Renames inside one folder (`name` is the new name), or moves to `to` (a full path).
pub async fn rename(sftp: &SftpSession, from: &str, to: &str) -> Result<Value, String> {
    let to = rpath::normalize(to);
    if !rpath::valid_name(&rpath::base_name(&to)) {
        return Err("That name can't be used.".into());
    }
    if sftp.try_exists(to.as_str()).await.unwrap_or(false) {
        return Err("Something with that name already exists there.".into());
    }
    sftp.rename(rpath::normalize(from).as_str(), to.as_str()).await.map_err(|e| sftp_error(&e))?;
    Ok(json!({ "path": to }))
}

/// Deletes a file, a link (not what it points to) or a folder with everything in it. A folder
/// in `rpath::is_protected` needs `typed` equal to its path. {removed: count}.
pub async fn remove(sftp: &SftpSession, path: &str, home: Option<&str>, typed: Option<&str>) -> Result<Value, String> {
    let path = rpath::normalize(path);
    let md = sftp.symlink_metadata(path.as_str()).await.map_err(|e| sftp_error(&e))?;
    if !md.is_dir() || md.is_symlink() {
        sftp.remove_file(path.as_str()).await.map_err(|e| sftp_error(&e))?;
        return Ok(json!({ "removed": 1 }));
    }
    if rpath::is_protected(&path, home) && typed.map(rpath::normalize).as_deref() != Some(path.as_str()) {
        return Err("PROTECTED".into());
    }
    // Depth first: files and links as they come, folders after what's in them.
    let mut stack = vec![(path.clone(), false)];
    let mut removed = 0usize;
    while let Some((dir, listed)) = stack.pop() {
        if listed {
            sftp.remove_dir(dir.as_str()).await.map_err(|e| sftp_error(&e))?;
            removed += 1;
            continue;
        }
        stack.push((dir.clone(), true));
        let rd = sftp.read_dir(dir.as_str()).await.map_err(|e| sftp_error(&e))?;
        for e in rd {
            let full = rpath::join(&dir, &e.file_name().to_string());
            let md = e.metadata();
            if md.is_dir() && !md.is_symlink() {
                stack.push((full, false));
            } else {
                sftp.remove_file(full.as_str()).await.map_err(|e| sftp_error(&e))?;
                removed += 1;
            }
        }
    }
    Ok(json!({ "removed": removed }))
}

/// The editor opens text files up to this size; larger ones are offered as a download.
pub const MAX_TEXT: u64 = 5 * 1024 * 1024;
/// Images previewed in the window up to this size.
pub const MAX_IMAGE: u64 = 15 * 1024 * 1024;

/// UTF-8 text without NUL bytes, else None (binary, or another encoding: offered as a download).
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn stat_json(path: &str, md: &russh_sftp::client::fs::Metadata) -> Value {
    json!({ "path": path, "size": md.size.unwrap_or(0), "mtime": md.mtime, "perm": md.permissions.map(|p| p & 0o7777) })
}

/// A file for the editor (`image`: its bytes in base64 for a preview):
/// {path, size, mtime, perm, text? | b64? | binary: true | tooLarge: true}.
pub async fn read(sftp: &SftpSession, path: &str, image: bool) -> Result<Value, String> {
    use base64::Engine as _;
    let path = rpath::normalize(path);
    let md = sftp.metadata(path.as_str()).await.map_err(|e| sftp_error(&e))?;
    if md.is_dir() {
        return Err("That is a folder.".into());
    }
    let mut v = stat_json(&path, &md);
    let limit = if image { MAX_IMAGE } else { MAX_TEXT };
    if md.size.unwrap_or(0) > limit {
        v["tooLarge"] = json!(true);
        return Ok(v);
    }
    let bytes = sftp.read(path.as_str()).await.map_err(|e| sftp_error(&e))?;
    if bytes.len() as u64 > limit {
        v["tooLarge"] = json!(true);
    } else if image {
        v["b64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    } else {
        match decode_text(&bytes) {
            Some(t) => v["text"] = json!(t),
            None => v["binary"] = json!(true),
        }
    }
    v["size"] = json!(bytes.len());
    Ok(v)
}

/// The viewer's byte reads are at most this long (the window asks again for the next part).
pub const MAX_RANGE: u64 = 4 * 1024 * 1024;

/// A part of a file's bytes for the viewer (media, PDF, fonts, a hex view): from `offset`, at
/// most `length` (capped at MAX_RANGE), base64. {path, size, mtime, perm, offset, b64, eof}.
pub async fn read_range(sftp: &SftpSession, path: &str, offset: u64, length: u64) -> Result<Value, String> {
    use base64::Engine as _;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let path = rpath::normalize(path);
    let md = sftp.metadata(path.as_str()).await.map_err(|e| sftp_error(&e))?;
    if md.is_dir() {
        return Err("That is a folder.".into());
    }
    let size = md.size.unwrap_or(0);
    let want = length.min(MAX_RANGE).min(size.saturating_sub(offset)) as usize;
    let mut buf = vec![0u8; want];
    let mut got = 0usize;
    if want > 0 {
        let mut f = sftp.open(path.as_str()).await.map_err(|e| sftp_error(&e))?;
        f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| format!("Could not read the file ({e})."))?;
        while got < want {
            let n = f.read(&mut buf[got..]).await.map_err(|e| format!("Could not read the file ({e})."))?;
            if n == 0 {
                break;
            }
            got += n;
        }
    }
    buf.truncate(got);
    let mut v = stat_json(&path, &md);
    v["offset"] = json!(offset);
    v["b64"] = json!(base64::engine::general_purpose::STANDARD.encode(&buf));
    v["eof"] = json!(offset + got as u64 >= size);
    Ok(v)
}

/// The archive kinds the viewer lists (by the file name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    Gzip,
}

pub fn archive_kind(name: &str) -> Option<ArchiveKind> {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if [".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz"].iter().any(|e| n.ends_with(e)) {
        Some(ArchiveKind::Tar)
    } else if n.ends_with(".gz") {
        Some(ArchiveKind::Gzip)
    } else {
        None
    }
}

/// The read-only command that lists an archive (an absolute path, so it never reads as an option).
pub fn archive_list_command(kind: ArchiveKind, path: &str) -> String {
    let q = rpath::shell_quote(path);
    match kind {
        ArchiveKind::Zip => format!("LC_ALL=C unzip -l {q} 2>&1"),
        ArchiveKind::Tar => format!("LC_ALL=C tar -tvf {q} 2>&1"),
        ArchiveKind::Gzip => format!("LC_ALL=C gzip -l {q} 2>&1"),
    }
}

/// Extracts next to the archive, never over a file that is there: zip `unzip -n`, tar `-k`
/// (keep old files), a lone .gz `gzip -dk` (refuses an existing output).
pub fn archive_extract_command(kind: ArchiveKind, path: &str, dir: &str) -> String {
    let (q, d) = (rpath::shell_quote(path), rpath::shell_quote(dir));
    match kind {
        ArchiveKind::Zip => format!("LC_ALL=C unzip -n -q {q} -d {d} 2>&1"),
        ArchiveKind::Tar => format!("LC_ALL=C tar -xkf {q} -C {d} 2>&1"),
        ArchiveKind::Gzip => format!("LC_ALL=C gzip -dk {q} 2>&1"),
    }
}

/// At most this many entries of an archive come back.
pub const MAX_ARCHIVE_ENTRIES: usize = 5_000;

/// The listing's entries: [{name, size, dir}] (and whether more were cut).
pub fn parse_archive_list(kind: ArchiveKind, out: &str) -> (Vec<Value>, bool) {
    let mut entries = Vec::new();
    let mut push = |name: &str, size: Option<u64>| {
        let name = name.trim_end_matches('\r');
        if name.is_empty() {
            return;
        }
        entries.push(json!({ "name": name.trim_end_matches('/'), "size": size, "dir": name.ends_with('/') }));
    };
    match kind {
        ArchiveKind::Zip => {
            // "  Length      Date    Time    Name" / "---------  ---------- -----   ----" / rows / "---------" / total.
            let mut inside = false;
            for line in out.lines() {
                let t = line.trim_start();
                if t.starts_with("---") {
                    if inside {
                        break;
                    }
                    inside = true;
                    continue;
                }
                if !inside {
                    continue;
                }
                let mut it = t.split_whitespace();
                let Some(len) = it.next().and_then(|l| l.parse::<u64>().ok()) else { continue };
                if it.next().is_none() || it.next().is_none() {
                    continue;
                }
                push(after_fields(t, 3), Some(len));
            }
        }
        ArchiveKind::Tar => {
            // GNU: "-rw-r--r-- user/group 1234 2024-01-01 12:00 path"; BusyBox adds seconds.
            for line in out.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 6 || !parts[0].starts_with(['-', 'd', 'l', 'h', 'c', 'b', 'p']) || parts[0].len() < 10 {
                    continue;
                }
                let mut name = after_fields(line, 5).to_string();
                if parts[0].starts_with('l') {
                    if let Some(i) = name.find(" -> ") {
                        name.truncate(i);
                    }
                }
                if parts[0].starts_with('d') && !name.ends_with('/') {
                    name.push('/');
                }
                push(&name, parts[2].parse().ok());
            }
        }
        ArchiveKind::Gzip => {
            // "  compressed        uncompressed  ratio uncompressed_name" / one row.
            for line in out.lines().skip(1) {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 && parts[0].parse::<u64>().is_ok() {
                    push(rpath::base_name(after_fields(line, 3)).as_str(), parts[1].parse().ok());
                }
            }
        }
    }
    let truncated = entries.len() > MAX_ARCHIVE_ENTRIES;
    entries.truncate(MAX_ARCHIVE_ENTRIES);
    (entries, truncated)
}

/// What follows the first `n` whitespace-separated fields of `line` (a name may hold spaces).
fn after_fields(line: &str, n: usize) -> &str {
    let mut rest = line.trim_start();
    for _ in 0..n {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        rest = rest[end..].trim_start();
    }
    rest
}

/// The tool an archive needs isn't on the server (sh's "not found", exit 127).
pub fn tool_missing(status: Option<u32>, out: &str) -> bool {
    status == Some(127) || out.contains("command not found") || out.contains(": not found")
}

/// Whether the file on the server is no longer the one the editor opened (`expected` = the
/// {mtime, size} it read; None = a new file that must not exist yet).
pub fn changed_since(now: Option<(Option<u32>, u64)>, expected: Option<(Option<u32>, u64)>) -> bool {
    match (now, expected) {
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => true,
        (Some((m1, s1)), Some((m2, s2))) => m1 != m2 || s1 != s2,
    }
}

/// The temporary sibling a save writes first (hidden, unique, same folder so the rename stays
/// on one file system).
pub fn temp_sibling(path: &str, tag: &str) -> String {
    let dir = rpath::parent(path).unwrap_or_else(|| "/".into());
    rpath::join(&dir, &format!(".{}.envkit-{tag}.tmp", rpath::base_name(path)))
}

/// What is at `path` (through a link), None when nothing is there. A check that fails is an
/// error: it doesn't mean the name is free.
pub async fn stat_opt(sftp: &SftpSession, path: &str) -> Result<Option<Metadata>, String> {
    found(sftp.metadata(path).await, path)
}

fn found(r: Result<Metadata, SftpError>, path: &str) -> Result<Option<Metadata>, String> {
    match r {
        Ok(m) => Ok(Some(m)),
        Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
        Err(e) => Err(format!("Couldn't check whether {path} is there already ({}). Nothing was saved.", bare(&e))),
    }
}

/// `sftp_error` for the middle of a sentence.
fn bare(e: &SftpError) -> String {
    sftp_error(e).trim_end_matches('.').to_string()
}

/// The mode a file's replacement or copy may get so nobody can do more with it than before.
/// Under another group the group's bits would open it to other people, who had the "others"
/// bits until now: they keep at most those. A set-user/group-ID bit goes with its owner/group.
pub fn mode_for(mode: u32, same_owner: bool, same_group: bool) -> u32 {
    let mut m = mode & 0o7777;
    if !same_group {
        m = (m & !0o2070) | (m & ((m & 0o007) << 3));
    }
    if !same_owner {
        m &= !0o4000;
    }
    m
}

/// Why a new file can't have the access of the old one.
enum Unlike {
    /// The login can't make anything in this folder.
    Closed(String),
    /// It would belong to this login, and these people could do less with it than before.
    Loses(String),
    /// The server doesn't give it the permissions it needs.
    Refused(String),
    /// It could not be made or looked at.
    Failed(String),
}

impl From<Unlike> for String {
    fn from(u: Unlike) -> String {
        match u {
            Unlike::Closed(dir) => format!("This login can't write to the folder {dir}."),
            Unlike::Loses(m) | Unlike::Refused(m) | Unlike::Failed(m) => m,
        }
    }
}

/// Who can do less with a file of mode `mode` once it belongs to `new` (uid, gid) instead of
/// `old`: they are left with what the mode gives everyone. None when nobody is.
fn who_loses(mode: u32, old: (Option<u32>, Option<u32>), new: (Option<u32>, Option<u32>)) -> Option<String> {
    let lost = |shift: u32| (mode >> shift) & !mode & 0o7;
    let clause = |who: &str, kind: &str, id: Option<u32>, lost: u32| {
        let what = match (lost & 4 != 0, lost & 2 != 0) {
            (true, true) => "read or change",
            (true, false) => "read",
            (false, true) => "change",
            (false, false) => "run",
        };
        format!("its {who}{} could no longer {what} it", id.map_or(String::new(), |id| format!(" ({kind} ID {id})")))
    };
    let mut v = Vec::new();
    // (root needs no permission.)
    if old.0 != new.0 && old.0 != Some(0) && lost(6) != 0 {
        v.push(clause("owner", "user", old.0, lost(6)));
    }
    if old.1 != new.1 && lost(3) != 0 {
        v.push(clause("group", "group", old.1, lost(3)));
    }
    (!v.is_empty()).then(|| v.join(" and "))
}

/// Makes the new file `path`, still empty, for the content of `old` (never over a file that is
/// there), and gives it `old`'s access before any content goes in. `save`: it is to replace
/// `old`, so owner and group are kept too when the account may set them, and nobody may lose
/// access; a copy belongs to the login. An error, with the file gone again, when others could
/// read a copy who can't read `old`, or do more or less with a saved file than before. A server
/// without permissions reports none, or the same ones for both. Returns the open file and the
/// mode it was given.
async fn create_like(sftp: &SftpSession, path: &str, old: Option<&Metadata>, save: bool) -> Result<(File, Option<u32>), Unlike> {
    // Closed to others from its first moment (a server that ignores this is caught below).
    let first = old.and_then(|m| m.permissions).map(|p| (mode_for(p, false, false) & 0o777) | 0o600);
    let f = sftp
        .open_with_flags_and_attributes(path, OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE, FileAttributes { permissions: first, ..Default::default() })
        .await
        .map_err(|e| match &e {
            SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => Unlike::Closed(rpath::parent(path).unwrap_or_else(|| "/".into())),
            e => Unlike::Failed(sftp_error(e)),
        })?;
    let set = match old {
        Some(old) => same_access(sftp, path, old, save).await,
        None => Ok(None),
    };
    match set {
        Ok(mode) => Ok((f, mode)),
        Err(e) => {
            drop(f);
            let _ = sftp.remove_file(path).await;
            Err(e)
        }
    }
}

async fn same_access(sftp: &SftpSession, path: &str, old: &Metadata, save: bool) -> Result<Option<u32>, Unlike> {
    let owner = |uid, gid| sftp.set_metadata(path, FileAttributes { uid: Some(uid), gid: Some(gid), ..Default::default() });
    let stat = || async { sftp.metadata(path).await.map_err(|e| Unlike::Failed(format!("Couldn't check the new file's permissions ({}).", bare(&e)))) };
    let mut now = stat().await?;
    if let (true, Some(uid), Some(gid)) = (save && (now.uid, now.gid) != (old.uid, old.gid), old.uid, old.gid) {
        // Only root gives a file to someone else; its group can still be kept by a member.
        let mut set = owner(uid, gid).await.is_ok();
        if let (false, Some(me)) = (set, now.uid.filter(|me| *me != uid && now.gid != Some(gid))) {
            set = owner(me, gid).await.is_ok();
        }
        if set {
            now = stat().await?;
        }
    }
    let Some(perm) = old.permissions else { return Ok(None) };
    if let Some(who) = who_loses(perm, (old.uid, old.gid), (now.uid, now.gid)).filter(|_| save) {
        return Err(Unlike::Loses(who));
    }
    // (No group told for either: a server without groups.)
    let want = mode_for(perm, now.uid == old.uid, now.gid == old.gid);
    let mut why = "it did not take the change".to_string();
    if now.permissions.map(|p| p & 0o7777) != Some(want) {
        // The answer that counts is the mode the file has afterwards.
        if let Err(e) = sftp.set_metadata(path, FileAttributes { permissions: Some(want), ..Default::default() }).await {
            why = bare(&e);
        }
        now = stat().await?;
    }
    // A mount may give every file one mode of its own (0777, 0700): a copy there is fine as long
    // as nobody new can read it.
    let (closed, kept) = if save { (0o077, 0o066) } else { (0o044, 0) };
    match now.permissions.map(|p| p & 0o777) {
        Some(got) if grants_alike(got, want, closed, kept) => Ok(Some(want)),
        got => Err(Unlike::Refused(format!(
            "The server doesn't let EnvKit give the new file the permissions it needs: {:03o}, but it gets {} ({why}).",
            want & 0o777,
            got.map_or("unknown ones".to_string(), |g| format!("{g:03o}")),
        ))),
    }
}

/// Whether the mode `got` opens a file to nobody (among the bits `closed`) `want` keeps out, and
/// keeps nobody out (among `kept`) it lets in.
fn grants_alike(got: u32, want: u32, closed: u32, kept: u32) -> bool {
    got & !want & closed == 0 && want & !got & kept == 0
}

/// The file a save to `path` replaces: what it points at when it is a link, which stays one.
pub async fn replace_target(sftp: &SftpSession, path: &str) -> Result<String, String> {
    let path = rpath::normalize(path);
    if found(sftp.symlink_metadata(path.as_str()).await, &path)?.is_some_and(|l| l.is_symlink()) {
        let real = sftp.canonicalize(path.as_str()).await.map_err(|e| format!("Couldn't find what the link {path} points at ({}). Nothing was saved.", bare(&e)))?;
        return Ok(real.to_string());
    }
    Ok(path)
}

/// Why nothing can be saved at `path` (`exists`: a file is there) in a folder closed to this login.
fn folder_closed(dir: &str, path: &str, exists: bool) -> String {
    let name = rpath::base_name(path);
    if exists {
        format!("This login can't write to the folder {dir}, so EnvKit can't save {name} safely: it writes a new file next to the old one first and then puts it in its place. Nothing was changed on the server. To save it from here, give this login write access to that folder on the server.")
    } else {
        format!("This login can't write to the folder {dir}, so EnvKit can't make {name} there. Nothing was changed on the server.")
    }
}

/// Saves the editor's text over `path`: written to a hidden temp file next to it, which has the
/// old file's permissions (and owner and group when the account may set them) before the text
/// goes in, then renamed over it. When that would take the file away from its owner or group, or
/// change its permissions, it is written in place instead, or not at all. A file
/// changed on the server since it was opened (`expected` differs), or while the text is on its
/// way, is refused with "CONFLICT" unless `force`; a new file never replaces one that appears
/// meanwhile ("CONFLICT" too). A symlink is saved through to the file it points at. Returns the
/// new {path, size, mtime, perm}.
pub async fn write(sftp: &SftpSession, path: &str, text: &str, expected: Option<(Option<u32>, u64)>, force: bool) -> Result<Value, String> {
    let path = replace_target(sftp, path).await?;
    let old = stat_opt(sftp, &path).await?;
    if old.as_ref().is_some_and(|m| m.is_dir()) {
        return Err("That is a folder.".into());
    }
    if !force && changed_since(old.as_ref().map(version), expected) {
        return Err("CONFLICT".into());
    }
    let tmp = temp_sibling(&path, &crate::base::broker_protocol::random_hex(4));
    let (f, mode) = match (create_like(sftp, &tmp, old.as_ref(), true).await, &old) {
        (Ok(made), _) => made,
        (Err(Unlike::Closed(dir)), old) => return Err(folder_closed(&dir, &path, old.is_some())),
        (Err(e @ (Unlike::Loses(_) | Unlike::Refused(_))), Some(old)) => return write_in_place(sftp, &path, Content::Text(text), old, force, &new_file_would(e)).await,
        (Err(e), _) => return Err(format!("{} Nothing was changed on the server.", String::from(e))),
    };
    // What the file will be once it is in place, for when it can't be looked at any more then.
    let mut md = Metadata { size: Some(text.len() as u64), ..Default::default() };
    let put = async {
        fill(sftp, f, Content::Text(text)).await?;
        // Writing clears a set-user/group-ID bit.
        if let Some(m) = mode.filter(|m| m & 0o6000 != 0) {
            let _ = sftp.set_metadata(tmp.as_str(), FileAttributes { permissions: Some(m), ..Default::default() }).await;
        }
        if let Ok(m) = sftp.metadata(tmp.as_str()).await {
            md = m;
        }
        match &old {
            None if !force => publish_new(sftp, &tmp, &path, text).await,
            Some(old) if !force => {
                unchanged(sftp, &path, old).await?;
                replace(sftp, &tmp, &path, true).await
            }
            old => replace(sftp, &tmp, &path, old.is_some()).await,
        }
    }
    .await;
    if let Err(e) = put {
        let _ = sftp.remove_file(tmp.as_str()).await;
        return Err(e);
    }
    Ok(stat_json(&path, &sftp.metadata(path.as_str()).await.unwrap_or(md)))
}

/// What is wrong with a new file in the old one's place ("would …").
fn new_file_would(e: Unlike) -> String {
    match e {
        Unlike::Loses(who) => format!("would belong to this login: {who}."),
        e => format!("would not have the same permissions. {}", String::from(e)),
    }
}

const PRIVATE: u32 = 0o600;

/// Makes the file `part` an upload over `path` is written to first, with the access of the file
/// at `path` before any content goes in. Where a new file can't have that, `part` is private and
/// `finish_upload` writes the content into the old file; one the login may not write to is
/// refused here, before anything is sent. None when nothing is at `path`.
pub(crate) async fn open_upload(sftp: &SftpSession, part: &str, path: &str) -> Result<Option<File>, String> {
    let Some(old) = stat_opt(sftp, path).await? else { return Ok(None) };
    if old.is_dir() {
        return Err("That is a folder.".into());
    }
    // One left behind has an access of its own (what is wrong shows when the new one is made).
    let _ = sftp.remove_file(part).await;
    let failed = |e: Unlike| match e {
        Unlike::Closed(dir) => folder_closed(&dir, path, true),
        e => format!("{} Nothing was changed on the server.", String::from(e)),
    };
    match create_like(sftp, part, Some(&old), true).await {
        Ok((f, _)) => Ok(Some(f)),
        Err(e @ (Unlike::Loses(_) | Unlike::Refused(_))) => {
            writable(sftp, path, &new_file_would(e)).await?;
            let private = Metadata { permissions: Some(PRIVATE), ..Default::default() };
            create_like(sftp, part, Some(&private), false).await.map(|(f, _)| Some(f)).map_err(failed)
        }
        Err(e) => Err(failed(e)),
    }
}

/// Puts the complete upload `part` in the place of `path`, which keeps its access: renamed over
/// it when `part` has the same, else written into it. After an error `path` has its old content,
/// or the error says where that is.
pub(crate) async fn finish_upload(sftp: &SftpSession, part: &str, path: &str) -> Result<(), String> {
    let Some(old) = stat_opt(sftp, path).await? else { return replace(sftp, part, path, false).await };
    let now = sftp.metadata(part).await.map_err(|e| sftp_error(&e))?;
    let would = match old.permissions {
        None => None,
        Some(perm) => {
            let want = mode_for(perm, now.uid == old.uid, now.gid == old.gid);
            let got = now.permissions.unwrap_or(0);
            if let Some(who) = who_loses(perm, (old.uid, old.gid), (now.uid, now.gid)) {
                Some(Unlike::Loses(who))
            } else if !grants_alike(got & 0o777, want & 0o777, 0o077, 0o177) {
                Some(Unlike::Refused(format!("It has {:03o} instead of {:03o}.", got & 0o777, want & 0o777)))
            } else {
                // Writing cleared a set-user/group-ID bit.
                if want & 0o6000 != 0 {
                    let _ = sftp.set_metadata(part, FileAttributes { permissions: Some(want), ..Default::default() }).await;
                }
                None
            }
        }
    };
    let Some(would) = would else { return replace(sftp, part, path, true).await };
    write_in_place(sftp, path, Content::File(part), &old, true, &new_file_would(would)).await?;
    let _ = sftp.remove_file(part).await;
    Ok(())
}

/// What a save writes.
#[derive(Clone, Copy)]
enum Content<'a> {
    Text(&'a str),
    /// That of another file on the server.
    File(&'a str),
}

impl<'a> Content<'a> {
    async fn open(self, sftp: &SftpSession) -> Result<Box<dyn AsyncRead + Send + Unpin + 'a>, String> {
        Ok(match self {
            Content::Text(t) => Box::new(t.as_bytes()),
            Content::File(p) => Box::new(sftp.open(p).await.map_err(|e| sftp_error(&e))?),
        })
    }

    fn name(self) -> &'static str {
        match self {
            Content::Text(_) => "your text",
            Content::File(_) => "the uploaded content",
        }
    }
}

/// The (mtime, size) `changed_since` compares.
fn version(m: &Metadata) -> (Option<u32>, u64) {
    (m.mtime, m.size.unwrap_or(0))
}

/// "CONFLICT" when `path` is no longer the file that was looked at.
async fn unchanged(sftp: &SftpSession, path: &str, seen: &Metadata) -> Result<(), String> {
    let now = stat_opt(sftp, path).await?;
    if changed_since(now.as_ref().map(version), Some(version(seen))) {
        return Err("CONFLICT".into());
    }
    Ok(())
}

/// Whether the login may write to the file at `path` itself (asking changes nothing).
async fn writable(sftp: &SftpSession, path: &str, new_file: &str) -> Result<(), String> {
    let Err(e) = sftp.open_with_flags(path, OpenFlags::WRITE).await else { return Ok(()) };
    let remedy = match &e {
        SftpError::Status(s) if s.status_code == StatusCode::PermissionDenied => " To save it from here, give this login write access to the file on the server: with chmod g+w when the login is in the file's group, or with chown.",
        _ => "",
    };
    Err(format!("{path} was not saved. This login can't write to the file itself ({}), and a new file in its place {new_file} Nothing was changed on the server.{remedy}", bare(&e)))
}

/// Writes `new` into the file that is there, which keeps its owner, group, mode and ACLs. A
/// write cut off halfway would leave neither content, so the old content is kept in a private copy
/// next to it until the new one is read back. `new_file`: what is wrong with a new file in its
/// place ("would …").
async fn write_in_place(sftp: &SftpSession, path: &str, new: Content<'_>, old: &Metadata, force: bool, new_file: &str) -> Result<Value, String> {
    writable(sftp, path, new_file).await?;
    let copy = temp_sibling(path, &format!("old-{}", crate::base::broker_protocol::random_hex(4)));
    let first = |e: String| format!("Couldn't keep a copy of the old content of {path} first ({}). Nothing was changed on the server.", e.trim_end_matches('.'));
    let private = Metadata { permissions: Some(PRIVATE), ..Default::default() };
    let (f, _) = create_like(sftp, &copy, Some(&private), false).await.map_err(|e| first(e.into()))?;
    let mut ready = pour(sftp, path, f, &copy).await.map_err(first);
    if !force {
        // A copy that doesn't match is a change too.
        if let Err(e) = unchanged(sftp, path, old).await {
            ready = Err(e);
        }
    }
    if let Err(e) = ready {
        let _ = sftp.remove_file(copy.as_str()).await;
        return Err(e);
    }

    let wrote = async {
        let f = sftp.open_with_flags(path, OpenFlags::WRITE | OpenFlags::TRUNCATE).await.map_err(|e| sftp_error(&e))?;
        fill(sftp, f, new).await
    }
    .await;
    let failed = match wrote {
        Err(e) => e,
        Ok(()) => {
            // Writing clears a set-user/group-ID bit.
            if let Some(m) = old.permissions.filter(|m| m & 0o6000 != 0) {
                let _ = sftp.set_metadata(path, FileAttributes { permissions: Some(m & 0o7777), ..Default::default() }).await;
            }
            match read_back(sftp, path, new).await {
                Ok(Some(md)) => {
                    let _ = sftp.remove_file(copy.as_str()).await;
                    return Ok(stat_json(path, &md));
                }
                // The server confirmed every write, so this is most likely someone else's: putting
                // the old content back would lose both.
                Ok(None) => return Err(format!("{path} was written, but it doesn't have {} now: someone else probably changed it at the same moment. It was left as it is. Its old content is still on the server as {copy}: delete that file when {path} is right.", new.name())),
                Err(e) => return Err(format!("{path} was saved, but it could not be read again to check it ({}). Its old content is still on the server as {copy}: delete that file when {path} is right.", e.trim_end_matches('.'))),
            }
        }
    };
    let failed = failed.trim_end_matches('.');
    match put_back(sftp, &copy, path, new).await {
        Ok(true) => {
            let _ = sftp.remove_file(copy.as_str()).await;
            Err(format!("{path} could not be saved ({failed}). It has its old content."))
        }
        Ok(false) => Err(format!("{path} could not be saved ({failed}), and someone else changed it at the same moment. It was left as it is. Its old content is still on the server as {copy}: delete that file when {path} is right.")),
        Err(e) => Err(format!("{path} could not be saved ({failed}), and its old content could not be put back ({}): the file may be empty or incomplete. The old content is kept on the server as {copy}.", e.trim_end_matches('.'))),
    }
}

/// What `path` is now when it holds exactly `new`, None when it doesn't.
async fn read_back(sftp: &SftpSession, path: &str, new: Content<'_>) -> Result<Option<Metadata>, String> {
    let f = sftp.open(path).await.map_err(|e| sftp_error(&e))?;
    let same = same_bytes(f, new.open(sftp).await?).await?;
    let md = sftp.metadata(path).await.map_err(|e| sftp_error(&e))?;
    Ok(same.then_some(md))
}

/// Gives `path` the content of `copy` again after a failed write of `new` (one that never began
/// left it as it was). False, with nothing done, when it holds something else by now.
async fn put_back(sftp: &SftpSession, copy: &str, path: &str, new: Content<'_>) -> Result<bool, String> {
    if same_files(sftp, copy, path).await? {
        return Ok(true);
    }
    let mut now = sftp.open(path).await.map_err(|e| sftp_error(&e))?;
    let mut wanted = new.open(sftp).await?;
    loop {
        let (x, y) = (part_of(&mut now).await?, part_of(&mut wanted).await?);
        if !left_by_write(&x, &y) {
            return Ok(false);
        }
        if x.len() < PART as usize {
            break;
        }
    }
    let f = sftp.open_with_flags(path, OpenFlags::WRITE | OpenFlags::TRUNCATE).await.map_err(|e| sftp_error(&e))?;
    pour(sftp, copy, f, path).await?;
    Ok(true)
}

/// Whether a write of `text` that failed can have left `now`: its start, with zeros where a part
/// was refused and a later one wasn't.
fn left_by_write(now: &[u8], text: &[u8]) -> bool {
    now.len() <= text.len() && now.iter().zip(text).all(|(n, t)| n == t || *n == 0)
}

/// Writes the content of `from` into the open, empty file `to` (its path: `to_path`) and checks it.
async fn pour(sftp: &SftpSession, from: &str, to: File, to_path: &str) -> Result<(), String> {
    fill(sftp, to, Content::File(from)).await?;
    if same_files(sftp, from, to_path).await? {
        Ok(())
    } else {
        Err("the copy is not the same as the original".into())
    }
}

async fn same_files(sftp: &SftpSession, a: &str, b: &str) -> Result<bool, String> {
    let open = |p: String| async move { sftp.open(p).await.map_err(|e| sftp_error(&e)) };
    same_bytes(open(a.to_string()).await?, open(b.to_string()).await?).await
}

const PART: u64 = 256 * 1024;

/// The next `PART` bytes of `r`, fewer only at its end.
async fn part_of(r: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    r.take(PART).read_to_end(&mut v).await.map_err(stream_error)?;
    Ok(v)
}

async fn same_bytes(mut a: impl AsyncRead + Unpin, mut b: impl AsyncRead + Unpin) -> Result<bool, String> {
    loop {
        let (x, y) = (part_of(&mut a).await?, part_of(&mut b).await?);
        if x != y {
            return Ok(false);
        }
        if x.is_empty() {
            return Ok(true);
        }
    }
}

/// Writes `new` into the open, empty file `f`.
async fn fill(sftp: &SftpSession, mut f: File, new: Content<'_>) -> Result<(), String> {
    match new {
        Content::Text(t) => f.write_all(t.as_bytes()).await,
        Content::File(_) => tokio::io::copy_buf(&mut tokio::io::BufReader::with_capacity(PART as usize, new.open(sftp).await?), &mut f).await.map(|_| ()),
    }
    .map_err(stream_error)?;
    f.close().await.map_err(stream_error)
}

/// Puts the finished temp file at `path`, where nothing may be yet; the server itself refuses
/// ("CONFLICT") when something is there by now. A plain rename isn't enough: some servers
/// replace with it.
async fn publish_new(sftp: &SftpSession, tmp: &str, path: &str, text: &str) -> Result<(), String> {
    match sftp.hardlink(tmp, path).await {
        Ok(true) => {
            let _ = sftp.remove_file(tmp).await;
            return Ok(());
        }
        // No hard links here, or the name is taken: the exclusive open tells.
        Ok(false) | Err(SftpError::Status(_)) => {}
        Err(e) => return Err(sftp_error(&e)),
    }
    let f = match sftp.open_with_flags(path, OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE).await {
        Ok(f) => f,
        Err(e) => return Err(if sftp.symlink_metadata(path).await.is_ok() { "CONFLICT".into() } else { sftp_error(&e) }),
    };
    if let Err(e) = fill(sftp, f, Content::Text(text)).await {
        let _ = sftp.remove_file(path).await;
        return Err(e);
    }
    let _ = sftp.remove_file(tmp).await;
    Ok(())
}

/// Renames the finished temp file over `path` (`exists`: a file was there).
async fn replace(sftp: &SftpSession, tmp: &str, path: &str, exists: bool) -> Result<(), String> {
    match sftp.posix_rename(tmp, path).await {
        Ok(true) => return Ok(()),
        // No answer: it may have been done.
        Err(e) if !matches!(e, SftpError::Status(_)) => return Err(format!("The connection failed while {path} was being replaced ({}): it has either its old or its new content. Open it again to see which.", bare(&e))),
        _ => {}
    }
    if !exists {
        return sftp.rename(tmp, path).await.map_err(|e| sftp_error(&e));
    }
    // No posix-rename: move the old file aside, put the new one in, then drop the old.
    let aside = temp_sibling(path, &format!("old-{}", crate::base::broker_protocol::random_hex(4)));
    sftp.rename(path, aside.as_str()).await.map_err(|e| match e {
        SftpError::Status(_) => sftp_error(&e),
        // No answer: it may have been done.
        e => format!("The connection failed while {path} was being replaced ({}). If {path} is gone now, its old version is on the server as {aside}: rename it to {path}.", bare(&e)),
    })?;
    if let Err(e) = sftp.rename(tmp, path).await {
        return Err(match sftp.rename(aside.as_str(), path).await {
            Ok(()) => sftp_error(&e),
            Err(back) => format!("The new file could not be put in place ({}) and the old one could not be moved back ({}). The old file is kept as {aside}: rename it to {path}.", bare(&e), bare(&back)),
        });
    }
    let _ = sftp.remove_file(aside.as_str()).await;
    Ok(())
}

/// An empty new file `name` in `dir` (never over an existing one).
pub async fn new_file(sftp: &SftpSession, dir: &str, name: &str) -> Result<Value, String> {
    if !rpath::valid_name(name) {
        return Err("That name can't be used.".into());
    }
    let p = rpath::join(dir, name);
    if sftp.try_exists(p.as_str()).await.unwrap_or(false) {
        return Err("Something with that name already exists there.".into());
    }
    let f = sftp.open_with_flags(p.as_str(), OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE).await.map_err(|e| sftp_error(&e))?;
    drop(f);
    Ok(json!({ "path": p }))
}

/// `name copy.ext`, `name copy 2.ext`, … for a duplicate (`n` = 1, 2, …).
pub fn copy_name(name: &str, n: u32) -> String {
    let suffix = if n <= 1 { " copy".to_string() } else { format!(" copy {n}") };
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{}{suffix}{}", &name[..i], &name[i..]),
        _ => format!("{name}{suffix}"),
    }
}

/// Copies a file next to itself under the first free `copy_name`, permissions kept: {path}.
pub async fn duplicate(sftp: &SftpSession, path: &str) -> Result<Value, String> {
    let path = rpath::normalize(path);
    let md = sftp.metadata(path.as_str()).await.map_err(|e| sftp_error(&e))?;
    if md.is_dir() {
        return Err("Folders can't be duplicated yet.".into());
    }
    let dir = rpath::parent(&path).unwrap_or_else(|| "/".into());
    let base = rpath::base_name(&path);
    let mut target = None;
    for n in 1..=50 {
        let c = rpath::join(&dir, &copy_name(&base, n));
        if !sftp.try_exists(c.as_str()).await.unwrap_or(true) {
            target = Some(c);
            break;
        }
    }
    let target = target.ok_or_else(|| "There are too many copies already.".to_string())?;
    copy_file(sftp, &path, &target, &md).await?;
    Ok(json!({ "path": target }))
}

/// At most this many entries are visited by one recursive permissions change, copy or folder
/// download.
pub const MAX_TREE: usize = 200_000;

/// What the Permissions dialog applies to the picked items (and, `recursive`, to what is inside
/// the picked folders): modes are the lower 12 bits (`0o755`); owner and group are numeric ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermChange {
    /// The picked items themselves.
    pub mode: Option<u32>,
    pub recursive: bool,
    /// Files inside a picked folder (recursive only).
    pub file_mode: Option<u32>,
    /// Folders inside a picked folder (recursive only).
    pub dir_mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl PermChange {
    /// From an op's params (`mode`, `recursive`, `fileMode`, `dirMode`, `uid`, `gid`).
    pub fn from_params(p: &Value) -> Result<Self, String> {
        let mode = |k: &str| -> Result<Option<u32>, String> {
            match p.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => match v.as_u64() {
                    Some(m) if m <= 0o7777 => Ok(Some(m as u32)),
                    _ => Err(format!("{k} must be a mode from 0 to 7777 (octal).")),
                },
            }
        };
        let id = |k: &str| -> Result<Option<u32>, String> {
            match p.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v.as_u64().filter(|n| *n <= u32::MAX as u64).map(|n| Some(n as u32)).ok_or_else(|| format!("{k} must be a number.")),
            }
        };
        let c = PermChange {
            mode: mode("mode")?,
            recursive: p.get("recursive").and_then(Value::as_bool).unwrap_or(false),
            file_mode: mode("fileMode")?,
            dir_mode: mode("dirMode")?,
            uid: id("uid")?,
            gid: id("gid")?,
        };
        if c.mode.is_none() && c.uid.is_none() && c.gid.is_none() && !(c.recursive && (c.file_mode.is_some() || c.dir_mode.is_some())) {
            return Err("Nothing to change.".into());
        }
        Ok(c)
    }

    /// The mode one entry gets: a picked item `mode` (else its kind's inner mode when
    /// recursive), something inside a picked folder its kind's inner mode.
    pub fn perm_for(&self, is_dir: bool, top: bool) -> Option<u32> {
        let inner = if !self.recursive {
            None
        } else if is_dir {
            self.dir_mode
        } else {
            self.file_mode
        };
        if top {
            self.mode.or(inner)
        } else {
            inner
        }
    }

    /// The (uid, gid) one entry gets, `cur` filling what isn't changed (SFTP sets both at once);
    /// None when the owner doesn't change or a missing half isn't known.
    pub fn owner_for(&self, top: bool, cur: (Option<u32>, Option<u32>)) -> Option<(u32, u32)> {
        if (self.uid.is_none() && self.gid.is_none()) || !(top || self.recursive) {
            return None;
        }
        Some((self.uid.or(cur.0)?, self.gid.or(cur.1)?))
    }

    /// A folder whose new mode still lets the owner list and enter it is changed before what is
    /// inside it (so a folder that was closed opens first); one being closed is changed after.
    pub fn dir_first(mode: Option<u32>) -> bool {
        mode.is_none_or(|m| m & 0o500 == 0o500)
    }
}

/// Counts and the first failures of a multi-item operation.
#[derive(Default)]
struct Outcome {
    changed: usize,
    skipped: usize,
    failed: Vec<Value>,
    failed_count: usize,
    visited: usize,
    truncated: bool,
}

impl Outcome {
    fn fail(&mut self, path: &str, error: String) {
        self.failed_count += 1;
        if self.failed.len() < 20 {
            self.failed.push(json!({ "path": path, "error": error }));
        }
    }

    fn json(&self) -> Value {
        json!({ "changed": self.changed, "skipped": self.skipped, "failed": self.failed, "failedCount": self.failed_count, "truncated": self.truncated })
    }
}

async fn apply_perm(sftp: &SftpSession, path: &str, mode: Option<u32>, out: &mut Outcome) -> bool {
    let Some(m) = mode else { return false };
    match sftp.set_metadata(path, russh_sftp::protocol::FileAttributes { permissions: Some(m & 0o7777), ..Default::default() }).await {
        Ok(()) => true,
        Err(e) => {
            out.fail(path, sftp_error(&e));
            false
        }
    }
}

async fn apply_owner(sftp: &SftpSession, path: &str, owner: Option<(u32, u32)>, out: &mut Outcome) -> bool {
    let Some((uid, gid)) = owner else { return false };
    match sftp.set_metadata(path, russh_sftp::protocol::FileAttributes { uid: Some(uid), gid: Some(gid), ..Default::default() }).await {
        Ok(()) => true,
        Err(e) => {
            out.fail(path, sftp_error(&e));
            false
        }
    }
}

/// One entry: owner first (a chown can clear setuid bits; the mode set after keeps them), then
/// the mode.
async fn apply_one(sftp: &SftpSession, path: &str, md: &russh_sftp::client::fs::Metadata, top: bool, c: &PermChange, out: &mut Outcome) {
    let a = apply_owner(sftp, path, c.owner_for(top, (md.uid, md.gid)), out).await;
    let b = apply_perm(sftp, path, c.perm_for(md.is_dir(), top), out).await;
    if a || b {
        out.changed += 1;
    }
}

/// Changes the mode and/or owner of `paths` (and, recursive, of everything inside the folders
/// among them). A symlink is never changed (SFTP's setstat would change what it points at) nor
/// followed: it counts as skipped. {changed, skipped, failed: [{path, error}] (first 20),
/// failedCount, truncated}.
pub async fn chmod(sftp: &SftpSession, paths: &[String], c: &PermChange) -> Result<Value, String> {
    if paths.is_empty() {
        return Err("Nothing to change.".into());
    }
    let mut out = Outcome::default();
    for top in paths {
        let top = rpath::normalize(top);
        let md = match sftp.symlink_metadata(top.as_str()).await {
            Ok(m) => m,
            Err(e) => {
                out.fail(&top, sftp_error(&e));
                continue;
            }
        };
        if md.is_symlink() {
            out.skipped += 1;
            continue;
        }
        if !(c.recursive && md.is_dir()) {
            apply_one(sftp, &top, &md, true, c, &mut out).await;
            continue;
        }
        // (folder, its metadata, a picked one?, listed already?)
        let mut stack = vec![(top.clone(), md, true, false)];
        while let Some((dir, dmd, is_top, listed)) = stack.pop() {
            let first = PermChange::dir_first(c.perm_for(true, is_top));
            if listed {
                if !first {
                    apply_one(sftp, &dir, &dmd, is_top, c, &mut out).await;
                }
                continue;
            }
            if first {
                apply_one(sftp, &dir, &dmd, is_top, c, &mut out).await;
            }
            stack.push((dir.clone(), dmd, is_top, true));
            let rd = match sftp.read_dir(dir.as_str()).await {
                Ok(r) => r,
                Err(e) => {
                    out.fail(&dir, sftp_error(&e));
                    continue;
                }
            };
            for e in rd {
                out.visited += 1;
                if out.visited > MAX_TREE {
                    out.truncated = true;
                    break;
                }
                let full = rpath::join(&dir, &e.file_name().to_string());
                let m = e.metadata();
                if m.is_symlink() {
                    out.skipped += 1;
                } else if m.is_dir() {
                    stack.push((full, m, false, false));
                } else {
                    apply_one(sftp, &full, &m, false, c, &mut out).await;
                }
            }
            if out.truncated {
                break;
            }
        }
    }
    Ok(out.json())
}

/// `name`, else `name copy`, `name copy 2`, … : the first that doesn't exist in `dir`.
pub async fn free_name(sftp: &SftpSession, dir: &str, name: &str, is_dir: bool) -> Option<String> {
    let first = rpath::join(dir, name);
    if !sftp.try_exists(first.as_str()).await.unwrap_or(true) {
        return Some(first);
    }
    for n in 1..=50 {
        let c = rpath::join(dir, &copy_name_for(name, n, is_dir));
        if !sftp.try_exists(c.as_str()).await.unwrap_or(true) {
            return Some(c);
        }
    }
    None
}

/// `copy_name` for a file; a folder's copy is `name copy` / `name copy 2` (no extension split).
pub fn copy_name_for(name: &str, n: u32, is_dir: bool) -> String {
    if is_dir {
        let suffix = if n <= 1 { " copy".to_string() } else { format!(" copy {n}") };
        format!("{name}{suffix}")
    } else {
        copy_name(name, n)
    }
}

/// Whether `dir` is `src` or inside it (a folder can't be copied or moved into itself).
pub fn inside(dir: &str, src: &str) -> bool {
    let (d, s) = (rpath::normalize(dir), rpath::normalize(src));
    d == s || s == "/" || d.starts_with(&format!("{s}/"))
}

/// `md` = what is at `from`: the copy is open to nobody who couldn't read the original.
async fn copy_file(sftp: &SftpSession, from: &str, to: &str, md: &Metadata) -> Result<(), String> {
    let mut src = sftp.open(from).await.map_err(|e| sftp_error(&e))?;
    let (mut dst, _) = create_like(sftp, to, Some(md), false).await?;
    let copied = tokio::io::copy(&mut src, &mut dst).await;
    let _ = dst.shutdown().await;
    drop(dst);
    drop(src);
    if let Err(e) = copied {
        let _ = sftp.remove_file(to).await;
        return Err(format!("The copy failed ({e})."));
    }
    Ok(())
}

/// Copies `src` to the new path `dst` over SFTP itself (each byte through this machine):
/// folders, files and their modes; symlinks inside are left out (counted as skipped).
async fn copy_tree_sftp(sftp: &SftpSession, src: &str, dst: &str, md: &russh_sftp::client::fs::Metadata, out: &mut Outcome) -> Result<(), String> {
    if !md.is_dir() {
        return copy_file(sftp, src, dst, md).await;
    }
    let mut stack = vec![(src.to_string(), dst.to_string(), md.permissions)];
    while let Some((s, d, perm)) = stack.pop() {
        sftp.create_dir(d.as_str()).await.map_err(|e| sftp_error(&e))?;
        let rd = sftp.read_dir(s.as_str()).await.map_err(|e| sftp_error(&e))?;
        for e in rd {
            out.visited += 1;
            if out.visited > MAX_TREE {
                out.truncated = true;
                return Ok(());
            }
            let name = e.file_name().to_string();
            let (fs, fd) = (rpath::join(&s, &name), rpath::join(&d, &name));
            let m = e.metadata();
            if m.is_symlink() {
                out.skipped += 1;
            } else if m.is_dir() {
                stack.push((fs, fd, m.permissions));
            } else if let Err(err) = copy_file(sftp, &fs, &fd, &m).await {
                out.fail(&fs, err);
            }
        }
        if let Some(p) = perm {
            let _ = sftp.set_metadata(d.as_str(), russh_sftp::protocol::FileAttributes { permissions: Some(p & 0o7777), ..Default::default() }).await;
        }
    }
    Ok(())
}

/// Copies `paths` into `dir` (into their own folder too: then as `name copy`). With a
/// connection the server copies (`cp -a`: links, modes and owners kept, nothing passes through
/// this machine); where that doesn't run (no POSIX shell), over SFTP. {paths: [new], changed,
/// skipped, failed, failedCount, truncated}.
pub async fn copy(sftp: &SftpSession, handle: Option<&russh::client::Handle<super::transport::Client>>, paths: &[String], dir: &str) -> Result<Value, String> {
    let dir = rpath::normalize(dir);
    if paths.is_empty() {
        return Err("Nothing to copy.".into());
    }
    let mut out = Outcome::default();
    let mut made = Vec::new();
    for src in paths {
        let src = rpath::normalize(src);
        let md = match sftp.symlink_metadata(src.as_str()).await {
            Ok(m) => m,
            Err(e) => {
                out.fail(&src, sftp_error(&e));
                continue;
            }
        };
        let is_dir = md.is_dir() && !md.is_symlink();
        if is_dir && inside(&dir, &src) {
            out.fail(&src, "A folder can't be copied into itself.".into());
            continue;
        }
        let Some(target) = free_name(sftp, &dir, &rpath::base_name(&src), is_dir).await else {
            out.fail(&src, "There are too many copies already.".into());
            continue;
        };
        if let Some(h) = handle {
            let cmd = format!("cp -a -- {} {}", rpath::shell_quote(&src), rpath::shell_quote(&target));
            match super::transport::exec_status(h, &cmd, std::time::Duration::from_secs(600), 4096).await {
                Some((Some(0), _)) => {
                    out.changed += 1;
                    made.push(target);
                    continue;
                }
                // Still running on the server: no second copy beside it.
                None if sftp.try_exists(target.as_str()).await.unwrap_or(false) => {
                    out.fail(&src, "The copy is taking long and goes on on the server: refresh in a while.".into());
                    continue;
                }
                // cp ran and failed, or isn't there: what it left goes, then SFTP copies.
                _ => {
                    if sftp.try_exists(target.as_str()).await.unwrap_or(false) {
                        let _ = remove(sftp, &target, None, Some(&target)).await;
                    }
                }
            }
        }
        let before = out.failed_count;
        match copy_tree_sftp(sftp, &src, &target, &md, &mut out).await {
            Ok(()) => {
                if out.failed_count == before {
                    out.changed += 1;
                }
                made.push(target);
            }
            Err(e) => out.fail(&src, e),
        }
    }
    let mut v = out.json();
    v["paths"] = json!(made);
    Ok(v)
}

/// A folder download's plan: the local folders to make and the files to fetch, below `local`
/// for the remote folder `remote` (links and folders that can't be listed are left out), names
/// made safe for the local file system. (dirs, jobs, truncated).
pub async fn plan_download(sftp: &SftpSession, remote: &str, local: &std::path::Path) -> (Vec<std::path::PathBuf>, Vec<super::transfer::Job>, bool) {
    let mut dirs = Vec::new();
    let mut jobs = Vec::new();
    let mut seen = 0usize;
    let mut stack = vec![(rpath::normalize(remote), local.to_path_buf())];
    while let Some((r, l)) = stack.pop() {
        dirs.push(l.clone());
        let Ok(rd) = sftp.read_dir(r.as_str()).await else { continue };
        for e in rd {
            seen += 1;
            if seen > MAX_TREE {
                return (dirs, jobs, true);
            }
            let name = e.file_name().to_string();
            let m = e.metadata();
            let (rr, ll) = (rpath::join(&r, &name), l.join(rpath::local_file_name(&name)));
            if m.is_symlink() {
                continue;
            } else if m.is_dir() {
                stack.push((rr, ll));
            } else {
                jobs.push(super::transfer::Job { local: ll, remote: rr, size: m.size.unwrap_or(0) });
            }
        }
    }
    (dirs, jobs, false)
}

/// `path`, else `name (2).ext`, `name (3).ext`, …: the first that `exists` says is free.
pub fn unique_local(path: &std::path::Path, exists: impl Fn(&std::path::Path) -> bool) -> std::path::PathBuf {
    if !exists(path) {
        return path.to_path_buf();
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    for n in 2..1000 {
        let c = path.with_file_name(format!("{stem} ({n}){ext}"));
        if !exists(&c) {
            return c;
        }
    }
    path.with_file_name(format!("{stem} ({}){ext}", crate::base::broker_protocol::random_hex(3)))
}

/// `name:x:id:…` lines (`getent passwd` / `group`, or the files): [(name, id)] by name.
pub fn parse_id_db(text: &str) -> Vec<(String, u32)> {
    let mut v: Vec<(String, u32)> = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?.trim();
            f.next()?;
            let id = f.next()?.trim().parse::<u32>().ok()?;
            (!name.is_empty() && !name.starts_with('#') && !name.starts_with('+')).then(|| (name.to_string(), id))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// The marker between the parts of `owners_command`'s output.
const SPLIT: &str = "__ENVKIT_OWNERS__";

/// One command for the Permissions dialog: the login's uid, then the users and the groups.
pub fn owners_command() -> String {
    format!("id -u; echo {SPLIT}; (getent passwd 2>/dev/null || cat /etc/passwd) | head -n 5000; echo {SPLIT}; (getent group 2>/dev/null || cat /etc/group) | head -n 5000")
}

/// `owners_command`'s output: {uid, root, users: [{name, id}], groups: [{name, id}]}.
pub fn parse_owners(out: &str) -> Value {
    let parts: Vec<&str> = out.split(SPLIT).collect();
    let uid = parts.first().and_then(|s| s.trim().parse::<u32>().ok());
    let list = |i: usize| -> Vec<Value> { parts.get(i).map(|t| parse_id_db(t)).unwrap_or_default().into_iter().map(|(n, id)| json!({ "name": n, "id": id })).collect() };
    json!({ "uid": uid, "root": uid == Some(0), "users": list(1), "groups": list(2) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_group_gets_at_most_what_others_had() {
        assert_eq!(mode_for(0o100_640, true, true), 0o640);
        assert_eq!(mode_for(0o640, true, false), 0o600);
        assert_eq!(mode_for(0o664, true, false), 0o644);
        assert_eq!(mode_for(0o604, true, false), 0o604);
        assert_eq!(mode_for(0o6755, false, false), 0o755);
        assert_eq!(mode_for(0o6755, true, true), 0o6755);
    }

    #[test]
    fn who_a_new_owner_or_group_takes_access_from() {
        let who = |mode, old: (u32, u32), new: (u32, u32)| who_loses(mode, (Some(old.0), Some(old.1)), (Some(new.0), Some(new.1)));
        assert_eq!(who(0o640, (1000, 33), (1000, 1000)).unwrap(), "its group (group ID 33) could no longer read it");
        assert_eq!(who(0o660, (33, 1000), (1000, 1000)).unwrap(), "its owner (user ID 33) could no longer read or change it");
        assert_eq!(who(0o664, (33, 33), (1000, 1000)).unwrap(), "its owner (user ID 33) could no longer change it and its group (group ID 33) could no longer change it");
        assert_eq!(who(0o750, (1000, 33), (1000, 1000)).unwrap(), "its group (group ID 33) could no longer read it");
        for (mode, old, new) in [(0o640, (1000, 33), (1000, 33)), (0o644, (1000, 33), (1000, 1000)), (0o600, (1000, 33), (1000, 1000)), (0o640, (0, 33), (1000, 33)), (0o666, (33, 33), (1000, 1000))] {
            assert_eq!(who(mode, old, new), None, "{mode:o}");
        }
    }

    #[test]
    fn what_a_failed_write_can_have_left() {
        for (now, ours) in [("", true), ("new", true), ("new te", true), ("new text", true), ("ne\0\0text", true), ("old", false), ("new text!", false), ("text", false)] {
            assert_eq!(left_by_write(now.as_bytes(), b"new text"), ours, "{now:?}");
        }
    }

    #[test]
    fn archive_kinds_by_name() {
        assert_eq!(archive_kind("a.ZIP"), Some(ArchiveKind::Zip));
        for n in ["a.tar", "a.tar.gz", "a.tgz", "a.tar.xz", "a.tbz2"] {
            assert_eq!(archive_kind(n), Some(ArchiveKind::Tar), "{n}");
        }
        assert_eq!(archive_kind("access.log.gz"), Some(ArchiveKind::Gzip));
        assert_eq!(archive_kind("a.txt"), None);
    }

    #[test]
    fn archive_commands_quote_the_path() {
        let c = archive_list_command(ArchiveKind::Zip, "/srv/it's here.zip");
        assert_eq!(c, r"LC_ALL=C unzip -l '/srv/it'\''s here.zip' 2>&1");
        assert_eq!(archive_extract_command(ArchiveKind::Tar, "/srv/a.tgz", "/srv"), "LC_ALL=C tar -xkf '/srv/a.tgz' -C '/srv' 2>&1");
        assert!(archive_extract_command(ArchiveKind::Zip, "/srv/a.zip", "/srv").contains("unzip -n -q"));
    }

    #[test]
    fn parses_unzip_listing() {
        let out = "Archive:  /srv/site.zip
  Length      Date    Time    Name
---------  ---------- -----   ----
        0  2024-01-02 10:00   site/
     1234  2024-01-02 10:00   site/index.php
       12  2024-01-02 10:00   site/my file.txt
---------                     -------
     1246                     3 files
";
        let (e, cut) = parse_archive_list(ArchiveKind::Zip, out);
        assert!(!cut);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0]["name"], "site");
        assert_eq!(e[0]["dir"], true);
        assert_eq!(e[1]["size"], 1234);
        assert_eq!(e[2]["name"], "site/my file.txt");
    }

    #[test]
    fn parses_tar_listing_gnu_and_busybox() {
        let out = "drwxr-xr-x root/root         0 2024-01-02 10:00 app/
-rw-r--r-- www/www        42 2024-01-02 10:00 app/a b.txt
lrwxrwxrwx root/root         0 2024-01-02 10:00:01 app/link -> a b.txt
tar: warning
";
        let (e, _) = parse_archive_list(ArchiveKind::Tar, out);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0]["dir"], true);
        assert_eq!(e[1]["name"], "app/a b.txt");
        assert_eq!(e[1]["size"], 42);
        assert_eq!(e[2]["name"], "app/link");
    }

    #[test]
    fn parses_gzip_listing() {
        let out = "         compressed        uncompressed  ratio uncompressed_name
               120                 400  70.0% /var/log/access.log
";
        let (e, _) = parse_archive_list(ArchiveKind::Gzip, out);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0]["name"], "access.log");
        assert_eq!(e[0]["size"], 400);
    }

    #[test]
    fn missing_tool_is_named() {
        assert!(tool_missing(Some(127), ""));
        assert!(tool_missing(Some(1), "sh: unzip: not found"));
        assert!(!tool_missing(Some(0), "ok"));
    }

    #[test]
    fn text_or_binary() {
        assert_eq!(decode_text(b"<?php echo 1;\n").as_deref(), Some("<?php echo 1;\n"));
        assert_eq!(decode_text("caf\u{e9}".as_bytes()).as_deref(), Some("caf\u{e9}"));
        assert!(decode_text(b"\x89PNG\r\n\x1a\n\0\0").is_none());
        assert!(decode_text(&[0xff, 0xfe, 0x41]).is_none());
    }

    #[test]
    fn conflict_rules() {
        assert!(!changed_since(Some((Some(10), 5)), Some((Some(10), 5))));
        assert!(changed_since(Some((Some(11), 5)), Some((Some(10), 5))));
        assert!(changed_since(Some((Some(10), 6)), Some((Some(10), 5))));
        assert!(changed_since(None, Some((Some(10), 5))), "deleted on the server");
        assert!(changed_since(Some((Some(10), 5)), None), "a new file that appeared meanwhile");
        assert!(!changed_since(None, None));
    }

    #[test]
    fn temp_and_copy_names() {
        assert_eq!(temp_sibling("/srv/www/index.php", "ab12"), "/srv/www/.index.php.envkit-ab12.tmp");
        assert_eq!(temp_sibling("/a", "x"), "/.a.envkit-x.tmp");
        assert_eq!(copy_name("index.php", 1), "index copy.php");
        assert_eq!(copy_name("index.php", 3), "index copy 3.php");
        assert_eq!(copy_name(".env", 1), ".env copy");
        assert_eq!(copy_name("Makefile", 2), "Makefile copy 2");
    }

    #[test]
    fn perm_change_rules() {
        let c = PermChange::from_params(&json!({ "mode": 0o755 })).unwrap();
        assert_eq!(c.perm_for(true, true), Some(0o755));
        assert_eq!(c.perm_for(false, false), None, "not recursive: nothing inside changes");
        assert_eq!(c.owner_for(true, (Some(1), Some(2))), None);
        let r = PermChange::from_params(&json!({ "mode": 0o750, "recursive": true, "fileMode": 0o644, "dirMode": 0o755, "uid": 33 })).unwrap();
        assert_eq!(r.perm_for(true, true), Some(0o750), "the picked folder gets its own mode");
        assert_eq!(r.perm_for(true, false), Some(0o755));
        assert_eq!(r.perm_for(false, false), Some(0o644));
        assert_eq!(r.owner_for(false, (Some(0), Some(7))), Some((33, 7)), "the group that isn't changed is kept");
        assert_eq!(r.owner_for(true, (Some(0), None)), None, "SFTP sets both ids: an unknown one can't be filled");
        // Only the inner modes: a picked item takes its kind's.
        let inner = PermChange::from_params(&json!({ "recursive": true, "fileMode": 0o600 })).unwrap();
        assert_eq!(inner.perm_for(false, true), Some(0o600));
        assert_eq!(inner.perm_for(true, true), None);
        assert!(PermChange::from_params(&json!({})).is_err());
        assert!(PermChange::from_params(&json!({ "fileMode": 0o644 })).is_err(), "inner modes need recursive");
        assert!(PermChange::from_params(&json!({ "mode": 0o10000 })).is_err());
        assert!(PermChange::from_params(&json!({ "mode": "755" })).is_err());
        assert_eq!(PermChange::from_params(&json!({ "gid": 0 })).unwrap().gid, Some(0));
    }

    #[test]
    fn closing_folders_are_changed_last() {
        assert!(PermChange::dir_first(Some(0o755)));
        assert!(PermChange::dir_first(Some(0o700)));
        assert!(PermChange::dir_first(None));
        assert!(!PermChange::dir_first(Some(0o644)), "a folder losing x is changed after what is in it");
        assert!(!PermChange::dir_first(Some(0o311)));
    }

    #[test]
    fn copy_targets() {
        assert_eq!(copy_name_for("releases", 1, true), "releases copy");
        assert_eq!(copy_name_for("v1.2", 2, true), "v1.2 copy 2");
        assert_eq!(copy_name_for("app.js", 1, false), "app copy.js");
        assert!(inside("/srv/www", "/srv/www"));
        assert!(inside("/srv/www/a/b", "/srv/www"));
        assert!(!inside("/srv/www2", "/srv/www"));
        assert!(inside("/anything", "/"));
    }

    #[test]
    fn unique_local_names() {
        let taken = ["/d/a.txt", "/d/a (2).txt", "/d/dir"];
        let ex = |p: &std::path::Path| taken.iter().any(|t| std::path::Path::new(t) == p);
        assert_eq!(unique_local(std::path::Path::new("/d/b.txt"), ex), std::path::PathBuf::from("/d/b.txt"));
        assert_eq!(unique_local(std::path::Path::new("/d/a.txt"), ex), std::path::PathBuf::from("/d/a (3).txt"));
        assert_eq!(unique_local(std::path::Path::new("/d/dir"), ex), std::path::PathBuf::from("/d/dir (2)"));
    }

    #[test]
    fn owner_lists() {
        let out = format!("0\n{SPLIT}\nroot:x:0:0:root:/root:/bin/bash\nwww-data:x:33:33::/var/www:/usr/sbin/nologin\n# comment\nbroken\ndeploy:x:1000:1000::/home/deploy:/bin/bash\n{SPLIT}\nroot:x:0:\nwww-data:x:33:\n");
        let v = parse_owners(&out);
        assert_eq!(v["uid"], 0);
        assert_eq!(v["root"], true);
        assert_eq!(v["users"], json!([{ "name": "deploy", "id": 1000 }, { "name": "root", "id": 0 }, { "name": "www-data", "id": 33 }]));
        assert_eq!(v["groups"][1], json!({ "name": "www-data", "id": 33 }));
        let none = parse_owners("");
        assert_eq!(none["root"], false);
        assert_eq!(none["users"], json!([]));
        assert!(owners_command().starts_with("id -u;"));
    }
}
