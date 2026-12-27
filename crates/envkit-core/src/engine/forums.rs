//! Sites → New project → Flarum / phpBB (Env-Kit/envkit-releases#233): one click from an empty
//! machine to a forum you can log in to. PHP (a version the forum supports), MariaDB, the web
//! server and (Flarum) Composer are installed and started when missing, the extensions the
//! forum needs are turned on, the database is created, the forum's own installer runs with the
//! admin account from the dialog, and the site is linked. A failure rolls back the folder,
//! site and database the create made. The pure parts are in crate::sites::forums.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::Engine;
use crate::sites::forums::{self as fm, Admin};
use crate::sites::laravel_setup::Db;

impl Engine {
    /// Installs a catalog service unless it is there, its progress as plain lines.
    pub(super) async fn forum_ensure_installed(&self, id: &str, label: &str) -> Result<(), String> {
        if self.service_installed(id) {
            return Ok(());
        }
        self.say(&format!("Installing {label}…"));
        let sink = crate::base::progress::current();
        let report: super::InstallReport = std::sync::Arc::new(move |m: &str, p: Option<f64>| {
            if let Some(s) = &sink {
                s.send(m, p);
            }
        });
        Box::pin(self.install_service_with(id, None, report)).await.map(|_| ())
    }

    pub(crate) async fn forum_ensure_running(&self, id: &str, label: &str) -> Result<(), String> {
        if self.service_running(id) {
            return self.want_up(id).await;
        }
        self.say(&format!("Starting {label}…"));
        let st = self.start_service_healing(id, false).await?;
        if st.state != crate::services::supervisor::State::Running {
            return Err(st.reason.unwrap_or_else(|| format!("{label} did not start")));
        }
        Ok(())
    }

    /// The PHP a forum runs on: the newest installed one in the first range that has one
    /// (fm::pick_php). With none in range, `install` (a branch, e.g. "8.5") is installed when
    /// given, else PHP's default only when no PHP is installed at all. Err names what to install.
    pub(super) async fn forum_php(&self, ranges: &[&str], install: Option<&str>, need: &str) -> Result<String, String> {
        if let Some(v) = fm::pick_php(&self.installed_php(), ranges) {
            return Ok(v);
        }
        match install {
            Some(branch) => {
                self.say(&format!("Installing PHP {branch}…"));
                let sink = crate::base::progress::current();
                let report: super::InstallReport = std::sync::Arc::new(move |m: &str, p: Option<f64>| {
                    if let Some(s) = &sink {
                        s.send(m, p);
                    }
                });
                Box::pin(self.install_service_with("php", Some(branch), report)).await.map_err(|e| format!("Installing PHP {branch} failed: {e}"))?;
            }
            None if self.installed_php().is_empty() => self.forum_ensure_installed("php", "PHP").await?,
            None => {}
        }
        fm::pick_php(&self.installed_php(), ranges).ok_or_else(|| format!("No installed PHP is {need}. Install one from Services → PHP, then try again."))
    }

    /// Turns on, in that PHP, the forum's extensions this PHP has and has off. The names turned on.
    pub(super) async fn forum_extensions(&self, php: &str, wanted: &[&str]) -> Vec<String> {
        let Ok(list) = self.php_extensions(Some(php)) else { return vec![] };
        let off: Vec<String> = list["extensions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["enabled"] == false)
            .filter_map(|e| e["name"].as_str().map(str::to_string))
            .filter(|n| wanted.iter().any(|w| w.eq_ignore_ascii_case(n)))
            .collect();
        let mut on = vec![];
        for name in off {
            match self.set_php_extension(&name, true, Some(php)).await {
                Ok(_) => on.push(name),
                Err(e) => tracing::warn!("forum create: could not turn on {name}: {e}"),
            }
        }
        if !on.is_empty() {
            self.say(&format!("Turned on PHP extensions: {}", on.join(", ")));
        }
        on
    }

    /// `php <args>` in `cwd` on one PHP version, with its php.ini, cancellable. Err carries the
    /// end of the output.
    async fn forum_php_run(&self, php: &str, cwd: &Path, args: &[String]) -> Result<String, String> {
        let (bin, ini) = self.php_cli(Some(php))?;
        let mut cmd = crate::base::process::command(&bin);
        if let Some(ini) = &ini {
            cmd.arg("-c").arg(ini);
        }
        cmd.args(args).env("PHP_INI_SCAN_DIR", "").current_dir(cwd).stdin(std::process::Stdio::null()).kill_on_drop(true);
        crate::base::process::own_group(&mut cmd);
        let out = crate::sites::create_op::output(cmd).await?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            return Ok(text);
        }
        let code = out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
        Err(format!("exited with code {code}: {}", fm::output_tail(&out.stdout, &out.stderr)))
    }

    /// Checks shared by both forums, before anything is made: the site name and folder free.
    pub(super) fn forum_target(&self, name: &str, target_dir: Option<&str>) -> Result<(String, PathBuf), String> {
        let safe = crate::sites::laravel_create::safe_project_name(name);
        if safe.is_empty() {
            return Err("Project name is required".into());
        }
        let site_name = safe.to_lowercase();
        crate::settings::config::validate_site_name(&site_name).map_err(|e| e.to_string())?;
        if self.config.get().sites.iter().any(|s| s.name == site_name) {
            return Err(format!("A site named \"{site_name}\" already exists."));
        }
        let root = self.create_projects_dir(target_dir)?.join(&safe);
        if root.exists() {
            return Err(format!("Folder already exists: {}", root.display()));
        }
        Ok((site_name, root))
    }

    /// The database, created on the main MariaDB (recorded for the roll-back when this made it).
    async fn forum_database(&self, site_name: &str) -> Result<String, String> {
        let db = fm::db_name(site_name);
        self.say(&format!("Creating database {db}…"));
        if self.ensure_database("mariadb", &db).await? {
            if let Some(op) = crate::sites::create_op::current() {
                op.record_database(&db);
            }
        }
        Ok(db)
    }

    /// A site on a PHP other than the default is pinned to it.
    pub(super) async fn forum_pin_php(&self, site_name: &str, php: &str) -> Result<(), String> {
        if self.installed_php().last().map(String::as_str) != Some(php) {
            self.set_site_php(site_name, Some(php)).await?;
        }
        Ok(())
    }

    pub(super) async fn forum_rolled_back(&self, r: Result<Value, String>) -> Result<Value, String> {
        if let Err(e) = &r {
            if let Some(op) = crate::sites::create_op::current().filter(|op| !op.cancelled() && e != crate::sites::create_op::CANCELLED) {
                self.say("Rolling back…");
                for c in self.roll_back_create(&op).await {
                    tracing::warn!("forum create roll-back: {c}");
                }
            }
        }
        r
    }

    /// Sites → New project → Flarum.
    pub async fn create_flarum(&self, name: &str, admin: Admin, target_dir: Option<&str>) -> Result<Value, String> {
        let r = Box::pin(self.create_flarum_steps(name, &admin, target_dir)).await;
        self.forum_rolled_back(r).await
    }

    async fn create_flarum_steps(&self, name: &str, admin: &Admin, target_dir: Option<&str>) -> Result<Value, String> {
        // Refused before anything is installed; composer_scaffold_on makes the same names.
        let (_, root) = self.forum_target(name, target_dir)?;
        let php = self.forum_php(&[fm::FLARUM_PHP], Some(fm::FLARUM_PHP_INSTALL), fm::FLARUM_PHP_NEED).await?;
        self.say(&format!("PHP {php}"));
        if self.composer_status()["installed"] != true {
            self.say("Installing Composer…");
            self.composer_install().await?;
        }
        self.forum_ensure_installed("mariadb", "MariaDB").await?;
        self.forum_ensure_running("mariadb", "MariaDB").await?;
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.forum_ensure_installed(web, web).await?;
        self.forum_extensions(&php, fm::FLARUM_EXTENSIONS).await;

        let (target, site_name) = self.composer_scaffold_on(name, "flarum/flarum", None, "flarum", "Flarum", target_dir, Some(&php)).await?;
        debug_assert_eq!(target, root);
        let db = self.forum_database(&site_name).await?;
        self.link_scaffold(&site_name, &target, "public").await?;
        self.forum_pin_php(&site_name, &php).await?;
        self.ensure_serving().await?;

        let url = format!("{}/", self.site_field(&site_name, "url"));
        let (host, port, user, password) = self.db_credentials(Db::Mysql);
        let file = target.join(".envkit-flarum-install.json");
        let body = fm::flarum_install_json(&url, &fm::Db { host: &host, port, name: &db, user: &user, password: &password }, admin);
        std::fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))?;
        self.say("Running the Flarum installer (php flarum install)…");
        let ran = self.forum_php_run(&php, &target, &["flarum".into(), "install".into(), format!("--file={}", file.display())]).await;
        let _ = std::fs::remove_file(&file);
        ran.map_err(|e| format!("php flarum install {e}"))?;

        self.say("Done");
        Ok(json!({
            "sites": self.sites_json(&self.config.get()),
            "forum": { "kind": "flarum", "name": site_name, "url": url, "adminUrl": format!("{url}admin"), "dbName": db, "php": php, "adminUser": admin.user },
        }))
    }

    /// Sites → New project → phpBB.
    pub async fn create_phpbb(&self, name: &str, admin: Admin, target_dir: Option<&str>) -> Result<Value, String> {
        let r = Box::pin(self.create_phpbb_steps(name, &admin, target_dir)).await;
        self.forum_rolled_back(r).await
    }

    async fn create_phpbb_steps(&self, name: &str, admin: &Admin, target_dir: Option<&str>) -> Result<Value, String> {
        let (site_name, root) = self.forum_target(name, target_dir)?;
        let php = self.forum_php(&fm::PHPBB_PHP, None, "7.2 or newer").await?;
        self.say(&format!("PHP {php}"));
        self.forum_ensure_installed("mariadb", "MariaDB").await?;
        self.forum_ensure_running("mariadb", "MariaDB").await?;
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.forum_ensure_installed(web, web).await?;
        self.forum_extensions(&php, fm::PHPBB_EXTENSIONS).await;

        if let Some(op) = crate::sites::create_op::current() {
            op.claim_folder(root.clone());
        }
        let (data, target, sink) = (self.data.clone(), root.clone(), crate::base::progress::current());
        if let Some(s) = &sink {
            s.send(&format!("Downloading phpBB {}…", fm::PHPBB_VERSION), None);
        }
        tokio::task::spawn_blocking(move || {
            let zip = fm::download_phpbb(&data, &crate::services::installer::HttpFetch)?;
            if let Some(s) = &sink {
                s.send("Unpacking phpBB…", None);
            }
            fm::unpack_phpbb(&zip, &target)
        })
        .await
        .map_err(|e| e.to_string())??;
        if crate::sites::create_op::current().is_some_and(|op| op.cancelled()) {
            return Err(crate::sites::create_op::CANCELLED.into());
        }

        let db = self.forum_database(&site_name).await?;
        self.say("Registering site and applying configuration…");
        self.add_site_idempotent(&site_name, &root.to_string_lossy(), "").await?;
        // phpBB's routes run through app.php with a PATH_INFO (app.php/help/faq) and its
        // private folders must not be served: its own rewrite template.
        self.set_site_rewrite(&site_name, None, None, Some(Some("phpbb"))).await?;
        self.forum_pin_php(&site_name, &php).await?;

        let (host, port, user, password) = self.db_credentials(Db::Mysql);
        let smtp = self.service_installed("mailpit").then(|| self.config.get().ports.mailpit_smtp);
        let url = format!("{}/", self.site_field(&site_name, "url"));
        let (server, server_port) = fm::url_host_port(&url);
        let yaml = fm::phpbb_install_yaml(&server, server_port, &fm::Db { host: &host, port, name: &db, user: &user, password: &password }, admin, smtp);
        // Outside the web root: the file holds the admin password.
        // A guard: the file goes away on every exit, also when the caller cancels this future.
        let guard = fm::SecretFile::create(crate::services::installer::services_dir(&self.data).join(".cache").join(format!("phpbb-install-{}.yml", crate::sites::queue_workers::new_id())), &yaml)?;
        let file = guard.0.clone();
        self.say("Running the phpBB installer (php install/phpbbcli.php install)…");
        let ran = self.forum_php_run(&php, &root, &["install/phpbbcli.php".into(), "install".into(), file.display().to_string(), "--no-ansi".into()]).await;
        drop(guard);
        let out = ran.map_err(|e| format!("phpBB's installer {e}"))?;
        if !fm::phpbb_installed(&root) {
            let tail = fm::output_tail(out.as_bytes(), b"");
            return Err(format!("phpBB's installer did not finish{}", if tail.is_empty() { String::new() } else { format!(": {tail}") }));
        }
        // phpBB refuses to run the board while install/ is there.
        let install = root.join("install");
        std::fs::remove_dir_all(&install).map_err(|e| format!("Remove {}: {e}", install.display()))?;
        self.ensure_serving().await?;
        self.say("Done");
        Ok(json!({
            "sites": self.sites_json(&self.config.get()),
            "forum": { "kind": "phpbb", "name": site_name, "url": url, "adminUrl": format!("{url}adm/"), "dbName": db, "php": php, "adminUser": admin.user, "version": fm::PHPBB_VERSION },
        }))
    }
}
