//! Settings → Local DNS (Electron's getDnsStatus / flushDnsCache, engine/dns-resolver.ts and
//! shared/resolver-file.ts). EnvKit resolves `.test` through the hosts file; on macOS another
//! tool's `/etc/resolver/<tld>` file can claim the TLD, which is reported (never edited).
//!
//! EnvKit's own wildcard resolver runs on macOS and Windows (dns_resolver.rs; the engine passes
//! its live state). On Linux it is not ported: the state is what Electron's manager reports
//! there (off; `unsupported-platform` with `on`). [`resolver_state`] is that fallback, and it
//! keeps the saved mode (a null `resolver` made the page show the mode as "Auto" right after
//! "On" was saved, #224).
//!
//! The flush runs `ipconfig /flushdns` (Windows) or `dscacheutil -flushcache` + `killall -HUP
//! mDNSResponder` (macOS; with an administrator prompt when the HUP needs root). Linux has
//! nothing to flush (Electron answers `flushed: false`). `ENVKIT_DNS_FLUSH_RECORDER` names a
//! program that gets each command line instead (tests): nothing privileged ever runs there.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

pub const RESOLVER_MARKER: &str = "# managed by EnvKit — do not edit; removed when the EnvKit DNS resolver is disabled";

pub fn resolver_dir() -> PathBuf {
    std::env::var_os("ENVKIT_RESOLVER_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/etc/resolver"))
}

/// parseResolverFile: every `nameserver` with the file's `port` (default 53).
pub fn parse_resolver_file(text: &str) -> Vec<(String, u16)> {
    let (mut addrs, mut port) = (vec![], 53u16);
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        if !k.chars().all(|c| c.is_ascii_alphabetic() || c == '_') {
            continue;
        }
        match k.to_ascii_lowercase().as_str() {
            "nameserver" => addrs.push(v.to_string()),
            "port" => {
                if let Ok(p) = v.parse::<u16>() {
                    if p > 0 {
                        port = p;
                    }
                }
            }
            _ => {}
        }
    }
    addrs.into_iter().map(|a| (a, port)).collect()
}

fn owned_by_envkit(text: &str) -> bool {
    text.lines().next().map(str::trim) == Some(RESOLVER_MARKER) && parse_resolver_file(text).iter().any(|(a, _)| !a.is_empty())
}

/// One resolver file: its path, the domain (file name) and its (address, port) nameservers.
pub type ResolverFile = (PathBuf, String, Vec<(String, u16)>);

/// listResolverFiles minus EnvKit's own, for each file covering `tld`.
pub fn foreign_resolver_files(tld: &str, dir: &Path) -> Vec<ResolverFile> {
    if tld.is_empty() {
        return vec![];
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let t = tld.to_lowercase();
    let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
        .into_iter()
        .filter(|n| !n.starts_with('.') && (n.to_lowercase() == t || n.to_lowercase().ends_with(&format!(".{t}"))))
        .filter_map(|n| {
            let p = dir.join(&n);
            if !p.is_file() {
                return None;
            }
            let body = std::fs::read_to_string(&p).ok()?;
            let ns = parse_resolver_file(&body);
            (!ns.is_empty() && !owned_by_envkit(&body)).then_some((p, n, ns))
        })
        .collect()
}

/// probeDnsServer: one A query for `envkit-dns-probe.test`; any reply counts.
pub fn probe(address: &str, port: u16) -> bool {
    let bind = if address.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
    let Ok(sock) = std::net::UdpSocket::bind(bind) else { return false };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(800)));
    let mut q = vec![0x27, 0x11, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in "envkit-dns-probe.test".split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    let target = if address.contains(':') { format!("[{address}]:{port}") } else { format!("{address}:{port}") };
    if sock.send_to(&q, target).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    sock.recv_from(&mut buf).is_ok()
}

/// EnvKit's own resolver files for `tld` (the classic app's wildcard resolver wrote them).
pub fn own_resolver_files(tld: &str, dir: &Path) -> Vec<ResolverFile> {
    let t = tld.to_lowercase();
    if t.is_empty() {
        return vec![];
    }
    let p = dir.join(&t);
    let Ok(body) = std::fs::read_to_string(&p) else { return vec![] };
    if !owned_by_envkit(&body) {
        return vec![];
    }
    vec![(p, t, parse_resolver_file(&body))]
}

/// findResolverConflicts, plus EnvKit's own file when nothing answers on it: this build doesn't
/// run the classic app's resolver, so a file it left behind (`/etc/resolver/test` → 127.0.0.1:
/// 15353) points at a dead port (#209). Marked `ours`; a live one (the classic app running) is
/// not a problem and isn't listed.
pub fn conflicts(tld: &str, dir: &Path) -> Vec<Value> {
    let entry = |(path, domain, ns): ResolverFile, ours: bool| {
        let servers: Vec<Value> = ns.iter().map(|(a, p)| json!({ "address": a, "port": p, "responding": probe(a, *p) })).collect();
        let dead = servers.iter().all(|s| s["responding"] != json!(true));
        json!({ "path": path, "domain": domain, "nameservers": servers, "dead": dead, "ours": ours })
    };
    let own = own_resolver_files(tld, dir).into_iter().map(|f| entry(f, true)).filter(|c| c["dead"] == json!(true));
    foreign_resolver_files(tld, dir).into_iter().map(|f| entry(f, false)).chain(own).collect()
}

/// resolveDnsResolverEnabled: `auto` is on for macOS only; `on` only where it can run.
pub fn resolver_enabled(mode: &str, platform: &str) -> bool {
    match mode {
        "on" => platform == "darwin" || platform == "win32",
        "off" => false,
        _ => platform == "darwin",
    }
}

/// The manager's state for a resolver that is off (reconcileNow's `!enabled` branch). Where
/// Electron's server would run, the same off state with `error: "not-available"` (not ported).
pub fn resolver_state(mode: Option<&str>, port: Option<u64>, tld: &str, platform: &str) -> Option<Value> {
    let mode = mode.filter(|m| matches!(*m, "on" | "off" | "auto")).unwrap_or("auto");
    let port = port.filter(|p| (1..=65535).contains(p)).unwrap_or(if platform == "win32" { 53 } else { 15353 });
    let error = if resolver_enabled(mode, platform) {
        Some("not-available")
    } else {
        (mode == "on" && platform != "darwin" && platform != "win32").then_some("unsupported-platform")
    };
    Some(json!({ "mode": mode, "enabled": false, "listening": false, "port": port, "tld": tld.trim().to_lowercase(), "osConfigured": false, "error": error }))
}

/// getDnsStatus: conflicts are looked for on macOS only. `mode`/`port` are
/// `general.dns_resolver` / `general.dns_resolver_port`; `live` is the running resolver's state
/// (macOS, dns_resolver.rs), else the saved mode is reported as not running.
pub fn status(tld: &str, mode: Option<&str>, port: Option<u64>, live: Option<Value>) -> Value {
    let platform = crate::base::broker_protocol::node_platform();
    let dir = resolver_dir();
    let conflicts = if platform == "darwin" { conflicts(tld, &dir) } else { vec![] };
    let resolver = live.or_else(|| resolver_state(mode, port, tld, platform));
    json!({ "platform": platform, "tld": tld, "resolverDir": dir, "conflicts": conflicts, "resolver": resolver })
}

/// One command of the flush: true when it ran and succeeded (or the recorder took it).
fn run(argv: &[&str]) -> bool {
    if let Some(rec) = std::env::var_os("ENVKIT_DNS_FLUSH_RECORDER").filter(|v| !v.is_empty()) {
        let line = format!("dns-flush {}", argv.join(" "));
        return crate::base::process::std_command(rec).arg(line).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    }
    crate::base::process::std_command(argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// flushDns(elevate = true): the user asked for it (Settings → Local DNS), so on macOS it may
/// show the administrator prompt.
pub fn flush() -> bool {
    flush_with(std::env::consts::OS, true, &mut run)
}

/// flushDns(elevate = false): a flush the app does on its own (after a share starts). It never
/// shows the administrator prompt: on macOS, unelevated, it clears what it can and gives up on
/// the mDNSResponder HUP (#246: every Your own domain share asked for the password).
pub fn flush_background() -> bool {
    flush_with(std::env::consts::OS, false, &mut run)
}

/// The flush on `os`, each command through `run` (the tests record them).
fn flush_with(os: &str, elevate: bool, run: &mut dyn FnMut(&[&str]) -> bool) -> bool {
    match os {
        "windows" => run(&["ipconfig", "/flushdns"]),
        "macos" => {
            // Harmless on its own; the HUP is the step that matters.
            let _ = run(&["dscacheutil", "-flushcache"]);
            if run(&["killall", "-HUP", "mDNSResponder"]) {
                return true;
            }
            if !elevate {
                return false;
            }
            // Unelevated, mDNSResponder belongs to root: ask once, as the helper does.
            run(&["osascript", "-e", "do shell script \"dscacheutil -flushcache; killall -HUP mDNSResponder\" with administrator privileges"])
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands a macOS flush runs, unelevated (killall can't signal root's mDNSResponder).
    fn mac_flush(elevate: bool) -> (bool, Vec<String>) {
        let mut ran = Vec::new();
        let ok = flush_with("macos", elevate, &mut |argv: &[&str]| {
            ran.push(argv.join(" "));
            argv[0] == "osascript"
        });
        (ok, ran)
    }

    #[test]
    fn a_share_start_flush_never_asks_for_the_admin_password() {
        // #246: "EnvKit on macOS asks for this permission every time I share a site using the
        // CloudFlare sharing tunnel." The dialog: Allow administrator access for a script started
        // by "envkitd"? Classic's flushDns(elevate = false) never prompted after a share.
        let (ok, ran) = mac_flush(false);
        assert!(!ok);
        assert!(ran.iter().all(|c| !c.starts_with("osascript")), "a background flush ran {ran:?}");
        // The Settings → Local DNS button still asks, once.
        let (ok, ran) = mac_flush(true);
        assert!(ok);
        assert_eq!(ran.iter().filter(|c| c.starts_with("osascript")).count(), 1);
    }

    #[test]
    fn resolver_files() {
        assert_eq!(parse_resolver_file("# x\nnameserver 127.0.0.1\nport 5353\nnameserver ::1\n"), vec![("127.0.0.1".into(), 5353), ("::1".into(), 5353)]);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("test"), "nameserver 127.0.0.1\nport 1\n").unwrap();
        std::fs::write(d.path().join("app.test"), format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\nport 53\n")).unwrap();
        std::fs::write(d.path().join("other"), "nameserver 1.1.1.1\n").unwrap();
        std::fs::write(d.path().join("empty.test"), "# nothing\n").unwrap();
        let found = foreign_resolver_files("test", d.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, "test");
        let c = conflicts("test", d.path());
        assert_eq!(c[0]["nameservers"][0]["port"], json!(1));
        assert_eq!(c[0]["dead"], json!(true));
        assert_eq!(c[0]["ours"], json!(false));
        assert_eq!(c.len(), 1, "app.test is EnvKit's but not the TLD's own file");
        // The classic app's own /etc/resolver/test, nothing listening on it any more (#209).
        std::fs::write(d.path().join("test"), format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\nport 1\n")).unwrap();
        let c = conflicts("test", d.path());
        assert_eq!(c.len(), 1);
        assert_eq!((c[0]["ours"].clone(), c[0]["dead"].clone(), c[0]["domain"].clone()), (json!(true), json!(true), json!("test")));
    }

    #[test]
    fn resolver_state_when_off() {
        assert_eq!(resolver_state(None, None, "test", "darwin").unwrap()["error"], json!("not-available"));
        assert_eq!(resolver_state(Some("off"), None, "test", "darwin").unwrap()["error"], json!(null));
        assert_eq!(resolver_state(None, None, "Test", "linux"), Some(json!({"mode": "auto", "enabled": false, "listening": false, "port": 15353, "tld": "test", "osConfigured": false, "error": null})));
        assert_eq!(resolver_state(Some("on"), Some(5300), "test", "linux").unwrap()["error"], json!("unsupported-platform"));
        assert_eq!(resolver_state(Some("off"), None, "test", "win32").unwrap()["port"], json!(53));
    }

    /// #224: "Settings → Local DNS → set the wildcard resolver to On. Go to another page, then
    /// come back to Settings. … The setting shows "Auto" again. config.toml still has
    /// dns_resolver = "on"". The page shows `resolver.mode`, so the saved mode must come back.
    #[test]
    fn a_saved_on_comes_back_as_on_on_windows() {
        let r = resolver_state(Some("on"), None, "test", "win32").unwrap();
        assert_eq!(r, json!({"mode": "on", "enabled": false, "listening": false, "port": 53, "tld": "test", "osConfigured": false, "error": "not-available"}));
        assert_eq!(status("test", Some("on"), None, None)["resolver"]["mode"], json!("on"));
    }

    #[test]
    fn a_live_server_answers_the_probe() {
        let srv = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = srv.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 512];
            if let Ok((n, from)) = srv.recv_from(&mut b) {
                let _ = srv.send_to(&b[..n], from);
            }
        });
        assert!(probe("127.0.0.1", port));
        t.join().unwrap();
    }
}
