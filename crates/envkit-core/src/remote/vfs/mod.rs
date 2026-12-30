//! One file-system interface for the Files page and the transfer queue: the local disk, a
//! server over SFTP, and later FTP/FTPS and S3-compatible storage. A backend says what it can do
//! in `Caps`; anything it can't answers `VfsError::Unsupported`.
//!
//! Paths are the backend's own: native absolute paths for `local`, POSIX paths for SFTP. Join
//! them with `Vfs::join`, never by hand.
//!
//! Privacy (for the ops that come with the Files page): every `files.*` / `xfer.*` op is
//! window-only and private like `ssh.*` (ssh/mod.rs `window_only` / `private_op`); paths and
//! errors name the user's servers, so they never reach logs or telemetry.

pub mod conformance;
pub mod ftp;
pub mod s3;
pub mod local;
pub mod ops;
pub mod search;
pub mod sftp;
pub mod storage_conn;
pub mod store;
pub mod transfer;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

/// What a backend can do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Caps {
    /// `set_perms` changes a POSIX mode.
    pub chmod: bool,
    /// Entries carry owner and group.
    pub owners: bool,
    /// A folder can be renamed in one step (S3 prefixes can't).
    pub rename_dir: bool,
    /// `open_write(Resume)` continues a partial upload to this backend.
    pub resume_up: bool,
    /// `open_read(offset)` starts in the middle of a file.
    pub resume_down: bool,
    /// `copy_within` copies on the backend itself.
    pub server_copy: bool,
    /// `set_mtime` works.
    pub mtime_set: bool,
    /// The backend can give a checksum of a file.
    pub checksum: bool,
    /// Empty folders exist on their own (S3 prefixes don't).
    pub empty_dirs: bool,
    /// `remove` without `permanent` moves to the OS trash / Recycle Bin.
    pub trash: bool,
    /// A write shows only once complete (S3): the queue writes the file itself, no `.part`, and
    /// an unfinished write is found with `partial`.
    pub atomic_put: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "code", content = "message")]
pub enum VfsError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Denied(String),
    #[error("{0}")]
    Exists(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Auth(String),
    /// The connection failed or timed out: worth trying again.
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Other(String),
}

impl VfsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "NOT_FOUND",
            Self::Denied(_) => "DENIED",
            Self::Exists(_) => "EXISTS",
            Self::Unsupported(_) => "UNSUPPORTED",
            Self::Auth(_) => "AUTH",
            Self::Network(_) => "NETWORK",
            Self::Other(_) => "FAILED",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::NotFound(m) | Self::Denied(m) | Self::Exists(m) | Self::Unsupported(m) | Self::Auth(m) | Self::Network(m) | Self::Other(m) => m,
        }
    }

    /// Whether the transfer queue tries again by itself.
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Network(_))
    }

    pub fn unsupported() -> Self {
        Self::Unsupported("This storage doesn't support that.".into())
    }

    /// A local I/O error (`what` names the thing for the message).
    pub fn io(e: &std::io::Error, what: &str) -> Self {
        use std::io::ErrorKind as K;
        match e.kind() {
            K::NotFound => Self::NotFound(format!("{what}: no such file or folder.")),
            K::PermissionDenied => Self::Denied(format!("{what}: permission denied.")),
            K::AlreadyExists => Self::Exists(format!("{what}: something with that name already exists.")),
            K::TimedOut | K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::NotConnected | K::UnexpectedEof => Self::Network(format!("{what}: {e}.")),
            _ => Self::Other(format!("{what}: {e}.")),
        }
    }

    /// A read or write that failed in the middle of a copy. An SFTP file's stream errors are plain
    /// `io::Error`s of kind `Other` wrapping russh-sftp's error: a closed session or request
    /// channel ("sender dropped", "session closed") is the connection going away, worth trying
    /// again (1.0.12-test.1: an upload failed at once with "big.bin: sender dropped.").
    pub fn stream(e: &std::io::Error, what: &str) -> Self {
        if let Some(se) = e.get_ref().and_then(|i| i.downcast_ref::<sftp::SftpError>()) {
            return match se {
                sftp::SftpError::Status(_) => {
                    let m = sftp::map_err(se);
                    match m {
                        Self::Network(_) => Self::network_dropped(what),
                        other => other,
                    }
                }
                _ => Self::network_dropped(what),
            };
        }
        match Self::io(e, what) {
            Self::Network(_) => Self::network_dropped(what),
            other => other,
        }
    }

    /// The words for a connection that went away during a copy.
    pub fn network_dropped(what: &str) -> Self {
        Self::Network(format!("{what}: the connection to the server dropped."))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Dir,
    Link,
}

/// One entry of a folder (or a `stat`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: Option<u64>,
    /// The lower 12 bits of a POSIX mode.
    pub perm: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    /// Where a link points (when known).
    pub target: Option<String>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }
}

/// One entry of a folder as a search needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    pub name: String,
    pub kind: Kind,
    /// The same for two paths of one folder, where the backend says so.
    pub id: Option<String>,
}

/// What `Vfs::children` answers.
#[derive(Debug, Default)]
pub struct Children {
    pub names: Vec<Child>,
    /// Entries that could not be looked at: they may be folders.
    pub unknown: usize,
    /// The folder has more names than the backend lists.
    pub cut: bool,
}

impl From<Vec<Child>> for Children {
    fn from(names: Vec<Child>) -> Self {
        Self { names, ..Self::default() }
    }
}

/// What `Vfs::below` sends.
#[derive(Debug)]
pub enum Below {
    /// Paths relative to the folder asked about, with `/`, and whether each is a folder or a
    /// link to one.
    Names(Vec<(String, Kind, bool)>),
    /// Folders that could not be read.
    Unreadable(usize),
    /// Everything was sent. A stream that stops without this was cut off.
    End,
}

/// How `open_write` treats an existing file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WriteMode {
    /// Fails with `Exists` when there is one.
    CreateNew,
    /// Truncates it (or makes a new one).
    Overwrite,
    /// Keeps its first `offset` bytes (cutting anything after) and writes from there.
    Resume(u64),
}

/// Options of `remove`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoveOpts {
    /// A folder goes with everything in it (else only an empty one).
    pub recursive: bool,
    /// Skips the trash where the backend has one (Shift+Del).
    pub permanent: bool,
}

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
/// Finish a write with `shutdown()`: until then the data may not all be on the backend.
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[async_trait]
pub trait Vfs: Send + Sync {
    fn caps(&self) -> Caps;

    /// `name` inside the folder `dir`, in this backend's path style.
    fn join(&self, dir: &str, name: &str) -> String {
        crate::remote::ssh::rpath::join(dir, name)
    }

    /// A folder's entries (`.` and `..` left out).
    async fn list(&self, path: &str) -> Result<Vec<Entry>, VfsError>;

    /// The names in a folder, for a search: `list` without what only a list shows.
    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        Ok(self.list(path).await?.into_iter().map(|e| Child { name: e.name, kind: e.kind, id: None }).collect::<Vec<_>>().into())
    }

    /// Every name two or more levels below `path` in one stream, where the backend has a fast way
    /// (links not followed). None: a search lists folder by folder. Dropping the receiver ends it.
    async fn below(&self, _path: &str) -> Option<tokio::sync::mpsc::Receiver<Below>> {
        None
    }

    /// How many folders a search lists at the same time.
    fn listings_at_once(&self) -> usize {
        4
    }

    /// The entry at `path` (a link followed).
    async fn stat(&self, path: &str) -> Result<Entry, VfsError>;

    /// Makes the folder `path` (its parent must exist); `Exists` when there is something there.
    async fn mkdir(&self, path: &str) -> Result<(), VfsError>;

    /// Renames or moves; with `overwrite` false, `Exists` when `to` is taken.
    async fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), VfsError>;

    /// Deletes a file, a link (never what it points to) or a folder; how many entries went.
    async fn remove(&self, path: &str, opts: RemoveOpts) -> Result<u64, VfsError>;

    /// Reads a file from `offset` (0 = the start).
    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, VfsError>;

    async fn open_write(&self, path: &str, mode: WriteMode) -> Result<Writer, VfsError>;

    /// The path a write over `path` goes to (a link's target, where the link is to stay one).
    async fn upload_target(&self, path: &str) -> Result<String, VfsError> {
        Ok(path.to_string())
    }

    /// The file `part` for an upload that is to replace `path` once complete, new and empty: open
    /// to nobody `path` isn't open to.
    async fn open_upload(&self, part: &str, _path: &str) -> Result<Writer, VfsError> {
        self.open_write(part, WriteMode::Overwrite).await
    }

    /// Puts the complete `part` in the place of `path`, with the access of what is there.
    async fn finish_upload(&self, part: &str, path: &str) -> Result<(), VfsError> {
        self.rename(part, path, true).await
    }

    /// Sets a POSIX mode (lower 12 bits).
    async fn set_perms(&self, _path: &str, _mode: u32) -> Result<(), VfsError> {
        Err(VfsError::unsupported())
    }

    /// Sets the modification time (seconds since the epoch).
    async fn set_mtime(&self, _path: &str, _mtime: u64) -> Result<(), VfsError> {
        Err(VfsError::unsupported())
    }

    /// Copies `from` to the free path `to` on the backend itself.
    async fn copy_within(&self, _from: &str, _to: &str) -> Result<(), VfsError> {
        Err(VfsError::unsupported())
    }

    /// How much of an unfinished write of `path` a Resume write continues after (`atomic_put`
    /// backends; None: nothing to resume).
    async fn partial(&self, _path: &str) -> Result<Option<u64>, VfsError> {
        Ok(None)
    }

    /// Drops an unfinished write of `path` (`atomic_put` backends).
    async fn drop_partial(&self, _path: &str) -> Result<(), VfsError> {
        Ok(())
    }

    /// Whether something is at `path` (a failed check is an error, never "no").
    async fn exists(&self, path: &str) -> Result<bool, VfsError> {
        match self.stat(path).await {
            Ok(_) => Ok(true),
            Err(VfsError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::VfsError;
    use russh_sftp::client::error::Error as SftpError;
    use russh_sftp::protocol::{Status, StatusCode};
    use std::io::{Error, ErrorKind};

    #[test]
    fn a_closed_sftp_stream_is_a_network_error_in_words() {
        // What russh-sftp's File gives back when the connection went away mid-copy.
        for inner in [SftpError::UnexpectedBehavior("sender dropped".into()), SftpError::UnexpectedBehavior("session closed".into()), SftpError::Timeout] {
            let e = VfsError::stream(&Error::other(inner), "big.bin");
            assert!(e.retryable(), "{e:?}");
            assert_eq!(e.message(), "big.bin: the connection to the server dropped.");
        }
        // A server's refusal is not retried.
        let st = Status { id: 1, status_code: StatusCode::PermissionDenied, error_message: "denied".into(), language_tag: "en".into() };
        assert_eq!(VfsError::stream(&Error::other(SftpError::Status(st)), "big.bin").code(), "DENIED");
        let st = Status { id: 1, status_code: StatusCode::Failure, error_message: "quota".into(), language_tag: "en".into() };
        assert!(!VfsError::stream(&Error::other(SftpError::Status(st)), "big.bin").retryable());
        // Local disk errors keep their kind; a reset local socket is a network error.
        assert_eq!(VfsError::stream(&Error::from(ErrorKind::PermissionDenied), "a").code(), "DENIED");
        assert!(VfsError::stream(&Error::from(ErrorKind::ConnectionReset), "a").retryable());
        assert!(!VfsError::stream(&Error::other("disk full"), "a").retryable());
    }
}
