//! Sites → New project → HydePHP, and Prepare / Start live preview of a linked Hyde project
//! (Env-Kit/envkit-releases#269). The pure parts are in crate::sites::hyde.

use serde_json::{json, Value};

use super::Engine;
use crate::services::supervisor::QueuedStart;
use crate::sites::hyde;

/// Waits for a preview's restart; its page shows how it ended.
pub(super) async fn restart_ended(site: String, start: QueuedStart) {
    if let Err(e) = start.ended().await.and_then(|s| s.started()) {
        tracing::warn!(site, "hyde preview not restarted on its new PHP: {e}");
    }
}

impl Engine {
    /// `composer create-project hyde/hyde`, linked and shown live (`php hyde serve`). PHP,
    /// Composer and the web server are installed when missing; a failure rolls back the folder
    /// and the site. No database: Hyde has none.
    pub async fn create_hyde(&self, name: &str, target_dir: Option<&str>) -> Result<Value, String> {
        let r = Box::pin(self.create_hyde_steps(name, target_dir)).await;
        self.forum_rolled_back(r).await
    }

    async fn create_hyde_steps(&self, name: &str, target_dir: Option<&str>) -> Result<Value, String> {
        self.forum_target(name, target_dir)?;
        let php = self.forum_php(&[hyde::PHP], None, "8.2 or newer (HydePHP needs it)").await?;
        self.say(&format!("PHP {php}"));
        self.hyde_tools(&php).await?;
        let (target, site_name) = self.composer_scaffold_on(name, hyde::PACKAGE, None, "hyde", "HydePHP", target_dir, Some(&php)).await?;
        self.link_scaffold(&site_name, &target, "").await?;
        self.forum_pin_php(&site_name, &php).await?;
        self.hyde_serve(&site_name).await?;
        self.say("Done");
        Ok(self.hyde_result(&site_name, &php))
    }

    /// Site → Overview → Prepare on a Hyde project: the PHP its composer.json asks for, `composer
    /// install` when vendor/ is missing, then the live preview on. Only from the user's click: it
    /// runs the project's Composer scripts and its code.
    pub async fn hyde_prepare(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if site.framework() != "hyde" {
            return Err(format!("{name} is not a HydePHP project."));
        }
        if site.asleep {
            self.wake_site(name, None).await?;
        }
        let constraint = crate::sites::doctor::composer_requirements(&site.root).0.unwrap_or_else(|| hyde::PHP.to_string());
        let installed = self.installed_php();
        let current = site.php.clone().filter(|v| installed.contains(v)).or_else(|| installed.last().cloned());
        let php = match crate::sites::laravel_setup::pick_existing_php(&installed, current.as_deref(), Some(&constraint)) {
            Some(v) => v,
            None => self.forum_php(&[constraint.as_str()], None, &format!("one this project runs on (composer.json asks for PHP {constraint})")).await?,
        };
        self.say(&format!("PHP {php}"));
        if Some(&php) != current.as_ref() {
            self.set_site_php(name, Some(&php)).await?;
        }
        if !hyde::installed(&site.root) {
            self.hyde_tools(&php).await?;
            self.say("Installing the project's packages (composer install)…");
            self.run_composer_on(&site.root, &["install".into(), "--no-interaction".into()], Some(&php)).await?;
        }
        if let Some(why) = hyde::serve_problem(&site.root) {
            return Err(why);
        }
        self.hyde_serve(name).await?;
        self.say("Done");
        Ok(self.hyde_result(name, &php))
    }

    /// Composer, the web server and the PHP extensions Hyde needs, each only when missing.
    async fn hyde_tools(&self, php: &str) -> Result<(), String> {
        if self.composer_status()["installed"] != true {
            self.say("Installing Composer…");
            self.composer_install().await?;
        }
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.forum_ensure_installed(web, web).await?;
        self.forum_extensions(php, hyde::EXTENSIONS).await;
        Ok(())
    }

    /// The live preview on, on a free port (the one it has when it runs already), and the web
    /// server in front of it running.
    async fn hyde_serve(&self, name: &str) -> Result<(), String> {
        self.say("Starting the live preview (php hyde serve)…");
        let site = self.site_record(name)?;
        if site.serve_mode.as_deref() == Some("prod") {
            self.config.update_site(name, |s| {
                s.serve_mode = Some("dev".into());
                Ok(())
            }).map_err(|e| e.to_string())?;
        }
        let command = site.command.clone().or_else(|| site.saved_dev.as_ref().map(|d| d.command.clone())).filter(|c| site.classic_dev.is_none() && c.starts_with(hyde::SERVE)).unwrap_or_else(|| hyde::SERVE.to_string());
        let port = site.proxy_port.filter(|_| site.command.is_some()).unwrap_or_else(|| self.free_dev_port());
        self.set_dev_server(name, Some(port), Some(&command)).await?;
        self.ensure_serving().await?;
        self.emit_sites();
        Ok(())
    }

    fn hyde_result(&self, name: &str, php: &str) -> Value {
        json!({
            "sites": self.sites_json(&self.config.get()),
            "hyde": { "name": name, "url": format!("{}/", self.site_field(name, "url")), "php": php },
        })
    }

    /// A Hyde site's live preview is a PHP process: after its PHP changed it starts again on the
    /// new one. Best-effort; other sites and one whose preview isn't running are left alone.
    pub async fn hyde_follow_php(&self, name: &str) {
        if let Some(start) = self.queue_hyde_restart(name).await {
            restart_ended(name.to_string(), start).await;
        }
    }

    /// [`Self::hyde_follow_php`] up to the restart's place in the preview's queue. Takes no lock.
    pub(super) async fn queue_hyde_restart(&self, name: &str) -> Option<QueuedStart> {
        let site = self.site_record(name).ok()?;
        let unit = super::dev_unit(name);
        if site.framework() != "hyde" || !self.supervisor.status(&unit).is_some_and(|s| s.pid.is_some()) {
            return None;
        }
        self.supervisor.queue_restart(&unit).await.inspect_err(|e| tracing::warn!(site = name, "hyde preview not restarted on its new PHP: {e}")).ok()
    }

    /// `php hyde build` on the site's PHP into `_site/`, its output appended to `log`.
    pub(super) async fn hyde_build(&self, site: &crate::settings::config::Site, log: &std::path::Path) -> Result<(), String> {
        use std::io::Write;
        if !hyde::installed(&site.root) {
            return Err("The project's Composer packages are not installed. Press Prepare on the site's Overview first (it runs composer install).".into());
        }
        let (php, ini) = self.php_cli(site.php.as_deref())?;
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let args = hyde::build_args(&site.root);
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(|e| format!("{}: {e}", log.display()))?;
        let _ = writeln!(f, "\n--- build ({}): php {} ---", crate::sites::prod_serve::status("x", None)["at"], args.join(" "));
        let err = f.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = crate::base::process::command(&php);
        if let Some(i) = &ini {
            cmd.arg("-c").arg(i);
        }
        cmd.args(&args).envs(crate::sites::command_env::under(site, self.tool_path_env(site.php.as_deref(), &site.root))).env("NODE_ENV", "production").current_dir(&site.root);
        cmd.stdin(std::process::Stdio::null()).stdout(f).stderr(err).kill_on_drop(true);
        crate::base::process::own_group(&mut cmd);
        let status = cmd.status().await.map_err(|e| format!("php hyde build: {e}"))?;
        if !status.success() {
            let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
            return Err(crate::sites::prod_serve::build_failed(&site.name, &code, log));
        }
        if !site.output_dir.is_some() && !site.root.join(hyde::OUTPUT_DIR).join("index.html").is_file() {
            return Err(format!("php hyde build finished, but {} has no index.html. Add an index page to _pages, or set the output folder if config/hyde.php names another one.", site.root.join(hyde::OUTPUT_DIR).display()));
        }
        Ok(())
    }
}
