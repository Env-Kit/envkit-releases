//! Scheduled tasks: a 5-field cron expression (minute hour day-of-month month
//! day-of-week, with `*`, lists, ranges, steps and `@hourly`-style shortcuts) and a
//! job list kept in `<data>/cron.json`, the Electron app's own file (`{ "jobs": [...] }`,
//! or a bare array from older builds). Fields the engine doesn't model (`lastRunAt`, a
//! newer build's keys) are kept. The daemon's ticker runs due jobs through the shell in
//! the job's `cwd`, else the site's folder, else the projects folder, one run per job at
//! a time, each with its own capped log. A job linked to a site waits while the site sleeps, is
//! disabled or is gone: it is skipped, never run elsewhere.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::settings::config::Site;

#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    minute: Vec<bool>,
    hour: Vec<bool>,
    dom: Vec<bool>,
    month: Vec<bool>,
    dow: Vec<bool>,
    /// Standard cron: when both day fields are restricted, either may match.
    dom_any: bool,
    dow_any: bool,
}

/// Local wall-clock time, broken down (month 1-12, dow 0 = Sunday).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tm {
    pub year: i32,
    pub second: u32,
    pub minute: u32,
    pub hour: u32,
    pub dom: u32,
    pub month: u32,
    pub dow: u32,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn field(spec: &str, lo: u32, hi: u32, names: &[&str]) -> Result<Vec<bool>, String> {
    let mut set = vec![false; hi as usize + 1];
    let value = |s: &str| -> Result<u32, String> {
        if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(s)) {
            return Ok(i as u32 + lo);
        }
        s.parse::<u32>().map_err(|_| format!("{s:?} is not a number"))
    };
    for part in spec.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0).ok_or_else(|| format!("bad step in {part:?}"))?),
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let v = value(range)?;
            // `5/15` means from 5 to the end, every 15.
            (v, if step > 1 { hi } else { v })
        };
        // Day-of-week 7 is Sunday too.
        let (a, b) = if hi == 7 { (a, b.min(7)) } else { (a, b) };
        if a < lo || b > hi || a > b {
            return Err(format!("{part:?} is outside {lo}-{hi}"));
        }
        let mut v = a;
        while v <= b {
            set[v as usize] = true;
            v += step;
        }
    }
    Ok(set)
}

impl Schedule {
    pub fn parse(expr: &str) -> Result<Schedule, String> {
        let expanded = match expr.trim() {
            "@yearly" | "@annually" => "0 0 1 1 *",
            "@monthly" => "0 0 1 * *",
            "@weekly" => "0 0 * * 0",
            "@daily" | "@midnight" => "0 0 * * *",
            "@hourly" => "0 * * * *",
            other => other,
        };
        let f: Vec<&str> = expanded.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!("{expr:?}: a schedule has 5 fields (minute hour day month weekday)"));
        }
        let mut dow = field(f[4], 0, 7, &DAYS)?;
        if dow[7] {
            dow[0] = true;
        }
        Ok(Schedule {
            minute: field(f[0], 0, 59, &[])?,
            hour: field(f[1], 0, 23, &[])?,
            dom: field(f[2], 1, 31, &[])?,
            month: field(f[3], 1, 12, &MONTHS)?,
            dow,
            dom_any: f[2] == "*",
            dow_any: f[4] == "*",
        })
    }

    pub fn matches(&self, t: &Tm) -> bool {
        let day = match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => self.dom[t.dom as usize],
            (true, false) => self.dow[t.dow as usize],
            (false, false) => self.dom[t.dom as usize] || self.dow[t.dow as usize],
        };
        self.minute[t.minute as usize] && self.hour[t.hour as usize] && self.month[t.month as usize] && day
    }
}

/// Local time for a unix timestamp (seconds), from the C library's time zone rules.
#[cfg(unix)]
pub fn local_tm(unix: i64) -> Tm {
    let t: nix::libc::time_t = unix as nix::libc::time_t;
    let mut out: nix::libc::tm = unsafe { std::mem::zeroed() };
    unsafe { nix::libc::localtime_r(&t, &mut out) };
    Tm { year: out.tm_year + 1900, second: out.tm_sec as u32, minute: out.tm_min as u32, hour: out.tm_hour as u32, dom: out.tm_mday as u32, month: out.tm_mon as u32 + 1, dow: out.tm_wday as u32 }
}

/// Local time for a unix timestamp (seconds), with the zone's rules for that date
/// (daylight saving included), like `localtime_r`.
#[cfg(windows)]
pub fn local_tm(unix: i64) -> Tm {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // FILETIME counts 100 ns ticks since 1601-01-01.
    let ticks = (unix + 11_644_473_600) as u64 * 10_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
            local = utc;
        }
    }
    Tm { year: local.wYear as i32, second: local.wSecond as u32, minute: local.wMinute as u32, hour: local.wHour as u32, dom: local.wDay as u32, month: local.wMonth as u32, dow: local.wDayOfWeek as u32 }
}

/// `YYYYMMDD-HHMMSS` in local time (Electron's stampNow): snapshot and backup names.
pub fn local_stamp(unix: i64) -> String {
    let t = local_tm(unix);
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.dom, t.hour, t.minute, t.second)
}

/// The next unix minute (seconds, aligned to :00) after `after` that matches, within a year.
pub fn next_run(s: &Schedule, after: i64) -> Option<i64> {
    let mut t = (after / 60 + 1) * 60;
    for _ in 0..(366 * 24 * 60) {
        if s.matches(&local_tm(t)) {
            return Some(t);
        }
        t += 60;
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub id: String,
    /// What the Cron page shows; the id when empty.
    #[serde(default)]
    pub name: String,
    pub schedule: String,
    pub command: String,
    /// Working directory; empty means the site's folder, else the projects folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Runs in this site's folder; while the site is gone the job is skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Every other key of the stored entry (`lastRunAt`, `lastExitCode`, `lastStatus`,
    /// a newer build's fields), in file order.
    #[serde(skip)]
    pub extra: Map<String, Value>,
}

fn yes() -> bool {
    true
}

impl Job {
    /// Electron's `normalizeCronJob`: an entry without a string id is dropped; missing
    /// strings are empty; `enabled` is false only when it is `false`; a blank site is none.
    pub fn from_value(v: &Value) -> Option<Job> {
        let o = v.as_object()?;
        let id = o.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())?.to_string();
        let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let opt = |k: &str| o.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let extra = o.iter().filter(|(k, _)| !KNOWN.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        Some(Job {
            id,
            name: text("name"),
            schedule: text("schedule"),
            command: text("command"),
            cwd: o.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            site: opt("site"),
            enabled: o.get("enabled") != Some(&Value::Bool(false)),
            extra,
        })
    }

    /// The stored entry: `base` (the entry as read, so key order survives) with the
    /// modelled fields set and the extra keys merged in.
    pub fn to_value(&self, base: Option<&Value>) -> Value {
        let mut o = base.and_then(Value::as_object).cloned().unwrap_or_default();
        for (k, v) in &self.extra {
            o.insert(k.clone(), v.clone());
        }
        o.insert("id".into(), json!(self.id));
        o.insert("name".into(), json!(self.name));
        o.insert("schedule".into(), json!(self.schedule));
        o.insert("command".into(), json!(self.command));
        match &self.cwd {
            Some(c) => o.insert("cwd".into(), json!(c)),
            None => o.remove("cwd"),
        };
        o.insert("enabled".into(), json!(self.enabled));
        match &self.site {
            Some(s) => o.insert("site".into(), json!(s)),
            None => o.remove("site"),
        };
        Value::Object(o)
    }

    /// The last run as the Electron app records it on the job.
    pub fn last_run(&self) -> Value {
        json!({
            "lastRunAt": self.extra.get("lastRunAt"),
            "lastExitCode": self.extra.get("lastExitCode"),
            "lastStatus": self.extra.get("lastStatus"),
        })
    }
}

const KNOWN: [&str; 7] = ["id", "name", "schedule", "command", "cwd", "site", "enabled"];

pub fn validate(job: &Job) -> Result<(), String> {
    // The id names the job's log file; Electron makes UUIDs.
    if !log_id_ok(&job.id) {
        return Err(format!("invalid job id {:?}: letters, digits, -, _ and .", job.id));
    }
    if job.command.trim().is_empty() {
        return Err("the command is empty".into());
    }
    Schedule::parse(&job.schedule).map(|_| ())
}

/// The stored entries as read (for key order) and the jobs in them. A missing or empty
/// file is no jobs; one that doesn't parse is moved aside (`cron.json.corrupt-<ms>`),
/// where Electron would read it as empty and overwrite it on the next save.
fn read(path: &Path) -> Result<Vec<Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).trim();
    if text.is_empty() {
        return Ok(vec![]);
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(list)) => Ok(list),
        Ok(Value::Object(mut o)) => Ok(match o.remove("jobs") {
            Some(Value::Array(list)) => list,
            _ => vec![],
        }),
        Ok(_) => Ok(vec![]),
        Err(e) => {
            crate::base::atomic::set_aside(path, &e.to_string());
            Ok(vec![])
        }
    }
}

pub fn load(path: &Path) -> Result<Vec<Job>, String> {
    Ok(read(path)?.iter().filter_map(Job::from_value).collect())
}

/// Writes the list as Electron does (`JSON.stringify({ jobs }, null, 2)`). Entries the
/// engine couldn't read (no id) are dropped, as Electron's own read-modify-write does.
pub fn save(path: &Path, jobs: &[Job]) -> Result<(), String> {
    let stored = read(path)?;
    let base = |id: &str| stored.iter().find(|v| v.get("id").and_then(Value::as_str) == Some(id));
    let list: Vec<Value> = jobs.iter().map(|j| j.to_value(base(&j.id))).collect();
    let text = serde_json::to_string_pretty(&json!({ "jobs": list })).map_err(|e| e.to_string())?;
    if std::fs::read_to_string(path).ok().as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    crate::base::atomic::write_atomic(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Electron's `patchCronJob`: sets keys on one stored job; no-op when it is gone.
pub fn patch(path: &Path, id: &str, fields: &[(&str, Value)]) -> Result<(), String> {
    let mut jobs = load(path)?;
    let Some(j) = jobs.iter_mut().find(|j| j.id == id) else { return Ok(()) };
    for (k, v) in fields {
        j.extra.insert((*k).to_string(), v.clone());
    }
    save(path, &jobs)
}

/// What the site a job is linked to is doing. Only an active site's jobs run on their schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteState {
    Active,
    Asleep,
    Disabled,
    Missing,
}

impl SiteState {
    pub fn id(self) -> &'static str {
        match self {
            SiteState::Active => "active",
            SiteState::Asleep => "asleep",
            SiteState::Disabled => "disabled",
            SiteState::Missing => "missing",
        }
    }
}

/// The state of the job's site; None for a job without one.
pub fn site_state(job: &Job, sites: &[Site]) -> Option<SiteState> {
    let name = job.site.as_ref()?;
    Some(match sites.iter().find(|s| &s.name == name) {
        None => SiteState::Missing,
        Some(s) if s.disabled => SiteState::Disabled,
        Some(s) if s.asleep => SiteState::Asleep,
        Some(_) => SiteState::Active,
    })
}

/// `now` (a PATH, left exactly as it is) with folders before and after it. A folder that can't be
/// on a PATH (it has the separator in its name) is left out.
pub fn path_around(before: &[PathBuf], now: Option<String>, after: &[PathBuf]) -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let fits = |dirs: &[PathBuf]| -> Vec<String> { dirs.iter().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty() && !d.contains(sep) && !d.contains('"')).collect() };
    fits(before).into_iter().chain(now.filter(|p| !p.is_empty())).chain(fits(after)).collect::<Vec<_>>().join(&sep.to_string())
}

/// macOS and Linux, where a PHP doesn't find EnvKit's php.ini beside itself: the job's `php` is a
/// launcher of its own in `folder`, in front of the site's PHP in `dirs`. Returns the folders and
/// the launcher. The php.ini is set for that one program: in the job's environment, any other PHP
/// the command names by its path would load it too, with extensions built for another version.
/// `distro`: Linux's own PHP reads /etc/php as it always did (only the version is picked), and its
/// folder, `/usr/bin`, doesn't move to the front of the job's PATH.
pub fn php_first(dirs: &[PathBuf], php: &crate::services::php_shims::Target, folder: &Path, distro: bool) -> (Vec<PathBuf>, String) {
    let bin = php.exe.parent();
    let mut out = vec![];
    for d in dirs {
        if Some(d.as_path()) == bin {
            out.push(folder.to_path_buf());
            if distro {
                continue;
            }
        }
        out.push(d.clone());
    }
    let script = if distro { format!("#!/bin/sh\nexec {} \"$@\"\n", crate::os::terminal::sh_quote(&php.exe.to_string_lossy())) } else { crate::services::php_shims::render_unix(php, &[], None) };
    (out, script)
}

/// Electron's `resolveCronCwd`: the job's own folder when it exists, else the site's
/// root, else (only for an unlinked job) `fallback`. None means skip the run.
pub fn resolve_cwd(job: &Job, site_root: Option<&Path>, fallback: &Path) -> Option<PathBuf> {
    if let Some(c) = job.cwd.as_deref().map(Path::new).filter(|p| p.is_dir()) {
        return Some(c.to_path_buf());
    }
    if let Some(r) = site_root.filter(|r| r.is_dir()) {
        return Some(r.to_path_buf());
    }
    job.site.is_none().then(|| fallback.to_path_buf())
}

/// Electron's cronLogPath: `<logs>/cron/<id>.log`.
pub fn log_path(logs: &Path, id: &str) -> PathBuf {
    logs.join("cron").join(format!("{id}.log"))
}

/// An id that can name a log file (the check `validate` makes for a saved job).
fn log_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// Electron's cronTailLog: the last `lines` lines joined with `\n`; "" when there is no log.
pub fn tail_log(logs: &Path, id: &str, lines: usize) -> Result<String, String> {
    if !log_id_ok(id) {
        return Err(format!("invalid job id {id:?}"));
    }
    let dir = logs.join("cron");
    Ok(match crate::sites::logs::tail(&dir, &[], &format!("{id}.log"), lines) {
        Ok(v) => v["lines"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default(),
        Err(_) => String::new(),
    })
}

/// Electron's clearLog: empties the job's log (best-effort; nothing when it doesn't exist yet).
pub fn clear_log(logs: &Path, id: &str) -> Result<(), String> {
    if !log_id_ok(id) {
        return Err(format!("invalid job id {id:?}"));
    }
    let p = log_path(logs, id);
    if p.parent().is_some_and(Path::is_dir) {
        let _ = std::fs::write(&p, b"");
    }
    Ok(())
}

/// Keeps a job log under `max` bytes by dropping its older half.
pub fn cap_log(path: &Path, max: u64) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    if meta.len() <= max {
        return;
    }
    if let Ok(bytes) = std::fs::read(path) {
        let keep = &bytes[bytes.len() - (max / 2) as usize..];
        let start = keep.iter().position(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
        let _ = crate::base::atomic::write_atomic(path, &keep[start..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tm(minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> Tm {
        Tm { year: 2026, second: 0, minute, hour, dom, month, dow }
    }

    #[test]
    fn the_php_ini_goes_to_the_jobs_own_php_only() {
        let dirs = [PathBuf::from("/n/bin"), PathBuf::from("/d/php/8.4.1/bin"), PathBuf::from("/d/composer")];
        let ours = crate::services::php_shims::Target { exe: "/d/php/8.4.1/bin/php".into(), ini: Some("/d/conf/it's".into()) };
        let (path, php) = php_first(&dirs, &ours, Path::new("/d/launchers/cron-shop"), false);
        assert_eq!(path, ["/n/bin", "/d/launchers/cron-shop", "/d/php/8.4.1/bin", "/d/composer"].map(PathBuf::from));
        assert_eq!(php, "#!/bin/sh\nexport PHPRC='/d/conf/it'\\''s' PHP_INI_SCAN_DIR=''; exec '/d/php/8.4.1/bin/php' \"$@\"\n");
        let distro = crate::services::php_shims::Target { exe: "/usr/bin/php8.1".into(), ini: Some("/d/conf/php-8.1".into()) };
        let (path, php) = php_first(&["/n/bin", "/usr/bin", "/d/composer"].map(PathBuf::from), &distro, Path::new("/l"), true);
        assert_eq!(path, ["/n/bin", "/l", "/d/composer"].map(PathBuf::from));
        assert_eq!(php, "#!/bin/sh\nexec '/usr/bin/php8.1' \"$@\"\n");
    }

    #[test]
    fn fields_lists_ranges_steps_names() {
        let s = Schedule::parse("*/15 9-17 * * mon-fri").unwrap();
        assert!(s.matches(&tm(30, 9, 3, 11, 1)));
        assert!(!s.matches(&tm(31, 9, 3, 11, 1)));
        assert!(!s.matches(&tm(0, 18, 3, 11, 1)));
        assert!(!s.matches(&tm(0, 10, 3, 11, 0)));
        let s = Schedule::parse("0 0 1,15 jan,jul *").unwrap();
        assert!(s.matches(&tm(0, 0, 15, 7, 3)));
        assert!(!s.matches(&tm(0, 0, 15, 8, 3)));
        let s = Schedule::parse("5/20 * * * *").unwrap();
        assert!(s.matches(&tm(45, 1, 1, 1, 1)) && !s.matches(&tm(0, 1, 1, 1, 1)));
    }

    #[test]
    fn a_job_waits_with_its_site() {
        let site = |name: &str, asleep, disabled| Site { name: name.into(), asleep, disabled, ..Default::default() };
        let sites = [site("on", false, false), site("nap", true, false), site("off", false, true), site("both", true, true)];
        let state = |s: Option<&str>| site_state(&Job { site: s.map(str::to_string), ..Job::from_value(&json!({ "id": "a" })).unwrap() }, &sites).map(SiteState::id);
        assert_eq!(state(None), None);
        for (name, id) in [("on", "active"), ("nap", "asleep"), ("off", "disabled"), ("both", "disabled"), ("gone", "missing")] {
            assert_eq!(state(Some(name)), Some(id), "{name}");
        }
    }

    #[test]
    fn a_path_keeps_what_it_had() {
        let p = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (sep, now) = if cfg!(windows) { (";", "C:\\Windows;\"C:\\a;b\"") } else { (":", "/usr/bin:/bin") };
        assert_eq!(path_around(&p(&["one"]), Some(now.to_string()), &p(&["two", &format!("x{sep}y"), "three"])), ["one", now, "two", "three"].join(sep));
        assert_eq!(path_around(&[], None, &p(&["two"])), "two");
    }

    #[test]
    fn day_fields_or_when_both_set_and_sunday_is_0_or_7() {
        let s = Schedule::parse("0 12 13 * 5").unwrap();
        assert!(s.matches(&tm(0, 12, 13, 2, 2)), "the 13th");
        assert!(s.matches(&tm(0, 12, 6, 2, 5)), "a Friday");
        assert!(!s.matches(&tm(0, 12, 6, 2, 4)));
        assert!(Schedule::parse("0 0 * * 7").unwrap().matches(&tm(0, 0, 1, 1, 0)));
    }

    #[test]
    fn shortcuts_and_errors() {
        assert_eq!(Schedule::parse("@hourly").unwrap(), Schedule::parse("0 * * * *").unwrap());
        assert_eq!(Schedule::parse("@daily").unwrap(), Schedule::parse("0 0 * * *").unwrap());
        for bad in ["", "* * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "*/0 * * * *", "a * * * *", "5-1 * * * *"] {
            assert!(Schedule::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn next_run_is_the_following_matching_minute() {
        // Whatever the time zone, an every-minute job runs at the next minute boundary.
        let s = Schedule::parse("* * * * *").unwrap();
        assert_eq!(next_run(&s, 1_000_000_030), Some(1_000_000_080));
        // And a job at minute 0 lands on a minute where local time says :00.
        let n = next_run(&Schedule::parse("0 * * * *").unwrap(), 1_000_000_000).unwrap();
        assert_eq!(local_tm(n).minute, 0);
        assert!(n > 1_000_000_000 && n - 1_000_000_000 <= 3600);
    }

    #[test]
    fn jobs_round_trip_and_validate() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cron.json");
        assert!(load(&p).unwrap().is_empty());
        let j = Job { id: "backup".into(), name: String::new(), schedule: "@daily".into(), command: "php artisan backup".into(), cwd: None, site: Some("shop".into()), enabled: true, extra: Map::new() };
        save(&p, std::slice::from_ref(&j)).unwrap();
        assert_eq!(load(&p).unwrap(), vec![j.clone()]);
        assert!(validate(&Job { id: "a b".into(), ..j.clone() }).is_err());
        assert!(validate(&Job { schedule: "nope".into(), ..j.clone() }).is_err());
        assert!(validate(&Job { command: " ".into(), ..j }).is_err());
    }

    #[test]
    fn log_is_capped_at_a_line_boundary() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cron-x.log");
        let body: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&p, &body).unwrap();
        cap_log(&p, 2000);
        let after = std::fs::read_to_string(&p).unwrap();
        assert!(after.len() <= 1000 && after.starts_with("line ") && after.ends_with("line 999\n"), "{}", &after[..20]);
    }
}
