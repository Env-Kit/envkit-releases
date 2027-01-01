//! One-click Laravel on the engine: a new project made, configured, migrated and served in one
//! go (`create_laravel_app`), and an existing one prepared (`laravel_prepare_plan` /
//! `laravel_prepare`). The pure parts are in `laravel_setup.rs`. Each step's progress line
//! starts with `[step:<id>]` so the dialog can tick its checklist; a failure names the step and
//! rolls back what the flow made (its folder, site and database; for a prepare its .env and
//! database), never anything that was there before.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::Engine;
use crate::sites::laravel_setup::{self as ls, step, Db};
use crate::services::supervisor::State;

/// A failed step: which one, and why.
fn at(step: &str, e: String) -> String {
    if e == crate::sites::create_op::CANCELLED {
        return e;
    }
    let label = match step {
        step::PHP => "Installing PHP",
        step::COMPOSER => "Installing Composer",
        step::DATABASE => "Database",
        step::NODE => "Installing Node.js",
        step::CREATE => "composer create-project",
        step::INSTALL => "composer install",
        step::ENV => "Writing .env",
        step::KEY => "php artisan key:generate",
        step::MIGRATE => "php artisan migrate",
        step::ASSETS => "npm run build",
        step::STORAGE => "php artisan storage:link",
        _ => "Serving the site",
    };
    format!("{label} failed: {}", ls::step_error(e))
}

/// Options of a new project from the dialog.
pub struct NewLaravel<'a> {
    pub name: &'a str,
    pub starter_kit: Option<&'a str>,
    pub database: Db,
    pub php: Option<&'a str>,
    pub target_dir: Option<&'a str>,
    /// The user's own MySQL server (DBngin, Laragon, a service…) instead of EnvKit's MariaDB:
    /// nothing is installed or started; EnvKit logs in with PHP's PDO before anything is made
    /// and creates the database there (never dropped on a roll-back).
    pub external: Option<ExternalDb>,
}

/// A database server EnvKit doesn't run, from the dialog's "Use my own MySQL".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDb {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// The database name the user typed; None: one made from the site name.
    pub database: Option<String>,
}

/// What the one-click flow does about the database server: nothing to install (the user's own
/// server, or SQLite in a file), or install and start EnvKit's `service`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DbServer<'a> {
    /// The user's own MySQL: EnvKit installs and starts nothing.
    Own,
    /// SQLite: a file in the app, no server.
    File,
    /// EnvKit's server (`mariadb` / `postgres`), installed and started when missing.
    Envkit(&'a str),
}

/// Which [`DbServer`] a new project uses: the user's own server only applies to MySQL.
pub(crate) fn db_server(database: Db, external: Option<&ExternalDb>) -> DbServer<'static> {
    match (database, external) {
        (Db::Mysql, Some(_)) => DbServer::Own,
        _ => database.service().map(DbServer::Envkit).unwrap_or(DbServer::File),
    }
}

/// The .env DB_* values for the user's own server: its host, port, user and password, and the
/// database it named or (none) `fallback` (made from the site name).
pub(crate) fn own_db_env(x: &ExternalDb, fallback: &str) -> (String, u16, String, String, String) {
    (x.host.clone(), x.port, x.user.clone(), x.password.clone(), x.database.clone().unwrap_or_else(|| fallback.to_string()))
}

impl ExternalDb {
    /// `{ host?, port, user?, password? }` from the dialog: host 127.0.0.1 and user root when left out.
    pub fn from_params(v: &Value) -> Result<ExternalDb, String> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let port = v.get("port").and_then(|p| p.as_u64().or_else(|| p.as_str().and_then(|s| s.trim().parse().ok())));
        let port = port.filter(|p| (1..=65535).contains(p)).ok_or("Your MySQL's port must be a number from 1 to 65535.")? as u16;
        let host = text("host").unwrap_or_else(|| "127.0.0.1".into());
        if host.chars().any(|c| c.is_whitespace() || c == '"' || c == '#') {
            return Err(format!("{host:?} is not a host name."));
        }
        let user = text("user").unwrap_or_else(|| "root".into());
        // The password is written to .env as given (it may hold spaces; patch_env quotes it).
        let password = v.get("password").and_then(Value::as_str).unwrap_or("").to_string();
        let database = text("database");
        if let Some(d) = &database {
            crate::databases::db::validate_name(d)?;
        }
        Ok(ExternalDb { host, port, user, password, database })
    }
}

impl Engine {
    fn step(&self, id: &str, text: &str) {
        self.say(&ls::step_line(id, text));
    }

    pub(crate) fn installed_php(&self) -> Vec<String> {
        self.php_versions_all().into_iter().map(|(v, _)| v).collect()
    }

    pub(crate) fn service_running(&self, id: &str) -> bool {
        self.supervisor.status(id).map(|s| s.state) == Some(State::Running)
    }

    /// Installs a catalog service (its progress as this step's lines) unless it is there.
    pub(crate) async fn ensure_installed(&self, step_id: &str, id: &str, label: &str) -> Result<bool, String> {
        let installed = if id == "nodejs" { crate::services::node_runtime::bin_dir(&self.data).is_some() } else { self.service_installed(id) };
        if installed {
            return Ok(false);
        }
        self.install_step(step_id, id, label).await?;
        Ok(true)
    }

    /// Installs the newest `id` this build offers (next to any installed version), its progress
    /// as this step's lines.
    async fn install_step(&self, step_id: &str, id: &str, label: &str) -> Result<(), String> {
        self.step(step_id, &format!("Installing {label}…"));
        let sink = crate::base::progress::current();
        let sid = step_id.to_string();
        let report: super::InstallReport = std::sync::Arc::new(move |m: &str, p: Option<f64>| {
            if let Some(s) = &sink {
                s.send(&ls::step_line(&sid, m), p);
            }
        });
        Box::pin(self.install_service_with(id, None, report)).await?;
        Ok(())
    }

    /// Starts a service unless it runs.
    pub(crate) async fn ensure_running(&self, step_id: &str, id: &str, label: &str) -> Result<(), String> {
        if self.service_running(id) {
            return self.want_up(id).await;
        }
        self.step(step_id, &format!("Starting {label}…"));
        // A missing Visual C++ runtime (Windows) is installed and the start tried again.
        let st = self.start_service_healing(id, false).await?;
        if st.state != State::Running {
            return Err(st.reason.unwrap_or_else(|| format!("{label} did not start")));
        }
        Ok(())
    }

    /// The web server and the default PHP pool running (a site on another PHP version has its
    /// pool started by set_site_php).
    pub(crate) async fn ensure_serving(&self) -> Result<(), String> {
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.ensure_running(step::SITE, web, web).await?;
        if !matches!(web, "frankenphp") {
            self.ensure_running(step::SITE, "php", "PHP").await?;
        }
        Ok(())
    }

    /// [`crate::sites::framework::mysql_login_check`] on one PHP version, off the async threads.
    async fn external_mysql_login(&self, php: &str, x: &ExternalDb, create: Option<&str>) -> Result<bool, String> {
        let (bin, ini) = self.php_cli(Some(php))?;
        let cwd = self.data.root().to_path_buf();
        let (x, create) = (x.clone(), create.map(str::to_string));
        tokio::task::spawn_blocking(move || crate::sites::framework::mysql_login_check(&bin, ini.as_deref(), &cwd, &x.host, x.port, &x.user, &x.password, create.as_deref()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// `php artisan <args>` in `app` on one PHP version, off the async threads. For creating and
    /// preparing a project, on the .env that was just written: without the site's own variables,
    /// which could name another file or database.
    async fn artisan_on(&self, app: &Path, php: Option<&str>, args: &[&str]) -> Result<String, String> {
        let (bin, ini) = self.php_cli(php)?;
        let (app, args): (PathBuf, Vec<String>) = (app.to_path_buf(), args.iter().map(|a| a.to_string()).collect());
        tokio::task::spawn_blocking(move || crate::sites::framework::artisan_once(&bin, ini.as_deref(), &app, &args, &Default::default())).await.map_err(|e| e.to_string())?
    }

    /// The .env values for EnvKit's servers: (host, port, user, password) of `db`.
    pub(crate) fn db_credentials(&self, db: Db) -> (String, u16, String, String) {
        let ports = self.config.get().ports;
        match db {
            Db::Pgsql => ("127.0.0.1".into(), ports.postgres, "postgres".into(), String::new()),
            _ => ("127.0.0.1".into(), ports.mysql, "root".into(), crate::databases::db::root_password_for(ports.mysql).unwrap_or_default()),
        }
    }

    /// A MySQL server that isn't EnvKit's listening on the MySQL port (DBngin, Laragon, a
    /// Windows service…): (port, its program) for "Use my own MySQL". None when the port is
    /// free, EnvKit's own MariaDB/MySQL holds it, or the probe failed.
    pub(crate) fn external_mysql(&self) -> Option<(u16, Option<PathBuf>)> {
        let port = self.config.get().ports.mysql;
        let envkit_platform::PortState::InUse { pids } = self.platform.port_state(port) else { return None };
        let exes: Vec<(u32, Option<PathBuf>)> = pids.iter().filter(|p| **p != 0).map(|p| (*p, self.platform.process_exe(*p).ok().flatten())).collect();
        let root = self.data.root();
        let foreign = !exes.is_empty() && exes.iter().all(|(pid, e)| e.as_deref().is_some_and(|e| !crate::services::port_holder::is_envkits(&*self.platform, root, *pid, e)));
        foreign.then(|| (port, exes.into_iter().find_map(|(_, e)| e)))
    }

    fn mailpit_smtp(&self) -> Option<u16> {
        self.service_installed("mailpit").then(|| self.config.get().ports.mailpit_smtp)
    }

    /// Makes `name` on `service` unless it exists; true when this call made it.
    pub(crate) async fn ensure_database(&self, service: &str, name: &str) -> Result<bool, String> {
        let list = self.db("list", service, None).await?;
        if service == "mariadb" {
            let (data, ports) = (self.data.clone(), self.config.get().ports.clone());
            tokio::task::spawn_blocking(move || crate::databases::root_tcp::ensure(&data, &ports)).await.map_err(|e| e.to_string())??;
        }
        if list.as_array().is_some_and(|a| a.iter().any(|d| d == name)) {
            return Ok(false);
        }
        self.db("create", service, Some(name)).await?;
        Ok(true)
    }

    /// [`Self::ensure_database`] for a new project: a database of that name that already holds
    /// tables (another app's, or one left by a removed site) is refused before the download and
    /// build, since migrate would stop on its first table
    /// (`relation "users" already exists`). An empty one is used. When the tables can't be
    /// counted, it goes on as before.
    pub(crate) async fn ensure_new_project_database(&self, service: &str, name: &str) -> Result<bool, String> {
        if self.ensure_database(service, name).await? {
            return Ok(true);
        }
        let (data, ports, engine, db) = (self.data.clone(), self.config.get().ports.clone(), service.to_string(), name.to_string());
        match tokio::task::spawn_blocking(move || crate::databases::db::table_count(&data, &ports, &engine, &db)).await.map_err(|e| e.to_string())? {
            Ok(0) => Ok(false),
            Ok(n) => Err(crate::databases::db::db_has_tables_message(service, name, n)),
            Err(e) => {
                tracing::warn!("new project database {name}: tables not counted: {e}");
                Ok(false)
            }
        }
    }

    /// What the New Laravel project dialog shows before it starts: the PHP versions (and the
    /// one it would pick), and what is installed and running.
    pub fn laravel_create_plan(&self) -> Value {
        let php = self.installed_php();
        let suggested = ls::pick_new_project_php(&php);
        let db = |id: &str| json!({ "installed": self.service_installed(id), "running": self.service_running(id) });
        let external = self.external_mysql().map(|(port, exe)| {
            json!({ "port": port, "program": exe.as_ref().and_then(|e| e.file_name()).map(|n| n.to_string_lossy().into_owned()), "path": exe })
        });
        json!({
            "externalMysql": external,
            "php": { "installed": php, "suggested": suggested, "willInstall": suggested.is_none() },
            "composer": self.composer_status()["installed"] == true,
            "databases": { "mysql": db("mariadb"), "pgsql": db("postgres"), "sqlite": { "installed": true, "running": true } },
            "mailpit": self.service_installed("mailpit"),
            "node": crate::services::node_runtime::bin_dir(&self.data).is_some(),
            "webServer": crate::services::web_server::unit(&self.config.get().web_server),
        })
    }

    /// Sites → New project → Laravel, all of it: PHP, Composer, the database server (and Node
    /// for a starter kit) installed and started when missing, `composer create-project`, the
    /// .env for EnvKit's servers (APP_URL, DB_*, Mailpit), the database, key:generate, migrate,
    /// the frontend built when Node is there, then served from public/ on the chosen PHP.
    /// Runs inside `with_create`; a failure rolls back the folder, site and database it made.
    pub async fn create_laravel_app(&self, o: NewLaravel<'_>) -> Result<Value, String> {
        let r = Box::pin(self.create_laravel_steps(&o)).await;
        if let Err(e) = &r {
            if let Some(op) = crate::sites::create_op::current().filter(|op| !op.cancelled() && e != crate::sites::create_op::CANCELLED) {
                self.say("Rolling back…");
                for c in self.roll_back_create(&op).await {
                    tracing::warn!("laravel create roll-back: {c}");
                }
            }
        }
        r
    }

    async fn create_laravel_steps(&self, o: &NewLaravel<'_>) -> Result<Value, String> {
        let (pkg, version) = match o.starter_kit.map(str::trim).filter(|k| !k.is_empty()) {
            Some(kit) => crate::sites::laravel_create::starter_kit_create_args(kit)?,
            None => ("laravel/laravel".to_string(), None),
        };
        // Refusals before anything is installed or made.
        let site_name = crate::sites::laravel_create::safe_project_name(o.name).to_lowercase();
        if site_name.is_empty() {
            return Err("Project name is required".into());
        }
        crate::settings::config::validate_site_name(&site_name).map_err(|e| e.to_string())?;
        if self.config.get().sites.iter().any(|s| s.name == site_name) {
            return Err(format!("A site named \"{site_name}\" already exists."));
        }
        let projects = self.create_projects_dir(o.target_dir)?;
        if projects.join(crate::sites::laravel_create::safe_project_name(o.name)).exists() {
            return Err(format!("Folder already exists: {}", projects.join(crate::sites::laravel_create::safe_project_name(o.name)).display()));
        }

        // PHP: the one asked for, else the newest the newest Laravel supports; none = install.
        self.step(step::PHP, "Checking PHP…");
        let mut php = o.php.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        if let Some(v) = &php {
            if !self.installed_php().contains(v) {
                return Err(format!("PHP {v} is not installed."));
            }
        }
        if php.is_none() {
            php = ls::pick_new_project_php(&self.installed_php());
        }
        if php.is_none() {
            // None installed, or only versions older than Laravel needs (a distribution's PHP
            // 8.1): the dialog said EnvKit installs the newest PHP, so install it next to them.
            // Where this build has no PHP download (Linux: the distribution's packages provide
            // PHP), say what to install instead.
            if crate::services::installer::offered_versions("php").is_empty() {
                return Err(ls::NO_NEW_PHP_MESSAGE.to_string());
            }
            self.install_step(step::PHP, "php", "PHP").await.map_err(|e| at(step::PHP, e))?;
            php = ls::pick_new_project_php(&self.installed_php());
        }
        let php = php.ok_or_else(|| at(step::PHP, "no installed PHP is 8.2 or newer — install a newer PHP from Services → PHP.".into()))?;
        self.step(step::PHP, &format!("PHP {php}"));

        if self.composer_status()["installed"] != true {
            self.step(step::COMPOSER, "Installing Composer…");
            self.composer_install().await.map_err(|e| at(step::COMPOSER, e))?;
        }
        self.step(step::COMPOSER, "Composer ready");

        // The web server that will serve it, and the database server.
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.ensure_installed(step::SITE, web, web).await.map_err(|e| at(step::SITE, e))?;
        let external = o.external.as_ref().filter(|_| db_server(o.database, o.external.as_ref()) == DbServer::Own);
        if let Some(x) = external {
            // Log in now, before anything is made: a wrong password is a dialog fix, not a
            // half-made project with a broken .env.
            self.step(step::DATABASE, &format!("Logging in to your MySQL at {}:{}…", x.host, x.port));
            match self.external_mysql_login(&php, x, None).await {
                Ok(true) => self.step(step::DATABASE, &format!("Your own MySQL at {}:{} (logged in as {})", x.host, x.port, x.user)),
                Ok(false) => self.step(step::DATABASE, &format!("Your own MySQL at {}:{} (login not checked: this PHP has no pdo_mysql)", x.host, x.port)),
                Err(e) => return Err(at(step::DATABASE, external_login_error(x, &e))),
            }
        } else if let Some(svc) = o.database.service() {
            self.ensure_installed(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
            self.ensure_running(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
        }
        if o.starter_kit.is_some_and(|k| !k.trim().is_empty()) {
            self.ensure_installed(step::NODE, "nodejs", "Node.js").await.map_err(|e| at(step::NODE, e))?;
        }

        self.step(step::CREATE, &format!("composer create-project {pkg}…"));
        let (target, site_name) = self.composer_scaffold_on(o.name, &pkg, version, "artisan", "Laravel", o.target_dir, Some(&php)).await.map_err(|e| at(step::CREATE, e))?;
        if cfg!(windows) && crate::sites::laravel_create::strip_pail(&target) {
            self.step(step::CREATE, "Removed Pail from the dev script (needs pcntl, which PHP on Windows lacks).");
        }

        // .env: create-project copied .env.example and set APP_KEY; EnvKit's servers go in.
        self.step(step::ENV, "Writing .env…");
        let host = format!("{site_name}.{}", self.config.get().tld);
        let (db_host, db_port, db_user, db_password, db_name) = match external {
            Some(x) => own_db_env(x, &crate::databases::db::name_for_site(&site_name)),
            None => {
                let (h, p, u, pw) = self.db_credentials(o.database);
                (h, p, u, pw, crate::databases::db::name_for_site(&site_name))
            }
        };
        let mail = self.mailpit_smtp();
        let env_path = target.join(".env");
        if !env_path.is_file() {
            let example = target.join(".env.example");
            std::fs::copy(&example, &env_path).map_err(|e| at(step::ENV, format!("{}: {e}", example.display())))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let mut entries = ls::env_entries(&ls::EnvTarget {
            app_url: &self.https_url(&host), db: o.database, db_host: &db_host, db_port, db_name: &db_name, db_user: &db_user, db_password: &db_password,
            mail: mail.map(|p| ("127.0.0.1", p)),
        });
        entries.extend(ls::driver_fixes(&content));
        let (text, _) = ls::patch_env(&content, &entries);
        std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;

        // The database.
        match o.database.service() {
            // On the user's server: made here (any Laravel version), never dropped on a roll-back.
            Some(_) if external.is_some() => {
                if let Some(x) = external {
                    match self.external_mysql_login(&php, x, Some(&db_name)).await {
                        Ok(true) => self.step(step::DATABASE, &format!("Database {db_name} on your MySQL")),
                        Ok(false) => self.step(step::DATABASE, &format!("Database {db_name} (made by migrate)")),
                        Err(e) => return Err(at(step::DATABASE, external_login_error(x, &e))),
                    }
                }
            }
            Some(svc) => {
                self.step(step::DATABASE, &format!("Creating database {db_name}…"));
                if self.ensure_new_project_database(svc, &db_name).await.map_err(|e| at(step::DATABASE, e))? {
                    if let Some(op) = crate::sites::create_op::current() {
                        op.record_database_on(svc, &db_name);
                    }
                }
            }
            None => {
                let file = target.join("database").join("database.sqlite");
                if !file.exists() {
                    std::fs::create_dir_all(target.join("database")).and_then(|_| std::fs::write(&file, b"")).map_err(|e| at(step::DATABASE, e.to_string()))?;
                }
                self.step(step::DATABASE, "SQLite: database/database.sqlite");
            }
        }

        if ls::app_key_missing(&std::fs::read_to_string(&env_path).unwrap_or_default()) {
            self.step(step::KEY, "php artisan key:generate…");
            self.artisan_on(&target, Some(&php), &["key:generate", "--force", "--no-interaction"]).await.map_err(|e| at(step::KEY, e))?;
        }
        self.step(step::KEY, "Application key set");

        // On the user's own server a failed migrate (a password, a stopped server) keeps the app:
        // the .env is the thing to fix, not a reason to delete the project.
        let mut warnings: Vec<String> = vec![];
        self.step(step::MIGRATE, "php artisan migrate…");
        if let Err(e) = self.artisan_on(&target, Some(&php), &["migrate", "--force", "--no-interaction"]).await {
            if external.is_none() || e == crate::sites::create_op::CANCELLED {
                return Err(at(step::MIGRATE, e));
            }
            tracing::warn!("laravel create migrate on own MySQL: {e}");
            warnings.push(external_migrate_warning(&e));
            self.step(step::MIGRATE, "Not migrated — check DB_* in .env, then run php artisan migrate.");
        }

        // The frontend: only with Node, and a failure never undoes a working app.
        match crate::services::node_runtime::bin_dir(&self.data).filter(|_| target.join("package.json").is_file()) {
            Some(node) => {
                self.step(step::ASSETS, "npm install…");
                let built = match self.run_node_tool(&node, &target, "npm", &["install", "--no-audit", "--no-fund"].map(String::from)).await {
                    Ok(()) => {
                        self.step(step::ASSETS, "npm run build…");
                        self.run_node_tool(&node, &target, "npm", &["run", "build"].map(String::from)).await
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = built {
                    if e == crate::sites::create_op::CANCELLED {
                        return Err(e);
                    }
                    tracing::warn!("laravel create assets: {e}");
                    warnings.push(format!("The frontend was not built ({e}). Run npm install and npm run build in the project."));
                    self.step(step::ASSETS, "The frontend was not built — run npm install && npm run build later.");
                }
            }
            None => self.step(step::ASSETS, "Skipped (no Node.js or no package.json)"),
        }

        self.step(step::SITE, &format!("Serving {}…", self.https_url(&host)));
        self.link_scaffold(&site_name, &target, "public").await.map_err(|e| at(step::SITE, e))?;
        let default_php = self.installed_php().last().cloned();
        if default_php.as_deref() != Some(php.as_str()) {
            self.set_site_php(&site_name, Some(&php)).await.map_err(|e| at(step::SITE, e))?;
        }
        let (crt, key) = crate::os::ca::site_cert_paths(&self.data, &site_name);
        if let Err(e) = crate::sites::laravel_create::apply_env(&target, &self.https_url(&self.site_hostname(&site_name)), &crt, &key) {
            tracing::warn!("new Laravel project .env: {e}");
        }
        // APP_URL is the URL the site really answers on (with the HTTPS port when it isn't 443).
        let url = self.site_field(&site_name, "url");
        if let Ok(content) = std::fs::read_to_string(&env_path) {
            let (text, changed) = ls::patch_env(&content, &[("APP_URL".to_string(), url.trim_end_matches('/').to_string())]);
            if !changed.is_empty() {
                let _ = std::fs::write(&env_path, text);
            }
        }
        self.ensure_serving().await.map_err(|e| at(step::SITE, e))?;
        self.say("Done");
        Ok(json!({
            "sites": self.sites_json(&self.config.get()),
            "laravel": {
                "name": site_name, "hostname": self.site_hostname(&site_name), "url": url, "root": target,
                "php": php, "database": o.database.connection(), "dbName": if o.database == Db::Sqlite { Value::Null } else { json!(db_name) },
                "warnings": warnings,
            },
        }))
    }

    /// The PHP a Laravel site should run on per its composer.json, set when the default doesn't
    /// satisfy it and an installed version does. Returns the version set, if any.
    pub async fn laravel_pick_site_php(&self, name: &str) -> Option<String> {
        let site = self.site_record(name).ok()?;
        let project = ls::detect(&site.root)?;
        let (constraint, _) = crate::sites::doctor::composer_requirements(&project.app_dir);
        let all = self.installed_php();
        let current = site.php.clone().filter(|v| all.contains(v)).or_else(|| all.last().cloned());
        let want = ls::pick_existing_php(&all, current.as_deref(), constraint.as_deref())?;
        if Some(&want) == current.as_ref() {
            return None;
        }
        match self.set_site_php(name, Some(&want)).await {
            Ok(_) => Some(want),
            Err(e) => {
                tracing::warn!(site = name, "laravel php pick: {e}");
                None
            }
        }
    }

    /// The .env values EnvKit would set on an existing project and the database it names.
    fn prepare_target(&self, site_name: &str, content: &str) -> (Vec<(String, String)>, String, String) {
        let (conn, db) = ls::env_database(content);
        let url = self.site_field(site_name, "url");
        let db_kind = match ls::connection_service(&conn) {
            Some("postgres") => Db::Pgsql,
            Some(_) => Db::Mysql,
            None => Db::Sqlite,
        };
        let db_name = if db.is_empty() || db_kind == Db::Sqlite { crate::databases::db::name_for_site(site_name) } else { db };
        let (h, p, u, pw) = self.db_credentials(db_kind);
        let mut entries = ls::env_entries(&ls::EnvTarget {
            app_url: &url, db: db_kind, db_host: &h, db_port: p, db_name: &db_name, db_user: &u, db_password: &pw,
            mail: self.mailpit_smtp().map(|p| ("127.0.0.1", p)),
        });
        // An existing project keeps its own connection; only where it points changes.
        entries.retain(|(k, _)| k != "DB_CONNECTION");
        entries.extend(ls::driver_fixes(content));
        (entries, conn, db_name)
    }

    /// Site → Prepare Laravel, before anything runs: what each step would do.
    ///
    /// A site the Site page shows as Laravel (an `artisan` file is enough there) but that
    /// Prepare can't handle (composer.json doesn't require laravel/framework) gets
    /// `{ "laravel": false }`, not an error: the page explains it instead of failing.
    pub async fn laravel_prepare_plan(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        let Some(p) = ls::detect(&site.root) else {
            return Ok(json!({ "laravel": false }));
        };
        let app = &p.app_dir;
        let env_path = app.join(".env");
        let env_exists = env_path.is_file();
        let example = app.join(".env.example");
        let content = std::fs::read_to_string(if env_exists { &env_path } else { &example }).unwrap_or_default();
        let (entries, conn, db_name) = self.prepare_target(name, &content);
        let changes: Vec<Value> = if env_exists {
            ls::env_diff(&content, &entries).into_iter().map(|(k, cur, new)| json!({ "key": k, "current": cur, "value": new })).collect()
        } else {
            vec![]
        };
        let service = ls::connection_service(&conn);
        let running = service.is_some_and(|s| self.service_running(s));
        let db_exists = match service {
            Some(s) if running => self.db("list", s, None).await.ok().map(|l| l.as_array().is_some_and(|a| a.iter().any(|d| d == db_name.as_str()))),
            _ => None,
        };
        let all = self.installed_php();
        let (constraint, _) = crate::sites::doctor::composer_requirements(app);
        let current = site.php.clone().filter(|v| all.contains(v)).or_else(|| all.last().cloned());
        Ok(json!({
            "laravel": true,
            "appDir": app, "docRoot": p.doc_root,
            "composerInstall": !app.join("vendor").join("autoload.php").is_file(),
            "envExists": env_exists, "envExampleExists": example.is_file(),
            "envChanges": changes,
            "keyGenerate": ls::app_key_missing(&content),
            "database": { "connection": conn, "name": if service.is_some() { json!(db_name) } else { Value::Null }, "service": service, "installed": service.map(|s| self.service_installed(s)), "running": running, "exists": db_exists },
            "storageLink": !ls::storage_linked(&p.doc_root),
            "php": { "constraint": constraint, "current": current, "suggested": ls::pick_existing_php(&all, current.as_deref(), constraint.as_deref()) },
        }))
    }

    /// Site → Prepare Laravel: composer install (no vendor/), .env from .env.example when there
    /// is none (with EnvKit's values), an existing .env changed only with `set_env` (the user
    /// saw the changes), key:generate when APP_KEY is empty, the database .env names made on
    /// EnvKit's server, migrate only with `migrate`, storage:link. A failure puts back the .env
    /// and drops the database this run made; vendor/ stays (composer install is safe to rerun).
    pub async fn laravel_prepare(&self, name: &str, set_env: bool, migrate: bool) -> Result<Value, String> {
        let site = self.site_record(name)?;
        let p = ls::detect(&site.root).ok_or_else(|| format!("\"{name}\" is not a Laravel project (no artisan, or composer.json does not require laravel/framework)."))?;
        let app = p.app_dir.clone();
        let env_path = app.join(".env");
        // Put back when this fails. One that can't be read stops it here: the roll-back would take
        // it for a file this run made and delete it.
        let before = crate::base::atomic::read_if_there(&env_path).map_err(|e| format!("{}: {e}", env_path.display()))?;
        let mut made_db: Option<(String, String)> = None;
        let r = Box::pin(self.laravel_prepare_steps(name, &site, &p, set_env, migrate, &mut made_db)).await;
        if r.is_err() {
            self.say("Rolling back…");
            let restored = match &before {
                Some(b) => std::fs::write(&env_path, b),
                None if env_path.exists() => std::fs::remove_file(&env_path),
                None => Ok(()),
            };
            if let Err(e) = restored {
                tracing::warn!("laravel prepare roll-back .env: {e}");
            }
            if let Some((svc, db)) = made_db {
                if let Err(e) = self.db("drop", &svc, Some(&db)).await {
                    tracing::warn!("laravel prepare roll-back database {db}: {e}");
                }
            }
        }
        r
    }

    async fn laravel_prepare_steps(&self, name: &str, site: &crate::settings::config::Site, p: &ls::Project, set_env: bool, migrate: bool, made_db: &mut Option<(String, String)>) -> Result<Value, String> {
        let app = &p.app_dir;
        let mut done: Vec<&str> = vec![];
        if let Some(v) = self.laravel_pick_site_php(name).await {
            self.step(step::PHP, &format!("PHP {v} (composer.json's requirement)"));
        }
        let current = self.site_record(name).unwrap_or_else(|_| site.clone());
        // Its migrations change data: never on another PHP than the site's.
        self.site_php_cli(&current).map_err(|e| at(step::PHP, e))?;
        let php = current.php;
        if !app.join("vendor").join("autoload.php").is_file() {
            if self.composer_status()["installed"] != true {
                self.step(step::INSTALL, "Installing Composer…");
                self.composer_install().await.map_err(|e| at(step::COMPOSER, e))?;
            }
            self.step(step::INSTALL, "composer install…");
            self.run_composer_on(app, &["install".into(), "--no-interaction".into()], php.as_deref()).await.map_err(|e| at(step::INSTALL, e))?;
            done.push(step::INSTALL);
        }

        let env_path = app.join(".env");
        let created = !env_path.is_file();
        if created {
            let example = app.join(".env.example");
            if !example.is_file() {
                return Err(at(step::ENV, "the project has neither .env nor .env.example.".into()));
            }
            self.step(step::ENV, "Creating .env from .env.example…");
            std::fs::copy(&example, &env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let (entries, _, _) = self.prepare_target(name, &content);
        if created || set_env {
            let (text, changed) = ls::patch_env(&content, &entries);
            if !changed.is_empty() {
                self.step(step::ENV, &format!("Setting {}", changed.join(", ")));
                std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;
                done.push(step::ENV);
            }
        }
        let content = std::fs::read_to_string(&env_path).unwrap_or_default();
        if ls::app_key_missing(&content) {
            self.step(step::KEY, "php artisan key:generate…");
            self.artisan_on(app, php.as_deref(), &["key:generate", "--force", "--no-interaction"]).await.map_err(|e| at(step::KEY, e))?;
            done.push(step::KEY);
        }

        // The database .env names now (after any change above).
        let (conn_now, db_now) = ls::env_database(&content);
        match ls::connection_service(&conn_now) {
            Some(svc) if !db_now.is_empty() => {
                let label = if svc == "postgres" { "PostgreSQL" } else { "MySQL/MariaDB" };
                self.ensure_installed(step::DATABASE, svc, label).await.map_err(|e| at(step::DATABASE, e))?;
                self.ensure_running(step::DATABASE, svc, label).await.map_err(|e| at(step::DATABASE, e))?;
                self.step(step::DATABASE, &format!("Database {db_now}…"));
                if self.ensure_database(svc, &db_now).await.map_err(|e| at(step::DATABASE, e))? {
                    *made_db = Some((svc.to_string(), db_now.clone()));
                    done.push(step::DATABASE);
                }
            }
            Some(_) => {}
            None if conn_now == "sqlite" => {
                let file = env_path_sqlite(app, &content);
                if !file.exists() {
                    self.step(step::DATABASE, "Creating the SQLite database file…");
                    if let Some(dir) = file.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| at(step::DATABASE, e.to_string()))?;
                    }
                    std::fs::write(&file, b"").map_err(|e| at(step::DATABASE, e.to_string()))?;
                    done.push(step::DATABASE);
                }
            }
            None => {}
        }
        if migrate {
            self.step(step::MIGRATE, "php artisan migrate…");
            self.artisan_on(app, php.as_deref(), &["migrate", "--force", "--no-interaction"]).await.map_err(|e| at(step::MIGRATE, e))?;
            done.push(step::MIGRATE);
        }
        if !ls::storage_linked(&p.doc_root) && app.join("storage").join("app").join("public").is_dir() {
            self.step(step::STORAGE, "php artisan storage:link…");
            // A failed link (e.g. no symlink right on Windows) never undoes a prepared app.
            match self.artisan_on(app, php.as_deref(), &["storage:link", "--no-interaction"]).await {
                Ok(_) => done.push(step::STORAGE),
                // No artisan command of this Laravel starts: the app isn't prepared.
                Err(e) if ls::package_list_unreadable(&e) => return Err(at(step::STORAGE, e)),
                Err(e) => self.step(step::STORAGE, &format!("storage:link did not run: {e}")),
            }
        }
        if let Err(e) = self.ensure_serving().await {
            self.step(step::SITE, &format!("The site isn't served yet: {e}"));
        }
        self.say("Done");
        Ok(json!({ "done": done, "url": self.site_field(name, "url"), "sites": self.sites_json(&self.config.get()) }))
    }
}

/// The refusal when the user's own MySQL turned the login (or CREATE DATABASE) down.
fn external_login_error(x: &ExternalDb, e: &str) -> String {
    let first = e.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("login failed");
    // A stock Windows MariaDB's root also accepts Windows login (gssapi), so a wrong password
    // comes back as "[2054] … auth_gssapi_client", which PHP can't do: it means the password.
    let first = if first.contains("2054") || first.contains("auth_gssapi") { "access denied (wrong password)" } else { first };
    // [2002] / [2006] (or a refused or timed-out socket) means no server answered at all: the
    // user and password were never checked, so point at the server and the port instead.
    if unreachable(first) {
        return format!("Nothing answered at {}:{} ({first}). Start your MySQL, or check the host and port under \"Use my own MySQL\", and try again.", x.host, x.port);
    }
    format!("Your MySQL at {}:{} refused user {}: {first}. Check the user and password under \"Use my own MySQL\" and try again.", x.host, x.port, x.user)
}

/// The server never answered (nothing listening, refused, timed out, gone): not a login refusal.
fn unreachable(e: &str) -> bool {
    let l = e.to_ascii_lowercase();
    l.contains("[2002]") || l.contains("[2006]") || l.contains("actively refused") || l.contains("connection refused") || l.contains("timed out")
}

/// The warning when migrate failed on the user's own MySQL.
fn external_migrate_warning(e: &str) -> String {
    let first = e.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("migrate failed");
    format!("The database was not migrated on your MySQL ({first}). Check DB_HOST, DB_PORT, DB_USERNAME and DB_PASSWORD in .env, then run php artisan migrate.")
}

/// The SQLite file an .env names (DB_DATABASE, absolute or relative to the app), else
/// database/database.sqlite.
fn env_path_sqlite(app: &Path, content: &str) -> PathBuf {
    match ls::env_value(content, "DB_DATABASE").filter(|d| !d.is_empty() && d != ":memory:") {
        Some(d) if Path::new(&d).is_absolute() => PathBuf::from(d),
        Some(d) => app.join(d),
        None => app.join("database").join("database.sqlite"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_mysql_params_default_to_root_on_loopback() {
        let x = ExternalDb::from_params(&json!({ "port": 3306 })).unwrap();
        assert_eq!(x, ExternalDb { host: "127.0.0.1".into(), port: 3306, user: "root".into(), password: String::new(), database: None });
        let x = ExternalDb::from_params(&json!({ "host": " db.local ", "port": "3307", "user": "app", "password": "p w" })).unwrap();
        assert_eq!((x.host.as_str(), x.port, x.user.as_str(), x.password.as_str()), ("db.local", 3307, "app", "p w"));
    }

    #[test]
    fn own_db_server_installs_nothing_and_its_values_go_in_env() {
        let x = ExternalDb::from_params(&json!({ "port": 3307, "database": "shop" })).unwrap();
        // the user's own server: nothing to install or start; SQLite neither; else EnvKit's
        assert_eq!(db_server(Db::Mysql, Some(&x)), DbServer::Own);
        assert_eq!(db_server(Db::Mysql, None), DbServer::Envkit("mariadb"));
        assert_eq!(db_server(Db::Pgsql, Some(&x)), DbServer::Envkit("postgres"), "own server is MySQL only");
        assert_eq!(db_server(Db::Sqlite, None), DbServer::File);
        let (host, port, user, password, name) = own_db_env(&x, "my_app");
        assert_eq!((host.as_str(), port, user.as_str(), password.as_str(), name.as_str()), ("127.0.0.1", 3307, "root", "", "shop"));
        let entries = ls::env_entries(&ls::EnvTarget { app_url: "https://my-app.test", db: Db::Mysql, db_host: &host, db_port: port, db_name: &name, db_user: &user, db_password: &password, mail: None });
        let (text, _) = ls::patch_env("DB_CONNECTION=sqlite\n", &entries);
        for line in ["DB_CONNECTION=mysql", "DB_HOST=127.0.0.1", "DB_PORT=3307", "DB_DATABASE=shop", "DB_USERNAME=root"] {
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
        // no name typed: the one made from the site name
        let x = ExternalDb::from_params(&json!({ "port": 3306, "database": "  " })).unwrap();
        assert_eq!(own_db_env(&x, "my_app").4, "my_app");
        // a name that could break out of a statement is refused
        assert!(ExternalDb::from_params(&json!({ "port": 3306, "database": "x; drop" })).is_err());
    }

    #[test]
    fn own_mysql_params_refuse_a_bad_port_or_host() {
        assert!(ExternalDb::from_params(&json!({})).is_err());
        assert!(ExternalDb::from_params(&json!({ "port": 0 })).is_err());
        assert!(ExternalDb::from_params(&json!({ "port": 70000 })).is_err());
        assert!(ExternalDb::from_params(&json!({ "port": 3306, "host": "a b" })).is_err());
    }

    #[test]
    fn external_login_error_names_the_server_and_the_fix() {
        let x = ExternalDb { host: "127.0.0.1".into(), port: 3307, user: "root".into(), password: String::new(), database: None };
        let e = external_login_error(&x, "
 SQLSTATE[HY000] [1045] Access denied for user 'root'@'localhost' (using password: NO)
more");
        assert!(e.starts_with("Your MySQL at 127.0.0.1:3307 refused user root: SQLSTATE[HY000] [1045] Access denied"), "{e}");
        assert!(e.contains("Use my own MySQL") && !e.contains("more"), "{e}");
        let e = external_login_error(&x, "SQLSTATE[HY000] [2054] Server sent charset unknown to the client / auth_gssapi_client");
        assert!(e.contains("refused user root: access denied (wrong password)."), "{e}");
        // Nothing was listening on the chosen port.
        let x = ExternalDb { host: "127.0.0.1".into(), port: 8098, user: "root".into(), password: String::new(), database: None };
        let e = external_login_error(&x, "SQLSTATE[HY000] [2002] No connection could be made because the target machine actively refused it");
        assert_eq!(e, "Nothing answered at 127.0.0.1:8098 (SQLSTATE[HY000] [2002] No connection could be made because the target machine actively refused it). Start your MySQL, or check the host and port under \"Use my own MySQL\", and try again.");
        assert!(!e.contains("refused user") && !e.contains("password"), "{e}");
    }

    #[test]
    fn a_failed_migrate_on_own_mysql_names_the_env_keys() {
        let w = external_migrate_warning("\n  SQLSTATE[HY000] [1045] Access denied for user 'root'@'localhost'\n more");
        assert!(w.contains("SQLSTATE[HY000] [1045] Access denied"), "{w}");
        assert!(w.contains("DB_PASSWORD") && w.contains("php artisan migrate"), "{w}");
    }
}
