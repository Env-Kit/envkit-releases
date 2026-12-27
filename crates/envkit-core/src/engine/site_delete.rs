//! Sites → Remove with "Delete the project folder" on the engine (`sites.deletePlan`,
//! `sites.delete`). The database goes first, then the site, then the folder: taken out of its
//! place in one step, so the site is gone at once, and deleted on a thread of its own. What a
//! program still holds is named, tried again for a while and once more at the next launch
//! (`<data>/site-deletes.json`). The pure parts are in `site_delete.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::{blocking, delete_plan_names_mysql, other_site_using_database, Engine, Making};
use crate::settings::config::Site;
use crate::databases::db_server::DbServer;
use crate::settings::project_roots::same_or_nested;
use crate::sites::site_delete::{self as sd, EmptyFolder, Left, Pending, Problem, RealPaths, Removal};
use crate::services::supervisor::Event;
use crate::base::sync::Lock;

/// How long an answer that doesn't wait for the delete gives it to finish: a small project is
/// gone by then, and the window can say so.
/// (Longer in tests, where many engines share the disk; under the 2.1 s `delete_aside_patiently` takes.)
const GRACE: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 500 });

/// When what a program still held is tried again; after that, at the next launch.
fn later_tries() -> [Duration; 7] {
    if cfg!(test) {
        return [Duration::from_millis(250); 7];
    }
    [5, 15, 45, 120, 300, 900, 1800].map(Duration::from_secs)
}

/// What a delete left behind.
#[derive(Clone)]
enum LeftOver {
    Empty(EmptyFolder),
    Aside(PathBuf),
}

/// What became of a site's folder.
#[derive(Default)]
struct FolderDelete {
    /// The folder and everything in it are gone.
    gone: bool,
    /// Its files are out of the folder and still being deleted.
    deleting: bool,
    problems: Vec<Problem>,
}

/// Why a site's database was not dropped.
enum DbKept {
    /// The site's server is on this port, where EnvKit's isn't.
    OtherPort { port: String, why: String },
    /// The site's server is another version EnvKit runs ("MySQL 5.7.44").
    OtherVersion(String),
    /// "Use my own MySQL": the user's server has EnvKit's port.
    OwnMysql(u16),
    Shared(String),
    Failed(String),
}

impl DbKept {
    fn problem(self, engine: &str, database: &str) -> Problem {
        let (code, mut params, why) = match self {
            DbKept::OtherPort { port, why } => ("dbOtherPort", json!({ "port": port }), why),
            DbKept::OtherVersion(server) => ("dbOtherVersion", json!({ "server": server }), format!("it is on {server}, so it was kept. Drop it on the Databases page.")),
            DbKept::OwnMysql(port) => {
                ("dbOwnMysql", json!({ "port": port }), format!("it is on your own MySQL on port {port}, not EnvKit's server, so it was kept. Drop it there if you no longer need it."))
            }
            DbKept::Shared(site) => ("dbShared", json!({ "site": site }), format!("site \"{site}\" also uses it, so it was kept.")),
            DbKept::Failed(why) => ("dbFailed", json!({ "reason": why }), why),
        };
        params["database"] = json!(database);
        Problem::new(code, params, format!("Database {database} ({engine}) was not dropped: {why}"))
    }
}

/// Runs `work` on a thread of its own, which a quit doesn't wait for (unlike the runtime's
/// blocking threads); None when it could not run.
fn on_own_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> tokio::sync::oneshot::Receiver<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = std::thread::Builder::new().name("site-delete".into()).spawn(move || tx.send(work()).is_ok());
    rx
}

impl Engine {
    /// The projects roots and the data dir: a deleted site folder may sit inside, never be one.
    fn site_delete_protected(&self) -> Vec<PathBuf> {
        let (primary, extra) = self.project_roots();
        std::iter::once(primary).chain(extra).chain([self.data.root().to_path_buf()]).collect()
    }

    /// What "delete completely" would remove (Electron's getSiteDeletePlan).
    pub fn site_delete_plan(&self, name: &str) -> Result<Value, String> {
        let sites = self.config.get().sites;
        let site = sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site \"{name}\" not found"))?;
        let mut plan = blocking(|| sd::plan(&site.name, &site.root, &self.site_delete_protected(), Some(&crate::base::paths::home_dir())));
        // Another site's files are in there: said before anything is dropped or removed.
        if plan["rootExists"] == true && plan["rootBlocker"].is_null() {
            let others: Vec<Site> = sites.into_iter().filter(|s| s.name != name).collect();
            let user = blocking(|| {
                let mut real = Default::default();
                let around = sd::enclosing(&site.root, &others, &mut real);
                sd::site_using(&site.root, &others, &around, &mut real).cloned()
            });
            if let Some(user) = user {
                plan["rootBlocker"] = json!("in-use");
                plan["rootUsedBy"] = json!({ "name": user.name, "root": user.root });
            }
        }
        // A worktree site's .env is a copy of the parent's: only the database EnvKit made for
        // it (recorded on the site) is ever offered, never the one its config names (APP-6).
        if crate::sites::worktree::parent_root(&site.root).is_some() {
            match site.own_database.as_ref().filter(|o| o["name"].is_string()) {
                Some(own) => {
                    plan["databases"] = json!([{ "engine": own["engine"], "name": own["name"] }]);
                    plan["ownDatabase"] = own.clone();
                }
                None => {
                    plan["databases"] = json!([]);
                    plan["sharesParentDatabase"] = json!(true);
                }
            }
        }
        // "Use my own MySQL": another MySQL holds EnvKit's MySQL port, so the site's MySQL
        // database lives there and delete_site keeps it. The dialog says so up front instead of
        // offering a drop that only a toast takes back.
        if delete_plan_names_mysql(&plan) {
            let ours = self.config.get().ports.mysql;
            if self.external_mysql().is_some_and(|(p, _)| p == ours) {
                plan["ownMysqlPort"] = json!(ours);
            }
        }
        Ok(plan)
    }

    /// dropWorktreeOwnDatabase: on the server it was made on; refused when that port is no
    /// longer EnvKit's, or another site's config names the same database.
    async fn drop_worktree_own_database(&self, site_name: &str, own: &Value) -> Result<Option<String>, DbKept> {
        let (engine, db_name) = (own["engine"].as_str().unwrap_or_default(), own["name"].as_str().unwrap_or_default());
        let ports = self.config.get().ports.clone();
        let (id, ours) = match engine {
            "mysql" => ("mariadb", ports.mysql),
            "postgres" => ("postgres", ports.postgres),
            other => return Err(DbKept::Failed(format!("unknown database engine \"{other}\""))),
        };
        if own["port"].as_u64().is_some_and(|p| p != u64::from(ours)) {
            return Err(DbKept::OtherPort { port: own["port"].to_string(), why: format!("port {} is no longer EnvKit's {engine} server, so it was kept.", own["port"]) });
        }
        self.drop_site_database(site_name, engine, id, db_name).await
    }

    /// Drops a database of `site_name` on EnvKit's server `id`, started when it is off. Another
    /// site (a copy of the project, a second app on the same schema, a worktree) that names the
    /// same database keeps it: dropping it would take that site's data. The answer is the id of
    /// the snapshot that was kept.
    async fn drop_site_database(&self, site_name: &str, engine: &str, id: &str, db_name: &str) -> Result<Option<String>, DbKept> {
        if let Some(u) = other_site_using_database(&self.config.get().sites, site_name, engine, db_name) {
            return Err(DbKept::Shared(u));
        }
        self.want_up(id).await.map_err(DbKept::Failed)?;
        // Always with a copy: the dialog and the MCP tool name the database, not what is in it.
        self.drop_with_copy(id, db_name, None, true).await.map_err(DbKept::Failed)
    }

    /// Why a database on `port` is not one of EnvKit's main server.
    fn on_other_port(&self, engine: &str, port: u16) -> DbKept {
        match self.db_server_by_port(engine, port) {
            Ok(Some(DbServer { instance: Some(v), .. })) => DbKept::OtherVersion(format!("{} {v}", crate::databases::mysql_instances::engine_label(&v))),
            _ => DbKept::OtherPort { port: port.to_string(), why: format!("the site connects to port {port}, which isn't EnvKit's {engine} server") },
        }
    }

    /// The databases of a delete's `plan`: those dropped, and why the others were kept.
    async fn drop_planned_databases(&self, name: &str, root: &Path, plan: &Value) -> (Vec<Value>, Vec<Problem>) {
        let (mut dropped, mut problems) = (vec![], vec![]);
        let own = plan["ownDatabase"].is_object().then(|| plan["ownDatabase"].clone());
        let site_server = self.site_config_server(root);
        let databases = match &own {
            Some(own) => vec![json!({ "engine": own["engine"], "name": own["name"] })],
            None => plan["databases"].as_array().cloned().unwrap_or_default(),
        };
        for db in databases {
            let (engine, db_name) = (db["engine"].as_str().unwrap_or_default(), db["name"].as_str().unwrap_or_default());
            let ports = self.config.get().ports.clone();
            let (id, ours) = if engine == "mysql" { ("mariadb", ports.mysql) } else { ("postgres", ports.postgres) };
            let result = match (&own, &site_server) {
                (Some(own), _) => self.drop_worktree_own_database(name, own).await,
                (None, Err(why)) => Err(DbKept::Failed(format!("{why}, so it was kept."))),
                (None, Ok(Some(p))) if *p != ours => Err(self.on_other_port(engine, *p)),
                // "Use my own MySQL": another MySQL (DBngin, Laragon, a service) holds the port,
                // so the database lives there; EnvKit never drops on a server it doesn't run.
                _ if engine == "mysql" && self.external_mysql().is_some_and(|(p, _)| p == ours) => Err(DbKept::OwnMysql(ours)),
                _ => self.drop_site_database(name, engine, id, db_name).await,
            };
            match result {
                Ok(snapshot) => dropped.push(json!({ "engine": engine, "name": db_name, "snapshotId": snapshot })),
                Err(kept) => problems.push(kept.problem(engine, db_name)),
            }
        }
        (dropped, problems)
    }

    /// Remove a site and, on request, the database(s) its own config names and its folder
    /// (Electron's deleteSite). Databases go first (their names come from files in the folder),
    /// then the site, then the folder. A database that can't be dropped, or files left behind,
    /// are reported in `problems` (and in English in `errors`); the site is unregistered either
    /// way.
    ///
    /// `deletedRoot` is set only once the folder and its files are really gone. With `background`
    /// (the window) the answer doesn't wait for a big folder: `deleting` is true then, and files
    /// that can't be deleted are told with an `app.warning` event.
    pub async fn delete_site(self: &Arc<Self>, name: &str, delete_files: bool, drop_databases: bool, background: bool) -> Result<Value, String> {
        // By its name or its address, as remove_site. Unlike remove_site, a site that isn't found
        // stays an error here: a delete asked to remove files and databases, and a typo or a
        // retry after a half-failed delete (folder left behind) must not read as success.
        let resolved = self.config.get().resolve_site_name(name).unwrap_or_else(|| name.to_string());
        let name = resolved.as_str();
        let plan = self.site_delete_plan(name)?;
        let root = plan["root"].as_str().unwrap_or_default().to_string();
        if let (true, Some(b)) = (delete_files, plan["rootBlocker"].as_str()) {
            return Err(match &plan["rootUsedBy"] {
                Value::Null => sd::refusal(&root, b),
                user => sd::in_use_refusal(&root, name, user["name"].as_str().unwrap_or_default(), user["root"].as_str().unwrap_or_default()),
            });
        }
        let root = PathBuf::from(root);
        // The links in the sites' paths, read here: not under the config lock, which a path on a
        // dead network drive would hold for as long as Windows waits for it.
        let mut real = RealPaths::default();
        let around = if delete_files {
            let sites = self.config.get().sites;
            blocking(|| {
                real.learn(&root, &sites);
                sd::enclosing(&root, &sites, &mut real)
            })
        } else {
            vec![]
        };
        let (dropped, mut problems) = if drop_databases { self.drop_planned_databases(name, &root, &plan).await } else { Default::default() };
        self.remove_site(name).await?;
        let mut folder = FolderDelete::default();
        if delete_files && plan["rootExists"] == true {
            folder = self.delete_site_folder(name, &root, around, real, background).await?;
        }
        problems.append(&mut folder.problems);
        // (A background delete moved the folder out of its place already.)
        if delete_files || !root.exists() {
            self.forget_worktree(&root).await;
        }
        let errors: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        Ok(json!({
            "name": name,
            "deletedRoot": folder.gone.then_some(&root),
            "deleting": folder.deleting,
            "droppedDatabases": dropped,
            "errors": errors,
            "problems": problems,
            "sites": self.sites_json(&self.config.get()),
        }))
    }

    /// The folder of a branch site, for the one that makes it or takes it off git's list: they take
    /// turns. None when another one keeps it for long.
    pub(super) async fn claim_worktree(&self, dir: &Path) -> Option<Making<'_>> {
        for _ in 0..100 {
            if let Some(claim) = Making::claim(&self.creating, dir) {
                return Some(claim);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None
    }

    /// Takes a deleted branch site off its repository's list of worktrees, so that the branch can be
    /// checked out again. Only this one: another branch's folder may be on a drive that is away
    /// right now. Does nothing for other sites and while the folder is a worktree.
    async fn forget_worktree(&self, root: &Path) {
        let Some(parent) = crate::sites::worktree::parent_root(root).filter(|p| p.join(".git").exists()) else { return };
        let Ok(git) = crate::sites::git::exe(&self.data) else { return };
        let Some(_claim) = self.claim_worktree(root).await else { return };
        let dir = root.to_path_buf();
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || crate::sites::worktree::forget(&git, &parent, &dir)).await {
            tracing::warn!("{} stays in git's list of worktrees: {e}", root.display());
        }
    }

    /// What deletes still have to remove ([`Pending`]).
    fn site_deletes_file(&self) -> PathBuf {
        self.data.root().join("site-deletes.json")
    }

    /// The folder of a site that was removed: out of its place, then deleted.
    async fn delete_site_folder(self: &Arc<Self>, name: &str, root: &Path, around: Vec<PathBuf>, real: RealPaths, background: bool) -> Result<FolderDelete, String> {
        let (hidden, left) = match self.set_site_folder_aside(root, around, real).await? {
            Ok(moved) => moved,
            Err(kept) => return Ok(FolderDelete { problems: vec![kept], ..Default::default() }),
        };
        // Before the slow delete: a quit meanwhile leaves it to the next launch.
        blocking(|| Pending::update(&self.site_deletes_file(), |p| p.aside.push(hidden.clone())));
        let mut deleted = {
            let (hidden, platform) = (hidden.clone(), self.platform.clone());
            on_own_thread(move || {
                let kept = sd::delete_aside_patiently(&hidden);
                (kept.is_empty(), if kept.is_empty() { vec![] } else { sd::programs_using(&*platform, &kept) })
            })
        };
        let mut out = FolderDelete::default();
        let emptied = left == Left::Nothing;
        match left {
            // Auto-park has nothing to skip. Before the slow delete is over: a quit meanwhile
            // would keep a new project in this place from ever being registered.
            Left::Nothing => drop(crate::settings::sites_ignored::remove(&self.config.ignored_roots_file(), root)),
            Left::Held(folder) => {
                let (platform, held) = (self.platform.clone(), folder.clone());
                let programs = tokio::task::spawn_blocking(move || held.programs(&*platform)).await.unwrap_or_default();
                out.problems.push(Problem::empty_folder(root, &programs));
                blocking(|| Pending::update(&self.site_deletes_file(), |p| p.empty.push(folder.clone())));
                self.spawn_later_tries(LeftOver::Empty(folder));
            }
            Left::Refused(why) => out.problems.push(Problem::empty_folder_refused(root, &why)),
            Left::Files(files) => {
                let platform = self.platform.clone();
                let programs = tokio::task::spawn_blocking(move || sd::programs_using(&*platform, &files)).await.unwrap_or_default();
                out.problems.push(Problem::files_held(root, &programs));
            }
        }
        let done = if background { tokio::time::timeout(GRACE, &mut deleted).await.ok() } else { Some((&mut deleted).await) };
        let Some(done) = done else {
            out.deleting = true;
            let (engine, name) = (self.clone(), name.to_string());
            tokio::spawn(async move {
                let done = deleted.await;
                if let Some(p) = engine.aside_deleted(&name, hidden, done.unwrap_or_default()) {
                    let known = p.params["programs"].as_array().is_some_and(|a| !a.is_empty());
                    let key = if known { "sites.removeDialog.result.filesAside" } else { "sites.removeDialog.result.filesAsideUnknown" };
                    engine.emit(Event::Warning(json!({ "message": p.message, "source": "sites.delete", "key": key, "params": p.params })));
                }
            });
            return Ok(out);
        };
        let kept = self.aside_deleted(name, hidden, done.unwrap_or_default());
        out.gone = emptied && kept.is_none();
        out.problems.extend(kept);
        Ok(out)
    }

    /// The delete of the set-aside folder `hidden` ended: `gone`, or the programs that keep some of it.
    fn aside_deleted(self: &Arc<Self>, name: &str, hidden: PathBuf, (gone, programs): (bool, Vec<String>)) -> Option<Problem> {
        if gone {
            blocking(|| Pending::update(&self.site_deletes_file(), |p| p.aside.retain(|a| *a != hidden)));
            return None;
        }
        let problem = Problem::files_aside(name, &hidden, &programs);
        self.spawn_later_tries(LeftOver::Aside(hidden));
        Some(problem)
    }

    /// A removed site's folder, taken out of its place for deletion, with what stayed there, or
    /// why it stays: while the administrator prompt was open the lock was free, so a site may use
    /// the folder by now. No site can be added between that check and the move. `real` holds the
    /// paths read before; under the lock only those of sites added since are. A folder that can't
    /// be moved in one step is emptied after the lock is let go (it can take seconds), listed in
    /// `deleting` so that no site is put there meanwhile.
    async fn set_site_folder_aside(&self, root: &Path, around: Vec<PathBuf>, mut real: RealPaths) -> Result<Result<(PathBuf, Left), Problem>, String> {
        let guard = self.apply_lock.lock().await;
        let (r, sites) = (root.to_path_buf(), self.config.get().sites);
        let renamed = tokio::task::spawn_blocking(move || match sd::site_using(&r, &sites, &around, &mut real) {
            Some(s) => Err(Problem::folder_used(&r, &s.name, &s.root)),
            None => Ok(sd::rename_aside(&r)),
        })
        .await
        .map_err(|e| e.to_string())?;
        let refused = match renamed {
            Err(used) => return Ok(Err(used)),
            Ok(Ok(hidden)) => return Ok(Ok((hidden, Left::Nothing))),
            Ok(Err(refused)) => refused,
        };
        let _emptying = Making::new(&self.deleting, root.to_path_buf());
        drop(guard);
        let r = root.to_path_buf();
        let moved = tokio::task::spawn_blocking(move || sd::empty_out(&r, refused)).await.map_err(|e| e.to_string())?;
        Ok(moved.map_err(|why| Problem::files_kept(root, &why)))
    }

    /// Refuses a site folder that is, holds or lies in one a delete is emptying right now.
    pub(crate) fn refuse_folder_being_deleted(&self, folder: &Path) -> Result<(), String> {
        match self.deleting.guard().iter().find(|d| same_or_nested(d, folder) || same_or_nested(folder, d)) {
            Some(d) => Err(format!("EnvKit is still deleting the files in {}. Try again in a moment.", d.display())),
            None => Ok(()),
        }
    }

    /// Tries again to remove what a program held, a few times; the next launch goes on.
    fn spawn_later_tries(self: &Arc<Self>, left: LeftOver) {
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            for wait in later_tries() {
                tokio::time::sleep(wait).await;
                let Some(engine) = engine.upgrade() else { return };
                if engine.finish_left(&left).await {
                    return;
                }
            }
        });
    }

    /// One more try; true when there is nothing more to do.
    async fn finish_left(&self, left: &LeftOver) -> bool {
        let file = self.site_deletes_file();
        match left {
            LeftOver::Empty(folder) => {
                let removed = self.remove_empty_folder(folder).await;
                if removed == Removal::Held {
                    return false;
                }
                tracing::info!("empty folder of a deleted site: {} {removed:?}", folder.root.display());
                // Once more for a branch site: the program may have held git's entry too.
                self.forget_worktree(&folder.root).await;
                blocking(|| Pending::update(&file, |p| p.empty.retain(|f| f != folder)));
            }
            LeftOver::Aside(hidden) => {
                let h = hidden.clone();
                if !on_own_thread(move || sd::delete_aside(&h).is_empty()).await.unwrap_or(false) {
                    return false;
                }
                blocking(|| Pending::update(&file, |p| p.aside.retain(|a| a != hidden)));
            }
        }
        true
    }

    /// Removes the empty folder a deleted site left, unless a site uses the place again.
    async fn remove_empty_folder(&self, folder: &EmptyFolder) -> Removal {
        let mut real = RealPaths::default();
        let sites = self.config.get().sites;
        blocking(|| real.learn(&folder.root, &sites));
        let _g = self.apply_lock.lock().await;
        if self.create_claims(&folder.root) {
            return Removal::Held;
        }
        let (f, sites) = (folder.clone(), self.config.get().sites);
        let removed = tokio::task::spawn_blocking(move || if sd::holds_a_site(&f.root, &sites, &mut real) { Removal::Changed } else { f.remove() }).await.unwrap_or(Removal::Held);
        if removed == Removal::Gone {
            let _ = crate::settings::sites_ignored::remove(&self.config.ignored_roots_file(), &folder.root);
        }
        removed
    }

    /// Finishes, in the background, the site deletes a quit, a crash or a program that held
    /// something cut short: the folders set aside in the projects folders and the sites'
    /// `.worktrees` ([`sd::sweep`]) and those in `site-deletes.json`, then the empty folders in
    /// there. A thread of its own, which a quit doesn't wait for; what is left goes at the next
    /// launch.
    pub fn spawn_delete_sweep(self: &Arc<Self>) {
        let (primary, extra) = self.project_roots();
        let sites = self.config.get().sites.into_iter().flat_map(|s| [crate::sites::worktree::parent_root(&s.root), Some(s.root)]).flatten();
        let worktrees = sites.filter(|r| r.is_absolute()).map(|r| r.join(crate::sites::worktree::DIR));
        let dirs: Vec<PathBuf> = std::iter::once(primary).chain(extra).chain(worktrees).collect();
        let launched = sd::stamp();
        let file = self.site_deletes_file();
        let pending = Pending::load(&file);
        drop(on_own_thread(move || {
            sd::sweep(&dirs, launched);
            let gone = sd::sweep_pending(&pending.aside, launched);
            Pending::update(&file, |p| p.aside.retain(|a| !gone.contains(a)));
        }));
        for folder in pending.empty {
            let engine = self.clone();
            tokio::spawn(async move {
                let left = LeftOver::Empty(folder);
                if !engine.finish_left(&left).await {
                    engine.spawn_later_tries(left);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::hosts_sync_lock_tests::{engine, root};
    use super::*;

    async fn until(what: &str, done: impl Fn() -> bool) {
        // A minute: every render in the process takes turns, and all tests run in one process.
        for _ in 0..2400 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never happened: {what}");
    }

    /// The site goes even when its database can't be dropped (no server can start here, also not
    /// a Linux distribution's MariaDB: a file is where its data folder has to go); the
    /// database then stays, and the answer says so. That the drop keeps a copy needs a server:
    /// `mariadb_e2e` and `postgres_e2e` in envkitd (`deleteme_db`).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_site_goes_when_its_database_cannot_be_dropped() {
        let kept = DbKept::Failed("The snapshot failed, so nothing was dropped: disk full".into()).problem("mysql", "shop_db");
        assert_eq!((kept.code, &kept.params["database"]), ("dbFailed", &json!("shop_db")));
        assert!(kept.message.ends_with("was not dropped: The snapshot failed, so nothing was dropped: disk full"), "{}", kept.message);

        let tmp = tempfile::tempdir().unwrap();
        let (e, hosts) = engine(tmp.path()).await;
        hosts.answer(true);
        // (A port nobody has: a MySQL running on this computer would be the user's own.)
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        e.config.update(|c| { c.ports.mysql = free; Ok(()) }).unwrap();
        std::fs::write(e.data.root().join("data/mariadb"), "").unwrap();
        let shop = PathBuf::from(root(tmp.path(), "shop"));
        std::fs::write(shop.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=shop_db\n").unwrap();
        let out = e.delete_site("shop", false, true, true).await.unwrap();
        assert_eq!((&out["problems"][0]["code"], &out["droppedDatabases"]), (&json!("dbFailed"), &json!([])), "{out}");
        assert!(!e.config.get().sites.iter().any(|s| s.name == "shop"));
        // An extra version's database is named, never dropped on the main server.
        e.config.update(|c| { c.mysql_instances.insert("5.7.44".into(), crate::databases::mysql_instances::Instance { port: 3307, autostart: false }); Ok(()) }).unwrap();
        let on = e.on_other_port("mysql", 3307).problem("mysql", "shop_db");
        assert_eq!((on.code, &on.params["server"]), ("dbOtherVersion", &json!("MySQL 5.7.44")));
        assert_eq!(e.on_other_port("mysql", 3399).problem("mysql", "x").code, "dbOtherPort");
    }

    /// A folder outside the projects folders, which only `site-deletes.json` names, goes at the
    /// next launch; an empty one too, unless a site is on it by now.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_launch_finishes_the_deletes_that_are_pending() {
        let tmp = tempfile::tempdir().unwrap();
        let (e, _) = engine(tmp.path()).await;
        let elsewhere = tmp.path().join("elsewhere");
        let aside = elsewhere.join(".old.envkit-deleting-1766500000000");
        let (empty, shop) = (elsewhere.join("empty"), PathBuf::from(root(tmp.path(), "shop")));
        for dir in [&aside.join("vendor"), &empty] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let left = |dir: &Path| sd::EmptyFolder::seen(dir);
        Pending::update(&e.site_deletes_file(), |p| *p = Pending { aside: vec![aside.clone()], empty: vec![left(&empty), left(&shop)] });
        e.spawn_delete_sweep();
        until("nothing is pending", || !e.site_deletes_file().exists()).await;
        assert!(!aside.exists() && !empty.exists());
        assert!(shop.is_dir(), "a site uses it");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_delete_of_a_small_folder_is_done_with_the_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let (e, hosts) = engine(tmp.path()).await;
        hosts.answer(true);
        let shop = PathBuf::from(root(tmp.path(), "shop"));
        std::fs::write(shop.join("index.php"), "").unwrap();
        let out = e.delete_site("shop", true, false, true).await.unwrap();
        assert_eq!((&out["deletedRoot"], &out["deleting"], &out["problems"]), (&json!(shop), &json!(false), &json!([])), "{out}");
        assert!(!shop.exists() && !e.site_deletes_file().exists());
    }

    /// What git answers in `dir`.
    fn git(dir: &Path, args: &[&str]) -> (bool, String) {
        crate::sites::git::run(Path::new("git"), dir, args)
    }

    /// The engine's `shop` as a repository with one commit; None without git.
    async fn repo(tmp: &Path) -> Option<(Arc<Engine>, PathBuf)> {
        let (e, hosts) = engine(tmp).await;
        hosts.answer(true);
        let shop = PathBuf::from(root(tmp, "shop"));
        if !git(&shop, &["init", "-q", "-b", "main"]).0 {
            crate::test_tools::skip("no git on PATH");
            return None;
        }
        let first = git(&shop, &["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"]);
        assert!(first.0, "{}", first.1);
        Some((e, shop))
    }

    /// The branch is made again (the window and an assistant at once) while a delete of the same
    /// folder ends: one waits for the other.
    #[tokio::test(flavor = "multi_thread")]
    async fn making_a_branch_and_forgetting_it_take_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, shop)) = repo(tmp.path()).await else { return };
        let dir = shop.join(".worktrees").join("a");
        let forgetting = Making::new(&e.creating, dir.clone());
        let making = {
            let e = e.clone();
            tokio::spawn(async move { e.create_site_worktree("shop", "a", None, false).await })
        };
        // The last thing it writes before it takes the folder.
        let exclude = shop.join(".git").join("info").join("exclude");
        until("the folder is ignored", || std::fs::read_to_string(&exclude).is_ok_and(|t| t.contains(".worktrees"))).await;
        for _ in 0..50 {
            assert!(!dir.exists() && !making.is_finished(), "it waits");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        drop(forgetting);
        making.await.unwrap().unwrap();
        assert!(dir.join(".git").is_file() && !e.create_claims(&dir));
        e.delete_site("shop-a", true, false, false).await.unwrap();
        assert!(!dir.exists());
        let freed = git(&shop, &["branch", "-D", "a"]);
        assert!(freed.0, "{}", freed.1);
    }

    /// Its own database is only made on the main server, so only when the site's is there. "The
    /// main one" is no guess for a config EnvKit can't follow: `replace` drops what it finds.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_branch_gets_no_database_on_a_server_that_is_not_its_sites() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, shop)) = repo(tmp.path()).await else { return };
        e.config
            .update(|c| {
                c.ports.mysql = 3306;
                c.mysql_instances.insert("8.0.44".into(), crate::databases::mysql_instances::Instance { port: 3307, autostart: false });
                Ok(())
            })
            .unwrap();
        let socket = |name: &str| format!("DB_PORT=3306\nDB_SOCKET={}", e.data.run().join(name).display());
        let extra = "shop's database is on port 3307, an extra MySQL/MariaDB version";
        let mut cases = vec![("DB_PORT=${FORWARD_DB_PORT}".to_string(), "DB_PORT is ${FORWARD_DB_PORT}"), ("DB_PORT=3307".into(), extra), ("DB_PORT=3399".into(), "port 3399, which is not a MySQL/MariaDB server EnvKit runs"), ("DB_HOST=db.example.com".into(), "db.example.com")];
        if cfg!(unix) {
            cases.extend([(socket("mysqld-8.0.44.sock"), extra), (socket("mysqld-9.sock"), "through the socket")]);
        }
        for (lines, why) in cases {
            std::fs::write(shop.join(".env"), format!("DB_CONNECTION=mysql\nDB_DATABASE=shop\n{lines}\n")).unwrap();
            for mode in ["empty", "clone"] {
                let err = e.create_site_worktree("shop", "a", Some(mode), true).await.unwrap_err();
                assert!(err.contains(why), "{lines}: {err}");
                assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:sites:createWorktree': Error: {err}")), "{err}");
            }
        }
        assert!(!shop.join(".worktrees").exists());
    }

    /// Windows keeps a folder while a program has it as its working directory.
    #[cfg(windows)]
    mod held {
        use super::*;

        /// The branch of a site deleted while a terminal is open in its folder: free at once, or
        /// (git's entry could not go then) when the terminal closes.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_held_branch_folder_does_not_keep_its_branch() {
            for locked in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let Some((e, shop)) = repo(tmp.path()).await else { return };
                e.create_site_worktree("shop", "a", None, false).await.unwrap();
                let dir = shop.join(".worktrees").join("a");
                let there = dir.to_string_lossy().into_owned();
                if locked {
                    assert!(git(&shop, &["worktree", "lock", &there]).0);
                }
                let program = Running::new(&ping(), &dir).await;
                let out = e.delete_site("shop-a", true, false, false).await.unwrap();
                assert_eq!(out["problems"][0]["code"], "emptyFolder", "{out}");
                assert!(dir.is_dir());
                let listed = || git(&shop, &["worktree", "list"]).1.contains(".worktrees");
                assert_eq!(listed(), locked);
                if locked {
                    assert!(git(&shop, &["worktree", "unlock", &there]).0);
                }
                drop(program);
                // As the next launch does: on a busy machine the later tries may be over by now.
                e.spawn_delete_sweep();
                until("nothing is pending", || !e.site_deletes_file().exists()).await;
                assert!(!dir.exists() && !listed());
                let freed = git(&shop, &["branch", "-D", "a"]);
                assert!(freed.0, "{}", freed.1);
            }
        }
        use std::process::{Child, Command, Stdio};

        /// A program that runs until it is dropped.
        struct Running(Child);
        impl Running {
            async fn new(program: &Path, cwd: &Path) -> Self {
                let child = Command::new(program).args(["-n", "120", "127.0.0.1"]).current_dir(cwd).stdout(Stdio::null()).spawn().unwrap();
                let running = Running(child);
                until("the program is up", || envkit_platform::shared().path_users(cwd).contains(&running.0.id())).await;
                running
            }
        }
        impl Drop for Running {
            fn drop(&mut self) {
                let _ = (self.0.kill(), self.0.wait());
            }
        }

        fn ping() -> PathBuf {
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("ping.exe")
        }

        fn is_ping(programs: &Value) -> bool {
            programs.as_array().is_some_and(|p| p.len() == 1 && p[0].as_str().unwrap().eq_ignore_ascii_case("ping.exe"))
        }

        /// A `shop` with files, and the engine that serves it.
        async fn shop(tmp: &Path) -> (Arc<Engine>, PathBuf) {
            let (e, hosts) = engine(tmp).await;
            hosts.answer(true);
            let shop = PathBuf::from(root(tmp, "shop"));
            std::fs::create_dir_all(shop.join("web").join("src")).unwrap();
            for f in ["index.php", "web/app.js", "web/src/main.js"] {
                std::fs::write(shop.join(f), "x").unwrap();
            }
            (e, shop)
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_empty_folder_is_told_with_its_program_and_goes_when_that_closes() {
            for inside in [".", "web"] {
                let tmp = tempfile::tempdir().unwrap();
                let (e, shop) = shop(tmp.path()).await;
                let program = Running::new(&ping(), &shop.join(inside)).await;
                let out = e.delete_site("shop", true, false, false).await.unwrap();
                assert_eq!((&out["deletedRoot"], &out["deleting"], out["problems"].as_array().unwrap().len()), (&Value::Null, &json!(false), 1), "{out}");
                let p = &out["problems"][0];
                assert!(p["code"] == "emptyFolder" && p["params"]["path"] == json!(shop) && is_ping(&p["params"]["programs"]), "{inside}: {p}");
                assert_eq!(out["errors"], json!([p["message"]]));
                assert!(shop.is_dir() && !shop.join("index.php").exists());
                assert!(crate::settings::sites_ignored::contains(&e.config.ignored_roots_file(), &shop), "auto-park must not take the empty folder");
                tokio::time::sleep(Duration::from_millis(600)).await;
                assert!(shop.is_dir() && Pending::load(&e.site_deletes_file()).empty.len() == 1);
                drop(program);
                until("the empty folder is removed", || !shop.exists()).await;
                until("nothing is pending", || !e.site_deletes_file().exists()).await;
                assert!(!crate::settings::sites_ignored::contains(&e.config.ignored_roots_file(), &shop));
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_empty_folder_that_is_used_again_stays() {
            for as_site in [true, false] {
                let tmp = tempfile::tempdir().unwrap();
                let (e, shop) = shop(tmp.path()).await;
                let program = Running::new(&ping(), &shop).await;
                e.delete_site("shop", true, false, false).await.unwrap();
                if as_site {
                    e.add_site("again", &shop.to_string_lossy(), "").await.unwrap();
                } else {
                    std::fs::write(shop.join("mine.php"), "mine").unwrap();
                }
                drop(program);
                until("nothing is pending", || !e.site_deletes_file().exists()).await;
                assert!(shop.is_dir() && (as_site || shop.join("mine.php").is_file()));
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn a_folder_held_for_a_moment_is_not_reported() {
            let tmp = tempfile::tempdir().unwrap();
            let (e, shop) = shop(tmp.path()).await;
            let program = Running::new(&ping(), &shop).await;
            let deleting = {
                let e = e.clone();
                tokio::spawn(async move { e.delete_site("shop", true, false, true).await })
            };
            until("the folder is being emptied", || !e.deleting.guard().is_empty()).await;
            // The rest of the app goes on meanwhile; only that folder is refused.
            assert!(tokio::time::timeout(Duration::from_millis(500), e.apply_lock.lock()).await.is_ok());
            let refused = e.add_site("again", &shop.to_string_lossy(), "").await.unwrap_err();
            assert!(refused.starts_with("EnvKit is still deleting the files in"), "{refused}");
            drop(program);
            let out = deleting.await.unwrap().unwrap();
            assert_eq!((&out["deletedRoot"], &out["problems"]), (&json!(shop), &json!([])), "{out}");
            assert!(!shop.exists() && e.deleting.guard().is_empty());
        }

        /// A program running from the project can be moved but not deleted: told after the answer.
        #[tokio::test(flavor = "multi_thread")]
        async fn files_a_background_delete_cannot_remove_are_told_later() {
            let tmp = tempfile::tempdir().unwrap();
            let (e, shop) = shop(tmp.path()).await;
            let exe = shop.join("web").join("ping.exe");
            std::fs::copy(ping(), &exe).unwrap();
            let program = Running::new(&exe, tmp.path()).await;
            let mut events = e.subscribe();
            let out = e.delete_site("shop", true, false, true).await.unwrap();
            assert_eq!((&out["deletedRoot"], &out["deleting"], &out["problems"]), (&Value::Null, &json!(true), &json!([])), "{out}");
            assert!(!shop.exists());
            let warning = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if let Ok(Event::Warning(w)) = events.recv().await {
                        return w;
                    }
                }
            })
            .await
            .expect("a warning");
            assert_eq!((&warning["source"], &warning["key"], &warning["params"]["name"]), (&json!("sites.delete"), &json!("sites.removeDialog.result.filesAside"), &json!("shop")));
            assert!(is_ping(&warning["params"]["programs"]), "{warning}");
            let aside = PathBuf::from(warning["params"]["path"].as_str().unwrap());
            assert!(aside.join("web").join("ping.exe").is_file() && !aside.join("index.php").exists());
            drop(program);
            until("the rest is deleted", || !aside.exists()).await;
            until("nothing is pending", || !e.site_deletes_file().exists()).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn files_that_are_held_are_told_with_their_program() {
            let tmp = tempfile::tempdir().unwrap();
            let (e, shop) = shop(tmp.path()).await;
            let mut child = Command::new(ping()).args(["-n", "120", "127.0.0.1"]).current_dir(tmp.path()).stdout(std::fs::File::create(shop.join("web").join("out.log")).unwrap()).spawn().unwrap();
            // Without FILE_SHARE_DELETE, as most programs open a file.
            let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 3).open(shop.join("web").join("out.log")).unwrap();
            let out = e.delete_site("shop", true, false, false).await.unwrap();
            let _ = (child.kill(), child.wait());
            drop(held);
            let p = &out["problems"][0];
            assert!(out["deletedRoot"].is_null() && p["code"] == "filesHeld", "{out}");
            assert!(p["params"]["programs"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().eq_ignore_ascii_case("ping.exe")), "{p}");
            assert!(shop.join("web").join("out.log").is_file() && !shop.join("index.php").exists() && !shop.join("web").join("src").exists());
        }
    }
}
