//! The supervisor owns every service process it starts.
//!
//! One task per service serialises its commands, so a start always waits for a
//! stop in flight (it would otherwise adopt the dying server, see mysql-stop.ts).
//! Every state change is pushed as an [`Event`]; nobody polls.

use std::collections::{BTreeMap, VecDeque};
use std::fs::OpenOptions;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use envkit_platform::{Platform, PortState, Signal};
use serde::Serialize;
use tokio::process::Child;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::settings::manifest::{LaunchSpec, ReadyWait, Restart};
use crate::base::sync::{Lock, RwLockExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Stopped,
    Starting,
    Running,
    Stopping,
    /// Crashed; waiting before the next automatic start.
    Backoff,
    Failed,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ServiceStatus {
    pub id: String,
    pub state: State,
    pub pid: Option<u32>,
    pub ports: Vec<u16>,
    pub reason: Option<String>,
    pub restarts: u32,
    /// Exit code of the last exit (None: never exited, or ended by a signal). After a failed start
    /// it is that start's own: None when no program ran, never the code of a run before it.
    pub last_exit: Option<i32>,
    /// Unix ms of the last state change.
    pub since: u64,
    /// How the last stop ended: true when the service took its stop signal and exited on its
    /// own, false when it had to be killed (no stop signal could be sent, or it did not exit in
    /// time). None until a stop. A database's data is only safe to copy after a graceful one.
    #[serde(rename = "gracefulStop", skip_serializing_if = "Option::is_none")]
    pub graceful_stop: Option<bool>,
}

impl ServiceStatus {
    /// A service that has never run.
    pub fn stopped(id: &str) -> Self {
        Self { id: id.to_string(), state: State::Stopped, pid: None, ports: vec![], reason: None, restarts: 0, last_exit: None, since: now_ms(), graceful_stop: None }
    }

    /// What a start or restart answered, for a caller that goes on only when the service is
    /// up: a start that failed comes back from the supervisor as a status too (`failed` and
    /// why), not as an error. Up is Running, or Starting (a PostgreSQL left recovering: it
    /// runs and is shown as running once it answers). Anything else is the error, with the
    /// status's own reason.
    pub fn started(self) -> Result<ServiceStatus, String> {
        match self.state {
            State::Running | State::Starting => Ok(self),
            State::Failed | State::Backoff => Err(self.reason.unwrap_or_else(|| format!("{} did not start.", self.id))),
            State::Stopped | State::Stopping => Err(self.reason.unwrap_or_else(|| format!("{} was stopped while it was starting.", self.id))),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "lowercase")]
pub enum Event {
    Service(ServiceStatus),
    Sites(serde_json::Value),
    /// A line of a running op's progress (`progress::Sink`).
    Progress(crate::base::progress::ProgressEvent),
    /// A Debug window / Dumps page event, as stored in the hub (Electron's envkit:debug:event).
    #[serde(rename = "debug.event")]
    DebugEvent(serde_json::Value),
    /// New text (or a continuity event) of a followed log (envkit:logs:append).
    #[serde(rename = "logs.append")]
    LogAppend(serde_json::Value),
    /// Mailpit caught a message: `{ id, from, subject, notify }` (envkit:mailpit:new).
    #[serde(rename = "mailpit.new")]
    MailpitNew(serde_json::Value),
    /// Mailpit's counts changed: `{ unread, total }` (envkit:mailpit:stats).
    #[serde(rename = "mailpit.stats")]
    MailpitStats(serde_json::Value),
    /// Show a caught message: `{ id }` (envkit:mailpit:open, from a notification click).
    #[serde(rename = "mailpit.open")]
    MailpitOpen(serde_json::Value),
    /// A bot run changed (envkit:aiops:run): the whole RunRecord.
    #[serde(rename = "aiops.run")]
    AiopsRun(serde_json::Value),
    /// Bot runs were deleted: `{ ids }`, so open windows drop them.
    #[serde(rename = "aiops.runsRemoved")]
    AiopsRunsRemoved(serde_json::Value),
    /// An update status (envkit:update:status): every check / download step, to every client.
    #[serde(rename = "update.status")]
    UpdateStatus(serde_json::Value),
    /// The support card's config changed after a fetch (envkit:support:changed).
    #[serde(rename = "support.changed")]
    SupportChanged(serde_json::Value),
    /// The unseen announcements, after a heartbeat brought new ones or one was marked seen
    /// (envkit:announcements).
    #[serde(rename = "announcements.changed")]
    Announcements(serde_json::Value),
    /// config.toml or sites.json was edited outside EnvKit and read again (envkit:external:changed).
    #[serde(rename = "config.changed")]
    ConfigChanged(serde_json::Value),
    /// An AI client asked for the window (MCP open_app): `{ page?, route? }` (envkit:nav).
    #[serde(rename = "app.open")]
    AppOpen(serde_json::Value),
    /// Every share after a change, oldest first (envkit:share:changed): starting → live →
    /// reconnecting → stopped / expired, and a stop that removed one.
    #[serde(rename = "share.changed")]
    ShareChanged(serde_json::Value),
    /// A step of the launch start (envkit:bootstrap:phase): "listed", `{ kind: "starting" |
    /// "started", service }`, "finishing".
    #[serde(rename = "boot.phase")]
    BootPhase(serde_json::Value),
    /// The launch start finished (envkit:bootstrap:done).
    #[serde(rename = "boot.done")]
    BootDone(serde_json::Value),
    /// Something the user should know that no op returned to them (a hosts sync that failed
    /// behind a site add): `{ message, source }`, shown as a warning toast.
    #[serde(rename = "app.warning")]
    Warning(serde_json::Value),
    /// A step of EnvKit's own install of the Microsoft Visual C++ runtime (Windows, after PHP or
    /// a database failed to start for lack of it): `{ phase: "check" | "download" | "install" |
    /// "done" | "failed", message, percent }`, shown as a progress card by the window.
    #[serde(rename = "app.runtimeProgress")]
    RuntimeProgress(serde_json::Value),
    /// A new alert for the sites on servers (extensions.rs): the window lists it and its shell
    /// raises a desktop notice.
    #[serde(rename = "servers.alert")]
    ServersAlert(serde_json::Value),
    /// Show the Servers page (on `{ site }`): a notice was clicked.
    #[serde(rename = "servers.open")]
    ServersOpen(serde_json::Value),
    /// An AI tool ran a command or wrote a file on a server (`{ server, name, tool, detail }`,
    /// at most one per server every 30 s): the window shows a notice.
    #[serde(rename = "servers.sshAi")]
    SshAi(serde_json::Value),
    /// A site's automatic backup started, ended or got other settings: `{ site }`.
    #[serde(rename = "backup.changed")]
    BackupChanged(serde_json::Value),
    /// The SSH tab layout changed (ssh.setLayout, or a closed tab pruned from it): the whole doc
    /// of ssh.layout, so every window draws the same splits.
    #[serde(rename = "servers.sshLayout")]
    SshLayout(serde_json::Value),
    /// The saved SSH sessions changed (a session, group, environment tag or snippet saved,
    /// moved, deleted or imported): `{ op }`, so every window lists them again.
    #[serde(rename = "servers.sshSessions")]
    SshSessions(serde_json::Value),
}

/// Builds the launch spec right before each start, so config changes apply.
pub type Prepare = Arc<dyn Fn() -> Result<LaunchSpec, String> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct Tuning {
    /// How long an ordinary service may take to answer on its port.
    pub ready_timeout: Duration,
    /// The same for a site's dev server (`ng serve`, a cold Next.js build).
    pub dev_ready_timeout: Duration,
    /// The most a database is waited for while it shows signs of life (crash recovery, InnoDB
    /// redo replay, a data-dictionary upgrade). A PostgreSQL that answers "starting up" is
    /// not stopped after it either: the start is reported as still recovering and it stays.
    pub db_ready_timeout: Duration,
    /// How long a starting database may show no sign of life (no "starting up" answer, nothing
    /// new in its log) before the start gives up.
    pub db_quiet_timeout: Duration,
    pub backoff: Vec<Duration>,
    pub crash_window: Duration,
    pub max_crashes: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        let secs = [1, 2, 4, 8, 16, 30];
        Self {
            ready_timeout: Duration::from_secs(15),
            dev_ready_timeout: Duration::from_secs(120),
            db_ready_timeout: Duration::from_secs(300),
            db_quiet_timeout: Duration::from_secs(60),
            backoff: secs.iter().map(|s| Duration::from_secs(*s)).collect(),
            crash_window: Duration::from_secs(60),
            max_crashes: 5,
        }
    }
}

enum Cmd {
    Start(oneshot::Sender<ServiceStatus>),
    Stop(oneshot::Sender<ServiceStatus>),
    Restart(oneshot::Sender<ServiceStatus>),
    /// Forward a signal to the running master (nginx reload = HUP).
    Signal(Signal, oneshot::Sender<Result<(), String>>),
}

tokio::task_local! {
    /// The start run this task works for: the Stop all count when the run began
    /// ([`Supervisor::start_run`]).
    static START_RUN: u64;
    /// The hold this task works under ([`Supervisor::as_holder`]): its own starts and stops of
    /// the held units go through.
    static HOLDER: u64;
}

/// The daemon's exit: its stops go through every hold.
const SHUTDOWN_HOLDER: u64 = u64::MAX;

/// Units an operation owns for a while ([`Supervisor::hold`]): a MySQL/MariaDB data carry
/// stops the server, copies its data and starts another version, and a start, stop, Stop all,
/// switch or second carry from anywhere else in between would run a server on half-moved data.
#[derive(Default)]
struct Holds {
    next: AtomicU64,
    /// (token, unit patterns, the refusal's message). A pattern ending in `-` is a prefix.
    list: Mutex<Vec<(u64, Vec<String>, String)>>,
}

fn pattern_matches(pattern: &str, id: &str) -> bool {
    id == pattern || (pattern.ends_with('-') && id.starts_with(pattern))
}

/// A hold on some units; released when dropped.
pub struct Hold {
    holds: Arc<Holds>,
    token: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.holds.list.guard().retain(|h| h.0 != self.token);
    }
}

/// What lets Stop all, a quit and a data-folder move end the starts still to come of a Start
/// all or launch start in flight (its later services came up after "stopped").
#[derive(Default)]
struct StopGate {
    /// Held shared while a start is handed to its unit and exclusively while `count` moves, so
    /// a start of a run is either queued ahead of the Stop that follows the count, or refused.
    handover: tokio::sync::RwLock<()>,
    /// How many times everything was stopped.
    count: AtomicU64,
    /// The daemon is ending: nothing starts any more.
    closed: AtomicBool,
}

/// The file a unit's output goes to, as its last start opened it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OpenedLog {
    pub file: std::path::PathBuf,
    pub append: bool,
    /// Its length at that start: what follows is this run's. 0 once it was emptied
    /// ([`Supervisor::log_emptied`]).
    pub from: u64,
    /// It was emptied since: a part of this run's text is gone.
    pub emptied: bool,
}

struct Unit {
    tx: mpsc::Sender<Cmd>,
    status: Arc<Mutex<ServiceStatus>>,
    /// The pid of the unit's live child (0: none), also while it is still starting, when the
    /// status has no pid yet: what [`Supervisor::shutdown`] ends when a unit does not stop.
    live: Arc<AtomicU32>,
    /// The deadline (ms) the next Stop waits for the service to exit, 0 = its manifest's
    /// timeout ([`Supervisor::stop_within`]).
    stop_ms: Arc<AtomicU64>,
    /// How often it was asked to start or restart ([`Supervisor::starts`]).
    starts: AtomicU64,
    /// It is being removed: a start asked for now would run a program nothing can stop any more.
    removed: AtomicBool,
    /// The log of the unit's last start and whether it was opened for append ([`open_log`]).
    log: Arc<Mutex<Option<OpenedLog>>>,
}

/// A start its unit has in its queue ([`Supervisor::queue_start`]).
pub struct QueuedStart(oneshot::Receiver<ServiceStatus>);

impl QueuedStart {
    /// How it ended. Stopped: a Stop, or the unit's removal, ended it.
    pub async fn ended(self) -> Result<ServiceStatus, String> {
        self.0.await.map_err(|_| "supervisor stopped".to_string())
    }
}

/// Asked before a running unit is restarted; an Err refuses the restart with that reason.
pub type RestartCheck = Arc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>> + Send + Sync>;

/// A unit whose log says more about a start than its port does: FrankenPHP answers, and a moment
/// later ends because a site's worker didn't boot ([`crate::services::frankenphp_worker`]).
pub trait StartWatch: Send + Sync {
    fn unit(&self) -> &'static str;
    /// Somebody asked for a start or restart (not the automatic one after a crash).
    fn asked(&self);
    /// How long past its port a start waits for [`Self::verdict`]; None = it isn't waited for.
    fn waits(&self) -> Option<Duration>;
    /// How much longer than other services it may need to answer at its port, while [`Self::waits`].
    fn port_waits(&self) -> Duration;
    /// What the log written since the start says: Some(false) = it will not stay up.
    fn verdict(&self, log: &str) -> Option<bool>;
    /// After a failed start, or an exit: true when what failed it was taken out of the config, so the unit is
    /// started again. It has to run out of things to take out.
    fn take_out(&self, log: &str) -> bool;
}

#[derive(Clone)]
pub struct Supervisor {
    /// Fixed services plus units added at runtime (a site's dev server, another PHP version).
    units: Arc<std::sync::RwLock<BTreeMap<String, Arc<Unit>>>>,
    events: broadcast::Sender<Event>,
    platform: Arc<dyn Platform>,
    tuning: Tuning,
    stops: Arc<StopGate>,
    holds: Arc<Holds>,
    restart_check: Arc<std::sync::OnceLock<RestartCheck>>,
    start_watch: Arc<std::sync::OnceLock<Arc<dyn StartWatch>>>,
}

/// The service's log, opened for its stdout and stderr: written at the end. Whether it was opened
/// for append, so that it can be emptied while the service runs (`log_rotation`).
fn open_log(spec: &LaunchSpec) -> std::io::Result<(std::fs::File, bool)> {
    // Rust opens an append-only file on Windows without FILE_WRITE_DATA, and the msys2/cygwin
    // runtime (Redis for Windows) then takes the handle for one it can't write to: everything the
    // program prints was lost, its reason for not starting included. Such a program gets a plain
    // handle standing at the end.
    let msys = || spec.program.parent().is_some_and(|d| ["msys-2.0.dll", "cygwin1.dll"].iter().any(|dll| d.join(dll).is_file()));
    if cfg!(windows) && msys() {
        let mut f = OpenOptions::new().create(true).write(true).truncate(false).open(&spec.log_file)?;
        std::io::Seek::seek(&mut f, std::io::SeekFrom::End(0))?;
        return Ok((f, false));
    }
    Ok((OpenOptions::new().create(true).append(true).open(&spec.log_file)?, true))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Supervisor {
    pub fn new(
        services: Vec<(String, Prepare)>,
        platform: Arc<dyn Platform>,
        events: broadcast::Sender<Event>,
        tuning: Tuning,
    ) -> Self {
        let me = Self { units: Default::default(), events, platform, tuning, stops: Default::default(), holds: Default::default(), restart_check: Default::default(), start_watch: Default::default() };
        for (id, prepare) in services {
            me.add(&id, prepare);
        }
        me
    }

    /// Adds a unit (stopped). An id that already exists keeps its running unit.
    pub fn add(&self, id: &str, prepare: Prepare) -> bool {
        let mut units = self.units.write_guard();
        if units.contains_key(id) {
            return false;
        }
        let (tx, rx) = mpsc::channel(16);
        let status = Arc::new(Mutex::new(ServiceStatus::stopped(id)));
        let live = Arc::new(AtomicU32::new(0));
        let stop_ms = Arc::new(AtomicU64::new(0));
        let log = Arc::new(Mutex::new(None));
        let worker = Worker {
            stop_ms: stop_ms.clone(),
            log: log.clone(),
            prepare,
            platform: self.platform.clone(),
            events: self.events.clone(),
            status: status.clone(),
            tuning: self.tuning.clone(),
            crashes: VecDeque::new(),
            live: live.clone(),
            waiting: vec![],
            deferred: VecDeque::new(),
            id: id.to_string(),
            start_watch: self.start_watch.clone(),
            log_from: NO_LOG,
            start_exit: None,
        };
        tokio::spawn(worker.run(rx));
        units.insert(id.to_string(), Arc::new(Unit { tx, status, live, stop_ms, starts: AtomicU64::new(0), removed: AtomicBool::new(false), log }));
        true
    }

    /// Stops a runtime unit and forgets it (its worker ends when the channel closes). A start or
    /// restart asked for meanwhile is answered with Stopped: queued behind the Stop, it would run
    /// on after the unit is forgotten and keep the port from the one that takes its place.
    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let Ok(unit) = self.unit(id) else { return Ok(()) };
        if let Some(why) = self.held(id) {
            return Err(why);
        }
        {
            let _handover = self.stops.handover.write().await;
            unit.removed.store(true, Ordering::SeqCst);
        }
        if let Err(e) = self.stop(id).await {
            // Forgotten by another removal while this one waited: done. Else it stays.
            if self.unit(id).is_ok_and(|u| Arc::ptr_eq(&u, &unit)) {
                unit.removed.store(false, Ordering::SeqCst);
                return Err(e);
            }
            return Ok(());
        }
        let mut units = self.units.write_guard();
        // Two removals at once: the second must not take what was added after the first.
        if units.get(id).is_some_and(|u| Arc::ptr_eq(u, &unit)) {
            units.remove(id);
        }
        Ok(())
    }

    pub fn ids(&self) -> Vec<String> {
        self.units.read_guard().keys().cloned().collect()
    }

    fn unit(&self, id: &str) -> Result<Arc<Unit>, String> {
        self.units.read_guard().get(id).cloned().ok_or_else(|| format!("unknown service {id:?}"))
    }

    pub fn status(&self, id: &str) -> Option<ServiceStatus> {
        self.units.read_guard().get(id).map(|u| u.status.guard().clone())
    }

    pub fn all(&self) -> Vec<ServiceStatus> {
        self.units.read_guard().values().map(|u| u.status.guard().clone()).collect()
    }

    /// The logs of the units started since the daemon came up: (id, file, opened for append).
    pub fn logs(&self) -> Vec<(String, std::path::PathBuf, bool)> {
        self.units.read_guard().iter().filter_map(|(id, u)| u.log.guard().clone().map(|l| (id.clone(), l.file, l.append))).collect()
    }

    /// The log of a unit's last start.
    pub(crate) fn run_log(&self, id: &str) -> Option<OpenedLog> {
        self.units.read_guard().get(id).and_then(|u| u.log.guard().clone())
    }

    /// The log `file` was emptied while its unit runs: all it holds from now on is this run's.
    pub(crate) fn log_emptied(&self, file: &std::path::Path) {
        for u in self.units.read_guard().values() {
            if let Some(l) = u.log.guard().as_mut().filter(|l| l.file == file) {
                l.from = 0;
                l.emptied = true;
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Takes the units matching `patterns` (`mariadb`, `mysql-` = every `mysql-<version>` unit)
    /// for one operation: until the returned [`Hold`] is dropped, a start, stop, restart or
    /// signal of them is refused with `reason`, except from the holder's own work
    /// ([`Self::as_holder`]) and the daemon's exit. Refused with the other hold's reason when
    /// one already covers any of them.
    pub fn hold(&self, patterns: &[&str], reason: &str) -> Result<Hold, String> {
        let mut list = self.holds.list.guard();
        if let Some(h) = list.iter().find(|h| h.1.iter().any(|q| patterns.iter().any(|p| p == q))) {
            return Err(h.2.clone());
        }
        let token = self.holds.next.fetch_add(1, Ordering::SeqCst) + 1;
        list.push((token, patterns.iter().map(|p| p.to_string()).collect(), reason.to_string()));
        Ok(Hold { holds: self.holds.clone(), token })
    }

    /// Runs `work` as the holder of `hold`: its starts and stops of the held units go through.
    pub async fn as_holder<F: std::future::Future>(&self, hold: &Hold, work: F) -> F::Output {
        HOLDER.scope(hold.token, work).await
    }

    /// Whether this task runs as the holder of a hold ([`Self::as_holder`]; not the daemon's exit).
    pub fn in_hold(&self) -> bool {
        HOLDER.try_with(|t| *t).is_ok_and(|t| t != SHUTDOWN_HOLDER)
    }

    /// Why `id` can't be started or stopped by this task right now (another operation holds it).
    pub fn held(&self, id: &str) -> Option<String> {
        let me = HOLDER.try_with(|t| *t).ok();
        if me == Some(SHUTDOWN_HOLDER) {
            return None;
        }
        self.holds.list.guard().iter().find(|h| Some(h.0) != me && h.1.iter().any(|p| pattern_matches(p, id))).map(|h| h.2.clone())
    }

    async fn send(&self, id: &str, make: impl FnOnce(oneshot::Sender<ServiceStatus>) -> Cmd) -> Result<ServiceStatus, String> {
        if let Some(why) = self.held(id) {
            return Err(why);
        }
        let unit = self.unit(id)?;
        let (tx, rx) = oneshot::channel();
        unit.tx.send(make(tx)).await.map_err(|_| "supervisor stopped".to_string())?;
        rx.await.map_err(|_| "supervisor stopped".to_string())
    }

    /// A start or restart: handed to the unit unless the daemon is ending, or this task
    /// belongs to a start run that a Stop all has ended since.
    async fn send_start(&self, id: &str, make: impl FnOnce(oneshot::Sender<ServiceStatus>) -> Cmd) -> Result<QueuedStart, String> {
        if let Some(why) = self.held(id) {
            return Err(why);
        }
        let unit = self.unit(id)?;
        let (tx, rx) = oneshot::channel();
        {
            let _handover = self.stops.handover.read().await;
            if self.stops.closed.load(Ordering::SeqCst) {
                return Err(format!("{id} was not started: EnvKit is quitting."));
            }
            if self.run_cancelled() {
                return Err(format!("{id} was not started: everything was stopped (Stop all) while the others were starting."));
            }
            if unit.removed.load(Ordering::SeqCst) {
                let _ = tx.send(ServiceStatus::stopped(id));
                return Ok(QueuedStart(rx));
            }
            unit.starts.fetch_add(1, Ordering::SeqCst);
            unit.tx.send(make(tx)).await.map_err(|_| "supervisor stopped".to_string())?;
        }
        Ok(QueuedStart(rx))
    }

    /// How often `id` was asked to start or restart, a unit that runs already included. Whoever
    /// starts a service for a moment sees in it that somebody else wants it up too.
    pub(crate) fn starts(&self, id: &str) -> u64 {
        self.unit(id).map_or(0, |u| u.starts.load(Ordering::SeqCst))
    }

    pub async fn start(&self, id: &str) -> Result<ServiceStatus, String> {
        self.queue_start(id).await?.ended().await
    }
    /// [`Self::start`] that returns once the start is in the unit's queue: a caller that holds a
    /// lock lets it go before it waits for the end. Every Stop asked for from then on ends it.
    pub async fn queue_start(&self, id: &str) -> Result<QueuedStart, String> {
        self.send_start(id, Cmd::Start).await
    }
    pub async fn stop(&self, id: &str) -> Result<ServiceStatus, String> {
        self.send(id, Cmd::Stop).await
    }

    /// [`Self::stop`] that waits up to `within` for the service to exit on its own before it is
    /// killed (a database's slow shutdown can take minutes; the manifest's timeout is seconds).
    pub async fn stop_within(&self, id: &str, within: Duration) -> Result<ServiceStatus, String> {
        let unit = self.unit(id)?;
        unit.stop_ms.store(within.as_millis().max(1) as u64, Ordering::SeqCst);
        let r = self.send(id, Cmd::Stop).await;
        unit.stop_ms.store(0, Ordering::SeqCst);
        r
    }
    /// Set once, by the engine that owns the configs ([`RestartCheck`]).
    pub fn set_restart_check(&self, check: RestartCheck) {
        let _ = self.restart_check.set(check);
    }

    /// Set once ([`StartWatch`]).
    pub fn set_start_watch(&self, watch: Arc<dyn StartWatch>) {
        let _ = self.start_watch.set(watch);
    }

    /// Stop, then start. A running unit is asked about first ([`RestartCheck`]): refused, it is
    /// never stopped. One that isn't running has nothing to lose and just starts.
    pub async fn restart(&self, id: &str) -> Result<ServiceStatus, String> {
        self.queue_restart(id).await?.ended().await
    }
    /// [`Self::restart`], as [`Self::queue_start`].
    pub async fn queue_restart(&self, id: &str) -> Result<QueuedStart, String> {
        if let Some(why) = self.held(id) {
            return Err(why);
        }
        if let Some(check) = self.restart_check.get().filter(|_| self.status(id).is_some_and(|s| s.state == State::Running)) {
            check(id.to_string()).await?;
        }
        self.send_start(id, Cmd::Restart).await
    }

    /// [`Self::start`] for a caller that goes on only when the service is up: a start that
    /// failed is the error ([`ServiceStatus::started`]).
    pub async fn start_up(&self, id: &str) -> Result<ServiceStatus, String> {
        self.start(id).await?.started()
    }
    /// [`Self::restart`], as [`Self::start_up`].
    pub async fn restart_up(&self, id: &str) -> Result<ServiceStatus, String> {
        self.restart(id).await?.started()
    }

    /// Runs `work` as one start run: a sequence that starts several units (Start all, the
    /// launch start, a site's wake, a site's processes). A Stop all, a quit or a data-folder
    /// move while it runs ends it: each start it still asks for is refused instead of bringing
    /// a service up after everything was reported stopped. Inside a run, `work` joins that run.
    /// A task spawned by `work` is outside it: start from one with [`Self::spawn_start`].
    pub async fn start_run<F: std::future::Future>(&self, work: F) -> F::Output {
        if START_RUN.try_with(|_| ()).is_ok() {
            return work.await;
        }
        START_RUN.scope(self.stops.count.load(Ordering::SeqCst), work).await
    }

    /// Whether everything was stopped since the start run of this task began (false outside a
    /// run): the run's loop ends instead of asking for starts that are refused.
    pub fn run_cancelled(&self) -> bool {
        START_RUN.try_with(|run| *run != self.stops.count.load(Ordering::SeqCst)).unwrap_or(false)
    }

    /// How often everything was stopped: a test goes on once its Stop all has ended the start runs.
    #[cfg(test)]
    pub(crate) fn stop_alls(&self) -> u64 {
        self.stops.count.load(Ordering::SeqCst)
    }

    /// Starts `id` on a task of its own, inside the start run of the calling task (if any).
    pub fn spawn_start(&self, id: &str) -> tokio::task::JoinHandle<Result<ServiceStatus, String>> {
        let (me, id) = (self.clone(), id.to_string());
        match START_RUN.try_with(|run| *run) {
            Ok(run) => tokio::spawn(START_RUN.scope(run, async move { me.start(&id).await })),
            Err(_) => tokio::spawn(async move { me.start(&id).await }),
        }
    }

    /// Ends the start runs in flight; `close`: and every later start (the daemon is ending).
    /// Returns once no start of those runs can reach a unit any more: one being handed over
    /// right now is queued first, so the Stop sent after this follows it.
    async fn cancel_starts(&self, close: bool) {
        let _handover = self.stops.handover.write().await;
        self.stops.count.fetch_add(1, Ordering::SeqCst);
        if close {
            self.stops.closed.store(true, Ordering::SeqCst);
        }
    }

    pub async fn signal(&self, id: &str, sig: Signal) -> Result<(), String> {
        if let Some(why) = self.held(id) {
            return Err(why);
        }
        let unit = self.unit(id)?;
        let (tx, rx) = oneshot::channel();
        unit.tx.send(Cmd::Signal(sig, tx)).await.map_err(|_| "supervisor stopped".to_string())?;
        rx.await.map_err(|_| "supervisor stopped".to_string())?
    }

    /// Stops every service concurrently, going on past one that fails to stop, and ends the
    /// start runs in flight first (a Start all, the launch start): a unit they had not reached
    /// yet stays stopped, and one they were starting is stopped (its Stop is served while it
    /// starts). Returns the errors.
    pub async fn stop_all(&self) -> Vec<String> {
        self.cancel_starts(false).await;
        let futs: Vec<_> = self.ids().into_iter().map(|id| {
            let me = self.clone();
            tokio::spawn(async move { me.stop(&id).await })
        }).collect();
        let mut errors = vec![];
        for f in futs {
            match f.await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => errors.push(e),
                Err(e) => errors.push(e.to_string()),
            }
        }
        errors
    }

    /// [`Self::stop_all`] for the daemon's exit, with an overall deadline: a unit that can't
    /// take its Stop (its worker is inside a one-time setup, or a stop that does not return)
    /// must not keep the daemon, and with it the data folder's lock, alive for ever. After
    /// `within`, what is still running of ours is ended: each remaining unit's process group and
    /// any setup program. Returns the units that did not stop in time. Starts are refused from
    /// here on.
    pub async fn shutdown(&self, within: Duration) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + within;
        // Nothing starts from here on: not the rest of a Start all or launch start in flight,
        // and no other op either (it would be left running when the process ends).
        self.cancel_starts(true).await;
        let stops: Vec<_> = self
            .ids()
            .into_iter()
            .map(|id| {
                let (me, unit) = (self.clone(), id.clone());
                // The exit stops everything, held or not.
                (id, tokio::spawn(HOLDER.scope(SHUTDOWN_HOLDER, async move { me.stop(&unit).await })))
            })
            .collect();
        let mut stuck = vec![];
        for (id, mut stop) in stops {
            if tokio::time::timeout_at(deadline, &mut stop).await.is_err() {
                stuck.push(id);
            }
        }
        for id in &stuck {
            let pid = self.units.read_guard().get(id).map(|u| u.live.load(Ordering::SeqCst)).unwrap_or(0);
            tracing::warn!(service = %id, pid, "did not stop within {}s of the shutdown; ending it", within.as_secs());
            if pid != 0 {
                let _ = self.platform.signal_group(pid, Signal::Kill);
            }
        }
        if !stuck.is_empty() {
            crate::base::process::kill_running_setups();
        }
        stuck
    }
}

struct Worker {
    prepare: Prepare,
    platform: Arc<dyn Platform>,
    events: broadcast::Sender<Event>,
    status: Arc<Mutex<ServiceStatus>>,
    tuning: Tuning,
    crashes: VecDeque<Instant>,
    /// See [`Unit::live`].
    live: Arc<AtomicU32>,
    /// See [`Unit::stop_ms`].
    stop_ms: Arc<AtomicU64>,
    /// See [`Unit::log`].
    log: Arc<Mutex<Option<OpenedLog>>>,
    /// Start requests that came in while a start was already waiting for the service: answered
    /// with the status that start ends in.
    waiting: Vec<oneshot::Sender<ServiceStatus>>,
    /// Commands that came in during a start and are served right after it (a signal).
    deferred: VecDeque<Cmd>,
    id: String,
    start_watch: Arc<std::sync::OnceLock<Arc<dyn StartWatch>>>,
    /// Where the last start's part of its log begins.
    log_from: u64,
    /// The exit code of a program that ended while the last start waited for it.
    start_exit: Option<i32>,
}

struct Running {
    child: Child,
    pid: u32,
    spec: LaunchSpec,
    /// A PostgreSQL left running while it still answers "starting up" after the longest wait:
    /// probed until it is ready, then reported Running.
    recovering: bool,
}

enum Outcome {
    /// How it ended, and whether that was a clean exit (code 0).
    Exited(String, Option<i32>),
    Cmd(Option<Cmd>),
    /// The backoff ended: start again.
    Retry,
    /// Time to ask a recovering server again.
    Probe,
}

/// Why a start did not end with a running service.
enum StartError {
    Failed(String),
    /// Stop arrived while it was starting: stopped, and that Stop answered.
    Stopped,
    /// The unit was removed while it was starting: stopped.
    Closed,
    /// Restart arrived while it was starting: stopped; start again and answer this.
    Restart(oneshot::Sender<ServiceStatus>),
}

impl From<String> for StartError {
    fn from(reason: String) -> Self {
        StartError::Failed(reason)
    }
}

/// How a start, with what it served meanwhile, ended.
enum Started {
    Up(Box<Running>),
    Failed(String),
    Stopped,
    Closed,
}

enum Waited {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cmd(Option<Cmd>),
    Tick,
}

/// How often a server left recovering is asked whether it is ready.
const RECOVERY_PROBE_EVERY: Duration = Duration::from_secs(2);

impl Worker {
    fn set(&self, state: State, pid: Option<u32>, ports: Vec<u16>, reason: Option<String>) -> ServiceStatus {
        self.set_full(state, pid, ports, reason, None)
    }

    /// [`Self::set`], also recording the exit code (`Some(code)`) under the same lock: a status
    /// read never sees the exit code of a process it still lists as running with its pid.
    fn set_full(&self, state: State, pid: Option<u32>, ports: Vec<u16>, reason: Option<String>, exit: Option<Option<i32>>) -> ServiceStatus {
        let snapshot = {
            let mut s = self.status.guard();
            if let Some(code) = exit {
                s.last_exit = code;
            }
            s.state = state;
            s.pid = pid;
            s.ports = ports;
            s.reason = reason;
            s.since = now_ms();
            // A new start, or an exit nobody asked for: no stop to speak of any more.
            if matches!(state, State::Starting | State::Failed | State::Backoff) {
                s.graceful_stop = None;
            }
            s.clone()
        };
        if matches!(state, State::Stopped | State::Failed | State::Backoff) {
            self.live.store(0, Ordering::SeqCst);
        }
        let _ = self.events.send(Event::Service(snapshot.clone()));
        snapshot
    }

    /// Starting, from before the settings are read: whoever changes them after that sees a start under
    /// way, not a stopped service that needs no restart. (The event follows, with the ports.)
    fn begin(&self) {
        let mut s = self.status.guard();
        s.state = State::Starting;
        s.reason = None;
        s.since = now_ms();
    }

    /// A reason shown while the state stays Starting ("still recovering"); sent once per text.
    fn note_starting(&self, ports: &[u16], reason: String) {
        if self.status.guard().reason.as_deref() != Some(reason.as_str()) {
            self.set(State::Starting, None, ports.to_vec(), Some(reason));
        }
    }

    /// Answers the Start requests that waited for a start in flight.
    fn answer_waiting(&mut self) {
        for reply in std::mem::take(&mut self.waiting) {
            let _ = reply.send(self.snapshot());
        }
    }

    /// Starts the service, serving the commands that arrive while it comes up: a Stop ends the
    /// start, a Restart begins it again, a second Start waits for this one.
    async fn bring_up(&mut self, rx: &mut mpsc::Receiver<Cmd>) -> Started {
        let mut restarts = vec![];
        let out = loop {
            match self.start(rx).await {
                Ok(r) => break Started::Up(Box::new(r)),
                Err(StartError::Failed(_)) if self.take_out_failed() => {}
                Err(StartError::Failed(reason)) => break Started::Failed(crate::settings::manifest::with_system_mariadb_hint(reason)),
                Err(StartError::Stopped) => break Started::Stopped,
                Err(StartError::Closed) => break Started::Closed,
                Err(StartError::Restart(reply)) => {
                    self.asked();
                    self.crashes.clear();
                    restarts.push(reply);
                }
            }
        };
        self.waiting.extend(restarts);
        out
    }

    fn watch(&self) -> Option<Arc<dyn StartWatch>> {
        self.start_watch.get().filter(|w| w.unit() == self.id).cloned()
    }

    fn asked(&self) {
        if let Some(w) = self.watch() {
            w.asked();
        }
    }

    /// [`StartWatch::take_out`], for what this start wrote. (Not when it never got as far as the
    /// program: the log is an earlier one's.)
    fn take_out_failed(&self) -> bool {
        self.log_from != NO_LOG && self.watch().is_some_and(|w| w.take_out(&self.start_log()))
    }

    /// What the last start wrote into its log.
    fn start_log(&self) -> String {
        let file = self.log.guard().as_ref().map(|l| l.file.clone());
        file.map(|f| log_since(&f, self.log_from)).unwrap_or_default()
    }

    fn snapshot(&self) -> ServiceStatus {
        self.status.guard().clone()
    }

    async fn run(mut self, mut rx: mpsc::Receiver<Cmd>) {
        let mut running: Option<Running> = None;
        // A pending automatic restart after a crash.
        let mut backoff_until: Option<Instant> = None;
        loop {
            let outcome = if let Some(cmd) = self.deferred.pop_front() {
                Outcome::Cmd(Some(cmd))
            } else {
                match (&mut running, backoff_until) {
                    (Some(r), _) => {
                        let recovering = r.recovering;
                        tokio::select! {
                            status = r.child.wait() => match status {
                                Ok(s) => Outcome::Exited(format!("exited with {s}"), s.code()),
                                Err(e) => Outcome::Exited(format!("wait failed: {e}"), None),
                            },
                            cmd = rx.recv() => Outcome::Cmd(cmd),
                            _ = tokio::time::sleep(RECOVERY_PROBE_EVERY), if recovering => Outcome::Probe,
                        }
                    }
                    (None, Some(at)) => tokio::select! {
                        _ = tokio::time::sleep_until(at.into()) => Outcome::Retry,
                        cmd = rx.recv() => Outcome::Cmd(cmd),
                    },
                    (None, None) => Outcome::Cmd(rx.recv().await),
                }
            };
            match outcome {
                Outcome::Retry => {
                    backoff_until = None;
                    self.status.guard().restarts += 1;
                    match self.bring_up(&mut rx).await {
                        Started::Up(r) => running = Some(*r),
                        Started::Failed(reason) => backoff_until = self.on_crash(reason, self.start_exit),
                        Started::Stopped => {}
                        Started::Closed => return,
                    }
                    self.answer_waiting();
                }
                Outcome::Probe => {
                    let Some(r) = running.as_mut() else { continue };
                    if crate::databases::pg_probe::probe(r.spec.ready_port, Duration::from_secs(3)).await == crate::databases::pg_probe::Readiness::Ready {
                        r.recovering = false;
                        let (pid, ports) = (r.pid, r.spec.ports.clone());
                        self.set(State::Running, Some(pid), ports, None);
                    }
                }
                Outcome::Exited(how, code) => {
                    let Some(r) = running.take() else { continue };
                    let _ = std::fs::remove_file(&r.spec.pid_file);
                    // The exit code is recorded with the state below, after the group is reaped:
                    // set here, a status read during the reap saw "exited 3" and "running" at once.
                    let stays_down = match r.spec.restart {
                        Restart::Always => false,
                        Restart::OnFailure => code == Some(0),
                        Restart::Never => true,
                    };
                    self.reap_group(&r, stays_down && code == Some(0));
                    if stays_down {
                        tracing::info!("{} {how}: it stays stopped", r.spec.id);
                        self.set_full(State::Stopped, None, vec![], Some(format!("{} {how}", r.spec.id)), Some(code));
                        continue;
                    }
                    let tail = log_tail(&r.spec.log_file, 5);
                    let reason = format!("{} {how}{tail}", r.spec.id);
                    // It gave up on a worker only after the start had stopped waiting for one.
                    if self.take_out_failed() {
                        self.set_full(State::Backoff, None, vec![], Some(reason), Some(code));
                        backoff_until = Some(Instant::now());
                    } else {
                        backoff_until = self.on_crash(reason, code);
                    }
                }
                Outcome::Cmd(None) => {
                    if let Some(r) = running.take() {
                        self.stop(r).await;
                    }
                    return;
                }
                Outcome::Cmd(Some(cmd)) => match cmd {
                    Cmd::Start(reply) => {
                        if running.is_none() {
                            self.asked();
                            backoff_until = None;
                            self.crashes.clear();
                            self.status.guard().restarts = 0;
                            match self.bring_up(&mut rx).await {
                                Started::Up(r) => running = Some(*r),
                                Started::Failed(reason) => {
                                    self.set_full(State::Failed, None, vec![], Some(reason), Some(self.start_exit));
                                }
                                Started::Stopped => {}
                                Started::Closed => return,
                            }
                        }
                        let _ = reply.send(self.snapshot());
                        self.answer_waiting();
                    }
                    Cmd::Stop(reply) => {
                        backoff_until = None;
                        if let Some(r) = running.take() {
                            self.stop(r).await;
                        } else if self.snapshot().state != State::Stopped {
                            self.set(State::Stopped, None, vec![], None);
                        }
                        let _ = reply.send(self.snapshot());
                    }
                    Cmd::Restart(reply) => {
                        backoff_until = None;
                        if let Some(r) = running.take() {
                            self.stop(r).await;
                        }
                        self.asked();
                        self.crashes.clear();
                        match self.bring_up(&mut rx).await {
                            Started::Up(r) => running = Some(*r),
                            Started::Failed(reason) => {
                                self.set_full(State::Failed, None, vec![], Some(reason), Some(self.start_exit));
                            }
                            Started::Stopped => {}
                            Started::Closed => return,
                        }
                        let _ = reply.send(self.snapshot());
                        self.answer_waiting();
                    }
                    Cmd::Signal(sig, reply) => {
                        let res = match &running {
                            Some(r) => send_signal(&*self.platform, &r.spec, r.pid, sig).await,
                            None => Err("not running".to_string()),
                        };
                        let _ = reply.send(res);
                    }
                },
            }
        }
    }

    /// Records a crash; returns when to retry, or None after too many crashes.
    /// `exit`: the crashed process's exit code, recorded with the Failed/Backoff state.
    fn on_crash(&mut self, reason: String, exit: Option<i32>) -> Option<Instant> {
        let now = Instant::now();
        self.crashes.push_back(now);
        while self.crashes.front().is_some_and(|t| now.duration_since(*t) > self.tuning.crash_window) {
            self.crashes.pop_front();
        }
        if self.crashes.len() >= self.tuning.max_crashes {
            let why = format!("{reason} (gave up after {} crashes)", self.crashes.len());
            tracing::warn!("{why}");
            self.set_full(State::Failed, None, vec![], Some(why), Some(exit));
            return None;
        }
        // The first crash of a run of them, and the giving up above: a service that came up and
        // then died was down with nothing in envkitd.log (#275). Not every one: a site process that
        // keeps exiting would fill the log.
        if self.crashes.len() == 1 {
            tracing::warn!("{reason}; starting it again");
        }
        let i = (self.crashes.len() - 1).min(self.tuning.backoff.len() - 1);
        self.set_full(State::Backoff, None, vec![], Some(reason), Some(exit));
        Some(now + self.tuning.backoff[i])
    }

    /// `rx`: the unit's commands, served while the service comes up (a database may take
    /// minutes), so a Stop is not left waiting for the readiness deadline.
    async fn start(&mut self, rx: &mut mpsc::Receiver<Cmd>) -> Result<Running, StartError> {
        self.log_from = NO_LOG;
        self.start_exit = None;
        self.begin();
        let spec = (self.prepare)()?;
        self.set(State::Starting, None, spec.ports.clone(), None);
        self.clear_stale_pid(&spec).await;
        if let Some(refused) = self.reclaim_port_leftovers(&spec).await {
            return Err(refused.into());
        }
        for port in &spec.ports {
            // Test seam (render.rs): nginx listens only on ENVKIT_LISTEN_LOOPBACK, so what counts is
            // whether that address and port can be bound, not who holds the port elsewhere.
            if spec.id == "nginx" {
                if let Some(ip) = crate::services::render::test_loopback_ip() {
                    std::net::TcpListener::bind((ip, *port)).map_err(|e| format!("{ip}:{port} can't be bound: {e}"))?;
                    continue;
                }
            }
            if spec.web_lan_access == Some(false) && only_other_addresses(self.platform.as_ref(), *port) {
                continue;
            }
            preflight_port(self.platform.as_ref(), *port, &spec.program).await?;
        }
        if let Some(engine) = crate::services::caddy::Engine::of_unit(&spec.id) {
            preflight_admin_port(self.platform.as_ref(), crate::services::web_server::label(&spec.id), engine.admin_port(), &spec.program).await?;
        }
        let (log, append) = open_log(&spec).map_err(|e| format!("open log {}: {e}", spec.log_file.display()))?;
        let log_start = log.metadata().map(|m| m.len()).unwrap_or(0);
        *self.log.guard() = Some(OpenedLog { file: spec.log_file.clone(), append, from: log_start, emptied: false });
        self.log_from = log_start;
        let log2 = log.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = match restricted_launcher(&spec) {
            Some(launcher) => {
                let mut c = crate::base::process::command(launcher);
                c.arg(envkit_platform::restricted::MARKER).arg(&spec.program);
                c
            }
            None => crate::base::process::command(&spec.program),
        };
        if let Some(dir) = &spec.cwd {
            cmd.current_dir(dir);
        }
        if restricted_launcher(&spec).is_some() {
            cmd.args(&spec.args);
        } else {
            crate::base::process::set_args(&mut cmd, &spec.args);
        }
        cmd.envs(&spec.env)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log2))
            .kill_on_drop(false);
        crate::base::process::own_group(&mut cmd);
        let spawned = std::time::SystemTime::now();
        // Windows' application control refusing the program (os error 4551, Smart App Control) says
        // so and names it (Env-Kit/envkit-releases#136); so does the limit of processes.
        let mut child = cmd.spawn().map_err(|e| crate::base::process::spawn_refusal(&spec.program, &e).unwrap_or_else(|| format!("spawn {}: {e}", spec.program.display())))?;
        let pid = child.id().ok_or_else(|| "child exited before it got a pid".to_string())?;
        self.live.store(pid, Ordering::SeqCst);
        if let Err(e) = self.platform.adopt(pid) {
            tracing::warn!(service = %spec.id, pid, "could not group the process: {e}");
        }
        // With its creation time, while the child handle keeps the pid from being reused.
        let _ = crate::base::pid_file::write(&*self.platform, &spec.pid_file, pid);
        // Known from here on, not only once it is Running: the port warning must not take a
        // server that is still starting for a stranger's (no event; Starting was announced).
        self.status.guard().pid = Some(pid);

        // No port to wait for (a queue worker, the scheduler): running once it has lived a
        // moment; a later exit is a crash and the backoff restarts it.
        if spec.ready_port == 0 {
            tokio::select! {
                status = child.wait() => {
                    let _ = std::fs::remove_file(&spec.pid_file);
                    let how = status.as_ref().map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                    self.start_exit = status.as_ref().ok().and_then(|s| s.code());
                    let r = Running { child, pid, spec, recovering: false };
                    self.reap_group(&r, false);
                    let crash = crate::os::crash_report::after_crash(&status, &r.spec.program, pid, spawned).await;
                    return Err(format!("{} exited while starting ({how}){}{crash}", r.spec.id, log_tail_from(&r.spec.log_file, log_start, 5)).into());
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
            self.set(State::Running, Some(pid), spec.ports.clone(), None);
            return Ok(Running { child, pid, spec, recovering: false });
        }
        let started = Instant::now();
        let database = spec.ready_wait == ReadyWait::Database;
        // The longest wait; for a database only while it shows signs of life.
        let limit = match spec.ready_wait {
            ReadyWait::Service => self.tuning.ready_timeout,
            ReadyWait::DevServer => self.tuning.dev_ready_timeout,
            ReadyWait::Database => self.tuning.db_ready_timeout,
        };
        let watch = self.watch().and_then(|w| w.waits().map(|t| (w, t)));
        // What the watch waits for (an app that boots) may come before the port answers.
        let limit = limit + watch.as_ref().map_or(Duration::ZERO, |(w, _)| w.port_waits());
        let mut answered: Option<Instant> = None;
        // A database's last sign of life: a "starting up" answer, or new text in its log.
        let mut last_sign = started;
        let mut log_len = log_start;
        loop {
            let waited = tokio::select! {
                status = child.wait() => Waited::Exited(status),
                cmd = rx.recv() => Waited::Cmd(cmd),
                _ = tokio::time::sleep(Duration::from_millis(100)) => Waited::Tick,
            };
            match waited {
                Waited::Exited(status) => {
                    let _ = std::fs::remove_file(&spec.pid_file);
                    let how = status.as_ref().map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                    self.start_exit = status.as_ref().ok().and_then(|s| s.code());
                    let r = Running { child, pid, spec, recovering: false };
                    self.reap_group(&r, false);
                    let crash = crate::os::crash_report::after_crash(&status, &r.spec.program, pid, spawned).await;
                    return Err(format!("{} exited while starting ({how}){}{crash}", r.spec.id, log_tail_from(&r.spec.log_file, log_start, 5)).into());
                }
                Waited::Cmd(None) => {
                    self.stop(Running { child, pid, spec, recovering: false }).await;
                    return Err(StartError::Closed);
                }
                Waited::Cmd(Some(Cmd::Stop(reply))) => {
                    self.stop(Running { child, pid, spec, recovering: false }).await;
                    let _ = reply.send(self.snapshot());
                    return Err(StartError::Stopped);
                }
                Waited::Cmd(Some(Cmd::Restart(reply))) => {
                    self.stop(Running { child, pid, spec, recovering: false }).await;
                    return Err(StartError::Restart(reply));
                }
                Waited::Cmd(Some(Cmd::Start(reply))) => {
                    self.waiting.push(reply);
                    continue;
                }
                Waited::Cmd(Some(cmd @ Cmd::Signal(..))) => {
                    self.deferred.push_back(cmd);
                    continue;
                }
                Waited::Tick => {}
            }
            let readiness = if spec.ready_postgres {
                crate::databases::pg_probe::probe(spec.ready_port, Duration::from_secs(3)).await
            } else if tcp_accepts(spec.ready_port).await {
                crate::databases::pg_probe::Readiness::Ready
            } else {
                crate::databases::pg_probe::Readiness::NotReady
            };
            let recovering = readiness == crate::databases::pg_probe::Readiness::Starting;
            if readiness == crate::databases::pg_probe::Readiness::Ready {
                // The answer must come from our process, not a stranger who took the port.
                match self.platform.port_state(spec.ready_port) {
                    // A capped master's sockets show up only under its workers (the master
                    // isn't dumpable), so a pid in our child's process group counts as ours.
                    PortState::InUse { pids }
                        if !pids.is_empty()
                            && !pids.iter().any(|p| *p == pid || self.platform.process_group(*p) == Some(pid)) =>
                    {
                        let r = Running { child, pid, spec, recovering: false };
                        let port = r.spec.ready_port;
                        self.kill_now(r).await;
                        return Err(format!("port {port} answered, but it is held by pid(s) {pids:?}, not ours").into());
                    }
                    _ => {}
                }
                if let Some((w, wait)) = &watch {
                    match w.verdict(&self.start_log()) {
                        Some(true) => {}
                        Some(false) => {
                            let r = Running { child, pid, spec, recovering: false };
                            let (id, log) = (r.spec.id.clone(), r.spec.log_file.clone());
                            self.kill_now(r).await;
                            return Err(format!("{id} did not start{}", log_tail_from(&log, log_start, 5)).into());
                        }
                        None if answered.get_or_insert_with(Instant::now).elapsed() < *wait => continue,
                        None => {}
                    }
                }
                self.set(State::Running, Some(pid), spec.ports.clone(), None);
                return Ok(Running { child, pid, spec, recovering: false });
            }
            let now = Instant::now();
            let waited_for = now.duration_since(started);
            if database {
                let len = std::fs::metadata(&spec.log_file).map(|m| m.len()).unwrap_or(log_len);
                if recovering || len != log_len {
                    last_sign = now;
                    log_len = len;
                }
            }
            if recovering {
                // Classic's rule: a recovering server is waited for, never stopped.
                if waited_for <= limit {
                    self.note_starting(&spec.ports, format!("{} is recovering (PostgreSQL answers \"the database system is starting up\"). EnvKit waits for it and does not stop it meanwhile.", spec.id));
                    continue;
                }
                let reason = format!(
                    "{} is still recovering after {}: it answers \"the database system is starting up\". EnvKit left it running and shows it as running once it accepts connections.",
                    spec.id,
                    human_secs(limit)
                );
                self.set(State::Starting, Some(pid), spec.ports.clone(), Some(reason));
                return Ok(Running { child, pid, spec, recovering: true });
            }
            let quiet = database && now.duration_since(last_sign) > self.tuning.db_quiet_timeout;
            if waited_for > limit || quiet {
                let id = spec.id.clone();
                let port = spec.ready_port;
                let tail = log_tail_from(&spec.log_file, log_start, 5);
                let elsewhere = if spec.ready_wait == crate::settings::manifest::ReadyWait::DevServer { dev_server_elsewhere(&spec.log_file, log_start, port) } else { None };
                let r = Running { child, pid, spec, recovering: false };
                if database {
                    // A data server gets its clean stop, also here: it may be mid-write.
                    self.stop(r).await;
                } else {
                    self.kill_now(r).await;
                }
                let why = if waited_for > limit {
                    let busy = if watch.is_some() { ". It was still starting the sites' workers" } else { "" };
                    format!("{id} did not accept connections on port {port} within {}{busy}", human_secs(limit))
                } else {
                    format!("{id} did not accept connections on port {port} and showed no progress for {}", human_secs(self.tuning.db_quiet_timeout))
                };
                let why = match elsewhere {
                    Some(p) => format!("{why}. It started on port {p} instead, so its script sets its own port: set Port to {p} in Site → Run → Dev server, or take the port out of the script. Its last lines"),
                    None => why,
                };
                return Err(format!("{why}{tail}").into());
            }
            if waited_for > self.tuning.ready_timeout {
                let what = if database { "it may be recovering after an unclean shutdown" } else { "it is taking longer than usual" };
                self.note_starting(&spec.ports, format!("{} is still starting ({what}); waiting up to {} for port {}.", spec.id, human_secs(limit), spec.ready_port));
            }
        }
    }

    /// The service's own process ended without a Stop: what it started (nginx's workers, a dev
    /// server's node under its shell) would keep the port and outlive every restart, and on
    /// Windows the group's job stayed open. Called while the child handle is still held, so the
    /// pid has not been handed out again (Windows; on unix the group id stays taken while it has
    /// members). `keep`: a clean exit that is not restarted (a one-shot site process that left
    /// something running on purpose): nothing is ended, the group is only forgotten.
    fn reap_group(&self, r: &Running, keep: bool) {
        if keep {
            self.platform.release(r.pid);
        } else {
            let _ = self.platform.signal_group(r.pid, Signal::Kill);
        }
    }

    /// A pid file left by a daemon that died: end that process only when it is provably the one
    /// EnvKit started (pid_file::leftover: the pid, its creation time and its image all match,
    /// and it is neither this process nor one of its ancestors). The image alone proved nothing:
    /// a dev server's is `cmd.exe` / `/bin/sh`, a worker's the install's php.
    async fn clear_stale_pid(&self, spec: &LaunchSpec) {
        let Ok(text) = std::fs::read_to_string(&spec.pid_file) else { return };
        let _ = std::fs::remove_file(&spec.pid_file);
        let mut images: Vec<PathBuf> = std::iter::once(spec.program.clone()).chain(restricted_launcher(spec)).collect();
        // `/bin/sh` doesn't stay `/bin/sh`: on macOS it becomes /bin/bash, and a shell replaces
        // itself with the last command of its line (`npm run dev` becomes node). So whatever it is
        // now counts, and the pid with its creation time decides.
        if cfg!(unix) && spec.program == Path::new("/bin/sh") {
            images.extend(crate::base::pid_file::parse(&text).and_then(|(pid, _)| self.platform.process_exe(pid).ok().flatten()));
        }
        let Some(pid) = crate::base::pid_file::leftover(&*self.platform, &text, &images) else { return };
        tracing::warn!(service = %spec.id, pid, "stopping a leftover from an earlier run");
        let sent = was_sent(&send_signal(&*self.platform, spec, pid, spec.stop_signal).await, spec);
        let until = if sent { Instant::now() + spec.stop_timeout } else { Instant::now() };
        while self.platform.is_alive(pid) && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // Also when it obeyed: what it started (a dev server's node under its shell) is in its
        // group and would keep the port, as after a stop.
        let _ = self.platform.signal_group(pid, Signal::Kill);
    }

    /// A leftover of an earlier EnvKit run that holds one of this service's ports and that the
    /// pid file does not name (process.ts reclaimPortLeftovers / endLeftoversOf): the classic app
    /// keeps nginx's pid under the install folder (`services/nginx/<ver>/logs/nginx.pid`), so after
    /// the switch from it, or after a crash, its nginx still holds 80/443 and every start failed
    /// with "port 80 is in use". Only a process whose image is this service's own binary, inside
    /// an EnvKit install folder, is ended (isOursToSignal): a system or Homebrew server never is.
    /// A stateless web/PHP server is ended at once; a data server gets its clean stop and is
    /// never killed here. Some: the leftover could not be ended, and why.
    async fn reclaim_port_leftovers(&self, spec: &LaunchSpec) -> Option<String> {
        if !in_envkit_install(&spec.program) {
            return None;
        }
        let stateless = crate::services::kill_competing::is_stateless_image(&spec.program);
        for port in &spec.ports {
            let PortState::InUse { pids } = self.platform.port_state(*port) else { continue };
            let targets = port_leftovers(&*self.platform, &leftover_images(&spec.program, stateless), &pids);
            let Some(&first) = targets.first() else { continue };
            let mut denied = None;
            if stateless {
                for pid in &targets {
                    tracing::warn!(service = %spec.id, pid, port, "stopping a leftover from an earlier run that holds the port");
                    if self.platform.signal(*pid, Signal::Kill).is_err() && self.platform.exists(*pid) {
                        denied.get_or_insert(*pid);
                    }
                }
            } else {
                tracing::warn!(service = %spec.id, pid = first, port, "stopping a leftover from an earlier run that holds the port");
                if !was_sent(&send_signal(&*self.platform, spec, first, spec.stop_signal).await, spec) {
                    continue;
                }
            }
            let until = Instant::now() + if stateless { Duration::from_secs(5) } else { spec.stop_timeout };
            // exists, not is_alive: a leftover this process may not open (the classic EnvKit ran
            // its services as administrator) is not gone just because it can't be looked at.
            while Instant::now() < until && targets.iter().any(|p| self.platform.exists(*p)) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // Ended is not yet released: Windows lists a just-ended process's listener for a moment
            // (the port check right after the kill would name the dead nginx as the one using the
            // port).
            while Instant::now() < until && matches!(self.platform.port_state(*port), PortState::InUse { ref pids } if pids.iter().any(|p| targets.contains(p))) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if let Some(pid) = denied.filter(|p| self.platform.exists(*p)) {
                let exe = self.platform.process_exe(pid).ok().flatten().unwrap_or_else(|| spec.program.clone());
                return Some(elevated_leftover_reason(*port, pid, &exe));
            }
        }
        None
    }

    /// Graceful: the manifest's signal (or its command), wait, then kill the whole group.
    /// When nothing graceful could be sent (Windows without a stop command) the group is
    /// ended right away instead of waiting out the timeout.
    async fn stop(&self, mut r: Running) {
        self.set(State::Stopping, Some(r.pid), r.spec.ports.clone(), None);
        let sent = was_sent(&send_signal(&*self.platform, &r.spec, r.pid, r.spec.stop_signal).await, &r.spec);
        let within = match self.stop_ms.load(Ordering::SeqCst) {
            0 => r.spec.stop_timeout,
            ms => Duration::from_millis(ms),
        };
        let wait = if sent { within } else { Duration::ZERO };
        let (reason, graceful) = match tokio::time::timeout(wait, r.child.wait()).await {
            // Graceful: it took the stop signal and exited on its own with success.
            Ok(Ok(status)) => (None, sent && status.success()),
            Ok(Err(_)) => (None, false),
            Err(_) => {
                let _ = self.platform.signal_group(r.pid, Signal::Kill);
                let _ = r.child.wait().await;
                (sent.then(|| format!("did not stop within {}s; killed", within.as_secs())), false)
            }
        };
        // Workers that outlived their master would still hold the port.
        let _ = self.platform.signal_group(r.pid, Signal::Kill);
        let _ = std::fs::remove_file(&r.spec.pid_file);
        // Stopped means its ports are free again (Electron's waitForPortsReleased): a restart
        // right after would otherwise find the old listener still closing.
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && r.spec.ports.iter().any(|p| matches!(self.platform.port_state(*p), PortState::InUse { .. })) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Before the state change: the status that change returns (the Stop's answer) carries it.
        self.status.guard().graceful_stop = Some(graceful);
        self.set(State::Stopped, None, vec![], reason);
    }

    async fn kill_now(&self, mut r: Running) {
        let _ = self.platform.signal_group(r.pid, Signal::Kill);
        let _ = r.child.wait().await;
        let _ = std::fs::remove_file(&r.spec.pid_file);
    }
}

/// Whether `program` sits in an EnvKit install folder: under a `services` folder that holds the
/// installed manifest (`<data>/services/manifest.json`). A system or PATH binary
/// (`/usr/sbin/nginx`, a Homebrew redis) never does.
fn in_envkit_install(program: &Path) -> bool {
    services_dir(program).is_some()
}

/// Of the pids holding a port, the ones that are `program` itself (an earlier run's leftover),
/// with their masters first: workers inherit the listen socket and the OS may name only one of
/// them, and a master that outlives its worker starts a new one. Empty when no holder is ours.
fn port_leftovers(platform: &dyn Platform, images: &[PathBuf], holders: &[u32]) -> Vec<u32> {
    let image = images;
    let ours: Vec<u32> = holders.iter().copied().filter(|p| *p != 0 && !platform.is_self_or_ancestor(*p) && platform.is_ours_to_signal(*p, image)).collect();
    if ours.is_empty() {
        return ours;
    }
    let mut out: Vec<u32> = platform
        .all_pids()
        .into_iter()
        .filter(|p| !ours.contains(p) && !platform.is_self_or_ancestor(*p) && platform.is_ours_to_signal(*p, image) && platform.children(*p).iter().any(|c| ours.contains(c)))
        .collect();
    out.extend(ours);
    out
}

/// The binaries a port leftover of `program` may be: itself, and for a stateless web/PHP server
/// the same binary of every other installed version of that service (`services/nginx/<ver>/nginx.exe`):
/// after the default nginx moved to 1.30.7, an earlier EnvKit's 1.28.0 still held port 80 and
/// a new site's start failed with "port 80 is in use by pid 9632
/// (C:\ProgramData\envkit\services\nginx\1.28.0\nginx.exe)".
/// A data server of another version is never one: ending it here
/// would skip its own clean stop.
fn leftover_images(program: &Path, stateless: bool) -> Vec<PathBuf> {
    let mut out = vec![program.to_path_buf()];
    let Some(services) = services_dir(program).filter(|_| stateless) else { return out };
    let Some(version_dir) = program.ancestors().find(|a| a.parent().and_then(Path::parent) == Some(services)) else { return out };
    let (Ok(rel), Some(service_dir)) = (program.strip_prefix(version_dir), version_dir.parent()) else { return out };
    let Ok(entries) = std::fs::read_dir(service_dir) else { return out };
    for entry in entries.flatten() {
        let other = entry.path().join(rel);
        if entry.path() != version_dir && other.is_file() {
            out.push(other);
        }
    }
    out
}

/// The program that starts a `restricted` service (this one, with the marker argument; see
/// envkit_platform::restricted). None when it runs directly: not restricted, or not Windows.
fn restricted_launcher(spec: &LaunchSpec) -> Option<PathBuf> {
    if !(cfg!(windows) && spec.restricted) {
        return None;
    }
    std::env::current_exe().ok()
}

/// Delivers `sig` to the service: by running its own binary with the manifest's
/// arguments for that signal when it has some (nginx `-s quit` on Windows), else as
/// an OS signal. A first argument `@name` runs the binary `name` next to the service's
/// instead (PostgreSQL on Windows: `@pg_ctl stop -m fast`; a script keeps its own extension:
/// `@rabbitmqctl.bat stop`). It runs in the environment the service was started with.
async fn send_signal(platform: &dyn Platform, spec: &LaunchSpec, pid: u32, sig: Signal) -> Result<(), String> {
    let Some(args) = spec.signal_args.get(sig.name()) else {
        return platform.signal(pid, sig).map_err(|e| e.to_string());
    };
    let (program, args) = match args.split_first() {
        Some((first, rest)) if first.starts_with('@') => {
            let dir = spec.program.parent().unwrap_or(&spec.program);
            let name = &first[1..];
            let suffix = if name.ends_with(".bat") { "" } else { std::env::consts::EXE_SUFFIX };
            (dir.join(format!("{name}{suffix}")), rest)
        }
        _ => (spec.program.clone(), args.as_slice()),
    };
    let mut cmd = crate::base::process::command(&program);
    cmd.args(args).envs(&spec.env).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    if let Some(dir) = &spec.cwd {
        cmd.current_dir(dir);
    }
    crate::base::process::own_group(&mut cmd);
    let out = tokio::time::timeout(signal_limit(sig), cmd.output())
        .await
        .map_err(|_| not_finished(spec, sig))?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{} {}: {}", spec.id, sig.name(), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// How long a signal's command may take.
const SIGNAL_COMMAND: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// A reload command reads the whole configuration before it signals (`nginx -s reload`, every
/// site's vhost and certificate), so it gets as long as the web servers' config checks: at 10 s it
/// was ended on a slow disk and the change was rolled back. A stop has the kill behind it.
const RELOAD_COMMAND: Duration = Duration::from_secs(30);

fn signal_limit(sig: Signal) -> Duration {
    if sig == Signal::Hup { RELOAD_COMMAND } else { SIGNAL_COMMAND }
}

fn not_finished(spec: &LaunchSpec, sig: Signal) -> String {
    match sig {
        Signal::Hup => format!("{} did not reload: its reload command was still running after {} s and was stopped. Try again; if it keeps happening, an antivirus or a slow disk may be holding it up.", spec.id, RELOAD_COMMAND.as_secs()),
        _ => format!("{} {} did not finish", spec.id, sig.name()),
    }
}

/// Whether the service was told to stop. A command that is still at it was: `rabbitmqctl stop`
/// returns only when the broker is down, and ending a broker with much to write halfway through
/// is what the command is there to avoid. The service then has its stop timeout, as after a signal.
fn was_sent(answer: &Result<(), String>, spec: &LaunchSpec) -> bool {
    match answer {
        Ok(()) => true,
        Err(why) => *why == not_finished(spec, spec.stop_signal),
    }
}

/// Accepts on 127.0.0.1 or ::1 (Node binds "localhost" to ::1 on newer versions).
async fn tcp_accepts(port: u16) -> bool {
    // Test seam (render.rs ENVKIT_LISTEN_LOOPBACK): nginx then listens only on that address, so it is
    // asked first. Without this the probe went to 127.0.0.1, where the machine's own web server answered
    // for it (the Windows low-ports test passed only while that server ran, and then by accident).
    let seam = crate::services::render::test_loopback_ip().map(std::net::IpAddr::V4);
    let ips = seam.into_iter().chain([std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)]);
    for ip in ips {
        let addr = SocketAddr::from((ip, port));
        if crate::base::loopback::connect_async(addr, Duration::from_millis(300)).await.is_ok() {
            return true;
        }
    }
    false
}

/// The services folder `program` was installed into (`<data>/services`, holding the installed
/// manifest), when it is one.
fn services_dir(program: &Path) -> Option<&Path> {
    program.ancestors().skip(1).find(|a| a.file_name().is_some_and(|n| n == "services") && a.join("manifest.json").is_file())
}

/// Whether every holder of a port is known and lives outside EnvKit's data folder `data_root`:
/// another stack's server (Laragon's or DBngin's mysqld).
/// EnvKit won't end it, and the reason says what to do (and is not reported).
/// A holder inside EnvKit's own folder, or one whose program can't be read, may be EnvKit's own
/// leftover: that wording stays reported.
/// The user's own program on EnvKit's Node.js is theirs too ([`crate::services::port_holder::is_envkits`]).
fn foreign_holders(platform: &dyn Platform, data_root: Option<&Path>, holders: &[(u32, Option<PathBuf>)]) -> bool {
    let Some(root) = data_root else { return false };
    !holders.is_empty() && holders.iter().all(|(pid, exe)| exe.as_deref().is_some_and(|e| !crate::services::port_holder::is_envkits(platform, root, *pid, e)))
}

/// Whether `exe` is under `dir` (case-insensitively on Windows, where paths are).
pub(crate) fn path_under(exe: &Path, dir: &Path) -> bool {
    if cfg!(windows) {
        let (e, d) = (exe.to_string_lossy().to_lowercase().replace('/', "\\"), dir.to_string_lossy().to_lowercase().replace('/', "\\"));
        e.starts_with(&format!("{}\\", d.trim_end_matches('\\')))
    } else {
        exe.starts_with(dir)
    }
}

/// A port held by one of EnvKit's own programs that this process can't end: on Windows, one
/// started as administrator (the classic EnvKit ran every service elevated, so after the switch
/// its leftovers outlive it and the non-elevated app can neither stop nor inspect them). The Dashboard's port warning stops
/// them through the elevated helper (Engine::stop_conflicting_web_process).
pub(crate) fn elevated_leftover_reason(port: u16, pid: u32, exe: &Path) -> String {
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "a program".into());
    format!(
        "Port {port} is held by {name} (PID {pid}) from an earlier EnvKit, still running as administrator (the classic EnvKit ran its services that way), so EnvKit can't stop it on its own. Click Stop on the Dashboard's port warning (Windows asks for permission once), or restart Windows. ({})",
        exe.display()
    )
}

/// A web server with LAN access off binds only 127.0.0.1 and [::1]: true when every listener on
/// `port` is on another specific address, so the port is free for it (envkit-releases#245:
/// Docker publishing 127.0.0.2:80 refused Nginx's start). A failed listing is not free.
fn only_other_addresses(platform: &dyn Platform, port: u16) -> bool {
    let Ok(listeners) = platform.listeners() else { return false };
    let on_port: Vec<_> = listeners.iter().filter(|l| l.port == port).collect();
    !on_port.is_empty() && on_port.iter().all(|l| !crate::settings::lan::web_listener_conflicts(false, l.addr))
}

/// Refuses a port someone else holds. A failed probe isn't "free": then only a
/// port that refuses a loopback connection counts as free.
/// `program`: the service being started; a holder from the same EnvKit services folder that
/// this process can't end gets [`elevated_leftover_reason`].
async fn preflight_port(platform: &dyn Platform, port: u16, program: &Path) -> Result<(), String> {
    match platform.port_state(port) {
        // No listener this process can see, yet the port answers: another user's server (macOS
        // lsof lists only this user's sockets, so the official MySQL installer's mysqld, run as
        // _mysql, looks free). Starting then let the ready probe pass on that server while ours
        // never bound: MySQL "running" with no socket.
        // Not on Windows: netstat there lists every user's listeners, and a loopback connect to a
        // closed port takes ~2 s (SYN retries after RST), so the probe would add its 2 x 300 ms
        // timeout to every service start.
        PortState::Free if !cfg!(windows) && tcp_accepts(port).await => Err(port_held_reason(port)),
        PortState::Free => Ok(()),
        PortState::InUse { pids } => {
            if let Some(services) = services_dir(program) {
                for pid in pids.iter().copied().filter(|p| *p != 0) {
                    if let Ok(Some(exe)) = platform.process_exe(pid) {
                        if path_under(&exe, services) && !platform.can_end(pid) {
                            return Err(elevated_leftover_reason(port, pid, &exe));
                        }
                    }
                }
            }
            if cfg!(windows) && pids.contains(&WINDOWS_SYSTEM_PID) {
                return Err(windows_system_reason(port));
            }
            let exes: Vec<(u32, Option<PathBuf>)> = pids.iter().map(|p| (*p, platform.process_exe(*p).ok().flatten())).collect();
            let who = exes
                .iter()
                .map(|(p, exe)| match exe {
                    Some(exe) => format!("{p} ({})", exe.display()),
                    None => p.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            Err(if who.is_empty() {
                port_held_reason(port)
            } else if foreign_holders(platform, services_dir(program).and_then(Path::parent), &exes) {
                format!("port {port} is in use by pid {who}, which is not part of EnvKit. Stop it, or pick another port in Settings → Ports.")
            } else {
                format!("port {port} is in use by pid {who}")
            })
        }
        PortState::Unknown(why) => {
            if tcp_accepts(port).await {
                Err(format!("port {port} answers connections and its owner couldn't be checked ({why})"))
            } else {
                Ok(())
            }
        }
    }
}

/// Caddy's and FrankenPHP's admin endpoint (127.0.0.1:2019 / 2029) is not one of the service's
/// ports, so a program on it was only seen by the server itself: the start failed on its raw
/// "loading initial config: … listen tcp 127.0.0.1:2019: bind: …" chain. The advice differs from
/// the other ports': this one is not in Settings → Ports.
async fn preflight_admin_port(platform: &dyn Platform, label: &str, port: u16, program: &Path) -> Result<(), String> {
    let Err(reason) = preflight_port(platform, port, program).await else { return Ok(()) };
    let holder = reason.replace(" Stop it, or pick another port in Settings → Ports.", "").replace(", or pick another port in Settings → Ports", "");
    Err(format!("{}. {label} needs port {port} to load its config, and this port can't be changed. Close the program that uses it, then try again.", holder.trim_end_matches('.')))
}

/// A port held by a program whose pid this process can't see (Linux: the distribution's own
/// MySQL/MariaDB running as its own user). EnvKit won't end it, so the
/// reason says what the user can do; error_report treats this wording as benign.
/// Windows' System process: HTTP.sys listens for it on behalf of Windows services.
const WINDOWS_SYSTEM_PID: u32 = 4;

/// A port held by Windows' System process (PID 4): HTTP.sys reserves it for a Windows service
/// (IIS / World Wide Web Publishing, Web Deploy, SSRS, …), so there is no program to close and
/// no path to show. The bare "in use by pid 4" left the user with nothing to act on
/// (Settings → Web server). Same advice as classic's listener check.
pub(crate) fn windows_system_reason(port: u16) -> String {
    format!(
        "port {port} is in use by Windows itself (the System process, PID 4: HTTP.sys, used by IIS and other Windows services), not by a program EnvKit can stop. Stop the Windows service that uses the port (`netsh http show servicestate` lists them), or pick another port in Settings → Ports."
    )
}

pub(crate) fn port_held_reason(port: u16) -> String {
    if let Some(server) = crate::os::system_server::on_port(port) {
        return server.held_reason(port);
    }
    format!("port {port} is in use by another program. Stop it, or pick another port in Settings → Ports.")
}

/// "15s", "2 min", "5 min": a wait, as a failed start names it.
fn human_secs(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 120 && s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        format!("{s}s")
    }
}

fn log_tail(path: &std::path::Path, lines: usize) -> String {
    read_tail(path, 0, lines, lines)
}

/// No start of this unit has opened its log yet ([`Worker::log_from`]).
const NO_LOG: u64 = u64::MAX;

/// The text a log got since byte `from` (all of it when the log was emptied meanwhile). Of a long
/// one the first and the last 128 KB: what went wrong first, and how it ended.
pub(crate) fn log_since(path: &std::path::Path, from: u64) -> String {
    read_since(path, from).map(|(text, _)| text).unwrap_or_default()
}

/// [`log_since`], and whether that is all of it (false: the middle of a long one was left out).
fn read_since(path: &std::path::Path, from: u64) -> std::io::Result<(String, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    const PART: u64 = 128 * 1024;
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let from = if len < from { 0 } else { from };
    f.seek(SeekFrom::Start(from))?;
    let mut out = vec![];
    (&mut f).take(PART).read_to_end(&mut out)?;
    let rest = from + out.len() as u64;
    let end = rest.max(len.saturating_sub(PART));
    let whole = end == rest;
    let mut tail = vec![];
    if len > rest {
        f.seek(SeekFrom::Start(end))?;
        f.read_to_end(&mut tail)?;
    }
    if !whole {
        // Whole lines only on both sides of the gap: two halves would read as one line.
        if let Some(i) = out.iter().rposition(|b| *b == b'\n') {
            out.truncate(i);
        }
        if let Some(i) = tail.iter().position(|b| *b == b'\n') {
            tail.drain(..=i);
        }
        out.push(b'\n');
    }
    out.extend(tail);
    Ok((String::from_utf8_lossy(&out).into_owned(), whole))
}

/// The port a dev server says it serves on, when it isn't the one it was given: the last
/// `http://localhost:3000` its log prints since this start (Next.js "- Local:", Vite "Local:").
/// None when it also names its own port, or none at all.
fn dev_server_elsewhere(log: &std::path::Path, from: u64, port: u16) -> Option<u16> {
    let bytes = std::fs::read(log).ok()?;
    let start = usize::try_from(from).ok().filter(|f| *f <= bytes.len()).unwrap_or(0);
    // Vite prints the port in bold: the escapes sit inside the address.
    let text = String::from_utf8_lossy(&bytes[start..]);
    let text = regex::Regex::new(r"\x1b\[[0-9;]*m").ok()?.replace_all(&text, "");
    let mut found = None;
    for line in text.lines().filter(|l| l.to_lowercase().contains("local:")) {
        for host in ["://localhost:", "://127.0.0.1:", "://0.0.0.0:", "://[::1]:", "://[::]:"] {
            let Some((_, rest)) = line.split_once(host) else { continue };
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            match digits.parse::<u16>() {
                Ok(p) if p == port => return None,
                Ok(p) if p > 0 => found = Some(p),
                _ => {}
            }
        }
    }
    found
}

/// The last `lines` non-empty lines written at byte `from` or later: a failed start names what
/// THIS start printed, not an earlier run's lines from the same (appended) log.
fn log_tail_from(path: &std::path::Path, from: u64, lines: usize) -> String {
    read_tail(path, from, lines, 200)
}

/// `reach`: how many lines back a log of JSON lines, or MySQL's, is searched for its errors.
fn read_tail(path: &std::path::Path, from: u64, lines: usize, reach: usize) -> String {
    // Lossy: a Windows program writes its own messages in the ANSI code page (nginx's 1113 error
    // quotes a non-ASCII path), and a strict read dropped the whole tail from the reason.
    let Ok(bytes) = std::fs::read(path) else { return String::new() };
    let start = usize::try_from(from).ok().filter(|f| *f <= bytes.len()).unwrap_or(0);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let mut tail: Vec<&str> = text.lines().rev().filter(|l| !l.trim().is_empty()).take(reach.max(lines)).collect();
    if let Some(said) = json_log_tail(&tail, lines) {
        return format!(": {said}");
    }
    // (A server that ran: its errors can be from any time.)
    if let Some(said) = (reach > lines).then(|| mysql_log_errors(&tail, lines)).flatten() {
        return format!(": {said}");
    }
    tail.truncate(lines);
    if tail.is_empty() {
        String::new()
    } else {
        format!(": {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | "))
    }
}

/// The `[ERROR]` lines a MySQL or MariaDB log got since byte `from`, as [`mysql_log_errors`] gives
/// them. None when there are none.
pub(crate) fn mysql_errors_since(path: &std::path::Path, from: u64, lines: usize) -> Option<String> {
    let text = log_since(path, from);
    let newest: Vec<&str> = text.lines().rev().filter(|l| !l.trim().is_empty()).collect();
    mysql_log_errors(&newest, lines)
}

/// What a MySQL or MariaDB server that runs but drops its connections logged since its start: its
/// errors, and why it gave up on the newest connection ("Aborted connection 12 to db: … (Got an
/// error reading communication packets)": only the reason, the rest names the user's database and
/// account). A quiet log is said too: then something else ended the connection. One that can't be
/// read, was read only in part or was emptied meanwhile is never just called quiet.
pub(crate) fn mysql_drop_diag(log: &OpenedLog) -> String {
    let (text, whole) = match read_since(&log.file, log.from) {
        Ok(read) => read,
        Err(e) => return format!("its log could not be read ({})", e.kind()),
    };
    let newest: Vec<&str> = text.lines().rev().filter(|l| !l.trim().is_empty()).collect();
    let errors = mysql_log_errors(&newest, 4).unwrap_or_else(|| "no errors".to_string());
    let part = if whole { "" } else { " (only its first and last 128 KB)" };
    let aborted = newest.iter().filter(|l| l.contains("Aborted connection ")).find_map(|l| l.trim_end().strip_suffix(')')?.rsplit_once('(').map(|(_, why)| why));
    let since = if log.emptied { "it was emptied" } else { "its start" };
    format!("log since {since}{part}: {errors}{}", aborted.map(|why| format!("; last aborted connection: {why}")).unwrap_or_default())
}

/// What a MySQL or MariaDB log says went wrong: its `[ERROR]` lines without the time and the
/// program's folder, at most `lines` (the first ones, where the cause is, and the last two). The
/// notes around them pushed the cause out of what the window shows. `newest` is newest first. None
/// when no line has that format's `[ERROR]`.
fn mysql_log_errors(newest: &[&str], lines: usize) -> Option<String> {
    use std::sync::LazyLock;
    static PROGRAM_DIR: LazyLock<Option<regex::Regex>> = LazyLock::new(|| regex::Regex::new(r"^(?:[A-Za-z]:)?[\\/][^:]*[\\/]([^\\/:]+: )").ok());
    let error = |l: &str| l.find("[ERROR] ").map(|i| l[i + "[ERROR] ".len()..].trim().to_string());
    if !newest.iter().any(|l| error(l).is_some()) {
        return None;
    }
    let mut said: Vec<String> = vec![];
    for text in newest.iter().rev().filter_map(|l| error(l)).filter(|t| !t.ends_with("Aborting")) {
        let text = PROGRAM_DIR.as_ref().map_or(text.clone(), |re| re.replace(&text, "$1").into_owned());
        let text = format!("[ERROR] {text}");
        if !said.contains(&text) {
            said.push(text);
        }
    }
    if said.is_empty() {
        // Only "Aborting": the cause was printed before the log had its format.
        said = newest.iter().rev().filter(|l| !["[ERROR]", "[Note]", "[Warning]", "[System]"].iter().any(|t| l.contains(t))).map(|l| l.trim().to_string()).collect();
    }
    if said.len() > lines {
        said.drain(lines.saturating_sub(2)..said.len() - 2);
    }
    (!said.is_empty()).then(|| said.join(" | "))
}

/// A JSON log line's level and its text, "msg: error" (Caddy, FrankenPHP and Mercure log so).
fn json_log_line(line: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let (level, msg) = (v["level"].as_str()?.to_lowercase(), v["msg"].as_str()?.trim());
    let text = match v["error"].as_str().map(str::trim).filter(|e| !e.is_empty() && !msg.contains(e)) {
        Some(e) if msg.is_empty() => e.to_string(),
        Some(e) => format!("{msg}: {e}"),
        None => msg.to_string(),
    };
    Some((level, text))
}

/// What a log of JSON lines says went wrong, as text: its last two errors (Caddy also prints its
/// verdict as a plain `Error: …` line), else the messages of the last `lines` lines. `newest` is
/// newest first. None when it holds no JSON log line.
/// Without it a failed switch to Caddy shows raw JSON info lines, cut before the cause.
fn json_log_tail(newest: &[&str], lines: usize) -> Option<String> {
    let read: Vec<(Option<(String, String)>, &str)> = newest.iter().map(|l| (json_log_line(l), l.trim())).collect();
    if read.iter().all(|(json, _)| json.is_none()) {
        return None;
    }
    let mut errors: Vec<String> = vec![];
    for (json, raw) in &read {
        let text = match json {
            Some((level, text)) if matches!(level.as_str(), "error" | "dpanic" | "panic" | "fatal") => text.clone(),
            None if raw.starts_with("Error:") => raw.trim_start_matches("Error:").trim().to_string(),
            _ => continue,
        };
        // The same cause twice (a log line and the verdict): the longer one.
        if let Some(same) = errors.iter_mut().find(|e| e.contains(&text) || text.contains(e.as_str())) {
            if text.len() > same.len() {
                *same = text;
            }
        } else if !text.is_empty() {
            errors.push(text);
        }
        if errors.len() == 2 {
            break;
        }
    }
    if errors.is_empty() {
        errors = read.into_iter().take(lines).map(|(json, raw)| json.map_or_else(|| raw.to_string(), |(_, text)| text)).collect();
    }
    errors.reverse();
    Some(errors.join(" | "))
}

#[cfg(all(test, target_os = "linux"))]
#[allow(clippy::unwrap_used)]
mod probe_tests {
    /// A dev server that never listens is not up because the probe's own connection reached
    /// itself, which Linux lets happen by chance on the ports it gives to connections.
    #[tokio::test]
    async fn a_port_nothing_listens_on_never_accepts() {
        // (Not the range of loopback.rs's test, which looks for a free port at the same time.)
        let port = (55000..60000).step_by(2).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()).unwrap();
        for n in 0..60_000 {
            assert!(!super::tcp_accepts(port).await, "{port} answered at try {n}");
        }
    }
}

#[cfg(test)]
mod foreign_holder_tests {
    use std::path::{Path, PathBuf};

    /// A real message: Laragon's MySQL on 3306. Named, outside EnvKit's
    /// folder: the reason says it is not EnvKit's and what to do, and is not reported. A holder in
    /// EnvKit's own folder, or one whose program is unknown, keeps the reported wording.
    #[test]
    fn a_port_held_by_another_stacks_server_says_it_is_not_envkits() {
        let os = envkit_platform::current();
        let root = if cfg!(windows) { Path::new(r"C:\ProgramData\envkit") } else { Path::new("/home/u/.local/share/envkit") };
        let laragon = PathBuf::from(if cfg!(windows) { r"C:\laragon\bin\mysql\mysql-8.4.3-winx64\bin\mysqld.exe" } else { "/usr/sbin/mysqld" });
        let own = root.join("services").join("mysql").join("8.4.3").join("bin").join("mysqld.exe");
        assert!(super::foreign_holders(&*os, Some(root), &[(8064, Some(laragon.clone()))]));
        assert!(!super::foreign_holders(&*os, Some(root), &[(8064, Some(laragon.clone())), (9, Some(own))]));
        assert!(!super::foreign_holders(&*os, Some(root), &[(8064, None)]));
        assert!(!super::foreign_holders(&*os, None, &[(8064, Some(laragon))]));
        let shown = r"Error occurred in handler for 'envkit:mysql:saveSettings': Error: port 3306 is in use by pid 8064 (C:\laragon\bin\mysql\mysql-8.4.3-winx64\bin\mysqld.exe), which is not part of EnvKit. Stop it, or pick another port in Settings → Ports.";
        assert!(crate::app::error_report::is_benign(shown));
        assert!(!crate::app::error_report::is_benign(r"Error occurred in handler for 'envkit:mysql:saveSettings': Error: port 3306 is in use by pid 8064 (C:\laragon\bin\mysql\mysql-8.4.3-winx64\bin\mysqld.exe)"));
    }
}

#[cfg(all(test, not(windows)))]
mod unseen_holder_tests {
    use super::*;
    use envkit_platform::{Listener, ProbeError};

    /// Sees no listener at all, as macOS lsof does for another user's server.
    struct Blind;

    impl Platform for Blind {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            Ok(vec![])
        }
        fn is_alive(&self, _: u32) -> bool {
            false
        }
        fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(None)
        }
        fn all_pids(&self) -> Vec<u32> {
            vec![]
        }
        fn children(&self, _: u32) -> Vec<u32> {
            vec![]
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    /// A real message, verbatim below: MySQL counted as running,
    /// its socket was missing and port 3306 answered. A port that answers while no visible
    /// process holds it is refused before the start, with the benign "another program" reason.
    #[tokio::test]
    async fn a_port_that_answers_with_no_visible_holder_is_not_free() {
        let shown = "Error occurred in handler for 'envkit:db:listUsers': Error: ERROR 2002 (HY000): Can't connect to local MySQL server through socket '~/Library/Application Support/envkit/run/mysqld.sock' (2)

MySQL counts as running, but its socket doesn't answer. Restart it (Services → MySQL); if that doesn't help, its error log is on the Logs page.
[diag] socketFile=missing; tcp3306=answers";
        assert!(shown.ends_with("socketFile=missing; tcp3306=answers"));
        let stranger = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = stranger.local_addr().unwrap().port();
        let program = Path::new("/data/services/mysql/11.4.5/bin/mariadbd");
        let err = preflight_port(&Blind, port, program).await.unwrap_err();
        assert_eq!(err, port_held_reason(port));
        assert!(crate::app::error_report::is_benign(&err), "{err}");
        drop(stranger);
        assert_eq!(preflight_port(&Blind, port, program).await, Ok(()));
    }
}

#[cfg(test)]
mod windows_system_holder_tests {
    use super::*;
    use envkit_platform::{Listener, ProbeError, Proto};

    /// HTTP.sys's listener on port 80, as netstat shows it on Windows: owned by PID 4 (System),
    /// whose exe can't be read.
    #[cfg(windows)]
    struct HttpSys;

    #[cfg(windows)]
    impl Platform for HttpSys {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            Ok(vec![Listener { proto: Proto::Tcp4, addr: std::net::Ipv4Addr::UNSPECIFIED.into(), port: 80, inode: 0, pids: vec![4] }])
        }
        fn is_alive(&self, _: u32) -> bool {
            true
        }
        fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(None)
        }
        fn all_pids(&self) -> Vec<u32> {
            vec![4]
        }
        fn children(&self, _: u32) -> Vec<u32> {
            vec![]
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    /// A real message, verbatim below: switching the web server stopped on
    /// a bare "in use by pid 4", which names no program and says nothing to do. PID 4 is
    /// Windows' System process (HTTP.sys for IIS and other Windows services): the reason now
    /// says so and what to do, and it is the user's machine, not an EnvKit bug.
    #[cfg(windows)]
    #[tokio::test]
    async fn port_held_by_windows_system_process_explains_http_sys() {
        let reported = "Error occurred in handler for 'envkit:services:setWebServer': Error: port 80 is in use by pid 4";
        assert!(!crate::app::error_report::is_benign(reported));
        let program = Path::new(r"C:\ProgramData\envkit\services\nginx\1.28.0\nginx.exe");
        let err = preflight_port(&HttpSys, 80, program).await.unwrap_err();
        assert_eq!(err, windows_system_reason(80));
        assert!(err.contains("HTTP.sys") && err.contains("netsh http show servicestate"), "{err}");
        let shown = format!("Error occurred in handler for 'envkit:services:setWebServer': Error: {err}");
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
    }

    /// Another Caddy on 127.0.0.1:2019 when the user switches to Caddy: not Caddy's raw config
    /// error. The port, who has it and what to do; never "Settings → Ports".
    #[tokio::test]
    async fn a_taken_admin_port_is_named_in_plain_words() {
        struct Other(u16, PathBuf);
        impl Platform for Other {
            fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
                Ok(vec![Listener { proto: Proto::Tcp4, addr: std::net::Ipv4Addr::LOCALHOST.into(), port: self.0, inode: 0, pids: vec![4242] }])
            }
            fn is_alive(&self, _: u32) -> bool {
                true
            }
            fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
                Ok(Some(self.1.clone()))
            }
            fn all_pids(&self) -> Vec<u32> {
                vec![4242]
            }
            fn children(&self, _: u32) -> Vec<u32> {
                vec![]
            }
            fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
                Ok(())
            }
            fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
                Ok(())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let services = d.path().join("services");
        let program = services.join("caddy").join("2.11.4").join("caddy.exe");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(services.join("manifest.json"), "{}").unwrap();
        let theirs = d.path().parent().unwrap().join("their-tools").join("caddy.exe");
        let err = preflight_admin_port(&Other(2019, theirs.clone()), "Caddy", 2019, &program).await.unwrap_err();
        assert_eq!(
            err,
            format!("port 2019 is in use by pid 4242 ({}), which is not part of EnvKit. Caddy needs port 2019 to load its config, and this port can't be changed. Close the program that uses it, then try again.", theirs.display())
        );
        let shown = format!("Error occurred in handler for 'envkit:services:setWebServer': Error: Caddy didn't start, so the web server stays Nginx: {err}");
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert_eq!(preflight_admin_port(&Other(1, theirs), "Caddy", 2, &program).await, Ok(()));
    }
}

#[cfg(test)]
mod log_tail_tests {
    /// nginx's 1113 error quotes the path in the ANSI code page (not
    /// UTF-8), and the reason dropped it; a later start repeated the first start's lines.
    #[test]
    fn a_failed_start_quotes_its_own_lines_even_when_they_are_not_utf8() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("nginx.log");
        std::fs::write(&log, b"old run line\n").unwrap();
        let from = std::fs::metadata(&log).unwrap().len();
        let mut bytes = std::fs::read(&log).unwrap();
        bytes.extend_from_slice(b"nginx: [alert] CreateFile() \"C:\\T\xefst\\x.log\" failed (1113: No mapping)\n");
        std::fs::write(&log, bytes).unwrap();
        let tail = super::log_tail_from(&log, from, 5);
        assert!(tail.starts_with(": nginx: [alert] CreateFile()") && tail.contains("(1113: No mapping)"), "{tail}");
        assert!(!tail.contains("old run"), "{tail}");
        assert!(super::log_tail(&log, 5).contains("old run line"));
    }

    /// Caddy's port is taken: the toast must not show its last five lines as raw JSON, cut before
    /// the cause.
    #[test]
    fn a_json_log_is_quoted_by_its_errors_as_text() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("caddy.log");
        let tail = |text: &str| {
            std::fs::write(&log, text).unwrap();
            super::log_tail_from(&log, 0, 5)
        };
        let info = |msg: &str| format!("{{\"level\":\"info\",\"ts\":1.5,\"msg\":\"{msg}\"}}\n");
        let bind = "loading initial config: loading new config: http app module: start: listening on 127.0.0.1:8080: listen tcp 127.0.0.1:8080: bind: Only one usage of each socket address is normally permitted.";
        let after: String = (0..8).map(|i| info(&format!("shutting down {i}"))).collect();
        assert_eq!(tail(&format!("{}Error: {bind}\n{after}", info("using config from file"))), format!(": {bind}"));
        // `msg` and `error` of an error line; the same cause in two lines is said once.
        let failed = "{\"level\":\"error\",\"ts\":2.5,\"logger\":\"tls\",\"msg\":\"unable to clean storage\",\"error\":\"open x.lock: Access is denied.\"}\n";
        assert_eq!(tail(&format!("{failed}{after}")), ": unable to clean storage: open x.lock: Access is denied.");
        assert_eq!(tail(&format!("{failed}{}Error: open x.lock: Access is denied.\n", info("bye"))), ": unable to clean storage: open x.lock: Access is denied.");
        // No error line: what it said last, as text.
        assert_eq!(tail(&format!("{}{}", info("using config from file"), info("adapted config to JSON"))), ": using config from file | adapted config to JSON");
        // A plain log is quoted as before, `Error:` lines included.
        assert_eq!(tail("one\nError: two\nthree\n"), ": one | Error: two | three");
        // A crash of a server that ran: only the end of the (appended) log, never an old run's error.
        std::fs::write(&log, format!("{failed}{after}")).unwrap();
        assert!(!super::log_tail(&log, 5).contains("Access is denied"));
    }

    /// MariaDB 11.8.10 with an option it doesn't know in my.ini. The
    /// start was "Failed" with four notes and the cause after them, past where the window cuts.
    #[test]
    fn a_server_that_drops_connections_is_quoted_without_names() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("mysql-error.log");
        std::fs::write(&log, "2026-12-30  9:00:00 0 [ERROR] InnoDB: an older run\n").unwrap();
        let mut opened = super::OpenedLog { file: log.clone(), append: true, from: std::fs::metadata(&log).unwrap().len(), emptied: false };
        assert_eq!(super::mysql_drop_diag(&opened), "log since its start: no errors");
        let more = "2026-12-31  9:00:00 0 [Note] ready for connections.\n\
            2026-12-31  9:00:01 0 [ERROR] InnoDB: The table is full\n\
            2026-12-31  9:00:02 7 [Warning] Aborted connection 7 to db: 'shop' user: 'me' host: 'localhost' (Got an error reading communication packets)\n";
        let mut all = std::fs::read_to_string(&log).unwrap();
        all.push_str(more);
        std::fs::write(&log, all).unwrap();
        let said = super::mysql_drop_diag(&opened);
        assert_eq!(said, "log since its start: [ERROR] InnoDB: The table is full; last aborted connection: Got an error reading communication packets");

        // Too long to read whole: "no errors" is only said of the parts that were read.
        std::fs::write(&log, "2026-12-31  9:00:00 0 [Note] a note\n".repeat(10_000)).unwrap();
        opened.from = 0;
        assert_eq!(super::mysql_drop_diag(&opened), "log since its start (only its first and last 128 KB): no errors");
        // An error cut by the end of the first part is not joined to a line of the last one.
        let start = "x".repeat(128 * 1024 - 20) + "\n";
        std::fs::write(&log, format!("{start}0 [ERROR] InnoDB: original cause\n{}", "0 [Note] tail message\n".repeat(20_000))).unwrap();
        let (text, whole) = super::read_since(&log, 0).unwrap();
        assert!(!whole && text.lines().skip(1).all(|l| l == "0 [Note] tail message"), "whole lines only");
        // Emptied meanwhile: what was there before is not vouched for.
        std::fs::write(&log, "").unwrap();
        opened.emptied = true;
        assert_eq!(super::mysql_drop_diag(&opened), "log since it was emptied: no errors");
        // Not read at all: unknown, not quiet.
        let gone = super::mysql_drop_diag(&super::OpenedLog { file: tmp.path().join("gone.log"), ..opened });
        assert!(gone.starts_with("its log could not be read (") && !gone.contains("no errors"), "{gone}");
    }

    #[test]
    fn a_mysql_log_is_quoted_by_its_errors() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("mysql-error.log");
        let tail = |text: &str| {
            std::fs::write(&log, text).unwrap();
            super::log_tail_from(&log, 0, 5)
        };
        let note = "2026-12-23 14:41:48 0 [Note] InnoDB: Loading buffer pool(s) from C:\\data\\mysql\\ib_buffer_pool\r\n2026-12-23 14:41:48 0 [Note] Plugin 'FEEDBACK' is disabled.\r\n2026-12-23 14:41:48 0 [Note] mariadbd.exe: SSPI: using principal name 'localhost', mech 'Negotiate'\r\n";
        let aborting = "2026-12-23 14:41:48 0 [ERROR] Aborting\r\n";
        let unknown = "2026-12-23 14:41:48 0 [ERROR] C:\\data\\services\\mysql\\11.8.10\\mariadb-11.8.10-winx64\\bin\\mariadbd.exe: unknown variable 'no_such_option=1'\r\n";
        let cause = ": [ERROR] mariadbd.exe: unknown variable 'no_such_option=1'";
        assert_eq!(tail(&format!("{note}{unknown}{aborting}")), cause);
        // However much it still says after it.
        assert_eq!(tail(&format!("{unknown}{}{aborting}", note.repeat(4))), cause);
        assert_eq!(tail("2026-12-23T12:41:48.101010Z 0 [System] [MY-010116] [Server] mysqld.exe (mysqld 8.4.3) starting as process 5\n2026-12-23T12:41:49.202020Z 0 [ERROR] [MY-000067] [Server] unknown variable 'no_such_option=1'.\n2026-12-23T12:41:49.202020Z 0 [ERROR] [MY-010119] [Server] Aborting\n2026-12-23T12:41:50.202020Z 0 [System] [MY-010910] [Server] mysqld.exe: Shutdown complete.\n"), ": [ERROR] [MY-000067] [Server] unknown variable 'no_such_option=1'.");
        // Several: the first one is the cause, the last ones what it led to.
        let many: String = (1..=8).map(|i| format!("2026-12-23 14:41:48 0 [ERROR] error {i}\n")).collect();
        assert_eq!(tail(&format!("{many}{aborting}")), ": [ERROR] error 1 | [ERROR] error 2 | [ERROR] error 3 | [ERROR] error 7 | [ERROR] error 8");
        // The cause can be a line of its own, without the log's format.
        assert_eq!(tail(&format!("mariadbd.exe: Can't change dir to 'C:\\gone' (Errcode: 2 \"No such file or directory\")\n{note}{aborting}")), ": mariadbd.exe: Can't change dir to 'C:\\gone' (Errcode: 2 \"No such file or directory\")");
        // A crash of a server that ran: only the end of the log.
        std::fs::write(&log, format!("{unknown}{}", note.repeat(4))).unwrap();
        assert!(!super::log_tail(&log, 5).contains("unknown variable"));
    }
}

#[cfg(test)]
mod leftover_tests {
    use super::*;
    use envkit_platform::{Listener, ProbeError};

    /// pid → (image, parent).
    struct Fake(Vec<(u32, &'static str, u32)>);

    impl Platform for Fake {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            Ok(vec![])
        }
        fn is_alive(&self, pid: u32) -> bool {
            self.0.iter().any(|p| p.0 == pid)
        }
        fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(self.0.iter().find(|p| p.0 == pid).map(|p| PathBuf::from(p.1)))
        }
        fn all_pids(&self) -> Vec<u32> {
            self.0.iter().map(|p| p.0).collect()
        }
        fn children(&self, pid: u32) -> Vec<u32> {
            self.0.iter().filter(|p| p.2 == pid).map(|p| p.0).collect()
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    #[test]
    fn a_port_holder_is_a_leftover_only_when_it_is_the_services_own_binary() {
        let ours = "/data/services/nginx/1.28.0/nginx";
        let fake = Fake(vec![
            // The classic app's nginx: the master (its pid file is not ours) and the worker the OS names.
            (100, ours, 1),
            (101, ours, 100),
            // Another install's nginx and the system's: same name, another image.
            (200, "/usr/sbin/nginx", 1),
            (201, "/other/services/nginx/1.28.0/nginx", 1),
            // An unrelated process of ours that holds nothing.
            (300, ours, 1),
        ]);
        // The worker holds the port: its master goes first, then it. Nothing else.
        assert_eq!(port_leftovers(&fake, &[PathBuf::from(ours)], &[101]), vec![100, 101]);
        // The master alone listed: just it.
        assert_eq!(port_leftovers(&fake, &[PathBuf::from(ours)], &[100]), vec![100]);
        // Foreign holders are never ours, also next to one of ours.
        assert!(port_leftovers(&fake, &[PathBuf::from(ours)], &[200, 201]).is_empty());
        assert_eq!(port_leftovers(&fake, &[PathBuf::from(ours)], &[200, 101]), vec![100, 101]);
        // A dead or unknown pid.
        assert!(port_leftovers(&fake, &[PathBuf::from(ours)], &[999, 0]).is_empty());
    }

    #[test]
    fn an_older_versions_nginx_holding_the_port_is_a_leftover_but_never_a_data_servers() {
        // A real message: the default nginx is 1.30.7, an earlier EnvKit's
        // 1.28.0 still held port 80.
        let reported = r"Error occurred in handler for 'envkit:sites:createLaravelRust': Error: Serving the site failed: port 80 is in use by pid 9632 (C:\ProgramData\envkit\services\nginx\1.28.0\nginx.exe)";
        assert!(reported.contains(r"services\nginx\1.28.0\nginx.exe"));
        let dir = tempfile::tempdir().unwrap();
        let services = dir.path().join("services");
        std::fs::create_dir_all(&services).unwrap();
        std::fs::write(services.join("manifest.json"), "{}").unwrap();
        let bin = |id: &str, ver: &str, name: &str| {
            let d = services.join(id).join(ver);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(name), "").unwrap();
            d.join(name)
        };
        let new = bin("nginx", "1.30.7", "nginx.exe");
        let old = bin("nginx", "1.28.0", "nginx.exe");
        // Another version folder without the binary, and another service's binary.
        std::fs::create_dir_all(services.join("nginx").join("1.26.2")).unwrap();
        let _caddy = bin("caddy", "2.10.0", "nginx.exe");
        let images = leftover_images(&new, true);
        assert_eq!(images.len(), 2, "{images:?}");
        assert!(images.contains(&new) && images.contains(&old));
        let (o, n) = (old.to_string_lossy().into_owned(), new.to_string_lossy().into_owned());
        let fake = Fake(vec![(9632, Box::leak(o.into_boxed_str()), 1), (9700, Box::leak(n.into_boxed_str()), 1)]);
        assert_eq!(port_leftovers(&fake, &images, &[9632]), vec![9632]);
        // Only this version's binary for a data server: another MySQL's is never ended here.
        let mysql = bin("mysql", "8.4.3", "mysqld.exe");
        let _older = bin("mysql", "8.0.40", "mysqld.exe");
        assert_eq!(leftover_images(&mysql, false), vec![mysql.clone()]);
        // Outside an EnvKit install: just the program.
        assert_eq!(leftover_images(Path::new("/usr/sbin/nginx"), true), vec![PathBuf::from("/usr/sbin/nginx")]);
    }

    #[test]
    fn only_a_binary_in_an_envkit_install_folder_is_reclaimed() {
        let t = tempfile::tempdir().unwrap();
        let services = t.path().join("services");
        let bin = services.join("nginx").join("1.28.0").join("nginx.exe");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        assert!(!in_envkit_install(&bin), "no manifest.json: not an install folder");
        std::fs::write(services.join("manifest.json"), "{}").unwrap();
        assert!(in_envkit_install(&bin));
        assert!(in_envkit_install(&services.join("apache").join("2.4.69").join("bin").join("httpd.exe")));
        assert!(!in_envkit_install(Path::new("/usr/sbin/nginx")));
        assert!(!in_envkit_install(&t.path().join("nginx")));
    }
}

/// The stand-in services and setup programs of the tests: this test binary, started again with
/// a `fake=<mode>` argument (libtest takes it as one more name filter, which matches nothing).
#[cfg(test)]
pub(crate) mod fake {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    /// The arguments that make this test binary act as `mode`.
    pub(crate) fn args(mode: &str) -> Vec<String> {
        vec!["--exact".into(), "services::supervisor::fake::service".into(), format!("fake={mode}"), "--nocapture".into()]
    }

    fn hang() -> ! {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    fn pg_message(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend(((body.len() + 4) as u32).to_be_bytes());
        out.extend(body);
        out
    }

    /// Not a test of its own: without a `fake=` argument it does nothing.
    /// - `slow:<port>:<ms>[:chatty]`: listens on the port after `ms` (printing a line every 50 ms
    ///   until then with `chatty`).
    /// - `pg:<port>:<ms>`: listens at once and answers 57P03 "starting up" for `ms`, then an
    ///   authentication request, as a PostgreSQL in crash recovery does.
    /// - `chatty`: prints a line every 50 ms and never listens.
    /// - `silent`: does nothing, for ever.
    /// - `says:<line>`: prints the line and never listens.
    /// - `tree:<file>`: starts a `silent` child, writes its pid to the file, then hangs.
    /// - `mkdir-hang:<dir>`: creates the folder, then hangs (a setup program that never ends).
    /// - `exit-after:<ms>`: exits with code 0 after `ms` (a slow `nginx -s reload`).
    /// - `fail:<line>`: prints the line on stderr and exits with code 1 (a server refusing its
    ///   data folder, as PostgreSQL does with `FATAL:  lock file "postmaster.pid" already exists`).
    #[test]
    fn service() {
        let Some(mode) = std::env::args().find_map(|a| a.strip_prefix("fake=").map(str::to_string)) else { return };
        let (kind, rest) = mode.split_once(':').unwrap_or((mode.as_str(), ""));
        match kind {
            "slow" => {
                let mut p = rest.split(':');
                let port: u16 = p.next().and_then(|v| v.parse().ok()).expect("port");
                let ms: u64 = p.next().and_then(|v| v.parse().ok()).expect("ms");
                let chatty = p.next() == Some("chatty");
                let until = Instant::now() + Duration::from_millis(ms);
                while Instant::now() < until {
                    if chatty {
                        println!("replaying the log");
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let l = TcpListener::bind(("127.0.0.1", port)).expect("bind");
                for s in l.incoming() {
                    drop(s);
                }
            }
            "pg" => {
                let mut p = rest.split(':');
                let port: u16 = p.next().and_then(|v| v.parse().ok()).expect("port");
                let ms: u64 = p.next().and_then(|v| v.parse().ok()).expect("ms");
                let until = Instant::now() + Duration::from_millis(ms);
                let l = TcpListener::bind(("127.0.0.1", port)).expect("bind");
                for s in l.incoming() {
                    let Ok(mut s) = s else { continue };
                    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 256];
                    let _ = s.read(&mut buf);
                    let reply = if Instant::now() < until {
                        pg_message(b'E', b"SFATAL\0C57P03\0Mthe database system is starting up\0\0")
                    } else {
                        pg_message(b'R', &[0, 0, 0, 0])
                    };
                    let _ = s.write_all(&reply);
                    let _ = s.read(&mut buf);
                }
            }
            "chatty" => loop {
                println!("still replaying the log");
                std::thread::sleep(Duration::from_millis(50));
            },
            "tree" => {
                let exe = std::env::current_exe().expect("exe");
                let mut child = crate::base::process::std_command(exe).args(args("silent")).spawn().expect("spawn");
                std::fs::write(rest, child.id().to_string()).expect("write pid");
                // Never returns: both are ended from outside.
                let _ = child.wait();
                hang()
            }
            "mkdir-hang" => {
                std::fs::create_dir_all(rest).expect("mkdir");
                hang()
            }
            "exit-after" => std::thread::sleep(Duration::from_millis(rest.parse().expect("ms"))),
            "fail" => {
                eprintln!("{rest}");
                std::process::exit(1);
            }
            "says" => {
                println!("{rest}");
                hang()
            }
            _ => hang(),
        }
        std::process::exit(0);
    }
}

#[cfg(test)]
mod ready_tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        sup: Supervisor,
        events: broadcast::Receiver<Event>,
        platform: Arc<dyn Platform>,
    }

    fn free_port() -> u16 {
        static GIVEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());
        loop {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let mut given = GIVEN.lock().unwrap();
            if !given.contains(&port) {
                given.push(port);
                return port;
            }
        }
    }

    fn tuning(ready_ms: u64, dev_ms: u64, db_ms: u64, quiet_ms: u64) -> Tuning {
        Tuning {
            ready_timeout: Duration::from_millis(ready_ms),
            dev_ready_timeout: Duration::from_millis(dev_ms),
            db_ready_timeout: Duration::from_millis(db_ms),
            db_quiet_timeout: Duration::from_millis(quiet_ms),
            backoff: vec![Duration::from_millis(100)],
            crash_window: Duration::from_secs(30),
            max_crashes: 3,
        }
    }

    fn spec(dir: &Path, mode: &str, port: u16, wait: ReadyWait, postgres: bool) -> LaunchSpec {
        LaunchSpec {
            web_lan_access: None,
            id: "svc".into(),
            program: std::env::current_exe().unwrap(),
            args: fake::args(mode),
            env: BTreeMap::new(),
            ready_port: port,
            ports: vec![port],
            // Windows has no signals; the stand-in has nothing to lose either way.
            stop_signal: Signal::Kill,
            stop_timeout: Duration::from_secs(5),
            log_file: dir.join("svc.log"),
            pid_file: dir.join("svc.pid"),
            cwd: None,
            signal_args: Default::default(),
            restricted: false,
            ready_postgres: postgres,
            ready_wait: wait,
            restart: Default::default(),
        }
    }

    fn fixture_with(tuning: Tuning, prepare: impl FnOnce(&Path) -> Prepare) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let platform: Arc<dyn Platform> = Arc::from(envkit_platform::current());
        let (tx, rx) = broadcast::channel(256);
        let sup = Supervisor::new(vec![("svc".into(), prepare(dir.path()))], platform.clone(), tx, tuning);
        Fixture { _dir: dir, sup, events: rx, platform }
    }

    fn fixture(tuning: Tuning, mode: &str, port: u16, wait: ReadyWait, postgres: bool) -> Fixture {
        fixture_with(tuning, |dir| {
            let spec = spec(dir, mode, port, wait, postgres);
            Arc::new(move || Ok(spec.clone()))
        })
    }

    fn statuses(rx: &mut broadcast::Receiver<Event>) -> Vec<ServiceStatus> {
        let mut out = vec![];
        while let Ok(e) = rx.try_recv() {
            if let Event::Service(s) = e {
                out.push(s);
            }
        }
        out
    }

    /// Settings saved while a start reads them: the unit is already Starting, so the save knows that it
    /// has to start it again. It still said Stopped (or Failed), and the save left it on the old ones.
    #[tokio::test]
    async fn a_unit_is_starting_before_its_settings_are_read() {
        let sup: Arc<std::sync::OnceLock<Supervisor>> = Default::default();
        let seen: Arc<Mutex<Vec<State>>> = Default::default();
        let (sup2, seen2) = (sup.clone(), seen.clone());
        let f = fixture_with(tuning(20_000, 20_000, 20_000, 20_000), |dir| {
            let mut spec = spec(dir, "silent", 0, ReadyWait::default(), false);
            spec.ports = vec![];
            Arc::new(move || {
                seen2.guard().extend(sup2.get().and_then(|s| s.status("svc")).map(|s| s.state));
                if seen2.guard().len() == 3 { Err("its folder is gone".into()) } else { Ok(spec.clone()) }
            })
        });
        assert!(sup.set(f.sup.clone()).is_ok());
        f.sup.start_up("svc").await.unwrap();
        f.sup.restart_up("svc").await.unwrap();
        let failed = f.sup.restart("svc").await.unwrap();
        assert_eq!((failed.state, failed.reason.as_deref()), (State::Failed, Some("its folder is gone")));
        f.sup.restart_up("svc").await.unwrap();
        assert_eq!(*seen.guard(), [State::Starting; 4]);
        f.sup.stop("svc").await.unwrap();
    }

    /// A start or restart asked for while the unit is being removed ran after the removal: a
    /// program of a unit nobody knew any more, on the port of the one added in its place.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_asked_for_during_a_removal_does_not_run() {
        let reads: Arc<AtomicU64> = Default::default();
        let reads2 = reads.clone();
        // The unit is busy with its first start, so nothing is taken from its queue, until `go` is dropped.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let f = fixture_with(tuning(20_000, 20_000, 20_000, 20_000), |dir| {
            let mut spec = spec(dir, "silent", 0, ReadyWait::default(), false);
            spec.ports = vec![];
            Arc::new(move || {
                reads2.fetch_add(1, Ordering::SeqCst);
                // `block_in_place`: a machine with one core has one worker, and the test runs on it too.
                let _ = tokio::task::block_in_place(|| wait.guard().recv_timeout(Duration::from_secs(60)));
                Ok(spec.clone())
            })
        });
        let first = f.sup.queue_start("svc").await.unwrap();
        let soon = Duration::from_secs(20);
        let until = Instant::now() + soon;
        while reads.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < until, "the first start never began");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let unit = f.sup.unit("svc").unwrap();
        let sup = f.sup.clone();
        let removal = tokio::spawn(async move { sup.remove("svc").await });
        while !unit.removed.load(Ordering::SeqCst) {
            assert!(Instant::now() < until, "the removal never began");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let both = async { tokio::join!(f.sup.start("svc"), f.sup.restart("svc")) };
        let (start, restart) = tokio::time::timeout(soon, both).await.expect("a start was queued behind the removal");
        assert_eq!((start.unwrap().state, restart.unwrap().state), (State::Stopped, State::Stopped));
        drop(go);
        removal.await.unwrap().unwrap();
        assert_ne!(first.ended().await.unwrap().state, State::Starting);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(f.sup.status("svc").is_none());
    }

    /// Starting a share failed with "Error occurred in
    /// handler for 'envkit:share:start': Error: nginx HUP did not finish". The reload command
    /// needed more than 10 s and was ended, although nothing was wrong with the configuration.
    #[tokio::test]
    async fn a_reload_command_slower_than_ten_seconds_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut spec = spec(dir.path(), "silent", free_port(), ReadyWait::default(), false);
        spec.signal_args.insert("HUP".into(), fake::args("exit-after:11000"));
        let platform = envkit_platform::current();
        // The pid is not used: the signal has a command.
        assert_eq!(send_signal(&*platform, &spec, 0, Signal::Hup).await, Ok(()));
    }

    #[test]
    fn a_reload_command_that_never_ends_says_so_in_plain_words() {
        let dir = tempfile::tempdir().unwrap();
        let mut spec = spec(dir.path(), "silent", free_port(), ReadyWait::default(), false);
        spec.id = "nginx".into();
        let msg = not_finished(&spec, Signal::Hup);
        assert!(msg.starts_with("nginx did not reload: its reload command was still running after 30 s"), "{msg}");
        assert_eq!(signal_limit(Signal::Quit), SIGNAL_COMMAND, "a stop is not made to wait longer");
    }

    /// The pid of the unit's child, also while it is starting.
    async fn live_pid(sup: &Supervisor) -> u32 {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let pid = sup.unit("svc").unwrap().live.load(Ordering::SeqCst);
            assert!(Instant::now() < until, "the stand-in never started");
            if pid != 0 {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn gone(platform: &dyn Platform, pid: u32) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while platform.is_alive(pid) && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        !platform.is_alive(pid)
    }

    /// One 15 s deadline for every unit killed a database that needed longer (and
    /// `ng serve`). The same slow stand-in fails as a plain service and comes up as a database
    /// or a dev server, with "still starting" as its status meanwhile, not Failed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_database_and_a_dev_server_are_waited_for_past_the_service_deadline() {
        let t = || tuning(400, 20_000, 20_000, 20_000);
        let port = free_port();
        let f = fixture(t(), &format!("slow:{port}:2500:chatty"), port, ReadyWait::Service, false);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        assert!(s.reason.as_deref().unwrap_or_default().contains(&format!("did not accept connections on port {port} within")), "{s:?}");

        for wait in [ReadyWait::Database, ReadyWait::DevServer] {
            let port = free_port();
            let mut f = fixture(t(), &format!("slow:{port}:2500:chatty"), port, wait, false);
            let s = f.sup.start("svc").await.unwrap();
            assert_eq!(s.state, State::Running, "{wait:?}: {s:?}");
            let seen = statuses(&mut f.events);
            assert!(seen.iter().all(|s| s.state != State::Failed), "{wait:?}: never Failed while it waits: {seen:?}");
            let note = seen.iter().find_map(|s| (s.state == State::Starting).then(|| s.reason.clone()).flatten());
            assert!(note.as_deref().is_some_and(|r| r.contains("still starting")), "{wait:?}: {seen:?}");
            assert_eq!(f.sup.status("svc").unwrap().reason, None, "the note is gone once it runs");
            f.sup.stop("svc").await.unwrap();
        }
    }

    /// A Next.js site whose own script picks the port was "Ready in
    /// 10.8s", and two minutes later the message only said that nothing listened on 5171.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dev_server_on_another_port_is_named_in_the_reason() {
        let port = free_port();
        let f = fixture(tuning(300, 1_500, 20_000, 20_000), "says:   - Local:        http://localhost:3000", port, ReadyWait::DevServer, false);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        let reason = s.reason.unwrap_or_default();
        assert!(reason.contains(&format!("did not accept connections on port {port} within")), "{reason}");
        assert!(reason.contains("It started on port 3000 instead") && reason.contains("set Port to 3000 in Site → Run → Dev server"), "{reason}");
    }

    #[test]
    fn the_port_a_dev_server_names_in_its_log() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("dev.log");
        let look = |text: &str, from: u64| {
            std::fs::write(&log, text).unwrap();
            dev_server_elsewhere(&log, from, 5171)
        };
        let end = "\n   - Experiments (use with caution):\n     ✓ webpackBuildWorker\n     ✓ webpackMemoryOptimizations\n ✓ Starting...\n ✓ Ready in 10.8s\n";
        assert_eq!(look(&format!("   ▲ Next.js 15.5.0\n   - Local:        http://localhost:3000\n   - Network:      http://192.168.1.4:3000{end}"), 0), Some(3000));
        assert_eq!(look(&format!("   - Local:        http://localhost:5171{end}"), 0), None, "its own port");
        assert_eq!(look(end, 0), None, "no address in the log");
        assert_eq!(look("  ➜  Local:   http://localhost:\u{1b}[1m5173\u{1b}[22m/\n", 0), Some(5173), "Vite's bold port");
        assert_eq!(look("API at http://localhost:8000\n", 0), None, "an address that isn't its own");
        let before = "   - Local:        http://localhost:3000\n";
        assert_eq!(look(&format!("{before}{end}"), before.len() as u64), None, "an earlier start's lines");
    }

    /// The launch start logs `autostart postgres: <reason>` (engine.rs start_installed_run): the
    /// reason of a PostgreSQL that exits while starting carries its own log line, not only "exited
    /// with code 1" (the classic app's telemetry had that bare text).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_postgres_that_exits_while_starting_names_its_log_line() {
        let port = free_port();
        let line = "FATAL:  lock file \"postmaster.pid\" already exists";
        let f = fixture(tuning(5_000, 20_000, 20_000, 20_000), &format!("fail:{line}"), port, ReadyWait::Database, true);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        let reason = s.reason.unwrap_or_default();
        assert!(reason.starts_with("svc exited while starting (") && reason.contains(line), "{reason}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn log_rotation_is_told_the_logs_of_started_units() {
        let f = fixture(tuning(5_000, 20_000, 20_000, 20_000), "fail:no", free_port(), ReadyWait::Service, false);
        assert_eq!(f.sup.logs(), vec![], "never started: nobody writes to it");
        f.sup.start("svc").await.unwrap();
        assert_eq!(f.sup.logs(), vec![("svc".to_string(), f._dir.path().join("svc.log"), true)]);
        let at = |from, emptied| Some(OpenedLog { file: f._dir.path().join("svc.log"), append: true, from, emptied });
        assert_eq!(f.sup.run_log("svc"), at(0, false), "its first start began an empty log");
        // Emptied while it runs: the old start's place says nothing about the new text.
        let file = f._dir.path().join("svc.log");
        let set = |from| f.sup.unit("svc").unwrap().log.guard().as_mut().unwrap().from = from;
        set(40);
        f.sup.log_emptied(&f._dir.path().join("other.log"));
        assert_eq!(f.sup.run_log("svc"), at(40, false));
        f.sup.log_emptied(&file);
        assert_eq!(f.sup.run_log("svc"), at(0, true));
    }

    /// Redis for Windows is an msys2 program: its runtime took an append-only log handle for one it
    /// may not write to, so redis.log stayed empty and a refused setting said only "exited while
    /// starting (exit code: 1)". Git for Windows brings msys2 programs too.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_msys2_program_that_exits_while_starting_says_why() {
        let ls = Path::new(r"C:\Program Files\Git\usr\bin\ls.exe");
        if !ls.is_file() {
            crate::test_tools::skip("no Git for Windows");
            return;
        }
        let f = fixture_with(tuning(5_000, 5_000, 5_000, 5_000), |dir| {
            let mut spec = spec(dir, "unused", free_port(), ReadyWait::Service, false);
            std::fs::write(&spec.log_file, "an earlier run\n").unwrap();
            (spec.program, spec.args) = (ls.to_path_buf(), vec!["--no-such-option".into()]);
            Arc::new(move || Ok(spec.clone()))
        });
        let s = f.sup.start("svc").await.unwrap();
        let reason = s.reason.unwrap_or_default();
        assert!(s.state == State::Failed && reason.contains("no-such-option"), "{reason}");
        assert!(std::fs::read_to_string(f._dir.path().join("svc.log")).unwrap().starts_with("an earlier run\n"));
        assert_eq!(f.sup.logs(), vec![("svc".to_string(), f._dir.path().join("svc.log"), false)], "not opened for append: log_rotation leaves it");
    }

    /// Classic's rule: a PostgreSQL that answers 57P03 is recovering and is never
    /// stopped by the start, not even after the longest wait. It is then reported as still
    /// recovering (not Failed), stays the same process, and becomes Running once it is ready.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_recovering_postgres_is_waited_for_and_never_killed() {
        let port = free_port();
        // Recovering for 4 s; the longest wait is 1.5 s.
        let mut f = fixture(tuning(300, 300, 1500, 5000), &format!("pg:{port}:4000"), port, ReadyWait::Database, true);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Starting, "{s:?}");
        let pid = s.pid.expect("left running");
        assert!(f.platform.is_alive(pid));
        assert!(s.reason.as_deref().unwrap_or_default().contains("still recovering"), "{s:?}");
        let seen = statuses(&mut f.events);
        assert!(seen.iter().all(|s| !matches!(s.state, State::Failed | State::Stopping | State::Stopped)), "{seen:?}");
        assert!(seen.iter().any(|s| s.reason.as_deref().is_some_and(|r| r.contains("is recovering"))), "{seen:?}");

        let until = Instant::now() + Duration::from_secs(20);
        while f.sup.status("svc").unwrap().state != State::Running && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let s = f.sup.status("svc").unwrap();
        assert_eq!((s.state, s.pid, s.reason.clone()), (State::Running, Some(pid), None), "{s:?}");
        // A second Start finds it running; Stop still stops it.
        assert_eq!(f.sup.start("svc").await.unwrap().pid, Some(pid));
        assert_eq!(f.sup.stop("svc").await.unwrap().state, State::Stopped);
        assert!(gone(&*f.platform, pid).await);
    }

    /// A recovering PostgreSQL that becomes ready inside the wait is simply Running.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_postgres_that_finishes_recovery_in_time_is_running() {
        let port = free_port();
        let mut f = fixture(tuning(300, 300, 20_000, 5000), &format!("pg:{port}:1500"), port, ReadyWait::Database, true);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let seen = statuses(&mut f.events);
        assert!(seen.iter().any(|s| s.state == State::Starting && s.reason.as_deref().is_some_and(|r| r.contains("is recovering"))), "{seen:?}");
        f.sup.stop("svc").await.unwrap();
    }

    /// A database that neither answers nor writes to its log is given up on after the quiet
    /// time; one whose log keeps moving gets the whole wait. Both end stopped, with the reason.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_database_is_given_up_on_only_without_a_sign_of_life() {
        let port = free_port();
        let f = fixture(tuning(200, 200, 30_000, 1500), "silent", port, ReadyWait::Database, false);
        let at = Instant::now();
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        assert!(s.reason.as_deref().unwrap_or_default().contains("showed no progress"), "{s:?}");
        assert!(at.elapsed() < Duration::from_secs(20), "{:?}", at.elapsed());
        assert_eq!(f.sup.unit("svc").unwrap().live.load(Ordering::SeqCst), 0);

        let port = free_port();
        let f = fixture(tuning(200, 200, 3000, 1500), "chatty", port, ReadyWait::Database, false);
        let at = Instant::now();
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        let reason = s.reason.unwrap_or_default();
        assert!(reason.contains(&format!("did not accept connections on port {port} within")) && reason.contains("still replaying the log"), "{reason}");
        assert!(at.elapsed() >= Duration::from_millis(3000), "its log moved, so it got the whole wait: {:?}", at.elapsed());
    }

    /// A hold (a MySQL data move) refuses everyone else's start, stop, restart, signal and
    /// second hold of its units with its message; the holder's own calls go through; dropping
    /// it frees them. `mysql-` covers every `mysql-<version>` unit.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hold_refuses_everyone_but_its_holder() {
        let f = fixture(tuning(200, 200, 30_000, 1500), "silent", free_port(), ReadyWait::Database, false);
        let hold = f.sup.hold(&["svc", "mysql-"], "moving the databases").unwrap();
        assert_eq!(f.sup.start("svc").await.unwrap_err(), "moving the databases");
        assert_eq!(f.sup.stop("svc").await.unwrap_err(), "moving the databases");
        assert_eq!(f.sup.restart("svc").await.unwrap_err(), "moving the databases");
        assert_eq!(f.sup.signal("svc", Signal::Term).await.unwrap_err(), "moving the databases");
        assert_eq!(f.sup.hold(&["svc"], "another move").err().as_deref(), Some("moving the databases"), "a second move is refused");
        assert_eq!(f.sup.held("mysql-11.8.9").as_deref(), Some("moving the databases"));
        assert!(f.sup.held("mysqlx").is_none() && f.sup.held("nginx").is_none());
        let own = f.sup.as_holder(&hold, f.sup.stop("svc")).await.unwrap();
        assert_eq!(own.state, State::Stopped, "the holder's own stop goes through");
        assert!(f.sup.as_holder(&hold, async { f.sup.held("svc") }).await.is_none());
        drop(hold);
        assert!(f.sup.held("svc").is_none());
        assert_eq!(f.sup.stop("svc").await.unwrap().state, State::Stopped, "free again once dropped");
    }

    /// Restart are all served while the database is still starting.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_is_served_while_a_database_is_still_starting() {
        let port = free_port();
        let f = fixture(tuning(200, 200, 600_000, 600_000), "silent", port, ReadyWait::Database, false);
        let sup = f.sup.clone();
        let first = tokio::spawn(async move { sup.start("svc").await });
        let pid = live_pid(&f.sup).await;
        let sup = f.sup.clone();
        let second = tokio::spawn(async move { sup.start("svc").await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(f.sup.status("svc").unwrap().state, State::Starting);

        // Restart: the same unit starts again as another process.
        let sup = f.sup.clone();
        let restart = tokio::spawn(async move { sup.restart("svc").await });
        let until = Instant::now() + Duration::from_secs(20);
        let pid2 = loop {
            let p = f.sup.unit("svc").unwrap().live.load(Ordering::SeqCst);
            if p != 0 && p != pid {
                break p;
            }
            assert!(Instant::now() < until, "the restart never started it again");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(gone(&*f.platform, pid).await);

        let at = Instant::now();
        let s = tokio::time::timeout(Duration::from_secs(20), f.sup.stop("svc")).await.expect("Stop answered while it was starting").unwrap();
        assert_eq!(s.state, State::Stopped, "{s:?}");
        assert!(at.elapsed() < Duration::from_secs(15), "{:?}", at.elapsed());
        assert!(gone(&*f.platform, pid2).await);
        for waiting in [first, second, restart] {
            let s = tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("answered").unwrap().unwrap();
            assert_eq!(s.state, State::Stopped, "a stopped start is not a failed one: {s:?}");
        }
    }

    /// A setup program that hangs (install-db, initdb, --initialize) is ended at its
    /// deadline and the start fails with that, instead of blocking the unit for ever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::await_holding_lock)] // one test at a time, on purpose
    async fn a_hung_setup_fails_the_start() {
        let _one = crate::base::process::setup_test_lock();
        let f = fixture_with(tuning(300, 300, 300, 300), |dir| {
            let made = dir.join("data");
            Arc::new(move || {
                let mut cmd = crate::base::process::std_command(std::env::current_exe().unwrap());
                cmd.args(fake::args(&format!("mkdir-hang:{}", made.display())));
                tokio::task::block_in_place(|| match crate::base::process::output_within(cmd, Duration::from_millis(1500)) {
                    Err(crate::base::process::SetupError::TimedOut) => Err("svc setup did not finish within 1s and was stopped".to_string()),
                    other => Err(format!("unexpected: {other:?}")),
                })
            })
        });
        let at = Instant::now();
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
        assert!(s.reason.as_deref().unwrap_or_default().contains("setup did not finish"), "{s:?}");
        assert!(at.elapsed() < Duration::from_secs(20), "{:?}", at.elapsed());
        // The unit is free again: Stop answers.
        assert_eq!(f.sup.stop("svc").await.unwrap().state, State::Stopped);
    }

    /// The daemon's exit has a deadline. A unit whose worker sits in a setup that
    /// does not end can't take its Stop; shutdown returns anyway, naming it, and ends the setup.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[allow(clippy::await_holding_lock)] // one test at a time, on purpose
    async fn shutdown_does_not_wait_for_a_unit_stuck_in_its_setup() {
        let _one = crate::base::process::setup_test_lock();
        let pid_file = tempfile::NamedTempFile::new().unwrap();
        let pids = pid_file.path().to_path_buf();
        let f = fixture_with(tuning(300, 300, 300, 300), |_| {
            Arc::new(move || {
                let mut cmd = crate::base::process::std_command(std::env::current_exe().unwrap());
                cmd.args(fake::args(&format!("tree:{}", pids.display())));
                // Ten minutes: only the shutdown ends it.
                tokio::task::block_in_place(|| crate::base::process::output_within(cmd, Duration::from_secs(600))).map_err(|e| format!("{e:?}"))?;
                Err("the setup was ended".to_string())
            })
        });
        let sup = f.sup.clone();
        let start = tokio::spawn(async move { sup.start("svc").await });
        // The setup runs once its child wrote its pid.
        let until = Instant::now() + Duration::from_secs(30);
        let child: u32 = loop {
            if let Some(pid) = std::fs::read_to_string(pid_file.path()).ok().and_then(|t| t.trim().parse().ok()) {
                break pid;
            }
            assert!(Instant::now() < until, "the setup never started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let at = Instant::now();
        let stuck = f.sup.shutdown(Duration::from_millis(700)).await;
        assert_eq!(stuck, ["svc"]);
        assert!(at.elapsed() < Duration::from_secs(10), "{:?}", at.elapsed());
        assert!(gone(&*f.platform, child).await, "the setup's own child is ended with it");
        let s = tokio::time::timeout(Duration::from_secs(20), start).await.expect("the start ended").unwrap().unwrap();
        assert_eq!(s.state, State::Failed, "{s:?}");
    }

    /// A shutdown where everything stops in time reports nothing stuck.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_stops_what_runs_and_reports_nothing_stuck() {
        let port = free_port();
        let f = fixture(tuning(15_000, 300, 300, 300), &format!("slow:{port}:0"), port, ReadyWait::Service, false);
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let pid = s.pid.unwrap();
        assert!(f.sup.shutdown(Duration::from_secs(30)).await.is_empty());
        assert_eq!(f.sup.status("svc").unwrap().state, State::Stopped);
        assert!(gone(&*f.platform, pid).await);
    }

    /// One more unit next to the fixture's `svc`, with its own log and pid file.
    fn add_unit(f: &Fixture, id: &str, mode: &str, port: u16) {
        let mut s = spec(f._dir.path(), mode, port, ReadyWait::Service, false);
        s.id = id.into();
        s.log_file = f._dir.path().join(format!("{id}.log"));
        s.pid_file = f._dir.path().join(format!("{id}.pid"));
        assert!(f.sup.add(id, Arc::new(move || Ok(s.clone()))));
    }

    /// Stop all stopped what ran, and the Start all (or launch start) in flight then
    /// went on to its next service, which came up after everything was reported stopped. A
    /// start run ends with the Stop all: the unit it was starting is stopped, the ones it had
    /// not reached are refused (also from a task it spawned, and a restart), and a start asked
    /// for after the Stop all works as ever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stop_all_ends_the_rest_of_a_start_run() {
        let (a, b, c) = (free_port(), free_port(), free_port());
        // `svc` never listens: a database still starting when Stop all comes.
        let f = fixture(tuning(15_000, 15_000, 600_000, 600_000), "silent", a, ReadyWait::Database, false);
        add_unit(&f, "next", &format!("slow:{b}:0"), b);
        add_unit(&f, "extra", &format!("slow:{c}:0"), c);
        let sup = f.sup.clone();
        let run = tokio::spawn(async move {
            let s = sup.clone();
            sup.start_run(async move {
                let before = s.run_cancelled();
                let first = s.start("svc").await;
                let after = s.run_cancelled();
                let spawned = s.spawn_start("extra").await.unwrap();
                (before, first, after, s.start("next").await, spawned, s.restart("next").await)
            })
            .await
        });
        let pid = live_pid(&f.sup).await;
        assert!(!f.sup.run_cancelled(), "outside a run nothing is cancelled");
        let errors = tokio::time::timeout(Duration::from_secs(20), f.sup.stop_all()).await.expect("Stop all answered");
        assert_eq!(errors, Vec::<String>::new());
        let (before, first, after, next, spawned, restart) = tokio::time::timeout(Duration::from_secs(20), run).await.expect("the run ended").unwrap();
        assert!(!before && after, "the run knows it was ended: {before} {after}");
        assert_eq!(first.unwrap().state, State::Stopped);
        assert!(gone(&*f.platform, pid).await);
        for refused in [next, spawned, restart] {
            let e = refused.expect_err("a start of the ended run");
            assert!(e.contains("was not started") && e.contains("Stop all"), "{e}");
        }
        for id in ["svc", "next", "extra"] {
            assert_eq!(f.sup.status(id).unwrap().state, State::Stopped, "{id}");
        }
        // Never spawned: a start opens the unit's log first.
        assert!(!f._dir.path().join("next.log").exists() && !f._dir.path().join("extra.log").exists());

        // A start asked for after the Stop all, alone or as a new run, is not part of it.
        let s = f.sup.start("next").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let s = f.sup.start_run(f.sup.start("extra")).await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        assert_eq!(f.sup.stop_all().await, Vec::<String>::new());
        assert!(f.sup.all().iter().all(|s| s.state == State::Stopped));
    }

    /// The quit: once the shutdown began nothing starts any more, whoever asks (the
    /// launch start still running, another client's op), so nothing is left behind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_starts_once_the_shutdown_began() {
        let port = free_port();
        let f = fixture(tuning(15_000, 300, 300, 300), &format!("slow:{port}:0"), port, ReadyWait::Service, false);
        assert!(f.sup.shutdown(Duration::from_secs(30)).await.is_empty());
        for r in [f.sup.start("svc").await, f.sup.restart("svc").await, f.sup.start_run(f.sup.start("svc")).await] {
            let e = r.expect_err("a start after the shutdown");
            assert!(e.contains("EnvKit is quitting"), "{e}");
        }
        assert_eq!(f.sup.status("svc").unwrap().state, State::Stopped);
        assert!(!f._dir.path().join("svc.log").exists());
    }

    /// A start that failed is answered as a status (`failed` and why), which callers
    /// that only looked at Ok took for "started". `start_up` / `restart_up` answer it as the
    /// error; so is a start that a Stop ended.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_start_is_an_error_for_a_caller_that_needs_it_up() {
        let f = fixture_with(tuning(300, 300, 300, 300), |_| Arc::new(|| Err("svc has no binary here".to_string())));
        let s = f.sup.start("svc").await.unwrap();
        assert_eq!((s.state, s.reason.as_deref()), (State::Failed, Some("svc has no binary here")));
        assert_eq!(f.sup.start_up("svc").await.unwrap_err(), "svc has no binary here");
        assert_eq!(f.sup.restart_up("svc").await.unwrap_err(), "svc has no binary here");

        let port = free_port();
        let f = fixture(tuning(15_000, 300, 300, 300), &format!("slow:{port}:0"), port, ReadyWait::Service, false);
        let s = f.sup.start_up("svc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let s = f.sup.restart_up("svc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        f.sup.stop("svc").await.unwrap();

        // Stopped while it was starting: not up either.
        let port = free_port();
        let f = fixture(tuning(200, 200, 600_000, 600_000), "silent", port, ReadyWait::Database, false);
        let sup = f.sup.clone();
        let start = tokio::spawn(async move { sup.start_up("svc").await });
        live_pid(&f.sup).await;
        f.sup.stop("svc").await.unwrap();
        let e = tokio::time::timeout(Duration::from_secs(20), start).await.expect("answered").unwrap().unwrap_err();
        assert!(e.contains("stopped"), "{e}");
    }

    #[test]
    fn only_a_running_or_recovering_status_counts_as_started() {
        let with = |state, reason: Option<&str>| ServiceStatus { state, reason: reason.map(str::to_string), ..ServiceStatus::stopped("db") };
        assert!(with(State::Running, None).started().is_ok());
        // A PostgreSQL left recovering after the longest wait: it runs.
        assert!(with(State::Starting, Some("db is still recovering")).started().is_ok());
        assert_eq!(with(State::Failed, Some("db exited while starting (exit code: 1)")).started().unwrap_err(), "db exited while starting (exit code: 1)");
        assert_eq!(with(State::Failed, None).started().unwrap_err(), "db did not start.");
        assert_eq!(with(State::Backoff, Some("db exited with 1")).started().unwrap_err(), "db exited with 1");
        assert_eq!(with(State::Stopped, None).started().unwrap_err(), "db was stopped while it was starting.");
        assert!(with(State::Stopping, None).started().is_err());
    }

    #[test]
    fn waits_are_named_in_seconds_or_minutes() {
        assert_eq!(human_secs(Duration::from_secs(15)), "15s");
        assert_eq!(human_secs(Duration::from_secs(120)), "2 min");
        assert_eq!(human_secs(Duration::from_secs(300)), "5 min");
        assert_eq!(human_secs(Duration::from_secs(90)), "90s");
        let t = Tuning::default();
        assert_eq!((t.ready_timeout.as_secs(), t.dev_ready_timeout.as_secs(), t.db_ready_timeout.as_secs()), (15, 120, 300));
    }
}

/// Real processes: what a service's own process leaves behind, and what a stale pid file names.
#[cfg(test)]
mod group_tests {
    use super::*;

    /// A shell line that starts a long-lived child, stays up ~2 s (long enough to be Running),
    /// then exits with `code`.
    fn leaves_a_child_then_exits(code: i32) -> String {
        if cfg!(windows) {
            format!("start /b ping -n 60 127.0.0.1 >NUL & ping -n 3 127.0.0.1 >NUL & exit {code}")
        } else {
            format!("sleep 60 & sleep 2; exit {code}")
        }
    }

    fn sleeps() -> &'static str {
        if cfg!(windows) {
            "ping -n 60 127.0.0.1 >NUL"
        } else {
            // Two commands: a shell would replace itself with a single one, and the image
            // would no longer be the shell's.
            "sleep 60; exit 0"
        }
    }

    struct Unit {
        _dir: tempfile::TempDir,
        sup: Supervisor,
        platform: Arc<dyn Platform>,
        pid_file: PathBuf,
    }

    fn unit(command: &str, restart: Restart) -> Unit {
        unit_on(command, restart, Arc::from(envkit_platform::current()))
    }

    /// The real platform, with a slow group kill: the reap after an exit takes a while, as it
    /// does on a busy Windows computer.
    struct SlowReap(Arc<dyn Platform>);
    impl Platform for SlowReap {
        fn listeners(&self) -> Result<Vec<envkit_platform::Listener>, envkit_platform::ProbeError> { self.0.listeners() }
        fn port_state(&self, port: u16) -> PortState { self.0.port_state(port) }
        fn port_has_listener(&self, port: u16) -> Result<bool, envkit_platform::ProbeError> { self.0.port_has_listener(port) }
        fn is_alive(&self, pid: u32) -> bool { self.0.is_alive(pid) }
        fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, envkit_platform::ProbeError> { self.0.process_exe(pid) }
        fn exists(&self, pid: u32) -> bool { self.0.exists(pid) }
        fn can_end(&self, pid: u32) -> bool { self.0.can_end(pid) }
        fn all_pids(&self) -> Vec<u32> { self.0.all_pids() }
        fn process_started(&self, pid: u32) -> Option<u64> { self.0.process_started(pid) }
        fn parent(&self, pid: u32) -> Option<u32> { self.0.parent(pid) }
        fn is_self_or_ancestor(&self, pid: u32) -> bool { self.0.is_self_or_ancestor(pid) }
        fn signal(&self, pid: u32, sig: Signal) -> Result<(), envkit_platform::ProbeError> { self.0.signal(pid, sig) }
        fn process_group(&self, pid: u32) -> Option<u32> { self.0.process_group(pid) }
        fn process_argv0(&self, pid: u32) -> Option<PathBuf> { self.0.process_argv0(pid) }
        fn children(&self, pid: u32) -> Vec<u32> { self.0.children(pid) }
        fn signal_group(&self, pgid: u32, sig: Signal) -> Result<(), envkit_platform::ProbeError> {
            std::thread::sleep(Duration::from_millis(300));
            self.0.signal_group(pgid, sig)
        }
        fn adopt(&self, pid: u32) -> Result<(), envkit_platform::ProbeError> { self.0.adopt(pid) }
        fn release(&self, pid: u32) { self.0.release(pid) }
        fn is_ours_to_signal(&self, pid: u32, our_binaries: &[PathBuf]) -> bool { self.0.is_ours_to_signal(pid, our_binaries) }
    }

    fn unit_on(command: &str, restart: Restart, platform: Arc<dyn Platform>) -> Unit {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("proc.pid");
        let (program, args) = crate::base::process::shell_program(command);
        let spec = LaunchSpec {
            web_lan_access: None,
            id: "proc".into(),
            program,
            args,
            env: BTreeMap::new(),
            ready_port: 0,
            ports: vec![],
            stop_signal: Signal::Term,
            stop_timeout: Duration::from_secs(2),
            log_file: dir.path().join("proc.log"),
            pid_file: pid_file.clone(),
            cwd: Some(dir.path().to_path_buf()),
            signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            restart,
            ready_wait: ReadyWait::Service,
        };
        let prepare: Prepare = Arc::new(move || Ok(spec.clone()));
        let (tx, _) = broadcast::channel(64);
        let tuning = Tuning { ready_timeout: Duration::from_secs(5), dev_ready_timeout: Duration::from_secs(5), db_ready_timeout: Duration::from_secs(5), db_quiet_timeout: Duration::from_secs(5), backoff: vec![Duration::from_millis(100)], crash_window: Duration::from_secs(30), max_crashes: 3 };
        let sup = Supervisor::new(vec![("proc".into(), prepare)], platform.clone(), tx, tuning);
        Unit { _dir: dir, sup, platform, pid_file }
    }

    async fn until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The children of a running unit's shell (the long-lived one among them).
    async fn children_of(u: &Unit, pid: u32) -> Vec<u32> {
        let mut kids = vec![];
        until("the shell never started its children", 10, || {
            kids = u.platform.children(pid);
            !kids.is_empty()
        })
        .await;
        kids
    }

    /// The service's own process ended by itself and what it had started stayed: nginx's workers
    /// kept port 80 through every restart, and on Windows the group's job was never closed.
    #[tokio::test]
    async fn what_a_crashed_service_started_is_ended_with_it() {
        let u = unit(&leaves_a_child_then_exits(3), Restart::Never);
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let kids = children_of(&u, s.pid.unwrap()).await;
        until("the unit never ended", 15, || u.sup.status("proc").is_some_and(|s| s.state == State::Stopped)).await;
        assert_eq!(u.sup.status("proc").unwrap().last_exit, Some(3));
        until("a child of the crashed service is still running", 5, || kids.iter().all(|k| !u.platform.is_alive(*k))).await;
    }

    /// A program that ends in its first moment is a failed start: the status has that exit's code, and
    /// a later start that never got as far as the program does not keep it.
    #[tokio::test]
    async fn a_failed_start_has_its_own_exit_code() {
        let u = unit("exit 3", Restart::OnFailure);
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!((s.state, s.last_exit), (State::Failed, Some(3)), "{s:?}");
        let u = unit("exit 0", Restart::OnFailure);
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!((s.state, s.last_exit), (State::Failed, Some(0)), "{s:?}");
        let log = u._dir.path().join("proc.log");
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!((s.state, s.last_exit), (State::Failed, None), "{s:?}");
    }

    /// The exit code and the state change together: while the group of an exited process is
    /// still being reaped, status said `lastExit: 3` with `running` and its pid (the Windows
    /// e2e's "Once" process, under load).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_exit_code_is_never_shown_on_a_running_unit() {
        let u = unit_on(&leaves_a_child_then_exits(3), Restart::Never, Arc::new(SlowReap(Arc::from(envkit_platform::current()))));
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let st = u.sup.status("proc").unwrap();
            if st.last_exit.is_some() {
                assert_eq!((st.state, st.pid), (State::Stopped, None), "{st:?}");
                assert_eq!(st.last_exit, Some(3));
                break;
            }
            assert!(Instant::now() < until, "the unit never ended: {st:?}");
            tokio::task::yield_now().await;
        }
    }

    /// A one-shot site process that ends cleanly and is not restarted may leave something
    /// running on purpose: nothing of it is ended.
    #[tokio::test]
    async fn a_clean_one_shot_exit_ends_nothing() {
        let u = unit(&leaves_a_child_then_exits(0), Restart::Never);
        let s = u.sup.start("proc").await.unwrap();
        assert_eq!(s.state, State::Running, "{s:?}");
        let kids = children_of(&u, s.pid.unwrap()).await;
        until("the unit never ended", 15, || u.sup.status("proc").is_some_and(|s| s.state == State::Stopped)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let left: Vec<u32> = kids.iter().copied().filter(|k| u.platform.is_alive(*k)).collect();
        for k in &left {
            let _ = u.platform.signal(*k, Signal::Kill);
        }
        assert!(!left.is_empty(), "the child it left running was ended");
    }

    /// The pid file holds the pid with its creation time, and is gone after a stop. The pid is
    /// known while the unit is still starting (the port warning must not take it for a stranger).
    #[tokio::test]
    async fn the_pid_file_names_the_process_by_pid_and_creation_time() {
        let u = unit(sleeps(), Restart::Never);
        let sup = u.sup.clone();
        let start = tokio::spawn(async move { sup.start("proc").await });
        let mut while_starting = None;
        until("the unit never started", 10, || {
            let s = u.sup.status("proc").unwrap();
            if s.state == State::Starting && s.pid.is_some() {
                while_starting = s.pid;
            }
            s.state == State::Running
        })
        .await;
        let pid = start.await.unwrap().unwrap().pid.unwrap();
        assert_eq!(while_starting, Some(pid), "the pid was not known while starting");
        let started = u.platform.process_started(pid).expect("a creation time");
        assert_eq!(std::fs::read_to_string(&u.pid_file).unwrap(), format!("{pid} {started}"));
        u.sup.stop("proc").await.unwrap();
        assert!(!u.pid_file.exists());
        assert!(!u.platform.is_alive(pid));
    }

    /// A stale pid file whose number now belongs to the user's own shell (the same
    /// image as a dev server's: cmd.exe / /bin/sh) ended that shell and its whole tree.
    #[tokio::test]
    async fn a_stale_pid_file_ends_only_the_process_it_was_written_for() {
        let u = unit(sleeps(), Restart::Never);
        let (program, args) = crate::base::process::shell_program(sleeps());
        let spawn = || {
            let mut c = std::process::Command::new(&program);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.args(&args[..3]).raw_arg(format!("\"{}\"", args[3]));
            }
            // In its own group, as EnvKit starts a service (and as a terminal's shell is): the
            // leftover's children are ended through that group.
            #[cfg(not(windows))]
            {
                use std::os::unix::process::CommandExt;
                c.args(&args).process_group(0);
            }
            c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
        };

        // The user's terminal: the same image, the pid a dead dev server once had. Named by an
        // earlier build's file (the pid alone), then by a file with another creation time.
        let mut terminal = spawn();
        let tree = |pid: u32| std::iter::once(pid).chain(u.platform.children(pid)).collect::<Vec<u32>>();
        for stale in [terminal.id().to_string(), format!("{} {}", terminal.id(), u.platform.process_started(terminal.id()).unwrap() + 1)] {
            std::fs::write(&u.pid_file, stale).unwrap();
            assert_eq!(u.sup.start("proc").await.unwrap().state, State::Running);
            assert!(tree(terminal.id()).iter().all(|p| u.platform.is_alive(*p)), "a recycled pid was signalled");
            u.sup.stop("proc").await.unwrap();
        }
        assert!(terminal.try_wait().unwrap().is_none(), "the user's shell was ended");

        // The leftover itself (pid and creation time as EnvKit wrote them): ended.
        crate::base::pid_file::write(&*u.platform, &u.pid_file, terminal.id()).unwrap();
        let kids = u.platform.children(terminal.id());
        assert!(!kids.is_empty(), "the leftover has a child");
        assert_eq!(u.sup.start("proc").await.unwrap().state, State::Running);
        let ended = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            terminal.try_wait().is_ok_and(|s| s.is_some())
        });
        let _ = terminal.kill();
        assert!(ended, "the leftover was not ended");
        until("the leftover's child still runs", 5, || kids.iter().all(|k| !u.platform.is_alive(*k))).await;
        u.sup.stop("proc").await.unwrap();
    }

    /// A dev server's leftover is no longer the shell EnvKit started: `sh -c "npm run dev"`
    /// replaces itself with the command, under the same pid and creation time.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_shell_that_became_its_command_is_still_a_leftover() {
        use std::os::unix::process::CommandExt;
        let u = unit("exec sleep 60", Restart::Never);
        let (program, args) = crate::base::process::shell_program("exec sleep 60");
        let mut left = std::process::Command::new(&program).args(&args).process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let image = || u.platform.process_exe(left.id()).ok().flatten();
        until("the shell did not become sleep", 5, || image().is_some_and(|i| !i.to_string_lossy().ends_with("sh"))).await;

        // The user's own program under a recycled pid: another creation time, not touched.
        std::fs::write(&u.pid_file, format!("{} {}", left.id(), u.platform.process_started(left.id()).unwrap() + 1)).unwrap();
        assert_eq!(u.sup.start("proc").await.unwrap().state, State::Running);
        assert!(u.platform.is_alive(left.id()), "a recycled pid was signalled");
        u.sup.stop("proc").await.unwrap();

        crate::base::pid_file::write(&*u.platform, &u.pid_file, left.id()).unwrap();
        assert_eq!(u.sup.start("proc").await.unwrap().state, State::Running);
        let ended = !u.platform.is_alive(left.id());
        let _ = left.kill();
        let _ = left.wait();
        assert!(ended, "the leftover was not ended");
        u.sup.stop("proc").await.unwrap();
    }
}

#[cfg(test)]
mod web_address_tests {
    use super::*;
    use envkit_platform::{Listener, ProbeError, Proto};

    struct Listening(Vec<(&'static str, u16)>);

    impl Platform for Listening {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            Ok(self
                .0
                .iter()
                .map(|(a, port)| {
                    let addr: std::net::IpAddr = a.parse().unwrap();
                    Listener { proto: if addr.is_ipv4() { Proto::Tcp4 } else { Proto::Tcp6 }, addr, port: *port, inode: 0, pids: vec![4242] }
                })
                .collect())
        }
        fn is_alive(&self, _: u32) -> bool {
            true
        }
        fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(None)
        }
        fn all_pids(&self) -> Vec<u32> {
            vec![4242]
        }
        fn children(&self, _: u32) -> Vec<u32> {
            vec![]
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    /// envkit-releases#245 (Windows, LAN access off): "127.0.0.2:80 com.docker.backend.exe"
    /// refused Nginx's start although Nginx binds only 127.0.0.1:80 and [::1]:80.
    #[test]
    fn a_listener_on_another_address_leaves_a_loopback_web_server_free() {
        assert!(only_other_addresses(&Listening(vec![("127.0.0.2", 80), ("127.0.0.2", 443)]), 80));
        assert!(only_other_addresses(&Listening(vec![("192.168.1.20", 80), ("127.0.0.1", 8080)]), 80));
        for held in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
            assert!(!only_other_addresses(&Listening(vec![("127.0.0.2", 80), (held, 80)]), 80), "{held}");
        }
        assert!(!only_other_addresses(&Listening(vec![]), 80), "nothing listed is the normal check's call");
    }
}

#[cfg(test)]
mod stop_command_tests {
    use super::*;

    /// Stopping a broker that needs longer than its stop command may take ended it at once.
    #[tokio::test]
    async fn a_stop_command_still_at_work_counts_as_sent() {
        let tmp = tempfile::tempdir().unwrap();
        let (shell, flag, slow) = if cfg!(windows) { ("cmd.exe", "/c", "ping -n 8 127.0.0.1") } else { ("/bin/sh", "-c", "sleep 8") };
        let spec = |command: &str| LaunchSpec {
            web_lan_access: None,
            id: "broker".into(),
            program: shell.into(),
            args: vec![],
            env: Default::default(),
            ready_port: 0,
            ports: vec![],
            stop_signal: Signal::Term,
            stop_timeout: Duration::from_secs(30),
            log_file: tmp.path().join("log"),
            pid_file: tmp.path().join("pid"),
            cwd: None,
            signal_args: [(Signal::Term.name().to_string(), vec![flag.to_string(), command.to_string()])].into(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
        };
        for (command, sent) in [(slow, true), ("exit 0", true), ("exit 3", false)] {
            let spec = spec(command);
            let answer = send_signal(&*envkit_platform::current(), &spec, 0, Signal::Term).await;
            assert_eq!(was_sent(&answer, &spec), sent, "{command}: {answer:?}");
        }
    }
}
