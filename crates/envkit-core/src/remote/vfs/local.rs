//! This machine's disk. Paths are native absolute paths. A delete goes to the OS trash (the
//! Recycle Bin, the macOS Trash, the freedesktop trash) unless it is `permanent` (Shift+Del);
//! links are never followed by a delete or a copy.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::io::AsyncSeekExt;

use super::{Caps, Child, Children, Entry, Kind, Reader, RemoveOpts, Vfs, VfsError, WriteMode, Writer};

#[derive(Debug, Clone, Copy, Default)]
pub struct LocalVfs;

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string_lossy().to_string())
}

fn secs(t: std::io::Result<SystemTime>) -> Option<u64> {
    t.ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn entry(path: &Path, md: &std::fs::Metadata, link: bool) -> Entry {
    let kind = if link {
        Kind::Link
    } else if md.is_dir() {
        Kind::Dir
    } else {
        Kind::File
    };
    #[cfg(unix)]
    let (perm, uid, gid) = {
        use std::os::unix::fs::MetadataExt as _;
        (Some(md.mode() & 0o7777), Some(md.uid()), Some(md.gid()))
    };
    #[cfg(not(unix))]
    let (perm, uid, gid) = (None, None, None);
    Entry {
        name: name_of(path),
        path: path.to_string_lossy().to_string(),
        kind,
        size: if md.is_dir() { 0 } else { md.len() },
        mtime: secs(md.modified()),
        perm,
        uid,
        gid,
        owner: None,
        group: None,
        target: None,
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, VfsError> + Send + 'static) -> Result<T, VfsError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| VfsError::Other(format!("The file task stopped ({e}).")))?
}

/// Entries below a folder and the folder itself (links counted, never entered).
fn count_tree(p: &Path) -> u64 {
    let mut n = 1;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            n += 1;
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
        }
    }
    n
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), VfsError> {
    let md = std::fs::symlink_metadata(from).map_err(|e| VfsError::io(&e, &name_of(from)))?;
    if !md.is_dir() {
        std::fs::copy(from, to).map_err(|e| VfsError::io(&e, &name_of(to)))?;
        return Ok(());
    }
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((s, d)) = stack.pop() {
        std::fs::create_dir(&d).map_err(|e| VfsError::io(&e, &name_of(&d)))?;
        for e in std::fs::read_dir(&s).map_err(|e| VfsError::io(&e, &name_of(&s)))?.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let target = d.join(e.file_name());
            if t.is_symlink() {
                continue;
            } else if t.is_dir() {
                stack.push((e.path(), target));
            } else {
                std::fs::copy(e.path(), &target).map_err(|err| VfsError::io(&err, &name_of(&target)))?;
            }
        }
    }
    Ok(())
}

#[async_trait]
impl Vfs for LocalVfs {
    fn caps(&self) -> Caps {
        Caps {
            chmod: cfg!(unix),
            owners: cfg!(unix),
            rename_dir: true,
            resume_up: true,
            resume_down: true,
            server_copy: true,
            mtime_set: true,
            checksum: false,
            empty_dirs: true,
            trash: true,
            atomic_put: false,
        }
    }

    fn join(&self, dir: &str, name: &str) -> String {
        Path::new(dir).join(name).to_string_lossy().to_string()
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>, VfsError> {
        let mut rd = tokio::fs::read_dir(path).await.map_err(|e| VfsError::io(&e, &name_of(Path::new(path))))?;
        let mut out = Vec::new();
        while let Some(e) = rd.next_entry().await.map_err(|e| VfsError::io(&e, path))? {
            let p = e.path();
            let Ok(lmd) = tokio::fs::symlink_metadata(&p).await else { continue };
            let link = lmd.file_type().is_symlink();
            let mut en = entry(&p, &lmd, link);
            if link {
                en.target = tokio::fs::read_link(&p).await.ok().map(|t| t.to_string_lossy().to_string());
            }
            out.push(en);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        let path = PathBuf::from(path);
        blocking(move || {
            let mut out = Children::default();
            for e in std::fs::read_dir(&path).map_err(|e| VfsError::io(&e, &name_of(&path)))? {
                let e = e.map_err(|e| VfsError::io(&e, &name_of(&path)))?;
                let kind = match e.file_type() {
                    Ok(t) if t.is_symlink() => Kind::Link,
                    Ok(t) if t.is_dir() => Kind::Dir,
                    Ok(_) => Kind::File,
                    // Deleted meanwhile.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        out.unknown += 1;
                        Kind::File
                    }
                };
                out.names.push(Child { name: e.file_name().to_string_lossy().to_string(), kind, id: None });
            }
            out.names.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(out)
        })
        .await
    }

    async fn stat(&self, path: &str) -> Result<Entry, VfsError> {
        let p = Path::new(path);
        match tokio::fs::metadata(p).await {
            Ok(md) => Ok(entry(p, &md, false)),
            // A link whose target is gone is still there.
            Err(e) => match tokio::fs::symlink_metadata(p).await {
                Ok(lmd) if lmd.file_type().is_symlink() => Ok(entry(p, &lmd, true)),
                _ => Err(VfsError::io(&e, &name_of(p))),
            },
        }
    }

    async fn mkdir(&self, path: &str) -> Result<(), VfsError> {
        tokio::fs::create_dir(path).await.map_err(|e| VfsError::io(&e, &name_of(Path::new(path))))
    }

    async fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), VfsError> {
        if !overwrite && tokio::fs::symlink_metadata(to).await.is_ok() {
            return Err(VfsError::Exists("Something with that name already exists there.".into()));
        }
        tokio::fs::rename(from, to).await.map_err(|e| VfsError::io(&e, &name_of(Path::new(from))))
    }

    async fn remove(&self, path: &str, opts: RemoveOpts) -> Result<u64, VfsError> {
        let p = PathBuf::from(path);
        let md = tokio::fs::symlink_metadata(&p).await.map_err(|e| VfsError::io(&e, &name_of(&p)))?;
        let is_dir = md.is_dir() && !md.file_type().is_symlink();
        if is_dir && !opts.recursive {
            // Only an empty folder goes without `recursive`.
            if std::fs::read_dir(&p).map_err(|e| VfsError::io(&e, &name_of(&p)))?.next().is_some() {
                return Err(VfsError::Other(format!("{}: the folder isn't empty.", name_of(&p))));
            }
        }
        blocking(move || {
            let n = if is_dir { count_tree(&p) } else { 1 };
            if !opts.permanent {
                trash::delete(&p).map_err(|e| VfsError::Other(format!("{} couldn't go to the trash ({e}).", name_of(&p))))?;
                return Ok(n);
            }
            let r = if md.file_type().is_symlink() {
                // A Windows folder link (or junction) goes with remove_dir.
                std::fs::remove_file(&p).or_else(|_| std::fs::remove_dir(&p))
            } else if is_dir {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
            r.map_err(|e| VfsError::io(&e, &name_of(&p)))?;
            Ok(n)
        })
        .await
    }

    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, VfsError> {
        let mut f = tokio::fs::File::open(path).await.map_err(|e| VfsError::io(&e, &name_of(Path::new(path))))?;
        if offset > 0 {
            f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| VfsError::io(&e, path))?;
        }
        Ok(Box::new(f))
    }

    async fn open_write(&self, path: &str, mode: WriteMode) -> Result<Writer, VfsError> {
        let what = name_of(Path::new(path));
        let mut o = tokio::fs::OpenOptions::new();
        o.write(true);
        match mode {
            WriteMode::CreateNew => o.create_new(true),
            WriteMode::Overwrite => o.create(true).truncate(true),
            WriteMode::Resume(_) => o.create(true),
        };
        let mut f = o.open(path).await.map_err(|e| VfsError::io(&e, &what))?;
        if let WriteMode::Resume(offset) = mode {
            let len = f.metadata().await.map_err(|e| VfsError::io(&e, &what))?.len();
            if len < offset {
                return Err(VfsError::Other(format!("{what}: the partial file is shorter than expected.")));
            }
            f.set_len(offset).await.map_err(|e| VfsError::io(&e, &what))?;
            f.seek(std::io::SeekFrom::Start(offset)).await.map_err(|e| VfsError::io(&e, &what))?;
        }
        Ok(Box::new(f))
    }

    async fn set_perms(&self, path: &str, mode: u32) -> Result<(), VfsError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777)).await.map_err(|e| VfsError::io(&e, &name_of(Path::new(path))))
        }
        #[cfg(not(unix))]
        {
            let _ = (path, mode);
            Err(VfsError::unsupported())
        }
    }

    async fn set_mtime(&self, path: &str, mtime: u64) -> Result<(), VfsError> {
        let p = PathBuf::from(path);
        blocking(move || {
            let f = std::fs::File::options().write(true).open(&p).map_err(|e| VfsError::io(&e, &name_of(&p)))?;
            f.set_modified(UNIX_EPOCH + Duration::from_secs(mtime)).map_err(|e| VfsError::io(&e, &name_of(&p)))
        })
        .await
    }

    async fn copy_within(&self, from: &str, to: &str) -> Result<(), VfsError> {
        if tokio::fs::symlink_metadata(to).await.is_ok() {
            return Err(VfsError::Exists("Something with that name already exists there.".into()));
        }
        let (from, to) = (PathBuf::from(from), PathBuf::from(to));
        blocking(move || copy_tree(&from, &to)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_backend_passes_the_conformance_suite() {
        let d = tempfile::tempdir().unwrap();
        super::super::conformance::run(&LocalVfs, &d.path().to_string_lossy()).await;
    }

    #[tokio::test]
    async fn a_delete_never_follows_a_link() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("keep");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("x.txt"), "x").unwrap();
        let link = d.path().join("link");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, &link).is_ok();
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&target, &link).is_ok();
        if !made {
            return; // No symlink privilege (Windows without Developer Mode).
        }
        let n = LocalVfs.remove(&link.to_string_lossy(), RemoveOpts { recursive: true, permanent: true }).await.unwrap();
        assert_eq!(n, 1);
        assert!(target.join("x.txt").exists());
        assert!(std::fs::symlink_metadata(&link).is_err());
    }

    #[tokio::test]
    async fn resume_cuts_what_is_past_the_offset() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.bin");
        std::fs::write(&f, "hello world").unwrap();
        let p = f.to_string_lossy().to_string();
        let mut w = LocalVfs.open_write(&p, WriteMode::Resume(5)).await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut w, b"!").await.unwrap();
        tokio::io::AsyncWriteExt::shutdown(&mut w).await.unwrap();
        drop(w);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello!");
        assert!(matches!(LocalVfs.open_write(&p, WriteMode::Resume(50)).await, Err(VfsError::Other(_))));
    }

    /// Moves a file into the real trash of the user running the tests: run by hand.
    #[tokio::test]
    #[ignore]
    async fn delete_goes_to_the_trash() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("envkit-trash-test.txt");
        std::fs::write(&f, "bye").unwrap();
        assert_eq!(LocalVfs.remove(&f.to_string_lossy(), RemoveOpts::default()).await.unwrap(), 1);
        assert!(!f.exists());
    }
}
