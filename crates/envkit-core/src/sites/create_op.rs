//! A project creation that can be cancelled (Electron's create-operations.ts): what it made
//! (its folder, its database) so a cancel or a failure before the link rolls back only that,
//! and the scaffolder child it is waiting on, ended with its whole tree on cancel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct CreateOp {
    cancelled: AtomicBool,
    notify: tokio::sync::Notify,
    /// The project folder and whether it existed before the operation.
    pub folder: Mutex<Option<(PathBuf, bool)>>,
    pub database: Mutex<Option<String>>,
    /// The server `database` is on (None = the main MariaDB).
    pub database_engine: Mutex<Option<String>>,
}

impl CreateOp {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    async fn until_cancelled(&self) {
        loop {
            let wait = self.notify.notified();
            if self.cancelled() {
                return;
            }
            wait.await;
        }
    }
    /// The folder this operation is about to make; one that existed is never removed.
    pub fn claim_folder(&self, root: PathBuf) {
        let pre = root.exists();
        if let Ok(mut f) = self.folder.lock() {
            *f = Some((root, pre));
        }
    }
    /// The folder to remove on a rollback: claimed and made by this operation.
    pub fn own_folder(&self) -> Option<PathBuf> {
        self.folder.lock().ok().and_then(|f| f.clone()).filter(|(_, pre)| !pre).map(|(p, _)| p)
    }
    pub fn record_database(&self, name: &str) {
        if let Ok(mut d) = self.database.lock() {
            *d = Some(name.to_string());
        }
    }
    /// A database this operation made on `engine` ("mariadb" or "postgres").
    pub fn record_database_on(&self, engine: &str, name: &str) {
        self.record_database(name);
        if let Ok(mut e) = self.database_engine.lock() {
            *e = Some(engine.to_string());
        }
    }
}

tokio::task_local! {
    static CURRENT: Arc<CreateOp>;
}

/// The operation the calling task runs in, if any.
pub fn current() -> Option<Arc<CreateOp>> {
    CURRENT.try_with(Arc::clone).ok()
}

pub async fn scope<F: std::future::Future>(op: Arc<CreateOp>, f: F) -> F::Output {
    CURRENT.scope(op, f).await
}

pub const CANCELLED: &str = "Project creation cancelled";

/// Runs `cmd` to completion with its output; inside a cancelled operation the child and
/// everything it started are ended and the result is [`CANCELLED`].
pub async fn output(mut cmd: tokio::process::Command) -> Result<std::process::Output, String> {
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let Some(op) = current() else { return child.wait_with_output().await.map_err(|e| e.to_string()) };
    let pid = child.id();
    tokio::select! {
        out = child.wait_with_output() => out.map_err(|e| e.to_string()),
        _ = op.until_cancelled() => {
            if let Some(pid) = pid {
                let _ = envkit_platform::current().signal_group(pid, envkit_platform::Signal::Kill);
            }
            Err(CANCELLED.into())
        }
    }
}
