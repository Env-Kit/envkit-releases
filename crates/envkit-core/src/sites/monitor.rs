//! Electron's process-monitor.ts: the Monitor page's report. Every process EnvKit started,
//! grouped by service, site, the app itself and `other` (the rest of the daemon's tree), with
//! memory and CPU, from the same single OS listing as Site Sleep (site_usage::list_rows).
//!
//! Roots claim processes in the order given, each with its whole tree. Services and sites come
//! first; the app's own pids are claimed exactly (no tree). What is left under the daemon
//! afterwards (a cron job, a helper) is `other`.
//!
//! A site's processes carry the part of the site they belong to (`part`: its dev server, one
//! queue worker, …) from the root that claimed them, and every process whether "End process" may
//! touch it (`end`, [`mark_ends`]); [`end_plan`] checks the same rules again on a fresh report.
use crate::sites::site_usage::{children_of, tree_pids, ProcRow};
use envkit_platform::{Platform, Signal};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// One known process EnvKit runs.
#[derive(Debug, Clone)]
pub struct Root {
    pub group_id: String,
    /// service | site | app
    pub kind: &'static str,
    pub label: String,
    pub pid: u32,
    /// The process's role in its group (a site's queue worker, the app's daemon, …).
    pub role: Option<Value>,
    /// Claim the pid's descendants too (services, sites). False for the app's own pids.
    pub tree: bool,
    /// The part of a site this root runs: every process of its tree carries it.
    pub part: Option<Part>,
    /// Something starts this pid again, or has its own way to stop it: never ended directly.
    pub managed: bool,
}

/// What a site's root process is to the site. `key` tells two roots of one kind apart (two queue
/// workers); the processes of one worker share it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub key: String,
    /// What the part's own operations take: the worker's or process's id, the script's name, the
    /// PHP pool's service id.
    pub id: Option<String>,
    /// What the dev server's unit really runs when it isn't a dev server: "rust" or "go" (the
    /// app is its own server), "prod" (the built app).
    pub variant: Option<&'static str>,
}

/// monitorPids: every pid the report will show (the roots' trees plus `own_pid`'s tree).
pub fn monitor_pids(rows: &[ProcRow], roots: &[Root], own_pid: Option<u32>) -> HashSet<u32> {
    let children = children_of(rows);
    let present: HashSet<u32> = rows.iter().map(|r| r.pid).collect();
    let mut out = HashSet::new();
    for root in roots.iter().filter(|r| present.contains(&r.pid)) {
        if root.tree {
            out.extend(tree_pids(rows, root.pid, &children));
        } else {
            out.insert(root.pid);
        }
    }
    if let Some(own) = own_pid {
        out.extend(tree_pids(rows, own, &children));
    }
    out
}

/// One of the app's own processes for the `app` group: (pid, Electron getAppMetrics `type`, label).
/// The Monitor page names the types like Electron's: Browser = main process, Tab = window (the
/// web content), GPU = graphics, Utility = the label (Electron's "Network Service").
pub type AppProc = (u32, String, String);

/// `name` is `full`, or Linux's `ps comm` of it (the kernel's comm keeps 15 bytes).
fn is_comm_of(name: &str, full: &str) -> bool {
    name == full || (name.len() == 15 && full.starts_with(name))
}

/// What a web-view helper of the window does, by its process name.
fn web_view_role(name: &str) -> (&'static str, String) {
    let n = name.strip_suffix(".exe").unwrap_or(name);
    if n.starts_with("com.apple.WebKit.WebContent") || is_comm_of(n, "WebKitWebProcess") {
        ("Tab", String::new())
    } else if n.starts_with("com.apple.WebKit.GPU") || is_comm_of(n, "WebKitGPUProcess") {
        ("GPU", String::new())
    } else if n.starts_with("com.apple.WebKit.Networking") || is_comm_of(n, "WebKitNetworkProcess") {
        ("Utility", "Network Service".into())
    } else if n.eq_ignore_ascii_case("msedgewebview2") {
        ("Utility", "WebView2".into())
    } else {
        ("Utility", name.to_string())
    }
}

/// The window's processes, the Tauri side of Electron's `app.getAppMetrics()`: the window
/// (`shell`) itself, then its web view's helpers.
/// - Linux (WebKitGTK) and Windows (WebView2): the shell's descendants (WebKitWebProcess /
///   WebKitNetworkProcess; msedgewebview2.exe and its children). The daemon's own subtree is
///   skipped: the shell starts envkitd, and its services are not the window's.
/// - macOS (WKWebView): the WebKit helpers are launchd XPC services (ppid 1), so they are found
///   by the kernel's responsible pid: `com.apple.WebKit.*` processes whose responsible process is
///   the shell. A shell started from a terminal has the terminal app as its responsible process
///   and WebKit attributes the helpers to that app too (checked on this Mac with a WKWebView run
///   from a terminal), so then a helper of that app counts only when it started after the shell.
///   Another app's WebKit helpers (Safari, Mail) answer to that app and are never counted.
pub fn shell_processes(rows: &[ProcRow], shell: u32, daemon: u32, os: &str, responsible: impl Fn(u32) -> Option<u32>, started_ms: impl Fn(u32) -> Option<i64>) -> Vec<AppProc> {
    let Some(shell_row) = rows.iter().find(|r| r.pid == shell) else { return vec![] };
    let mut out: Vec<AppProc> = vec![(shell, "Browser".into(), shell_row.name.clone().unwrap_or_default())];
    let mut seen = HashSet::from([shell, daemon]);
    let by_pid: HashMap<u32, &ProcRow> = rows.iter().map(|r| (r.pid, r)).collect();
    let children = children_of(rows);
    let push = |out: &mut Vec<AppProc>, pid: u32| {
        let name = by_pid.get(&pid).and_then(|r| r.name.clone()).unwrap_or_default();
        let (ty, label) = web_view_role(&name);
        out.push((pid, ty.into(), label));
    };
    let mut stack: Vec<u32> = children.get(&shell).cloned().unwrap_or_default();
    stack.sort_unstable_by(|a, b| b.cmp(a));
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        push(&mut out, pid);
        let mut kids = children.get(&pid).cloned().unwrap_or_default();
        kids.sort_unstable_by(|a, b| b.cmp(a));
        stack.extend(kids);
    }
    if os == "macos" {
        let shell_resp = responsible(shell);
        let shell_start = started_ms(shell);
        let mut helpers: Vec<u32> = rows.iter().filter(|r| r.name.as_deref().is_some_and(|n| n.starts_with("com.apple.WebKit."))).map(|r| r.pid).collect();
        helpers.sort_unstable();
        for pid in helpers {
            if seen.contains(&pid) {
                continue;
            }
            let Some(resp) = responsible(pid) else { continue };
            let ours = resp == shell
                || (shell_resp.is_some_and(|s| s != shell && s == resp) && matches!((started_ms(pid), shell_start), (Some(h), Some(s)) if h >= s));
            if ours {
                seen.insert(pid);
                push(&mut out, pid);
            }
        }
    }
    out
}

/// macOS process facts the helper search needs. Both work for the user's own processes
/// without entitlements.
#[cfg(target_os = "macos")]
pub mod mac {
    use nix::libc;

    /// The kernel's responsible pid (libsystem's private
    /// `responsibility_get_pid_responsible_for_pid`, looked up at run time).
    pub fn responsible_pid(pid: u32) -> Option<u32> {
        type F = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
        static SYM: std::sync::OnceLock<Option<F>> = std::sync::OnceLock::new();
        let f = SYM.get_or_init(|| {
            // SAFETY: dlsym with a NUL-terminated name; a null result means the symbol is missing.
            let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
            // SAFETY: the symbol has this signature (pid_t -> pid_t) in every macOS that has it.
            (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, F>(p) })
        });
        let f = (*f)?;
        let pid = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: a plain syscall wrapper; returns -1 for a pid that is gone.
        let r = unsafe { f(pid) };
        u32::try_from(r).ok().filter(|r| *r > 0)
    }

    /// One fixed-size value of the kernel's (`hw.memsize`). None when it doesn't exist or has
    /// another size.
    pub fn sysctl<T: Default + Copy>(name: &std::ffi::CStr) -> Option<T> {
        let mut v = T::default();
        let mut len = std::mem::size_of::<T>();
        // SAFETY: v is valid for `len` bytes and T is an integer: any bytes are a value.
        let rc = unsafe { libc::sysctlbyname(name.as_ptr(), std::ptr::addr_of_mut!(v).cast(), &mut len, std::ptr::null_mut(), 0) };
        (rc == 0 && len == std::mem::size_of::<T>()).then_some(v)
    }

    /// The process's start time (unix ms), from proc_pidinfo(PROC_PIDTBSDINFO).
    pub fn start_ms(pid: u32) -> Option<i64> {
        let pid = libc::c_int::try_from(pid).ok()?;
        // SAFETY: proc_bsdinfo is plain old data; proc_pidinfo writes at most `size` bytes into it.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        // SAFETY: the buffer is valid for `size` bytes.
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, std::ptr::addr_of_mut!(info).cast(), size) };
        (n == size).then(|| info.pbi_start_tvsec as i64 * 1000 + info.pbi_start_tvusec as i64 / 1000)
    }
}

/// memoryMetricFor: macOS footprint only when footprint re-measured the rows.
pub fn memory_metric(os: &str, footprint_applied: bool) -> &'static str {
    match os {
        "macos" if footprint_applied => "footprint",
        "windows" => "workingSet",
        _ => "rss",
    }
}

/// `total` and `available` bytes of the computer's memory, read with one system call (Linux: one
/// small file). None where it can't be read; the page then shows nothing.
pub fn system_memory() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: MEMORYSTATUSEX is plain old data; dwLength tells the call its size.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: m is valid for writes of dwLength bytes.
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some((m.ullTotalPhys, m.ullAvailPhys))
    }
    #[cfg(target_os = "linux")]
    {
        parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }
    #[cfg(target_os = "macos")]
    {
        // The share of memory still available, in percent: what `memory_pressure` prints.
        let (total, free) = (mac::sysctl::<u64>(c"hw.memsize")?, mac::sysctl::<i32>(c"kern.memorystatus_level")?);
        let free = u64::try_from(free).ok().filter(|p| *p <= 100)?;
        Some((total, total / 100 * free))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

/// MemTotal and MemAvailable of /proc/meminfo (kB). A kernel without MemAvailable gives nothing.
#[cfg(any(target_os = "linux", test))]
fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let kb = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok());
    Some((kb("MemTotal")? * 1024, kb("MemAvailable")? * 1024))
}

struct Group {
    id: String,
    kind: &'static str,
    label: String,
    rss: u64,
    cpu: f64,
    procs: Vec<Value>,
}

/// buildProcessMonitor: partition `rows` into groups. A pid is claimed by the first root whose
/// tree holds it and is never counted twice; roots that are not running are skipped and a group
/// without a live process is dropped. With `own_pid`, its remaining unclaimed descendants (not
/// itself) form the `other` group. Groups and their processes are heaviest first.
pub fn build(rows: &[ProcRow], roots: &[Root], own_pid: Option<u32>, cpu_ready: bool, memory_metric: &str, sampled_at: &str) -> Value {
    let by_pid: HashMap<u32, &ProcRow> = rows.iter().map(|r| (r.pid, r)).collect();
    let children = children_of(rows);
    let mut claimed = HashSet::new();
    let mut groups: Vec<Group> = vec![];
    let add = |groups: &mut Vec<Group>, claimed: &mut HashSet<u32>, id: &str, kind: &'static str, label: &str, row: &ProcRow, root: Option<&Root>| {
        claimed.insert(row.pid);
        let g = match groups.iter().position(|g| g.id == id) {
            Some(i) => &mut groups[i],
            None => {
                groups.push(Group { id: id.into(), kind, label: label.into(), rss: 0, cpu: 0.0, procs: vec![] });
                let last = groups.len() - 1;
                &mut groups[last]
            }
        };
        let mut p = json!({ "pid": row.pid, "ppid": row.ppid, "name": row.name.clone().unwrap_or_default(), "rssBytes": row.rss_bytes, "cpuPercent": row.cpu_percent });
        if let Some(role) = root.and_then(|r| r.role.as_ref()) {
            p["role"] = role.clone();
        }
        if let Some(part) = root.and_then(|r| r.part.as_ref()) {
            p["part"] = json!(part.key);
            if let Some(id) = &part.id {
                p["partId"] = json!(id);
            }
            if let Some(v) = part.variant {
                p["variant"] = json!(v);
            }
        }
        g.procs.push(p);
        g.rss += row.rss_bytes;
        g.cpu += row.cpu_percent;
    };
    // Sorted pid order inside a tree keeps the output stable (Electron's Set order is insertion).
    let sorted = |set: HashSet<u32>| {
        let mut v: Vec<u32> = set.into_iter().collect();
        v.sort_unstable();
        v
    };
    for root in roots {
        if !by_pid.contains_key(&root.pid) {
            continue;
        }
        let pids = if root.tree { sorted(tree_pids(rows, root.pid, &children)) } else { vec![root.pid] };
        for pid in pids {
            if claimed.contains(&pid) {
                continue;
            }
            if let Some(row) = by_pid.get(&pid) {
                add(&mut groups, &mut claimed, &root.group_id, root.kind, &root.label, row, Some(root));
            }
        }
    }
    if let Some(own) = own_pid {
        for pid in sorted(tree_pids(rows, own, &children)) {
            if pid == own || claimed.contains(&pid) {
                continue;
            }
            if let Some(row) = by_pid.get(&pid) {
                add(&mut groups, &mut claimed, "other", "other", "", row, None);
            }
        }
    }
    let rss_of = |v: &Value| v["rssBytes"].as_u64().unwrap_or(0);
    for g in &mut groups {
        g.procs.sort_by_key(|p| std::cmp::Reverse(rss_of(p)));
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.rss));
    json!({
        "measured": !rows.is_empty(),
        "cpuReady": cpu_ready,
        "memoryMetric": memory_metric,
        "rssBytes": groups.iter().map(|g| g.rss).sum::<u64>(),
        "cpuPercent": groups.iter().map(|g| g.cpu).sum::<f64>(),
        "processCount": groups.iter().map(|g| g.procs.len()).sum::<usize>(),
        "groups": groups.iter().map(|g| json!({ "id": g.id, "kind": g.kind, "label": g.label, "rssBytes": g.rss, "cpuPercent": g.cpu, "processes": g.procs })).collect::<Vec<_>>(),
        "sampledAt": sampled_at,
    })
}

/// Why "End process" leaves a process alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// It has ended, or was never EnvKit's: not in a fresh report.
    Gone,
    /// The number belongs to another process now.
    Changed,
    /// EnvKit's daemon, its window or the window's web view.
    App,
    /// A database (or a program setting one up): ending it can damage the data.
    Database,
    /// EnvKit would start it again, or it has its own Stop.
    Managed,
    /// Part of the system (a console host).
    System,
    /// Its start time can't be read, so it can't be told from a later process with its number.
    Unknown,
}

/// The services that keep data: their processes are stopped only by their own clean shutdown.
pub fn keeps_data(unit: &str) -> bool {
    const UNITS: &[&str] = &["mariadb", "mysql", "postgres", "redis", "valkey", "mongodb", "opensearch", "typesense", "rabbitmq", "rustfs", "minio", "silo"];
    UNITS.contains(&unit) || unit.starts_with("mysql-")
}

/// A database server, or a program that creates or upgrades a data folder, by its image name: a
/// safety net for one that runs outside its service (a private server during a data move, a
/// project's own mysqld).
fn is_database_image(name: &str) -> bool {
    const NAMES: &[&str] = &[
        "mysqld", "mysqld-nt", "mariadbd", "mysqld_safe", "mariadbd-safe", "mysql_install_db", "mariadb-install-db", "mysql_upgrade", "mariadb-upgrade", "postgres", "postmaster", "initdb", "pg_ctl", "pg_upgrade", "redis-server",
        "valkey-server", "mongod", "sqlservr", "typesense-server", "minio", "rustfs", "silo", "beam.smp",
    ];
    let n = name.to_ascii_lowercase();
    let n = n.strip_suffix(".exe").unwrap_or(&n);
    NAMES.iter().any(|full| is_comm_of(n, full))
}

fn is_console_host(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "conhost.exe" | "openconsole.exe" | "winpty-agent.exe")
}

/// The daemon and the processes it descends from, by the listing's own parents (a reused number
/// can only protect one process too many).
pub fn own_line(rows: &[ProcRow], own: u32) -> HashSet<u32> {
    let parents: HashMap<u32, u32> = rows.iter().map(|r| (r.pid, r.ppid)).collect();
    let mut out = HashSet::from([own]);
    let mut cur = own;
    while let Some(p) = parents.get(&cur).copied().filter(|p| *p != 0) {
        if !out.insert(p) {
            break;
        }
        cur = p;
    }
    out
}

/// What [`mark_ends`] needs to know about the machine.
pub struct EndRules<'a> {
    /// The pids of roots something manages ([`Root::managed`]).
    pub managed: &'a HashSet<u32>,
    /// One-shot programs EnvKit is waiting for right now (a database's first setup).
    pub setups: &'a [u32],
    /// The daemon and the processes it descends from ([`own_line`]).
    pub own_line: &'a HashSet<u32>,
    /// [`Platform::process_started`].
    pub started: &'a dyn Fn(u32) -> Option<u64>,
}

/// Gives every process of `report` its start (`started`, a text: the number is too long for a
/// JavaScript one) and whether it may be ended: `end` is "ok" or a [`Keep`].
pub fn mark_ends(report: &mut Value, rules: &EndRules) {
    for g in report["groups"].as_array_mut().into_iter().flatten() {
        let app = g["kind"] == "app";
        let data = g["id"].as_str().and_then(|id| id.strip_prefix("service:")).is_some_and(keeps_data);
        for p in g["processes"].as_array_mut().into_iter().flatten() {
            let Some(pid) = p["pid"].as_u64().and_then(|p| u32::try_from(p).ok()) else { continue };
            let name = p["name"].as_str().unwrap_or("").to_string();
            let started = (rules.started)(pid);
            let keep = if app || rules.own_line.contains(&pid) {
                Some(Keep::App)
            } else if data || is_database_image(&name) || rules.setups.contains(&pid) {
                Some(Keep::Database)
            } else if rules.managed.contains(&pid) {
                Some(Keep::Managed)
            } else if is_console_host(&name) {
                Some(Keep::System)
            } else if started.is_none() {
                Some(Keep::Unknown)
            } else {
                None
            };
            if let Some(s) = started {
                p["started"] = json!(s.to_string());
            }
            p["end"] = keep.map_or(json!("ok"), |k| json!(k));
        }
    }
}

/// The processes to end for `pid`, itself first, with their start times: the process and its
/// descendants in `rows`, after the same checks on `report`, made just now by [`build`] and
/// [`mark_ends`] from those rows. `started` is what the window was shown: another value means the
/// number was handed to another process since. One descendant that may not be ended keeps the
/// whole tree.
pub fn end_plan(report: &Value, rows: &[ProcRow], pid: u32, started: &str) -> Result<Vec<(u32, u64)>, Keep> {
    let procs: HashMap<u32, &Value> = report["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["processes"].as_array().into_iter().flatten())
        .filter_map(|p| Some((u32::try_from(p["pid"].as_u64()?).ok()?, p)))
        .collect();
    let target = procs.get(&pid).ok_or(Keep::Gone)?;
    let start_of = |p: &Value| p["started"].as_str().and_then(|s| s.parse::<u64>().ok());
    // Who it is comes before what it is: a reused number is "changed", whatever it runs now.
    if start_of(target).is_some_and(|s| s.to_string() != started) {
        return Err(Keep::Changed);
    }
    let keep_of = |p: &Value| match p["end"].as_str() {
        Some("ok") => None,
        Some("app") => Some(Keep::App),
        Some("database") => Some(Keep::Database),
        Some("managed") => Some(Keep::Managed),
        Some("system") => Some(Keep::System),
        _ => Some(Keep::Unknown),
    };
    if let Some(keep) = keep_of(target) {
        return Err(keep);
    }
    let mut tree: Vec<u32> = tree_pids(rows, pid, &children_of(rows)).into_iter().filter(|p| *p != pid).collect();
    tree.sort_unstable();
    let mut out = vec![(pid, start_of(target).ok_or(Keep::Unknown)?)];
    for p in tree {
        let child = procs.get(&p).ok_or(Keep::Unknown)?;
        match (keep_of(child), start_of(child)) {
            // The console host of a process in the tree goes with it.
            (Some(Keep::System), _) => {}
            // Ended between the listing and now: nothing left to end.
            (Some(Keep::Unknown), None) => {}
            (Some(keep), _) => return Err(keep),
            (None, Some(s)) => out.push((p, s)),
            (None, None) => return Err(Keep::Unknown),
        }
    }
    Ok(out)
}

/// Ends the processes of [`end_plan`]; each pid is checked against its start time right before it
/// is signalled. Unix: asked to stop (TERM) first, killed after `grace`. Windows has no such
/// request for a program without a window. The first one (the tree's top) goes first, so it can't
/// start its children again. Answers the pids that are gone. Blocking.
pub fn end_processes(platform: &dyn Platform, plan: &[(u32, u64)], grace: Duration) -> Result<Vec<u32>, String> {
    if plan.iter().any(|(p, _)| platform.is_self_or_ancestor(*p)) {
        return Err("This process is EnvKit itself.".into());
    }
    let same = |pid: u32, started: u64| platform.process_started(pid) == Some(started) && platform.is_alive(pid);
    let alive = || plan.iter().any(|(p, s)| same(*p, *s));
    let signal = |sig: Signal| {
        for (pid, started) in plan {
            if same(*pid, *started) {
                let _ = platform.signal(*pid, sig);
            }
        }
    };
    let wait = |max: Duration| {
        let until = Instant::now() + max;
        while alive() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    if !cfg!(windows) {
        signal(Signal::Term);
        wait(grace);
    }
    signal(Signal::Kill);
    wait(Duration::from_secs(3));
    let (left, gone): (Vec<_>, Vec<_>) = plan.iter().partition(|(p, s)| same(*p, *s));
    if left.iter().any(|(p, _)| plan.first().is_some_and(|(top, _)| top == p)) {
        return Err(format!("The process {} didn't end. It may run as administrator.", plan[0].0));
    }
    Ok(gone.into_iter().map(|(p, _)| p).collect())
}

/// Adds `facts` (by group id) to the report's groups: what the page needs to know about a group
/// that its processes don't tell (a database, the web server, a site's last visit).
pub fn add_facts(report: &mut Value, facts: &HashMap<String, Map<String, Value>>) {
    for g in report["groups"].as_array_mut().into_iter().flatten() {
        let Some(f) = g["id"].as_str().and_then(|id| facts.get(id)) else { continue };
        for (k, v) in f {
            g[k.as_str()] = v.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, ppid: u32, rss: u64, cpu: f64, name: &str) -> ProcRow {
        ProcRow { pid, ppid, rss_bytes: rss, cpu_percent: cpu, start_ms: None, name: Some(name.into()) }
    }
    fn root(id: &str, kind: &'static str, label: &str, pid: u32, tree: bool) -> Root {
        Root { group_id: id.into(), kind, label: label.into(), pid, role: None, tree, part: None, managed: kind != "app" }
    }

    #[test]
    fn groups_like_electron() {
        // 1 = daemon; 10 nginx (11 worker); 20 php; 30 a site's dev server (31 its child);
        // 40 a cron job under the daemon; 50 unrelated.
        let rows = vec![
            row(1, 0, 50, 1.0, "envkitd"),
            row(10, 1, 10, 0.5, "nginx"),
            row(11, 10, 20, 0.5, "nginx"),
            row(20, 1, 300, 2.0, "php-cgi"),
            row(30, 1, 100, 0.0, "node"),
            row(31, 30, 5, 0.0, "esbuild"),
            row(40, 1, 7, 0.0, "sh"),
            row(50, 0, 999, 9.0, "chrome"),
        ];
        let mut site = root("site:blog", "site", "blog", 30, true);
        site.role = Some(json!({ "kind": "dev", "label": "Dev server" }));
        let roots = vec![
            root("service:nginx", "service", "nginx", 10, true),
            root("service:php", "service", "PHP 8.4.1", 20, true),
            site,
            root("service:redis", "service", "Redis", 99, true),
            root("app", "app", "", 1, false),
        ];
        assert_eq!(monitor_pids(&rows, &roots, Some(1)), HashSet::from([1, 10, 11, 20, 30, 31, 40]));
        let r = build(&rows, &roots, Some(1), true, "rss", "2026-11-08T00:00:00.000Z");
        let ids: Vec<&str> = r["groups"].as_array().unwrap().iter().map(|g| g["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["service:php", "site:blog", "app", "service:nginx", "other"], "heaviest first, redis not running");
        assert_eq!((r["rssBytes"].clone(), r["processCount"].clone(), r["measured"].clone()), (json!(492), json!(7), json!(true)));
        let nginx = &r["groups"][3];
        assert_eq!(nginx["processes"][0]["pid"], 11, "heaviest process first");
        assert_eq!(r["groups"][1]["processes"][1]["role"]["kind"], "dev");
        assert_eq!(r["groups"][4]["processes"][0]["pid"], 40);
        assert_eq!(r["groups"][2]["processes"].as_array().unwrap().len(), 1, "the app root claims only itself");
        let empty = build(&[], &roots, Some(1), false, "rss", "t");
        assert_eq!((empty["measured"].clone(), empty["groups"].clone()), (json!(false), json!([])));
        assert_eq!((memory_metric("macos", true), memory_metric("macos", false), memory_metric("windows", false), memory_metric("linux", true)), ("footprint", "rss", "workingSet", "rss"));
    }

    fn kinds(procs: &[AppProc]) -> Vec<(u32, &str, &str)> {
        procs.iter().map(|(p, t, l)| (*p, t.as_str(), l.as_str())).collect()
    }

    #[test]
    fn linux_window_and_webkitgtk_children_not_the_daemon_tree() {
        // 100 shell → 101 envkitd (→ 102 nginx), 103 WebKitNetworkProcess, 104 WebKitWebProcess;
        // 200 another app's WebKitWebProcess.
        let rows = vec![
            row(100, 1, 40, 1.0, "envkit-shell"),
            row(101, 100, 16, 0.5, "envkitd"),
            row(102, 101, 10, 0.0, "nginx"),
            row(103, 100, 6, 0.0, "WebKitNetworkProcess"),
            row(104, 100, 120, 2.0, "WebKitWebProcess"),
            row(200, 1, 90, 0.0, "WebKitWebProcess"),
        ];
        let got = shell_processes(&rows, 100, 101, "linux", |_| None, |_| None);
        assert_eq!(kinds(&got), [(100, "Browser", "envkit-shell"), (103, "Utility", "Network Service"), (104, "Tab", "")]);
        // `ps -Ao comm=` on Linux: 15 bytes of the name.
        let comm: Vec<ProcRow> = rows.iter().map(|r| ProcRow { name: r.name.as_ref().map(|n| n.chars().take(15).collect()), ..r.clone() }).collect();
        assert_eq!(kinds(&shell_processes(&comm, 100, 101, "linux", |_| None, |_| None)), [(100, "Browser", "envkit-shell"), (103, "Utility", "Network Service"), (104, "Tab", "")]);
        assert_eq!(web_view_role("WebKitGPUProces").0, "GPU");
        // The app group holds the daemon, the window and both helpers; nginx stays
        // its service's; the other app's web process is nowhere.
        let mut roots = vec![root("service:nginx", "service", "nginx", 102, true), root("app", "app", "", 101, false)];
        roots.extend(got.iter().map(|(p, _, _)| root("app", "app", "", *p, false)));
        let r = build(&rows, &roots, Some(101), true, "rss", "t");
        let app = r["groups"].as_array().unwrap().iter().find(|g| g["id"] == "app").unwrap();
        let mut pids: Vec<u64> = app["processes"].as_array().unwrap().iter().map(|p| p["pid"].as_u64().unwrap()).collect();
        pids.sort_unstable();
        assert_eq!(pids, [100, 101, 103, 104]);
        assert_eq!((app["rssBytes"].clone(), app["cpuPercent"].clone()), (json!(182), json!(3.5)));
        assert!(!monitor_pids(&rows, &roots, Some(101)).contains(&200));
    }

    #[test]
    fn windows_webview2_descendants_only() {
        let rows = vec![
            row(500, 4, 40, 0.0, "envkit-shell.exe"),
            row(501, 500, 16, 0.0, "envkitd.exe"),
            row(510, 500, 80, 0.0, "msedgewebview2.exe"),
            row(511, 510, 60, 0.0, "msedgewebview2.exe"),
            row(512, 510, 120, 0.0, "msedgewebview2.exe"),
            // Another app's WebView2 (its browser process under that app).
            row(600, 4, 50, 0.0, "Teams.exe"),
            row(610, 600, 70, 0.0, "msedgewebview2.exe"),
        ];
        let got = shell_processes(&rows, 500, 501, "windows", |_| None, |_| None);
        assert_eq!(
            kinds(&got),
            [(500, "Browser", "envkit-shell.exe"), (510, "Utility", "WebView2"), (511, "Utility", "WebView2"), (512, "Utility", "WebView2")]
        );
        // A shell that is gone (or a stale pid) gives nothing.
        assert!(shell_processes(&rows, 999, 501, "windows", |_| None, |_| None).is_empty());
    }

    #[test]
    fn macos_webkit_helpers_by_responsible_pid() {
        // 300 shell (self-responsible), 301 envkitd; 310-312 its WebKit helpers (ppid 1); 320-322
        // Safari's helpers (responsible 330); 340 a Mail WebKit GPU helper.
        let rows = vec![
            row(300, 1, 40, 0.0, "envkit-shell"),
            row(301, 300, 16, 0.0, "envkitd"),
            row(310, 1, 69, 0.0, "com.apple.WebKit.GPU"),
            row(311, 1, 124, 0.0, "com.apple.WebKit.WebContent"),
            row(312, 1, 6, 0.0, "com.apple.WebKit.Networking"),
            row(320, 1, 300, 0.0, "com.apple.WebKit.WebContent"),
            row(321, 1, 80, 0.0, "com.apple.WebKit.GPU"),
            row(330, 1, 200, 0.0, "Safari"),
            row(340, 1, 30, 0.0, "com.apple.WebKit.GPU"),
        ];
        let resp = |p: u32| Some(match p {
            310..=312 => 300,
            320 | 321 => 330,
            340 => 341,
            other => other,
        });
        let got = shell_processes(&rows, 300, 301, "macos", resp, |_| Some(0));
        assert_eq!(
            kinds(&got),
            [(300, "Browser", "envkit-shell"), (310, "GPU", ""), (311, "Tab", ""), (312, "Utility", "Network Service")]
        );
        // The same table read as Linux finds no helpers: they are not the shell's children.
        assert_eq!(shell_processes(&rows, 300, 301, "linux", resp, |_| Some(0)).len(), 1);
    }

    #[test]
    fn macos_shell_started_from_a_terminal() {
        // The shell (400) was started from a terminal app (450, which also hosts web views):
        // WebKit attributes the shell's helpers to 450. Only 450's helpers started after the
        // shell count; its older ones (and Safari's) do not.
        let rows = vec![
            row(400, 460, 40, 0.0, "envkit-shell"),
            row(401, 400, 16, 0.0, "envkitd"),
            row(410, 1, 69, 0.0, "com.apple.WebKit.GPU"),
            row(411, 1, 124, 0.0, "com.apple.WebKit.WebContent"),
            row(420, 1, 50, 0.0, "com.apple.WebKit.WebContent"),
            row(430, 1, 300, 0.0, "com.apple.WebKit.WebContent"),
            row(450, 1, 500, 0.0, "Terminal"),
            row(460, 450, 2, 0.0, "zsh"),
        ];
        let resp = |p: u32| Some(match p {
            400 | 410 | 411 | 420 | 460 => 450,
            430 => 431,
            other => other,
        });
        let start = |p: u32| Some(match p {
            400 => 5_000,
            410 | 411 => 6_000,
            420 => 1_000,
            _ => 0,
        });
        let got = shell_processes(&rows, 400, 401, "macos", resp, start);
        assert_eq!(kinds(&got), [(400, "Browser", "envkit-shell"), (410, "GPU", ""), (411, "Tab", "")]);
        // Without start times the terminal's helpers can't be told apart: none are counted.
        assert_eq!(shell_processes(&rows, 400, 401, "macos", resp, |_| None).len(), 1);
    }

    fn part(key: &str, id: Option<&str>) -> Option<Part> {
        Some(Part { key: key.into(), id: id.map(Into::into), variant: None })
    }

    /// The daemon (100, under the window 90) with a database, a site with two workers of one kind
    /// and a dev server with a tree of its own, and a program started from a terminal.
    fn machine() -> (Vec<ProcRow>, Vec<Root>) {
        let rows = vec![
            row(90, 1, 40, 0.0, "envkit-shell.exe"),
            row(91, 90, 60, 0.0, "msedgewebview2.exe"),
            row(100, 90, 20, 0.0, "envkitd.exe"),
            row(110, 100, 200, 0.0, "mysqld.exe"),
            row(111, 110, 5, 0.0, "helper.exe"),
            row(120, 100, 30, 0.0, "cmd.exe"),
            row(121, 120, 300, 5.0, "node.exe"),
            row(122, 121, 50, 1.0, "esbuild.exe"),
            row(123, 120, 6, 0.0, "conhost.exe"),
            row(130, 100, 70, 0.0, "php.exe"),
            row(131, 100, 71, 0.0, "php.exe"),
            row(140, 100, 9, 0.0, "pwsh.exe"),
            row(141, 140, 90, 0.0, "python.exe"),
            row(142, 140, 80, 0.0, "postgres.exe"),
            row(143, 140, 8, 0.0, "import.exe"),
            row(144, 141, 8, 0.0, "locked.exe"),
            row(999, 1, 9, 0.0, "chrome.exe"),
        ];
        let site = |pid, kind: &str, part| Root { role: Some(json!({ "kind": kind, "label": kind })), part, ..root("site:shop", "site", "shop", pid, true) };
        let roots = vec![
            root("service:mariadb", "service", "MariaDB", 110, true),
            site(120, "dev", part("dev", None)),
            site(130, "queue", part("worker:a", Some("a"))),
            site(131, "queue", part("worker:b", Some("b"))),
            root("app", "app", "", 100, false),
            root("app", "app", "", 90, false),
            root("app", "app", "", 91, false),
        ];
        (rows, roots)
    }

    /// The report of [`machine`] as the engine makes it. Every process started at pid × 10; 144's
    /// start can't be read and 143 is a setup program EnvKit waits for.
    fn marked(rows: &[ProcRow], roots: &[Root]) -> Value {
        let mut r = build(rows, roots, Some(100), true, "rss", "t");
        let managed = roots.iter().filter(|r| r.managed).map(|r| r.pid).collect();
        mark_ends(&mut r, &EndRules { managed: &managed, setups: &[143], own_line: &own_line(rows, 100), started: &|p| (p != 144).then_some(u64::from(p) * 10) });
        r
    }

    fn process(report: &Value, pid: u32) -> Value {
        report["groups"].as_array().unwrap().iter().flat_map(|g| g["processes"].as_array().unwrap()).find(|p| p["pid"] == pid).cloned().unwrap()
    }

    #[test]
    fn a_sites_processes_carry_their_part_down_the_tree() {
        let (rows, roots) = machine();
        let r = marked(&rows, &roots);
        for pid in [120, 121, 122, 123] {
            assert_eq!(process(&r, pid)["part"], "dev", "{pid}");
            assert!(process(&r, pid).get("partId").is_none());
        }
        assert_eq!((process(&r, 130)["part"].clone(), process(&r, 130)["partId"].clone()), (json!("worker:a"), json!("a")));
        assert_eq!((process(&r, 131)["part"].clone(), process(&r, 131)["partId"].clone()), (json!("worker:b"), json!("b")), "two workers of one kind stay apart");
        assert_eq!(process(&r, 122)["ppid"], 121);
        assert!(process(&r, 110).get("part").is_none(), "a service has no parts");
        let mut r = r;
        add_facts(&mut r, &HashMap::from([("service:mariadb".to_string(), Map::from_iter([("database".to_string(), json!(true))])), ("site:gone".into(), Map::new())]));
        let db = r["groups"].as_array().unwrap().iter().find(|g| g["id"] == "service:mariadb").unwrap();
        assert_eq!((db["database"].clone(), db["label"].clone()), (json!(true), json!("MariaDB")));
    }

    #[test]
    fn end_process_refuses_everything_with_a_better_way() {
        let (rows, roots) = machine();
        let r = marked(&rows, &roots);
        let plan = |pid: u32| end_plan(&r, &rows, pid, &(u64::from(pid) * 10).to_string());
        assert_eq!(plan(999), Err(Keep::Gone), "another program's process");
        assert_eq!(plan(5555), Err(Keep::Gone));
        for pid in [100, 90, 91] {
            assert_eq!(plan(pid), Err(Keep::App), "daemon, window, web view: {pid}");
        }
        assert_eq!((plan(110), plan(111)), (Err(Keep::Database), Err(Keep::Database)), "a database's service, its helpers too");
        assert_eq!(plan(142), Err(Keep::Database), "a database server outside any service");
        assert_eq!(plan(143), Err(Keep::Database), "a program setting a database up");
        for pid in [120, 130, 131] {
            assert_eq!(plan(pid), Err(Keep::Managed), "{pid}");
        }
        assert_eq!(plan(123), Err(Keep::System));
        assert_eq!(plan(144), Err(Keep::Unknown));
        assert_eq!(plan(140), Err(Keep::Database), "a terminal with a database under it");
        // The number belongs to another process now, whatever it is.
        assert_eq!(end_plan(&r, &rows, 121, "7"), Err(Keep::Changed));
        assert_eq!(end_plan(&r, &rows, 110, "7"), Err(Keep::Changed));
        assert_eq!(end_plan(&r, &rows, 121, ""), Err(Keep::Changed));
        // What the page shows says the same.
        assert_eq!([110, 120, 90, 121].map(|p| process(&r, p)["end"].clone()), [json!("database"), json!("managed"), json!("app"), json!("ok")]);
        assert_eq!(process(&r, 121)["started"], "1210", "a text: Windows' numbers don't fit JavaScript's");
        assert!(is_database_image("mariadb-install") && is_database_image("Mongod.EXE") && !is_database_image("mysql.exe"));
    }

    #[test]
    fn end_process_takes_the_process_and_its_own_tree_only() {
        let (rows, roots) = machine();
        let r = marked(&rows, &roots);
        assert_eq!(end_plan(&r, &rows, 121, "1210"), Ok(vec![(121, 1210), (122, 1220)]), "not its parent, not its sibling");
        assert_eq!(end_plan(&r, &rows, 122, "1220"), Ok(vec![(122, 1220)]));
        assert_eq!(own_line(&rows, 100), HashSet::from([100, 90, 1]));
    }

    /// A shell with a program of its own under it, for a minute at most.
    fn throwaway() -> std::process::Child {
        let mut cmd = if cfg!(windows) {
            let mut c = crate::base::process::std_command("cmd");
            c.args(["/d", "/c", "ping -n 60 127.0.0.1 >nul & rem"]);
            c
        } else {
            let mut c = crate::base::process::std_command("sh");
            c.args(["-c", "sleep 60; :"]);
            c
        };
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap()
    }

    #[test]
    fn end_processes_checks_the_start_time_before_every_signal() {
        let platform = envkit_platform::current();
        let mut child = throwaway();
        let pid = child.id();
        let started = platform.process_started(pid).unwrap();
        // A plan for the process that had this number before: nothing is signalled.
        assert_eq!(end_processes(&*platform, &[(pid, started + 1)], Duration::from_millis(200)), Ok(vec![pid]));
        assert!(child.try_wait().unwrap().is_none(), "still running");
        let me = std::process::id();
        assert!(end_processes(&*platform, &[(me, platform.process_started(me).unwrap())], Duration::ZERO).is_err(), "never itself");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut kids = platform.children(pid);
        while kids.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            kids = platform.children(pid);
        }
        assert!(!kids.is_empty());
        let mut plan = vec![(pid, started)];
        plan.extend(kids.iter().filter_map(|k| Some((*k, platform.process_started(*k)?))));
        let gone = end_processes(&*platform, &plan, Duration::from_secs(3)).unwrap();
        assert_eq!(gone.len(), plan.len());
        child.wait().unwrap();
        assert!(kids.iter().all(|k| !platform.is_alive(*k)), "its tree too");
    }

    #[test]
    fn the_computers_memory() {
        let (total, available) = system_memory().unwrap();
        assert!(total > 256 << 20 && available > 0 && available <= total, "{total} {available}");
        assert_eq!(parse_meminfo("MemTotal:       16000 kB\nMemFree:  10 kB\nMemAvailable:    4000 kB\n"), Some((16000 * 1024, 4000 * 1024)));
        assert_eq!(parse_meminfo("MemTotal:       16000 kB\nMemFree:  10 kB\n"), None, "an old kernel: unknown, not MemFree");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_process_facts_for_this_process() {
        let me = std::process::id();
        assert!(mac::responsible_pid(me).is_some());
        let started = mac::start_ms(me).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        assert!(started <= now && started > now - 3_600_000, "started {started}, now {now}");
        assert_eq!(mac::start_ms(u32::MAX), None);
    }

    /// Manual check on a real Mac: `EK_SHELL_PID=<a WKWebView host's pid> cargo test -p envkit-core
    /// --lib real_web_view_host -- --ignored --nocapture` prints what the app group would hold.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_web_view_host() {
        let host: u32 = std::env::var("EK_SHELL_PID").unwrap().parse().unwrap();
        let rows = crate::sites::site_usage::list_rows();
        for p in shell_processes(&rows, host, 0, "macos", mac::responsible_pid, mac::start_ms) {
            println!("{p:?}");
        }
    }
}
