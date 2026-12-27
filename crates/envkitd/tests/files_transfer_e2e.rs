//! The transfer queue (envkit-core vfs::transfer) between this machine and the in-test SSH
//! server, on a slowed-down server so a transfer can be caught in the middle:
//! - a dropped connection is retried by itself and the download continues where it was;
//! - with the server unreachable it fails after the retries, keeps its partial file, and Retry
//!   (connected again) continues it;
//! - pause keeps the partial upload on the server and resume finishes it;
//! - cancel leaves no partial file, on either side.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "common/ssh_fake.rs"]
mod ssh_fake;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use envkit_core::remote::vfs::sftp::SftpVfs;
use envkit_core::remote::vfs::transfer::{Action, Connector, Endpoint, Engine, State, LOCAL};
use envkit_core::remote::vfs::{Vfs, VfsError};
use ssh_fake::Posix;

const SIZE: usize = 3 * 1024 * 1024;

/// The server's connection: opened on demand, and refused while `down`.
struct Server {
    port: u16,
    down: Mutex<bool>,
    current: Mutex<Option<Arc<dyn Vfs>>>,
    conns: Mutex<Vec<russh::client::Handle<ssh_fake::AnyKey>>>,
}

impl Server {
    fn new(port: u16) -> Arc<Self> {
        Arc::new(Self { port, down: Mutex::new(false), current: Mutex::new(None), conns: Mutex::default() })
    }
    /// The next open connects again.
    fn forget(&self) {
        *self.current.lock().unwrap() = None;
    }
}

#[async_trait]
impl Connector for Server {
    async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
        if *self.down.lock().unwrap() {
            return Err(VfsError::Network("Nothing answers on that port.".into()));
        }
        if let Some(v) = self.current.lock().unwrap().clone() {
            return Ok(v);
        }
        let (h, sftp) = ssh_fake::connect_sftp(self.port).await;
        self.conns.lock().unwrap().push(h);
        let v: Arc<dyn Vfs> = Arc::new(SftpVfs::new(sftp));
        *self.current.lock().unwrap() = Some(v.clone());
        Ok(v)
    }
}

fn data() -> Vec<u8> {
    (0..SIZE).map(|i| (i * 7 % 251) as u8).collect()
}

fn local(p: &Path) -> Endpoint {
    Endpoint::new(LOCAL, p.to_string_lossy())
}

async fn wait(e: &Engine, id: &str, what: &str, ok: impl Fn(State, u64) -> bool) {
    for _ in 0..2000 {
        let j = e.get(id).unwrap();
        if ok(j.state(), j.done()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let j = e.get(id).unwrap();
    panic!("timed out waiting for {what}: {:?} {} {:?}", j.state(), j.done(), j.error());
}

async fn setup() -> (tempfile::TempDir, tempfile::TempDir, ssh_fake::Fake, Arc<Server>, Engine) {
    let (remote, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv")).unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    fake.seen.lock().unwrap().io_delay = Duration::from_millis(15);
    let server = Server::new(fake.port);
    let engine = Engine::default();
    engine.set_backoff(Duration::from_millis(20));
    engine.register("srv", server.clone());
    (remote, here, fake, server, engine)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_connection_resumes_the_download() {
    let (remote, here, fake, server, engine) = setup().await;
    std::fs::write(remote.path().join("srv/big.bin"), data()).unwrap();
    let dest = here.path().join("big.bin");

    // Dropped once: the queue connects again by itself and goes on from the partial file.
    let id = engine.add("t", Endpoint::new("srv", "/srv/big.bin"), local(&dest), SIZE as u64, Action::Write);
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    server.forget();
    fake.drop_connections().await;
    wait(&engine, &id, "done", |s, _| s == State::Done).await;
    let j = engine.get(&id).unwrap();
    assert!(j.attempts() >= 1, "it was retried");
    assert_eq!(std::fs::read(&dest).unwrap(), data());
    assert!(!here.path().join("big.bin.part").exists());
    let reads: Vec<u64> = fake.seen.lock().unwrap().first_reads.iter().filter(|(p, _)| p == "/srv/big.bin").map(|(_, o)| *o).collect();
    assert_eq!(reads.first(), Some(&0));
    assert!(reads.last().unwrap() > &0, "the second read continued from the partial file: {reads:?}");

    // Unreachable: it fails after its retries and keeps the partial file; Retry continues it.
    let dest2 = here.path().join("again.bin");
    let id = engine.add("t", Endpoint::new("srv", "/srv/big.bin"), local(&dest2), SIZE as u64, Action::Write);
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    *server.down.lock().unwrap() = true;
    server.forget();
    fake.drop_connections().await;
    wait(&engine, &id, "failed", |s, _| s == State::Failed).await;
    let part = here.path().join("again.bin.part");
    let kept = std::fs::metadata(&part).unwrap().len();
    assert!(kept > 0 && kept < SIZE as u64, "{kept}");
    assert_eq!(engine.get(&id).unwrap().attempts(), envkit_core::remote::vfs::transfer::RETRIES);
    *server.down.lock().unwrap() = false;
    assert!(engine.retry(&id));
    wait(&engine, &id, "done after retry", |s, _| s == State::Done).await;
    assert_eq!(std::fs::read(&dest2).unwrap(), data());
    assert!(!part.exists());
    let last = fake.seen.lock().unwrap().first_reads.last().cloned().unwrap();
    assert_eq!(last.0, "/srv/big.bin");
    assert!(last.1 > 0, "Retry continued from the partial file ({kept} bytes kept)");
}

/// 1.0.12-test.1: an upload whose connection dropped failed at once with "big.bin: sender
/// dropped." (russh-sftp's closed request channel came back as a plain I/O error, not a network
/// one), so it was never retried.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_connection_resumes_the_upload() {
    let (remote, here, fake, server, engine) = setup().await;
    let src = here.path().join("big.bin");
    std::fs::write(&src, data()).unwrap();

    // Dropped once: retried by itself, and the upload finishes.
    let id = engine.add("t", local(&src), Endpoint::new("srv", "/srv/big.bin"), SIZE as u64, Action::Write);
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    server.forget();
    fake.drop_connections().await;
    wait(&engine, &id, "done", |s, _| s == State::Done).await;
    assert!(engine.get(&id).unwrap().attempts() >= 1, "it was retried");
    assert_eq!(std::fs::read(remote.path().join("srv/big.bin")).unwrap(), data());

    // Unreachable: it fails after its retries, as a network error in words, not "sender dropped".
    let src2 = here.path().join("again.bin");
    std::fs::write(&src2, data()).unwrap();
    let id = engine.add("t", local(&src2), Endpoint::new("srv", "/srv/again.bin"), SIZE as u64, Action::Write);
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    *server.down.lock().unwrap() = true;
    server.forget();
    fake.drop_connections().await;
    wait(&engine, &id, "failed", |s, _| s == State::Failed).await;
    let j = engine.get(&id).unwrap();
    assert_eq!(j.attempts(), envkit_core::remote::vfs::transfer::RETRIES);
    assert_eq!(j.error_code().as_deref(), Some("NETWORK"));
    assert!(!j.error().unwrap_or_default().contains("sender dropped"), "{:?}", j.error());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_keeps_the_partial_upload_and_resume_finishes_it() {
    let (remote, here, fake, _server, engine) = setup().await;
    let src = here.path().join("up.bin");
    std::fs::write(&src, data()).unwrap();
    let id = engine.add("t", local(&src), Endpoint::new("srv", "/srv/up.bin"), SIZE as u64, Action::Write);
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    assert!(engine.pause(&id));
    wait(&engine, &id, "paused", |s, _| s == State::Paused).await;
    let part = remote.path().join("srv/up.bin.part");
    let kept = std::fs::metadata(&part).unwrap().len();
    assert!(kept > 0 && kept < SIZE as u64, "{kept}");
    assert!(!remote.path().join("srv/up.bin").exists());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(std::fs::metadata(&part).unwrap().len(), kept, "nothing is written while paused");
    assert!(engine.resume(&id));
    wait(&engine, &id, "done", |s, _| s == State::Done).await;
    assert_eq!(std::fs::read(remote.path().join("srv/up.bin")).unwrap(), data());
    assert!(!part.exists());
    drop(fake);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_leaves_no_partial_files() {
    let (remote, here, _fake, _server, engine) = setup().await;
    std::fs::write(remote.path().join("srv/down.bin"), data()).unwrap();
    let src = here.path().join("up.bin");
    std::fs::write(&src, data()).unwrap();

    let down = engine.add("t", Endpoint::new("srv", "/srv/down.bin"), local(&here.path().join("down.bin")), SIZE as u64, Action::Write);
    let up = engine.add("t", local(&src), Endpoint::new("srv", "/srv/up.bin"), SIZE as u64, Action::Write);
    for id in [&down, &up] {
        wait(&engine, id, "some bytes", |_, d| d > 256 * 1024).await;
        assert!(engine.cancel(id));
    }
    for id in [&down, &up] {
        wait(&engine, id, "canceled", |s, _| s == State::Canceled).await;
    }
    // A paused one too.
    let paused = engine.add("t", Endpoint::new("srv", "/srv/down.bin"), local(&here.path().join("p.bin")), SIZE as u64, Action::Write);
    wait(&engine, &paused, "some bytes", |_, d| d > 256 * 1024).await;
    engine.pause(&paused);
    wait(&engine, &paused, "paused", |s, _| s == State::Paused).await;
    assert!(here.path().join("p.bin.part").exists());
    assert!(engine.cancel(&paused));
    for _ in 0..200 {
        if !here.path().join("p.bin.part").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let left = |d: &Path| -> Vec<String> { std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect() };
    assert_eq!(left(here.path()), vec!["up.bin".to_string()], "only the upload's source is here");
    assert_eq!(left(&remote.path().join("srv")), vec!["down.bin".to_string()], "only the download's source is on the server");
}

/// A server whose files have owners and modes, with the login `posix` and `files` (path, content,
/// (mode, uid, gid)) on it.
async fn posix_setup(posix: Posix, files: &[(&str, &str, (u32, u32, u32))], openssh_ext: bool) -> (tempfile::TempDir, tempfile::TempDir, ssh_fake::Fake, Arc<Server>, Engine) {
    let (remote, here, fake, server, engine) = setup().await;
    {
        let mut s = fake.seen.lock().unwrap();
        (s.io_delay, s.openssh_ext) = (Duration::ZERO, openssh_ext);
        let mut posix = posix;
        for (path, text, access) in files {
            let p = remote.path().join(&path[1..]);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
            posix.files.insert(path.to_string(), *access);
        }
        s.posix = Some(posix);
    }
    (remote, here, fake, server, engine)
}

fn access(fake: &ssh_fake::Fake, path: &str) -> (u32, u32, u32) {
    fake.seen.lock().unwrap().posix.as_ref().unwrap().files[path]
}

/// The modes the files other than `path` had while something was written to them.
fn modes_written(fake: &ssh_fake::Fake, path: &str) -> Vec<u32> {
    let s = fake.seen.lock().unwrap();
    let mut v: Vec<u32> = s.posix.as_ref().unwrap().written.iter().filter(|(p, _)| p != path).map(|(_, m)| *m).collect();
    v.dedup();
    v
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

/// Uploads `text` to `to` and waits for the end: its state and error.
async fn upload(here: &Path, engine: &Engine, text: &[u8], to: &str) -> (State, Option<String>) {
    let src = here.join("new.txt");
    std::fs::write(&src, text).unwrap();
    let id = engine.add("t", local(&src), Endpoint::new("srv", to), text.len() as u64, Action::Overwrite);
    wait(engine, &id, "the end", |s, _| s.finished()).await;
    let j = engine.get(&id).unwrap();
    (j.state(), j.error())
}

/// An upload over a 0600 file left it 0664, one over a 0750 file of
/// another group 0664 in the login's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_over_a_file_keeps_its_permissions_and_group() {
    for ext in [true, false] {
        for old in [(0o600, 1000, 1000), (0o750, 1000, 33), (0o640, 1000, 33), (0o400, 1000, 1000), (0o4755, 1000, 1000)] {
            let posix = Posix { umask: 0o002, ..Posix::user(1000, &[1000, 33]) };
            let (remote, here, fake, _s, engine) = posix_setup(posix, &[("/srv/f", "old", old)], ext).await;
            // One an older version left behind, open to others.
            std::fs::write(remote.path().join("srv/f.part"), "left").unwrap();
            fake.seen.lock().unwrap().posix.as_mut().unwrap().files.insert("/srv/f.part".into(), (0o664, 1000, 1000));
            assert_eq!(upload(here.path(), &engine, b"new", "/srv/f").await, (State::Done, None), "{old:?}");
            assert_eq!(std::fs::read_to_string(remote.path().join("srv/f")).unwrap(), "new");
            assert_eq!(access(&fake, "/srv/f"), old);
            assert_eq!(names(&remote.path().join("srv")), ["f"]);
            let open = modes_written(&fake, "/srv/f").into_iter().filter(|m| m & 0o077 & !old.0 != 0).collect::<Vec<_>>();
            assert!(open.is_empty(), "the new content was open to others on its way: {open:?} over {old:?}");
        }
    }
    // Nothing there: as before, what the server gives a new file.
    let (remote, here, fake, _s, engine) = posix_setup(Posix::user(1000, &[1000]), &[], true).await;
    assert_eq!(upload(here.path(), &engine, b"new", "/srv/f").await, (State::Done, None));
    assert_eq!((access(&fake, "/srv/f"), names(&remote.path().join("srv"))), ((0o644, 1000, 1000), vec!["f".to_string()]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_over_someone_elses_file_leaves_it_theirs() {
    // Alice's (1001), writable for the login's group: only root could give a new file to her.
    let old = (0o660, 1001, 1000);
    let hers = [("/srv/f", "alice's text", old)];
    let start = || posix_setup(Posix::user(1000, &[1000]), &hers, true);
    let (remote, here, fake, _s, engine) = start().await;
    let big: Vec<u8> = data().into_iter().take(700_000).collect();
    assert_eq!(upload(here.path(), &engine, &big, "/srv/f").await, (State::Done, None));
    assert_eq!(std::fs::read(remote.path().join("srv/f")).unwrap(), big);
    assert_eq!((access(&fake, "/srv/f"), names(&remote.path().join("srv"))), (old, vec!["f".to_string()]));
    assert_eq!(modes_written(&fake, "/srv/f"), [0o600], "what is next to it meanwhile is private");

    // The disk is full once it is written over hers: she keeps her text.
    let (remote, here, fake, _s, engine) = start().await;
    fake.seen.lock().unwrap().refuse_writes.insert("/srv/f".into(), 1);
    let (state, error) = upload(here.path(), &engine, b"new", "/srv/f").await;
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/f")).unwrap(), "alice's text", "{state:?} {error:?}");
    assert_eq!((state, access(&fake, "/srv/f")), (State::Failed, old));
    assert!(error.as_deref().unwrap().ends_with("It has its old content."), "{error:?}");
    // Dropping the failed one takes its partial file along.
    engine.clear_finished();
    for _ in 0..200 {
        if names(&remote.path().join("srv")).len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(names(&remote.path().join("srv")), ["f"]);

    // One the login can't write to is refused before anything is sent.
    let (remote, here, fake, _s, engine) = posix_setup(Posix::user(1000, &[1000]), &[("/srv/f", "hers", (0o640, 1001, 1000))], true).await;
    let (state, error) = upload(here.path(), &engine, b"new", "/srv/f").await;
    assert_eq!(state, State::Failed);
    assert!(error.as_deref().unwrap().starts_with("/srv/f was not saved. This login can't write to the file itself"), "{error:?}");
    assert_eq!((std::fs::read_to_string(remote.path().join("srv/f")).unwrap().as_str(), access(&fake, "/srv/f"), names(&remote.path().join("srv"))), ("hers", (0o640, 1001, 1000), vec!["f".to_string()]));
    assert!(fake.seen.lock().unwrap().posix.as_ref().unwrap().written.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_over_a_link_goes_to_the_file_it_points_at() {
    for ext in [true, false] {
        let old = (0o640, 1000, 33);
        let (remote, here, fake, _s, engine) = posix_setup(Posix::user(1000, &[1000, 33]), &[("/shared/real.conf", "old", old)], ext).await;
        fake.seen.lock().unwrap().links.insert("/srv/link".into(), "/shared/real.conf".into());
        assert_eq!(upload(here.path(), &engine, b"new", "/srv/link").await, (State::Done, None));
        assert_eq!(fake.seen.lock().unwrap().links.get("/srv/link").map(String::as_str), Some("/shared/real.conf"), "the link is still one");
        assert_eq!(std::fs::read_to_string(remote.path().join("shared/real.conf")).unwrap(), "new");
        assert_eq!(access(&fake, "/shared/real.conf"), old);
        assert_eq!((names(&remote.path().join("srv")), names(&remote.path().join("shared"))), (vec![], vec!["real.conf".to_string()]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unfinished_upload_leaves_the_old_file_as_it_was() {
    let old = (0o600, 1000, 1000);
    let (remote, here, fake, server, engine) = posix_setup(Posix::user(1000, &[1000]), &[("/srv/f", "old", old)], true).await;
    fake.seen.lock().unwrap().io_delay = Duration::from_millis(15);
    let src = here.path().join("big.bin");
    std::fs::write(&src, data()).unwrap();
    let start = || engine.add("t", local(&src), Endpoint::new("srv", "/srv/f"), SIZE as u64, Action::Overwrite);
    let is_old = || {
        assert_eq!(std::fs::read_to_string(remote.path().join("srv/f")).unwrap(), "old");
        assert_eq!(access(&fake, "/srv/f"), old);
    };
    // Canceled halfway.
    let id = start();
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    is_old();
    assert_eq!(access(&fake, "/srv/f.part").0, 0o600);
    engine.cancel(&id);
    wait(&engine, &id, "canceled", |s, _| s == State::Canceled).await;
    is_old();
    assert_eq!(names(&remote.path().join("srv")), ["f"]);
    // Paused, the connection dropped, then resumed: it goes on where it was, just as private.
    let id = start();
    wait(&engine, &id, "a third", |_, d| d > SIZE as u64 / 3).await;
    engine.pause(&id);
    wait(&engine, &id, "paused", |s, _| s == State::Paused).await;
    is_old();
    let kept = std::fs::metadata(remote.path().join("srv/f.part")).unwrap().len();
    assert!(kept > 0);
    server.forget();
    fake.drop_connections().await;
    fake.seen.lock().unwrap().posix.as_mut().unwrap().written.clear();
    engine.resume(&id);
    wait(&engine, &id, "done", |s, _| s == State::Done).await;
    assert_eq!(std::fs::read(remote.path().join("srv/f")).unwrap(), data());
    assert_eq!((access(&fake, "/srv/f"), modes_written(&fake, "/srv/f")), (old, vec![0o600]));
    assert_eq!(names(&remote.path().join("srv")), ["f"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_to_server_copy_over_a_file_keeps_its_permissions() {
    let (remote, _here, fake, _s, engine) = posix_setup(Posix::user(1000, &[1000]), &[("/a/f", "new", (0o644, 1000, 1000)), ("/srv/f", "old", (0o600, 1000, 1000))], true).await;
    let id = engine.add("t", Endpoint::new("srv", "/a/f"), Endpoint::new("srv", "/srv/f"), 3, Action::Overwrite);
    wait(&engine, &id, "the end", |s, _| s.finished()).await;
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/f")).unwrap(), "new");
    assert_eq!((access(&fake, "/srv/f"), modes_written(&fake, "/srv/f")), ((0o600, 1000, 1000), vec![0o600]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_into_a_folder_that_is_not_writable_says_so() {
    let old = (0o644, 1000, 1000);
    let (remote, here, fake, _s, engine) = posix_setup(Posix::user(1000, &[1000]), &[("/srv/f", "old", old)], true).await;
    fake.seen.lock().unwrap().locked.push("/srv".into());
    let (state, error) = upload(here.path(), &engine, b"new", "/srv/f").await;
    assert_eq!((state, std::fs::read_to_string(remote.path().join("srv/f")).unwrap().as_str(), access(&fake, "/srv/f")), (State::Failed, "old", old));
    assert!(error.as_deref().unwrap().starts_with("This login can't write to the folder /srv, so EnvKit can't save f safely"), "{error:?}");
}
