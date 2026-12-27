//! EnvKit's loopback DNS responder for the site TLD (macOS and Windows), the classic app's
//! engine/dns/{codec,server,policy,manager}.ts in small.
//!
//! Why: on macOS every hosts-file write needs the administrator password, and a hosts write
//! happened for every new name (a site added or renamed, phpMyAdmin or pgAdmin installed, a TLD
//! change). With `/etc/resolver/<tld>` pointing at this responder, the system resolver sends
//! every name under the TLD here and gets 127.0.0.1 / ::1 back: the password is asked once, when
//! that file is written (helper verb `resolver-set`), and again only when the TLD or the port
//! changes or the resolver is turned off (Laravel Valet and Herd work the same way).
//!
//! Who honours `/etc/resolver/<tld>` (scoped resolvers, `man 5 resolver`): everything that
//! resolves through the system (getaddrinfo → mDNSResponder): Safari, curl, PHP, Node, Python,
//! Go's cgo resolver, and Chrome/Edge/Firefox with their default settings (they use the system
//! resolver on macOS unless "secure DNS"/DNS-over-HTTPS is forced on, or Firefox's network.trr
//! mode 3). Known exceptions: `dig` and `nslookup` talk to the DNS servers directly and ignore
//! scoped resolvers (`dscacheutil -q host -a name x.test` shows what apps see); a VPN or
//! profile that installs its own DNS for every domain can win; tools with their own resolver
//! (Go's pure-Go resolver with CGO_ENABLED=0, some Java setups) only read /etc/hosts and
//! /etc/resolv.conf. For those the hosts block keeps working: names already in it stay there.
//!
//! The responder: UDP on 127.0.0.1 (and ::1 when the machine has it) on an unprivileged port
//! (default 15353, `general.dns_resolver_port`; never 5353, which is mDNS). It answers A
//! (127.0.0.1) and AAAA (::1) for the TLD and every name under it, NODATA for other types there,
//! and REFUSED for anything else (it is not a recursive resolver: the OS only sends it the TLD).
//! One task per socket, blocked on `recv_from`: nothing runs while nobody asks.
//!
//! The decision of what to do on a hosts sync ([`decide`], [`plan_steps`]) is pure and tested on
//! every OS; the engine (engine.rs `sync_hosts_with`) gathers the facts on macOS and runs the
//! helper. Linux keeps the hosts file alone, as before.
//!
//! Windows (#224; the classic app's dns-nrpt.ts): an NRPT rule (Name Resolution Policy Table,
//! helper verbs `nrpt-set` / `nrpt-remove` / `nrpt-clear`, envkit-helper nrpt.rs) sends every
//! `.<tld>` lookup to 127.0.0.1. An NRPT rule can't name a port, so the responder answers on
//! 127.0.0.1:53 (and ::1:53) there, whatever `general.dns_resolver_port` says. Port 53 may be
//! someone else's: before binding, a DNS query to 127.0.0.1:53 and ::1:53 must go unanswered (a
//! wildcard listener that doesn't answer loopback, like Internet Connection Sharing's DNS proxy
//! on 0.0.0.0:53, is not in the way; a local DNS server that answers is never shadowed), and a
//! failed bind is reported with the programs on the port (`port-taken`); nothing is stopped.
//! The hosts file stays as it was: every site name is still written there (the DNS Client reads
//! it before any NRPT rule), so plain names work with the resolver off, the app closed, or the
//! rule ignored (Group Policy NRPT rules make Windows ignore every local one: `policy-nrpt`).
//! `auto` is off on Windows, as in the classic app; `on` asks for the administrator once, when
//! the rule is added (Settings → Local DNS), and again only to remove or move it.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use serde_json::{json, Value};

use crate::os::hosts_file::HostsPlan;
use crate::base::sync::Lock;

pub const DEFAULT_PORT: u16 = 15353;
/// The responder's port on Windows: an NRPT rule always queries port 53.
pub const WINDOWS_PORT: u16 = 53;
const TTL: u32 = 60;
const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const TYPE_ANY: u16 = 255;
const CLASS_IN: u16 = 1;
const RCODE_FORMERR: u16 = 1;
const RCODE_NOTIMP: u16 = 4;
const RCODE_REFUSED: u16 = 5;

/// `name` is the zone apex or under it (`x.test.example.com` is not in `test`).
pub fn in_zone(name: &str, tld: &str) -> bool {
    let n = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let z = tld.trim().trim_matches('.').to_ascii_lowercase();
    !z.is_empty() && (n == z || n.ends_with(&format!(".{z}")))
}

/// The reply to one DNS query for zone `tld`, or None for something that isn't a query (a reply,
/// fewer than 12 bytes): never answered, so two responders can't loop.
pub fn respond(query: &[u8], tld: &str) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([query[2], query[3]]);
    if flags & 0x8000 != 0 {
        return None;
    }
    let opcode = (flags >> 11) & 0xF;
    let header = |rcode: u16, qd: u16, an: u16| {
        let f = 0x8000 | (opcode << 11) | 0x0400 | (flags & 0x0100) | rcode;
        let mut h = vec![query[0], query[1]];
        for v in [f, qd, an, 0, 0] {
            h.extend_from_slice(&v.to_be_bytes());
        }
        h
    };
    if opcode != 0 {
        return Some(header(RCODE_NOTIMP, 0, 0));
    }
    if u16::from_be_bytes([query[4], query[5]]) != 1 {
        return Some(header(RCODE_FORMERR, 0, 0));
    }
    // The question: labels (no compression in a question), then type and class.
    let mut i = 12;
    let mut labels: Vec<String> = vec![];
    loop {
        let Some(&len) = query.get(i) else { return Some(header(RCODE_FORMERR, 0, 0)) };
        i += 1;
        if len == 0 {
            break;
        }
        let Some(label) = query.get(i..i + len as usize).filter(|_| len & 0xC0 == 0) else { return Some(header(RCODE_FORMERR, 0, 0)) };
        i += len as usize;
        if i - 12 > 255 {
            return Some(header(RCODE_FORMERR, 0, 0));
        }
        labels.push(String::from_utf8_lossy(label).to_ascii_lowercase());
    }
    let Some(tc) = query.get(i..i + 4) else { return Some(header(RCODE_FORMERR, 0, 0)) };
    let (qtype, qclass) = (u16::from_be_bytes([tc[0], tc[1]]), u16::from_be_bytes([tc[2], tc[3]]));
    i += 4;
    let question = &query[12..i];
    let name = labels.join(".");
    if (qclass != CLASS_IN && qclass != TYPE_ANY) || !in_zone(&name, tld) {
        let mut r = header(RCODE_REFUSED, 1, 0);
        r.extend_from_slice(question);
        return Some(r);
    }
    let mut answers: Vec<(u16, Vec<u8>)> = vec![];
    if qtype == TYPE_A || qtype == TYPE_ANY {
        answers.push((TYPE_A, Ipv4Addr::LOCALHOST.octets().to_vec()));
    }
    if qtype == TYPE_AAAA || qtype == TYPE_ANY {
        answers.push((TYPE_AAAA, Ipv6Addr::LOCALHOST.octets().to_vec()));
    }
    let mut r = header(0, 1, answers.len() as u16);
    r.extend_from_slice(question);
    for (t, data) in answers {
        // The name is a pointer to the question's (offset 12).
        r.extend_from_slice(&[0xC0, 0x0C]);
        r.extend_from_slice(&t.to_be_bytes());
        r.extend_from_slice(&CLASS_IN.to_be_bytes());
        r.extend_from_slice(&TTL.to_be_bytes());
        r.extend_from_slice(&(data.len() as u16).to_be_bytes());
        r.extend_from_slice(&data);
    }
    Some(r)
}

// ── the responder ─────────────────────────────────────────────────────────

/// The listening responder: one task per socket, stopped when dropped.
pub struct Responder {
    port: u16,
    zone: Arc<RwLock<String>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Responder {
    /// Binds 127.0.0.1:`port` (required; 0 = any, for tests) and ::1 on the same port (when the
    /// machine has IPv6 loopback). Needs a tokio runtime.
    pub fn bind(port: u16, tld: &str) -> std::io::Result<Self> {
        let v4 = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = v4.local_addr()?.port();
        let v6 = std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, port)).ok();
        let zone = Arc::new(RwLock::new(tld.to_string()));
        let mut tasks = vec![];
        for sock in std::iter::once(v4).chain(v6) {
            sock.set_nonblocking(true)?;
            let sock = tokio::net::UdpSocket::from_std(sock)?;
            tasks.push(tokio::spawn(serve(sock, zone.clone())));
        }
        Ok(Self { port, zone, tasks })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set_tld(&self, tld: &str) {
        let mut z = self.zone.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *z != tld {
            *z = tld.to_string();
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

async fn serve(sock: tokio::net::UdpSocket, zone: Arc<RwLock<String>>) {
    let mut buf = [0u8; 1500];
    loop {
        match sock.recv_from(&mut buf).await {
            Ok((n, from)) => {
                let tld = zone.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                if let Some(reply) = respond(&buf[..n], &tld) {
                    let _ = sock.send_to(&reply, from).await;
                }
            }
            // An ICMP "port unreachable" for an earlier reply surfaces here on some systems:
            // not fatal. A short pause keeps a persistent error from spinning.
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
        }
    }
}

// ── what /etc/resolver says ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FileState {
    #[default]
    Missing,
    /// EnvKit's own file: its nameserver and port.
    Ours(String, u16),
    /// Another tool's (Valet, Herd, dnsmasq): never touched.
    Foreign,
}

/// `<dir>/<tld>` as [`FileState`] (read without privileges: /etc/resolver is world-readable).
pub fn file_state(dir: &Path, tld: &str) -> FileState {
    if envkit_helper::validate_resolver_tld(tld).is_err() {
        return FileState::Missing;
    }
    match std::fs::read_to_string(dir.join(tld)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
        Err(_) => FileState::Foreign,
        Ok(text) => match envkit_helper::parse_owned_resolver_file(&text) {
            Some((ns, port)) => FileState::Ours(ns, port),
            None => FileState::Foreign,
        },
    }
}

/// The TLD EnvKit pointed /etc/resolver at last (`<data>/dns-resolver.json`), so a TLD change or
/// turning the resolver off removes that file too.
pub fn read_applied(state: &Path) -> Option<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(state).ok()?).ok()?;
    v["tld"].as_str().map(str::to_string)
}

pub fn write_applied(state: &Path, tld: &str, port: u16) {
    if let Err(e) = crate::base::atomic::write_atomic(state, format!("{}\n", json!({ "tld": tld, "port": port })).as_bytes()) {
        tracing::warn!("dns resolver: could not record {}: {e}", state.display());
    }
}

pub fn clear_applied(state: &Path) {
    let _ = std::fs::remove_file(state);
}

pub fn state_file(data_root: &Path) -> PathBuf {
    data_root.join("dns-resolver.json")
}

/// `general.dns_resolver_port`, when it is one the helper takes; else the default.
pub fn port_setting(raw: Option<u64>) -> u16 {
    raw.and_then(|p| u16::try_from(p).ok()).filter(|p| envkit_helper::validate_resolver_port(*p).is_ok()).unwrap_or(DEFAULT_PORT)
}

// ── the decision ──────────────────────────────────────────────────────────

/// What a hosts sync knows about the resolver.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The mode resolves to on here (auto/on on macOS) and the TLD can have a resolver file.
    pub enabled: bool,
    /// The responder listens on `port`.
    pub listening: bool,
    pub tld: String,
    pub port: u16,
    /// `/etc/resolver/<tld>`.
    pub file: FileState,
    /// Another TLD whose resolver file EnvKit wrote and still owns (the TLD changed since).
    pub applied: Option<String>,
    /// A `resolver-set` failed this session (not a cancelled prompt): don't try again until
    /// the daemon restarts or the setting changes.
    pub gave_up: bool,
    /// Windows: Group Policy has NRPT rules, so Windows ignores EnvKit's local one.
    pub managed_by_policy: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decision {
    /// Names under the TLD resolve through the responder now.
    pub serves: bool,
    /// `resolver-set <tld> <port>` would make it so.
    pub set: bool,
    /// TLDs whose EnvKit resolver file should go.
    pub remove: Vec<String>,
    /// Why it doesn't serve (the Settings → Local DNS line), when it doesn't.
    pub error: Option<&'static str>,
}

pub fn decide(f: &Facts) -> Decision {
    let mut d = Decision { remove: f.applied.iter().filter(|t| **t != f.tld).cloned().collect(), ..Default::default() };
    if !f.enabled {
        if matches!(f.file, FileState::Ours(..)) {
            d.remove.push(f.tld.clone());
        }
        return d;
    }
    match &f.file {
        FileState::Foreign => d.error = Some("foreign-resolver"),
        // The engine reports why it couldn't bind; the file (if any) stays for the next launch.
        _ if !f.listening => {}
        FileState::Ours(ns, p) if *p == f.port && ns == envkit_helper::RESOLVER_NAMESERVER => d.serves = true,
        _ if f.gave_up => d.error = Some("helper-failed"),
        _ => {
            d.set = true;
            d.error = Some("needs-elevation");
        }
    }
    d
}

/// The privileged work of one sync, run in ONE administrator prompt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Steps {
    /// Helper verbs for /etc/resolver (`resolver-remove`, `resolver-set`), first.
    pub resolver: Vec<Vec<String>>,
    /// The hosts write, when one is needed.
    pub hosts: Option<HostsPlan>,
    /// After these steps the responder answers the names under the TLD.
    pub served: bool,
}

impl Steps {
    pub fn is_empty(&self) -> bool {
        self.resolver.is_empty() && self.hosts.is_none()
    }
}

/// What to run for this sync. `needs(plan)`: the hosts file lacks a write for `plan` (a name
/// missing, a stale one to prune). The rule: the resolver never asks for the password on its
/// own during routine work; its setup rides along with a hosts write that was going to ask
/// anyway (the first new site after install, a TLD change), or runs when the user changed the
/// setting (`explicit`).
pub fn plan_steps(d: &Decision, full: &HostsPlan, tld: &str, port: u16, needs: &dyn Fn(&HostsPlan) -> bool, explicit: bool) -> Steps {
    let mut cmds: Vec<Vec<String>> = d.remove.iter().map(|t| vec!["resolver-remove".to_string(), t.clone()]).collect();
    if d.set {
        cmds.push(vec!["resolver-set".to_string(), tld.to_string(), port.to_string()]);
    }
    let served_plan = full.served_by_resolver(tld);
    if d.set {
        // Set up now only when a prompt comes anyway; otherwise wait (no prompt today).
        if !needs(full) && !explicit {
            return Steps::default();
        }
        let hosts = needs(&served_plan).then_some(served_plan);
        return Steps { resolver: cmds, hosts, served: true };
    }
    let (plan, served) = if d.serves { (served_plan, true) } else { (full.clone(), false) };
    let hosts = needs(&plan).then_some(plan);
    let run = !cmds.is_empty() && (hosts.is_some() || explicit);
    Steps { resolver: if run { cmds } else { vec![] }, hosts, served }
}

/// Whether hosts lines nobody wants any more (`stale`) are worth a write: always, except names
/// under the TLD the responder serves (`zone`), which resolve to loopback either way.
pub fn stale_matters(stale: &[String], zone: Option<&str>) -> bool {
    stale.iter().any(|n| !zone.is_some_and(|z| in_zone(n, z)))
}

// ── Windows: the NRPT rule ────────────────────────────────────────────────

/// What the NRPT says about `.<tld>`, as a [`FileState`]: EnvKit's exact rule is
/// `Ours(127.0.0.1, 53)`; another tool's rule for the namespace is `Foreign`.
pub fn nrpt_state(rules: &[envkit_helper::NrptRule], tld: &str) -> FileState {
    let ns = envkit_helper::nrpt_namespace(tld);
    let covers = |r: &envkit_helper::NrptRule| r.namespaces.iter().any(|n| n.eq_ignore_ascii_case(&ns));
    if rules.iter().any(|r| !r.is_ours() && covers(r)) {
        return FileState::Foreign;
    }
    match rules.iter().find(|r| r.is_ours() && covers(r) && r.namespaces.len() == 1) {
        Some(r) if r.servers == [envkit_helper::RESOLVER_NAMESERVER] => FileState::Ours(r.servers[0].clone(), WINDOWS_PORT),
        // EnvKit's, but not the rule it writes now: `nrpt-set` replaces it.
        Some(_) => FileState::Ours(String::new(), 0),
        None => FileState::Missing,
    }
}

/// Another TLD EnvKit still has an NRPT rule for (the TLD changed since).
pub fn nrpt_applied(rules: &[envkit_helper::NrptRule], tld: &str) -> Option<String> {
    let ns = envkit_helper::nrpt_namespace(tld);
    rules.iter().filter(|r| r.is_ours()).flat_map(|r| r.namespaces.iter()).find(|n| !n.eq_ignore_ascii_case(&ns)).map(|n| n.trim_start_matches('.').to_ascii_lowercase())
}

/// A rule EnvKit left while the resolver is off (envkit-releases#224 follow-up): the classic
/// app's `.test` rule (same "EnvKit" comment) after moving to this build, or one for a TLD used
/// before. `.test` then goes to 127.0.0.1:53 with nothing answering there. A routine sync removes
/// it only when envkitd is elevated already (no prompt), so Settings → Local DNS offers a Remove
/// button (`dns.cleanLeftover`, one UAC prompt); nothing asks on its own.
pub fn leftover(f: &Facts) -> bool {
    !f.enabled && !decide(f).remove.is_empty()
}

/// The one helper verb a Windows sync runs (one UAC prompt), if any: `nrpt-set <tld>` (adds the
/// rule and drops EnvKit's rules for other TLDs), `nrpt-clear` (resolver off), or
/// `nrpt-remove <old>` (a TLD change while the responder can't listen).
pub fn windows_verb(f: &Facts, d: &Decision) -> Option<Vec<String>> {
    if d.set || (f.enabled && f.listening && !d.remove.is_empty() && f.file != FileState::Foreign) {
        return Some(vec!["nrpt-set".into(), f.tld.clone()]);
    }
    if !f.enabled && !d.remove.is_empty() {
        return Some(vec!["nrpt-clear".into()]);
    }
    d.remove.first().map(|t| vec!["nrpt-remove".into(), t.clone()])
}

/// The pids with a UDP socket on `port` bound to one of `addrs` (`127.0.0.1`, `[::1]`, `0.0.0.0`,
/// `[::]`) in `netstat -ano` output.
pub fn udp_owners(netstat: &str, port: u16, addrs: &[&str]) -> Vec<u32> {
    let mut pids = vec![];
    for line in netstat.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let [proto, local, _, pid] = cols[..] else { continue };
        if !proto.eq_ignore_ascii_case("UDP") {
            continue;
        }
        let Some((addr, p)) = local.rsplit_once(':') else { continue };
        if p.parse::<u16>().ok() != Some(port) || !addrs.contains(&addr) {
            continue;
        }
        if let Ok(pid) = pid.parse::<u32>() {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
    }
    pids
}

/// "name (pid N), …" for the programs on UDP `port` other than this one (Windows), for the
/// `port-taken` line: those bound to loopback itself, else those on every address (a wildcard
/// listener that doesn't answer loopback, like Internet Connection Sharing's, is named only
/// when nothing else is there); empty when none can be named.
#[cfg(windows)]
fn port_owners(port: u16) -> String {
    let run = |cmd: &str, args: &[&str]| crate::base::process::std_command(cmd).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let me = std::process::id();
    let table = format!("{}\n{}", run("netstat", &["-ano", "-p", "UDP"]), run("netstat", &["-ano", "-p", "UDPv6"]));
    let loopback = udp_owners(&table, port, &["127.0.0.1", "[::1]"]);
    let pids = if loopback.iter().any(|p| *p != me) { loopback } else { udp_owners(&table, port, &["0.0.0.0", "[::]"]) };
    pids.into_iter()
        .filter(|p| *p != me)
        .fold(vec![], |mut acc: Vec<u32>, p| {
            if !acc.contains(&p) {
                acc.push(p);
            }
            acc
        })
        .into_iter()
        .map(|pid| {
            let csv = run("tasklist", &["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH", "/SVC"]);
            let mut f = csv.lines().next().unwrap_or("").split("\",\"").map(|c| c.trim_matches('"').trim());
            match (f.next().filter(|n| !n.is_empty() && !n.starts_with("INFO")), f.nth(1)) {
                (Some(name), Some(svc)) if svc != "N/A" && !svc.is_empty() => format!("{name} ({svc}, pid {pid})"),
                (Some(name), _) => format!("{name} (pid {pid})"),
                (None, _) => format!("pid {pid}"),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// ── the engine's part ─────────────────────────────────────────────────────

/// The responder and what this session learned (held by the engine).
#[derive(Default)]
pub struct Manager {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    responder: Option<Responder>,
    /// Why the responder isn't listening: (`port-taken` | `bind-failed`, detail).
    bind_error: Option<(&'static str, String)>,
    /// When that failure happened, for which port and TLD (a different one is tried at once).
    failed_at: Option<(std::time::Instant, u16, String)>,
    /// A failed `resolver-set` (helper error): no retry this session.
    helper_error: Option<String>,
}

/// How long a failed start (port taken, bind failed) is remembered before the probes run again.
const FAILURE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs blocking work (probes, netstat, tasklist) without stalling the async runtime's workers.
#[cfg(windows)]
fn blocking<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => tokio::task::block_in_place(f),
        _ => f(),
    }
}

impl Manager {
    /// Starts, moves or stops the responder (no privileges, no prompt). True when it listens.
    /// A failed start is remembered for [`FAILURE_TTL`] (per port and TLD), and the slow probes
    /// run outside the lock, so Settings polling this never repeats them or blocks other callers.
    pub fn ensure(&self, enabled: bool, port: u16, tld: &str) -> bool {
        {
            let mut g = self.inner.guard();
            if !enabled {
                g.responder = None;
                g.bind_error = None;
                g.failed_at = None;
                return false;
            }
            if let Some(r) = g.responder.as_ref().filter(|r| r.port() == port) {
                r.set_tld(tld);
                return true;
            }
            g.responder = None;
            if tokio::runtime::Handle::try_current().is_err() {
                return false;
            }
            if g.bind_error.is_some() && g.failed_at.as_ref().is_some_and(|(t, p, l)| *p == port && l == tld && t.elapsed() < FAILURE_TTL) {
                return false;
            }
        }
        // Windows binds port 53, where another DNS server may live: one that answers on loopback
        // is left alone (binding 127.0.0.1 next to its 0.0.0.0 would take its loopback queries).
        #[cfg(windows)]
        if let Some(addr) = ["127.0.0.1", "::1"].into_iter().find(|a| blocking(|| crate::os::dns_status::probe(a, port))) {
            let who = blocking(|| port_owners(port));
            let detail = format!("another DNS server answers on {addr} port {port}{}", if who.is_empty() { String::new() } else { format!(": {who}") });
            tracing::warn!("dns resolver: not listening: {detail}");
            self.fail(port, tld, "port-taken", detail);
            return false;
        }
        let bound = Responder::bind(port, tld);
        let mut g = self.inner.guard();
        if let Some(r) = g.responder.as_ref().filter(|r| r.port() == port) {
            // A concurrent caller bound first.
            r.set_tld(tld);
            return true;
        }
        match bound {
            Ok(r) => {
                tracing::info!("dns resolver: answering .{tld} on 127.0.0.1:{port}");
                g.responder = Some(r);
                g.bind_error = None;
                g.failed_at = None;
                true
            }
            Err(e) => {
                drop(g);
                let kind = if e.kind() == std::io::ErrorKind::AddrInUse { "port-taken" } else { "bind-failed" };
                tracing::warn!("dns resolver: could not listen on 127.0.0.1:{port} ({kind}): {e}");
                #[cfg(windows)]
                let e = match blocking(|| port_owners(port)) {
                    who if kind == "port-taken" && !who.is_empty() => format!("{e} ({who})"),
                    _ => e.to_string(),
                };
                self.fail(port, tld, kind, e.to_string());
                false
            }
        }
    }

    fn fail(&self, port: u16, tld: &str, kind: &'static str, detail: String) {
        let mut g = self.inner.guard();
        g.bind_error = Some((kind, detail));
        g.failed_at = Some((std::time::Instant::now(), port, tld.to_string()));
    }

    pub fn listening(&self) -> bool {
        self.inner.guard().responder.is_some()
    }

    pub fn gave_up(&self) -> bool {
        self.inner.guard().helper_error.is_some()
    }

    pub fn give_up(&self, why: &str) {
        self.inner.guard().helper_error = Some(why.to_string());
    }

    /// The user asked again, and the last try only ran out of time: the helper may be tried again.
    pub fn forget_timeout(&self) {
        let mut g = self.inner.guard();
        if g.helper_error.as_deref().is_some_and(crate::os::elevated_wait::is_timeout) {
            g.helper_error = None;
        }
    }

    /// A setting changed: the helper may be tried again.
    pub fn reset(&self) {
        self.inner.guard().helper_error = None;
    }

    /// Settings → Local DNS's `resolver` (the classic app's DnsResolverState).
    pub fn state(&self, mode: &str, f: &Facts) -> Value {
        let g = self.inner.guard();
        let d = decide(f);
        let os_configured = matches!(&f.file, FileState::Ours(_, p) if *p == f.port);
        let (error, detail) = match (&g.bind_error, d.error) {
            _ if !f.enabled => (None, None),
            (Some((kind, e)), _) => (Some(*kind), Some(e.clone())),
            // Nobody knows whether that one failed. The rule isn't there yet; once it lands, `serves`.
            (None, Some("helper-failed")) if g.helper_error.as_deref().is_some_and(crate::os::elevated_wait::is_timeout) => (Some("needs-elevation"), None),
            (None, Some("helper-failed")) => (Some("helper-failed"), g.helper_error.clone()),
            (None, _) if f.managed_by_policy => (Some("policy-nrpt"), None),
            (None, e) => (e, None),
        };
        let mut v = json!({ "mode": mode, "enabled": f.enabled, "listening": g.responder.is_some(), "port": f.port, "tld": f.tld, "osConfigured": os_configured, "error": error, "leftover": cfg!(windows) && leftover(f) });
        if let Some(d) = detail {
            v["detail"] = json!(d);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
        let mut q = id.to_be_bytes().to_vec();
        q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
        for l in name.split('.') {
            q.push(l.len() as u8);
            q.extend_from_slice(l.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&CLASS_IN.to_be_bytes());
        q
    }

    fn rcode(r: &[u8]) -> u16 {
        u16::from_be_bytes([r[2], r[3]]) & 0xF
    }
    fn ancount(r: &[u8]) -> u16 {
        u16::from_be_bytes([r[6], r[7]])
    }
    /// The rdata of the answers, in order.
    fn rdata(r: &[u8], qlen: usize) -> Vec<Vec<u8>> {
        let mut i = qlen;
        let mut out = vec![];
        for _ in 0..ancount(r) {
            let len = u16::from_be_bytes([r[i + 10], r[i + 11]]) as usize;
            out.push(r[i + 12..i + 12 + len].to_vec());
            i += 12 + len;
        }
        out
    }

    #[test]
    fn answers_loopback_for_the_tld_and_every_name_under_it() {
        for name in ["shop.test", "API.Shop.TEST", "test", "a.b.c.test"] {
            let q = query(0x1234, name, TYPE_A);
            let r = respond(&q, "test").unwrap();
            assert_eq!(&r[..2], &[0x12, 0x34]);
            assert_eq!((rcode(&r), ancount(&r)), (0, 1), "{name}");
            assert_eq!(r[2] & 0x80, 0x80, "a reply");
            assert_eq!(r[2] & 0x04, 0x04, "authoritative");
            assert_eq!(rdata(&r, q.len()), vec![vec![127, 0, 0, 1]]);
            let q6 = query(7, name, TYPE_AAAA);
            let r6 = respond(&q6, "test").unwrap();
            assert_eq!(rdata(&r6, q6.len()), vec![Ipv6Addr::LOCALHOST.octets().to_vec()]);
        }
        let qa = query(9, "x.test", TYPE_ANY);
        assert_eq!(ancount(&respond(&qa, "test").unwrap()), 2);
        // Another type in the zone: no error, no answer (NODATA), so lookups don't stall.
        let mx = respond(&query(9, "x.test", 15), "test").unwrap();
        assert_eq!((rcode(&mx), ancount(&mx)), (0, 0));
    }

    #[test]
    fn refuses_everything_else() {
        for name in ["google.com", "test.example.com", "xtest", "shop.dev"] {
            let r = respond(&query(1, name, TYPE_A), "test").unwrap();
            assert_eq!((rcode(&r), ancount(&r)), (RCODE_REFUSED, 0), "{name}");
        }
        // A reply is never answered; garbage gets FORMERR or nothing.
        let mut reply = query(1, "x.test", TYPE_A);
        reply[2] |= 0x80;
        assert_eq!(respond(&reply, "test"), None);
        assert_eq!(respond(&[1, 2, 3], "test"), None);
        let mut cut = query(1, "x.test", TYPE_A);
        cut.truncate(16);
        assert_eq!(rcode(&respond(&cut, "test").unwrap()), RCODE_FORMERR);
        let mut ptr = query(1, "x.test", TYPE_A);
        ptr[12] = 0xC0;
        assert_eq!(rcode(&respond(&ptr, "test").unwrap()), RCODE_FORMERR);
        let mut update = query(1, "x.test", TYPE_A);
        update[2] = 5 << 3;
        assert_eq!(rcode(&respond(&update, "test").unwrap()), RCODE_NOTIMP);
        // The zone follows the configured TLD.
        assert_eq!(ancount(&respond(&query(1, "shop.internal", TYPE_A), "internal").unwrap()), 1);
        assert_eq!(rcode(&respond(&query(1, "shop.test", TYPE_A), "internal").unwrap()), RCODE_REFUSED);
    }

    #[tokio::test]
    async fn the_responder_answers_over_udp_and_follows_the_tld() {
        let r = Responder::bind(0, "test").unwrap();
        let port = r.port();
        let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ask = |name: &'static str| {
            let client = &client;
            async move {
                let q = query(42, name, TYPE_A);
                client.send_to(&q, ("127.0.0.1", port)).await.unwrap();
                let mut buf = [0u8; 512];
                let (n, _) = tokio::time::timeout(std::time::Duration::from_secs(5), client.recv_from(&mut buf)).await.unwrap().unwrap();
                buf[..n].to_vec()
            }
        };
        let a = ask("shop.test").await;
        assert_eq!((rcode(&a), ancount(&a)), (0, 1));
        assert_eq!(rcode(&ask("example.com").await), RCODE_REFUSED);
        r.set_tld("internal");
        assert_eq!(rcode(&ask("shop.test").await), RCODE_REFUSED);
        assert_eq!(ancount(&ask("shop.internal").await), 1);
        // Taken port: the second bind says so.
        let err = Responder::bind(port, "test").err().expect("the port is in use");
        assert!(matches!(err.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied), "{err:?}");
    }

    fn facts(file: FileState) -> Facts {
        Facts { enabled: true, listening: true, tld: "test".into(), port: 15353, file, ..Default::default() }
    }

    fn ours(port: u16) -> FileState {
        FileState::Ours("127.0.0.1".into(), port)
    }

    #[test]
    fn decisions() {
        assert_eq!(decide(&facts(ours(15353))), Decision { serves: true, ..Default::default() });
        assert_eq!(decide(&facts(FileState::Missing)), Decision { set: true, error: Some("needs-elevation"), ..Default::default() });
        assert!(decide(&facts(ours(5300))).set, "another port: written again");
        assert_eq!(decide(&facts(FileState::Foreign)), Decision { error: Some("foreign-resolver"), ..Default::default() });
        assert_eq!(decide(&Facts { listening: false, ..facts(ours(15353)) }), Decision::default(), "not listening: hosts file, file kept");
        assert_eq!(decide(&Facts { gave_up: true, ..facts(FileState::Missing) }).error, Some("helper-failed"));
        // The TLD changed: the old file goes, the new one is set.
        let d = decide(&Facts { tld: "internal".into(), applied: Some("test".into()), ..facts(FileState::Missing) });
        assert_eq!((d.set, d.remove.clone()), (true, vec!["test".to_string()]));
        // Off: our file goes; another tool's never does.
        let off = |file| decide(&Facts { enabled: false, listening: false, ..facts(file) });
        assert_eq!(off(ours(15353)).remove, ["test"]);
        assert!(off(FileState::Foreign).remove.is_empty());
        assert!(off(FileState::Missing).remove.is_empty());
    }

    fn plan(names: &[&str]) -> HostsPlan {
        HostsPlan { names: names.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    /// A hosts file holding `present`: a plan needs a write when a name it writes is missing.
    fn needs_with(present: &'static [&'static str]) -> impl Fn(&HostsPlan) -> bool {
        move |p: &HostsPlan| p.names.iter().any(|n| !present.contains(&n.as_str()))
    }

    #[test]
    fn served_names_need_no_prompt() {
        let full = plan(&["a.test", "b.test", "phpmyadmin.test", "shop.example.local"]);
        let d = decide(&facts(ours(15353)));
        // A new site under the TLD: nothing to write.
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&["shop.example.local"]), false);
        assert!(s.is_empty(), "{s:?}");
        // A name outside the TLD still goes through the hosts file, the TLD names only kept.
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&[]), false);
        let h = s.hosts.unwrap();
        assert_eq!(h.names, ["shop.example.local"]);
        assert_eq!(h.resolved, ["a.test", "b.test", "phpmyadmin.test"]);
        let args = crate::os::hosts_file::helper_args(&h, false);
        assert_eq!(args, ["hosts-set", "--keep", "a.test", "--keep", "b.test", "--keep", "phpmyadmin.test", "shop.example.local"]);
    }

    #[test]
    fn the_setup_rides_along_with_a_prompt_that_comes_anyway() {
        let full = plan(&["a.test", "new.test"]);
        let d = decide(&facts(FileState::Missing));
        // Every name already in /etc/hosts: no prompt today, the setup waits.
        assert!(plan_steps(&d, &full, "test", 15353, &needs_with(&["a.test", "new.test"]), false).is_empty());
        // A new name would prompt: the same prompt writes the resolver file, and no hosts write.
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&["a.test"]), false);
        assert_eq!(s.resolver, [vec!["resolver-set".to_string(), "test".into(), "15353".into()]]);
        assert_eq!((s.hosts, s.served), (None, true));
        // The user turned it on in Settings: now, even with nothing else to write.
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&["a.test", "new.test"]), true);
        assert_eq!(s.resolver.len(), 1);
    }

    #[test]
    fn a_tld_change_is_one_prompt() {
        let full = plan(&["a.internal", "b.internal"]);
        let d = decide(&Facts { tld: "internal".into(), applied: Some("test".into()), ..facts(FileState::Missing) });
        let s = plan_steps(&d, &full, "internal", 15353, &needs_with(&[]), false);
        assert_eq!(s.resolver, [vec!["resolver-remove".to_string(), "test".into()], vec!["resolver-set".to_string(), "internal".into(), "15353".into()]]);
        assert_eq!(s.hosts, None, "both names are served once the file is there");
    }

    #[test]
    fn off_or_broken_falls_back_to_the_hosts_file() {
        let full = plan(&["a.test"]);
        // Turned off: removal rides with the hosts write that now has to happen.
        let d = decide(&Facts { enabled: false, listening: false, ..facts(ours(15353)) });
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&[]), false);
        assert_eq!(s.resolver, [vec!["resolver-remove".to_string(), "test".into()]]);
        assert_eq!(s.hosts.unwrap().names, ["a.test"]);
        assert!(!s.served);
        // Off, names already in the hosts file: only an explicit change removes the file.
        assert!(plan_steps(&d, &full, "test", 15353, &needs_with(&["a.test"]), false).is_empty());
        assert_eq!(plan_steps(&d, &full, "test", 15353, &needs_with(&["a.test"]), true).resolver.len(), 1);
        // The responder couldn't bind: the hosts file, as before (the file stays).
        let d = decide(&Facts { listening: false, ..facts(ours(15353)) });
        let s = plan_steps(&d, &full, "test", 15353, &needs_with(&[]), false);
        assert!(s.resolver.is_empty());
        assert_eq!(s.hosts.unwrap().names, ["a.test"]);
        // Valet owns /etc/resolver/test: the hosts file.
        let d = decide(&facts(FileState::Foreign));
        assert_eq!(plan_steps(&d, &full, "test", 15353, &needs_with(&[]), false).hosts.unwrap().names, ["a.test"]);
    }

    #[test]
    fn a_removed_site_under_the_served_tld_needs_no_prompt() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(!stale_matters(&s(&["old.test", "x.old.test"]), Some("test")));
        assert!(stale_matters(&s(&["old.test", "shop.local"]), Some("test")), "a name outside the TLD still goes");
        assert!(stale_matters(&s(&["old.test"]), None), "no resolver: the hosts file is pruned as before");
        assert!(!stale_matters(&[], None));
    }

    #[test]
    fn file_state_and_applied() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(file_state(d.path(), "test"), FileState::Missing);
        std::fs::write(d.path().join("test"), envkit_helper::render_resolver_file(15353).unwrap()).unwrap();
        assert_eq!(file_state(d.path(), "test"), ours(15353));
        std::fs::write(d.path().join("internal"), "nameserver 127.0.0.1\nport 15353\n").unwrap();
        assert_eq!(file_state(d.path(), "internal"), FileState::Foreign);
        assert_eq!(file_state(d.path(), "dev"), FileState::Missing, "no resolver for a custom TLD");
        let st = d.path().join("dns-resolver.json");
        assert_eq!(read_applied(&st), None);
        write_applied(&st, "test", 15353);
        assert_eq!(read_applied(&st).as_deref(), Some("test"));
        clear_applied(&st);
        assert_eq!(read_applied(&st), None);
        assert_eq!(port_setting(None), 15353);
        assert_eq!(port_setting(Some(5353)), 15353);
        assert_eq!(port_setting(Some(53)), 15353);
        assert_eq!(port_setting(Some(70000)), 15353);
        assert_eq!(port_setting(Some(15400)), 15400);
    }

    #[test]
    fn state_for_settings() {
        let m = Manager::default();
        let s = m.state("auto", &Facts { listening: false, ..facts(ours(15353)) });
        assert_eq!((s["osConfigured"].clone(), s["listening"].clone(), s["error"].clone()), (json!(true), json!(false), json!(null)));
        let s = m.state("auto", &facts(FileState::Missing));
        assert_eq!(s["error"], "needs-elevation");
        m.give_up("helper said no");
        let s = m.state("auto", &Facts { gave_up: m.gave_up(), ..facts(FileState::Missing) });
        assert_eq!((s["error"].clone(), s["detail"].clone()), (json!("helper-failed"), json!("helper said no")));
        m.forget_timeout();
        assert!(m.gave_up(), "a real failure stays");
        // Nobody answered in time: not a failure, not tried again until the user asks.
        m.give_up(&crate::os::elevated_wait::timed_out(std::time::Duration::from_secs(300)));
        let s = m.state("auto", &Facts { gave_up: m.gave_up(), ..facts(FileState::Missing) });
        assert_eq!((s["error"].clone(), s.get("detail")), (json!("needs-elevation"), None));
        m.forget_timeout();
        assert!(!m.gave_up());
        let s = m.state("off", &Facts { enabled: false, ..facts(FileState::Missing) });
        assert_eq!(s["error"], json!(null));
    }

    fn nrpt(id: &str, ns: &str, server: &str, comment: &str) -> envkit_helper::NrptRule {
        envkit_helper::NrptRule { id: id.into(), namespaces: vec![ns.into()], servers: vec![server.into()], comment: comment.into() }
    }

    /// #224, Windows: what the NRPT says, and the one helper verb a sync runs.
    #[test]
    fn windows_nrpt_decisions() {
        let ours_rule = nrpt("{00000000-0000-0000-0000-00000000000A}", ".test", "127.0.0.1", "EnvKit");
        let tailscale = nrpt("{41F117D3-2AF6-4E0B-9324-D8FDF9C57145}", ".ts.net", "100.100.100.100", "");
        assert_eq!(nrpt_state(std::slice::from_ref(&tailscale), "test"), FileState::Missing);
        assert_eq!(nrpt_state(&[tailscale.clone(), ours_rule.clone()], "test"), FileState::Ours("127.0.0.1".into(), WINDOWS_PORT));
        assert_eq!(nrpt_state(&[nrpt("{1}", ".TEST", "10.0.0.1", "vpn")], "test"), FileState::Foreign);
        assert_eq!(nrpt_state(&[nrpt("{2}", ".test", "10.0.0.1", "EnvKit")], "test"), FileState::Ours(String::new(), 0), "a damaged rule of ours is replaced");
        assert_eq!(nrpt_applied(std::slice::from_ref(&ours_rule), "internal").as_deref(), Some("test"));
        assert_eq!(nrpt_applied(&[ours_rule.clone(), tailscale], "test"), None);

        let win = |f: Facts| {
            let d = decide(&f);
            windows_verb(&f, &d)
        };
        let base = Facts { enabled: true, listening: true, tld: "test".into(), port: WINDOWS_PORT, ..Default::default() };
        let v = |a: &[&str]| Some(a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        // On, listening, no rule: add it. Rule there: nothing (no prompt).
        assert_eq!(win(base.clone()), v(&["nrpt-set", "test"]));
        assert_eq!(win(Facts { file: FileState::Ours("127.0.0.1".into(), 53), ..base.clone() }), None);
        // Port 53 taken: no rule is added for a responder that isn't there.
        assert_eq!(win(Facts { listening: false, ..base.clone() }), None);
        // The TLD changed: one nrpt-set moves the rule (it drops EnvKit's other rules).
        assert_eq!(win(Facts { tld: "internal".into(), applied: Some("test".into()), ..base.clone() }), v(&["nrpt-set", "internal"]));
        assert_eq!(win(Facts { tld: "internal".into(), applied: Some("test".into()), file: FileState::Ours("127.0.0.1".into(), 53), ..base.clone() }), v(&["nrpt-set", "internal"]));
        assert_eq!(win(Facts { listening: false, tld: "internal".into(), applied: Some("test".into()), ..base.clone() }), v(&["nrpt-remove", "test"]));
        // Off (or auto, which is off on Windows): every EnvKit rule goes; nothing to remove, no verb.
        let off = Facts { enabled: false, listening: false, ..base.clone() };
        assert_eq!(win(Facts { file: FileState::Ours("127.0.0.1".into(), 53), ..off.clone() }), v(&["nrpt-clear"]));
        assert_eq!(win(Facts { applied: Some("internal".into()), ..off.clone() }), v(&["nrpt-clear"]));
        assert_eq!(win(off.clone()), None);
        // Another tool's rule for the namespace: never touched, reported.
        assert_eq!(win(Facts { file: FileState::Foreign, ..base.clone() }), None);
        assert_eq!(win(Facts { file: FileState::Foreign, ..off }), None);
        assert!(crate::os::dns_status::resolver_enabled("on", "win32") && !crate::os::dns_status::resolver_enabled("auto", "win32"), "auto is off on Windows, as in the classic app");
    }

    /// envkit-releases#224 follow-up: the classic app's `.test` rule (comment "EnvKit") stays after
    /// moving to this build, with the resolver off and nothing on :53. It is a leftover Settings
    /// offers to remove; a rule of another tool, or EnvKit's own while the resolver is on, isn't.
    #[test]
    fn a_rule_left_while_the_resolver_is_off_is_a_leftover() {
        let classic = nrpt("{6B3E1D8C-0000-0000-0000-000000000001}", ".test", "127.0.0.1", "EnvKit");
        let off = Facts { enabled: false, tld: "test".into(), port: WINDOWS_PORT, file: nrpt_state(std::slice::from_ref(&classic), "test"), ..Default::default() };
        assert!(leftover(&off));
        // The rule for a TLD used before.
        assert!(leftover(&Facts { file: FileState::Missing, applied: nrpt_applied(std::slice::from_ref(&classic), "internal"), tld: "internal".into(), ..off.clone() }));
        // Nothing of EnvKit's, or another tool's rule: no leftover.
        assert!(!leftover(&Facts { file: FileState::Missing, ..off.clone() }));
        assert!(!leftover(&Facts { file: nrpt_state(&[nrpt("{1}", ".test", "10.0.0.1", "vpn")], "test"), ..off.clone() }));
        // The resolver on: the rule is in use.
        assert!(!leftover(&Facts { enabled: true, listening: true, ..off.clone() }));
        // Settings → Local DNS reads it (Windows only: macOS removes its file with a hosts write).
        let m = Manager::default();
        assert_eq!(m.state("off", &off)["leftover"], json!(cfg!(windows)));
        assert_eq!(m.state("off", &Facts { file: FileState::Missing, ..off })["leftover"], json!(false));
    }

    #[test]
    fn port_53_owners_from_netstat() {
        let netstat = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  UDP    0.0.0.0:53             *:*                                    17812\r\n  UDP    0.0.0.0:5353           *:*                                    2216\r\n  UDP    192.168.1.5:53         *:*                                    900\r\n  UDP    127.0.0.1:53           *:*                                    17812\r\n  UDP    [::1]:53               *:*                                    4242\r\n  TCP    0.0.0.0:53             0.0.0.0:0              LISTENING       77\r\n";
        assert_eq!(udp_owners(netstat, 53, &["127.0.0.1", "[::1]"]), vec![17812, 4242]);
        assert_eq!(udp_owners(netstat, 53, &["0.0.0.0", "[::]"]), vec![17812]);
        assert!(udp_owners("", 53, &["127.0.0.1"]).is_empty());
    }

    #[test]
    fn group_policy_nrpt_is_reported() {
        let m = Manager::default();
        let f = Facts { managed_by_policy: true, port: WINDOWS_PORT, ..facts(FileState::Ours("127.0.0.1".into(), WINDOWS_PORT)) };
        let s = m.state("on", &f);
        assert_eq!((s["osConfigured"].clone(), s["error"].clone()), (json!(true), json!("policy-nrpt")));
        assert_eq!(m.state("off", &Facts { enabled: false, ..f })["error"], json!(null));
    }

    /// A failed start is remembered (no probing again on every poll) until the TLD changes.
    #[tokio::test(flavor = "multi_thread")]
    async fn failed_start_is_cached_until_the_setting_changes() {
        let hold = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = hold.local_addr().unwrap().port();
        let m = Manager::default();
        assert!(!m.ensure(true, port, "test"));
        let first = m.inner.guard().bind_error.clone().expect("the failure is recorded");
        drop(hold);
        // The port is free now, but within the TTL the same settings are not retried.
        assert!(!m.ensure(true, port, "test"));
        assert_eq!(m.inner.guard().bind_error, Some(first));
        // A changed TLD (or switching off) clears the memory and tries again.
        assert!(m.ensure(true, port, "internal"));
        assert!(m.inner.guard().bind_error.is_none() && m.listening());
        assert!(!m.ensure(false, port, "internal") && !m.listening());
    }
}
