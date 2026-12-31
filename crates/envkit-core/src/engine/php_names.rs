//! The user's own PHP commands (php_commands.rs) and a site's `.php-version` (php_version_file.rs).

use super::*;
use crate::services::{php_commands, php_version_file};

/// One change of the commands at a time: each reads the section, changes it and writes it.
static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Engine {
    /// The saved PHP commands: `{supported, onPath, commands: [{name, version, installed, foreign}]}`.
    /// `foreign`: a file EnvKit didn't write that has the command's name, so it runs instead.
    /// Not supported with the distribution's PHP, which has no launchers.
    pub fn php_commands(&self) -> Value {
        let installed = self.installed_php();
        let dir = self.data.root().join("bin");
        let commands: Vec<Value> = php_commands::saved(&self.config)
            .into_iter()
            .map(|(name, version)| {
                let foreign = php_commands::foreign_file(&dir, &name, cfg!(windows));
                json!({ "name": name, "version": version, "installed": installed.contains(&version), "foreign": foreign })
            })
            .collect();
        json!({ "supported": php_fpm_versions().is_empty(), "onPath": self.env_path_dirs().contains(&dir), "commands": commands })
    }

    /// Saves a new command for an installed PHP version and writes its launcher.
    pub async fn add_php_command(self: &Arc<Self>, name: &str, version: &str) -> Result<Value, String> {
        let (me, name, version) = (self.clone(), name.trim().to_string(), version.to_string());
        blocking(move || {
            let _one = CHANGING.guard();
            php_commands::check_name(&name)?;
            if let Some((same, _)) = php_commands::saved(&me.config).into_iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                return Err(format!("There is already a command {same}. Change its version in the list, or choose another name."));
            }
            let dir = me.data.root().join("bin");
            if let Some(file) = php_commands::on_path(&crate::base::user_path::dirs(), &dir, &name) {
                return Err(format!("The name {name} already runs {} on this computer. Choose another name.", file.display()));
            }
            me.save_php_command(&name, Some(&version))
        })
        .await
    }

    /// Gives a saved command another installed PHP version.
    pub async fn set_php_command(self: &Arc<Self>, name: &str, version: &str) -> Result<Value, String> {
        let (me, name, version) = (self.clone(), name.to_string(), version.to_string());
        blocking(move || {
            let _one = CHANGING.guard();
            let name = me.saved_php_command(&name)?;
            me.save_php_command(&name, Some(&version))
        })
        .await
    }

    /// Forgets a command and deletes its launcher.
    pub async fn remove_php_command(self: &Arc<Self>, name: &str) -> Result<Value, String> {
        let (me, name) = (self.clone(), name.to_string());
        blocking(move || {
            let _one = CHANGING.guard();
            let name = me.saved_php_command(&name)?;
            me.save_php_command(&name, None)
        })
        .await
    }

    fn saved_php_command(&self, name: &str) -> Result<String, String> {
        php_commands::saved(&self.config).into_iter().map(|(n, _)| n).find(|n| n.eq_ignore_ascii_case(name)).ok_or_else(|| format!("There is no command {name}."))
    }

    /// Writes one command to config.toml (None: takes it out) and looks whether its launcher is
    /// really there, or gone. If not, config.toml is put back.
    fn save_php_command(&self, name: &str, version: Option<&str>) -> Result<Value, String> {
        if !php_fpm_versions().is_empty() {
            return Err("Here PHP comes from the system's packages, which bring their own commands (php8.4).".into());
        }
        if let Some(v) = version.filter(|v| !self.installed_php().iter().any(|i| i == v)) {
            return Err(format!("PHP {v} is not installed. Install it from Services → PHP, or choose another version."));
        }
        let dir = self.data.root().join("bin");
        if let Some(file) = version.and_then(|_| php_commands::foreign_file(&dir, name, cfg!(windows))) {
            return Err(format!("{} is already there and is not EnvKit's, so it stays as it is. Choose another name, or move that file away first.", file.display()));
        }
        let before = self.config.raw_section(&php_commands::SECTION);
        let mut section = before.clone().unwrap_or_default();
        section.retain(|n, _| !n.eq_ignore_ascii_case(name));
        if let Some(v) = version {
            section.insert(name.to_string(), json!(v));
        }
        self.config.set_raw_section(&php_commands::SECTION, Some(&section).filter(|s| !s.is_empty())).map_err(|e| e.to_string())?;
        self.refresh_php_shims();
        let failed = match version {
            Some(_) => {
                let own = |file: &str| file.eq_ignore_ascii_case(name) || file.eq_ignore_ascii_case(&format!("{name}.bat"));
                self.php_launchers().1.into_iter().filter(|(file, _)| own(file)).find(|(file, body)| std::fs::read_to_string(dir.join(file)).ok().as_ref() != Some(body)).map(|(file, _)| dir.join(file))
            }
            None => [name.to_string(), format!("{name}.bat")].iter().map(|f| dir.join(f)).find(|p| php_commands::ours(p) != Some(false)),
        };
        if let Some(file) = failed {
            self.config.set_raw_section(&php_commands::SECTION, before.as_ref()).map_err(|e| e.to_string())?;
            self.refresh_php_shims();
            let what = if version.is_some() { "written" } else { "deleted" };
            return Err(format!("{} could not be {what}, so nothing was changed. Another program may be using it: close it and try again.", file.display()));
        }
        Ok(self.php_commands())
    }

    /// An update from PHP `from` to a newer patch `to`: the commands on `from` run `to`, as the
    /// sites do. Between branches they stay: the user chose that branch.
    pub(super) fn move_php_commands(&self, from: &str, to: &str) -> Result<(), String> {
        let branch = |v: &str| v.splitn(3, '.').take(2).map(str::to_string).collect::<Vec<_>>();
        if branch(from) != branch(to) {
            return Ok(());
        }
        let _one = CHANGING.guard();
        let mut section = self.config.raw_section(&php_commands::SECTION).unwrap_or_default();
        let mut moved = false;
        for v in section.values_mut().filter(|v| v.as_str() == Some(from)) {
            *v = json!(to);
            moved = true;
        }
        if moved {
            self.config.set_raw_section(&php_commands::SECTION, Some(&section)).map_err(|e| format!("The PHP commands still run PHP {from}: {e}"))?;
        }
        Ok(())
    }

    /// What a site's `.php-version` asks for next to what the site runs: `{asks, version, runs,
    /// same}`, `version` the installed PHP it means (null: none). Null without a usable file.
    pub async fn site_php_file(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        let of_php = site.clone();
        // Off the async workers: the folder can be on a network share that takes long to answer.
        let asks = blocking(move || Ok(if of_php.proxy_port.is_some() || !crate::sites::framework::uses_php(&of_php.framework()) { None } else { php_version_file::read(&of_php.root) })).await?;
        let Some(asks) = asks else { return Ok(Value::Null) };
        let installed = self.installed_php();
        let version = php_version_file::pick(&installed, &asks);
        let runs = match crate::services::site_php::choose(&installed, site.php.as_deref()) {
            crate::services::site_php::Choice::Installed(v) => Some(v),
            _ => installed.last().cloned(),
        };
        Ok(json!({ "asks": asks, "version": version, "runs": runs, "same": version.is_some() && version == runs.as_ref() }))
    }

    /// Whether the site runs what its `.php-version` asks for: then nothing else picks its PHP.
    pub async fn site_follows_php_file(&self, name: &str) -> bool {
        self.site_php_file(name).await.is_ok_and(|f| f["same"] == true)
    }

    /// [`Self::add_site_record`] for a folder that may bring its own `.php-version`: a site added
    /// without a PHP version gets the installed one the file asks for.
    pub(crate) async fn add_site_with_its_php(&self, site: Site) -> Result<Value, String> {
        let chosen = site.php.is_some();
        let mut added = self.add_site_record(site).await?;
        let Some(name) = added["name"].as_str().filter(|_| !chosen).map(str::to_string) else { return Ok(added) };
        if self.take_php_from_file(&name).await {
            added["php"] = json!(self.site_record(&name)?.php);
        }
        Ok(added)
    }

    /// Gives a site that was just added the installed PHP its `.php-version` asks for; whether
    /// that was another one than it had. The site is there whatever happens: when the version
    /// can't be set it runs the default PHP, when only its pool didn't start it keeps the version,
    /// and both are said as a warning.
    pub(crate) async fn take_php_from_file(&self, name: &str) -> bool {
        let file = self.site_php_file(name).await.unwrap_or_default();
        let (Some(version), Some(false)) = (file["version"].as_str(), file["same"].as_bool()) else { return false };
        // Only while it has no setting: the user may have chosen one while the file was read.
        if let Err(e) = Box::pin(self.set_site_php_if(name, Some(version), |s| s.php.is_none())).await {
            tracing::warn!(site = %name, "PHP {version} from its .php-version: {e}");
            self.emit(Event::Warning(json!({
                "message": format!("{name} should run on PHP {version}, as its .php-version file asks, but that failed. Check PHP {version} in Services → PHP. The reason: {e}"),
                "source": "php-version",
                "key": "siteDetail.phpFile.failed",
                "params": { "site": name, "version": version, "error": e },
            })));
        }
        true
    }
}

async fn blocking<T: Send + 'static>(job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(job).await.map_err(|e| e.to_string())?
}
