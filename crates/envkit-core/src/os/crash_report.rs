//! What macOS wrote down about a service that crashed while starting. A segfault leaves nothing in
//! the service's own log, so the reason was only "exited while starting (signal: 11 (SIGSEGV))"
//! (Apache on two Macs, after `httpd -t` had
//! passed). macOS saves a crash report (`<program>-<date>.ips`) a moment later: the macOS version,
//! the kind of fault and the functions it happened in. Only those are read, no paths or addresses.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

const FRAMES: usize = 5;
/// The report is written by another process after the crash.
const WAIT: Duration = Duration::from_secs(3);

/// `; macOS crash report: …` for a program that died of a crash signal, else nothing. Waits up to
/// [`WAIT`] for the report, and only on macOS after such a signal.
pub async fn after_crash(status: &std::io::Result<std::process::ExitStatus>, program: &Path, pid: u32, since: SystemTime) -> String {
    if !cfg!(target_os = "macos") || !status.as_ref().is_ok_and(crashed) {
        return String::new();
    }
    let dirs = report_dirs();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(s) = find(&dirs, program, pid, since) {
            return format!("; macOS crash report: {s}");
        }
        if tokio::time::Instant::now() >= deadline {
            return String::new();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// SIGILL, SIGTRAP, SIGABRT, SIGBUS (10 on macOS) or SIGSEGV; not a stop (TERM, KILL).
#[cfg(unix)]
fn crashed(status: &std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    matches!(status.signal(), Some(4 | 5 | 6 | 10 | 11))
}

#[cfg(not(unix))]
fn crashed(_: &std::process::ExitStatus) -> bool {
    false
}

/// The user's reports, and the system's (a process run as root).
fn report_dirs() -> Vec<PathBuf> {
    let reports = Path::new("Library").join("Logs").join("DiagnosticReports");
    let home = std::env::var_os("HOME").map(|h| Path::new(&h).join(&reports));
    home.into_iter().chain([Path::new("/").join(&reports)]).collect()
}

/// The summary of the report about `pid`, among the reports named after `program` and written
/// since it was started (pids are reused).
fn find(dirs: &[PathBuf], program: &Path, pid: u32, since: SystemTime) -> Option<String> {
    let prefix = format!("{}-", program.file_name()?.to_string_lossy());
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(&prefix) && name.ends_with(".ips") && e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t >= since)
        })
        .find_map(|e| summary(&std::fs::read_to_string(e.path()).ok()?, pid))
}

/// An .ips file is a one-line JSON header, then the JSON report. None when it is not about `pid`
/// or is still being written.
fn summary(ips: &str, pid: u32) -> Option<String> {
    let (header, body) = ips.split_once('\n')?;
    let header: Value = serde_json::from_str(header).ok()?;
    let body: Value = serde_json::from_str(body).ok()?;
    if body["pid"].as_u64() != Some(u64::from(pid)) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    parts.extend(header["os_version"].as_str().map(String::from));
    // "KERN_INVALID_ADDRESS at 0x0000000000000000": the kind, without the address.
    let exception = &body["exception"];
    parts.extend(exception["subtype"].as_str().or_else(|| exception["type"].as_str()).and_then(|s| s.split(" at ").next()).map(String::from));
    let thread = body["faultingThread"].as_u64().and_then(|i| usize::try_from(i).ok()).unwrap_or(0);
    let frames: Vec<String> = body["threads"][thread]["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .take(FRAMES)
        .map(|f| {
            let image = f["imageIndex"].as_u64().and_then(|i| usize::try_from(i).ok()).and_then(|i| body["usedImages"][i]["name"].as_str()).unwrap_or("?");
            format!("{} ({image})", f["symbol"].as_str().unwrap_or("?"))
        })
        .collect();
    if !frames.is_empty() {
        parts.push(format!("in {}", frames.join(" < ")));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout of a macOS .ips report, cut to the fields read here plus a path and addresses
    /// that must stay out. The frames are made up: neither device's own report was sent.
    fn ips(pid: u32) -> String {
        let header = r#"{"app_name":"httpd","timestamp":"2026-12-22 17:18:28.00 +0200","os_version":"macOS 15.1 (24B83)","bug_type":"309"}"#;
        let body = serde_json::json!({
            "pid": pid,
            "procName": "httpd",
            "procPath": "/Users/USER/Library/httpd",
            "exception": { "type": "EXC_BAD_ACCESS", "signal": "SIGSEGV", "subtype": "KERN_INVALID_ADDRESS at 0x0000000000000010" },
            "faultingThread": 1,
            "threads": [
                { "frames": [{ "imageOffset": 1, "symbol": "idle", "imageIndex": 0 }] },
                { "frames": [
                    { "imageOffset": 4096, "symbol": "ssl_init_Module", "symbolLocation": 12, "imageIndex": 1 },
                    { "imageOffset": 8192, "symbol": "ap_run_post_config", "symbolLocation": 40, "imageIndex": 0 },
                    { "imageOffset": 9, "imageIndex": 7 },
                ] },
            ],
            "usedImages": [{ "name": "httpd", "path": "/Users/USER/Library/httpd" }, { "name": "mod_ssl.so" }],
        });
        format!("{header}\n{}", serde_json::to_string_pretty(&body).unwrap())
    }

    const WANT: &str = "macOS 15.1 (24B83), KERN_INVALID_ADDRESS, in ssl_init_Module (mod_ssl.so) < ap_run_post_config (httpd) < ? (?)";

    #[test]
    fn a_crash_report_names_the_function_without_paths_or_addresses() {
        assert_eq!(summary(&ips(4242), 4242).as_deref(), Some(WANT));
        assert_eq!(summary(&ips(4242), 4243), None, "another process's report");
        let whole = ips(4242);
        assert_eq!(summary(&whole[..whole.len() / 2], 4242), None, "still being written");
        assert_eq!(summary("", 4242), None);
    }

    #[test]
    fn only_a_new_report_of_the_same_program_and_pid_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = Path::new("/x/bin/httpd");
        let dirs = [dir.path().join("missing"), dir.path().to_path_buf()];
        let since = SystemTime::now() - Duration::from_secs(60);
        std::fs::write(dir.path().join("nginx-2026-12-22-171828.ips"), ips(4242)).unwrap();
        std::fs::write(dir.path().join("httpd-2026-12-22-171800.ips"), ips(7)).unwrap();
        assert_eq!(find(&dirs, program, 4242, since), None);
        std::fs::write(dir.path().join("httpd-2026-12-22-171828.ips"), ips(4242)).unwrap();
        assert_eq!(find(&dirs, program, 4242, since).as_deref(), Some(WANT));
        assert_eq!(find(&dirs, program, 4242, SystemTime::now() + Duration::from_secs(60)), None, "an old report");
    }

    /// A real message, verbatim, stays reported with and without the crash report.
    #[test]
    fn the_crash_stays_reported() {
        let reported = "Error occurred in handler for 'envkit:services:setWebServer': Error: apache exited while starting (signal: 11 (SIGSEGV))";
        assert!(!crate::app::error_report::is_benign(reported));
        assert!(!crate::app::error_report::is_benign(&format!("{reported}; macOS crash report: {WANT}")));
    }

    /// A clean exit (any OS) adds nothing and doesn't wait.
    #[tokio::test]
    async fn a_plain_exit_adds_nothing() {
        let status = Ok(std::process::ExitStatus::default());
        assert_eq!(after_crash(&status, Path::new("httpd"), 1, SystemTime::now()).await, "");
    }
}
