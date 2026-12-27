//! The Files page's SFTP backend (envkit-core vfs::sftp) against the in-test SSH server: the
//! same conformance suite the local backend passes, and the panel's guards kept (a system
//! folder isn't deleted, a link isn't followed). And the editor's save (ssh::files::write):
//! a file's permissions are kept or nothing is saved, nobody who could read it is shut out, and
//! neither a new file nor a change made meanwhile is overwritten.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "common/ssh_fake.rs"]
mod ssh_fake;

use envkit_core::remote::ssh::files;
use envkit_core::remote::vfs::sftp::SftpVfs;
use envkit_core::remote::vfs::{conformance, RemoveOpts, Vfs, VfsError};
use ssh_fake::{Chmod, Posix};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_backend_passes_the_conformance_suite() {
    let remote = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(remote.path().join("conf")).unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    let (_conn, sftp) = ssh_fake::connect_sftp(fake.port).await;
    let v = SftpVfs::new(sftp);
    conformance::run(&v, "/conf").await;

    // The panel's guard: a system folder needs its path typed, which the Files backend never does.
    std::fs::create_dir_all(remote.path().join("etc/nginx")).unwrap();
    assert!(matches!(v.remove("/etc", RemoveOpts { recursive: true, permanent: true }).await, Err(VfsError::Denied(_))));
    assert!(remote.path().join("etc/nginx").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_connection_is_a_network_error() {
    let remote = tempfile::tempdir().unwrap();
    std::fs::write(remote.path().join("a.txt"), "a").unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    let (_conn, sftp) = ssh_fake::connect_sftp(fake.port).await;
    let v = SftpVfs::new(sftp);
    assert_eq!(v.stat("/a.txt").await.unwrap().size, 1);
    fake.drop_connections().await;
    let mut err = None;
    for _ in 0..50 {
        match v.stat("/a.txt").await {
            Ok(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    let e = err.expect("the session still answered after the server dropped it");
    assert!(e.retryable(), "{e:?}");
}

/// A server with `/app/.env` ("old") of the given mode and owner, and an SFTP session to it.
struct Box1 {
    remote: tempfile::TempDir,
    fake: ssh_fake::Fake,
    sftp: std::sync::Arc<russh_sftp::client::SftpSession>,
    _conn: russh::client::Handle<ssh_fake::AnyKey>,
}

const ENV: &str = "/app/.env";

async fn posix_box(mut posix: Posix, env: (u32, u32, u32), openssh_ext: bool) -> Box1 {
    let remote = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(remote.path().join("app")).unwrap();
    std::fs::write(remote.path().join("app/.env"), "old").unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    posix.files.insert(ENV.into(), env);
    {
        let mut s = fake.seen.lock().unwrap();
        s.posix = Some(posix);
        s.openssh_ext = openssh_ext;
    }
    let (_conn, sftp) = ssh_fake::connect_sftp(fake.port).await;
    Box1 { remote, fake, sftp, _conn }
}

impl Box1 {
    async fn save(&self, text: &str) -> Result<serde_json::Value, String> {
        files::write(&self.sftp, ENV, text, None, true).await
    }
    /// As the editor does: with what it read when it opened the file.
    async fn save_checked(&self, text: &str) -> Result<serde_json::Value, String> {
        let m = self.sftp.metadata(ENV).await.unwrap();
        files::write(&self.sftp, ENV, text, Some((m.mtime, m.size.unwrap())), false).await
    }
    fn env(&self) -> String {
        std::fs::read_to_string(self.remote.path().join("app/.env")).unwrap()
    }
    /// `.env`'s (mode, uid, gid).
    fn access(&self) -> (u32, u32, u32) {
        self.fake.seen.lock().unwrap().posix.as_ref().unwrap().files[ENV]
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.remote.path().join("app")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_file_stays_private_while_it_is_saved_and_copied() {
    for (ext, open_ignores_mode) in [(true, false), (false, false), (true, true)] {
        let b = posix_box(Posix { open_ignores_mode, ..Posix::user(1000, &[1000]) }, (0o600, 1000, 1000), ext).await;
        b.save("SECRET=1").await.unwrap();
        assert_eq!((b.env().as_str(), b.access(), b.names()), ("SECRET=1", (0o600, 1000, 1000), vec![".env".to_string()]));
        files::duplicate(&b.sftp, ENV).await.unwrap();
        let seen = b.fake.seen.lock().unwrap();
        let written = &seen.posix.as_ref().unwrap().written;
        assert_eq!(written.len(), 2);
        assert!(written.iter().all(|(_, mode)| mode & 0o077 == 0), "others could read the text on its way in: {written:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_would_open_up_is_not_saved() {
    for chmod in [Chmod::Denied, Chmod::Ignored] {
        let b = posix_box(Posix { chmod, open_ignores_mode: true, ..Posix::user(1000, &[1000]) }, (0o600, 1000, 1000), true).await;
        let e = b.save("SECRET=1").await.unwrap_err();
        assert!(e.contains("600, but it gets 644") && e.ends_with("Nothing was changed on the server."), "{e}");
        assert_eq!((b.env().as_str(), b.access(), b.names()), ("old", (0o600, 1000, 1000), vec![".env".to_string()]));
        assert!(files::duplicate(&b.sftp, ENV).await.is_err());
        assert_eq!(b.names(), [".env"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_owner_change_is_no_error_and_shuts_nobody_out() {
    let old = vec![".env".to_string()];
    for ext in [true, false] {
        // Written in place, everything kept: the web server's group (33) of a login outside it, and
        // a file the web server owns that the login's group may write.
        for access in [(0o640, 1000, 33), (0o660, 33, 1000), (0o664, 33, 1000)] {
            let b = posix_box(Posix::user(1000, &[1000]), access, ext).await;
            let r = b.save_checked("new text").await.unwrap();
            assert_eq!((b.env().as_str(), b.access(), b.names()), ("new text", access, old.clone()));
            assert_eq!((r["size"].as_u64(), r["perm"].as_u64()), (Some(8), Some(u64::from(access.0))));
            let seen = b.fake.seen.lock().unwrap();
            let copies: Vec<_> = seen.posix.as_ref().unwrap().written.iter().filter(|(p, _)| p != ENV).collect();
            assert!(!copies.is_empty() && copies.iter().all(|(_, mode)| *mode == 0o600), "the old content is kept in a private file: {copies:?}");
        }
        // Not writable in place: refused, with force too, saying who it is about and what to do.
        for (access, who) in [
            ((0o640, 0, 33), "its group (group ID 33) could no longer read it."),
            ((0o640, 33, 1000), "its owner (user ID 33) could no longer read or change it."),
            ((0o644, 33, 33), "its owner (user ID 33) could no longer change it."),
        ] {
            let b = posix_box(Posix::user(1000, &[1000]), access, ext).await;
            for e in [b.save("new").await.unwrap_err(), b.save_checked("new").await.unwrap_err()] {
                assert_eq!((b.env().as_str(), b.access(), b.names()), ("old", access, old.clone()));
                assert!(e.contains(&format!("{who} Nothing was changed on the server. To save it")), "{e}");
                assert!(e.ends_with("with chmod g+w when the login is in the file's group, or with chown."), "{e}");
            }
        }
    }
    // A member of the group keeps it (root needs no permission to read it).
    let b = posix_box(Posix::user(1000, &[1000, 33]), (0o640, 0, 33), true).await;
    b.save("new").await.unwrap();
    assert_eq!(b.access(), (0o640, 1000, 33));
    // root keeps everything, a set-group-ID bit too.
    let b = posix_box(Posix::user(0, &[0]), (0o2750, 1000, 33), false).await;
    b.save("new").await.unwrap();
    assert_eq!(b.access(), (0o2750, 1000, 33));
}

/// The path of the only `.old-` copy next to `.env`.
fn kept_copy(b: &Box1) -> String {
    let v: Vec<String> = b.names().into_iter().filter(|n| n.contains(".envkit-old-")).collect();
    assert_eq!(v.len(), 1, "{:?}", b.names());
    format!("/app/{}", v[0])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_write_in_place_brings_the_old_content_back_or_says_where_it_is() {
    let start = || posix_box(Posix::user(1000, &[1000]), (0o640, 1000, 33), true);
    // The disk is full for the new text only.
    let b = start().await;
    b.fake.seen.lock().unwrap().refuse_writes.insert(ENV.into(), 1);
    let e = b.save("new").await.unwrap_err();
    assert_eq!((b.env().as_str(), b.access(), b.names()), ("old", (0o640, 1000, 33), vec![".env".to_string()]));
    assert!(e.ends_with("It has its old content."), "{e}");
    // For the old one too.
    let b = start().await;
    b.fake.seen.lock().unwrap().refuse_writes.insert(ENV.into(), 2);
    let e = b.save("new").await.unwrap_err();
    let copy = kept_copy(&b);
    assert_eq!(std::fs::read_to_string(b.remote.path().join(&copy[1..])).unwrap(), "old");
    assert!(e.ends_with(&format!("The old content is kept on the server as {copy}.")), "{e}");
    // The connection drops.
    let b = start().await;
    b.fake.seen.lock().unwrap().cut_at = Some(("write", ENV.into()));
    let e = b.save("new").await.unwrap_err();
    let copy = kept_copy(&b);
    assert_eq!(std::fs::read_to_string(b.remote.path().join(&copy[1..])).unwrap(), "old");
    assert!(e.ends_with(&format!("The old content is kept on the server as {copy}.")), "{e}");
    // It drops once the text is in: saved, with the copy named.
    let b = start().await;
    let seen = b.fake.seen.clone();
    b.fake.seen.lock().unwrap().on_write = Some(Box::new(move || seen.lock().unwrap().cut_at = Some(("stat", ENV.into()))));
    let e = b.save("new").await.unwrap_err();
    assert_eq!(b.env(), "new");
    assert!(e.starts_with("/app/.env was saved, but") && e.contains(&kept_copy(&b)), "{e}");
    // The copy itself can't be made: the file isn't touched.
    let b = start().await;
    {
        let s = &mut *b.fake.seen.lock().unwrap();
        let p = s.posix.as_mut().unwrap();
        (p.chmod, p.open_ignores_mode) = (Chmod::Denied, true);
    }
    let e = b.save("new").await.unwrap_err();
    assert_eq!((b.env().as_str(), b.names()), ("old", vec![".env".to_string()]));
    assert!(e.starts_with("Couldn't keep a copy of the old content of /app/.env first"), "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permissions_a_new_file_cannot_have_are_kept_by_writing_in_place() {
    // The login's own file on a server that refuses chmod, or only says it did it.
    for chmod in [Chmod::Denied, Chmod::Ignored] {
        for (mode, umask) in [(0o664, 0o022), (0o640, 0o022), (0o644, 0o077), (0o755, 0o027)] {
            let b = posix_box(Posix { chmod, umask, ..Posix::user(1000, &[1000]) }, (mode, 1000, 1000), true).await;
            let r = b.save_checked("new").await;
            assert_eq!((b.env().as_str(), b.access(), b.names()), ("new", (mode, 1000, 1000), vec![".env".to_string()]), "{mode:o} {r:?}");
            assert_eq!(r.unwrap()["perm"], mode);
            let seen = b.fake.seen.lock().unwrap();
            assert!(seen.posix.as_ref().unwrap().written.iter().all(|(p, m)| p == ENV || *m == 0o600), "the copy is private");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_made_while_the_file_is_written_in_place_is_left_there() {
    // Right after the text is in, and while its write fails.
    for fails in [false, true] {
        let b = posix_box(Posix::user(1000, &[1000]), (0o640, 1000, 33), true).await;
        let file = b.remote.path().join("app/.env");
        let theirs = Box::new(move || std::fs::write(file, "their change").unwrap());
        let seen = b.fake.seen.clone();
        {
            let mut s = b.fake.seen.lock().unwrap();
            if fails {
                s.refuse_writes.insert(ENV.into(), 1);
                // (The first write is the copy's.)
                s.on_write = Some(Box::new(move || seen.lock().unwrap().on_write = Some(theirs)));
            } else {
                s.after_write = Some((ENV.into(), theirs));
            }
        }
        let e = b.save("new").await.unwrap_err();
        assert_eq!(b.env(), "their change", "{e}");
        let copy = kept_copy(&b);
        assert_eq!(std::fs::read_to_string(b.remote.path().join(&copy[1..])).unwrap(), "old");
        assert!(e.contains("someone else") && e.ends_with(&format!("It was left as it is. Its old content is still on the server as {copy}: delete that file when /app/.env is right.")), "{e}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_lost_while_the_old_file_is_moved_aside_says_where_it_is() {
    let b = posix_box(Posix::user(1000, &[1000]), (0o600, 1000, 1000), false).await;
    b.fake.seen.lock().unwrap().cut_at = Some(("move", ENV.into()));
    let e = b.save("new").await.unwrap_err();
    assert!(!b.names().contains(&".env".to_string()), "the server had done it");
    let aside = kept_copy(&b);
    assert_eq!(std::fs::read_to_string(b.remote.path().join(&aside[1..])).unwrap(), "old");
    assert!(e.ends_with(&format!("If /app/.env is gone now, its old version is on the server as {aside}: rename it to /app/.env.")), "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_made_while_the_text_uploads_is_not_overwritten() {
    // Replaced, and written in place.
    for access in [(0o600, 1000, 1000), (0o640, 1000, 33)] {
        for ext in [true, false] {
            let b = posix_box(Posix::user(1000, &[1000]), access, ext).await;
            let theirs = b.remote.path().join("app/.env");
            b.fake.seen.lock().unwrap().on_write = Some(Box::new(move || std::fs::write(theirs, "their change").unwrap()));
            let r = b.save_checked("mine").await;
            assert_eq!((b.env().as_str(), b.names()), ("their change", vec![".env".to_string()]));
            assert_eq!(r.unwrap_err(), "CONFLICT");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_lost_after_the_file_was_replaced_is_no_failed_save() {
    let b = posix_box(Posix::user(1000, &[1000]), (0o600, 1000, 1000), true).await;
    let seen = b.fake.seen.clone();
    b.fake.seen.lock().unwrap().after_rename = Some(Box::new(move || seen.lock().unwrap().cut_at = Some(("stat", ENV.into()))));
    let r = b.save_checked("new text").await.unwrap();
    assert_eq!(b.env(), "new text");
    // What the editor checks its next save against is right.
    let (_conn, sftp) = ssh_fake::connect_sftp(b.fake.port).await;
    let now = sftp.metadata(ENV).await.unwrap();
    assert_eq!((r["size"].as_u64(), r["mtime"].as_u64(), r["perm"].as_u64()), (now.size, now.mtime.map(u64::from), Some(0o600)));
    // Lost before the server's answer: nobody knows, and it says so.
    let b = posix_box(Posix::user(1000, &[1000]), (0o600, 1000, 1000), true).await;
    b.fake.seen.lock().unwrap().cut_at = Some(("rename", ENV.into()));
    let e = b.save("new").await.unwrap_err();
    assert_eq!(b.env(), "new");
    assert!(e.contains("it has either its old or its new content"), "{e}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_copied_to_a_mount_with_one_mode_for_everything() {
    // Whether a private file gets a copy there too: not where others could read it.
    for (mount, private) in [(0o755, false), (0o777, false), (0o770, false), (0o700, true)] {
        let b = posix_box(Posix { chmod: Chmod::Denied, new_mode: Some(mount), ..Posix::user(1000, &[1000]) }, (0o644, 1000, 1000), false).await;
        std::fs::create_dir_all(b.remote.path().join("mnt")).unwrap();
        let r = files::copy(&b.sftp, None, &[ENV.to_string()], "/mnt").await.unwrap();
        assert_eq!((r["changed"].as_u64(), r["failedCount"].as_u64()), (Some(1), Some(0)), "{mount:o}: {r}");
        assert_eq!(std::fs::read_to_string(b.remote.path().join("mnt/.env")).unwrap(), "old");
        b.fake.seen.lock().unwrap().posix.as_mut().unwrap().files.insert(ENV.into(), (0o600, 1000, 1000));
        let r = files::copy(&b.sftp, None, &[ENV.to_string()], "/mnt").await.unwrap();
        assert_eq!(r["failedCount"], u32::from(!private), "{mount:o}: {r}");
        assert_eq!(std::fs::read_dir(b.remote.path().join("mnt")).unwrap().count(), 1 + usize::from(private));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_without_permissions_still_saves() {
    // chmod refused, but every file has the same mode; and modes not told at all.
    for (chmod, hidden) in [(Chmod::Denied, false), (Chmod::Ignored, false), (Chmod::Denied, true)] {
        let b = posix_box(Posix { chmod, hidden, open_ignores_mode: true, ..Posix::user(1000, &[1000]) }, (0o644, 1000, 1000), false).await;
        b.save("new").await.unwrap();
        assert_eq!((b.env().as_str(), b.names()), ("new", vec![".env".to_string()]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_never_replaces_one_that_appears_meanwhile() {
    for ext in [true, false] {
        let b = posix_box(Posix::user(1000, &[1000]), (0o600, 1000, 1000), ext).await;
        let theirs = b.remote.path().join("app/new.txt");
        let t = theirs.clone();
        b.fake.seen.lock().unwrap().on_write = Some(Box::new(move || std::fs::write(t, "theirs").unwrap()));
        assert_eq!(files::write(&b.sftp, "/app/new.txt", "mine", None, false).await.unwrap_err(), "CONFLICT");
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
        assert_eq!(b.names(), [".env", "new.txt"]);
        // With nobody else there it is made.
        files::write(&b.sftp, "/app/other.txt", "mine", None, false).await.unwrap();
        assert_eq!(std::fs::read_to_string(b.remote.path().join("app/other.txt")).unwrap(), "mine");
        assert_eq!(b.names(), [".env", "new.txt", "other.txt"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_fails_does_not_mean_the_name_is_free() {
    let b = posix_box(Posix::user(1000, &[1000]), (0o600, 1000, 1000), true).await;
    b.fake.seen.lock().unwrap().no_stat.push(ENV.into());
    for force in [false, true] {
        let r = files::write(&b.sftp, ENV, "mine", None, force).await;
        assert_eq!((b.env().as_str(), b.names()), ("old", vec![".env".to_string()]));
        assert_eq!(r.unwrap_err(), "Couldn't check whether /app/.env is there already (Permission denied). Nothing was saved.");
    }
}

/// Only "Permission denied." for a file one may write in a folder
/// one may not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_in_a_folder_that_is_not_writable_names_the_folder() {
    let b = posix_box(Posix::user(1000, &[1000]), (0o644, 1000, 1000), true).await;
    b.fake.seen.lock().unwrap().locked.push("/app".into());
    let e = b.save("new").await.unwrap_err();
    assert!(e.starts_with("This login can't write to the folder /app, so EnvKit can't save .env safely"), "{e}");
    assert!(e.contains("Nothing was changed on the server."), "{e}");
    assert_eq!((b.env().as_str(), b.names()), ("old", vec![".env".to_string()]));
    // A new file there: nothing to keep safe, but the folder is still what refuses it.
    let e = files::write(&b.sftp, "/app/new.txt", "x", None, false).await.unwrap_err();
    assert!(e.starts_with("This login can't write to the folder /app, so EnvKit can't make new.txt there"), "{e}");
}
