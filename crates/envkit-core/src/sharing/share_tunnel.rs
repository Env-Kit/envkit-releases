//! The `cloudflared` processes behind active shares (Electron's engine/share/tunnel.ts
//! ShareTunnelManager, and engine/cloudflare.ts for the binary). The processes are ours: the
//! daemon owns their lifetime, restarts one that drops (up to 5 times), heartbeats the broker
//! so a tunnel isn't reaped mid-session, and ends them on Stop and when the daemon exits.
//!
//! Several sites can be shared at once: one tunnel and one supervision state per site. Every
//! state change goes out as a `share.changed` event with the whole list (Electron's
//! envkit:share:changed), so no page polls for it.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use crate::base::paths::DataDir;
use crate::services::supervisor::Event;
use crate::base::sync::Lock;

/// Why a start gave up: it was stopped, or a newer start for the site took its slot.
pub const STOPPED_BEFORE_UP: &str = "The share was stopped before it came up.";
/// Give up restarting after this many failures in a row; the panel then shows the error.
const MAX_RESTARTS: u32 = 5;
const RESTART_DELAY: Duration = Duration::from_secs(3);
/// cloudflared connects within a couple of seconds: a process still alive after this is live.
const SETTLE: Duration = Duration::from_secs(4);
/// How long cloudflared gets to close its edge connections on stop.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(4);

/// Well inside the broker's 4 h default expiry. `ENVKIT_SHARE_HEARTBEAT_MS` shortens it, for
/// the e2e test only.
fn heartbeat_every() -> Duration {
    std::env::var("ENVKIT_SHARE_HEARTBEAT_MS").ok().and_then(|v| v.parse::<u64>().ok()).filter(|ms| *ms >= 100).map(Duration::from_millis).unwrap_or(Duration::from_secs(600))
}

#[derive(Debug, Clone)]
struct St {
    subdomain: String,
    hostname: String,
    url: String,
    status: &'static str,
    expires_at: String,
    error: Option<String>,
    /// Set while stopping, so an exit is not treated as a crash to restart from.
    stopping: bool,
    /// A broker tunnel exists for this share and must be released on stop.
    broker_tunnel: bool,
    restarts: u32,
    /// The time the user chose (durationHours), when it ends before the lease.
    limit_at: Option<String>,
}

/// A one-shot piece of work run after a share's process is gone (Electron's `release` and
/// `onEnded` callbacks).
pub type Job = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

pub struct Active {
    site: String,
    provider: &'static str,
    started_at: String,
    auth: Option<Value>,
    shown: Shown,
    origin_port: u16,
    st: Mutex<St>,
    stop_tx: watch::Sender<bool>,
    /// The supervising task once the process runs; awaited by a stop.
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Removes what the share made outside this process (Your own domain's record and tunnel).
    /// Runs once, after the process is gone, however the share ended; not on daemon exit.
    release: Mutex<Option<Job>>,
    /// The share ended by itself (its process, its time limit): the caller takes its host off
    /// the vhost and hands the Vite hot file back.
    on_ended: Mutex<Option<Job>>,
}

/// What the share was started with, for its state: the warnings of `share_tools::check` and the
/// only email addresses it lets in.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub warnings: Vec<&'static str>,
    pub warning_files: std::collections::BTreeMap<&'static str, String>,
    pub allowed_mail: Vec<String>,
}

impl Active {
    /// What a start says that lost its share: why it was ended, else that it was stopped.
    fn why_stopped(&self) -> String {
        self.st.guard().error.clone().filter(|e| !e.is_empty()).unwrap_or_else(|| STOPPED_BEFORE_UP.to_string())
    }

    fn state(&self) -> Value {
        let st = self.st.guard().clone();
        let mut v = json!({
            "site": self.site, "provider": self.provider, "subdomain": st.subdomain, "hostname": st.hostname, "url": st.url,
            "status": st.status, "startedAt": self.started_at, "expiresAt": st.expires_at, "originPort": self.origin_port,
        });
        if let Some(e) = st.error {
            if e.contains(crate::sharing::share_vite::NEEDS_BUILD) {
                v["errorCode"] = json!("share_needs_build");
            }
            v["error"] = json!(e);
        }
        if let Some(a) = self.auth.as_ref().and_then(crate::sharing::share_auth::credentials) {
            v["auth"] = a;
        }
        // The share's login opens a folder with one of its own; without a login it doesn't.
        let counts = |id: &str| id != "folder_password" || self.auth.is_some();
        v["warnings"] = json!(self.shown.warnings.iter().filter(|id| counts(id)).collect::<Vec<_>>());
        v["warningFiles"] = json!(self.shown.warning_files.iter().filter(|(id, _)| counts(id)).collect::<std::collections::BTreeMap<_, _>>());
        if !self.shown.allowed_mail.is_empty() {
            v["allowedMail"] = json!(self.shown.allowed_mail);
        }
        v
    }
}

#[derive(Default)]
struct Tokens {
    epoch: u64,
    stops: HashMap<String, u64>,
    starts: HashMap<String, u64>,
    /// Starts that haven't come up or failed yet, by site.
    running: HashMap<String, usize>,
}

/// A start in flight: until it is dropped, what an older share of the site leaves is this
/// start's to handle.
pub struct Starting<'a> {
    shares: &'a Shares,
    site: String,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        let mut t = self.shares.tokens.guard();
        if let Some(n) = t.running.get_mut(&self.site) {
            *n -= 1;
            if *n == 0 {
                t.running.remove(&self.site);
            }
        }
    }
}

/// A start's ticket (orchestrator.ts shareStartToken): a Stop, or a newer start for the site,
/// turns it into a rejection at the start's next step.
#[derive(Debug, Clone)]
pub struct StartToken {
    site: String,
    epoch: u64,
    stops: u64,
    start: u64,
}

/// What `start` needs besides the site.
pub struct EnvkitStart {
    pub site: String,
    pub subdomain: String,
    pub local_port: u16,
    pub exe: PathBuf,
    pub auth: Option<Value>,
    pub shown: Shown,
    pub max_lifetime: Option<Duration>,
    /// The share ended by itself (its time, its lease, its tunnel): the hot file goes back.
    pub on_ended: Option<Job>,
}

pub struct Shares {
    data: DataDir,
    events: broadcast::Sender<Event>,
    /// Where the live ephemeral hosts are overlaid on the sites (ConfigStore::get).
    config: Option<Arc<crate::settings::config::ConfigStore>>,
    shares: Mutex<HashMap<String, Arc<Active>>>,
    /// One broker call at a time per subdomain (tunnel.ts brokerTurn): a stop's release is
    /// never undercut by the start that follows it.
    broker_turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    tokens: Mutex<Tokens>,
}

impl Shares {
    pub fn new(data: DataDir, events: broadcast::Sender<Event>, config: Option<Arc<crate::settings::config::ConfigStore>>) -> Self {
        Self { data, events, config, shares: Mutex::default(), broker_turns: Mutex::default(), tokens: Mutex::default() }
    }

    /// ephemeralShareHosts: the hostnames of the tunnels that need a vhost right now, by site:
    /// quick tunnels and Your own domain. EnvKit Share is absent on purpose (its host is
    /// persisted on the site); so is a share stopping or ended (its link is dead).
    pub fn ephemeral_hosts(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for a in self.shares.guard().values() {
            if a.provider == "envkit" {
                continue;
            }
            let st = a.st.guard();
            if st.hostname.is_empty() || st.stopping || st.status == "stopped" || st.status == "expired" {
                continue;
            }
            out.insert(a.site.clone(), st.hostname.clone());
        }
        out
    }

    /// Put the live ephemeral hosts on the sites the next render reads.
    pub fn sync_hosts(&self) {
        if let Some(c) = &self.config {
            c.set_ephemeral_hosts(self.ephemeral_hosts());
        }
    }

    /// Every share, oldest first (states()).
    pub fn states(&self) -> Value {
        let mut list: Vec<Arc<Active>> = self.shares.guard().values().cloned().collect();
        list.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        Value::Array(list.iter().map(|a| a.state()).collect())
    }

    pub fn state(&self, site: &str) -> Option<Value> {
        self.shares.guard().get(site).map(|a| a.state())
    }

    /// The share of `site` is running or coming up (isSharing).
    pub fn is_sharing(&self, site: &str) -> bool {
        self.shares.guard().get(site).is_some_and(|a| {
            let st = a.st.guard();
            !st.stopping && st.status != "stopped" && st.status != "expired"
        })
    }

    pub fn provider_of(&self, site: &str) -> Option<&'static str> {
        self.shares.guard().get(site).map(|a| a.provider)
    }

    /// Tell every window the share picture changed (a resume notice came or went).
    pub fn notify(&self) {
        self.emit();
    }

    fn emit(&self) {
        self.sync_hosts();
        let _ = self.events.send(Event::ShareChanged(self.states()));
    }

    /// runRelease: the share's release, once. Its failure is the provider's to report.
    async fn run_release(&self, a: &Arc<Active>) {
        let job = a.release.guard().take();
        if let Some(job) = job {
            job().await;
        }
    }

    async fn run_on_ended(&self, a: &Arc<Active>) {
        let job = a.on_ended.guard().take();
        if let Some(job) = job {
            job().await;
        }
    }

    pub fn start_token(&self, site: &str) -> StartToken {
        let mut t = self.tokens.guard();
        let start = t.starts.get(site).copied().unwrap_or(0) + 1;
        t.starts.insert(site.to_string(), start);
        StartToken { site: site.to_string(), epoch: t.epoch, stops: t.stops.get(site).copied().unwrap_or(0), start }
    }

    pub fn starting(&self, site: &str) -> Starting<'_> {
        *self.tokens.guard().running.entry(site.to_string()).or_insert(0) += 1;
        Starting { shares: self, site: site.to_string() }
    }

    pub fn is_starting(&self, site: &str) -> bool {
        self.tokens.guard().running.contains_key(site)
    }

    pub fn still_wanted(&self, k: &StartToken) -> Result<(), String> {
        let t = self.tokens.guard();
        if t.epoch != k.epoch || t.stops.get(&k.site).copied().unwrap_or(0) != k.stops || t.starts.get(&k.site).copied() != Some(k.start) {
            return Err(STOPPED_BEFORE_UP.into());
        }
        Ok(())
    }

    /// cancelPendingShareStarts: one site's, or every site's.
    pub fn cancel_pending(&self, site: Option<&str>) {
        let mut t = self.tokens.guard();
        match site {
            Some(s) => *t.stops.entry(s.to_string()).or_insert(0) += 1,
            None => t.epoch += 1,
        }
    }

    fn turn(&self, subdomain: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.broker_turns.guard().entry(subdomain.to_lowercase()).or_default().clone()
    }

    fn owns(&self, a: &Arc<Active>) -> bool {
        self.shares.guard().get(&a.site).is_some_and(|x| Arc::ptr_eq(x, a)) && !a.st.guard().stopping
    }

    fn drop_if_ours(&self, a: &Arc<Active>) {
        let mut m = self.shares.guard();
        if m.get(&a.site).is_some_and(|x| Arc::ptr_eq(x, a)) {
            m.remove(&a.site);
        }
    }

    async fn release_remote(&self, subdomain: &str) {
        let (data, sub) = (self.data.root().to_path_buf(), subdomain.to_string());
        let r = tokio::task::spawn_blocking(move || crate::sharing::share::stop_remote(&data, &sub)).await;
        if let Ok(Err(e)) = r {
            // The broker's reaper cleans up what we fail to release: a warning, not an error.
            tracing::warn!("share: could not release {subdomain} ({e})");
        }
    }

    /// EnvKit Share: ask the broker for a tunnel and run it. Re-sharing a site replaces its
    /// tunnel; other sites are untouched. `still` is the caller's own "still wanted?" check,
    /// run once the broker has answered, right before cloudflared is spawned.
    pub async fn start(self: &Arc<Self>, o: EnvkitStart, still: impl Fn() -> Result<(), String>) -> Result<Value, String> {
        let host = crate::sharing::share::share_hostname(&o.subdomain);
        let (stop_tx, stop_rx) = watch::channel(false);
        let active = Arc::new(Active {
            site: o.site.clone(),
            provider: "envkit",
            started_at: crate::services::installer::iso_now(),
            auth: o.auth.clone(),
            shown: o.shown.clone(),
            origin_port: o.local_port,
            st: Mutex::new(St { subdomain: o.subdomain.clone(), url: format!("https://{host}"), hostname: host, status: "starting", expires_at: String::new(), error: None, stopping: false, broker_tunnel: false, restarts: 0, limit_at: None }),
            stop_tx,
            task: Mutex::new(None),
            release: Mutex::new(None),
            on_ended: Mutex::new(o.on_ended),
        });
        // claimSlot: whatever held the site is stopped first (its release queues its turn).
        let previous = self.shares.guard().insert(o.site.clone(), active.clone());
        if let Some(p) = previous.filter(|p| !Arc::ptr_eq(p, &active)) {
            self.stop_entry(&p, false).await;
        }
        self.emit();

        let turn = self.turn(&o.subdomain);
        let _turn = turn.lock().await;
        if !self.owns(&active) {
            return Err(active.why_stopped());
        }
        let (data, sub, port) = (self.data.root().to_path_buf(), o.subdomain.clone(), o.local_port);
        let result = match tokio::task::spawn_blocking(move || crate::sharing::share::start_remote(&data, &sub, port)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                self.drop_if_ours(&active);
                self.emit();
                return Err(e);
            }
            Err(e) => {
                self.drop_if_ours(&active);
                self.emit();
                return Err(e.to_string());
            }
        };
        {
            let mut st = active.st.guard();
            let text = |k: &str| result.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            st.subdomain = text("subdomain").unwrap_or_else(|| st.subdomain.clone());
            st.hostname = text("hostname").unwrap_or_else(|| st.hostname.clone());
            st.url = text("url").unwrap_or_else(|| st.url.clone());
            st.expires_at = text("expiresAt").unwrap_or_default();
        }
        let token = result.get("token").and_then(Value::as_str).unwrap_or_default().to_string();
        // Stopped, cancelled or replaced while the broker was minting: that stop had nothing
        // to release yet, so this start releases what it got.
        let gone = if !self.owns(&active) { Some(active.why_stopped()) } else { still().err() };
        let spawned = match gone {
            Some(e) => Err(e),
            None => spawn_tunnel(&self.data, &active, &o.exe, &token),
        };
        let child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.release_remote(&o.subdomain).await;
                self.drop_if_ours(&active);
                self.emit();
                return Err(e);
            }
        };
        active.st.guard().broker_tunnel = true;
        drop(_turn);
        let me = self.clone();
        let task = tokio::spawn(supervise(me, active.clone(), o.exe.clone(), token, child, stop_rx));
        *active.task.guard() = Some(task);
        self.arm_heartbeat(&active);
        if let Some(limit) = o.max_lifetime {
            self.arm_time_limit(&active, limit);
        }
        self.emit();
        Ok(active.state())
    }

    fn arm_heartbeat(self: &Arc<Self>, active: &Arc<Active>) {
        let (me, a) = (self.clone(), active.clone());
        let mut stop = active.stop_tx.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(heartbeat_every()) => {}
                    _ = stop.changed() => return,
                }
                if !me.owns(&a) {
                    return;
                }
                if !me.send_heartbeat(&a).await {
                    return;
                }
            }
        });
    }

    /// One heartbeat; false when the share is gone (expired locally).
    async fn send_heartbeat(&self, a: &Arc<Active>) -> bool {
        let status = a.st.guard().status;
        if status == "stopped" || status == "expired" {
            return false;
        }
        if past_expiry_grace(&a.st.guard().expires_at) {
            // Our clock says the lease ran out. The broker keeps the share until its own
            // reaper runs, and until then refuses to release the name (#213): tell it.
            self.retire(a, "expired", None, true).await;
            self.run_on_ended(a).await;
            return false;
        }
        let (data, sub) = (self.data.root().to_path_buf(), a.st.guard().subdomain.clone());
        match tokio::task::spawn_blocking(move || crate::sharing::share::heartbeat(&data, &sub)).await {
            Ok(Ok(r)) => {
                if let Some(exp) = r.get("expiresAt").and_then(Value::as_str) {
                    let mut st = a.st.guard();
                    st.expires_at = earlier(st.limit_at.as_deref(), exp);
                }
                self.emit();
                true
            }
            Ok(Err(f)) if matches!(f.status, 404 | 401 | 403) => {
                // The broker knows the share (or this install) is gone.
                tracing::warn!("share: heartbeat says share is gone ({} {})", f.status, f.code);
                self.retire(a, "expired", None, false).await;
                self.run_on_ended(a).await;
                false
            }
            other => {
                let msg = match other {
                    Ok(Err(f)) => f.message,
                    Err(e) => e.to_string(),
                    Ok(Ok(_)) => String::new(),
                };
                tracing::warn!("share: heartbeat failed ({msg})");
                if past_expiry_grace(&a.st.guard().expires_at) {
                    self.retire(a, "expired", None, true).await;
                    self.run_on_ended(a).await;
                    return false;
                }
                true
            }
        }
    }

    /// Stop the share at the time the user chose.
    fn arm_time_limit(self: &Arc<Self>, active: &Arc<Active>, limit: Duration) {
        {
            let mut st = active.st.guard();
            let at = crate::services::installer::iso_ms(now_ms() + limit.as_millis() as u64);
            st.expires_at = earlier(Some(&at), &st.expires_at);
            st.limit_at = Some(at);
        }
        let (me, a) = (self.clone(), active.clone());
        let mut stop = active.stop_tx.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(limit) => {}
                _ = stop.changed() => return,
            }
            let ended = {
                let st = a.st.guard();
                st.stopping || st.status == "expired" || st.status == "stopped"
            };
            if me.owns(&a) && !ended {
                me.retire(&a, "expired", Some("This share reached the time you chose. Share it again to bring it back.".into()), true).await;
                me.run_on_ended(&a).await;
            }
        });
    }

    /// End a running share into a panel that says why, keeping the entry until it is
    /// dismissed: the process killed, then the broker tunnel released (when it still exists).
    /// An expiry releases it too unless the broker itself said the share is gone
    /// (`broker_still_has_it`): a share the broker still holds blocks releasing its name. The
    /// panel changes first; the broker call runs behind it and its failure is only logged.
    async fn retire(&self, a: &Arc<Active>, status: &'static str, error: Option<String>, broker_still_has_it: bool) {
        let release = {
            let mut st = a.st.guard();
            st.stopping = true;
            let release = ((status != "expired" || broker_still_has_it) && st.broker_tunnel).then(|| st.subdomain.clone());
            st.broker_tunnel = false;
            st.status = status;
            st.error = error;
            release
        };
        let _ = a.stop_tx.send(true);
        self.emit();
        let task = a.task.guard().take();
        if let Some(t) = task {
            let _ = t.await;
        }
        if let Some(sub) = release {
            let turn = self.turn(&sub);
            let _g = turn.lock().await;
            self.release_remote(&sub).await;
        }
        self.run_release(a).await;
        a.st.guard().stopping = false;
    }

    /// The site whose EnvKit Share is up, or coming up, on this subdomain.
    pub fn running_on(&self, subdomain: &str) -> Option<String> {
        self.shares.guard().values().find(|a| a.provider == "envkit" && is_running_on(&a.st.guard(), subdomain)).map(|a| a.site.clone())
    }

    /// releaseShareName: give a reserved subdomain back. Refused, with no broker call, while a
    /// share of ours runs on it. A `name_in_use` answer with no such share is one the broker
    /// still holds after it ended here (expired, or left by a daemon that was killed): it is
    /// stopped and the release tried once more. `Ok(None)`: not a valid name, nothing to do.
    pub async fn release_name(&self, subdomain: &str) -> Result<Option<String>, String> {
        let Some(name) = crate::sharing::share::check_subdomain(subdomain) else { return Ok(None) };
        let in_use = |site: String| format!("\"{name}\" is still in use by the running share of the site \"{site}\". Stop that share first, then release the name.");
        if let Some(site) = self.running_on(&name) {
            return Err(in_use(site));
        }
        // After a stop or an expiry that is still releasing this share at the broker.
        let turn = self.turn(&name);
        let _g = turn.lock().await;
        if let Some(site) = self.running_on(&name) {
            return Err(in_use(site));
        }
        let release = || {
            let (data, sub) = (self.data.root().to_path_buf(), name.clone());
            async move { tokio::task::spawn_blocking(move || crate::sharing::share::release_name_full(&data, &sub)).await.map_err(|e| e.to_string()) }
        };
        match release().await? {
            Ok(()) => return Ok(Some(name)),
            Err(f) if f.code == "name_in_use" => tracing::info!("share: the broker still holds a share on {name}; stopping it before the release"),
            Err(f) => return Err(f.message),
        }
        self.release_remote(&name).await;
        match release().await? {
            Ok(()) => Ok(Some(name)),
            Err(f) if f.code == "name_in_use" => Err(format!(
                "\"{name}\" is still in use by a running share, and the share service could not stop it. Stop the share if it is still running, or try again in a few minutes."
            )),
            Err(f) => Err(f.message),
        }
    }

    /// Stop one site's share and release its remote side. Safe when idle.
    pub async fn stop(&self, site: &str) {
        let a = self.shares.guard().get(site).cloned();
        if let Some(a) = a {
            self.stop_entry(&a, true).await;
        }
    }

    /// stopUnreachableShares' tunnel side (tunnel.ts end()): `judge(site, hostname, origin
    /// port, ended)` says why a share reaches no vhost any more, or None to leave it. A running
    /// share ends into a panel that says why (`keep`, its site still there); one still coming
    /// up, or whose site is gone, is dropped. The state changes now and the teardown (process
    /// killed, broker tunnel released) runs behind it, so a slow broker never holds up a
    /// reload. Each entry is ended as captured here, never looked up again by site: a share
    /// started meanwhile is not the one being ended.
    pub fn end_where(self: &Arc<Self>, judge: impl Fn(&str, &str, u16, bool) -> Option<(String, bool)>) {
        let list: Vec<Arc<Active>> = self.shares.guard().values().cloned().collect();
        let mut changed = false;
        for a in list {
            let (host, ended, stopping) = {
                let st = a.st.guard();
                (st.hostname.clone(), st.status == "stopped" || st.status == "expired", st.stopping)
            };
            if stopping {
                continue;
            }
            let Some((message, keep)) = judge(&a.site, &host, a.origin_port, ended) else { continue };
            let started = a.task.guard().is_some();
            let me = self.clone();
            let retire = keep && started && !ended;
            changed = true;
            {
                // Now, not when the task runs: a start waiting on the broker sees it, and the
                // next apply skips it.
                let mut st = a.st.guard();
                st.stopping = true;
                st.error = Some(message.clone());
                if retire {
                    st.status = "stopped";
                }
            }
            if retire {
                tokio::spawn(async move { me.retire(&a, "stopped", Some(message), false).await });
            } else {
                tokio::spawn(async move { me.stop_entry(&a, true).await });
            }
        }
        if changed {
            self.emit();
        }
    }

    /// Stop every share, one after another (a burst would trip the broker's rate limit).
    pub async fn stop_all(&self) {
        let sites: Vec<String> = self.shares.guard().keys().cloned().collect();
        for s in sites {
            self.stop(&s).await;
        }
    }

    async fn stop_entry(&self, a: &Arc<Active>, remove: bool) {
        // An expired share is already gone remotely; a start still waiting on the broker
        // releases what it gets itself.
        let release = {
            let mut st = a.st.guard();
            let release = (st.status != "expired" && st.broker_tunnel).then(|| st.subdomain.clone());
            st.stopping = true;
            st.broker_tunnel = false;
            release
        };
        let _ = a.stop_tx.send(true);
        // A share being stopped leaves the vhost with the render that follows the stop.
        self.sync_hosts();
        // cloudflared exits before the broker deletes the tunnel: Cloudflare refuses to
        // delete one that still has live connections (error 1022).
        let task = a.task.guard().take();
        if let Some(t) = task {
            let _ = t.await;
        }
        if let Some(sub) = release {
            let turn = self.turn(&sub);
            let _g = turn.lock().await;
            self.release_remote(&sub).await;
        }
        self.run_release(a).await;
        if remove {
            self.drop_if_ours(a);
        }
        self.emit();
    }

    /// Daemon exit: end every tunnel without waiting on the network (the broker's reaper
    /// releases EnvKit Share's remote side). A start still preparing never spawns after this.
    pub async fn shutdown(&self) {
        self.cancel_pending(None);
        let all: Vec<Arc<Active>> = self.shares.guard().drain().map(|(_, a)| a).collect();
        for a in &all {
            a.st.guard().stopping = true;
            let _ = a.stop_tx.send(true);
        }
        for a in &all {
            let task = a.task.guard().take();
            if let Some(t) = task {
                let _ = tokio::time::timeout(SHUTDOWN_GRACE + Duration::from_secs(1), t).await;
            }
        }
        if !all.is_empty() {
            self.emit();
        }
    }

    pub fn sites(&self) -> Vec<String> {
        self.shares.guard().keys().cloned().collect()
    }

    /// A live share without a tunnel, for tests.
    #[cfg(test)]
    pub(crate) fn test_live(&self, site: &str, provider: &'static str, hostname: &str) -> Arc<Active> {
        let st = St { subdomain: String::new(), hostname: hostname.into(), url: format!("https://{hostname}"), status: "live", expires_at: String::new(), error: None, stopping: false, broker_tunnel: false, restarts: 0, limit_at: None };
        let a = Arc::new(Active { site: site.into(), provider, started_at: String::new(), auth: None, shown: Shown::default(), origin_port: 0, st: Mutex::new(st), stop_tx: watch::channel(false).0, task: Mutex::new(tokio::runtime::Handle::try_current().ok().map(|h| h.spawn(async {}))), release: Mutex::new(None), on_ended: Mutex::new(None) });
        self.shares.guard().insert(site.into(), a.clone());
        a
    }

    #[cfg(test)]
    pub(crate) fn test_set_status(&self, site: &str, status: &'static str) {
        if let Some(a) = self.shares.guard().get(site) {
            a.st.guard().status = status;
        }
    }
}

// ── Ephemeral tunnels (tunnel.ts startEphemeral, quick-tunnel.ts) ───────────────────────

/// How long cloudflared gets to print its URL before the start is given up.
pub const QUICK_TUNNEL_URL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long, after the URL, cloudflared gets to connect to Cloudflare's edge (a blocked UDP
/// first has to fall back from QUIC to HTTP/2).
pub const QUICK_TUNNEL_CONNECT_TIMEOUT: Duration = Duration::from_secs(45);
/// Keep this much of an ephemeral tunnel's output for URL parsing and error tails.
const OUTPUT_BUFFER_CHARS: usize = 64 * 1024;

/// The connect wait. `ENVKIT_SHARE_CONNECT_TIMEOUT_MS` shortens it, for the e2e test only (the
/// message still names Electron's 45 seconds).
fn connect_timeout() -> Duration {
    std::env::var("ENVKIT_SHARE_CONNECT_TIMEOUT_MS").ok().and_then(|v| v.parse::<u64>().ok()).filter(|ms| *ms >= 100).map(Duration::from_millis).unwrap_or(QUICK_TUNNEL_CONNECT_TIMEOUT)
}

fn ansi_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::unwrap_used)] // a constant pattern
    RE.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap())
}

fn strip_ansi(s: &str) -> String {
    ansi_re().replace_all(s, "").into_owned()
}

/// outputTail: the last few meaningful lines of a tunnel's output, timestamps and log levels
/// dropped, at most `max_chars` (cut from the front with `…`).
pub fn output_tail(output: &str, lines: usize, max_chars: usize) -> String {
    static PREFIX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::unwrap_used)] // a constant pattern
    let prefix = PREFIX.get_or_init(|| regex::Regex::new(r"^\d{4}-\d{2}-\d{2}T[\d:.]+Z?\s+(?:DBG|INF|WRN|ERR|FTL)\s+").unwrap());
    let text = strip_ansi(output);
    let kept: Vec<String> = text.split('\n').map(|l| prefix.replace(l.trim_end_matches('\r'), "").trim().to_string()).filter(|l| !l.is_empty()).collect();
    let kept = kept[kept.len().saturating_sub(lines)..].join("\n");
    let n = kept.chars().count();
    if n > max_chars {
        format!("…{}", kept.chars().skip(n - max_chars).collect::<String>())
    } else {
        kept
    }
}

fn tail(output: &str) -> String {
    output_tail(output, 6, 700)
}

/// parseQuickTunnelUrl: the quick tunnel's URL once cloudflared printed it. Only a
/// `<label>.trycloudflare.com` origin counts: `api.` / `www.` are Cloudflare's own.
pub fn parse_quick_tunnel_url(output: &str) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::unwrap_used)] // a constant pattern
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)https://([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)\.trycloudflare\.com").unwrap());
    let text = strip_ansi(output);
    for m in re.captures_iter(&text) {
        let (Some(all), Some(label)) = (m.get(0), m.get(1)) else { continue };
        // (?![a-z0-9.-]): the host ends here.
        if text[all.end()..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            continue;
        }
        let label = label.as_str().to_lowercase();
        if label == "api" || label == "www" {
            continue;
        }
        return Some(format!("https://{label}.trycloudflare.com"));
    }
    None
}

/// quickTunnelFailure: Cloudflare refused the quick tunnel (trycloudflare's per-IP 429), or the
/// request never reached it.
pub fn quick_tunnel_failure(output: &str) -> Option<String> {
    let text = strip_ansi(output).to_lowercase();
    static RATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    #[allow(clippy::unwrap_used)] // a constant pattern
    let rate = RATE.get_or_init(|| regex::Regex::new(r#"too many requests|status_code="?429\b|with status 429\b|\berror code:? ?1015\b"#).unwrap());
    if rate.is_match(&text) {
        return Some("Cloudflare is limiting new quick tunnels from this network right now (429 Too Many Requests). Wait a few minutes and share again, or use EnvKit Share.".into());
    }
    if text.contains("failed to request quick tunnel") {
        return Some("Couldn't reach Cloudflare to create the quick tunnel. Check your internet connection and try again.".into());
    }
    None
}

/// quickTunnelConnected: cloudflared registered a connection with Cloudflare's edge.
pub fn quick_tunnel_connected(output: &str) -> bool {
    strip_ansi(output).to_lowercase().contains("registered tunnel connection")
}

/// quickTunnelNotConnectedMessage.
pub fn not_connected_message(output: &str, tail: &str) -> String {
    let seconds = QUICK_TUNNEL_CONNECT_TIMEOUT.as_secs();
    let text = strip_ansi(output).to_lowercase();
    if text.contains("port 7844") || text.contains("hard_fail=true") {
        return format!("Cloudflare handed out a link, but the tunnel couldn't connect from this network within {seconds} seconds: outbound traffic to Cloudflare on port 7844 (UDP and TCP) looks blocked by a firewall, VPN or proxy. Allow it, then share again.");
    }
    let last = if tail.is_empty() { String::new() } else { format!("\nLast output from cloudflared:\n{tail}") };
    format!("Cloudflare handed out a link, but the tunnel didn't connect within {seconds} seconds. Check your internet connection and share again.{last}")
}

/// Shown when a live quick tunnel's process ends. Deliberately NOT restarted: a restart mints a
/// different random hostname, which would silently break the link already sent to someone.
pub const QUICK_TUNNEL_STOPPED_MESSAGE: &str = "The Cloudflare tunnel stopped. Share again for a new link.";
/// cloudflared took the list of email addresses but doesn't say that it checks it.
const MAIL_LIST_IGNORED: &str = "The tunnel client didn't take the email list, so everybody with the link could have opened the site. Nothing was shared.";
/// [`QUICK_TUNNEL_STOPPED_MESSAGE`] for a Your own domain share.
pub const OWN_DOMAIN_TUNNEL_STOPPED_MESSAGE: &str = "The tunnel stopped, so EnvKit took the name off your domain. Share again to bring it back.";

/// writeQuickTunnelConfig: the `--config` every ephemeral tunnel starts with, so a user's
/// `~/.cloudflared/config.yml` can't take it over. Not empty (cloudflared logs an error for an
/// empty file).
pub fn write_quick_tunnel_config(data: &DataDir) -> Result<PathBuf, String> {
    let dir = data.root().join("generated");
    let file = dir.join("cloudflared-quick-tunnel.yml");
    let body = "# Written by EnvKit for its Cloudflare tunnels (Share).\n# Passed as --config so a ~/.cloudflared/config.yml cannot take the tunnel over.\nno-autoupdate: true\n";
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if std::fs::read_to_string(&file).ok().as_deref() != Some(body) {
        std::fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(file)
}

/// The `--config` of a quick tunnel for a list of email addresses (as [`mail_list`] gives them). In
/// a file, not `--allowed-mail=` on the command line: every user of the computer can read that. The
/// file is for this user alone. A client that doesn't know the key makes an open tunnel, and says
/// so: [`EphemeralSpec::url_in`] then shares nothing. The caller removes it after the start.
pub fn write_mail_tunnel_config(data: &DataDir, site: &str, allowed_mail: &[String]) -> Result<PathBuf, String> {
    let file = data.root().join("generated").join(format!("cloudflared-mail-{site}.yml"));
    let list: String = allowed_mail.iter().map(|m| format!("  - {}\n", json!(m))).collect();
    let body = format!("# Written by EnvKit for one Cloudflare quick tunnel (Share).\nno-autoupdate: true\nallowed-mail:\n{list}");
    crate::base::atomic::write_atomic_mode(&file, body.as_bytes(), Some(0o600)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// What one ephemeral tunnel runs (quick-tunnel.ts EphemeralTunnelSpec).
pub struct EphemeralSpec {
    pub provider: &'static str,
    /// For log headers.
    pub label: &'static str,
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// `TUNNEL_TOKEN` for the child (Your own domain): not an argument, since other users on
    /// the machine can read a command line. Every inherited `TUNNEL_*` is removed either way.
    pub run_token: Option<String>,
    /// The URL when it is known up front (Your own domain); else parsed from the output.
    pub fixed_url: Option<String>,
    /// The share is for a list of email addresses: cloudflared has to say that it checks them.
    pub mail_only: bool,
    pub stopped_message: &'static str,
    /// "Your own domain: " keeps cloudflared's output (it can name the domain) recognisable.
    pub message_prefix: &'static str,
}

impl EphemeralSpec {
    /// cloudflareQuickTunnelSpec: the origin is the web server's HTTPS port on loopback with
    /// `--no-tls-verify` (our own CA), and NO `--http-host-header`: the public Host reaches the
    /// vhost unchanged (#54). `--origin-server-name` is the site's local name: an IP origin sends
    /// no SNI, so Apache (2.4.64+) did the handshake on its first vhost (the `_localhost`
    /// certificate) and refused the share vhost (the site's certificate) with 421 Misdirected
    /// Request. With the site's name the handshake lands on the site's own vhost, which carries
    /// the same certificate as its share vhost. The random public host isn't known up front.
    /// `mail_only`: `config` has a list of email addresses ([`write_mail_tunnel_config`]), and
    /// cloudflared lets in only these.
    pub fn quick(exe: PathBuf, config: &Path, local_port: u16, origin_server_name: &str, mail_only: bool) -> Self {
        let mut args: Vec<String> = vec!["tunnel".into(), "--config".into(), config.display().to_string(), "--no-autoupdate".into(), "--url".into(), format!("https://127.0.0.1:{local_port}"), "--no-tls-verify".into()];
        if !origin_server_name.is_empty() {
            args.extend(["--origin-server-name".into(), origin_server_name.to_string()]);
        }
        Self {
            provider: "cloudflare",
            label: "Cloudflare quick tunnel",
            exe,
            args,
            run_token: None,
            fixed_url: None,
            mail_only,
            stopped_message: QUICK_TUNNEL_STOPPED_MESSAGE,
            message_prefix: "",
        }
    }

    /// ownDomainTunnelSpec: the user's named tunnel, its token in the environment.
    pub fn own_domain(exe: PathBuf, config: &Path, url: String, run_token: String) -> Self {
        Self {
            provider: "own-domain",
            label: "your own domain",
            exe,
            args: vec!["tunnel".into(), "--config".into(), config.display().to_string(), "--no-autoupdate".into(), "run".into()],
            run_token: Some(run_token),
            fixed_url: Some(url),
            mail_only: false,
            stopped_message: OWN_DOMAIN_TUNNEL_STOPPED_MESSAGE,
            message_prefix: "Your own domain: ",
        }
    }

    /// The link once cloudflared printed it. A share for a list of addresses takes it only from a
    /// tunnel that says it is protected: anything else would be open to everybody.
    fn url_in(&self, output: &str) -> Option<Result<String, String>> {
        let url = parse_quick_tunnel_url(output)?;
        let protected = strip_ansi(output).to_lowercase().contains("protected quick tunnel has been created");
        Some(if self.mail_only && !protected { Err(MAIL_LIST_IGNORED.into()) } else { Ok(url) })
    }

    fn classify(&self, output: &str) -> Option<String> {
        if self.provider == "cloudflare" {
            quick_tunnel_failure(output)
        } else {
            None
        }
    }

    fn exited_message(&self, how: &str, tail: &str) -> String {
        let last = if tail.is_empty() { String::new() } else { format!("\nLast output from cloudflared:\n{tail}") };
        if self.provider == "cloudflare" {
            format!("cloudflared exited before the quick tunnel came up ({how}).{last}")
        } else {
            format!("Your own domain: cloudflared exited before the tunnel came up ({how}).{last}")
        }
    }

    fn no_url_message(&self, tail: &str) -> String {
        let last = if tail.is_empty() { String::new() } else { format!("\nLast output from cloudflared:\n{tail}") };
        format!("Cloudflare didn't hand out a quick tunnel link within {} seconds. Check your internet connection and share again.{last}", QUICK_TUNNEL_URL_TIMEOUT.as_secs())
    }

    fn not_connected(&self, output: &str, tail: &str) -> String {
        let m = not_connected_message(output, tail);
        if self.provider == "cloudflare" {
            m
        } else {
            format!("Your own domain: {}", m.replacen("Cloudflare handed out a link, but the tunnel", "the tunnel", 1))
        }
    }
}

/// What a start needs besides its spec.
pub struct EphemeralStart {
    pub site: String,
    pub spec: EphemeralSpec,
    pub origin_port: u16,
    /// Present when the share host is password-protected (the vhost enforces it).
    pub auth: Option<Value>,
    pub shown: Shown,
    pub max_lifetime: Option<Duration>,
    pub release: Option<Job>,
    pub on_ended: Option<Job>,
}

#[derive(Default)]
struct WatchState {
    output: String,
    /// Why the start can no longer succeed (exit, refusal, stop), once known.
    failure: Option<String>,
    /// The share is live: an exit is the tunnel ending, not a failed start.
    settled: bool,
}

/// A spawned ephemeral tunnel's output, as something a start can wait on.
struct OutputWatch {
    state: Arc<Mutex<WatchState>>,
    tick: watch::Receiver<u64>,
}

impl OutputWatch {
    /// The first `pick(output)` that is Some; the failure if the process exits or refuses first
    /// (checked first: a dead process's output can still hold what `pick` looks for), or
    /// `on_timeout(tail, output)` after `timeout`.
    async fn until<T>(&mut self, pick: impl Fn(&str) -> Option<T>, timeout: Duration, on_timeout: impl Fn(&str, &str) -> String) -> Result<T, String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            {
                let st = self.state.guard();
                if let Some(f) = &st.failure {
                    return Err(f.clone());
                }
                if let Some(v) = pick(&st.output) {
                    return Ok(v);
                }
            }
            tokio::select! {
                r = self.tick.changed() => {
                    if r.is_err() {
                        // The supervisor is gone: whatever it left is the answer.
                        let st = self.state.guard();
                        return Err(st.failure.clone().unwrap_or_else(|| STOPPED_BEFORE_UP.to_string()));
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let st = self.state.guard();
                    return Err(on_timeout(&tail(&st.output), &st.output));
                }
            }
        }
    }

    fn failure(&self) -> Option<String> {
        self.state.guard().failure.clone()
    }

    /// The share is live: stop buffering. Refused when the process already exited or refused.
    fn settle(&self) -> Result<(), String> {
        let mut st = self.state.guard();
        if let Some(f) = &st.failure {
            return Err(f.clone());
        }
        st.settled = true;
        st.output.clear();
        Ok(())
    }
}

impl Shares {
    /// startEphemeral: run a tunnel whose public URL comes from the process (a quick tunnel) or
    /// is known up front (Your own domain). No broker, no heartbeat and no restart. Live means:
    /// the URL is known, `on_url` made the vhost answer for that concrete host, the process
    /// connected to Cloudflare's edge, and `on_connected` (the DNS record) is done. Any step
    /// failing tears it down (process killed, release run) and the start rejects.
    pub async fn start_ephemeral<U, UF, C, CF>(self: &Arc<Self>, o: EphemeralStart, still: impl Fn() -> Result<(), String>, on_url: U, on_connected: C) -> Result<Value, String>
    where
        U: FnOnce(String) -> UF,
        UF: Future<Output = Result<(), String>>,
        C: FnOnce() -> CF,
        CF: Future<Output = Result<(), String>>,
    {
        let (stop_tx, stop_rx) = watch::channel(false);
        let active = Arc::new(Active {
            site: o.site.clone(),
            provider: o.spec.provider,
            started_at: crate::services::installer::iso_now(),
            auth: o.auth.clone(),
            shown: o.shown.clone(),
            origin_port: o.origin_port,
            st: Mutex::new(St { subdomain: String::new(), hostname: String::new(), url: String::new(), status: "starting", expires_at: String::new(), error: None, stopping: false, broker_tunnel: false, restarts: 0, limit_at: None }),
            stop_tx,
            task: Mutex::new(None),
            release: Mutex::new(o.release),
            on_ended: Mutex::new(o.on_ended),
        });
        let spec = Arc::new(o.spec);
        let result = self.bring_up(&active, spec.clone(), stop_rx, &still, on_url, on_connected).await;
        if let Err(e) = result {
            // The process is killed whether or not we still hold the slot; the slot is cleared
            // only while it is still ours (a newer share may have registered meanwhile).
            active.st.guard().stopping = true;
            let _ = active.stop_tx.send(true);
            let task = active.task.guard().take();
            if let Some(t) = task {
                let _ = t.await;
            }
            self.run_release(&active).await;
            self.drop_if_ours(&active);
            self.emit();
            return Err(e);
        }
        {
            let mut st = active.st.guard();
            st.status = "live";
            st.error = None;
        }
        if let Some(limit) = o.max_lifetime {
            self.arm_time_limit(&active, limit);
        }
        self.emit();
        Ok(active.state())
    }

    async fn bring_up<U, UF, C, CF>(self: &Arc<Self>, active: &Arc<Active>, spec: Arc<EphemeralSpec>, stop_rx: watch::Receiver<bool>, still: &impl Fn() -> Result<(), String>, on_url: U, on_connected: C) -> Result<(), String>
    where
        U: FnOnce(String) -> UF,
        UF: Future<Output = Result<(), String>>,
        C: FnOnce() -> CF,
        CF: Future<Output = Result<(), String>>,
    {
        // claimSlot.
        let previous = self.shares.guard().insert(active.site.clone(), active.clone());
        self.emit();
        if let Some(p) = previous.filter(|p| !Arc::ptr_eq(p, active)) {
            self.stop_entry(&p, false).await;
        }
        if !self.owns(active) {
            return Err(STOPPED_BEFORE_UP.into());
        }
        still()?;
        let mut watch = self.spawn_watched(active, spec.clone(), stop_rx)?;
        let still_ours = |w: &OutputWatch| -> Result<(), String> {
            if !self.owns(active) {
                return Err(active.why_stopped());
            }
            if let Some(f) = w.failure() {
                return Err(f);
            }
            still()
        };
        still_ours(&watch)?;
        let url = match &spec.fixed_url {
            Some(u) => u.clone(),
            None => watch.until(|out| spec.url_in(out), QUICK_TUNNEL_URL_TIMEOUT, |t, _| spec.no_url_message(t)).await??,
        };
        still_ours(&watch)?;
        let host = url.trim_start_matches("https://").trim_start_matches("http://").split(['/', ':']).next().unwrap_or_default().to_lowercase();
        {
            let mut st = active.st.guard();
            st.hostname = host.clone();
            st.url = url;
        }
        self.emit();
        on_url(host).await?;
        still_ours(&watch)?;
        watch.until(|out| quick_tunnel_connected(out).then_some(()), connect_timeout(), |t, out| spec.not_connected(out, t)).await?;
        still_ours(&watch)?;
        on_connected().await?;
        still_ours(&watch)?;
        watch.settle()
    }

    /// spawnWatched: cloudflared with both pipes drained into the site's share.log and, until
    /// the share settles, into a bounded buffer the start reads.
    fn spawn_watched(self: &Arc<Self>, active: &Arc<Active>, spec: Arc<EphemeralSpec>, stop_rx: watch::Receiver<bool>) -> Result<OutputWatch, String> {
        use std::io::Write;
        use tokio::io::AsyncReadExt;
        let log = share_log(&self.data, &active.site);
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let _ = write!(f, "\n--- share via {} ({}) ---\n", spec.label, crate::services::installer::iso_now());
        let log_file = Arc::new(Mutex::new(f));
        let mut cmd = crate::base::process::command(&spec.exe);
        cmd.args(&spec.args);
        // quickTunnelEnv: a leftover TUNNEL_* in the user's environment would turn the tunnel
        // into something else, the same way a config.yml would.
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().to_uppercase().starts_with("TUNNEL_") {
                cmd.env_remove(&k);
            }
        }
        if let Some(t) = &spec.run_token {
            cmd.env("TUNNEL_TOKEN", t);
        }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        crate::base::process::own_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| format!("cloudflared could not start: {e}"))?;
        if let Some(pid) = child.id() {
            let _ = envkit_platform::shared().adopt(pid);
            write_pid(&self.data, &active.site, pid);
        }
        let state: Arc<Mutex<WatchState>> = Arc::default();
        let (tick_tx, tick_rx) = watch::channel(0u64);
        let tick_tx = Arc::new(tick_tx);
        let mut readers = vec![];
        let pipes: Vec<Pin<Box<dyn tokio::io::AsyncRead + Send + Unpin>>> = [
            child.stdout.take().map(|p| Box::pin(p) as Pin<Box<dyn tokio::io::AsyncRead + Send + Unpin>>),
            child.stderr.take().map(|p| Box::pin(p) as Pin<Box<dyn tokio::io::AsyncRead + Send + Unpin>>),
        ]
        .into_iter()
        .flatten()
        .collect();
        for mut pipe in pipes {
            let (state, tick, log, spec) = (state.clone(), tick_tx.clone(), log_file.clone(), spec.clone());
            readers.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                loop {
                    let n = match pipe.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    let _ = log.guard().write_all(&buf[..n]);
                    let mut st = state.guard();
                    if st.settled {
                        continue;
                    }
                    st.output.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let len = st.output.len();
                    if len > OUTPUT_BUFFER_CHARS {
                        let mut cut = len - OUTPUT_BUFFER_CHARS;
                        while !st.output.is_char_boundary(cut) {
                            cut += 1;
                        }
                        st.output.drain(..cut);
                    }
                    if st.failure.is_none() {
                        st.failure = spec.classify(&st.output);
                    }
                    drop(st);
                    tick.send_modify(|t| *t += 1);
                }
            }));
        }
        let task = tokio::spawn(supervise_ephemeral(self.clone(), active.clone(), spec, child, stop_rx, state.clone(), tick_tx, readers));
        *active.task.guard() = Some(task);
        Ok(OutputWatch { state, tick: tick_rx })
    }

    /// onEphemeralExit: a live ephemeral tunnel's process ended on its own.
    async fn on_ephemeral_exit(&self, a: &Arc<Active>, spec: &EphemeralSpec) {
        // The shares map before the share's own lock, the order every other path takes.
        if !self.shares.guard().get(&a.site).is_some_and(|x| Arc::ptr_eq(x, a)) {
            return;
        }
        {
            let mut st = a.st.guard();
            if st.stopping {
                return;
            }
            st.status = "stopped";
            st.error = Some(spec.stopped_message.to_string());
        }
        // warn, never error: an ended quick tunnel is expected and already on screen.
        tracing::warn!("share: {}: {}", a.site, spec.stopped_message);
        let _ = a.stop_tx.send(true);
        self.emit();
        self.run_release(a).await;
        self.run_on_ended(a).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn supervise_ephemeral(mgr: Arc<Shares>, a: Arc<Active>, spec: Arc<EphemeralSpec>, mut child: tokio::process::Child, mut stop: watch::Receiver<bool>, state: Arc<Mutex<WatchState>>, tick: Arc<watch::Sender<u64>>, readers: Vec<tokio::task::JoinHandle<()>>) {
    let pid = child.id();
    let exited = tokio::select! {
        r = child.wait() => Some(r),
        _ = stop.changed() => None,
    };
    if exited.is_none() {
        kill_and_wait(&mut child).await;
    }
    if let Some(pid) = pid {
        drop_pid(&mgr.data, &a.site, pid);
    }
    let Some(r) = exited else {
        let reason = {
            let s = a.st.guard();
            s.error.clone().filter(|_| s.stopping).unwrap_or_else(|| STOPPED_BEFORE_UP.to_string())
        };
        let mut st = state.guard();
        if !st.settled && st.failure.is_none() {
            st.failure = Some(reason);
        }
        drop(st);
        tick.send_modify(|t| *t += 1);
        return;
    };
    // The last output lands before the exit is judged.
    for h in readers {
        let _ = tokio::time::timeout(Duration::from_millis(500), h).await;
    }
    let how = match r {
        Ok(s) => match s.code() {
            Some(c) => format!("exit {c}"),
            None => exit_signal(&s).map(|sig| format!("signal {sig}")).unwrap_or_else(|| "exit unknown".into()),
        },
        Err(e) => format!("exit unknown: {e}"),
    };
    let settled = {
        let mut st = state.guard();
        if !st.settled && st.failure.is_none() {
            let (stopping, why) = {
                let s = a.st.guard();
                (s.stopping, s.error.clone())
            };
            st.failure = Some(if stopping {
                why.unwrap_or_else(|| STOPPED_BEFORE_UP.to_string())
            } else {
                spec.classify(&st.output).unwrap_or_else(|| spec.exited_message(&how, &tail(&st.output)))
            });
        }
        st.settled
    };
    tick.send_modify(|t| *t += 1);
    if settled {
        mgr.on_ephemeral_exit(&a, &spec).await;
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `2026-11-11T10:00:00.000Z` as unix ms (the broker's and our own toISOString form).
fn parse_iso_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r).and_then(|t| t.parse::<i64>().ok());
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let ms = if b.get(19) == Some(&b'.') { s.get(20..23).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0) } else { 0 };
    // days_from_civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(((days * 86400 + hh * 3600 + mm * 60 + ss) * 1000) + ms).ok()
}

/// A share that is up, or coming up, under this subdomain (not one left on the panel after
/// it expired or was stopped).
fn is_running_on(st: &St, subdomain: &str) -> bool {
    st.subdomain.eq_ignore_ascii_case(subdomain) && st.status != "expired" && st.status != "stopped"
}

/// More than one heartbeat interval past the lease: the remote share is gone.
fn past_expiry_grace(expires_at: &str) -> bool {
    parse_iso_ms(expires_at).is_some_and(|exp| now_ms().saturating_sub(exp) > heartbeat_every().as_millis() as u64)
}

/// earlierExpiry: the user's time limit when it comes before the lease.
fn earlier(limit_at: Option<&str>, lease: &str) -> String {
    match limit_at {
        None => lease.to_string(),
        Some(l) if lease.is_empty() || parse_iso_ms(l) < parse_iso_ms(lease) => l.to_string(),
        Some(_) => lease.to_string(),
    }
}

fn share_log(data: &DataDir, site: &str) -> PathBuf {
    data.logs().join("sites").join(site).join("share.log")
}

/// The tunnel's command line and run token: the token goes in `TUNNEL_TOKEN`, never an argument,
/// since other users on the machine can read a command line (as the own-domain path does).
fn tunnel_invocation(token: &str) -> (Vec<&'static str>, (&'static str, String)) {
    (vec!["tunnel", "--no-autoupdate", "run"], ("TUNNEL_TOKEN", token.to_string()))
}

/// spawnTunnel: `cloudflared tunnel --no-autoupdate run` with the run token in `TUNNEL_TOKEN`,
/// output appended to `<logs>/sites/<site>/share.log`. Every inherited `TUNNEL_*` is removed
/// first: a leftover one would turn the tunnel into something else.
fn spawn_tunnel(data: &DataDir, a: &Active, exe: &Path, token: &str) -> Result<tokio::process::Child, String> {
    use std::io::Write;
    let log = share_log(data, &a.site);
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let host = a.st.guard().hostname.clone();
    let _ = write!(f, "\n--- share {host} ({}) ---\n", crate::services::installer::iso_now());
    let err = f.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = crate::base::process::command(exe);
    let (args, (key, value)) = tunnel_invocation(token);
    cmd.args(args);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_uppercase().starts_with("TUNNEL_") {
            cmd.env_remove(&k);
        }
    }
    cmd.env(key, value);
    cmd.stdin(std::process::Stdio::null()).stdout(f).stderr(err).kill_on_drop(true);
    crate::base::process::own_group(&mut cmd);
    let child = cmd.spawn().map_err(|e| format!("cloudflared could not start: {e}"))?;
    if let Some(pid) = child.id() {
        let _ = envkit_platform::shared().adopt(pid);
        write_pid(data, &a.site, pid);
    }
    Ok(child)
}

/// `<data>/run/share-<site>.pid`: the site's tunnel, so the next launch finds it when this
/// daemon is killed (`end_leftovers`).
fn write_pid(data: &DataDir, site: &str, pid: u32) {
    let file = data.run().join(format!("share-{site}.pid"));
    if let Err(e) = crate::base::pid_file::write(&*envkit_platform::shared(), &file, pid) {
        tracing::warn!("share: {}: {e}", file.display());
    }
}

/// The tunnel `pid` ended, so its file goes. A file naming another pid stays: the site was
/// shared again meanwhile.
fn drop_pid(data: &DataDir, site: &str, pid: u32) {
    let file = data.run().join(format!("share-{site}.pid"));
    if crate::base::pid_file::read_pid(&file) == Some(pid) {
        let _ = std::fs::remove_file(file);
    }
}

/// The tunnels a killed daemon left. On Linux and macOS they go on without it: the public link
/// still opened the site while the app listed no share. Called at launch before anything can
/// share again; each is told to end here, and the future waits for them. (On Windows they end
/// with the daemon.)
pub fn end_leftovers(data: &DataDir) -> impl std::future::Future<Output = ()> + Send + 'static {
    let platform = envkit_platform::shared();
    let images: Vec<PathBuf> = clients(data).collect();
    let files = std::fs::read_dir(data.run()).into_iter().flatten().flatten().filter(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        name.starts_with("share-") && name.ends_with(".pid")
    });
    let mut left = vec![];
    for f in files {
        let text = std::fs::read_to_string(f.path()).unwrap_or_default();
        let _ = std::fs::remove_file(f.path());
        // Only the process EnvKit started: same pid, same creation time, a tunnel client.
        if let Some(pid) = crate::base::pid_file::leftover(&*platform, &text, &images) {
            tracing::warn!(pid, "share: ending a tunnel an earlier run left open");
            let _ = platform.signal(pid, envkit_platform::Signal::Term);
            left.push((pid, text));
        }
    }
    async move {
        let until = tokio::time::Instant::now() + SHUTDOWN_GRACE;
        for (pid, text) in left {
            while platform.is_alive(pid) && tokio::time::Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if crate::base::pid_file::leftover(&*platform, &text, &images).is_some() {
                let _ = platform.signal_group(pid, envkit_platform::Signal::Kill);
            }
        }
    }
}

/// SIGTERM, then the grace window, then a kill: never blocks longer than that.
async fn kill_and_wait(child: &mut tokio::process::Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGTERM);
        }
    }
    #[cfg(windows)]
    {
        let _ = child.start_kill();
    }
    if tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

/// Runs one share's process: live after the settle window, restarted when it drops (5 times
/// in a row at most, 3 s apart), killed when the share stops.
async fn supervise(mgr: Arc<Shares>, a: Arc<Active>, exe: PathBuf, token: String, first: tokio::process::Child, mut stop: watch::Receiver<bool>) {
    let mut child = first;
    loop {
        // Asked now: a child that has ended has no pid any more.
        let pid = child.id();
        let settle = tokio::time::sleep(SETTLE);
        tokio::pin!(settle);
        let mut settled = false;
        let exited = loop {
            tokio::select! {
                _ = &mut settle, if !settled => {
                    settled = true;
                    let mut st = a.st.guard();
                    if !st.stopping {
                        st.status = "live";
                        st.error = None;
                        // A restart that proves itself clears the strike count.
                        st.restarts = 0;
                        drop(st);
                        mgr.emit();
                    }
                }
                r = child.wait() => break Some(r),
                _ = stop.changed() => break None,
            }
        };
        if exited.is_none() {
            kill_and_wait(&mut child).await;
        }
        if let Some(pid) = pid {
            drop_pid(&mgr.data, &a.site, pid);
        }
        let Some(r) = exited else { return };
        if a.st.guard().stopping || *stop.borrow() {
            return;
        }
        let how = match r {
            Ok(s) => match s.code() {
                Some(c) => format!("exit {c}"),
                None => exit_signal(&s).map(|sig| format!("signal {sig}")).unwrap_or_else(|| "exit unknown".into()),
            },
            Err(e) => format!("exit unknown: {e}"),
        };
        let reason = format!("The tunnel process stopped ({how}).");
        let gave_up = {
            let mut st = a.st.guard();
            let gave_up = st.restarts >= MAX_RESTARTS;
            if gave_up {
                st.status = "stopped";
                st.error = Some(format!("{reason} Restarted {MAX_RESTARTS} times without success — giving up."));
                tracing::warn!("share: {}", st.error.clone().unwrap_or_default());
            } else {
                st.restarts += 1;
                st.status = "reconnecting";
                st.error = Some(reason);
            }
            gave_up
        };
        if gave_up {
            mgr.emit();
            mgr.run_on_ended(&a).await;
            return;
        }
        mgr.emit();
        tokio::select! {
            _ = tokio::time::sleep(RESTART_DELAY) => {}
            _ = stop.changed() => return,
        }
        if a.st.guard().stopping {
            return;
        }
        match spawn_tunnel(&mgr.data, &a, &exe, &token) {
            Ok(c) => child = c,
            Err(e) => {
                {
                    let mut st = a.st.guard();
                    st.status = "stopped";
                    st.error = Some(e);
                }
                mgr.emit();
                mgr.run_on_ended(&a).await;
                return;
            }
        }
    }
}

#[cfg(unix)]
fn exit_signal(s: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    s.signal().map(|n| nix::sys::signal::Signal::try_from(n).map(|sig| sig.as_str().to_string()).unwrap_or_else(|_| n.to_string()))
}

#[cfg(windows)]
fn exit_signal(_: &std::process::ExitStatus) -> Option<String> {
    None
}

// ── The cloudflared binary (engine/cloudflare.ts) ────────────────────────────────────────

/// PINNED on purpose: `releases/latest` moves under us. Bump it with a re-mirror.
const CLOUDFLARED_VERSION: &str = "2026.12.2";
/// The first release whose quick tunnels take `allowed-mail` and check it.
const MAIL_SINCE: (u32, u32, u32) = (2026, 9, 3);

/// What a share needs from the tunnel client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Need {
    /// Any version will do: nobody downloads a new client because EnvKit pins a newer one.
    Any,
    /// One that lets in only certain email addresses.
    AllowedMail,
}

fn asset_suffix() -> String {
    let arm = std::env::consts::ARCH == "aarch64";
    match std::env::consts::OS {
        "windows" => "windows-amd64.exe".into(),
        "macos" => format!("darwin-{}.tgz", if arm { "arm64" } else { "amd64" }),
        _ => format!("linux-{}", if arm { "arm64" } else { "amd64" }),
    }
}

/// sha256 of each asset of that version, by [`asset_suffix`] (the mirror's copies are the
/// upstream files). Bumped with the version.
const CLOUDFLARED_SHA256: &[(&str, &str)] = &[
    ("windows-amd64.exe", "6957105acaf646bd45a85f651057bde93738a7124dc41d6324f8abfe530a7264"),
    ("darwin-arm64.tgz", "9a01239dc2fbdb1af4b7ea7230db612069ae2e6a2ca4466ee70e18b04b7156e3"),
    ("darwin-amd64.tgz", "f64432dc7b116f78f70853900cc2bb2fd8bc2d9b38acd704b23dcdce2cacfa97"),
    ("linux-amd64", "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2"),
    ("linux-arm64", "4dcab96c353485a9b7f3919c2762f2875560553469460c821a696b6f16e2d947"),
];

fn cloudflared_sha256(suffix: &str) -> Option<&'static str> {
    CLOUDFLARED_SHA256.iter().find(|(s, _)| *s == suffix).map(|(_, h)| *h)
}

/// The mirror first (self-host policy), the pinned upstream release as the fallback.
fn download_urls() -> [String; 2] {
    let s = asset_suffix();
    [
        format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/cloudflared-{CLOUDFLARED_VERSION}-{s}"),
        format!("https://github.com/cloudflare/cloudflared/releases/download/{CLOUDFLARED_VERSION}/cloudflared-{s}"),
    ]
}

/// `<data>/tools/cloudflared/cloudflared(.exe)`.
pub fn cloudflared_exe(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("cloudflared").join(if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" })
}

/// The pinned client beside an older one: a running share holds the old file open.
fn pinned_exe(data: &DataDir) -> PathBuf {
    cloudflared_exe(data).with_file_name(format!("cloudflared-{CLOUDFLARED_VERSION}{}", std::env::consts::EXE_SUFFIX))
}

/// A process of that name is a tunnel client: `cloudflared` or `cloudflared-<version>`.
pub fn is_client(process: &str) -> bool {
    process.trim_end_matches(".exe").strip_prefix("cloudflared").is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// resolveCloudflaredExe: the ones EnvKit downloaded, then one on PATH.
fn clients(data: &DataDir) -> impl Iterator<Item = PathBuf> {
    let own = [cloudflared_exe(data), pinned_exe(data)].into_iter().filter(|p| p.is_file());
    own.chain(std::iter::once_with(|| crate::api::mcp_setup::on_path(if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" })).flatten())
}

/// The version in `cloudflared --version`'s answer: `cloudflared version 2026.12.2 (built …)`.
fn client_version(answer: &str) -> Option<(u32, u32, u32)> {
    let mut n = answer.trim().strip_prefix("cloudflared version ")?.split_whitespace().next()?.split('.').map(|p| p.parse::<u32>().ok());
    match (n.next()??, n.next()??, n.next()??, n.next()) {
        (y, m, p, None) => Some((y, m, p)),
        _ => None,
    }
}

/// The client can limit a share to email addresses. One that doesn't say its version can't.
fn takes_mail_list(exe: &Path) -> bool {
    let mut cmd = crate::base::process::std_command(exe);
    cmd.arg("--version");
    let answer = crate::base::process::output_within(cmd, Duration::from_secs(5)).ok().filter(|o| o.status.success());
    answer.and_then(|o| client_version(&String::from_utf8_lossy(&o.stdout))).is_some_and(|v| v >= MAIL_SINCE)
}

/// ensureCloudflaredInstalled: download only when there is none that does what the share needs.
pub fn ensure_cloudflared(data: &DataDir, need: Need) -> Result<PathBuf, String> {
    static INSTALL: Mutex<()> = Mutex::new(());
    let there = || clients(data).find(|exe| need == Need::Any || takes_mail_list(exe));
    if let Some(p) = there() {
        return Ok(p);
    }
    // Two shares that start at once download it once.
    let _g = INSTALL.guard();
    if let Some(p) = there() {
        return Ok(p);
    }
    let exe = if need == Need::Any { cloudflared_exe(data) } else { pinned_exe(data) };
    match download_client(&exe) {
        Ok(()) => Ok(exe),
        Err(e) => {
            tracing::warn!("cloudflared: download failed ({e})");
            Err(e)
        }
    }
}

/// Downloads the pinned client to `exe`. Only the file with the pinned checksum becomes a program
/// EnvKit runs.
fn download_client(exe: &Path) -> Result<(), String> {
    let dir = exe.parent().ok_or("no folder for the tunnel client")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let suffix = asset_suffix();
    let sha = cloudflared_sha256(&suffix).ok_or_else(|| format!("no checksum for cloudflared-{suffix}"))?;
    let art = crate::services::installer::pinned_or_seam("cloudflared", CLOUDFLARED_VERSION, sha, &download_urls(), "ENVKIT_CLOUDFLARED_URL", "ENVKIT_CLOUDFLARED_SHA256")?;
    let download = dir.join("cloudflared.download");
    let placed = crate::services::installer::download_verified(&art, &crate::services::installer::HttpFetch, &download).and_then(|()| {
        if suffix.ends_with(".tgz") {
            unpack_client(&download, exe)
        } else {
            put_client(&download, exe)
        }
    });
    let _ = std::fs::remove_file(&download);
    placed
}

fn put_client(file: &Path, exe: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    std::fs::rename(file, exe).map_err(|e| format!("{}: {e}", exe.display()))
}

/// The `.tgz` holds a file named `cloudflared`, like the client a running share may use: it is
/// unpacked in a folder of its own and only then takes its place.
fn unpack_client(tgz: &Path, exe: &Path) -> Result<(), String> {
    let dir = exe.with_file_name(format!("cloudflared.unpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let r = std::fs::File::open(tgz)
        .and_then(|f| tar::Archive::new(flate2::read::GzDecoder::new(f)).unpack(&dir))
        .map_err(|e| e.to_string())
        .and_then(|()| put_client(&dir.join("cloudflared"), exe));
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// How many addresses a list takes. (cloudflared itself takes 100.)
const MAIL_MAX: usize = 50;

/// The email addresses a share lets in: `a@b.co`, or `*@b.co` for a whole company. Lower case,
/// each once. What passes here passes cloudflared's own check, which ends the tunnel otherwise.
pub fn mail_list(list: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for raw in list {
        let mail = raw.trim().to_lowercase();
        if !is_mail(&mail) {
            return Err(format!("This is not an email address: {raw}"));
        }
        if !out.contains(&mail) {
            out.push(mail);
        }
    }
    if out.len() > MAIL_MAX {
        return Err(format!("The list takes up to {MAIL_MAX} email addresses."));
    }
    Ok(out)
}

fn is_mail(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else { return false };
    let label = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    // A `*` anywhere else would look like a wildcard and be none.
    let named = || name.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'+/=?^_`{|}~-".contains(&b)));
    text.len() <= 254 && (name == "*" || named()) && domain.contains('.') && domain.split('.').all(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cloudflared_asset_is_pinned() {
        // Each build EnvKit can ask for (asset_suffix) has its checksum, so none is run unchecked.
        for suffix in ["windows-amd64.exe", "darwin-arm64.tgz", "darwin-amd64.tgz", "linux-amd64", "linux-arm64"] {
            let sha = cloudflared_sha256(suffix).unwrap_or_else(|| panic!("{suffix} has no checksum"));
            assert!(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{suffix}: {sha}");
        }
        assert!(cloudflared_sha256(&asset_suffix()).is_some());
        assert_eq!(cloudflared_sha256("freebsd-amd64"), None);
        assert!(download_urls().iter().all(|u| u.starts_with("https://") && u.contains(CLOUDFLARED_VERSION)));
    }

    #[test]
    fn the_email_list_reaches_the_quick_tunnel_only() {
        // Another user of this computer can read a command line: the addresses are in a file.
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path());
        let file = write_mail_tunnel_config(&data, "shop", &["a@b.co".into(), "*@c.co".into()]).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("allowed-mail:\n  - \"a@b.co\"\n  - \"*@c.co\"\n"));
        assert!(!std::fs::read_to_string(write_quick_tunnel_config(&data).unwrap()).unwrap().contains("allowed-mail"));
        let spec = EphemeralSpec::quick("cloudflared".into(), &file, 8443, "shop.test", true);
        assert!(spec.mail_only && spec.args.contains(&file.display().to_string()) && !spec.args.iter().any(|a| a.contains("b.co") || a.contains("allowed-mail")), "{:?}", spec.args);
        assert!(!EphemeralSpec::own_domain("cloudflared".into(), Path::new("qt.yml"), "https://demo.example.com".into(), "t".into()).mail_only);
        assert_eq!(mail_list(&["Sara@Example.com".into(), " sara@example.com".into(), "*@b.co".into(), "o'neil+x@mail.b-c.co".into()]).unwrap(), ["sara@example.com", "*@b.co", "o'neil+x@mail.b-c.co"]);
        for bad in ["sara", "a@b", "a b@c.co", "a@b.co,x", "", "*", "*b.co", "s*@b.co", "a@@b.co", "a@b..co", "a@-b.co", ".a@b.co", "a@b.co/x", "sara <a@b.co>", "a@\u{4e2d}.co", "*@", "\"a@b.co\""] {
            assert_eq!(mail_list(&[bad.into()]).unwrap_err(), format!("This is not an email address: {bad}"));
        }
        let many = |n: usize| (0..n).map(|i| format!("a{i}@b.co")).collect::<Vec<_>>();
        assert_eq!((mail_list(&many(50)).unwrap().len(), mail_list(&[]).unwrap().len()), (50, 0));
        assert_eq!(mail_list(&many(51)).unwrap_err(), "The list takes up to 50 email addresses.");
    }

    /// The lines cloudflared 2026.12.2 prints for a quick tunnel, with and without a list.
    #[test]
    fn a_link_counts_only_from_a_tunnel_that_checks_the_email_list() {
        let quick = |mail_only: bool| EphemeralSpec::quick("cloudflared".into(), Path::new("qt.yml"), 8443, "", mail_only);
        let (open, listed) = (quick(false), quick(true));
        let said = |what: &str| format!("2026-12-24T10:00:00Z INF |  Your {what} has been created! Visit it at (it may take some time to be reachable):  |\n2026-12-24T10:00:00Z INF |  https://a-b.trycloudflare.com  |\n");
        let url = Some(Ok("https://a-b.trycloudflare.com".to_string()));
        assert_eq!((open.url_in(&said("quick Tunnel")), listed.url_in(&said("protected quick Tunnel"))), (url.clone(), url));
        assert_eq!(listed.url_in(&said("quick Tunnel")), Some(Err(MAIL_LIST_IGNORED.to_string())));
        assert_eq!(listed.url_in("INF Requesting new quick Tunnel on trycloudflare.com..."), None);
        assert!(quick_tunnel_failure("quick tunnel provisioning failed with status 429").is_some_and(|m| m.contains("429 Too Many Requests")));
    }

    #[test]
    fn a_tunnel_client_that_does_not_say_its_version_takes_no_email_list() {
        assert_eq!(client_version("cloudflared version 2026.12.2 (built 2026-12-17T05:15 UTC)\n"), Some((2026, 12, 2)));
        assert!(client_version("cloudflared version 2026.10.0 (built x)").is_some_and(|v| v >= MAIL_SINCE), "numbers, not text");
        assert!(client_version("cloudflared version 2026.9.2 (built x)").is_some_and(|v| v < MAIL_SINCE));
        for unknown in ["", "cloudflared version DEV (built unknown)", "cloudflared version 2026.12", "2026.12.2", "cloudflared version 2026.12.2.1"] {
            assert_eq!(client_version(unknown), None, "{unknown}");
        }
        let t = tempfile::tempdir().unwrap();
        assert!(!takes_mail_list(&t.path().join("nothing-here")));
        let broken = t.path().join(if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" });
        std::fs::write(&broken, "not a program").unwrap();
        assert!(!takes_mail_list(&broken));
    }

    #[test]
    fn a_new_tunnel_client_never_replaces_the_old_file() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path());
        let (old, new) = (cloudflared_exe(&data), pinned_exe(&data));
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "old client").unwrap();
        assert_eq!(new.file_name().unwrap().to_string_lossy(), format!("cloudflared-2026.12.2{}", std::env::consts::EXE_SUFFIX));
        let tgz = t.path().join("c.tgz");
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&tgz).unwrap(), Default::default()));
        let mut head = tar::Header::new_gnu();
        head.set_size(10);
        head.set_mode(0o644);
        tar.append_data(&mut head, "cloudflared", &b"new client"[..]).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        unpack_client(&tgz, &new).unwrap();
        assert_eq!((std::fs::read_to_string(&old).unwrap().as_str(), std::fs::read_to_string(&new).unwrap().as_str()), ("old client", "new client"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&new).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(std::fs::read_dir(old.parent().unwrap()).unwrap().count(), 2, "the unpack folder is gone");
        assert!([&old, &new].iter().all(|p| is_client(&p.file_name().unwrap().to_string_lossy())) && !is_client("cloudflaredx"));
        // The old one still carries every share without a list; without it, the new one does.
        assert_eq!(ensure_cloudflared(&data, Need::Any), Ok(old.clone()));
        std::fs::remove_file(&old).unwrap();
        assert_eq!(ensure_cloudflared(&data, Need::Any), Ok(new));
    }

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:01.500Z"), Some(1500));
        assert_eq!(parse_iso_ms("2026-11-11T10:00:00.000Z"), Some(1_794_391_200_000));
        assert_eq!(crate::services::installer::iso_ms(1_794_391_200_000), "2026-11-11T10:00:00.000Z");
        assert_eq!(parse_iso_ms(""), None);
        assert_eq!(earlier(None, "2026-11-11T10:00:00.000Z"), "2026-11-11T10:00:00.000Z");
        assert_eq!(earlier(Some("2026-11-11T09:00:00.000Z"), "2026-11-11T10:00:00.000Z"), "2026-11-11T09:00:00.000Z");
        assert_eq!(earlier(Some("2026-11-11T11:00:00.000Z"), "2026-11-11T10:00:00.000Z"), "2026-11-11T10:00:00.000Z");
        assert_eq!(earlier(Some("2026-11-11T11:00:00.000Z"), ""), "2026-11-11T11:00:00.000Z");
        assert!(!past_expiry_grace(""));
        assert!(past_expiry_grace("2000-01-01T00:00:00.000Z"));
    }

    /// Whatever ends an EnvKit Share by itself tells the caller, who hands the Vite hot file back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_share_whose_lease_or_tunnel_ends_says_so() {
        let t = tempfile::tempdir().unwrap();
        let s = Arc::new(Shares::new(DataDir::new(t.path()), broadcast::channel(4).0, None));
        let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let job = || -> Option<Job> {
            let told = told.clone();
            Some(Box::new(move || Box::pin(async move { let _ = told.fetch_add(1, std::sync::atomic::Ordering::SeqCst); })))
        };
        let told = || told.load(std::sync::atomic::Ordering::SeqCst);
        let a = s.test_live("shop", "envkit", "shop-demo.envkit.net");
        *a.on_ended.guard() = job();
        a.st.guard().expires_at = "2000-01-01T00:00:00.000Z".into();
        assert!(!s.send_heartbeat(&a).await);
        assert_eq!((a.st.guard().status, told()), ("expired", 1));
        // cloudflared ended and can't be started again.
        let a = s.test_live("shop", "envkit", "shop-demo.envkit.net");
        *a.on_ended.guard() = job();
        let ended = tokio::process::Command::new(std::env::current_exe().unwrap()).arg("--list").stdout(std::process::Stdio::null()).spawn().unwrap();
        let (pid, file) = (ended.id().unwrap(), s.data.run().join("share-shop.pid"));
        write_pid(&s.data, "shop", pid);
        assert_eq!(crate::base::pid_file::read_pid(&file), Some(pid));
        supervise(s.clone(), a.clone(), t.path().join("no-such-program"), String::new(), ended, a.stop_tx.subscribe()).await;
        assert_eq!((a.st.guard().status, told()), ("stopped", 2));
        // Its pid file goes with it; one a newer share of the site wrote stays.
        assert!(!file.exists());
        write_pid(&s.data, "shop", pid);
        drop_pid(&s.data, "shop", pid + 1);
        assert!(file.exists());
        // The time the user chose. Until then nothing happens, and a share stopped before it
        // isn't told again.
        let a = s.test_live("shop", "envkit", "shop-demo.envkit.net");
        *a.on_ended.guard() = job();
        s.arm_time_limit(&a, Duration::from_millis(400));
        assert_eq!((a.st.guard().status, told()), ("live", 2));
        for _ in 0..200 {
            if told() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!((a.st.guard().status, told()), ("expired", 3));
        assert_eq!(a.st.guard().error.as_deref(), Some("This share reached the time you chose. Share it again to bring it back."));
        let a = s.test_live("shop", "envkit", "shop-demo.envkit.net");
        *a.on_ended.guard() = job();
        s.arm_time_limit(&a, Duration::from_millis(200));
        let _ = a.stop_tx.send(true);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(told(), 3);
    }

    /// #213: a name counts as in use only by a share that is up or coming up, never by a
    /// panel left after an expiry or a stop, and only for EnvKit Share.
    #[test]
    fn running_on_ignores_ended_shares() {
        let (tx, _) = broadcast::channel(4);
        let s = Shares::new(DataDir::new(std::env::temp_dir()), tx, None);
        let entry = |site: &str, provider: &'static str, sub: &str, status: &'static str| {
            let (stop_tx, _) = watch::channel(false);
            let st = St { subdomain: sub.into(), hostname: String::new(), url: String::new(), status, expires_at: String::new(), error: None, stopping: false, broker_tunnel: false, restarts: 0, limit_at: None };
            let a = Active { site: site.into(), provider, started_at: String::new(), auth: None, shown: Shown::default(), origin_port: 0, st: Mutex::new(st), stop_tx, task: Mutex::new(None), release: Mutex::new(None), on_ended: Mutex::new(None) };
            s.shares.guard().insert(site.into(), Arc::new(a));
        };
        entry("blog", "envkit", "blog-demo", "live");
        entry("shop", "envkit", "shop-demo", "expired");
        entry("wp", "envkit", "wp-demo", "stopped");
        entry("api", "envkit", "api-demo", "starting");
        entry("own", "own-domain", "own-demo", "live");
        assert_eq!(s.running_on("blog-demo").as_deref(), Some("blog"));
        assert_eq!(s.running_on("Blog-Demo").as_deref(), Some("blog"));
        assert_eq!(s.running_on("api-demo").as_deref(), Some("api"));
        assert_eq!(s.running_on("shop-demo"), None);
        assert_eq!(s.running_on("wp-demo"), None);
        assert_eq!(s.running_on("own-demo"), None);
        assert_eq!(s.running_on("nobody"), None);
    }

    /// A name that can't be one is no broker call and no error, as before; a name whose share
    /// runs here is refused before anything is asked of the broker (no broker is configured
    /// in this test, so reaching it would fail with another message).
    #[tokio::test]
    async fn release_name_is_refused_for_a_running_share() {
        let (tx, _) = broadcast::channel(4);
        let s = Shares::new(DataDir::new(std::env::temp_dir()), tx, None);
        assert_eq!(s.release_name("x").await, Ok(None));
        let (stop_tx, _) = watch::channel(false);
        let st = St { subdomain: "blog-demo".into(), hostname: String::new(), url: String::new(), status: "live", expires_at: String::new(), error: None, stopping: false, broker_tunnel: true, restarts: 0, limit_at: None };
        let a = Active { site: "blog".into(), provider: "envkit", started_at: String::new(), auth: None, shown: Shown::default(), origin_port: 0, st: Mutex::new(st), stop_tx, task: Mutex::new(None), release: Mutex::new(None), on_ended: Mutex::new(None) };
        s.shares.guard().insert("blog".into(), Arc::new(a));
        assert_eq!(
            s.release_name("blog-demo.envkit.net").await.unwrap_err(),
            "\"blog-demo\" is still in use by the running share of the site \"blog\". Stop that share first, then release the name."
        );
    }

    /// Apache and a quick share: the page the shared link showed was
    /// "Misdirected Request. The client needs a new connection for this request as the requested
    /// host name does not match the Server Name Indication (SNI) in use for this connection."
    /// The quick tunnel must send the site's local name as SNI, so the handshake lands on a vhost
    /// with the share vhost's certificate; the Host still passes through unchanged (#54).
    #[test]
    fn quick_tunnel_sends_the_site_name_as_sni() {
        let spec = EphemeralSpec::quick(PathBuf::from("cloudflared"), Path::new("qt.yml"), 8443, "shop.test", false);
        assert_eq!(spec.args, vec!["tunnel", "--config", "qt.yml", "--no-autoupdate", "--url", "https://127.0.0.1:8443", "--no-tls-verify", "--origin-server-name", "shop.test"]);
        assert!(!spec.args.iter().any(|a| a.contains("http-host-header")), "{:?}", spec.args);
        let none = EphemeralSpec::quick(PathBuf::from("cloudflared"), Path::new("qt.yml"), 8443, "", false);
        assert!(!none.args.iter().any(|a| a == "--origin-server-name"), "{:?}", none.args);
    }

    /// The run token is a secret: other users can read a command line, so it travels in the
    /// environment (as the own-domain tunnel's does), never in the arguments.
    #[test]
    fn the_run_token_is_not_an_argument() {
        let (args, (key, value)) = tunnel_invocation("tok-secret-1");
        assert_eq!(args, vec!["tunnel", "--no-autoupdate", "run"]);
        assert!(!args.iter().any(|a| a.contains("tok-secret-1") || *a == "--token"));
        assert_eq!((key, value.as_str()), ("TUNNEL_TOKEN", "tok-secret-1"));
    }

    #[test]
    fn start_tokens() {
        let (tx, _) = broadcast::channel(4);
        let s = Shares::new(DataDir::new(std::env::temp_dir()), tx, None);
        let a = s.start_token("blog");
        assert!(s.still_wanted(&a).is_ok());
        let b = s.start_token("blog");
        assert_eq!(s.still_wanted(&a).unwrap_err(), STOPPED_BEFORE_UP, "a newer start overtakes");
        s.cancel_pending(Some("blog"));
        assert!(s.still_wanted(&b).is_err());
        let c = s.start_token("shop");
        s.cancel_pending(None);
        assert!(s.still_wanted(&c).is_err());
    }
}
