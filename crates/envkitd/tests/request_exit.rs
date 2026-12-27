//! The daemon ending while requests still run on their own threads. A file of its own: the exit
//! signal is the process's.
#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use envkitd::server::spawn_request;

/// "panic: A Tokio 1.x context was
/// found, but it is being shutdown." on a tokio-rt-worker, from a request waiting on a timer (or
/// about to) while the runtime went away.
#[test]
fn a_request_still_running_at_exit_does_not_panic() {
    static PANICS: AtomicUsize = AtomicUsize::new(0);
    std::panic::set_hook(Box::new(|_| {
        PANICS.fetch_add(1, Ordering::SeqCst);
    }));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let requests = rt.block_on(async {
        let waiting = spawn_request(async { tokio::time::sleep(Duration::from_secs(60)).await });
        // Busy when the exit begins (a file call), then on to a timer.
        let busy = spawn_request(async {
            std::thread::sleep(Duration::from_millis(500));
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        [waiting, busy]
    });
    let at = Instant::now();
    let exit = envkit_core::base::runtime_exit::shared();
    exit.begin();
    let all_left = exit.wait(Duration::from_secs(5));
    rt.shutdown_timeout(Duration::from_secs(2));
    let _ = std::panic::take_hook();
    assert_eq!(PANICS.load(Ordering::SeqCst), 0);
    assert!(all_left && at.elapsed() < Duration::from_secs(3), "not held up: {:?}", at.elapsed());
    let after = tokio::runtime::Builder::new_current_thread().build().unwrap();
    for r in requests {
        assert_eq!(after.block_on(r).unwrap(), None, "dropped where it waited");
    }
}
