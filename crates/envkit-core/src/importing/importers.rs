//! Import from another local stack (Tools → Import from Laragon / XAMPP / WampServer / Herd):
//! the engine side of src/engine/orchestrator.ts `laragonDetect`, `herdDetect`, `xamppDetect`,
//! `wampDetect` and the site registration of the `migrateFrom*` flows. The detectors live in
//! `laragon.rs`, `herd.rs`, `xampp.rs`, `wamp.rs`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::sites::auto_park::root_keys;
use crate::engine::Engine;
use crate::importing::importers_db::{join_notes, ImportDbSource, Progress};
use crate::importing::laragon_db::MysqlPortOwner;

/// Electron's `resolveExistingProjectPath` name for a folder, made valid for this build's site
/// names (lowercase letters, digits and `-`, at most 63): anything else becomes `-`.
pub fn site_name_for(root: &Path) -> Option<String> {
    let base = root.file_name()?.to_string_lossy().to_lowercase();
    let mut name = String::new();
    for c in base.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches('-');
    let name: String = name.chars().take(63).collect();
    let name = name.trim_end_matches('-').to_string();
    (!name.is_empty()).then_some(name)
}

/// `missingWebServerMessage`; the prefix is matched by the error reporter's benign filter.
pub fn missing_web_server_message() -> String {
    "Install a web server first — open Services and install Nginx, then add or share a site.".to_string()
}

impl Engine {
    /// Default Laragon projects (www) folder if Laragon is installed (else empty).
    pub fn laragon_projects_dir(&self) -> String {
        let root = Path::new(crate::importing::laragon::LARAGON_DEFAULT_ROOT);
        for c in [root.join("www"), root.to_path_buf()] {
            if c.exists() {
                return c.display().to_string();
            }
        }
        String::new()
    }

    /// Default Laragon install root if present.
    pub fn laragon_root_dir(&self) -> String {
        let root = Path::new(crate::importing::laragon::LARAGON_DEFAULT_ROOT);
        if root.exists() { root.display().to_string() } else { String::new() }
    }

    /// An explicit root wins, else the detected default, else the well-known default.
    pub fn resolve_laragon_root(&self, root: Option<&str>) -> String {
        match root.map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => r.to_string(),
            None => Some(self.laragon_root_dir()).filter(|r| !r.is_empty()).unwrap_or_else(|| crate::importing::laragon::LARAGON_DEFAULT_ROOT.to_string()),
        }
    }

    /// `projects.inspect`: what a folder needs to run, with the PHP versions EnvKit can install.
    pub fn project_inspect(&self, root: &std::path::Path) -> Result<Value, String> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let php: Vec<String> = crate::services::installer::catalog().into_iter().filter(|a| a.id == "php" && a.os == os && a.arch == arch).map(|a| a.version).collect();
        let default = crate::services::installer::find("php").map(|a| a.version);
        let held = |p: u16| matches!(self.platform.port_state(p), envkit_platform::PortState::InUse { .. });
        let installed = self.installed_php();
        crate::sites::project_needs::inspect(root, &crate::sites::project_needs::PhpVersions { installed: &installed, offered: &php, offered_default: default.as_deref() }, &held)
    }

    pub fn laragon_detect(&self, root: Option<&str>) -> Value {
        let root = self.resolve_laragon_root(root);
        serde_json::to_value(crate::importing::laragon::detect_laragon(Some(&root))).unwrap_or(Value::Null)
    }

    pub fn herd_detect(&self) -> Value {
        crate::importing::herd::detect_herd(&Default::default()).and_then(|i| serde_json::to_value(i).ok()).unwrap_or(Value::Null)
    }

    pub fn xampp_detect(&self, root: Option<&str>) -> Value {
        serde_json::to_value(crate::importing::xampp::detect_xampp(root.map(str::trim).filter(|r| !r.is_empty()))).unwrap_or(Value::Null)
    }

    /// `wampDetect`: the detection plus, on Windows, which of WampServer's ports its own processes hold.
    pub async fn wamp_detect(&self, root: Option<&str>) -> Value {
        use crate::importing::wamp::{detect_wamp, wamp_db_held, wamp_detect_value, wamp_held_ports, PortListener};
        let root = root.map(str::trim).filter(|r| !r.is_empty()).map(str::to_string);
        let info = tokio::task::spawn_blocking(move || detect_wamp(root.as_deref())).await.unwrap_or_else(|_| detect_wamp(None));
        let mut held_ports: Vec<u16> = vec![];
        if info.found && cfg!(windows) {
            let platform = self.platform.clone();
            let ports: Vec<u16> = std::iter::once(info.apache.port).chain(std::iter::once(443)).chain(info.dbs.iter().map(|d| d.port)).collect();
            let wamp_root = info.root.clone();
            held_ports = tokio::task::spawn_blocking(move || {
                let listeners = platform.listeners().unwrap_or_default();
                let seen: Vec<PortListener> = ports
                    .iter()
                    .map(|p| PortListener {
                        port: *p,
                        exe: listeners.iter().find(|l| l.port == *p).and_then(|l| l.pids.first().copied()).and_then(|pid| platform.process_exe(pid).ok().flatten()).map(|e| e.display().to_string()),
                    })
                    .collect();
                wamp_held_ports(&wamp_root, &seen)
            })
            .await
            .unwrap_or_default();
        }
        let envkit_mysql = self.config.get().ports.mysql;
        let mut held = vec![];
        for db in &info.dbs {
            let live = if held_ports.contains(&db.port) && db.port != envkit_mysql {
                let db = db.clone();
                tokio::task::spawn_blocking(move || crate::importing::wamp_db::wamp_server_is_live(&db)).await.unwrap_or(false)
            } else {
                false
            };
            held.push(wamp_db_held(db.port, &held_ports, envkit_mysql, || live));
        }
        wamp_detect_value(&info, &held_ports, &held)
    }

    /// `migrateFromHerd`: register each Herd site not already linked, pin an isolated PHP when an
    /// installed one matches (never installs PHP), note that databases are not imported.
    pub async fn migrate_from_herd(&self) -> Result<Value, String> {
        self.ensure_web_server_installed()?;
        let info = crate::importing::herd::detect_herd(&Default::default())
            .ok_or("Laravel Herd was not found. Install Herd first, or open Tools → Import from Herd after it is set up.")?;
        let installed: Vec<String> = self.php_versions_all().into_iter().map(|(v, _)| v).collect();
        let key = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut existing: Vec<String> = self.config.get().sites.iter().map(|s| key(&s.root)).collect();
        let (mut imported, mut skipped, mut missing_php) = (vec![], vec![], std::collections::BTreeSet::new());
        let mut notes = vec!["databases: not imported".to_string()];
        for site in &info.sites {
            let root = crate::base::winpath::real(Path::new(&site.root));
            if existing.contains(&key(Path::new(&site.root))) || existing.contains(&key(&root)) {
                skipped.push(json!({ "name": site.name, "reason": "already registered" }));
                continue;
            }
            let Some(name) = site_name_for(Path::new(&site.root)) else {
                skipped.push(json!({ "name": site.name, "reason": "Invalid project name" }));
                continue;
            };
            if let Err(e) = self.add_site(&name, &root.display().to_string(), "").await {
                skipped.push(json!({ "name": site.name, "reason": e }));
                continue;
            }
            self.auto_enable_node_dev_server(&name).await;
            existing.push(key(&root));
            if let Some(want) = &site.isolated_php {
                match crate::importing::herd::match_installed_php(want, &installed) {
                    // The pin is best-effort: the site is imported either way.
                    Some(v) => {
                        let _ = self.set_site_php(&name, Some(&v)).await;
                    }
                    None => {
                        missing_php.insert(want.clone());
                    }
                }
            }
            imported.push(name);
        }
        if !missing_php.is_empty() {
            notes.push(format!("Install PHP {} from Services to match Herd isolation, then pin those sites.", missing_php.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
        Ok(json!({ "imported": imported, "skipped": skipped, "missingPhp": missing_php, "notes": notes, "sites": self.status()["sites"] }))
    }

    /// Electron's ensureWebServerInstalled (web-server.ts `webServerPreconditionError`): sites
    /// can't be served without the web server, so an import fails early with an actionable
    /// message. The SELECTED web server (Settings → Web server) must be installed, whichever of
    /// the four it is (#244). `ENVKIT_TEST_NO_WEBSERVER_CHECK` is for tests that run where no web
    /// server is installed.
    pub fn ensure_web_server_installed(&self) -> Result<(), String> {
        if std::env::var_os("ENVKIT_TEST_NO_WEBSERVER_CHECK").is_some() {
            return Ok(());
        }
        let installed: Vec<&str> = crate::services::web_server::IDS
            .iter()
            .copied()
            .filter(|id| self.manifests.iter().find(|m| m.id == *id).is_some_and(|m| m.resolve_binary(&self.data).is_some()))
            .collect();
        match crate::services::web_server::precondition_error(&self.config.get().web_server, &installed, missing_web_server_message) {
            None => Ok(()),
            Some(e) => Err(e),
        }
    }

    /// Electron's autoEnableNodeDevServer: a freshly added Node site (Next.js, Nuxt, Vite,
    /// Angular, plain Node) gets a dev server on a free port. Best-effort.
    pub async fn auto_enable_node_dev_server(&self, name: &str) {
        let Some(site) = self.config.get().sites.iter().find(|s| s.name == name).cloned() else { return };
        let framework = site.framework();
        if !crate::sites::framework::NODE_FRAMEWORKS.contains(&framework.as_str()) || site.proxy_port.is_some() || site.command.is_some() {
            return;
        }
        // These run the project's own code to start (a cargo/go build, Composer scripts): only
        // Prepare, which the user presses, does that (#268).
        if crate::services::not_ready_page::reason(&site).is_some() {
            return;
        }
        // Electron's `{ enabled: true }` with a port: launched as devServerSpawn (the framework's
        // own binary on the port, else the dev/start script).
        let mut patch = serde_json::Map::new();
        patch.insert("enabled".into(), Value::Bool(true));
        let _ = Box::pin(self.set_dev_server_patch(name, &patch)).await;
    }

    /// The registered sites' roots, as `path.resolve(root).toLowerCase()` keys (the stored and
    /// the real path, so `/var/…` and `/private/var/…` match on macOS).
    fn existing_root_keys(&self) -> Vec<String> {
        self.config.get().sites.iter().flat_map(|s| root_keys(&s.root)).collect()
    }

    /// Register one project folder: `None` when it is skipped (already registered, not a
    /// folder, no valid name, or the engine refused it — a duplicate name or hostname).
    async fn register_import_site(&self, root: &Path, preferred: &str, existing: &mut Vec<String>) -> Option<String> {
        if root_keys(root).iter().any(|k| existing.contains(k)) || !root.is_dir() {
            return None;
        }
        let name = site_name_for(Path::new(preferred))?;
        let real = crate::base::winpath::real(root);
        self.add_site(&name, &real.display().to_string(), "").await.ok()?;
        self.auto_enable_node_dev_server(&name).await;
        existing.extend(root_keys(&real));
        Some(name)
    }

    /// `migrateFromLaragon`: register each folder of `projects_dir` as a site, mirror the PHP
    /// extensions Laragon had on, install the runtimes it used that EnvKit lacks, and bring
    /// its databases across (best-effort: a database failure is `dbNote`, never an error).
    /// Progress lines go out live as `progress` events and are returned as `progress`.
    pub async fn migrate_from_laragon(&self, projects_dir: &str, root: Option<&str>, stop_services: bool) -> Result<Value, String> {
        self.ensure_web_server_installed()?;
        let p = Progress::default();
        let dir = std::path::absolute(projects_dir).unwrap_or_else(|_| PathBuf::from(projects_dir));
        if !dir.is_dir() {
            return Err(format!("Folder not found: {}", dir.display()));
        }
        // Quiet EnvKit's services during the import so they don't contend with Laragon.
        if stop_services {
            p.push("Stopping EnvKit services…");
            self.supervisor.stop_all().await;
        }
        let mut existing = self.existing_root_keys();
        let (mut added, mut skipped) = (vec![], vec![]);
        let mut dirs: Vec<String> = std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        dirs.sort();
        p.push(&format!("Found {} folder{} in {}", dirs.len(), if dirs.len() == 1 { "" } else { "s" }, dir.display()));
        for (i, entry) in dirs.iter().enumerate() {
            p.push(&format!("Importing {entry} ({}/{})…", i + 1, dirs.len()));
            match self.register_import_site(&dir.join(entry), entry, &mut existing).await {
                Some(name) => added.push(name),
                None => skipped.push(entry.clone()),
            }
        }

        p.push("Importing PHP extensions from Laragon…");
        let php_extensions = self.import_laragon_php_extensions(root).await;
        let (installed_versions, databases, db_note) = Box::pin(self.migrate_laragon_runtimes(root, &p)).await;

        p.push("Applying configuration…");
        self.apply_all().await?;
        // Electron's apply() brings the enabled services back up after a quiet import.
        if stop_services {
            let _ = self.start_all().await;
        }
        p.push("Provisioning hosts & SSL certificates…");
        let _ = self.hosts_sync().await;
        p.push("Done.");
        let mut out = json!({
            "added": added, "skipped": skipped, "phpExtensions": php_extensions, "databases": databases,
            "installedVersions": installed_versions, "sites": self.sites_value(), "progress": p.lines(),
        });
        if let Some(n) = db_note {
            out["dbNote"] = json!(n);
        }
        Ok(out)
    }

    /// `migrateLaragonRuntimes`: install the PHP / MySQL Laragon used that EnvKit lacks, then
    /// copy its databases (MariaDB → MariaDB: the data folder; MySQL 8/9: dump + import).
    async fn migrate_laragon_runtimes(&self, root: Option<&str>, p: &Progress) -> (Vec<String>, Vec<String>, Option<String>) {
        let root = self.resolve_laragon_root(root);
        let info = tokio::task::spawn_blocking(move || crate::importing::laragon::detect_laragon(Some(&root)))
            .await
            .unwrap_or_else(|_| crate::importing::laragon::detect_laragon(Some("")));
        if !info.php.is_empty() || info.db.version.is_some() {
            let mut line = format!("Detected Laragon: PHP {}", if info.php.is_empty() { "none".to_string() } else { info.php.join(", ") });
            if let Some(v) = &info.db.version {
                line.push_str(&format!(" · {} {v} ({} db)", info.db.family.as_str(), info.db.databases.len()));
            }
            p.push(&line);
        }
        let installed =
            self.install_missing_import_runtimes(info.php.first().map(String::as_str), crate::importing::laragon::source_has_database_server(&info.db), p, true).await;

        let (mut databases, mut db_note) = (vec![], None);
        let binary = self.mysql_manifest().and_then(|m| m.resolve_binary(&self.data));
        if let (Some(source_dir), Some(bin)) = (info.db.data_dir.clone().filter(|_| !info.db.databases.is_empty()), binary) {
            if info.db.family == crate::importing::laragon::DbEngineFamily::Mariadb {
                p.push("Stopping MySQL to import databases…");
                let was_running = self.supervisor.status("mariadb").is_some_and(|s| s.state == crate::services::supervisor::State::Running);
                // Not running — fine.
                let _ = self.supervisor.stop("mariadb").await;
                let target = crate::engine::mariadb_files(&self.data, &bin).2.to_string_lossy().into_owned();
                let (family, sink) = (info.db.family, p.clone());
                let res = tokio::task::spawn_blocking(move || {
                    crate::importing::laragon::copy_laragon_mysql_data(&source_dir, &target, family, crate::importing::laragon::DbEngineFamily::Mariadb, &mut |m: &str| sink.push(m))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
                match res {
                    Ok(r) if r.copied => databases = r.databases,
                    Ok(r) => db_note = r.reason,
                    Err(e) => db_note = Some(e),
                }
                if was_running {
                    if let Err(e) = self.supervisor.start_up("mariadb").await {
                        tracing::warn!("laragon import: MySQL did not start again: {e}");
                    }
                }
            } else {
                // MySQL → MariaDB: dump from Laragon, then import into EnvKit, one server at a time.
                let source = ImportDbSource { label: "Laragon".into(), mysqld: info.db.mysqld.clone().into_iter().collect(), where_: None };
                let stop = self.import_port_owner(self.config.get().ports.mysql, &source.mysqld).await == MysqlPortOwner::Envkit;
                let db = info.db.clone();
                let opts = crate::importing::laragon_db::laragon_dump_options(&db);
                let dumped = self
                    .dump_import_source("laragon-dbimport", move |tmp, prog| crate::importing::laragon_db::dump_laragon_databases(&db, tmp, prog, &opts), stop, p)
                    .await;
                let res = self.import_dumped_databases(&dumped, &source, p).await;
                self.remove_import_temp_dir(&dumped);
                databases = res.databases;
                db_note = join_notes(&[res.db_note, res.existing_note]);
            }
            if let Some(n) = &db_note {
                p.push(&format!("Databases: {n}"));
            }
        }
        (installed, databases, db_note)
    }

    /// `migrateFromXampp`: every htdocs project and vhost becomes a site (hostnames and aliases
    /// kept where EnvKit accepts them), missing runtimes are installed, XAMPP's PHP extensions
    /// are enabled and — unless `import_databases` is false — its databases are read from
    /// XAMPP's own mysqld (read-only) and imported. Database problems are `dbNote`.
    pub async fn migrate_from_xampp(&self, root: Option<&str>, import_databases: bool) -> Result<Value, String> {
        use crate::importing::xampp_db::{plan_xampp_db_move, xampp_mysql_port, xampp_server_is_live, XamppDbMoveInput, XamppDbRoute};
        self.ensure_web_server_installed()?;
        let p = Progress::default();
        let root = root.map(str::trim).filter(|r| !r.is_empty()).map(str::to_string);
        let info = tokio::task::spawn_blocking(move || crate::importing::xampp::detect_xampp(root.as_deref())).await.map_err(|e| e.to_string())?;
        if !info.found || info.htdocs.is_none() {
            // No path in the message: a rejected call reaches error telemetry.
            return Err(crate::importing::xampp::XAMPP_NOT_FOUND.into());
        }
        p.push(&crate::importing::xampp::xampp_detected_line(&info));

        let mut existing = self.existing_root_keys();
        let (mut added, mut skipped) = (vec![], vec![]);
        for (i, site) in info.sites.iter().enumerate() {
            p.push(&format!("Importing {} ({}/{})…", site.name, i + 1, info.sites.len()));
            let Some(name) = self.register_import_site(Path::new(&site.root), &site.name, &mut existing).await else {
                skipped.push(site.name.clone());
                continue;
            };
            self.apply_imported_hostnames(&name, site.hostname.as_deref(), &site.aliases).await;
            added.push(name);
        }

        // Nothing of XAMPP's is stopped until the ports say whose servers they are.
        let (mut db_note, mut info_note, mut databases) = (None::<String>, None::<String>, vec![]);
        let mut dumped = None;
        if import_databases && !info.db.databases.is_empty() {
            let xampp_port = xampp_mysql_port(&info.db);
            let mysqld: Vec<String> = info.db.mysqld.clone().into_iter().collect();
            let db = info.db.clone();
            let live = tokio::task::spawn_blocking(move || xampp_server_is_live(&db, xampp_port)).await.unwrap_or(false);
            let plan = plan_xampp_db_move(XamppDbMoveInput {
                xampp_live: live,
                xampp_port,
                xampp_port_owner: self.import_port_owner(xampp_port, &mysqld).await,
                envkit_port_owner: self.import_port_owner(self.config.get().ports.mysql, &mysqld).await,
            });
            if plan.route == XamppDbRoute::Refuse {
                db_note = plan.note;
            } else {
                let db = info.db.clone();
                dumped = Some(
                    self.dump_import_source(
                        "xampp-dbimport",
                        move |tmp, prog| crate::importing::xampp_db::dump_xampp_databases(&db, &tmp.to_string_lossy(), prog),
                        plan.stop_envkit_mysql,
                        &p,
                    )
                    .await,
                );
            }
        }

        // Runtimes before extensions, so the extensions land in the PHP just installed. No
        // port reclaim: XAMPP's servers are never force-stopped.
        let installed = self
            .install_missing_import_runtimes(info.php.version.as_deref(), crate::importing::laragon::source_has_database_server(&info.db), &p, false)
            .await;
        p.push("Importing PHP extensions from XAMPP…");
        let php_extensions = self.enable_imported_php_extensions(&info.php.extensions).await;

        if let Some(d) = &dumped {
            if !self.mysql_installed() {
                db_note = Some(NO_MYSQL.into());
            } else {
                let source = ImportDbSource { label: "XAMPP".into(), mysqld: info.db.mysqld.clone().into_iter().collect(), where_: None };
                let res = self.import_dumped_databases(d, &source, &p).await;
                databases = res.databases;
                db_note = res.db_note;
                info_note = res.existing_note;
            }
            self.remove_import_temp_dir(d);
        }
        let shown = join_notes(&[db_note, info_note]);
        if let Some(n) = &shown {
            p.push(&format!("Databases: {n}"));
        }

        p.push("Applying configuration…");
        self.apply_all().await?;
        p.push("Provisioning hosts & SSL certificates…");
        let _ = self.hosts_sync().await;
        p.push("Done.");
        let mut out = json!({
            "added": added, "skipped": skipped, "phpExtensions": php_extensions, "databases": databases,
            "installedVersions": installed, "sites": self.sites_value(), "progress": p.lines(),
        });
        if let Some(n) = shown {
            out["dbNote"] = json!(n);
        }
        Ok(out)
    }

    /// `migrateFromWamp`: every vhost and www project becomes a site (custom hostnames kept, a
    /// vhost's FCGI PHP pinned when EnvKit has it), missing runtimes are installed, the active
    /// PHP's extensions enabled and — unless `import_databases` is false — the databases of
    /// every engine (MySQL and MariaDB side by side) are read and imported into EnvKit's one
    /// server. Database problems are `dbNote`; nothing in the WampServer folder changes.
    pub async fn migrate_from_wamp(&self, root: Option<&str>, import_databases: bool) -> Result<Value, String> {
        use crate::importing::wamp_db::{dump_wamp_databases, plan_wamp_db_move, wamp_duplicates_note, wamp_server_is_live, WampDbMoveInput};
        self.ensure_web_server_installed()?;
        let p = Progress::default();
        let root = root.map(str::trim).filter(|r| !r.is_empty()).map(str::to_string);
        let info = tokio::task::spawn_blocking(move || crate::importing::wamp::detect_wamp(root.as_deref())).await.map_err(|e| e.to_string())?;
        if !info.found || info.www.is_none() {
            return Err(crate::importing::wamp::WAMP_NOT_FOUND.into());
        }
        p.push(&crate::importing::wamp::wamp_detected_line(&info));

        // FCGI PHP pins wait until after the runtime install: the PHP a vhost asks for may be
        // the one this import installs. Skipped sites are never re-pinned, only noted.
        let mut want_php: Vec<(String, String, String)> = vec![];
        let mut skipped_php: Vec<(String, String)> = vec![];
        let mut existing = self.existing_root_keys();
        let (mut added, mut skipped) = (vec![], vec![]);
        for (i, w) in info.sites.iter().enumerate() {
            let site = &w.site;
            p.push(&format!("Importing {} ({}/{})…", site.name, i + 1, info.sites.len()));
            let host_or = |fallback: &str| site.hostname.clone().or_else(|| site.aliases.first().cloned()).unwrap_or_else(|| fallback.to_string());
            let Some(name) = self.register_import_site(Path::new(&site.root), &site.name, &mut existing).await else {
                skipped.push(site.name.clone());
                if let Some(v) = &w.php_version {
                    skipped_php.push((host_or(&site.name), v.clone()));
                }
                continue;
            };
            self.apply_imported_hostnames(&name, site.hostname.as_deref(), &site.aliases).await;
            if let Some(v) = &w.php_version {
                want_php.push((name.clone(), host_or(&name), v.clone()));
            }
            added.push(name);
        }

        // Per engine, decide BEFORE stopping anything.
        let (mut notes, mut info_notes): (Vec<String>, Vec<String>) = (vec![], vec![]);
        let mut dumped = crate::importing::laragon_db::DumpResult::default();
        let mut temp_dumps = vec![];
        let mut read_engines: Vec<(&'static str, u16)> = vec![];
        let engines: Vec<_> = info.dbs.iter().filter(|d| !d.db.databases.is_empty()).cloned().collect();
        let envkit_port = self.config.get().ports.mysql;
        if import_databases && !engines.is_empty() {
            if let Some(n) = wamp_duplicates_note(&info.dbs) {
                info_notes.push(n);
            }
            for db in engines {
                let label = db.engine.label();
                let mysqld: Vec<String> = db.db.mysqld.clone().into_iter().collect();
                let probe = db.clone();
                let live = tokio::task::spawn_blocking(move || wamp_server_is_live(&probe)).await.unwrap_or(false);
                let plan = plan_wamp_db_move(WampDbMoveInput {
                    engine: db.engine,
                    live,
                    port: db.port,
                    port_owner: self.import_port_owner(db.port, &mysqld).await,
                    envkit_port_owner: self.import_port_owner(envkit_port, &mysqld).await,
                });
                if plan.route == crate::importing::xampp_db::XamppDbRoute::Refuse {
                    notes.extend(plan.note);
                    continue;
                }
                let version = db.db.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
                p.push(&format!("Reading WampServer's {label}{version} databases…"));
                let (wroot, install_dir, port) = (info.root.clone(), info.install_dir.clone(), db.port);
                let tmp_name = format!("wamp-dbimport-{}", db.engine.as_str());
                let res = self
                    .dump_import_source(
                        &tmp_name,
                        move |tmp, prog| {
                            let rebase = |v: &str| crate::importing::wamp::rebase_wamp_path(v, &wroot, install_dir.as_deref(), &Default::default());
                            dump_wamp_databases(&db, &tmp.to_string_lossy(), &rebase, prog)
                        },
                        plan.stop_envkit_mysql,
                        &p,
                    )
                    .await;
                if !res.dumps.is_empty() {
                    read_engines.push((label, port));
                }
                dumped.dumps.extend(res.dumps.iter().cloned());
                dumped.failed.extend(res.failed.iter().map(|f| crate::importing::laragon_db::FailedDb { db: format!("{} ({label})", f.db), error: f.error.clone() }));
                if let Some(n) = &res.note {
                    notes.push(format!("{label}: {n}"));
                }
                temp_dumps.push(res);
            }
        }

        // Runtimes before extensions and pins. No port reclaim: WampServer's servers are
        // never force-stopped.
        let has_db = info.dbs.iter().any(|d| crate::importing::laragon::source_has_database_server(&d.db));
        let installed = self.install_missing_import_runtimes(info.php.version.as_deref(), has_db, &p, false).await;
        let php_note = self.pin_imported_php(&want_php, "WampServer", &skipped_php).await;
        p.push("Importing PHP extensions from WampServer…");
        let php_extensions = self.enable_imported_php_extensions(&info.php.extensions).await;

        let mut databases = vec![];
        if !dumped.dumps.is_empty() || !dumped.failed.is_empty() {
            if !self.mysql_installed() {
                for d in &dumped.dumps {
                    let _ = std::fs::remove_file(&d.file);
                }
                notes.push(NO_MYSQL.into());
            } else {
                let source = ImportDbSource {
                    label: "WampServer".into(),
                    mysqld: info.dbs.iter().filter_map(|d| d.db.mysqld.clone()).collect(),
                    where_: Some(crate::importing::wamp::WAMP_STOP_WHERE.into()),
                };
                let res = self.import_dumped_databases(&dumped, &source, &p).await;
                databases = res.databases;
                notes.extend(res.db_note);
                info_notes.extend(res.existing_note);
                // Everything lands in EnvKit's one MySQL: say which DB_PORT to change.
                for (label, port) in read_engines.iter().filter(|(_, port)| *port != envkit_port) {
                    info_notes.push(crate::importing::wamp::wamp_db_port_note(label, *port, envkit_port));
                }
            }
        }
        for d in &temp_dumps {
            self.remove_import_temp_dir(d);
        }
        let all: Vec<Option<String>> = notes.into_iter().chain(info_notes).map(Some).collect();
        let db_note = join_notes(&all);
        if let Some(n) = &db_note {
            p.push(&format!("Databases: {n}"));
        }

        p.push("Applying configuration…");
        self.apply_all().await?;
        p.push("Provisioning hosts & SSL certificates…");
        let _ = self.hosts_sync().await;
        p.push("Done.");
        let mut out = json!({
            "added": added, "skipped": skipped, "phpExtensions": php_extensions, "databases": databases,
            "installedVersions": installed, "sites": self.sites_value(), "progress": p.lines(),
        });
        if let Some(n) = db_note {
            out["dbNote"] = json!(n);
        }
        if let Some(n) = php_note {
            out["note"] = json!(n);
        }
        Ok(out)
    }
}

/// The note when databases were read but EnvKit has no server to put them in.
const NO_MYSQL: &str = "EnvKit has no MySQL installed to import into — install it from Services and retry.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_names_are_made_valid() {
        assert_eq!(site_name_for(Path::new("/www/Shop")).as_deref(), Some("shop"));
        assert_eq!(site_name_for(Path::new("/www/my_app.v2")).as_deref(), Some("my-app-v2"));
        assert_eq!(site_name_for(Path::new("/www/--x--")).as_deref(), Some("x"));
        assert_eq!(site_name_for(Path::new("/www/___")), None);
        assert_eq!(site_name_for(Path::new("/www/ça va")).as_deref(), Some("a-va"));
        assert!(site_name_for(Path::new(&format!("/www/{}", "a".repeat(100)))).is_some_and(|n| n.len() == 63));
    }
}

#[cfg(test)]
mod web_server_tests {
    #[test]
    fn the_message_keeps_the_prefix_the_error_reporter_filters_on() {
        assert!(super::missing_web_server_message().starts_with("Install a web server first"));
    }

    /// #244, verbatim: "When creating a new project from a blueprint (`New project → From
    /// blueprint…`), EnvKit requires **nginx** to be installed, even if the **active web server
    /// is Apache**."
    #[cfg(windows)]
    #[test]
    fn blueprint_with_apache_selected_and_installed_needs_no_nginx() {
        use crate::services::web_server::precondition_error;
        let missing = super::missing_web_server_message;
        assert_eq!(precondition_error("apache", &["apache"], missing), None);
        assert_eq!(precondition_error("caddy", &["caddy", "nginx"], missing), None);
        assert_eq!(precondition_error("frankenphp", &["frankenphp"], missing), None);
        assert_eq!(precondition_error("nginx", &["nginx"], missing), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_selected_server_that_is_not_installed_says_which_to_switch_to() {
        use crate::services::web_server::precondition_error;
        let missing = super::missing_web_server_message;
        assert_eq!(precondition_error("nginx", &[], missing), Some(super::missing_web_server_message()));
        let e = precondition_error("nginx", &["apache"], missing).unwrap();
        assert_eq!(e, "Nginx is the selected web server, but it is not installed. Switch the web server to Apache in Settings → Web server (or install Nginx from Services), then add or share a site.");
        assert!(crate::app::error_report::is_benign(&e));
        let e = precondition_error("apache", &["nginx", "caddy"], missing).unwrap();
        assert!(e.starts_with("Apache is the selected web server") && e.contains("Switch the web server to Nginx or Caddy"));
    }
}
