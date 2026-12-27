//! Electron's site-usage.ts: memory and CPU of each site's managed processes (dev server,
//! queue workers, scheduler, custom processes, Octane, Reverb) and their whole process trees,
//! from ONE OS listing per call. Memory is RSS / Windows working set, except on macOS where the
//! site's pids are re-measured as physical footprint (what Activity Monitor shows). CPU% is
//! the CPU-time delta since the previous listing (per core: one busy core = 100); the first
//! listing, or one under a second after the previous, reads 0.
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq)]
pub struct ProcRow {
    pub pid: u32,
    pub ppid: u32,
    pub rss_bytes: u64,
    pub cpu_percent: f64,
    /// Creation time (unix ms), Windows only: a "child" older than its parent belonged to an
    /// earlier process with the reused pid.
    pub start_ms: Option<i64>,
    pub name: Option<String>,
}

/// One managed root process of a site.
#[derive(Debug, Clone, PartialEq)]
pub struct PidEntry {
    pub kind: &'static str,
    pub label: String,
    pub pid: u32,
}

const MIN_CPU_WINDOW_MS: i64 = 1_000;
/// The previous sample: when it was taken and each pid's cumulative CPU (ms).
static PREV: Mutex<Option<(i64, HashMap<u32, f64>)>> = Mutex::new(None);
/// Whether the latest listing had an earlier sample to measure CPU against (lastCpuSampleReady).
static CPU_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// lastCpuSampleReady: false on the first listing (or one under a second after the previous),
/// whose CPU reads 0 for every process and is not a reading.
pub fn cpu_ready() -> bool {
    CPU_READY.load(std::sync::atomic::Ordering::Relaxed)
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// parsePsTime: `[[dd-]hh:]mm:ss[.cc]` → seconds (macOS prints `mmm:ss.cc`, Linux `[dd-]hh:mm:ss`).
pub fn parse_ps_time(value: &str) -> Option<f64> {
    let v = value.trim();
    let (days, rest) = match v.split_once('-') {
        Some((d, r)) => (Some(d.parse::<f64>().ok()?), r),
        None => (None, v),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [m, s] => (None, *m, *s),
        [h, m, s] => (Some(*h), *m, *s),
        _ => return None,
    };
    if days.is_some() && hours.is_none() {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let sec_ok = {
        let mut it = seconds.splitn(2, ['.', ',']);
        let a = it.next().unwrap_or("");
        digits(a) && it.next().is_none_or(digits)
    };
    if !digits(minutes) || !sec_ok || hours.is_some_and(|h| !digits(h)) {
        return None;
    }
    let sec: f64 = seconds.replace(',', ".").parse().ok()?;
    let min: f64 = minutes.parse().ok()?;
    if sec >= 60.0 || (hours.is_some() && min >= 60.0) {
        return None;
    }
    let h: f64 = hours.map(|h| h.parse().unwrap_or(0.0)).unwrap_or(0.0);
    Some(days.unwrap_or(0.0) * 86_400.0 + h * 3_600.0 + min * 60.0 + sec)
}

/// The last path segment of a command (`/Applications/X.app/Contents/MacOS/X` → `X`).
pub fn base_name(command: &str) -> String {
    let t = command.trim();
    t.rsplit(['/', '\\']).next().unwrap_or(t).to_string()
}

/// CPU% of each pid against the previous sample; replaces the baseline unless too soon.
fn cpu_against_prev(now: i64, cpu_ms: &HashMap<u32, f64>) -> impl Fn(u32) -> f64 {
    let mut prev = PREV.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let too_soon = prev.as_ref().is_some_and(|(at, _)| now - at < MIN_CPU_WINDOW_MS);
    let (elapsed, before) = match prev.as_ref() {
        Some((at, m)) if !too_soon => ((now - at) as f64, m.clone()),
        _ => (0.0, HashMap::new()),
    };
    if !too_soon {
        *prev = Some((now, cpu_ms.clone()));
    }
    CPU_READY.store(elapsed > 0.0, std::sync::atomic::Ordering::Relaxed);
    let current = cpu_ms.clone();
    move |pid| match (before.get(&pid), current.get(&pid)) {
        (Some(b), Some(c)) if elapsed > 0.0 && c >= b => (c - b) / elapsed * 100.0,
        _ => 0.0,
    }
}

/// Forget the previous CPU sample (tests).
pub fn reset_cpu_sample() {
    *PREV.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    CPU_READY.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// parsePsRows: `ps -Ao pid=,ppid=,rss=,time=,comm=` (rss in KB; comm may hold spaces).
pub fn parse_ps_rows(stdout: &str, now: i64) -> Vec<ProcRow> {
    let mut cpu = HashMap::new();
    let mut rows = vec![];
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let (Ok(pid), Ok(ppid), Ok(rss_kb), Some(time)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>(), parts[2].parse::<u64>(), parse_ps_time(parts[3])) else { continue };
        cpu.insert(pid, time * 1000.0);
        let name = base_name(&parts[4..].join(" "));
        rows.push(ProcRow { pid, ppid, rss_bytes: rss_kb * 1024, cpu_percent: 0.0, start_ms: None, name: (!name.is_empty()).then_some(name) });
    }
    let pct = cpu_against_prev(now, &cpu);
    for r in &mut rows {
        r.cpu_percent = pct(r.pid);
    }
    rows
}

/// ConvertTo-Json's DateTime: `/Date/` (PowerShell 5.1) → unix ms.
fn creation_ms(v: Option<&Value>) -> Option<i64> {
    let s = v?.as_str()?;
    let inner = s.strip_prefix("/Date(")?.strip_suffix(")/")?;
    // `1760086800000`, `-5000` or `1760086800000+0200`: the leading signed number.
    let end = inner.char_indices().skip(1).find(|(_, c)| !c.is_ascii_digit()).map(|(i, _)| i).unwrap_or(inner.len());
    inner[..end].parse().ok()
}

/// parseWin32ProcessJson: Win32_Process rows (a bare object for one result).
pub fn parse_win32_json(text: &str, now: i64) -> Vec<ProcRow> {
    let parsed: Value = serde_json::from_str(if text.trim().is_empty() { "[]" } else { text }).unwrap_or(Value::Null);
    let arr = match parsed {
        Value::Array(a) => a,
        Value::Object(_) => vec![parsed],
        _ => vec![],
    };
    let mut cpu = HashMap::new();
    let mut rows = vec![];
    for p in &arr {
        let (Some(pid), Some(ppid)) = (p.get("ProcessId").and_then(Value::as_u64), p.get("ParentProcessId").and_then(Value::as_u64)) else { continue };
        let ticks = p.get("KernelModeTime").and_then(Value::as_f64).unwrap_or(0.0) + p.get("UserModeTime").and_then(Value::as_f64).unwrap_or(0.0);
        cpu.insert(pid as u32, ticks / 10_000.0);
        rows.push(ProcRow {
            pid: pid as u32,
            ppid: ppid as u32,
            rss_bytes: p.get("WorkingSetSize").and_then(Value::as_u64).unwrap_or(0),
            cpu_percent: 0.0,
            start_ms: creation_ms(p.get("CreationDate")),
            name: p.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string),
        });
    }
    let pct = cpu_against_prev(now, &cpu);
    for r in &mut rows {
        r.cpu_percent = pct(r.pid);
    }
    rows
}

/// childrenOf: parent → children, skipping a child created before its parent (reused pid).
pub fn children_of(rows: &[ProcRow]) -> HashMap<u32, Vec<u32>> {
    let start: HashMap<u32, i64> = rows.iter().filter_map(|r| r.start_ms.map(|s| (r.pid, s))).collect();
    let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
    for r in rows {
        if r.pid == r.ppid {
            continue;
        }
        if let (Some(ps), Some(cs)) = (start.get(&r.ppid), r.start_ms) {
            if cs < *ps {
                continue;
            }
        }
        out.entry(r.ppid).or_default().push(r.pid);
    }
    out
}

/// treePids: `root` and its descendants present in `rows`; cycle-safe.
pub fn tree_pids(rows: &[ProcRow], root: u32, children: &HashMap<u32, Vec<u32>>) -> HashSet<u32> {
    let mut out = HashSet::new();
    if !rows.iter().any(|r| r.pid == root) {
        return out;
    }
    let mut stack = vec![root];
    while let Some(pid) = stack.pop() {
        if out.insert(pid) {
            stack.extend(children.get(&pid).into_iter().flatten());
        }
    }
    out
}

/// siteTreePids: every managed root plus its descendants.
pub fn site_tree_pids(rows: &[ProcRow], entries: &[PidEntry]) -> HashSet<u32> {
    let children = children_of(rows);
    entries.iter().flat_map(|e| tree_pids(rows, e.pid, &children)).collect()
}

/// A Laravel Horizon supervisor (`artisan horizon`, not `horizon:*`).
pub fn is_horizon_command(command: &str) -> bool {
    let mut words = command.split_whitespace().peekable();
    while let Some(w) = words.next() {
        if (w == "artisan" || w.ends_with("/artisan") || w.ends_with("\\artisan")) && words.peek().is_some_and(|n| *n == "horizon") {
            return true;
        }
    }
    false
}

/// groupSiteUsage: roots grouped by kind + label (first-seen order), each process counted
/// once, groups whose roots all vanished dropped. → {rssBytes, cpuPercent, groups}.
pub fn group(rows: &[ProcRow], entries: &[PidEntry]) -> Value {
    let children = children_of(rows);
    let mut counted = HashSet::new();
    let mut groups: Vec<(&'static str, String, u64, u64, f64)> = vec![];
    for e in entries {
        let pids: Vec<u32> = tree_pids(rows, e.pid, &children).into_iter().filter(|p| counted.insert(*p)).collect();
        let (mut n, mut rss, mut cpu) = (0u64, 0u64, 0f64);
        for r in rows.iter().filter(|r| pids.contains(&r.pid)) {
            n += 1;
            rss += r.rss_bytes;
            cpu += r.cpu_percent;
        }
        if n == 0 {
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == e.kind && g.1 == e.label) {
            Some(g) => {
                g.2 += n;
                g.3 += rss;
                g.4 += cpu;
            }
            None => groups.push((e.kind, e.label.clone(), n, rss, cpu)),
        }
    }
    json!({
        "rssBytes": groups.iter().map(|g| g.3).sum::<u64>(),
        "cpuPercent": groups.iter().map(|g| g.4).sum::<f64>(),
        "groups": groups.iter().map(|g| json!({ "kind": g.0, "label": g.1, "processes": g.2, "rssBytes": g.3, "cpuPercent": g.4 })).collect::<Vec<_>>(),
    })
}

/// parseFootprintOutput: `php [4029]: 64-bit    Footprint: 105972384 B (…)` → pid → bytes.
pub fn parse_footprint(stdout: &str) -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    for line in stdout.lines() {
        let Some(open) = line.find(" [") else { continue };
        let Some(close) = line[open..].find("]:").map(|i| open + i) else { continue };
        let Ok(pid) = line[open + 2..close].parse::<u32>() else { continue };
        let Some(fp) = line.find("Footprint:") else { continue };
        let rest = line[fp + "Footprint:".len()..].trim_start();
        let mut it = rest.split_whitespace();
        if let (Some(n), Some("B")) = (it.next(), it.next()) {
            if let Ok(n) = n.parse::<u64>() {
                out.insert(pid, n);
            }
        }
    }
    out
}

/// Electron's LIST_TIMEOUT_MS: every process listing and footprint call gives up after this.
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(5_000);

fn quiet_output(program: &str, args: &[&str]) -> Option<String> {
    quiet_output_within(program, args, LIST_TIMEOUT)
}

/// The command's stdout when it exits 0 within `limit`; otherwise it is killed and None. A
/// `footprint` that never returned (it hung on pids that had exited) froze the Monitor and every
/// status that asks for memory.
fn quiet_output_within(program: &str, args: &[&str], limit: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut cmd = crate::base::process::std_command(program);
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                tracing::warn!("{program} did not finish within {} s; stopped", limit.as_secs());
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    status.filter(std::process::ExitStatus::success).map(|_| String::from_utf8_lossy(&out).into_owned())
}

const WIN32_QUERY: &str = "Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID } | Select-Object ProcessId,ParentProcessId,Name,WorkingSetSize,KernelModeTime,UserModeTime,CreationDate | ConvertTo-Json -Compress";

/// listProcRows: the one OS call. Empty when it fails (logged as a warning).
pub fn list_rows() -> Vec<ProcRow> {
    let now = now_ms();
    if cfg!(windows) {
        let ps = std::env::var("SystemRoot").map(|r| format!(r"{r}\System32\WindowsPowerShell\v1.0\powershell.exe")).unwrap_or_else(|_| "powershell.exe".into());
        // Electron gives the PowerShell listing twice the time (LIST_TIMEOUT_MS * 2).
        return match quiet_output_within(&ps, &["-NoProfile", "-NonInteractive", "-Command", WIN32_QUERY], LIST_TIMEOUT * 2) {
            Some(out) => parse_win32_json(&out, now),
            None => {
                tracing::warn!("site usage: process listing failed");
                vec![]
            }
        };
    }
    match quiet_output("ps", &["-Ao", "pid=,ppid=,rss=,time=,comm="]) {
        // The `ps` that produced the listing is our own child.
        Some(out) => parse_ps_rows(&out, now).into_iter().filter(|r| !(r.ppid == std::process::id() && r.name.as_deref() == Some("ps"))).collect(),
        None => {
            tracing::warn!("site usage: process listing failed");
            vec![]
        }
    }
}

/// withMemoryFootprint: on macOS, `pids` re-measured as physical footprint.
pub fn with_footprint(rows: Vec<ProcRow>, pids: &HashSet<u32>) -> Vec<ProcRow> {
    with_footprint_applied(rows, pids).0
}

/// with_footprint, plus whether footprint actually ran (the Monitor's memoryMetric).
pub fn with_footprint_applied(mut rows: Vec<ProcRow>, pids: &HashSet<u32>) -> (Vec<ProcRow>, bool) {
    if !cfg!(target_os = "macos") || pids.is_empty() {
        return (rows, false);
    }
    let mut args: Vec<String> = vec!["-f".into(), "bytes".into(), "--noCategories".into()];
    for p in pids {
        args.extend(["-p".into(), p.to_string()]);
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(out) = quiet_output("/usr/bin/footprint", &refs) else { return (rows, false) };
    let fp = parse_footprint(&out);
    for r in &mut rows {
        if let Some(b) = fp.get(&r.pid) {
            r.rss_bytes = *b;
        }
    }
    (rows, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, ppid: u32, rss: u64, cpu: f64) -> ProcRow {
        ProcRow { pid, ppid, rss_bytes: rss, cpu_percent: cpu, start_ms: None, name: None }
    }

    #[cfg(unix)]
    #[test]
    fn a_listing_that_never_ends_is_stopped() {
        let t = std::time::Instant::now();
        assert_eq!(quiet_output_within("sleep", &["30"], std::time::Duration::from_millis(300)), None);
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!(quiet_output_within("sh", &["-c", "echo hi"], std::time::Duration::from_secs(5)).as_deref(), Some("hi\n"));
        assert_eq!(quiet_output_within("sh", &["-c", "echo no; exit 3"], std::time::Duration::from_secs(5)), None);
    }

    #[test]
    fn listings_parse_and_cpu_comes_from_the_delta() {
        assert_eq!(parse_ps_time("4801:30.31"), Some(4801.0 * 60.0 + 30.31));
        assert_eq!(parse_ps_time("1-02:03:04"), Some(86_400.0 + 2.0 * 3600.0 + 3.0 * 60.0 + 4.0));
        assert_eq!(parse_ps_time("00:05,5"), Some(5.5));
        assert_eq!(parse_ps_time("1-03:04"), None, "days need hours");
        assert_eq!(parse_ps_time("01:60:00"), None);
        assert_eq!(parse_ps_time("x:01"), None);
        reset_cpu_sample();
        let first = parse_ps_rows("  10     1  2048  0:01.00 /Applications/My App.app/Contents/MacOS/My App\n bad line\n  11 10 1024 0:00.00 php\n", 10_000);
        assert_eq!(first.len(), 2);
        assert_eq!((first[0].rss_bytes, first[0].cpu_percent, first[0].name.as_deref()), (2048 * 1024, 0.0, Some("My App")));
        let too_soon = parse_ps_rows("10 1 2048 0:01.50 x\n", 10_500);
        assert_eq!(too_soon[0].cpu_percent, 0.0, "under a second: 0 and the baseline stays");
        let second = parse_ps_rows("10 1 2048 0:02.00 x\n11 10 1 0:00.00 php\n", 12_000);
        assert!((second[0].cpu_percent - 50.0).abs() < 1e-9, "1 s of CPU over 2 s: {}", second[0].cpu_percent);
        reset_cpu_sample();
        let w = parse_win32_json(r#"{"ProcessId":5,"ParentProcessId":4,"Name":"php-cgi.exe","WorkingSetSize":4096,"KernelModeTime":10000000,"UserModeTime":0,"CreationDate":"/Date(1760086800000)/"}"#, 0);
        assert_eq!(w, vec![ProcRow { pid: 5, ppid: 4, rss_bytes: 4096, cpu_percent: 0.0, start_ms: Some(1_760_086_800_000), name: Some("php-cgi.exe".into()) }]);
        let w2 = parse_win32_json(r#"[{"ProcessId":5,"ParentProcessId":4,"WorkingSetSize":4096,"KernelModeTime":20000000,"UserModeTime":10000000}]"#, 4_000);
        assert!((w2[0].cpu_percent - 50.0).abs() < 1e-9, "2 s of CPU over 4 s: {}", w2[0].cpu_percent);
        reset_cpu_sample();
        assert!(parse_footprint("php [4029]: 64-bit    Footprint: 105972384 B (16384 bytes per page)\nSummary Footprint: 1 B\n").get(&4029) == Some(&105_972_384));
    }

    #[test]
    fn trees_group_like_electron() {
        // 100 → 101 → 102; 200 (another root, inside nothing); 300 vanished; 101 also listed as a root.
        let rows = vec![row(100, 1, 10, 1.0), row(101, 100, 20, 2.0), row(102, 101, 30, 3.0), row(200, 1, 5, 0.5)];
        let entries = vec![
            PidEntry { kind: "dev", label: "Dev server".into(), pid: 100 },
            PidEntry { kind: "queue", label: "default".into(), pid: 101 },
            PidEntry { kind: "queue", label: "default".into(), pid: 200 },
            PidEntry { kind: "reverb", label: "Reverb".into(), pid: 300 },
        ];
        let g = group(&rows, &entries);
        assert_eq!(g["rssBytes"], 65);
        let groups = g["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 2, "the vanished Reverb is dropped: {g}");
        assert_eq!((groups[0]["kind"].clone(), groups[0]["processes"].clone(), groups[0]["rssBytes"].clone()), (json!("dev"), json!(3), json!(60)));
        assert_eq!((groups[1]["label"].clone(), groups[1]["processes"].clone()), (json!("default"), json!(1)), "101 was counted under the dev tree already");
        // A child older than its parent belonged to an earlier process with that pid.
        let mut reused = vec![row(1, 0, 0, 0.0), row(2, 1, 0, 0.0)];
        reused[0].start_ms = Some(2_000);
        reused[1].start_ms = Some(1_000);
        assert!(!children_of(&reused).contains_key(&1), "2 is older than 1: not its child");
        assert!(is_horizon_command("/usr/bin/php artisan horizon") && is_horizon_command("php C:\\app\\artisan horizon --x"));
        assert!(!is_horizon_command("php artisan horizon:work") && !is_horizon_command("php artisan queue:work"));
        assert_eq!(base_name("C:\\php\\php-cgi.exe"), "php-cgi.exe");
    }
}
