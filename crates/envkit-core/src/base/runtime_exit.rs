//! The end of the daemon's runtime, for futures driven by `Handle::block_on` on a thread of
//! their own (envkitd's `spawn_request`). Tokio drops its own tasks before it takes the timers
//! down, but not these: one still polled after that panics at its next timer ("A Tokio 1.x
//! context was found, but it is being shutdown"). So the exit asks them to end first
//! ([`Exit::begin`]) and waits for them while the runtime still runs ([`Exit::wait`]).

use std::future::Future;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::base::sync::Lock;

pub struct Exit {
    ending: watch::Sender<bool>,
    running: std::sync::Mutex<usize>,
    left: std::sync::Condvar,
}

impl Default for Exit {
    fn default() -> Self {
        Self { ending: watch::Sender::new(false), running: std::sync::Mutex::new(0), left: std::sync::Condvar::new() }
    }
}

/// One future being driven; counted out on drop (a panic too).
pub struct Running<'a>(&'a Exit);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.0.running.guard() -= 1;
        self.0.left.notify_all();
    }
}

impl Exit {
    /// Counts a future in before its thread starts, so [`Self::wait`] can't miss one.
    pub fn enter(&self) -> Running<'_> {
        *self.running.guard() += 1;
        Running(self)
    }

    /// Drives `fut` on this thread until it is done, or drops it where it waits once the
    /// runtime is ending (None), as the runtime does with its own tasks.
    pub fn block_on<F: Future>(&self, running: Running<'_>, rt: &Handle, fut: F) -> Option<F::Output> {
        let _running = running;
        let mut ending = self.ending.subscribe();
        rt.block_on(async move {
            tokio::select! {
                biased;
                _ = ending.wait_for(|e| *e) => None,
                r = fut => Some(r),
            }
        })
    }

    /// From now on nothing is driven any further than its next wait.
    pub fn begin(&self) {
        self.ending.send_replace(true);
    }

    /// Waits until everything driven has ended, at most `within` (one stuck in a file call never
    /// does). Before the runtime is shut down.
    pub fn wait(&self, within: Duration) -> bool {
        let running = self.running.guard();
        self.left.wait_timeout_while(running, within, |n| *n > 0).map_or(true, |(n, _)| *n == 0)
    }
}

/// The process's own.
pub fn shared() -> &'static Exit {
    static EXIT: std::sync::LazyLock<Exit> = std::sync::LazyLock::new(Exit::default);
    &EXIT
}
