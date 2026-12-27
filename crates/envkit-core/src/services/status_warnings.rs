//! The Dashboard's warnings list (Electron's Orchestrator.status() `warnings`): Windows Smart App
//! Control on (src/engine/smart-app-control.ts, SMART_APP_CONTROL_WARNING in orchestrator.ts) and
//! HTTPS not trusted yet. The in-memory "things EnvKit fixed on its own" notices and the
//! install-folder warning (a packaged NSIS install only) have no counterpart here.

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SMART_APP_CONTROL_WARNING: &str = "Windows Smart App Control is on. It blocks programs and DLLs that aren't signed by a trusted publisher, which includes parts of the PHP, Node.js and other runtimes EnvKit installs, so services or tools using them may fail. If something doesn't start, turn Smart App Control off in Windows Security → App & browser control. Windows only lets you turn it back on by resetting or reinstalling Windows.";
pub const HTTPS_UNTRUSTED_WARNING: &str = "HTTPS is not trusted yet. Open Settings → HTTPS and click “Trust SSL certificate” (UAC prompt), then restart your browser.";

/// parseSmartAppControlQuery: `VerifiedAndReputablePolicyState REG_DWORD 0x1` → on.
pub fn smart_app_control_on(reg_output: &str) -> bool {
    reg_output.lines().any(|l| {
        let mut it = l.split_whitespace();
        it.next().is_some_and(|k| k.eq_ignore_ascii_case("VerifiedAndReputablePolicyState"))
            && it.next().is_some_and(|t| t.eq_ignore_ascii_case("REG_DWORD"))
            && it.next().and_then(|v| v.strip_prefix("0x").or_else(|| v.strip_prefix("0X"))).and_then(|h| u32::from_str_radix(h, 16).ok()) == Some(1)
    })
}

/// The last Smart App Control answer and when it was read (Electron re-reads it every 10 min).
static SAC: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
static SAC_READING: Mutex<bool> = Mutex::new(false);

/// Smart App Control state from the cache: read once on first use, then a stale entry (10 min) is
/// refreshed on a background thread so a status never waits on reg.exe again.
fn sac_cached() -> bool {
    if !cfg!(windows) {
        return false;
    }
    let cached = match SAC.lock() {
        Ok(g) => *g,
        Err(_) => return false,
    };
    // The first read is synchronous (one short reg.exe query), so the launch's status already
    // carries the warning; later refreshes happen in the background.
    let Some((at, on)) = cached else {
        let state = smart_app_control_on(&read_policy());
        if let Ok(mut g) = SAC.lock() {
            *g = Some((Instant::now(), state));
        }
        return state;
    };
    let fresh = at.elapsed() < Duration::from_secs(600);
    if !fresh {
        let mut reading = match SAC_READING.lock() {
            Ok(r) => r,
            Err(_) => return on,
        };
        if !*reading {
            *reading = true;
            std::thread::spawn(|| {
                let state = smart_app_control_on(&read_policy());
                if let Ok(mut g) = SAC.lock() {
                    *g = Some((Instant::now(), state));
                }
                if let Ok(mut r) = SAC_READING.lock() {
                    *r = false;
                }
            });
        }
    }
    on
}

#[cfg(windows)]
pub(crate) fn read_policy() -> String {
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    crate::base::process::std_command(root.join("System32").join("reg.exe"))
        .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy", "/v", "VerifiedAndReputablePolicyState"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(not(windows))]
pub(crate) fn read_policy() -> String {
    String::new()
}

/// Electron's order: Smart App Control first, then HTTPS. `ca_trusted` is None where this build
/// can't read the trust store (macOS: no keychain check yet), so no false warning is shown there.
pub fn warnings(ca_trusted: Option<bool>) -> Vec<&'static str> {
    let mut out = vec![];
    if sac_cached() {
        out.push(SMART_APP_CONTROL_WARNING);
    }
    if ca_trusted == Some(false) {
        out.push(HTTPS_UNTRUSTED_WARNING);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reg_query() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\CI\\Policy\r\n    VerifiedAndReputablePolicyState    REG_DWORD    0x1\r\n";
        assert!(smart_app_control_on(out));
        assert!(!smart_app_control_on(&out.replace("0x1", "0x0")));
        assert!(!smart_app_control_on(&out.replace("0x1", "0x2")));
        assert!(!smart_app_control_on(""));
    }

    #[test]
    fn https_warning_only_when_untrusted() {
        assert!(warnings(Some(false)).contains(&HTTPS_UNTRUSTED_WARNING));
        assert!(!warnings(Some(true)).contains(&HTTPS_UNTRUSTED_WARNING));
        assert!(!warnings(None).contains(&HTTPS_UNTRUSTED_WARNING));
    }
}
