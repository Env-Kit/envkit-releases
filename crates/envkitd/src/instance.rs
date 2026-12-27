//! One daemon per data dir: the lock envkitd holds while it lives (`<data>/run/envkitd.lock`).
//! The lock dies with the process, so a crash never leaves a stale lock behind. The window also
//! uses `held` to wait for a daemon it asked to stop (`daemon.stop`) to be really gone: the
//! socket stops answering before the services are stopped, the lock only when the process ends.

use envkit_core::DataDir;

pub enum LockError {
    /// Another daemon holds it.
    Held,
    /// It could not be opened at all (a permission problem is not "another daemon").
    Io(std::io::Error),
}

/// Takes the lock; it is released when the returned value is dropped.
#[cfg(unix)]
pub fn acquire(data: &DataDir) -> Result<impl Drop, LockError> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.lock_file()).map_err(LockError::Io)?;
    nix::fcntl::Flock::lock(lock, nix::fcntl::FlockArg::LockExclusiveNonblock).map_err(|(_, errno)| match errno {
        e if e == nix::errno::Errno::EWOULDBLOCK => LockError::Held,
        e => LockError::Io(std::io::Error::from(e)),
    })
}

/// Windows: the lock file opened with no sharing; a second open fails while we live, with a
/// sharing violation. Any other failure (access denied: a lock file, or a `run` folder, only an
/// administrator may write) is not another daemon.
#[cfg(windows)]
pub fn acquire(data: &DataDir) -> Result<std::fs::File, LockError> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(data.lock_file()).map_err(|e| match e.raw_os_error() {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => LockError::Held,
        _ => LockError::Io(e),
    })
}

/// Whether a daemon still holds the data dir's lock. A probe: the lock is taken and dropped at
/// once. A lock that can't be opened at all counts as not held (the start then says why).
pub fn held(data: &DataDir) -> bool {
    match acquire(data) {
        Ok(lock) => {
            drop(lock);
            false
        }
        Err(LockError::Held) => true,
        Err(LockError::Io(_)) => false,
    }
}

/// Waits for a daemon that was asked to stop (`daemon.stop` answers at once: it only signals the
/// shutdown) to be really gone: its lock free AND its socket refusing. The socket stops
/// answering before the services are stopped, so the lock is what says the databases finished
/// their clean shutdown. False when it is still there after `patience`.
pub async fn wait_gone(data: &DataDir, patience: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + patience;
    loop {
        if !held(data) && crate::client::Client::connect(&data.socket(), None).await.is_err() {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // What the window waits on before it starts an installer: not gone while the lock
    // is held (a daemon still stopping its databases), gone once the holder ends.
    #[tokio::test]
    async fn wait_gone_lasts_until_the_lock_is_free() {
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("envkitd-wait-gone-test-{}", std::process::id()));
        let data = DataDir::new(dir.clone());
        data.ensure().unwrap_or_else(|e| panic!("data dir: {e}"));
        assert!(wait_gone(&data, Duration::from_millis(50)).await, "no daemon: gone at once");
        let lock = acquire(&data).unwrap_or_else(|_| panic!("first acquire"));
        assert!(!wait_gone(&data, Duration::from_millis(400)).await, "still held when the patience ran out");
        let t0 = Instant::now();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            drop(lock);
        });
        assert!(wait_gone(&data, Duration::from_secs(20)).await, "gone once the holder ended");
        assert!(t0.elapsed() >= Duration::from_millis(650), "it waited for the holder: {:?}", t0.elapsed());
        let _ = holder.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn held_while_another_holder_lives() {
        let dir = std::env::temp_dir().join(format!("envkitd-lock-test-{}", std::process::id()));
        let data = DataDir::new(dir.clone());
        data.ensure().unwrap_or_else(|e| panic!("data dir: {e}"));
        assert!(!held(&data), "nobody holds a fresh lock");
        let lock = acquire(&data).unwrap_or_else(|_| panic!("first acquire"));
        assert!(held(&data), "the probe sees the holder");
        drop(lock);
        assert!(!held(&data), "released with its holder");
        let _ = std::fs::remove_dir_all(dir);
    }
}
