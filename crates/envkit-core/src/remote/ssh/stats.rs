//! Servers → SSH: the server status row (CPU, RAM, network, uptime, disks of the server a tab is
//! on). Pull model: the window asks (`ssh.stats`) every few seconds while the tab is visible; the
//! daemon never samples on its own, so a hidden or closed window costs the server nothing.
//!
//! Each sample is one short exec on the tab's own connection (a new channel, never the terminal's,
//! never a new login), with fixed, read-only command text: nothing from the user or the server is
//! put in it. `df` runs on a channel of its own (it can hang on a dead network mount): after one
//! timeout it isn't run again on that connection. Linux only for now: another `uname` answers
//! `supported: false` and nothing more is run until the tab reconnects.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::transport::{self, ChannelMsg};
use crate::base::sync::Lock;

/// Once per connection: the OS, the server's name, the login.
pub const INFO_CMD: &str = "uname -s; hostname 2>/dev/null || cat /proc/sys/kernel/hostname; id -un";
/// Every sample: CPU counters, then uptime + load + memory, then the network counters.
pub const SAMPLE_CMD: &str = "head -n 1 /proc/stat; echo __EK__; cat /proc/uptime /proc/loadavg /proc/meminfo; echo __EK__; cat /proc/net/dev";
/// Local file systems (BusyBox's df has no -l: the second form).
pub const DF_CMD: &str = "df -P -k -l 2>/dev/null || df -P -k";

const SEP: &str = "__EK__";
const LIMIT: Duration = Duration::from_secs(4);
const MAX_OUT: usize = 64 * 1024;
/// `df` every this many samples (30 s at the window's 3 s), the first sample included.
const DF_EVERY: u64 = 10;
/// Failed samples in a row before the row stops until a reconnect.
const MAX_FAILURES: u32 = 3;
/// CPU values kept for the sparkline.
const HISTORY: usize = 60;
/// Disks in an answer.
const MAX_DISKS: usize = 16;

/// Interfaces that aren't the server's own traffic (loopback, container and VM bridges).
const SKIP_IFACES: [&str; 8] = ["veth", "docker", "br-", "virbr", "cni", "flannel", "cali", "lo"];

/// One `/proc` reading.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    /// (busy+idle total, idle+iowait) jiffies.
    pub cpu: Option<(u64, u64)>,
    pub uptime_s: Option<u64>,
    pub load1: Option<f64>,
    /// Bytes.
    pub mem: Option<Mem>,
    /// Σ rx, Σ tx bytes over the counted interfaces.
    pub net: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mem {
    pub used: u64,
    pub total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub device: String,
    pub mount: String,
    pub used_pct: u32,
    pub used_kb: u64,
    pub size_kb: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub os: String,
    pub host: Option<String>,
    pub user: Option<String>,
}

/// `uname -s`, the host name and the login (each line may be missing).
pub fn parse_info(out: &str) -> Option<Info> {
    let mut lines = out.lines().map(str::trim);
    let os = lines.next().filter(|o| !o.is_empty() && o.len() < 64)?.to_string();
    let clean = |s: Option<&str>| s.map(|x| x.chars().filter(|c| !c.is_control()).collect::<String>()).filter(|x| !x.is_empty() && x.len() <= 255);
    Some(Info { os, host: clean(lines.next()), user: clean(lines.next()) })
}

/// The first `/proc/stat` line: (total, idle+iowait). guest/guest_nice are already in user/nice.
pub fn parse_cpu(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("cpu ") || l.starts_with("cpu\t"))?;
    let n: Vec<u64> = line.split_whitespace().skip(1).map_while(|x| x.parse().ok()).collect();
    if n.len() < 4 {
        return None;
    }
    let total = n.iter().take(8).sum();
    let idle = n[3] + n.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

/// `/proc/uptime`, `/proc/loadavg` and `/proc/meminfo` as `cat` joins them: told apart by shape
/// (a container may lack one).
pub fn parse_misc(text: &str) -> (Option<u64>, Option<f64>, Option<Mem>) {
    let (mut uptime, mut load) = (None, None);
    let mut kv: Vec<(&str, u64)> = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some((k, v)) = l.split_once(':') {
            if let Some(n) = v.split_whitespace().next().and_then(|x| x.parse::<u64>().ok()) {
                kv.push((k.trim(), n));
            }
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 4 && f[3].contains('/') && load.is_none() {
            load = f[0].parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0);
        } else if f.len() == 2 && uptime.is_none() {
            uptime = f[0].parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x as u64);
        }
    }
    let get = |k: &str| kv.iter().find(|(n, _)| *n == k).map(|(_, v)| *v * 1024);
    let mem = get("MemTotal").filter(|t| *t > 0).map(|total| {
        // Old kernels (before 3.14) have no MemAvailable.
        let avail = get("MemAvailable").unwrap_or_else(|| get("MemFree").unwrap_or(0) + get("Buffers").unwrap_or(0) + get("Cached").unwrap_or(0));
        let swap_total = get("SwapTotal").unwrap_or(0);
        Mem { used: total.saturating_sub(avail), total, swap_used: swap_total.saturating_sub(get("SwapFree").unwrap_or(0)), swap_total }
    });
    (uptime, load, mem)
}

fn counted_iface(name: &str) -> bool {
    !SKIP_IFACES.iter().any(|p| if *p == "lo" { name == "lo" } else { name.starts_with(p) })
}

/// `/proc/net/dev`: Σ (rx, tx) bytes over the counted interfaces.
pub fn parse_net(text: &str) -> Option<(u64, u64)> {
    let mut found = false;
    let (mut rx, mut tx) = (0u64, 0u64);
    for l in text.lines() {
        // `eth0: 123 …` or, on old kernels, `eth0:123 …`; the headers have a `|`.
        let Some((name, rest)) = l.split_once(':') else { continue };
        if l.contains('|') {
            continue;
        }
        let name = name.trim();
        let f: Vec<u64> = rest.split_whitespace().map_while(|x| x.parse().ok()).collect();
        if f.len() < 9 {
            continue;
        }
        found = true;
        if counted_iface(name) {
            rx = rx.saturating_add(f[0]);
            tx = tx.saturating_add(f[8]);
        }
    }
    found.then_some((rx, tx))
}

/// The answer of [`SAMPLE_CMD`].
pub fn parse_sample(out: &str) -> Option<Sample> {
    let parts: Vec<&str> = out.split(SEP).collect();
    if parts.len() != 3 {
        return None;
    }
    let cpu = parse_cpu(parts[0]);
    let (uptime_s, load1, mem) = parse_misc(parts[1]);
    let net = parse_net(parts[2]);
    if cpu.is_none() && mem.is_none() {
        return None;
    }
    Some(Sample { cpu, uptime_s, load1, mem, net })
}

/// CPU busy % between two readings (None: no earlier one, or the counters went back).
pub fn cpu_pct(prev: Option<(u64, u64)>, cur: Option<(u64, u64)>) -> Option<f64> {
    let ((t0, i0), (t1, i1)) = (prev?, cur?);
    let dt = t1.checked_sub(t0).filter(|d| *d > 0)?;
    let di = i1.checked_sub(i0)?.min(dt);
    let pct = (1.0 - di as f64 / dt as f64) * 100.0;
    Some((pct.clamp(0.0, 100.0) * 10.0).round() / 10.0)
}

/// Bytes per second (rx, tx) over `secs` (None: no earlier reading, too short a gap, or a
/// counter reset).
pub fn net_rate(prev: Option<(u64, u64)>, cur: Option<(u64, u64)>, secs: f64) -> Option<(u64, u64)> {
    let ((r0, t0), (r1, t1)) = (prev?, cur?);
    if !(secs.is_finite() && secs >= 0.05) {
        return None;
    }
    let (dr, dt) = (r1.checked_sub(r0)?, t1.checked_sub(t0)?);
    Some(((dr as f64 / secs).round() as u64, (dt as f64 / secs).round() as u64))
}

/// `df -P -k`: block devices and `/` (an LXC container's root isn't a /dev device), one row per
/// device (bind mounts and btrfs subvolumes repeat it; the first, `/` above all, is kept).
/// Snap's loop images are left out (always full). Mount points with spaces are kept whole.
pub fn parse_df(out: &str) -> Vec<Disk> {
    let mut rows: Vec<Disk> = Vec::new();
    for l in out.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let (Ok(size_kb), Ok(used_kb), Ok(avail_kb)) = (f[1].parse::<u64>(), f[2].parse::<u64>(), f[3].parse::<u64>()) else { continue };
        let mount = f[5..].join(" ");
        let device = f[0].to_string();
        let block = device.starts_with("/dev/") && !device.starts_with("/dev/loop");
        if !(block || mount == "/") || size_kb == 0 {
            continue;
        }
        let used_pct = f[4].trim_end_matches('%').parse::<u32>().ok().filter(|p| *p <= 100).unwrap_or_else(|| {
            let base = used_kb + avail_kb;
            if base == 0 {
                0
            } else {
                ((used_kb as f64 / base as f64) * 100.0).ceil().min(100.0) as u32
            }
        });
        rows.push(Disk { device, mount, used_pct, used_kb, size_kb });
    }
    rows.sort_by(|a, b| (a.mount != "/").cmp(&(b.mount != "/")).then(a.mount.len().cmp(&b.mount.len())).then(a.mount.cmp(&b.mount)));
    let mut seen: Vec<String> = Vec::new();
    rows.retain(|d| {
        if seen.contains(&d.device) {
            return false;
        }
        seen.push(d.device.clone());
        true
    });
    rows.truncate(MAX_DISKS);
    rows
}

/// Why a connection shows no row.
#[derive(Debug, Clone, PartialEq)]
enum Off {
    /// `uname` said something else (macOS, BSD…).
    NotLinux(String),
    /// The server refused an exec channel (MaxSessions 1, a restricted shell).
    NoExec,
    /// Three samples failed in a row.
    Failed,
}

#[derive(Default)]
struct State {
    info: Option<Info>,
    off: Option<Off>,
    prev: Option<(Sample, Instant)>,
    history: std::collections::VecDeque<f64>,
    failures: u32,
    samples: u64,
    disks: Option<Vec<Disk>>,
    df_dead: bool,
    last: Option<Value>,
}

/// One connection's stats (reset by a reconnect: it lives with the connection).
#[derive(Default)]
pub struct ConnStats {
    state: Mutex<State>,
    busy: AtomicBool,
}

enum Exec {
    Out(String),
    Refused,
    Timeout,
}

/// One command on its own channel: refused (no channel, exec refused) is told apart from slow.
async fn exec(handle: &russh::client::Handle<transport::Client>, cmd: &str) -> Exec {
    let deadline = tokio::time::Instant::now() + LIMIT;
    let Ok(opened) = tokio::time::timeout_at(deadline, handle.channel_open_session()).await else { return Exec::Timeout };
    let Ok(mut ch) = opened else { return Exec::Refused };
    let run = async {
        if ch.exec(true, cmd).await.is_err() {
            return Exec::Refused;
        }
        let mut out = Vec::new();
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if out.len() < MAX_OUT {
                        out.extend_from_slice(&data[..data.len().min(MAX_OUT - out.len())]);
                    }
                }
                ChannelMsg::Failure => return Exec::Refused,
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Exec::Out(String::from_utf8_lossy(&out).to_string())
    };
    match tokio::time::timeout_at(deadline, run).await {
        Ok(r) => r,
        Err(_) => {
            // Nothing is left running on the server's side of this channel.
            let _ = ch.close().await;
            Exec::Timeout
        }
    }
}

fn off_view(o: &Off) -> Value {
    match o {
        Off::NotLinux(os) => json!({ "supported": false, "reason": "notLinux", "os": os }),
        Off::NoExec => json!({ "supported": false, "reason": "noExec" }),
        Off::Failed => json!({ "supported": false, "reason": "failed" }),
    }
}

/// The answer when the row is switched off (globally or for the session): nothing is run.
pub fn off_answer() -> Value {
    json!({ "supported": false, "reason": "off" })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Clears `busy` however the sample ends.
struct Busy<'a>(&'a AtomicBool);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl ConnStats {
    /// A sample of the server's numbers (the earlier answer when one is already running).
    pub async fn sample(&self, handle: &russh::client::Handle<transport::Client>) -> Value {
        if self.busy.swap(true, Ordering::SeqCst) {
            let st = self.state.guard();
            return st.off.as_ref().map(off_view).or_else(|| st.last.clone()).unwrap_or_else(|| json!({ "supported": true, "pending": true }));
        }
        let _busy = Busy(&self.busy);
        let (need_info, run_df) = {
            let mut st = self.state.guard();
            if let Some(o) = &st.off {
                return off_view(o);
            }
            st.samples += 1;
            (st.info.is_none(), !st.df_dead && (st.samples - 1) % DF_EVERY == 0)
        };
        if need_info {
            let res = exec(handle, INFO_CMD).await;
            let mut st = self.state.guard();
            match res {
                Exec::Refused => st.off = Some(Off::NoExec),
                Exec::Timeout => st.failures += 1,
                Exec::Out(o) => match parse_info(&o) {
                    Some(i) if i.os == "Linux" => st.info = Some(i),
                    Some(i) => st.off = Some(Off::NotLinux(i.os)),
                    None => st.off = Some(Off::NoExec),
                },
            }
            if st.failures >= MAX_FAILURES {
                st.off = Some(Off::Failed);
            }
            if let Some(o) = &st.off {
                return off_view(o);
            }
            if st.info.is_none() {
                return st.last.clone().unwrap_or_else(|| json!({ "supported": true, "pending": true }));
            }
        }
        // The sample and df side by side: a hanging df costs one timeout, once.
        let df = async {
            if run_df {
                Some(exec(handle, DF_CMD).await)
            } else {
                None
            }
        };
        let (res, df) = tokio::join!(exec(handle, SAMPLE_CMD), df);
        let at = Instant::now();
        let mut st = self.state.guard();
        match df {
            Some(Exec::Out(o)) => st.disks = Some(parse_df(&o)),
            Some(Exec::Timeout) => {
                st.df_dead = true;
                st.disks = None;
            }
            Some(Exec::Refused) | None => {}
        }
        let sample = match res {
            Exec::Out(o) => parse_sample(&o),
            _ => None,
        };
        let Some(cur) = sample else {
            st.failures += 1;
            if st.failures >= MAX_FAILURES {
                st.off = Some(Off::Failed);
                return off_view(&Off::Failed);
            }
            return st.last.clone().unwrap_or_else(|| json!({ "supported": true, "pending": true }));
        };
        st.failures = 0;
        let (prev, secs) = match &st.prev {
            Some((p, t)) => (Some(p.clone()), at.duration_since(*t).as_secs_f64()),
            None => (None, 0.0),
        };
        let cpu = cpu_pct(prev.as_ref().and_then(|p| p.cpu), cur.cpu);
        if let Some(c) = cpu {
            if st.history.len() == HISTORY {
                st.history.pop_front();
            }
            st.history.push_back(c);
        }
        let net = net_rate(prev.as_ref().and_then(|p| p.net), cur.net, secs);
        let info = st.info.clone();
        let v = json!({
            "supported": true,
            "os": info.as_ref().map(|i| i.os.clone()),
            "host": info.as_ref().and_then(|i| i.host.clone()),
            "user": info.as_ref().and_then(|i| i.user.clone()),
            "cpu": cpu,
            "cpuHistory": st.history.iter().copied().collect::<Vec<f64>>(),
            "load1": cur.load1,
            "mem": cur.mem.map(|m| json!({ "used": m.used, "total": m.total })),
            "swap": cur.mem.filter(|m| m.swap_total > 0).map(|m| json!({ "used": m.swap_used, "total": m.swap_total })),
            "net": net.map(|(rx, tx)| json!({ "rx": rx, "tx": tx })),
            "uptimeS": cur.uptime_s,
            "disks": st.disks.as_ref().map(|d| d.iter().map(|x| json!({ "mount": x.mount, "usedPct": x.used_pct, "usedKb": x.used_kb, "sizeKb": x.size_kb })).collect::<Vec<_>>()),
            "at": now_ms(),
        });
        st.prev = Some((cur, at));
        st.last = Some(v.clone());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU_STAT: &str = "cpu  4705 356 584 3699176 23060 0 277 0 0 0\n";
    const NET: &str = "Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 99999999  1000    0    0    0     0          0         0 99999999  1000    0    0    0     0       0          0
  eth0: 1000      10    0    0    0     0          0         0      500     5    0    0    0     0       0          0
docker0: 7777      10    0    0    0     0          0         0     7777     5    0    0    0     0       0          0
vethab12: 5555     10    0    0    0     0          0         0     5555     5    0    0    0     0       0          0
br-1a2b: 3333      10    0    0    0     0          0         0     3333     5    0    0    0     0       0          0
  ens5: 2000      10    0    0    0     0          0         0     1000     5    0    0    0     0       0          0
";
    const MEMINFO_NEW: &str = "MemTotal:       10180660 kB\nMemFree:         1234567 kB\nMemAvailable:    5594256 kB\nBuffers:          100000 kB\nCached:          2000000 kB\nSwapTotal:       2097148 kB\nSwapFree:        1048574 kB\n";
    const MEMINFO_OLD: &str = "MemTotal:        2048000 kB\nMemFree:          512000 kB\nBuffers:          128000 kB\nCached:           256000 kB\nSwapCached:            0 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n";

    fn sample_out(stat: &str, misc: &str, net: &str) -> String {
        format!("{stat}__EK__\n{misc}__EK__\n{net}")
    }

    #[test]
    fn commands_are_fixed_and_read_only() {
        for c in [INFO_CMD, SAMPLE_CMD, DF_CMD] {
            let without_null = c.replace("2>/dev/null", "");
            assert!(!without_null.contains('>'), "{c}");
            for bad in ["rm ", "tee", "mv ", "cp ", "dd ", "sudo", "$(", "`", "&&", ";;", "kill", "chmod", "touch", "mkdir", "<"] {
                assert!(!c.contains(bad), "{c} has {bad}");
            }
        }
    }

    #[test]
    fn ubuntu_sample_parses() {
        let misc = format!("27.64 1234.10\n0.52 0.58 0.59 1/234 5678\n{MEMINFO_NEW}");
        let s = parse_sample(&sample_out(UBUNTU_STAT, &misc, NET)).unwrap();
        assert_eq!(s.cpu, Some((4705 + 356 + 584 + 3699176 + 23060 + 277, 3699176 + 23060)));
        assert_eq!(s.uptime_s, Some(27));
        assert_eq!(s.load1, Some(0.52));
        let m = s.mem.unwrap();
        assert_eq!(m.total, 10180660 * 1024);
        assert_eq!(m.used, (10180660 - 5594256) * 1024);
        assert_eq!((m.swap_used, m.swap_total), ((2097148 - 1048574) * 1024, 2097148 * 1024));
        // lo, docker0, veth*, br-* are left out.
        assert_eq!(s.net, Some((3000, 1500)));
    }

    #[test]
    fn debian_alma_alpine_stat_lines() {
        // Debian 12 / Alma 9: 10 fields; Alpine BusyBox kernels the same; a 2.6 kernel has 7.
        assert_eq!(parse_cpu("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n"), Some((1000, 850)));
        assert_eq!(parse_cpu("cpu  100 0 50 800 50 0 0\n"), Some((1000, 850)));
        assert_eq!(parse_cpu("cpu 1 2 3\n"), None);
        assert_eq!(parse_cpu("garbage"), None);
    }

    #[test]
    fn many_cpus_read_only_the_total_line() {
        let mut stat = String::from("cpu  128000 0 64000 7680000 1280 0 640 0 0 0\n");
        for i in 0..128 {
            stat.push_str(&format!("cpu{i} 1000 0 500 60000 10 0 5 0 0 0\n"));
        }
        stat.push_str("intr 123 4 5\nctxt 99\n");
        assert_eq!(parse_cpu(&stat), Some((128000 + 64000 + 7680000 + 1280 + 640, 7680000 + 1280)));
    }

    #[test]
    fn guest_time_is_not_counted_twice() {
        // guest (9th) and guest_nice (10th) are inside user and nice already.
        assert_eq!(parse_cpu("cpu  100 0 0 100 0 0 0 0 999 999\n"), Some((200, 100)));
    }

    #[test]
    fn old_kernel_meminfo_without_available() {
        let (_, _, m) = parse_misc(MEMINFO_OLD);
        let m = m.unwrap();
        assert_eq!(m.total, 2048000 * 1024);
        assert_eq!(m.used, (2048000 - 512000 - 128000 - 256000) * 1024);
        assert_eq!(m.swap_total, 0);
    }

    #[test]
    fn lxc_container_without_loadavg() {
        // lxcfs gives meminfo and uptime; no loadavg file here.
        let (u, l, m) = parse_misc(&format!("86400.00 170000.00\n{MEMINFO_NEW}"));
        assert_eq!((u, l), (Some(86400), None));
        assert!(m.is_some());
    }

    #[test]
    fn old_kernel_net_dev_without_space() {
        let net = "Inter-| Receive | Transmit\n face |bytes packets|bytes\n  eth0:4096 1 0 0 0 0 0 0 2048 1 0 0 0 0 0 0\n";
        assert_eq!(parse_net(net), Some((4096, 2048)));
        assert_eq!(parse_net("nothing"), None);
        // Only loopback: counted interfaces sum to zero, still a reading.
        assert_eq!(parse_net("    lo: 5 1 0 0 0 0 0 0 5 1 0 0 0 0 0 0\n"), Some((0, 0)));
    }

    #[test]
    fn a_broken_sample_is_none() {
        assert_eq!(parse_sample("cat: /proc/stat: No such file or directory"), None);
        assert_eq!(parse_sample("__EK__\n__EK__\n"), None);
    }

    #[test]
    fn cpu_and_network_deltas() {
        assert_eq!(cpu_pct(Some((1000, 900)), Some((1100, 970))), Some(30.0));
        assert_eq!(cpu_pct(None, Some((1100, 970))), None);
        // Nothing elapsed, or counters back (a reboot under a kept connection can't happen, but a
        // container migration can): no number.
        assert_eq!(cpu_pct(Some((1000, 900)), Some((1000, 900))), None);
        assert_eq!(cpu_pct(Some((1000, 900)), Some((500, 400))), None);
        // Idle moving more than total (racy counters) is clamped to 0 %.
        assert_eq!(cpu_pct(Some((1000, 900)), Some((1010, 950))), Some(0.0));
        assert_eq!(cpu_pct(Some((0, 0)), Some((3, 0))), Some(100.0));
        assert_eq!(cpu_pct(Some((0, 0)), Some((3, 1))), Some(66.7));

        assert_eq!(net_rate(Some((1000, 500)), Some((7000, 3500)), 3.0), Some((2000, 1000)));
        assert_eq!(net_rate(Some((1000, 500)), Some((1000, 500)), 3.0), Some((0, 0)));
        // A counter reset (an interface went away, a 32-bit wrap): no number this time.
        assert_eq!(net_rate(Some((1000, 500)), Some((10, 600)), 3.0), None);
        assert_eq!(net_rate(None, Some((10, 600)), 3.0), None);
        assert_eq!(net_rate(Some((0, 0)), Some((10, 10)), 0.0), None);
    }

    #[test]
    fn df_keeps_devices_and_root_once() {
        let out = "Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/sda1         50620216  27000000  21000000      57% /
tmpfs              1000000         0   1000000       0% /dev/shm
/dev/sda15          106858      6186    100672       6% /boot/efi
/dev/sda1         50620216  27000000  21000000      57% /var/lib/docker/overlay2/x/merged
/dev/loop0           65536     65536         0     100% /snap/core20/1234
/dev/sdb1        103081248  10000000  87816584      11% /mnt/data with spaces
overlay           50620216  27000000  21000000      57% /var/lib/docker/overlay2/y/merged
";
        let d = parse_df(out);
        let mounts: Vec<&str> = d.iter().map(|x| x.mount.as_str()).collect();
        assert_eq!(mounts, vec!["/", "/boot/efi", "/mnt/data with spaces"]);
        assert_eq!((d[0].used_pct, d[0].used_kb, d[0].size_kb), (57, 27000000, 50620216));
    }

    #[test]
    fn df_without_boot_efi_and_lxc_root() {
        // A container: / is a zfs dataset, not /dev/…; no /boot/efi.
        let out = "Filesystem                   1024-blocks    Used Available Capacity Mounted on
rpool/data/subvol-101-disk-0     8388608 2097152   6291456      25% /
none                                 492       4       488       1% /dev
";
        let d = parse_df(out);
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].mount.as_str(), d[0].used_pct), ("/", 25));
    }

    #[test]
    fn df_long_mount_names_and_busybox() {
        let long = format!("/mnt/{}", "x".repeat(400));
        // BusyBox: "Use%" header, same columns; a capacity that doesn't parse is computed.
        let out = format!("Filesystem           1024-blocks    Used Available Use% Mounted on\n/dev/vda1              1000      250       750  ?? /\n/dev/vdb1              2000     2000         0 100% {long}\n");
        let d = parse_df(&out);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].used_pct, 25);
        assert_eq!(d[1].mount, long);
        assert_eq!(d[1].used_pct, 100);
        // Many devices: capped.
        let mut many = String::from("Filesystem 1024-blocks Used Available Capacity Mounted on\n");
        for i in 0..40 {
            many.push_str(&format!("/dev/sd{i} 100 10 90 10% /m{i}\n"));
        }
        assert_eq!(parse_df(&many).len(), MAX_DISKS);
        assert!(parse_df("").is_empty());
    }

    #[test]
    fn info_lines() {
        let i = parse_info("Linux\nweb-01\ndeploy\n").unwrap();
        assert_eq!((i.os.as_str(), i.host.as_deref(), i.user.as_deref()), ("Linux", Some("web-01"), Some("deploy")));
        assert_eq!(parse_info("Darwin\nmac\nme\n").unwrap().os, "Darwin");
        assert_eq!(parse_info("FreeBSD\n").unwrap().host, None);
        assert!(parse_info("").is_none());
        // Control characters from a hostile host name are dropped (it is shown as text).
        assert_eq!(parse_info("Linux\nweb\x1b[31m\nu\n").unwrap().host.as_deref(), Some("web[31m"));
    }
}
