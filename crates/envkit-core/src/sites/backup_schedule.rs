//! A site's automatic backup: when it is due, when a failed one is tried again, which old ones go,
//! and where they are kept. Making the archive is `site_backup`'s job, running it the engine's
//! (`engine/backup_schedule.rs`).
//!
//! The schedule is the site's `backup_schedule` in sites.json, so it goes when the site goes:
//!   { id, enabled, every: "daily" | "weekly", weekday: 0-6 (0 = Sunday), time: "HH:MM", keep,
//!     folder?, earlierFolders?, since }
//! `id` is in every backup the schedule makes, and it deletes no other. `since`: nothing that was due
//! before is caught up. How it went is in `<data>/backup-schedules.json`, by that id.
//!
//! Only the latest time that has passed counts, so a computer that was off for a week makes one
//! backup, not seven.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::sites::cron::Tm;
use crate::sites::site_backup;

pub const KEEP_DEFAULT: u32 = 7;
pub const KEEP_MAX: u32 = 100;
const TIME_DEFAULT: (u32, u32) = (2, 0);
/// Folders used before whose backups stay in the list.
const EARLIER_MAX: usize = 5;

const DAY: i64 = 24 * 60 * 60;
/// How long after each failed try the next one comes. The last one repeats until the next backup
/// is due, which starts over.
const WAITS: [i64; 4] = [15 * 60, 60 * 60, 4 * 60 * 60, DAY];
/// A schedule that goes on failing is told again after this long.
const REMIND: i64 = 7 * DAY;

/// Unix seconds as local time: `cron::local_tm`, or a test's own zone.
pub type Local<'a> = &'a (dyn Fn(i64) -> Tm + Send + Sync);

#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    pub id: String,
    pub enabled: bool,
    /// The day of a weekly one, 0 = Sunday. None = every day.
    pub weekday: Option<u32>,
    pub hour: u32,
    pub minute: u32,
    pub keep: u32,
    /// None = `<data>/backups/<site>`.
    pub folder: Option<PathBuf>,
    pub earlier_folders: Vec<PathBuf>,
    pub since: i64,
}

impl Schedule {
    /// Off, with the defaults and a new id.
    pub fn new() -> Self {
        Schedule { id: crate::base::broker_protocol::random_hex(8), enabled: false, weekday: None, hour: TIME_DEFAULT.0, minute: TIME_DEFAULT.1, keep: KEEP_DEFAULT, folder: None, earlier_folders: vec![], since: 0 }
    }

    /// The stored schedule. None without an id, or when its time or day can't be read: such a one
    /// runs at no time rather than at a guessed one.
    pub fn from_value(v: &Value) -> Option<Self> {
        let (hour, minute) = parse_time(v["time"].as_str()?)?;
        let weekday = match v["every"].as_str()? {
            "daily" => None,
            "weekly" => Some(v["weekday"].as_u64().filter(|d| *d < 7)? as u32),
            _ => return None,
        };
        let folder = |v: &Value| v.as_str().map(PathBuf::from).filter(|p| p.is_absolute());
        Some(Schedule {
            id: v["id"].as_str().filter(|id| !id.is_empty())?.to_string(),
            enabled: v["enabled"] == true,
            weekday,
            hour,
            minute,
            keep: v["keep"].as_u64().map_or(KEEP_DEFAULT, |k| k.clamp(1, KEEP_MAX as u64) as u32),
            folder: match &v["folder"] {
                Value::Null => None,
                // One that can't be read must not turn into the default folder.
                f => Some(folder(f)?),
            },
            earlier_folders: v["earlierFolders"].as_array().into_iter().flatten().filter_map(folder).take(EARLIER_MAX).collect(),
            since: v["since"].as_i64().unwrap_or(0),
        })
    }

    /// The stored form, on top of `old` so that keys of a newer EnvKit stay.
    pub fn to_value(&self, old: Option<&Value>) -> Value {
        let mut o = old.and_then(Value::as_object).cloned().unwrap_or_default();
        o.insert("id".into(), json!(self.id));
        o.insert("enabled".into(), json!(self.enabled));
        o.insert("every".into(), json!(if self.weekday.is_some() { "weekly" } else { "daily" }));
        if let Some(d) = self.weekday {
            o.insert("weekday".into(), json!(d));
        }
        o.insert("time".into(), json!(self.time()));
        o.insert("keep".into(), json!(self.keep));
        o.insert("since".into(), json!(self.since));
        let mut set = |k: &str, v: Option<Value>| match v {
            Some(v) => drop(o.insert(k.into(), v)),
            None => drop(o.remove(k)),
        };
        set("folder", self.folder.as_ref().map(|f| json!(f)));
        set("earlierFolders", (!self.earlier_folders.is_empty()).then(|| json!(self.earlier_folders)));
        Value::Object(o)
    }

    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// Changes the folder. The old one stays known: its backups are still listed, and nothing
    /// deletes them.
    pub fn move_to(&mut self, folder: Option<PathBuf>) {
        if self.folder == folder {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.folder, folder) {
            self.earlier_folders.insert(0, old);
        }
        let now = self.folder.clone();
        let mut seen: Vec<PathBuf> = vec![];
        self.earlier_folders.retain(|f| Some(f) != now.as_ref() && !seen.contains(f) && { seen.push(f.clone()); true });
        self.earlier_folders.truncate(EARLIER_MAX);
    }

    /// The backup's moment on the local day around `noon`: the first minute of that day on which
    /// the clock shows the chosen time or a later one. So a time skipped when the clocks go forward
    /// is made up for right after, and one that comes twice when they go back counts once.
    fn on_day(&self, noon: i64, local: Local) -> Option<i64> {
        let day = local(noon);
        if self.weekday.is_some_and(|d| d != day.dow) {
            return None;
        }
        let at = self.hour * 60 + self.minute;
        let guess = (noon + (at as i64 - 12 * 60) * 60) / 60 * 60;
        (-180..=180).map(|m| guess + m * 60).find(|t| {
            let tm = local(*t);
            (tm.year, tm.month, tm.dom) == (day.year, day.month, day.dom) && tm.hour * 60 + tm.minute >= at
        })
    }

    fn noon(now: i64, local: Local) -> i64 {
        let t = local(now);
        now - (t.hour * 3600 + t.minute * 60 + t.second) as i64 + 12 * 3600
    }

    /// The last time up to and including `now`.
    pub fn previous(&self, now: i64, local: Local) -> Option<i64> {
        let noon = Self::noon(now, local);
        (0..=8).filter_map(|d| self.on_day(noon - d * DAY, local)).find(|t| *t <= now)
    }

    /// The first time after `now`.
    pub fn next(&self, now: i64, local: Local) -> Option<i64> {
        let noon = Self::noon(now, local);
        (0..=8).filter_map(|d| self.on_day(noon + d * DAY, local)).find(|t| *t > now)
    }
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

/// "HH:MM".
pub fn parse_time(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.split_once(':')?;
    let n = |s: &str, max: u32| (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten().filter(|n| *n <= max);
    Some((n(h, 23)?, n(m, 59)?))
}

/// How a schedule's backups went.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// The latest due time that is done with.
    pub handled: i64,
    /// The due time being worked on, its tries so far, and when the next one may start.
    pub due: i64,
    pub tries: u32,
    pub next_try: i64,
    /// The last trouble the user was told about: (its kind, when).
    pub told: Option<(String, i64)>,
    /// The last result, for the Backups page (`{ status, at, … }`).
    pub last: Option<Value>,
    /// The size of the last backup made, to guess the room the next one needs.
    pub size: Option<u64>,
}

impl State {
    fn from_value(v: &Value) -> Self {
        let n = |k: &str| v[k].as_i64().unwrap_or(0);
        State {
            handled: n("handled"),
            due: n("due"),
            tries: n("tries").clamp(0, 1000) as u32,
            next_try: n("nextTry"),
            told: v["told"]["kind"].as_str().map(|k| (k.to_string(), v["told"]["at"].as_i64().unwrap_or(0))),
            last: v.get("last").filter(|l| l.is_object()).cloned(),
            size: v["size"].as_u64(),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "handled": self.handled,
            "due": self.due,
            "tries": self.tries,
            "nextTry": self.next_try,
            "told": self.told.as_ref().map(|(kind, at)| json!({ "kind": kind, "at": at })),
            "last": self.last,
            "size": self.size,
        })
    }

    /// The time a backup is due for, when one should start now.
    pub fn due_now(&mut self, s: &Schedule, now: i64, local: Local) -> Option<i64> {
        if !s.enabled {
            return None;
        }
        // The clock was ahead for a while and has been put right: what was noted then must not hold
        // back every backup until that date.
        if self.handled > now {
            self.handled = now;
        }
        let since = if s.since > now {
            if self.handled == 0 {
                self.handled = now;
            }
            0
        } else {
            s.since
        };
        let due = s.previous(now, local).filter(|t| *t > since && *t > self.handled)?;
        let waiting = self.due == due && self.tries > 0 && now < self.next_try && self.next_try - now <= DAY;
        (!waiting).then_some(due)
    }

    /// A try starts. Noted before it does, so that a computer that goes down in the middle waits as
    /// after a failure instead of starting over at once, every time.
    pub fn begin(&mut self, due: i64, now: i64) {
        if self.due != due {
            (self.due, self.tries) = (due, 0);
        }
        self.tries += 1;
        self.next_try = now + WAITS[(self.tries as usize - 1).min(WAITS.len() - 1)];
    }

    /// The backup was made. `trouble`: with something missing.
    pub fn made(&mut self, size: u64, last: Value, trouble: bool) {
        (self.handled, self.tries, self.next_try) = (self.due, 0, 0);
        (self.size, self.last) = (Some(size), Some(last));
        if !trouble {
            self.told = None;
        }
    }

    pub fn failed(&mut self, last: Value, now: i64) {
        // (None left: the settings were saved while it ran. It waits all the same.)
        self.tries = self.tries.max(1);
        self.next_try = now + WAITS[(self.tries as usize - 1).min(WAITS.len() - 1)];
        self.last = Some(last);
    }

    /// The settings were changed: a failed backup that is still owed is tried again soon.
    pub fn try_again(&mut self) {
        (self.tries, self.next_try) = (0, 0);
    }

    /// Whether the user should hear about the last result now: the first time it goes wrong, not for
    /// each new try, and again after a week of it.
    pub fn untold(&self, now: i64) -> Option<String> {
        let kind = self.last.as_ref()?["status"].as_str().filter(|s| *s != "ok")?;
        let told = self.told.as_ref().is_some_and(|(k, at)| k == kind && *at <= now && now - at < REMIND);
        (!told).then(|| kind.to_string())
    }
}

/// Every schedule's [`State`], by id. A missing file is none; one that can't be read as JSON is set
/// aside.
pub fn load_states(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => Ok(o),
        other => {
            crate::base::atomic::set_aside(path, &other.err().map_or_else(|| "not an object".into(), |e| e.to_string()));
            Ok(Map::new())
        }
    }
}

pub fn state_of(all: &Map<String, Value>, id: &str) -> State {
    all.get(id).map(State::from_value).unwrap_or_default()
}

/// Stores one state and drops those of schedules that are gone (`ids`: the ones there are).
pub fn save_state(path: &Path, id: &str, state: &State, ids: &[String]) -> Result<(), String> {
    let mut all = load_states(path)?;
    all.insert(id.into(), state.to_value());
    write_states(path, all, ids)
}

/// Drops the states of schedules that are gone.
pub fn forget_others(path: &Path, ids: &[String]) -> Result<(), String> {
    let all = load_states(path)?;
    if all.keys().all(|k| ids.contains(k)) {
        return Ok(());
    }
    write_states(path, all, ids)
}

fn write_states(path: &Path, mut all: Map<String, Value>, ids: &[String]) -> Result<(), String> {
    all.retain(|k, _| ids.contains(k));
    let text = serde_json::to_string_pretty(&Value::Object(all)).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Why an automatic backup was not made, as the window can say it in its own language.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    FolderMissing(PathBuf),
    /// The folder didn't answer in time (a NAS that is off).
    FolderSilent(PathBuf),
    /// The same for the site's own folder.
    SiteSilent(PathBuf),
    DiskFull { folder: PathBuf, free: u64, need: u64 },
    /// It filled up while the backup was written.
    DiskFilled(PathBuf),
    TooLong { hours: u64 },
    Other(String),
}

impl Problem {
    pub fn code(&self) -> &'static str {
        match self {
            Problem::FolderMissing(_) => "folderMissing",
            Problem::FolderSilent(_) => "folderSilent",
            Problem::SiteSilent(_) => "siteSilent",
            Problem::DiskFull { .. } => "diskFull",
            Problem::DiskFilled(_) => "diskFilled",
            Problem::TooLong { .. } => "tooLong",
            Problem::Other(_) => "other",
        }
    }

    pub fn to_value(&self) -> Value {
        let mut v = json!({ "code": self.code(), "message": self.to_string() });
        match self {
            Problem::FolderMissing(f) | Problem::FolderSilent(f) | Problem::SiteSilent(f) | Problem::DiskFilled(f) => v["folder"] = json!(f),
            Problem::DiskFull { folder, free, need } => {
                v["folder"] = json!(folder);
                v["free"] = json!(free);
                v["need"] = json!(need);
            }
            Problem::TooLong { hours } => v["hours"] = json!(hours),
            Problem::Other(_) => {}
        }
        v
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let gb = |n: u64| n as f64 / 1e9;
        match self {
            Problem::FolderMissing(p) => write!(f, "The backup folder {} isn't there. Connect the drive or choose another folder.", p.display()),
            Problem::FolderSilent(p) => write!(f, "The backup folder {} doesn't answer. Check that the drive or network storage is on, or choose another folder.", p.display()),
            Problem::SiteSilent(p) => write!(f, "The site's folder {} doesn't answer. Check that the drive or network storage it is on is there.", p.display()),
            Problem::DiskFull { folder, free, need } => write!(f, "Not enough free space in {}: {:.1} GB free, about {:.1} GB needed. Free some space or choose another folder.", folder.display(), gb(*free), gb(*need)),
            Problem::DiskFilled(p) => write!(f, "The disk of {} filled up while the backup was written. Free some space or choose another folder.", p.display()),
            Problem::TooLong { hours } => write!(f, "The backup took longer than {hours} hours and was stopped."),
            Problem::Other(e) => f.write_str(e),
        }
    }
}

/// Where a schedule keeps its backups. `Folder` is the only one: an account in the cloud would build
/// the archive in a folder of its own (`prepare`) and send it off in `keep`.
///
/// Every call can block for as long as the storage does; the engine puts limits on them.
pub trait Destination: Send + Sync {
    /// Checks that a backup of about `need` bytes can be put there, and gives the folder to build
    /// it in.
    fn prepare(&self, need: u64) -> Result<PathBuf, Problem>;
    /// Takes the finished archive, already checked. Returns where it is now.
    fn keep(&self, built: PathBuf) -> Result<PathBuf, Problem>;
    /// The backups `schedule` made there, and only those.
    fn made(&self, schedule: &str) -> Result<Vec<site_backup::Made>, String>;
    fn remove(&self, backup: &site_backup::Made) -> Result<(), String>;
}

/// A folder of this computer, of a drive or on the network.
pub struct Folder {
    pub path: PathBuf,
    pub site: String,
    /// EnvKit's own folder, made when missing. The user's never is: with the drive unplugged that
    /// would fill the disk underneath.
    pub ours: bool,
    /// Free bytes there, None when unknown.
    pub free: fn(&Path) -> Option<u64>,
}

/// Left free on the disk after a backup.
const RESERVE: u64 = 500 << 20;

impl Destination for Folder {
    fn prepare(&self, need: u64) -> Result<PathBuf, Problem> {
        if self.ours {
            std::fs::create_dir_all(&self.path).map_err(|e| Problem::Other(format!("{}: {e}", self.path.display())))?;
        } else if !self.path.is_dir() {
            return Err(Problem::FolderMissing(self.path.clone()));
        }
        let need = need.saturating_add(RESERVE);
        match (self.free)(&self.path) {
            Some(free) if free < need => Err(Problem::DiskFull { folder: self.path.clone(), free, need }),
            Some(_) => Ok(self.path.clone()),
            // Unknown is no reason to never back up there. If the disk fills up, that is its own failure.
            None => {
                tracing::warn!("automatic backup: the free space of {} is unknown", self.path.display());
                Ok(self.path.clone())
            }
        }
    }

    fn keep(&self, built: PathBuf) -> Result<PathBuf, Problem> {
        Ok(built)
    }

    fn made(&self, schedule: &str) -> Result<Vec<site_backup::Made>, String> {
        site_backup::made_by(&self.path, &self.site, schedule)
    }

    fn remove(&self, backup: &site_backup::Made) -> Result<(), String> {
        site_backup::remove(&backup.path)
    }
}

/// Deletes the schedule's own backups beyond the newest `keep`, after `new` was made. Those without
/// their database are counted apart: they never push out a complete one. Returns what was deleted, and
/// why one that should have been was not.
pub fn prune(dest: &dyn Destination, schedule: &str, keep: u32, new: &Path) -> Result<(Vec<PathBuf>, Option<String>), String> {
    let mut all = dest.made(schedule)?;
    let Some(at) = all.iter().position(|m| m.path == new) else {
        return Err(format!("{} is not there any more, so no older backup was deleted.", new.display()));
    };
    let new = all.swap_remove(at);
    all.sort_by(|a, b| b.created.cmp(&a.created));
    let (mut gone, mut kept) = (vec![], None);
    for incomplete in [false, true] {
        if new.incomplete && !incomplete {
            continue;
        }
        let room = (keep.max(1) as usize) - usize::from(new.incomplete == incomplete);
        for m in all.iter().filter(|m| m.incomplete == incomplete).skip(room) {
            match dest.remove(m) {
                Ok(()) => gone.push(m.path.clone()),
                Err(e) => drop(kept.get_or_insert(e)),
            }
        }
    }
    Ok((gone, kept))
}

#[cfg(test)]
#[path = "backup_schedule_tests.rs"]
mod tests;
