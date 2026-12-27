//! What every backend must do the same way: run by each backend's tests (`local` here, SFTP in
//! envkitd's files_vfs_e2e against the in-test SSH server). Panics on the first difference.
//! `root` is an empty folder the suite may fill.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{Kind, RemoveOpts, Vfs, VfsError, WriteMode};

const PERMANENT: RemoveOpts = RemoveOpts { recursive: false, permanent: true };
const TREE: RemoveOpts = RemoveOpts { recursive: true, permanent: true };

pub async fn write(v: &dyn Vfs, path: &str, mode: WriteMode, data: &[u8]) -> Result<(), VfsError> {
    let mut w = v.open_write(path, mode).await?;
    w.write_all(data).await.map_err(|e| VfsError::io(&e, path))?;
    w.shutdown().await.map_err(|e| VfsError::io(&e, path))?;
    Ok(())
}

pub async fn read(v: &dyn Vfs, path: &str, offset: u64) -> Result<Vec<u8>, VfsError> {
    let mut r = v.open_read(path, offset).await?;
    let mut out = Vec::new();
    r.read_to_end(&mut out).await.map_err(|e| VfsError::io(&e, path))?;
    Ok(out)
}

pub async fn run(v: &dyn Vfs, root: &str) {
    let caps = v.caps();
    let dir = v.join(root, "dir one");
    let file = v.join(&dir, "héllo wörld.txt");
    let missing = v.join(root, "missing");

    // Folders.
    v.mkdir(&dir).await.unwrap();
    assert!(v.stat(&dir).await.unwrap().is_dir(), "a made folder stats as one");
    assert!(matches!(v.mkdir(&dir).await, Err(VfsError::Exists(_))), "mkdir over a folder is Exists");
    assert!(matches!(v.mkdir(&v.join(&missing, "x")).await, Err(VfsError::NotFound(_) | VfsError::Other(_))), "mkdir needs its parent");

    // Writes and reads.
    write(v, &file, WriteMode::CreateNew, b"hello world").await.unwrap();
    let st = v.stat(&file).await.unwrap();
    assert_eq!((st.kind, st.size), (Kind::File, 11));
    assert_eq!(st.name, "héllo wörld.txt");
    assert!(matches!(write(v, &file, WriteMode::CreateNew, b"x").await, Err(VfsError::Exists(_))), "CreateNew never replaces");
    assert_eq!(read(v, &file, 0).await.unwrap(), b"hello world");
    if caps.resume_down {
        assert_eq!(read(v, &file, 6).await.unwrap(), b"world");
    }
    if caps.resume_up {
        write(v, &file, WriteMode::Resume(5), b", there").await.unwrap();
        assert_eq!(read(v, &file, 0).await.unwrap(), b"hello, there");
        write(v, &file, WriteMode::Resume(5), b"!").await.unwrap();
        assert_eq!(read(v, &file, 0).await.unwrap(), b"hello!", "resume cuts what was past the offset");
    }
    write(v, &file, WriteMode::Overwrite, b"new").await.unwrap();
    assert_eq!(read(v, &file, 0).await.unwrap(), b"new");
    let empty = v.join(&dir, "empty");
    write(v, &empty, WriteMode::CreateNew, b"").await.unwrap();
    assert_eq!(v.stat(&empty).await.unwrap().size, 0);
    assert!(read(v, &empty, 0).await.unwrap().is_empty());

    // Listing.
    let names: Vec<_> = v.list(&dir).await.unwrap().into_iter().map(|e| (e.name, e.kind)).collect();
    assert!(names.contains(&("héllo wörld.txt".into(), Kind::File)), "{names:?}");
    assert!(names.contains(&("empty".into(), Kind::File)), "{names:?}");
    assert_eq!(names.len(), 2, "no . or ..: {names:?}");
    let top = v.list(root).await.unwrap();
    let d = top.iter().find(|e| e.name == "dir one").unwrap();
    assert_eq!(d.kind, Kind::Dir);
    assert_eq!(v.stat(&d.path).await.unwrap().kind, Kind::Dir, "a listed path stats");

    // Missing things.
    assert!(matches!(v.stat(&missing).await, Err(VfsError::NotFound(_))));
    assert!(matches!(v.list(&missing).await, Err(VfsError::NotFound(_))));
    assert!(matches!(v.open_read(&missing, 0).await, Err(VfsError::NotFound(_))));
    assert!(matches!(v.remove(&missing, PERMANENT).await, Err(VfsError::NotFound(_))));
    assert!(!v.exists(&missing).await.unwrap());
    assert!(v.exists(&file).await.unwrap());

    // Renames.
    let moved = v.join(&dir, "moved.txt");
    v.rename(&file, &moved, false).await.unwrap();
    assert!(matches!(v.stat(&file).await, Err(VfsError::NotFound(_))));
    assert_eq!(read(v, &moved, 0).await.unwrap(), b"new");
    assert!(matches!(v.rename(&moved, &empty, false).await, Err(VfsError::Exists(_))), "a rename never replaces without overwrite");
    assert_eq!(read(v, &empty, 0).await.unwrap(), b"");
    v.rename(&moved, &empty, true).await.unwrap();
    assert_eq!(read(v, &empty, 0).await.unwrap(), b"new");
    assert!(!v.exists(&moved).await.unwrap());
    if caps.rename_dir {
        let dir2 = v.join(root, "dir two");
        v.rename(&dir, &dir2, false).await.unwrap();
        v.rename(&dir2, &dir, false).await.unwrap();
    }

    // Times and modes.
    if caps.mtime_set {
        v.set_mtime(&empty, 1_600_000_000).await.unwrap();
        assert_eq!(v.stat(&empty).await.unwrap().mtime, Some(1_600_000_000));
    } else {
        assert!(matches!(v.set_mtime(&empty, 1_600_000_000).await, Err(VfsError::Unsupported(_))));
    }
    if caps.chmod {
        v.set_perms(&empty, 0o640).await.unwrap();
    } else {
        assert!(matches!(v.set_perms(&empty, 0o640).await, Err(VfsError::Unsupported(_))));
    }

    // Copies on the backend.
    if caps.server_copy {
        let sub = v.join(root, "copies");
        v.mkdir(&sub).await.unwrap();
        let copy = v.join(&sub, "empty");
        v.copy_within(&empty, &copy).await.unwrap();
        assert_eq!(read(v, &copy, 0).await.unwrap(), b"new");
        assert!(matches!(v.copy_within(&empty, &copy).await, Err(VfsError::Exists(_))));
        v.remove(&sub, TREE).await.unwrap();
    }

    // Deletes.
    assert!(v.remove(&dir, PERMANENT).await.is_err(), "a folder with things in it needs recursive");
    assert!(v.exists(&empty).await.unwrap());
    let inner = v.join(&dir, "inner");
    v.mkdir(&inner).await.unwrap();
    write(v, &v.join(&inner, "a"), WriteMode::CreateNew, b"a").await.unwrap();
    assert_eq!(v.remove(&empty, PERMANENT).await.unwrap(), 1);
    assert!(!v.exists(&empty).await.unwrap());
    let n = v.remove(&dir, TREE).await.unwrap();
    assert!(n >= 3, "the folder, the inner folder and its file: {n}");
    assert!(!v.exists(&dir).await.unwrap());
    let lone = v.join(root, "lone");
    v.mkdir(&lone).await.unwrap();
    assert_eq!(v.remove(&lone, PERMANENT).await.unwrap(), 1, "an empty folder goes without recursive");
    assert!(v.list(root).await.unwrap().is_empty(), "the suite leaves the root empty");
}
