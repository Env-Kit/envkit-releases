//! Automatic site backups: runs the due ones, one after the other, and keeps how they went. The
//! rules (when, which old ones go) are `sites/backup_schedule.rs`; the archive is made by the same
//! code as one made by hand (`make_site_backup`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base::sync::Lock;
use crate::engine::Engine;
use crate::services::installer::iso_ms;
use crate::services::supervisor::Event;
use crate::settings::config::{ConfigStore, Site};
use crate::sites::backup_schedule::{self as bs, Destination, Folder, Problem, Schedule, State};
use crate::sites::cron::{local_tm, Tm};
use crate::sites::site_backup;

/// After a start, and after the computer slept: services and the network come up first.
const SETTLE: i64 = 2 * 60;
/// A folder that says nothing for this long is not there (a NAS that is off).
const FOLDER_LIMIT: Duration = Duration::from_secs(15);
/// The same while the Backups page waits.
const LIST_LIMIT: Duration = Duration::from_secs(5);
/// Adding up the sizes of a site's files stops here, with what it has by then.
const SCAN_LIMIT: Duration = Duration::from_secs(5 * 60);
const PRUNE_LIMIT: Duration = Duration::from_secs(5 * 60);
/// The longest one backup may take, so that a drive that hangs doesn't hold up the other sites.
const RUN_LIMIT_HOURS: u64 = 6;

/// What is being backed up or restored right now.
#[derive(Default)]
pub(crate) struct Backups {
    /// Sites with a backup or a restore under way.
    busy: Arc<std::sync::Mutex<HashSet<String>>>,
    /// The site whose automatic backup runs.
    running: std::sync::Mutex<Option<String>>,
    /// Folders that didn't answer and still hold a thread: not asked again until they do.
    silent: Arc<std::sync::Mutex<HashSet<PathBuf>>>,
    ticking: AtomicBool,
    /// Held while a schedule's settings are changed: a save that waits for a folder must not write
    /// back what another one changed meanwhile.
    saving: tokio::sync::Mutex<()>,
    /// Held while `backup-schedules.json` is read and written.
    states: Arc<std::sync::Mutex<States>>,
}

/// What `backup-schedules.json` doesn't have, by schedule.
#[derive(Default)]
struct States {
    /// States that couldn't be written. They count instead of the file's.
    unsaved: HashMap<String, State>,
    /// While the file can't be read: what the user is told.
    unread: HashMap<String, State>,
}

impl States {
    fn read(&mut self, file: &Path, id: &str) -> Result<State, String> {
        if let Some(state) = self.unsaved.get(id) {
            return Ok(state.clone());
        }
        let state = bs::state_of(&bs::load_states(file)?, id);
        self.unread.remove(id);
        Ok(state)
    }
}

/// One backup or restore of a site, until it is dropped.
pub(crate) struct Busy {
    all: Arc<std::sync::Mutex<HashSet<String>>>,
    name: String,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.all.guard().remove(&self.name);
    }
}

impl Backups {
    pub(crate) fn enter(&self, name: &str) -> Result<Busy, String> {
        if !self.busy.guard().insert(name.to_string()) {
            return Err(format!("A backup or restore of {name} is running. Try again when it is done."));
        }
        Ok(Busy { all: self.busy.clone(), name: name.to_string() })
    }

    fn is_busy(&self, name: &str) -> bool {
        self.busy.guard().contains(name)
    }

    /// [`on_folder`], with the folders known to be silent.
    async fn on_folder<T: Send + 'static>(&self, folder: &Path, limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> Result<T, Problem> {
        on_folder(self.silent.clone(), folder.to_path_buf(), limit, work).await
    }
}

/// Work on a folder that may be on a drive or a network that doesn't answer.
async fn on_folder<T: Send + 'static>(silent: Arc<std::sync::Mutex<HashSet<PathBuf>>>, folder: PathBuf, limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> Result<T, Problem> {
    if silent.guard().contains(&folder) {
        return Err(Problem::FolderSilent(folder));
    }
    let mut task = tokio::task::spawn_blocking(work);
    match tokio::time::timeout(limit, &mut task).await {
        Ok(r) => r.map_err(|e| Problem::Other(e.to_string())),
        Err(_) => {
            silent.guard().insert(folder.clone());
            let gone = folder.clone();
            tokio::spawn(async move {
                let _ = task.await;
                silent.guard().remove(&gone);
            });
            Err(Problem::FolderSilent(folder))
        }
    }
}

/// One automatic backup being made.
#[derive(Clone)]
pub(super) struct Run {
    pub(super) schedule: String,
    pub(super) at: i64,
    stop: Arc<AtomicBool>,
    config: Arc<ConfigStore>,
    /// When the config was last asked whether the site is still there.
    asked: Cell<Instant>,
}

impl Run {
    /// It took too long, or the site was removed meanwhile.
    pub(super) fn stopped(&self) -> bool {
        if self.asked.get().elapsed() >= Duration::from_secs(2) {
            self.asked.set(Instant::now());
            if !self.config.get().sites.iter().any(|s| schedule_id(s) == Some(&self.schedule)) {
                self.stop.store(true, Ordering::SeqCst);
            }
        }
        self.stop.load(Ordering::SeqCst)
    }
}

fn schedule_id(site: &Site) -> Option<&str> {
    site.backup_schedule.as_ref()?["id"].as_str()
}

fn schedule_of(site: &Site) -> Option<Schedule> {
    Schedule::from_value(site.backup_schedule.as_ref()?)
}

/// The time, or a test's.
pub(super) struct Clock {
    pub(super) now: Box<dyn Fn() -> i64 + Send + Sync>,
    pub(super) local: fn(i64) -> Tm,
}

impl Clock {
    fn system() -> Self {
        Clock { now: Box::new(unix_now), local: local_tm }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn iso(at: i64) -> String {
    iso_ms(at.max(0) as u64 * 1000)
}

/// Whether an error is the disk running full: Windows 112 and 39, 28 elsewhere.
fn disk_is_full(error: &str) -> bool {
    let codes: &[&str] = if cfg!(windows) { &["(os error 112)", "(os error 39)"] } else { &["(os error 28)"] };
    codes.iter().any(|c| error.contains(c))
}

impl Engine {
    fn backup_states_file(&self) -> PathBuf {
        self.data.root().join("backup-schedules.json")
    }

    /// Looks once a minute for backups that are due. Not in a daemon that a terminal command started.
    pub(super) fn spawn_backup_ticker(engine: &Arc<Self>) {
        let weak = Arc::downgrade(engine);
        tokio::spawn(async move {
            let clock = Clock::system();
            let mut seen = unix_now();
            let mut from = seen + SETTLE;
            loop {
                tokio::time::sleep(Duration::from_secs((60 - unix_now().rem_euclid(60)) as u64)).await;
                let Some(e) = weak.upgrade() else { break };
                let now = unix_now();
                // The computer slept, or its clock was set.
                if now - seen > 3 * 60 || now < seen {
                    from = now + SETTLE;
                }
                if now >= from && !e.on_demand() {
                    e.backup_tick(&clock).await;
                }
                seen = unix_now();
            }
        });
    }

    /// Makes the backups that are due, one site after the other.
    pub(super) async fn backup_tick(self: &Arc<Self>, clock: &Clock) {
        if self.backups.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        let sites = self.config.get().sites;
        let ids: Vec<String> = sites.iter().filter_map(schedule_id).map(str::to_string).collect();
        let forgotten = self.backup_states(move |file, states| {
            states.unsaved.retain(|id, _| ids.contains(id));
            states.unread.retain(|id, _| ids.contains(id));
            if file.exists() { bs::forget_others(file, &ids) } else { Ok(()) }
        });
        if let Err(e) = forgotten.await {
            tracing::warn!("automatic backups: {e}");
        }
        for name in sites.iter().filter(|s| schedule_id(s).is_some()).map(|s| s.name.clone()) {
            // Asked again for each: the one before may have taken an hour.
            let Some((site, schedule)) = self.scheduled(&name) else { continue };
            let now = (clock.now)();
            let (rule, local) = (schedule.clone(), clock.local);
            let noted = self.change_backup_state(&schedule.id, None, move |s| { s.due_now(&rule, now, &local); }).await;
            let known = match noted {
                Ok(state) => Ok(state),
                // Not written, but known: it holds what was made and when to try again.
                Err(e) => self.backups.states.guard().unsaved.get(&schedule.id).cloned().ok_or(e),
            };
            match known {
                Ok(mut state) => {
                    if let Some(due) = state.due_now(&schedule, now, &clock.local) {
                        self.run_backup(&site, &schedule, due, clock).await;
                    }
                }
                Err(e) => self.backup_not_noted(&name, &schedule.id, e, now).await,
            }
            self.tell_backup_trouble(&name, &schedule, (clock.now)()).await;
        }
        self.backups.ticking.store(false, Ordering::SeqCst);
    }

    fn scheduled(&self, name: &str) -> Option<(Site, Schedule)> {
        let site = self.config.get().sites.into_iter().find(|s| s.name == name)?;
        let schedule = schedule_of(&site)?;
        Some((site, schedule))
    }

    /// Works on the schedules' states, one at a time and off the async threads.
    async fn backup_states<T: Send + 'static>(&self, work: impl FnOnce(&Path, &mut States) -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let (states, file) = (self.backups.states.clone(), self.backup_states_file());
        tokio::task::spawn_blocking(move || work(&file, &mut states.guard())).await.map_err(|e| e.to_string())?
    }

    /// Reads a state, changes it and writes it, with nothing in between. One that can't be written is
    /// kept in memory, so that a backup already made is not made again. `base` stands in for a state
    /// that can't be read.
    async fn change_backup_state(&self, id: &str, base: Option<State>, change: impl FnOnce(&mut State) + Send + 'static) -> Result<State, String> {
        let ids: Vec<String> = self.config.get().sites.iter().filter_map(schedule_id).map(str::to_string).collect();
        let id = id.to_string();
        self.backup_states(move |file, states| {
            let mut state = states.read(file, &id).or_else(|e| base.ok_or(e))?;
            let before = state.clone();
            change(&mut state);
            if state == before && !states.unsaved.contains_key(&id) {
                return Ok(state);
            }
            let saved = bs::save_state(file, &id, &state, &ids);
            match saved {
                Ok(()) => drop(states.unsaved.remove(&id)),
                Err(_) => drop(states.unsaved.insert(id, state.clone())),
            }
            saved.map(|()| state)
        })
        .await
    }

    /// The state as the user should see it, also when its file can't be read.
    async fn shown_backup_state(&self, id: &str) -> State {
        let id = id.to_string();
        self.backup_states(move |file, states| Ok(states.read(file, &id).unwrap_or_else(|_| states.unread.get(&id).cloned().unwrap_or_default()))).await.unwrap_or_default()
    }

    /// Nothing is backed up while the state can't be read or written: the same backup would be made
    /// again every minute, and each would push out an older one. That is a failure like any other.
    async fn backup_not_noted(&self, name: &str, id: &str, error: String, now: i64) {
        tracing::warn!("automatic backup of {name}: {error}");
        let problem = Problem::Other(format!("No backup was made, because EnvKit couldn't note it in its data folder. Check that disk's free space and the folder's permissions. {error}"));
        let last = json!({ "status": "failed", "at": iso(now), "error": problem.to_value() });
        let id = id.to_string();
        let new = self
            .backup_states(move |_, states| {
                if let Some(state) = states.unsaved.get_mut(&id) {
                    state.failed(last, now);
                    return Ok(true);
                }
                let state = states.unread.entry(id).or_default();
                let new = state.last.is_none();
                state.last.get_or_insert(last);
                Ok(new)
            })
            .await;
        if new == Ok(true) {
            self.emit(Event::BackupChanged(json!({ "site": name })));
        }
    }

    fn backup_destination(&self, name: &str, schedule: &Schedule) -> Arc<dyn Destination> {
        let default = site_backup::dir(self.data.root(), name);
        Arc::new(Folder {
            ours: schedule.folder.is_none(),
            path: schedule.folder.clone().unwrap_or(default),
            site: name.to_string(),
            free: crate::databases::mysql_upgrade::free_bytes,
        })
    }

    async fn run_backup(self: &Arc<Self>, site: &Site, schedule: &Schedule, due: i64, clock: &Clock) {
        let name = &site.name;
        // One made by hand is running: looked at again in a minute.
        let Ok(busy) = self.backups.enter(name) else { return };
        let now = (clock.now)();
        let begun = match self.change_backup_state(&schedule.id, None, move |s| s.begin(due, now)).await {
            Ok(state) => state,
            Err(e) => return self.backup_not_noted(name, &schedule.id, e, now).await,
        };
        let size = begun.size;
        *self.backups.running.guard() = Some(name.clone());
        self.emit(Event::BackupChanged(json!({ "site": name })));
        let made = self.automatic_backup(site, schedule, size, (clock.now)(), busy).await;
        *self.backups.running.guard() = None;
        // Removed meanwhile: nothing is left to report on, and the backup stays, as others do.
        let still = self.scheduled(name).filter(|(_, s)| s.id == schedule.id);
        if let Some((_, schedule)) = &still {
            let now = (clock.now)();
            // On the state as it is now: the settings may have been saved meanwhile.
            let noted = match made {
                Ok((mut last, size)) => {
                    last["at"] = json!(iso(now));
                    tracing::info!("automatic backup of {name}: {}", last["path"].as_str().unwrap_or_default());
                    let trouble = last["status"] != "ok";
                    self.change_backup_state(&schedule.id, Some(begun), move |s| s.made(size, last, trouble)).await
                }
                Err(p) => {
                    tracing::warn!("automatic backup of {name}: {p}");
                    let last = json!({ "status": "failed", "at": iso(now), "error": p.to_value() });
                    self.change_backup_state(&schedule.id, Some(begun), move |s| s.failed(last, now)).await
                }
            };
            if let Err(e) = noted {
                tracing::warn!("automatic backup of {name}: its result is only kept until EnvKit stops: {e}");
            }
        }
        self.emit(Event::BackupChanged(json!({ "site": name })));
    }

    /// Makes one and deletes what it replaces. Returns the result for the Backups page, and the size.
    async fn automatic_backup(self: &Arc<Self>, site: &Site, schedule: &Schedule, last_size: Option<u64>, now: i64, busy: Busy) -> Result<(Value, u64), Problem> {
        let dest = self.backup_destination(&site.name, schedule);
        let folder = schedule.folder.clone().unwrap_or_else(|| site_backup::dir(self.data.root(), &site.name));
        // Asked every time: a site on a drive that hangs would hold up the others until the run's limit.
        let silent = |_| Problem::SiteSilent(site.root.clone());
        let root = site.root.clone();
        self.backups.on_folder(&site.root, FOLDER_LIMIT, move || root.is_dir()).await.map_err(silent)?;
        // About as big as the last one; the first one is guessed from the files, half of them packed away.
        let need = match last_size {
            Some(n) => n + n / 10,
            None => {
                let root = site.root.clone();
                self.backups.on_folder(&site.root, SCAN_LIMIT + FOLDER_LIMIT, move || site_backup::content_size(&root, Instant::now() + SCAN_LIMIT) / 2).await.map_err(silent)?
            }
        };
        let ask = dest.clone();
        let build_in = self.backups.on_folder(&folder, FOLDER_LIMIT, move || ask.prepare(need)).await??;

        let stop = Arc::new(AtomicBool::new(false));
        let run = Run { schedule: schedule.id.clone(), at: now, stop: stop.clone(), config: self.config.clone(), asked: Cell::new(Instant::now()) };
        let (me, name, to) = (self.clone(), site.name.clone(), dest.clone());
        // On a task of its own: past the limit it still puts the database server back and gives the
        // site free, whenever the drive lets go of it.
        let mut task = tokio::spawn(async move {
            let made = Box::pin(me.make_site_backup(&name, Some(&build_in.to_string_lossy()), Some(run))).await.map_err(Problem::Other)?;
            tokio::task::spawn_blocking(move || {
                let path = to.keep(PathBuf::from(made["path"].as_str().unwrap_or_default()))?;
                let size = std::fs::metadata(&path).map_err(|e| Problem::Other(format!("{}: {e}", path.display())))?.len();
                Ok((made, path, size, busy))
            })
            .await
            .map_err(|e| Problem::Other(e.to_string()))?
        });
        let made = match tokio::time::timeout(Duration::from_secs(RUN_LIMIT_HOURS * 60 * 60), &mut task).await {
            Ok(r) => r.map_err(|e| Problem::Other(e.to_string())).and_then(|r| r),
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                return Err(Problem::TooLong { hours: RUN_LIMIT_HOURS });
            }
        };
        // (Busy until the old ones are gone: a restore must not start from one being deleted.)
        let (made, path, size, _busy) = match made {
            Ok(m) => m,
            Err(Problem::Other(e)) => {
                // A drive pulled out in the middle gives an error about some file: say what it was.
                let ask = dest.clone();
                return Err(match self.backups.on_folder(&folder, FOLDER_LIMIT, move || ask.prepare(0)).await.and_then(|r| r) {
                    Err(p @ (Problem::FolderMissing(_) | Problem::FolderSilent(_))) => p,
                    _ if disk_is_full(&e) => Problem::DiskFilled(folder),
                    _ => Problem::Other(e),
                });
            }
            Err(p) => return Err(p),
        };

        let (id, keep, new) = (schedule.id.clone(), schedule.keep, path.clone());
        // The backup is good either way; that old ones stay is said next to it.
        let old_kept = match self.backups.on_folder(&folder, PRUNE_LIMIT, move || bs::prune(&*dest, &id, keep, &new)).await {
            Ok(Ok((gone, kept))) => {
                if !gone.is_empty() {
                    tracing::info!("automatic backup of {}: {} older one(s) deleted", site.name, gone.len());
                }
                kept
            }
            Ok(Err(e)) => Some(e),
            Err(p) => Some(p.to_string()),
        };
        if let Some(e) = &old_kept {
            tracing::warn!("automatic backup of {}: older ones were not deleted: {e}", site.name);
        }
        let without = made["databasesLeftOut"].as_array().and_then(|a| a.first()).cloned();
        let files: Vec<&Value> = made["leftOut"].as_array().into_iter().flatten().filter(|f| Some(*f) != without.as_ref()).take(20).collect();
        let last = json!({
            "status": if without.is_some() { "incomplete" } else { "ok" },
            "path": path,
            "size": size,
            "reason": without,
            "leftOut": files,
            "oldKept": old_kept,
        });
        Ok((last, size))
    }

    /// Tells the user about a backup that failed or lacks its database, once a window can show it.
    async fn tell_backup_trouble(&self, name: &str, schedule: &Schedule, now: i64) {
        if self.windows_listening.load(Ordering::SeqCst) == 0 {
            return;
        }
        let state = self.shown_backup_state(&schedule.id).await;
        let Some(kind) = state.untold(now).filter(|_| schedule.enabled) else { return };
        let last = state.last.clone().unwrap_or_default();
        let reason = last["error"]["message"].as_str().or(last["reason"].as_str()).unwrap_or_default();
        let (message, key) = if kind == "incomplete" {
            (format!("The automatic backup of {name} was made without its database. {reason}"), "siteDetail.backups.auto.noticeIncomplete")
        } else {
            (format!("The automatic backup of {name} failed. {reason}"), "siteDetail.backups.auto.noticeFailed")
        };
        self.emit(Event::Warning(json!({
            "message": message,
            "source": "backup",
            "key": key,
            "params": { "name": name },
            "route": format!("/sites/{}?tab=backups", crate::sites::cloudflare::encode_component(name)),
            "actionKey": "siteDetail.backups.auto.noticeOpen",
            // One desktop notice for this result (the shell).
            "id": format!("{}:{}", schedule.id, last["at"].as_str().unwrap_or_default()),
            "site": name,
        })));
        let (id, told) = (schedule.id.clone(), Some((kind, now)));
        let unread = told.clone();
        let lost = self.backup_states(move |_, states| Ok(states.unread.get_mut(&id).map(|s| s.told = unread).is_some())).await;
        if lost != Ok(true) {
            if let Err(e) = self.change_backup_state(&schedule.id, None, move |s| s.told = told).await {
                tracing::warn!("automatic backup of {name}: {e}");
            }
        }
    }

    /// Site → Backups' automatic backup (op backup.schedule).
    pub async fn backup_schedule(&self, name: &str, check: bool) -> Result<Value, String> {
        let site = self.config.get().sites.into_iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
        let s = schedule_of(&site).unwrap_or_default();
        let state = self.shown_backup_state(&s.id).await;
        let mut out = json!({
            "enabled": s.enabled,
            "every": if s.weekday.is_some() { "weekly" } else { "daily" },
            "weekday": s.weekday,
            "time": s.time(),
            "keep": s.keep,
            "folder": s.folder,
            "defaultFolder": site_backup::dir(self.data.root(), name),
            "next": s.enabled.then(|| s.next(unix_now(), &local_tm)).flatten().map(iso),
            "nextTry": (s.enabled && state.tries > 0 && state.next_try > unix_now()).then(|| iso(state.next_try)),
            "running": self.backups.running.guard().as_deref() == Some(name),
            "last": state.last,
        });
        if let Some(folder) = s.folder.filter(|_| check) {
            let dir = folder.clone();
            out["folderOk"] = json!(self.backups.on_folder(&folder, LIST_LIMIT, move || dir.is_dir()).await.unwrap_or(false));
        }
        Ok(out)
    }

    /// Changes a site's automatic backup (op backup.setSchedule): the keys of `patch` that are there.
    pub async fn set_backup_schedule(&self, name: &str, patch: &Value) -> Result<Value, String> {
        let _one = self.backups.saving.lock().await;
        let cfg = self.config.get();
        let site = cfg.sites.iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
        let old = schedule_of(site);
        let mut s = old.clone().unwrap_or_default();
        let given = |k: &str| patch.get(k).filter(|v| !v.is_null());
        if let Some(v) = given("enabled") {
            s.enabled = v.as_bool().ok_or("enabled is true or false")?;
        }
        if let Some(v) = given("every") {
            s.weekday = match v.as_str() {
                Some("daily") => None,
                Some("weekly") => Some(s.weekday.unwrap_or(0)),
                _ => return Err(format!("{v}: a backup is made daily or weekly.")),
            };
        }
        if let Some(v) = given("weekday").filter(|_| s.weekday.is_some()) {
            s.weekday = Some(v.as_u64().filter(|d| *d < 7).ok_or_else(|| format!("{v}: a weekday is 0 (Sunday) to 6."))? as u32);
        }
        if let Some(v) = given("time") {
            (s.hour, s.minute) = v.as_str().and_then(bs::parse_time).ok_or_else(|| format!("{v}: a time is HH:MM, 00:00 to 23:59."))?;
        }
        if let Some(v) = given("keep") {
            s.keep = v.as_u64().filter(|k| (1..=bs::KEEP_MAX as u64).contains(k)).ok_or_else(|| format!("{v}: keep 1 to {} backups.", bs::KEEP_MAX))? as u32;
        }
        let picked = match patch.get("folder") {
            None => s.folder.clone(),
            Some(Value::Null) => None,
            Some(v) => Some(v.as_str().map(PathBuf::from).filter(|p| p.is_absolute()).ok_or_else(|| format!("{v}: give the folder's full path."))?),
        };
        let turned_on = s.enabled && !old.as_ref().is_some_and(|o| o.enabled);
        if picked != s.folder {
            let folder = match picked {
                Some(p) => Some(self.new_backup_folder(name, p, cfg.sites.iter().map(|s| s.root.clone()).collect()).await?),
                None => None,
            };
            s.move_to(folder);
        } else if let Some(folder) = s.folder.clone().filter(|_| turned_on) {
            let dir = folder.clone();
            if !self.backups.on_folder(&folder, FOLDER_LIMIT, move || dir.is_dir()).await.map_err(|p| p.to_string())? {
                return Err(Problem::FolderMissing(folder).to_string());
            }
        }
        let when = |s: &Schedule| (s.weekday, s.hour, s.minute);
        if turned_on || old.as_ref().is_none_or(|o| when(o) != when(&s)) {
            // Starts from here: a time that passed already today is not made up for.
            s.since = unix_now();
        }
        self.config
            .update_site(name, |site| {
                site.backup_schedule = Some(s.to_value(site.backup_schedule.as_ref()));
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let again = |s: &mut State| if s.tries > 0 { s.try_again() };
        if let Err(e) = self.change_backup_state(&s.id, None, again).await {
            tracing::warn!("automatic backup of {name}: {e}");
        }
        self.emit(Event::BackupChanged(json!({ "site": name })));
        self.backup_schedule(name, true).await
    }

    /// The folder for the site's backups in the one the user picked, made here and never again: when
    /// it is gone later, the drive is.
    async fn new_backup_folder(&self, name: &str, picked: PathBuf, roots: Vec<PathBuf>) -> Result<PathBuf, String> {
        let site = name.to_string();
        let folder = picked.clone();
        self.backups
            .on_folder(&picked, FOLDER_LIMIT, move || {
                let real = |p: &Path| p.canonicalize().map_err(|_| Problem::FolderMissing(p.to_path_buf()).to_string());
                if !folder.is_dir() {
                    return Err(Problem::FolderMissing(folder).to_string());
                }
                let within = real(&folder)?;
                // It would be in its own next backup, and the web server may serve it.
                if let Some(root) = roots.iter().find(|r| r.canonicalize().is_ok_and(|r| within.starts_with(r))) {
                    return Err(format!("{} is inside a site's folder ({}). Choose a folder outside of your sites.", folder.display(), root.display()));
                }
                let target = if folder.file_name().is_some_and(|n| n.to_string_lossy() == site) { folder } else { folder.join(&site) };
                if roots.iter().any(|r| r.canonicalize().is_ok_and(|r| target.canonicalize().is_ok_and(|t| t.starts_with(r)))) {
                    return Err(format!("{} is a site's folder. Choose a folder outside of your sites.", target.display()));
                }
                std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
                Ok(target)
            })
            .await
            .map_err(|p| p.to_string())?
    }

    /// listSiteBackupArchives: `{ backups }`, newest first: those in the site's own backups folder and
    /// the automatic ones in the folder its schedule writes to, or wrote to before. A folder that
    /// doesn't answer is left out.
    pub async fn list_site_backups(&self, name: &str) -> Result<Value, String> {
        let site = self.config.get().sites.into_iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
        let own = site_backup::dir(self.data.root(), name);
        let busy = self.backups.is_busy(name);
        let schedule = schedule_of(&site);
        let others: Vec<PathBuf> = schedule.into_iter().flat_map(|s| s.folder.into_iter().chain(s.earlier_folders)).filter(|f| *f != own).collect();
        let (folder, site) = (own.clone(), name.to_string());
        let mut all = tokio::task::spawn_blocking(move || {
            if !busy {
                site_backup::remove_stale_partials(&folder, &site);
            }
            site_backup::list(&folder, &site)
        })
        .await
        .map_err(|e| e.to_string())?;
        // All at once: several that don't answer cost the wait once.
        let mut asked = tokio::task::JoinSet::new();
        for folder in others {
            let (silent, dir, site) = (self.backups.silent.clone(), folder.clone(), name.to_string());
            asked.spawn(on_folder(silent, folder, LIST_LIMIT, move || site_backup::list(&dir, &site)));
        }
        while let Some(found) = asked.join_next().await {
            all.extend(found.into_iter().flatten().flatten().filter(|b| b["automatic"] == true));
        }
        all.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
        Ok(json!({ "backups": all }))
    }
}

#[cfg(test)]
#[path = "backup_schedule_tests.rs"]
mod tests;
