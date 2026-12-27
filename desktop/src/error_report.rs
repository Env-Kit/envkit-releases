//! The window shell's own errors (Electron's main-process console.error and uncaughtException,
//! logger.ts): sent to envkitd as `diagnostics.reportMain`, which logs them and, when sending is
//! on, reports them through the same filters as the daemon's (error_report.rs). One short-lived
//! connection per report, so a panic on any thread can still send its own.

use std::time::Duration;

use envkit_core::DataDir;
use serde_json::json;

/// Blocks at most ~1.5 s (Electron's exit flush budget); never panics.
fn send(source: &str, message: &str, stack: Option<&str>) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
    let socket = DataDir::from_env().socket();
    let params = json!({ "source": source, "message": message, "stack": stack });
    rt.block_on(async move {
        let _ = tokio::time::timeout(Duration::from_millis(1500), async move {
            if let Ok(c) = envkitd::client::Client::connect(&socket, None).await {
                let _ = c.call("diagnostics.reportMain", params).await;
            }
        })
        .await;
    });
}

/// A console.error of the shell: in the background.
pub fn console_error(message: String) {
    eprintln!("{message}");
    let _ = std::thread::Builder::new().name("error-report".into()).spawn(move || send("console.error", &message, None));
}

/// A console.error right before the process exits: sent before returning.
pub fn console_error_blocking(message: String) {
    eprintln!("{message}");
    let _ = std::thread::spawn(move || send("console.error", &message, None)).join();
}

/// uncaughtException: a panic anywhere in the shell, sent before the default hook runs.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = match (info.payload().downcast_ref::<&str>(), info.payload().downcast_ref::<String>()) {
            (Some(s), _) => (*s).to_string(),
            (_, Some(s)) => s.clone(),
            _ => "panic".to_string(),
        };
        // Release builds are stripped, so the panic's location and its thread are what a report
        // can carry to tell where it came from (a RefCell panic's location is the borrowing caller).
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let at = info.location().map_or_else(|| "    at <unknown location>".to_string(), |l| format!("    at {}:{}:{}", l.file(), l.line(), l.column()));
        let stack = Some(format!("{at}\n    on thread {thread}"));
        // Its own thread: the panicking one may be inside a runtime, where block_on panics.
        let _ = std::thread::spawn(move || send("uncaughtException", &format!("panic: {message}"), stack.as_deref())).join();
        previous(info);
    }));
}
