//! A server over SFTP, on an open `SftpSession` (a Servers tab's, or one opened for the Files
//! page). Listing, folders, renames, deletes and copies go through the SFTP panel's own
//! functions in `ssh::files` (same guards: a link is never followed by a delete, a system
//! folder or home is never deleted here: `PROTECTED`); reads and writes are SFTP file handles.

use std::sync::Arc;

use async_trait::async_trait;
pub(crate) use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use serde_json::Value;
use tokio::io::AsyncSeekExt;

use super::{Below, Caps, Child, Children, Entry, Kind, Reader, RemoveOpts, Vfs, VfsError, WriteMode, Writer};
use crate::remote::ssh::{files, find, rpath, transport};

pub struct SftpVfs {
    sftp: Arc<SftpSession>,
    /// The connection, for a server-side `cp -a` (else copies stream over SFTP).
    handle: Option<Arc<russh::client::Handle<transport::Client>>>,
}

impl SftpVfs {
    pub fn new(sftp: Arc<SftpSession>) -> Self {
        Self { sftp, handle: None }
    }

    pub fn with_handle(sftp: Arc<SftpSession>, handle: Option<Arc<russh::client::Handle<transport::Client>>>) -> Self {
        Self { sftp, handle }
    }

    pub fn session(&self) -> &Arc<SftpSession> {
        &self.sftp
    }
}

/// An SFTP error by kind; the message is the SFTP panel's.
pub fn map_err(e: &SftpError) -> VfsError {
    let msg = files::sftp_error(e);
    match e {
        SftpError::Status(s) => match s.status_code {
            StatusCode::NoSuchFile => VfsError::NotFound(msg),
            StatusCode::PermissionDenied => VfsError::Denied(msg),
            StatusCode::OpUnsupported => VfsError::Unsupported(msg),
            StatusCode::NoConnection | StatusCode::ConnectionLost => VfsError::Network(msg),
            _ => VfsError::Other(msg),
        },
        // Timeouts, a closed channel, a broken connection.
        _ => VfsError::Network(msg),
    }
}

/// A message of an `ssh::files` function by kind (they answer in sentences).
fn from_msg(m: String) -> VfsError {
    match m.as_str() {
        "No such file or folder." => VfsError::NotFound(m),
        "Permission denied." | "PROTECTED" => VfsError::Denied(m),
        "The server doesn't support that." => VfsError::Unsupported(m),
        "The server didn't answer in time." => VfsError::Network(m),
        _ if m.contains("already exists") => VfsError::Exists(m),
        _ if m.starts_with("File transfer error") => VfsError::Network(m),
        _ => VfsError::Other(m),
    }
}

/// A message of a save by kind: it has the SFTP error in the middle. One that names the copy of
/// the old content is not tried again by itself: the file there may be half written.
fn from_save(m: String) -> VfsError {
    if m.contains(".envkit-old-") {
        VfsError::Other(m)
    } else if m.contains("File transfer error") || m.contains("didn't answer in time") {
        VfsError::Network(m)
    } else if m.starts_with("This login can't write") || m.contains("This login can't write to the file itself") {
        VfsError::Denied(m)
    } else {
        from_msg(m)
    }
}

fn kind_of(md: &russh_sftp::client::fs::Metadata) -> Kind {
    if md.is_symlink() {
        Kind::Link
    } else if md.is_dir() {
        Kind::Dir
    } else {
        Kind::File
    }
}

fn entry_from_md(path: &str, md: &russh_sftp::client::fs::Metadata) -> Entry {
    Entry {
        name: rpath::base_name(path),
        path: path.to_string(),
        kind: kind_of(md),
        size: if md.is_dir() { 0 } else { md.size.unwrap_or(0) },
        mtime: md.mtime.map(u64::from),
        perm: md.permissions.map(|p| p & 0o7777),
        uid: md.uid,
        gid: md.gid,
        owner: md.user.clone(),
        group: md.group.clone(),
        target: None,
    }
}

/// One entry of `files::list`'s answer.
fn entry_from_json(dir: &str, v: &Value) -> Option<Entry> {
    let name = v.get("name")?.as_str()?.to_string();
    let kind = match v.get("kind")?.as_str()? {
        "dir" => Kind::Dir,
        "link" => Kind::Link,
        _ => Kind::File,
    };
    let u32_of = |k: &str| v.get(k).and_then(Value::as_u64).map(|n| n as u32);
    let str_of = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Entry {
        path: rpath::join(dir, &name),
        name,
        kind,
        size: if kind == Kind::Dir { 0 } else { v.get("size").and_then(Value::as_u64).unwrap_or(0) },
        mtime: v.get("mtime").and_then(Value::as_u64),
        perm: u32_of("perm"),
        uid: u32_of("uid"),
        gid: u32_of("gid"),
        owner: str_of("owner"),
        group: str_of("group"),
        target: str_of("target"),
    })
}

#[async_trait]
impl Vfs for SftpVfs {
    fn caps(&self) -> Caps {
        Caps {
            chmod: true,
            owners: true,
            rename_dir: true,
            resume_up: true,
            resume_down: true,
            server_copy: true,
            mtime_set: true,
            checksum: false,
            empty_dirs: true,
            trash: false,
            atomic_put: false,
        }
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>, VfsError> {
        let v = files::list(&self.sftp, path).await.map_err(from_msg)?;
        let dir = v.get("path").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| rpath::normalize(path));
        Ok(v.get("entries").and_then(Value::as_array).map(|a| a.iter().filter_map(|e| entry_from_json(&dir, e)).collect()).unwrap_or_default())
    }

    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        let rd = self.sftp.read_dir(path).await.map_err(|e| map_err(&e))?;
        let mut out = Children::default();
        for e in rd {
            let md = e.metadata();
            // No mode: the server didn't say what it is, so it may be a folder.
            out.unknown += usize::from(md.permissions.is_none());
            out.names.push(Child { name: e.file_name().to_string(), kind: kind_of(&md), id: None });
        }
        Ok(out)
    }

    async fn below(&self, path: &str) -> Option<tokio::sync::mpsc::Receiver<Below>> {
        find::below(self.handle.clone()?, path).await
    }

    async fn stat(&self, path: &str) -> Result<Entry, VfsError> {
        let path = rpath::normalize(path);
        match self.sftp.metadata(path.as_str()).await {
            Ok(md) => Ok(entry_from_md(&path, &md)),
            Err(e) => match self.sftp.symlink_metadata(path.as_str()).await {
                // A link whose target is gone.
                Ok(md) if md.is_symlink() => Ok(entry_from_md(&path, &md)),
                _ => Err(map_err(&e)),
            },
        }
    }

    async fn mkdir(&self, path: &str) -> Result<(), VfsError> {
        let path = rpath::normalize(path);
        let dir = rpath::parent(&path).unwrap_or_else(|| "/".into());
        match files::mkdir(&self.sftp, &dir, &rpath::base_name(&path)).await {
            Ok(_) => Ok(()),
            // SFTP v3 has no "exists" status: a refused mkdir over something is that.
            Err(m) => match self.exists(&path).await {
                Ok(true) => Err(VfsError::Exists("Something with that name already exists there.".into())),
                _ => Err(from_msg(m)),
            },
        }
    }

    async fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), VfsError> {
        if !overwrite {
            return files::rename(&self.sftp, from, to).await.map(|_| ()).map_err(from_msg);
        }
        let (from, to) = (rpath::normalize(from), rpath::normalize(to));
        // OpenSSH's posix-rename replaces in one step; else the old one goes first.
        if let Ok(true) = self.sftp.posix_rename(from.as_str(), to.as_str()).await {
            return Ok(());
        }
        if self.exists(&to).await? {
            self.sftp.remove_file(to.as_str()).await.map_err(|e| map_err(&e))?;
        }
        self.sftp.rename(from.as_str(), to.as_str()).await.map_err(|e| map_err(&e))
    }

    async fn remove(&self, path: &str, opts: RemoveOpts) -> Result<u64, VfsError> {
        let path = rpath::normalize(path);
        if !opts.recursive {
            let md = self.sftp.symlink_metadata(path.as_str()).await.map_err(|e| map_err(&e))?;
            if md.is_dir() && !md.is_symlink() {
                self.sftp.remove_dir(path.as_str()).await.map_err(|e| map_err(&e))?;
                return Ok(1);
            }
        }
        let v = files::remove(&self.sftp, &path, None, None).await.map_err(from_msg)?;
        Ok(v.get("removed").and_then(Value::as_u64).unwrap_or(1))
    }

    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, VfsError> {
        let mut f = self.sftp.open(rpath::normalize(path).as_str()).await.map_err(|e| map_err(&e))?;
        if offset > 0 {
            f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| VfsError::Network(format!("File transfer error ({e}).")))?;
        }
        Ok(Box::new(f))
    }

    async fn open_write(&self, path: &str, mode: WriteMode) -> Result<Writer, VfsError> {
        let path = rpath::normalize(path);
        let flags = match mode {
            WriteMode::CreateNew => OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            WriteMode::Overwrite => OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            WriteMode::Resume(_) => OpenFlags::CREATE | OpenFlags::WRITE,
        };
        if let WriteMode::Resume(offset) = mode {
            let len = self.sftp.metadata(path.as_str()).await.ok().and_then(|m| m.size).unwrap_or(0);
            if len < offset {
                return Err(VfsError::Other("The partial file is shorter than expected.".into()));
            }
            if len > offset {
                let attrs = FileAttributes { size: Some(offset), ..Default::default() };
                self.sftp.set_metadata(path.as_str(), attrs).await.map_err(|e| map_err(&e))?;
            }
        }
        let mut f = match self.sftp.open_with_flags(path.as_str(), flags).await {
            Ok(f) => f,
            Err(e) if mode == WriteMode::CreateNew && matches!(&e, SftpError::Status(s) if s.status_code == StatusCode::Failure) && self.exists(&path).await.unwrap_or(false) => {
                return Err(VfsError::Exists("Something with that name already exists there.".into()));
            }
            Err(e) => return Err(map_err(&e)),
        };
        if let WriteMode::Resume(offset) = mode {
            f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| VfsError::Network(format!("File transfer error ({e}).")))?;
        }
        Ok(Box::new(f))
    }

    async fn upload_target(&self, path: &str) -> Result<String, VfsError> {
        files::replace_target(&self.sftp, path).await.map_err(from_save)
    }

    async fn open_upload(&self, part: &str, path: &str) -> Result<Writer, VfsError> {
        match files::open_upload(&self.sftp, part, path).await.map_err(from_save)? {
            Some(f) => Ok(Box::new(f)),
            None => self.open_write(part, WriteMode::Overwrite).await,
        }
    }

    async fn finish_upload(&self, part: &str, path: &str) -> Result<(), VfsError> {
        files::finish_upload(&self.sftp, part, path).await.map_err(from_save)
    }

    async fn set_perms(&self, path: &str, mode: u32) -> Result<(), VfsError> {
        let attrs = FileAttributes { permissions: Some(mode & 0o7777), ..Default::default() };
        self.sftp.set_metadata(rpath::normalize(path).as_str(), attrs).await.map_err(|e| map_err(&e))
    }

    async fn set_mtime(&self, path: &str, mtime: u64) -> Result<(), VfsError> {
        let t = u32::try_from(mtime).map_err(|_| VfsError::unsupported())?;
        let attrs = FileAttributes { atime: Some(t), mtime: Some(t), ..Default::default() };
        self.sftp.set_metadata(rpath::normalize(path).as_str(), attrs).await.map_err(|e| map_err(&e))
    }

    /// Through the SFTP panel's copy (`cp -a` with a connection, else over SFTP), which picks
    /// a free name in the target folder: here that name must be `to`.
    async fn copy_within(&self, from: &str, to: &str) -> Result<(), VfsError> {
        let (from, to) = (rpath::normalize(from), rpath::normalize(to));
        if rpath::base_name(&from) != rpath::base_name(&to) {
            return Err(VfsError::Unsupported("A copy on the server keeps the name.".into()));
        }
        if self.exists(&to).await? {
            return Err(VfsError::Exists("Something with that name already exists there.".into()));
        }
        let dir = rpath::parent(&to).unwrap_or_else(|| "/".into());
        let v = files::copy(&self.sftp, self.handle.as_deref(), std::slice::from_ref(&from), &dir).await.map_err(from_msg)?;
        let made = v.get("paths").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).map(str::to_string);
        match made {
            Some(p) if p == to => Ok(()),
            _ => Err(VfsError::Other(v.get("failed").map(|f| f.to_string()).unwrap_or_else(|| "The copy failed.".into()))),
        }
    }

    async fn exists(&self, path: &str) -> Result<bool, VfsError> {
        match self.sftp.symlink_metadata(rpath::normalize(path).as_str()).await {
            Ok(_) => Ok(true),
            Err(e) => match map_err(&e) {
                VfsError::NotFound(_) => Ok(false),
                other => Err(other),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_messages_map_to_kinds() {
        assert!(matches!(from_msg("No such file or folder.".into()), VfsError::NotFound(_)));
        assert!(matches!(from_msg("PROTECTED".into()), VfsError::Denied(_)));
        assert!(matches!(from_msg("Something with that name already exists there.".into()), VfsError::Exists(_)));
        assert!(matches!(from_msg("File transfer error (channel closed).".into()), VfsError::Network(_)));
        assert!(matches!(from_msg("That name can't be used.".into()), VfsError::Other(_)));
        assert!(map_err(&SftpError::Timeout).retryable());
        assert!(map_err(&SftpError::IO("broken pipe".into())).retryable());
    }

    #[test]
    fn a_save_that_lost_its_connection_is_tried_again_unless_the_file_may_be_half_written() {
        assert!(from_save("Couldn't check whether /srv/f is there already (The server didn't answer in time). Nothing was saved.".into()).retryable());
        assert!(from_save("The connection failed while /srv/f was being replaced (File transfer error (closed)): it has either its old or its new content.".into()).retryable());
        assert!(!from_save("/srv/f could not be saved (File transfer error (closed)), and its old content could not be put back (x). The old content is kept on the server as /srv/.f.envkit-old-1a2b.tmp.".into()).retryable());
        assert_eq!(from_save("This login can't write to the folder /srv, so EnvKit can't save f safely".into()).code(), "DENIED");
        assert_eq!(from_save("Permission denied.".into()).code(), "DENIED");
    }

    #[test]
    fn list_json_becomes_entries() {
        let v = serde_json::json!({ "name": "a b.txt", "kind": "file", "size": 3, "mtime": 1700000000, "perm": 420, "uid": 0, "gid": 0, "owner": "root", "group": null });
        let e = entry_from_json("/srv", &v).unwrap();
        assert_eq!(e.path, "/srv/a b.txt");
        assert_eq!((e.kind, e.size, e.mtime, e.perm), (Kind::File, 3, Some(1_700_000_000), Some(0o644)));
        assert_eq!(e.owner.as_deref(), Some("root"));
        assert_eq!(e.group, None);
    }
}
