//! Vite on a shared site. While Vite runs, `public/hot` holds its address on this computer and
//! `@vite` prints links to it, which a visitor can't open. For as long as the site is shared the
//! file is parked beside itself (`public/hot.envkit-local`), so everybody gets the built files;
//! when the share ends, in any way, it goes back if Vite still answers. Only a site that allows it
//! (`share_allow` has "vite") sends its visitors to the dev server through the share.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::settings::config::Site;
use crate::engine::{blocking, Engine};
use crate::base::sync::Lock;

/// How long the end of a share waits for Vite's address to answer. A closed port on Windows is
/// refused after two seconds, not at once. (A busy test machine gets longer.)
const PROBE: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 4 });

/// How the start of `share_needs_build`'s message reads (share_local gives the error its code).
pub const NEEDS_BUILD: &str = "Vite is running, but its files are not public. Build them first: ";

/// What a share did with the site's Vite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entered {
    NoVite,
    /// Visitors get the built files; Vite's address waits in the parked file.
    Parked,
    /// The site allows Vite: `public/hot` holds the share's address, and the share block has to be
    /// rendered again to forward to the dev server.
    Pointed,
}

/// Why a site can't be shared as it is now. Nothing was changed on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    NeedsBuild { command: String },
    Io(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NeedsBuild { command } => write!(f, "{NEEDS_BUILD}{command}"),
            Refused::Io(e) => f.write_str(e),
        }
    }
}

/// The site lets its visitors reach Vite (`share_allow` has "vite").
pub fn allowed(site: &Site) -> bool {
    site.share_allow.iter().any(|id| id == "vite")
}

/// The `public` folders whose `hot` file the site's pages can print: the root's, and for a Laravel
/// app that lies elsewhere (`core/`) its own and the served one. Like share_apps, this goes by the
/// folder and not by the framework setting.
pub(crate) fn publics(site: &Site) -> Vec<PathBuf> {
    let served = site.served_dir();
    let app = if site.framework() == "laravel" { site.app_dir() } else { crate::sites::framework::laravel_app_base(&site.root, Some(&served)) };
    let mut out = vec![site.root.join("public")];
    if app != site.root {
        out.extend([app.join("public"), served]);
        let mut seen = HashSet::new();
        out.retain(|d| seen.insert(d.clone()));
    }
    out
}

/// The Vite dev server the site's share block forwards to, as (`127.0.0.1:5173`, https); None
/// unless allowed.
pub fn for_share_block(site: &Site) -> Option<(String, bool)> {
    let (origin, port) = allowed(site).then(|| publics(site).iter().find_map(|p| crate::sharing::share::vite_dev_server(p))).flatten()?;
    Some((format!("{}:{port}", loopback(host_of(&origin), port)), origin.starts_with("https://")))
}

/// The loopback address Vite listens on. By default that is only the one `localhost` means to
/// Node, `::1` on many machines, and its hot file says so. For a name, the one that answers.
fn loopback(host: &str, port: u16) -> &'static str {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
    let up = |ip: std::net::IpAddr| crate::base::loopback::connect(SocketAddr::new(ip, port), Duration::from_millis(200)).is_ok();
    let v6 = match host {
        "::1" => true,
        _ if host.parse::<std::net::IpAddr>().is_ok() => false,
        _ => !up(Ipv4Addr::LOCALHOST.into()) && up(Ipv6Addr::LOCALHOST.into()),
    };
    if v6 { "[::1]" } else { "127.0.0.1" }
}

fn hot_file(public: &Path) -> PathBuf {
    public.join("hot")
}

/// Beside the hot file, where 1.0.15 and older look for it too: whichever version starts next
/// finds the address of a share that ended without its end.
pub(crate) const PARKED: &str = crate::base::identity::IDENTITY.parked_hot;

fn parked_file(public: &Path) -> PathBuf {
    public.join(PARKED)
}

/// The site has a hot file now, or a parked one, by the official EnvKit or by EnvKit Dev. All are
/// for this computer only: they hold the address of its dev server.
pub(crate) fn has_hot_file(site: &Site) -> bool {
    use crate::base::identity::{DEV_IDENTITY, OFFICIAL_IDENTITY};
    publics(site).iter().any(|p| ["hot", OFFICIAL_IDENTITY.parked_hot, DEV_IDENTITY.parked_hot].iter().any(|name| p.join(name).is_file()))
}

/// Before the parked file is made: a line in the repository's own ignore list on this computer
/// (never the project's .gitignore), or `git add -A` during the share takes it along. Best effort:
/// the share doesn't depend on it.
fn hide_from_git(public: &Path) {
    let Some(list) = crate::sites::git::local_exclude(public) else { return };
    if let Err(e) = list.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string()).and_then(|()| crate::sites::git::add_ignore_rule(&list, PARKED)) {
        tracing::warn!("share: couldn't keep {PARKED} out of git: {e}");
    }
}

/// Vite runs, or ran when the site was shared: one of the two files is there.
fn has_vite(public: &Path) -> bool {
    hot_file(public).is_file() || parked_file(public).is_file()
}

/// When the files of a `public` folder were built last (unix ms): the newest Vite manifest in it. A
/// manifest counts only with an entry that names a built `file`; a web app's `manifest.json`
/// has none.
pub fn built_at(public: &Path) -> Option<i64> {
    let built = |manifest: PathBuf| -> Option<i64> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&manifest).ok()?).ok()?;
        v.as_object()?.values().any(|e| e.get("file").is_some_and(serde_json::Value::is_string)).then_some(())?;
        let at = std::fs::metadata(&manifest).ok()?.modified().ok()?;
        i64::try_from(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
    };
    let dirs = std::fs::read_dir(public).ok()?;
    dirs.flatten().flat_map(|d| [d.path().join("manifest.json"), d.path().join(".vite").join("manifest.json")]).filter_map(built).max()
}

/// Where the site's files are built: the site's folder, or its app's (`core/`), the first one
/// whose package.json has the build script.
pub fn build_dir(site: &Site) -> Option<PathBuf> {
    let script = crate::sites::prod_serve::build_script(site);
    let mut dirs = vec![site.root.clone()];
    dirs.extend(publics(site).iter().filter_map(|p| p.parent()).map(Path::to_path_buf));
    dirs.into_iter().find(|d| crate::sites::prod_serve::has_script(d, &script))
}

/// The command that builds the site's files (`Engine::build_site` runs it); None without a build
/// script.
pub fn build_command(site: &Site) -> Option<String> {
    let dir = build_dir(site)?;
    Some(format!("{} run {}", crate::sites::site_scripts::detect_package_manager(&dir), crate::sites::prod_serve::build_script(site)))
}

/// A share of the site would show pages without their styles and scripts: Vite runs, visitors may
/// not use it, and there are no built files.
pub fn needs_build(site: &Site) -> Option<Refused> {
    if allowed(site) || !publics(site).iter().any(|p| has_vite(p) && built_at(p).is_none()) {
        return None;
    }
    Some(Refused::NeedsBuild { command: build_command(site).unwrap_or_else(|| "npm run build".into()) })
}

/// The site's Vite for the Share dialog; None without one. `dev_server`: visitors get the site's
/// own dev server, which writes no `public/hot` but can need Vite's addresses (`/@fs/`) too.
pub fn state(site: &Site, dev_server: bool) -> Option<crate::sharing::share_tools::ViteState> {
    let publics = publics(site);
    let running = dev_server || publics.iter().any(|p| has_vite(p));
    running.then(|| crate::sharing::share_tools::ViteState { running, built_at: publics.iter().filter_map(|p| built_at(p)).max(), build_command: build_command(site) })
}

/// Held over every change of the two files: more than one watch can be on a folder (two sites, or
/// a share that replaces one), and one must not move what another is just writing.
static FILES: Mutex<()> = Mutex::new(());

/// `f` until it works, for up to 2 s (as atomic.rs renames): another program can have a file open
/// for a moment.
fn patient<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 0..40 {
        match f() {
            Ok(v) => return Ok(v),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    f()
}

/// What `public/hot` says now.
enum Hot {
    Gone,
    /// Vite's address on this computer, or a file Vite is just writing.
    Local,
    /// An address without a port of its own: a share's, or one the user made public.
    Public(String),
}

fn read_hot(public: &Path) -> std::io::Result<Hot> {
    let file = hot_file(public);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) || file.is_dir() => return Ok(Hot::Gone),
        Err(e) => return Err(e),
    };
    Ok(match crate::sharing::share::hot_origin(&text) {
        Some((origin, 443 | 80)) => Hot::Public(host_of(&origin).to_lowercase()),
        _ => Hot::Local,
    })
}

/// The host of `http://host:port`, an IPv6 one without its brackets.
fn host_of(origin: &str) -> &str {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((v6, _)) => v6,
        None => rest.rsplit_once(':').map_or(rest, |(h, _)| h),
    }
}

/// Readies the site's Vite for a share on `host`. `own_hosts`: the names EnvKit made for shares on
/// the user's own domains; with the two share domains they tell an address an old share left
/// behind from one the user wrote.
pub fn enter(site: &Site, host: &str, own_hosts: &HashSet<String>) -> Result<Entered, Refused> {
    // Judged for every folder before the first one changes.
    if let Some(r) = needs_build(site) {
        return Err(r);
    }
    let mut out = Entered::NoVite;
    let publics = publics(site);
    for (i, public) in publics.iter().enumerate() {
        let entered = {
            let _files = FILES.guard();
            enter_public(public, allowed(site), host, own_hosts)
        };
        match entered {
            Ok(Entered::NoVite) => {}
            Ok(e) => out = if out == Entered::Pointed { out } else { e },
            Err(e) => {
                for done in &publics[..i] {
                    let _ = put_back(done, true);
                }
                return Err(e);
            }
        }
    }
    Ok(out)
}

fn enter_public(public: &Path, allow: bool, host: &str, own_hosts: &HashSet<String>) -> Result<Entered, Refused> {
    let (hot, parked) = (hot_file(public), parked_file(public));
    let io = |e: std::io::Error| Refused::Io(format!("EnvKit couldn't change {} ({e}). Check that no other program holds the file, then share again.", hot.display()));
    let now = patient(|| read_hot(public)).map_err(io)?;
    let has_parked = parked.is_file();
    if matches!(now, Hot::Gone) && !has_parked {
        return Ok(Entered::NoVite);
    }
    hide_from_git(public);
    let ours = |h: &str| h.ends_with(".trycloudflare.com") || crate::sharing::share::is_reserved_share_host(h) || own_hosts.contains(h);
    if !allow {
        match now {
            Hot::Gone => {}
            Hot::Public(h) if ours(&h) => patient(|| std::fs::remove_file(&hot)).map_err(io)?,
            // Vite's own address, or a public one the user wrote. Newer than what is parked.
            Hot::Local | Hot::Public(_) => patient(|| std::fs::rename(&hot, &parked)).map_err(io)?,
        }
        return Ok(Entered::Parked);
    }
    match now {
        Hot::Gone => {
            patient(|| std::fs::rename(&parked, &hot)).map_err(io)?;
            return enter_public(public, allow, host, own_hosts);
        }
        // Visitors reach an address the user made public themselves, and what is parked is older
        // than it. An old share's address is dead.
        Hot::Public(h) if !has_parked || !(ours(&h) || h.eq_ignore_ascii_case(host)) => {
            let dead = if ours(&h) { &hot } else { &parked };
            if dead.is_file() {
                patient(|| std::fs::remove_file(dead)).map_err(io)?;
            }
            return Ok(Entered::NoVite);
        }
        _ => {}
    }
    let pointed = patient(|| {
        if crate::sharing::share::point_vite_hot_at_share(public, host) || matches!(read_hot(public)?, Hot::Public(h) if h.eq_ignore_ascii_case(host)) {
            return Ok(());
        }
        Err(std::io::Error::other("not written"))
    });
    pointed.map_err(io)?;
    Ok(Entered::Pointed)
}

/// Whether the dev server at `origin` answers. Only an address that refuses, by its name and on
/// both loopback addresses, is a Vite that stopped: anything else (time is up, a name that
/// doesn't resolve now) counts as running, so the developer's file is kept.
async fn answers(origin: &str, port: u16) -> bool {
    let host = host_of(origin).to_string();
    let mut tries = tokio::task::JoinSet::new();
    for (host, here) in [(host, false), ("127.0.0.1".into(), true), ("::1".into(), true)] {
        tries.spawn(async move {
            match tokio::net::TcpStream::connect((host.as_str(), port)).await.and_then(crate::base::loopback::not_itself) {
                Ok(_) => true,
                // This computer without IPv6 has no ::1, which is no Vite either.
                Err(e) => !here && !matches!(host.as_str(), "0.0.0.0" | "::" | "::1") && e.kind() != std::io::ErrorKind::ConnectionRefused,
            }
        });
    }
    let any = async {
        while let Some(r) = tries.join_next().await {
            if r.unwrap_or(true) {
                return true;
            }
        }
        false
    };
    tokio::time::timeout(PROBE, any).await.unwrap_or(true)
}

/// Whether the parked address goes back to `public/hot`; None without a parked file.
async fn vite_still_runs(public: &Path) -> Option<bool> {
    let root = public.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let text = match std::fs::read_to_string(parked_file(&root)) {
            Ok(t) => t,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return None,
            // There, but held for a moment: no address to ask, so it goes back.
            Err(_) => String::new(),
        };
        // Vite started again during the share and wrote a new address: nothing to ask.
        Some((text, matches!(read_hot(&root), Ok(Hot::Local))))
    });
    let (text, newer) = read.await.ok()??;
    match crate::sharing::share::hot_origin(&text) {
        Some((origin, port)) if !newer => Some(answers(&origin, port).await),
        _ => Some(true),
    }
}

/// Ends the parking: Vite's address back in `public/hot`, or both files gone when it stopped. An
/// address Vite wrote meanwhile wins. True when `public/hot` changed; an error keeps the parked
/// file for a later try.
fn put_back(public: &Path, runs: bool) -> std::io::Result<bool> {
    let (hot, parked) = (hot_file(public), parked_file(public));
    let _files = FILES.guard();
    if !parked.exists() {
        return Ok(false);
    }
    patient(|| match (read_hot(public)?, runs) {
        (Hot::Local, _) => std::fs::remove_file(&parked).map(|()| false),
        (_, true) => std::fs::rename(&parked, &hot).map(|()| true),
        (Hot::Gone, false) => std::fs::remove_file(&parked).map(|()| false),
        (Hot::Public(_), false) => std::fs::remove_file(&hot).and_then(|()| std::fs::remove_file(&parked)).map(|()| true),
    })
}

/// How long a Vite that started during the share gets to be a mistake (it ends again, or a build
/// is just finishing) before a share without built files ends.
const NO_BUILD_WAIT: Duration = Duration::from_secs(2);

/// When a file that another program held at the end of the share is tried once more.
const PUT_BACK_AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// What a watch does when Vite writes `public/hot` during the share.
struct Keeper {
    site: String,
    public: PathBuf,
    host: String,
    allow: bool,
    /// Off before the share's end puts the file back. A late event finds it off.
    on: Mutex<bool>,
    /// The port the share block forwards to.
    port: Mutex<Option<u16>>,
    /// A look at a Vite without built files is on its way.
    unbuilt: AtomicBool,
    engine: Weak<Engine>,
    runtime: Option<tokio::runtime::Handle>,
}

impl Keeper {
    fn off(&self) {
        *self.on.guard() = false;
    }

    /// Vite (re)started: its new address is parked like the first, or, where visitors may use
    /// Vite, answered by the share again. Without built files it is neither: parked, every page of
    /// the site would be an error, for the developer too, since both read the one `public/hot`. So
    /// the file stays the developer's, and the share ends as a new one would be refused.
    fn look(self: &Arc<Self>) {
        let on = self.on.guard();
        for _ in 0..3 {
            let files = FILES.guard();
            match read_hot(&self.public) {
                Ok(Hot::Local) if !*on => return,
                Ok(Hot::Local) if self.allow => {
                    // An empty file has no address yet: the write that follows comes here too.
                    let Some((_, port)) = crate::sharing::share::read_origin(&hot_file(&self.public)) else { return };
                    hide_from_git(&self.public);
                    if crate::sharing::share::point_vite_hot_at_share(&self.public, &self.host) {
                        return self.forward_to(port);
                    }
                }
                Ok(Hot::Local) if built_at(&self.public).is_none() => return self.end_unbuilt(),
                Ok(Hot::Local) => {
                    hide_from_git(&self.public);
                    if std::fs::rename(hot_file(&self.public), parked_file(&self.public)).is_ok() {
                        tracing::info!("share: Vite started in {}; visitors keep the built files", self.public.display());
                        return;
                    }
                }
                Ok(_) => return,
                Err(_) => {}
            }
            drop(files);
            // Another program has the file open for a moment.
            std::thread::sleep(Duration::from_millis(50));
        }
        tracing::warn!("share: couldn't take Vite's address out of {}", hot_file(&self.public).display());
    }

    fn forward_to(&self, port: u16) {
        if self.port.guard().replace(port) == Some(port) {
            return;
        }
        let (Some(engine), Some(runtime)) = (self.engine.upgrade(), &self.runtime) else { return };
        runtime.spawn(async move {
            if let Err(e) = Box::pin(engine.apply_all()).await {
                tracing::warn!("share: Vite's new port isn't forwarded yet: {e}");
            }
        });
    }

    fn end_unbuilt(self: &Arc<Self>) {
        let Some(runtime) = &self.runtime else { return };
        if self.unbuilt.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(NO_BUILD_WAIT).await;
            me.unbuilt.store(false, Ordering::SeqCst);
            let still = blocking(|| *me.on.guard() && matches!(read_hot(&me.public), Ok(Hot::Local)));
            if !still {
                return;
            }
            if blocking(|| built_at(&me.public)).is_some() {
                return blocking(|| me.look());
            }
            if let Some(engine) = me.engine.upgrade() {
                crate::sharing::share_local::end_without_build(&engine, &me.site).await;
            }
        });
    }
}

struct Watch {
    keeper: Arc<Keeper>,
    /// None while the data folder is moved, and without a `public` folder.
    watcher: Option<notify::RecommendedWatcher>,
}

impl Watch {
    fn new(keeper: Arc<Keeper>) -> Watch {
        let (k, public) = (keeper.clone(), keeper.public.clone());
        if !public.is_dir() {
            return Watch { keeper, watcher: None };
        }
        let made = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let about_hot = match &res {
                Ok(ev) => !matches!(ev.kind, notify::EventKind::Access(_)) && (ev.paths.is_empty() || ev.paths.iter().any(|p| p.file_name().is_some_and(|n| n == "hot"))),
                // Events were lost.
                Err(_) => true,
            };
            if about_hot {
                k.look();
            }
        })
        .and_then(|mut w| notify::Watcher::watch(&mut w, &public, notify::RecursiveMode::NonRecursive).map(|()| w));
        let watcher = made.map_err(|e| tracing::warn!("share: {} isn't watched, so a Vite started during the share isn't noticed: {e}", public.display())).ok();
        Watch { keeper, watcher }
    }
}

/// The watches on the `public` folders of shared sites, by site name.
#[derive(Default)]
pub struct Watches(Mutex<State>);

/// A shared site as it was when its share readied Vite, and one watch per folder.
struct Shared {
    site: Site,
    watches: Vec<Watch>,
}

#[derive(Default)]
struct State {
    by_site: HashMap<String, Shared>,
    /// The data folder is being moved: an open watch would keep its folder in place.
    paused: bool,
}

/// The same folder, also when two sites write it differently.
fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

impl Engine {
    /// `enter`, then a watch on each `public/`: a Vite that starts during the share is handled like
    /// one that ran before it.
    pub(crate) fn vite_enter(&self, site: &Site, host: &str) -> Result<Entered, Refused> {
        blocking(|| {
            let own = crate::sharing::share::own_domain_known_hosts(self.data.root());
            let mut watches = self.share_watches.0.guard();
            let entered = enter(site, host, &own)?;
            let engine = self.parker_engine().map(|e| Arc::downgrade(&e)).unwrap_or_default();
            let runtime = tokio::runtime::Handle::try_current().ok();
            let watch = |public: PathBuf| {
                let port = Mutex::new(crate::sharing::share::vite_dev_server(&public).map(|(_, port)| port));
                let keeper = Arc::new(Keeper { site: site.name.clone(), public, host: host.to_string(), allow: allowed(site), on: Mutex::new(true), port, unbuilt: AtomicBool::new(false), engine: engine.clone(), runtime: runtime.clone() });
                let watch = if watches.paused { Watch { keeper, watcher: None } } else { Watch::new(keeper) };
                // What Vite wrote before the watch was up.
                watch.keeper.look();
                watch
            };
            let shared = Shared { site: site.clone(), watches: publics(site).into_iter().map(watch).collect() };
            if let Some(old) = watches.by_site.insert(site.name.clone(), shared) {
                old.watches.iter().for_each(|w| w.keeper.off());
            }
            Ok(entered)
        })
    }

    /// Looks at the site's Vite now: what the watches saw while the share was still starting.
    pub(crate) fn vite_look(&self, site: &str) {
        blocking(|| {
            let keepers: Vec<Arc<Keeper>> = self.share_watches.0.guard().by_site.get(site).map(|s| s.watches.iter().map(|w| w.keeper.clone()).collect()).unwrap_or_default();
            keepers.iter().for_each(|k| k.look());
        });
    }

    /// The sites' shares are over: the watch goes first, then every `public/hot` back to its Vite,
    /// all sites at once. A site shared again meanwhile keeps what the new share set up. True when
    /// a file changed.
    pub(crate) async fn vite_leave(&self, sites: &[Site]) -> bool {
        let dropped: Vec<Shared> = {
            let mut watches = self.share_watches.0.guard();
            sites.iter().filter_map(|s| watches.by_site.remove(&s.name)).inspect(|s| s.watches.iter().for_each(|w| w.keeper.off())).collect()
        };
        let mut folders: Vec<PathBuf> = dropped.iter().flat_map(|s| s.watches.iter().map(|w| w.keeper.public.clone())).collect();
        drop(dropped);
        folders.extend(blocking(|| sites.iter().flat_map(publics).collect::<Vec<_>>()));
        self.vite_hand_back(folders).await
    }

    /// `public/hot` back to its Vite for every one of the sites that isn't shared.
    pub(crate) async fn vite_heal(&self, sites: &[Site]) -> bool {
        self.vite_hand_back(blocking(|| sites.iter().flat_map(publics).collect())).await
    }

    /// `hand_back_now`; a file that another program holds gets one more try, some seconds later.
    async fn vite_hand_back(&self, folders: Vec<PathBuf>) -> bool {
        let (changed, held) = self.hand_back_now(folders).await;
        if let (false, Some(engine)) = (held.is_empty(), self.parker_engine().map(|e| Arc::downgrade(&e))) {
            tokio::spawn(async move {
                tokio::time::sleep(PUT_BACK_AGAIN).await;
                if let Some(engine) = engine.upgrade() {
                    engine.hand_back_now(held).await;
                }
            });
        }
        changed
    }

    /// Each folder back to its Vite, unless a share still has it: a second site can have the same
    /// folder. Whether a file changed, and the folders with a file that another program holds.
    async fn hand_back_now(&self, mut folders: Vec<PathBuf>) -> (bool, Vec<PathBuf>) {
        let mut seen = HashSet::new();
        folders.retain(|f| seen.insert(f.clone()));
        let mut probes = tokio::task::JoinSet::new();
        for public in folders {
            probes.spawn(async move { (vite_still_runs(&public).await, public) });
        }
        let (mut changed, mut held) = (false, vec![]);
        while let Some(done) = probes.join_next().await {
            let Ok((Some(runs), public)) = done else { continue };
            blocking(|| {
                let watches = self.share_watches.0.guard();
                if let Some(other) = watches.by_site.values().flat_map(|s| &s.watches).find(|w| same_dir(&w.keeper.public, &public)) {
                    // The folder's own state may still be the ended share's.
                    let own = crate::sharing::share::own_domain_known_hosts(self.data.root());
                    let _files = FILES.guard();
                    if let Err(e) = enter_public(&public, other.keeper.allow, &other.keeper.host, &own) {
                        tracing::warn!("share: {}: {e}", other.keeper.site);
                    }
                    return;
                }
                match put_back(&public, runs) {
                    Ok(c) => changed |= c,
                    Err(e) => {
                        // Kept: the next launch tries again too.
                        tracing::warn!("share: Vite's address stays in {}: {e}", parked_file(&public).display());
                        held.push(public);
                    }
                }
            });
        }
        (changed, held)
    }

    /// A shared site moves from one project folder to another: the new one is readied first, then
    /// the old one gets its Vite back. Without a share there is nothing to do.
    pub(crate) async fn vite_follow(&self, from: &Site, to: &Site) {
        let host = self.vite_host(&from.name);
        if !self.shares.is_sharing(&from.name) || host.is_empty() {
            return;
        }
        if let Err(e) = self.vite_enter(to, &host) {
            // Checked before the change started; it changed since.
            tracing::warn!("share: {} is no longer shared: {e}", from.name);
            self.vite_leave(std::slice::from_ref(from)).await;
            crate::sharing::share_local::resume::forget(self.data.root(), Some(&from.name));
            self.shares.stop(&from.name).await;
            return;
        }
        self.vite_heal(std::slice::from_ref(from)).await;
    }

    pub(crate) fn vite_host(&self, site: &str) -> String {
        self.shares.state(site).and_then(|s| s["hostname"].as_str().map(str::to_string)).unwrap_or_default()
    }

    /// The watched sites `gone` says yes to, as they were when their share began.
    pub(crate) fn vite_watched(&self, gone: impl Fn(&str) -> bool) -> Vec<Site> {
        let watches = self.share_watches.0.guard();
        watches.by_site.iter().filter(|(name, _)| gone(name)).map(|(_, s)| s.site.clone()).collect()
    }

    /// Before a data-folder move: no watch stays open. What is parked moves along with its folder
    /// and goes back at the next launch.
    pub(crate) fn vite_pause(&self) {
        let closed: Vec<notify::RecommendedWatcher> = {
            let mut watches = self.share_watches.0.guard();
            watches.paused = true;
            watches.by_site.values_mut().flat_map(|s| s.watches.iter_mut().filter_map(|w| w.watcher.take())).collect()
        };
        drop(closed);
    }

    /// The move failed: the sites that are still shared are watched again.
    pub(crate) fn vite_resume(&self) {
        self.share_watches.0.guard().paused = false;
        for site in self.config.get().sites.iter().filter(|s| self.shares.is_sharing(&s.name)) {
            let host = self.vite_host(&site.name);
            if host.is_empty() {
                continue;
            }
            if let Err(e) = self.vite_enter(site, &host) {
                tracing::warn!("share: {}: {e}", site.name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "http://127.0.0.1:5173";
    const SHARE: &str = "https://shop.envkit.net";

    /// A `shop` whose `public` folder holds these two files, built or not.
    fn shop(hot: Option<&str>, parked: Option<&str>, built: bool) -> (tempfile::TempDir, Site) {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("public/build")).unwrap();
        for (file, text) in [("public/hot", hot), (&format!("public/{PARKED}"), parked), ("public/build/manifest.json", built.then_some(r#"{"app.js":{"file":"assets/app-1.js"}}"#))] {
            if let Some(text) = text {
                std::fs::write(t.path().join(file), text).unwrap();
            }
        }
        let site = Site { name: "shop".into(), root: t.path().into(), ..Default::default() };
        (t, site)
    }

    fn files(site: &Site) -> (Option<String>, Option<String>) {
        (std::fs::read_to_string(hot_file(&site.root.join("public"))).ok(), std::fs::read_to_string(parked_file(&site.root.join("public"))).ok())
    }

    #[test]
    fn share_vite_is_parked_not_public() {
        let none = HashSet::new();
        let own: HashSet<String> = ["demo.example.com".to_string()].into();
        let some = |s: &str| Some(s.to_string());
        // (hot, parked) before, what the share did, (hot, parked) after.
        for (hot, parked, did, after) in [
            (None, None, Entered::NoVite, (None, None)),
            (Some(LOCAL), None, Entered::Parked, (None, some(LOCAL))),
            // Vite started again since the parked one.
            (Some(LOCAL), Some("http://127.0.0.1:5199"), Entered::Parked, (None, some(LOCAL))),
            (Some("https://127.0.0.1:5173"), None, Entered::Parked, (None, some("https://127.0.0.1:5173"))),
            // An older share's address, with and without the parked original.
            (Some("https://a-b.trycloudflare.com"), Some(LOCAL), Entered::Parked, (None, some(LOCAL))),
            (Some("https://a-b.trycloudflare.com"), None, Entered::Parked, (None, None)),
            (Some("https://demo.example.com"), None, Entered::Parked, (None, None)),
            (None, Some(LOCAL), Entered::Parked, (None, some(LOCAL))),
            // An address the user wrote is not lost.
            (Some("https://vite.example.org"), None, Entered::Parked, (None, some("https://vite.example.org"))),
            (Some("https://vite.example.org"), Some(LOCAL), Entered::Parked, (None, some("https://vite.example.org"))),
        ] {
            let (_t, site) = shop(hot, parked, true);
            assert_eq!(enter(&site, "shop.envkit.net", &own), Ok(did), "{hot:?} {parked:?}");
            assert_eq!(files(&site), after, "{hot:?} {parked:?}");
            assert_eq!(for_share_block(&site), None, "the share block never forwards to Vite");
        }
        // Without built files: refused, and nothing changed.
        for (hot, parked) in [(Some(LOCAL), None), (Some(LOCAL), Some(LOCAL)), (None, Some(LOCAL))] {
            let (_t, site) = shop(hot, parked, false);
            assert_eq!(enter(&site, "shop.envkit.net", &none), Err(Refused::NeedsBuild { command: "npm run build".into() }));
            assert_eq!(files(&site), (hot.map(str::to_string), parked.map(str::to_string)));
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = crate::base::process::std_command("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@t.test", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// `git add -A` during a share must not take the parked file: in a plain project, in one whose
    /// repository starts above the Laravel folder, and in a worktree (where `.git` is a file).
    #[test]
    fn the_parked_file_is_no_change_to_the_project() {
        if !crate::test_tools::git() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("shop");
        for public in ["public/build", "core/public/build"] {
            std::fs::create_dir_all(main.join(public)).unwrap();
            std::fs::write(main.join(public).join("manifest.json"), r#"{"app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        }
        std::fs::write(main.join(".gitignore"), "/public/hot\n/core/public/hot").unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "all"]);
        let branch = main.join(".worktrees").join("b");
        git(&main, &["worktree", "add", "-q", "-b", "b", branch.to_str().unwrap()]);
        // The main folder last: its list is the branch's too.
        for root in [branch.clone(), branch.join("core"), main.join("core"), main.clone()] {
            let _ = std::fs::remove_file(main.join(".git/info/exclude"));
            std::fs::write(root.join("public/hot"), LOCAL).unwrap();
            let site = Site { name: "shop".into(), root: root.clone(), ..Default::default() };
            assert_eq!(enter(&site, "shop.envkit.net", &HashSet::new()), Ok(Entered::Parked));
            assert!(parked_file(&root.join("public")).is_file());
            assert_eq!(git(&root, &["status", "--porcelain", "--", "."]).lines().filter(|l| !l.contains(".worktrees")).collect::<Vec<_>>(), [""; 0], "{}", root.display());
            assert_eq!(std::fs::read_to_string(main.join(".gitignore")).unwrap(), "/public/hot\n/core/public/hot", "the user's own list stays");
            std::fs::remove_file(parked_file(&root.join("public"))).unwrap();
        }
        // A `.git` that leads nowhere, and none at all, are no reason not to share.
        for file in [Some("gitdir: ../gone\n"), Some("?"), None] {
            let (t, site) = shop(Some(LOCAL), None, true);
            if let Some(text) = file {
                std::fs::write(t.path().join(".git"), text).unwrap();
            }
            assert_eq!(enter(&site, "shop.envkit.net", &HashSet::new()), Ok(Entered::Parked));
        }
    }

    #[test]
    fn a_site_that_allows_vite_points_it_at_the_share() {
        let none = HashSet::new();
        for (hot, parked, did, after) in [
            (Some(LOCAL), None, Entered::Pointed, (Some(SHARE), Some(LOCAL))),
            (None, Some(LOCAL), Entered::Pointed, (Some(SHARE), Some(LOCAL))),
            (Some(SHARE), Some(LOCAL), Entered::Pointed, (Some(SHARE), Some(LOCAL))),
            (Some("https://a-b.trycloudflare.com"), Some(LOCAL), Entered::Pointed, (Some(SHARE), Some(LOCAL))),
            (Some("https://a-b.trycloudflare.com"), None, Entered::NoVite, (None, None)),
            (Some("https://vite.example.org"), None, Entered::NoVite, (Some("https://vite.example.org"), None)),
            (Some("https://vite.example.org"), Some(LOCAL), Entered::NoVite, (Some("https://vite.example.org"), None)),
            (None, None, Entered::NoVite, (None, None)),
        ] {
            let (_t, mut site) = shop(hot, parked, false);
            site.share_allow = vec!["vite".into()];
            assert_eq!(enter(&site, "shop.envkit.net", &none), Ok(did), "{hot:?} {parked:?}");
            assert_eq!(files(&site), (after.0.map(str::to_string), after.1.map(str::to_string)), "{hot:?} {parked:?}");
            assert_eq!(for_share_block(&site), (did == Entered::Pointed).then_some(("127.0.0.1:5173".to_string(), false)));
        }
    }

    #[test]
    fn only_a_vite_manifest_counts_as_built() {
        let (t, site) = shop(None, None, false);
        assert_eq!(built_at(&t.path().join("public")), None);
        // A web app's manifest, and one that is cut off.
        std::fs::create_dir_all(t.path().join("public/icons")).unwrap();
        std::fs::write(t.path().join("public/icons/manifest.json"), r#"{"name":"Shop","icons":[{"src":"a.png"}]}"#).unwrap();
        std::fs::write(t.path().join("public/build/manifest.json"), r#"{"app.js":{"fi"#).unwrap();
        assert_eq!(built_at(&t.path().join("public")), None);
        std::fs::create_dir_all(t.path().join("public/build/.vite")).unwrap();
        std::fs::write(t.path().join("public/build/.vite/manifest.json"), r#"{"app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        assert!(built_at(&t.path().join("public")).is_some_and(|ms| ms > 1_700_000_000_000));
        assert_eq!(build_command(&site), None);
        std::fs::write(t.path().join("package.json"), r#"{"scripts":{"build":"vite build"}}"#).unwrap();
        assert_eq!(build_command(&site).as_deref(), Some("npm run build"));
        std::fs::write(t.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(build_command(&site).as_deref(), Some("pnpm run build"));
    }

    /// Vite listens on one loopback address only, and its hot file names it: every web server
    /// forwards to that one.
    #[test]
    fn a_share_block_forwards_to_the_address_vite_listens_on() {
        let v6 = std::net::TcpListener::bind("[::1]:0").ok();
        let mut cases = vec![("http://[::1]:5173".to_string(), "http://[::1]:5173".to_string()), ("http://0.0.0.0:5173".into(), "http://127.0.0.1:5173".into()), ("https://127.0.0.1:5173".into(), "https://127.0.0.1:5173".into())];
        if let Some(l) = &v6 {
            let port = l.local_addr().unwrap().port();
            cases.push((format!("http://localhost:{port}"), format!("http://[::1]:{port}")));
        }
        for (hot, up) in cases {
            let (t, mut site) = shop(Some(&hot), None, true);
            site.framework = Some("laravel".into());
            site.share_subdomain = Some("shop".into());
            site.share_allow = vec!["vite".into()];
            let data = crate::DataDir::new(t.path().join("data"));
            let cfg = crate::settings::config::Config { sites: vec![site], ..Default::default() };
            for out in [crate::services::render::nginx_main(&cfg, &data).unwrap(), crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy), crate::services::apache::render(&cfg, &data, &Default::default(), &|s: &str| s.to_string())] {
                let host = up.split_once("://").unwrap().1;
                assert!(out.contains(&up), "{hot} → {up}: {out}");
                // Vite answers 403 for a host it doesn't know.
                assert!([format!("proxy_set_header Host {host};"), format!("header_up Host {host}\n"), format!("RequestHeader set Host \"{host}\" env=ENVKIT_VITE")].iter().any(|h| out.contains(h)), "{hot}: {out}");
            }
        }
    }

    /// The share block is rendered from the config, not from `public/hot`: whatever stands there,
    /// no web server sends a visitor to Vite.
    #[test]
    fn share_vite_never_reaches_a_share_block_by_file() {
        let (t, mut site) = shop(Some(LOCAL), None, true);
        site.framework = Some("laravel".into());
        site.share_subdomain = Some("shop".into());
        site.share_quick_host = Some("fuzzy-cats.trycloudflare.com".into());
        assert_eq!(enter(&site, "fuzzy-cats.trycloudflare.com", &HashSet::new()), Ok(Entered::Parked));
        std::fs::write(hot_file(&site.root.join("public")), LOCAL).unwrap();
        let data = crate::DataDir::new(t.path().join("data"));
        let render = |site: &Site| {
            let cfg = crate::settings::config::Config { sites: vec![site.clone()], ..Default::default() };
            [crate::services::render::nginx_main(&cfg, &data).unwrap(), crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy), crate::services::apache::render(&cfg, &data, &Default::default(), &|s: &str| s.to_string())]
        };
        for out in render(&site) {
            assert!(out.contains("fuzzy-cats.trycloudflare.com") && !out.contains("5173"), "{out}");
        }
        site.share_allow = vec!["vite".into()];
        assert!(render(&site).iter().all(|out| out.contains("5173")), "the check above can fail");
    }
}
