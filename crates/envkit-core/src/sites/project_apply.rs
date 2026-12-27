//! `apply_project_config` over the engine (#144): the plan of a site's envkit.json against what
//! this machine has, and Apply — only ever on an explicit request, never on register (Electron's
//! getProjectConfigPlan / applyProjectConfig in src/engine/orchestrator.ts and the
//! `apply_project_config` handler in main/control-server.ts).
//!
//! Each step goes through the same engine operation the app's own buttons use (set_web_server,
//! the database create, set_site_php, set_site_domain, set_scheduler, set_queue_workers,
//! set_site_processes, set_php_extension) and is independent: a failure lands in `errors` and the
//! rest still applies. Nothing inside the project folder is written; what an Apply created is
//! recorded on the site (`project_config_managed`).

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::sites::project_plan::{self as plan, DbState, Env, Item, PhpRuntime, Reason};
use crate::sites::project_services as services;
use crate::sites::project_spec::{self as spec, Loaded, ProjectConfig};

/// The plan and what produced it.
struct State {
    plan: Value,
    site: Site,
    items: Vec<Item>,
    loaded: Option<Loaded>,
}

fn not_php(framework: &str) -> bool {
    !crate::sites::framework::uses_php(framework)
}

/// readFrankenphpPhpVersion: `frankenphp php-cli -r 'echo PHP_VERSION;'` with an empty php.ini
/// folder; None when it can't be read.
async fn frankenphp_php_version(binary: Option<PathBuf>, ini_dir: PathBuf) -> Option<String> {
    let binary = binary.filter(|b| b.is_file())?;
    let _ = std::fs::create_dir_all(&ini_dir);
    let mut cmd = crate::base::process::command(binary);
    cmd.args(["php-cli", "-r", "echo PHP_VERSION;"]).env("PHPRC", &ini_dir).env("PHP_INI_SCAN_DIR", "").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), cmd.output()).await.ok()?.ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let parts: Vec<&str> = v.split('.').collect();
    (parts.len() >= 2 && parts[..2].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then_some(v)
}

impl Engine {
    fn project_config_site(&self, name: &str) -> Result<Site, String> {
        self.config.get().sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site \"{name}\" not found"))
    }

    /// projectConfigPhpRuntime: one installed PHP version as the plan sees it.
    fn project_php_runtime(&self, site: &Site, version: &str, config: &ProjectConfig, default: Option<&str>) -> Option<PhpRuntime> {
        let (ver, ini_path, bin, _) = self.php_target(Some(version))?;
        let wants_extensions = config.php_extensions.as_ref().is_some_and(|e| !e.is_empty());
        let (mut enabled, mut available, mut modules_known) = (vec![], vec![], !wants_extensions);
        if wants_extensions {
            let list = self.php_extensions(Some(&ver)).ok().unwrap_or(Value::Null);
            let list = list["extensions"].as_array().cloned().unwrap_or_default();
            let name = |e: &Value| e["name"].as_str().map(str::to_lowercase);
            enabled = list.iter().filter(|e| e["enabled"] == true).filter_map(name).collect();
            available = list.iter().filter_map(name).collect();
            modules_known = list.iter().any(|e| e["builtin"] == true);
            // Windows lists only ext/ files: the compiled-in modules come from `php -n -m`.
            if cfg!(windows) {
                if let Ok((mods, _)) = crate::services::php_ini::php_modules(&bin, &["-n"]) {
                    modules_known = true;
                    for m in mods.iter().map(|m| m.to_lowercase()) {
                        if !enabled.contains(&m) {
                            enabled.push(m.clone());
                        }
                        if !available.contains(&m) {
                            available.push(m);
                        }
                    }
                }
            }
        }
        let keys: Vec<&str> = config.php_ini.iter().flatten().map(|(k, _)| k.as_str()).collect();
        let (mut ini, mut ini_error) = (vec![], None);
        if !keys.is_empty() {
            match crate::base::atomic::read_to_edit(&ini_path) {
                Ok(text) => {
                    let values = crate::services::php_ini::read_values(&text, &keys);
                    ini = keys.iter().filter_map(|k| values.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
                }
                // (No php.ini yet: every value is new.)
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => ini_error = Some(format!("{}: {e}", ini_path.display())),
            }
        }
        let installed: Vec<String> = self.php_versions_all().into_iter().map(|(v, _)| v).collect();
        let mut shared_with: Vec<String> = self
            .config
            .get()
            .sites
            .iter()
            .filter(|s| s.name != site.name && !not_php(&s.framework()))
            .filter(|s| match crate::services::site_php::choose(&installed, s.php.as_deref()) {
                crate::services::site_php::Choice::Installed(v) => v == ver,
                _ => default == Some(ver.as_str()),
            })
            .map(|s| s.name.clone())
            .collect();
        shared_with.sort();
        Some(PhpRuntime { version: ver, enabled, available, modules_known, ini, ini_error, shared_with })
    }

    /// The `services` an export of this site lists: what its config points at, matched with the
    /// EnvKit server on that port.
    pub(crate) fn project_exported_services(&self, site: &Site) -> Vec<services::Service> {
        let uses = services::project_uses(&site.app_dir(), site.is_laravel());
        let ids: Vec<&str> = uses.iter().flat_map(|u| u.ids.iter().copied()).collect();
        services::exported(&uses, &self.project_service_facts(&ids))
    }

    /// Installs a service the file lists, when it is still missing. It never switches a version
    /// that is in use: what is installed by now belongs to every site.
    async fn install_project_service(&self, id: &str, version: &str, progress: &crate::base::progress::Recorder) -> Result<(), String> {
        let known = services::find(id).ok_or_else(|| format!("no service {id:?}"))?;
        if self.project_service_facts(&[id]).iter().any(|f| !f.installed.is_empty()) {
            return Err(format!("{} was installed in the meantime — reload the plan", known.label));
        }
        let (rec, label) = (progress.clone(), known.label);
        let report = std::sync::Arc::new(move |m: &str, p: Option<f64>| rec.say(&format!("{label}: {m}"), p));
        self.install_service_with(known.unit, Some(version), report).await.map(|_| ())
    }

    /// projectConfigEnv: what the planner needs to know about this machine. A database engine
    /// that isn't both installed and running reads as unknown ("it will be started"), never as
    /// "the database is missing"; MySQL is looked up only when the site's own config points at
    /// EnvKit's server.
    async fn project_config_env(&self, site: &Site, framework: &str, config: &ProjectConfig) -> Env {
        let cfg = self.config.get();
        let all = self.php_versions_all();
        let installed_php: Vec<String> = all.iter().map(|(v, _)| v.clone()).collect();
        let default_php = installed_php.last().cloned();
        let web_server = crate::services::web_server::unit(&cfg.web_server).to_string();
        let mut installed_node = vec![];
        if config.node.is_some() {
            installed_node = crate::services::installer::installed_versions(&self.data, "nodejs");
            // nvm is optional: the bundled Node versions still count.
            let nvm = crate::services::nvm::status();
            installed_node.extend(nvm["installedVersions"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)));
        }
        let mut databases = vec![];
        if let Some(dbs) = config.databases.as_ref().filter(|d| !d.is_empty()) {
            let shell = self.databases_shell();
            let site_port = crate::sites::doctor::site_database(&site.app_dir()).and_then(|(_, _, p)| p);
            let mut engines: Vec<&str> = vec![];
            for d in dbs {
                if !engines.contains(&d.engine.as_str()) {
                    engines.push(&d.engine);
                }
            }
            for engine in engines {
                let card = shell["engines"].as_array().and_then(|l| l.iter().find(|c| c["engine"] == engine)).cloned().unwrap_or(Value::Null);
                let state = if engine == "mysql" && site_port.is_some_and(|p| p != cfg.ports.mysql) {
                    DbState::Blocked(Reason::new("dbForeignPort", &[("port", &site_port.unwrap_or_default().to_string())]))
                } else if card["installed"] != true {
                    DbState::Blocked(Reason::new("dbNotInstalled", &[("engine", plan::db_engine_label(engine))]))
                } else if card["running"] != true {
                    DbState::Unknown
                } else {
                    let id = if engine == "mysql" { "mariadb" } else { engine };
                    match self.db("list", id, None).await {
                        Ok(v) => DbState::Known(v.as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect()),
                        Err(_) => DbState::Unknown,
                    }
                };
                databases.push((engine.to_string(), state));
            }
        }
        // The same "taken" rule set_site_domain enforces.
        let mut hostname_owners = vec![];
        if config.domain.is_some() || config.aliases.as_ref().is_some_and(|a| !a.is_empty()) {
            for other in cfg.sites.iter().filter(|s| s.name != site.name) {
                for h in other.hostnames(&cfg.tld) {
                    hostname_owners.push((h, other.name.clone()));
                }
            }
        }
        // FrankenPHP serves web requests with its own embedded PHP.
        let fp_binary = || self.manifests.iter().find(|m| m.id == "frankenphp").and_then(|m| m.resolve_binary(&self.data));
        let frankenphp_php = if config.php.is_some() && web_server == "frankenphp" { frankenphp_php_version(fp_binary(), crate::services::frankenphp::dir(&self.data).join("empty-ini")).await } else { None };
        let declares_runtime = config.php_extensions.as_ref().is_some_and(|e| !e.is_empty()) || config.php_ini.as_ref().is_some_and(|i| !i.is_empty());
        let (mut php_runtime, mut frankenphp_extensions) = (None, None);
        if declares_runtime && !not_php(framework) {
            let pin_frozen = config.php.as_deref().is_some_and(|spec| plan::frankenphp_blocks_php(spec, &web_server, frankenphp_php.as_deref()));
            if let Some(version) = plan::php_target(config, site, &installed_php, default_php.as_deref(), pin_frozen) {
                php_runtime = self.project_php_runtime(site, &version, config, default_php.as_deref());
            }
            if web_server == "frankenphp" && config.php_extensions.as_ref().is_some_and(|e| !e.is_empty()) {
                let fp = self.frankenphp_extensions().await;
                let names = |k: &str| fp[k].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_lowercase)).collect::<Vec<_>>();
                let (available, builtin) = (names("available"), names("builtin"));
                if !available.is_empty() || !builtin.is_empty() {
                    frankenphp_extensions = Some(names("enabled").into_iter().chain(builtin).collect());
                }
            }
        }
        // The closest one of a listed service too: the plan names it only when it is available here.
        let mut listed: Vec<&str> = config.services.iter().flatten().map(|s| s.id).collect();
        listed.extend(listed.clone().into_iter().filter_map(|id| services::find(id)?.closest));
        let services = if listed.is_empty() { vec![] } else { self.project_service_facts(&listed) };
        Env {
            tld: cfg.tld.clone(),
            installed_php,
            default_php,
            installed_node,
            web_server,
            frankenphp_php,
            unavailable_web_servers: spec::WEB_SERVERS.iter().filter(|s| crate::services::web_server::problem(s).is_some()).map(|s| s.to_string()).collect(),
            is_laravel: site.is_laravel(),
            databases,
            services,
            hostname_owners,
            php_runtime,
            frankenphp_extensions,
        }
    }

    async fn project_config_state(&self, name: &str) -> Result<State, String> {
        let site = self.project_config_site(name)?;
        let mut plan = json!({
            "site": name,
            "path": site.root.join(spec::CONFIG_FILE),
            "present": false,
            "localPath": site.root.join(spec::LOCAL_FILE),
            "localPresent": false,
            "errors": [],
            "items": [],
            "changes": 0,
            "blocked": 0,
        });
        let loaded = match spec::load(&site.root) {
            Ok(None) => return Ok(State { plan, site, items: vec![], loaded: None }),
            Ok(Some(l)) => l,
            Err(errors) => {
                // The user's to fix, shown on the site page: a warning, never an error report.
                tracing::warn!("[project-config] {name}: envkit.json has {} problem(s): {}", errors.len(), errors.first().map(String::as_str).unwrap_or(""));
                plan["present"] = json!(true);
                plan["localPresent"] = json!(site.root.join(spec::LOCAL_FILE).is_file());
                plan["errors"] = json!(errors);
                return Ok(State { plan, site, items: vec![], loaded: None });
            }
        };
        let framework = site.framework();
        let env = self.project_config_env(&site, &framework, &loaded.config).await;
        let mut items = plan::plan(&loaded.config, &site, &framework, &env);
        plan::mark_local(&mut items, &loaded.local_keys);
        let count = |s: &str| items.iter().filter(|i| i.state == s).count();
        plan["present"] = json!(true);
        plan["localPresent"] = json!(loaded.local_present);
        plan["items"] = Value::Array(items.iter().map(Item::to_json).collect());
        plan["changes"] = json!(count("change"));
        plan["blocked"] = json!(count("blocked"));
        plan["removals"] = json!(count("remove"));
        if !loaded.config.ignored.is_empty() {
            let notes = loaded.config.ignored.iter().map(|key| Reason::new("serviceKeyIgnored", &[("key", key)]).to_json());
            plan["notes"] = Value::Array(notes.collect());
        }
        plan["tasks"] = Value::Array(plan::task_infos(&loaded.config, &loaded.local_keys).iter().map(crate::sites::project_tasks::TaskInfo::to_json).collect());
        Ok(State { plan, site, items, loaded: Some(loaded) })
    }

    /// getProjectConfigPlan: what the project's envkit.json asks for vs the site's current setup.
    /// Read-only.
    pub async fn project_config_plan(&self, name: &str) -> Result<Value, String> {
        Ok(Box::pin(self.project_config_state(name)).await?.plan)
    }

    /// One database the file declares, on EnvKit's server for that engine (started first).
    async fn ensure_project_database(&self, site: &Site, engine: &str, db: &str) -> Result<(), String> {
        let id = match engine {
            "mysql" => "mariadb",
            "postgres" => "postgres",
            other => return Err(format!("{} databases can't be created by this build yet", plan::db_engine_label(other))),
        };
        // The plan already blocks these; this catches a .env that changed in between.
        if engine == "mysql" {
            let ours = self.config.get().ports.mysql;
            if let Some(p) = crate::sites::doctor::site_database(&site.app_dir()).and_then(|(_, _, p)| p).filter(|p| *p != ours) {
                return Err(Reason::new("dbForeignPort", &[("port", &p.to_string())]).text());
            }
        }
        if self.supervisor.status(id).map(|s| s.state) != Some(crate::services::supervisor::State::Running) {
            // A failed start comes back as a status, not an error: name its reason.
            let st = self.supervisor.start(id).await?;
            if st.state != crate::services::supervisor::State::Running {
                return Err(st.reason.unwrap_or_else(|| format!("{id} did not start ({:?})", st.state)));
            }
        }
        let list = self.db("list", id, None).await?;
        if !list.as_array().into_iter().flatten().any(|n| n.as_str() == Some(db)) {
            self.db("create", id, Some(db)).await?;
        }
        Ok(())
    }

    /// Electron's applyProjectConfig. `items` selects plan keys; the default is every `change`
    /// except the global web server switch, PHP changes shared with other sites and services to
    /// install. `remove` and
    /// `adopt` rows apply only when named. Returns `{site, applied, skipped, errors,
    /// suggestedTasks?}` — suggested tasks are never run.
    /// `confirmed_commands`: the process commands the user saw and agreed to start
    /// (envkit-releases#265), each as the item's `confirm` text (the command plus its cwd/env
    /// lines). A selected process item whose confirm text is not in it is not applied: a command
    /// from a project file never starts on a plain Apply, and a changed folder or variable needs
    /// a new confirm.
    pub async fn apply_project_config(&self, name: &str, items: Option<Vec<String>>, confirmed_commands: &[String]) -> Result<Value, String> {
        self.apply_config(name, items, confirmed_commands, false).await
    }

    /// The same for an AI's call. Without `items` nothing that runs the project's code is applied,
    /// and `leftOut` in the answer names what was not (`plan::left_out_for_ai`).
    pub async fn apply_project_config_for_ai(&self, name: &str, items: Option<Vec<String>>, confirmed_commands: &[String]) -> Result<Value, String> {
        self.apply_config(name, items, confirmed_commands, true).await
    }

    async fn apply_config(&self, name: &str, items: Option<Vec<String>>, confirmed_commands: &[String], ai: bool) -> Result<Value, String> {
        let state = Box::pin(self.project_config_state(name)).await?;
        let Some(loaded) = state.loaded else {
            return Err(if state.plan["present"] == true { "envkit.json has problems — fix the file first." } else { "envkit.json is missing from this project." }.into());
        };
        let config = &loaded.config;
        let (site, plan_items) = (&state.site, &state.items);
        let left_out = if ai && items.is_none() { plan::left_out_for_ai(plan_items) } else { vec![] };
        let requested = items.unwrap_or_else(|| if ai { plan::default_keys_for_ai(plan_items) } else { plan::default_keys(plan_items) });
        let (mut applied, mut skipped, mut errors): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
        let mut selected = BTreeSet::new();
        for key in requested {
            let item = plan_items.iter().find(|i| i.key == key && ["change", "remove", "adopt"].contains(&i.state));
            let same_text = |x: &String, c: &str| x.trim().lines().map(str::trim).eq(c.lines().map(str::trim));
            if let Some(cmd) = item.and_then(|i| i.confirm.as_deref()).filter(|c| !confirmed_commands.iter().any(|x| same_text(x, c))) {
                errors.push(format!("{key}: starts a command from envkit.json — show it to the user and confirm it first:\n{cmd}"));
            } else if item.is_some() {
                selected.insert(key);
            } else {
                skipped.push(key);
            }
        }
        fn record(keys: Vec<String>, r: Result<(), String>, applied: &mut Vec<String>, errors: &mut Vec<String>) {
            match r {
                Ok(()) => applied.extend(keys),
                Err(e) => errors.push(format!("{}: {e}", keys.join(", "))),
            }
        }
        let chosen = |kind: &str| plan_items.iter().filter(|i| i.kind == kind && selected.contains(&i.key)).collect::<Vec<_>>();

        // 1. The web server is a machine-wide switch.
        for item in chosen("web_server") {
            let r = Box::pin(self.set_web_server(&item.wanted)).await.map(|_| ());
            record(vec![item.key.clone()], r, &mut applied, &mut errors);
        }

        // 2. Services this machine does not have. Nothing installed is switched, moved or stopped.
        let progress = crate::base::progress::Recorder::default();
        for item in chosen("service") {
            let (Some(id), Some(version)) = (item.key.strip_prefix("service:"), &item.install) else { continue };
            let r = Box::pin(self.install_project_service(id, version, &progress)).await;
            record(vec![item.key.clone()], r, &mut applied, &mut errors);
        }

        // 2b. Databases: created when missing, never dropped.
        for item in chosen("database") {
            let Some(db) = config.databases.iter().flatten().find(|d| format!("database:{}:{}", d.engine, d.name) == item.key) else { continue };
            let r = Box::pin(self.ensure_project_database(site, &db.engine, &db.name)).await;
            record(vec![item.key.clone()], r, &mut applied, &mut errors);
        }

        // 3. Registry changes, each on its own so a refused one leaves the rest.
        let p = plan::patches(config, site, plan_items, &selected);
        if let Some(v) = &p.php {
            let r = Box::pin(self.set_site_php(name, Some(v))).await.map(|_| ());
            record(vec!["php".into()], r, &mut applied, &mut errors);
        }
        if let Some(d) = &p.domain {
            let aliases = self.project_config_site(name).map(|s| s.aliases).unwrap_or_default();
            let r = Box::pin(self.set_site_domain(name, Some(d), &aliases, crate::engine::PublicHosts::KeepOrOff)).await.map(|_| ());
            record(vec!["domain".into()], r, &mut applied, &mut errors);
        }
        if let Some(a) = &p.aliases {
            let domain = self.project_config_site(name).ok().and_then(|s| s.domain);
            let r = Box::pin(self.set_site_domain(name, domain.as_deref(), a, crate::engine::PublicHosts::KeepOrOff)).await.map(|_| ());
            record(p.alias_keys.clone(), r, &mut applied, &mut errors);
        }
        if let Some(on) = p.scheduler {
            let mut patch = Map::new();
            patch.insert("enabled".into(), Value::Bool(on));
            let r = Box::pin(self.set_scheduler(name, &patch)).await.map(|_| ());
            record(vec!["scheduler".into()], r, &mut applied, &mut errors);
        }
        if let Some(w) = &p.queue_workers {
            let keys: Vec<String> = chosen("queue_worker").iter().filter(|i| i.state != "adopt").map(|i| i.key.clone()).collect();
            if !keys.is_empty() {
                let r = Box::pin(self.set_queue_workers(name, w)).await.map(|_| ());
                record(keys, r, &mut applied, &mut errors);
            }
        }
        if let Some(list) = &p.processes {
            let keys: Vec<String> = chosen("process").iter().filter(|i| i.state != "adopt").map(|i| i.key.clone()).collect();
            if !keys.is_empty() {
                let r = Box::pin(self.set_site_processes(name, list)).await.map(|_| ());
                record(keys, r, &mut applied, &mut errors);
            }
        }

        // 3b. Ownership: what this Apply created and what was adopted, on the site.
        let adopt: Vec<String> = selected.iter().filter(|k| k.starts_with("adopt:")).cloned().collect();
        let owned = (|| -> Result<(), String> {
            let after = self.project_config_site(name)?;
            let done: BTreeSet<String> = applied.iter().chain(&adopt).cloned().collect();
            let managed = plan::next_managed(site, &after, plan_items, &done, &|k| loaded.local_keys.contains(k));
            if managed != after.project_config_managed {
                self.config.update_site(name, |s| {
                    s.project_config_managed = managed.clone();
                    Ok(())
                }).map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        match owned {
            Ok(()) => applied.extend(adopt),
            Err(e) => errors.push(format!("{}could not record what envkit.json manages: {e}", if adopt.is_empty() { String::new() } else { format!("{}: ", adopt.join(", ")) })),
        }

        // 4. PHP extensions / php.ini values, per PHP version (they belong to the version, not the
        //    site — the plan named any other sites they reach).
        for step in plan::php_runtime_steps(config, plan_items, &selected) {
            let Some((_, ini, _, unit)) = self.php_target(Some(&step.version)) else {
                let keys: Vec<String> = step.extensions.iter().map(|(k, _)| k.clone()).chain(step.ini.iter().map(|(k, _, _)| k.clone())).collect();
                errors.push(format!("{}: PHP {} is not installed", keys.join(", "), step.version));
                continue;
            };
            for (key, ext) in &step.extensions {
                let r = Box::pin(self.set_php_extension(ext, true, Some(&step.version))).await.map(|_| ());
                record(vec![key.clone()], r, &mut applied, &mut errors);
            }
            if !step.ini.is_empty() {
                let pairs: Vec<(String, String)> = step.ini.iter().map(|(_, n, v)| (n.clone(), v.clone())).collect();
                let r = async {
                    let text = crate::base::atomic::read_to_edit(&ini).map_err(|e| format!("{}: {e}", ini.display()))?;
                    let next = crate::services::php_ini::write_values(&text, &pairs);
                    if next != text {
                        crate::base::atomic::write_edited(&ini, &next).map_err(|e| format!("{}: {e}", ini.display()))?;
                    }
                    // php reads php.ini only at start.
                    self.restart_if_running(&unit).await
                }
                .await;
                record(step.ini.iter().map(|(k, _, _)| k.clone()).collect(), r, &mut applied, &mut errors);
            }
        }

        // The install folders' php.ini copies follow (#221); this runs outside the op layer (MCP).
        self.sync_php_install_copies();
        let mut out = json!({ "site": name, "applied": applied, "skipped": skipped, "errors": errors });
        if !left_out.is_empty() {
            out["leftOut"] = Value::Array(left_out);
        }
        let lines = progress.lines();
        if !lines.is_empty() {
            out["progress"] = json!(lines);
        }
        // hooks.post-setup only SUGGESTS tasks: Apply never runs a command.
        let suggested = config.hook("post-setup");
        if !suggested.is_empty() && out["applied"].as_array().is_some_and(|a| !a.is_empty()) {
            out["suggestedTasks"] = json!(suggested);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Laravel site `shop` whose project brings this envkit.json.
    fn shop(tmp: &std::path::Path, file: Value) -> std::sync::Arc<Engine> {
        let e = crate::test_engine::engine(tmp);
        let root = tmp.join("projects").join("shop");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::write(root.join(spec::CONFIG_FILE), file.to_string()).unwrap();
        e.config.add_site(Site { name: "shop".into(), root, framework: Some("laravel".into()), ..Default::default() }).unwrap();
        e
    }

    /// A project somebody else wrote: an AI that applies it without naming items starts none of
    /// its code, and the answer says what is left.
    #[tokio::test]
    async fn an_ai_call_that_names_nothing_starts_no_project_code() {
        let t = tempfile::tempdir().unwrap();
        let e = shop(
            t.path(),
            json!({ "schema": 3, "aliases": ["api.shop.test"], "scheduler": true, "queue_workers": [{ "label": "emails" }, { "label": "off", "enabled": false }], "processes": [{ "label": "vite", "command": "npm run dev" }] }),
        );
        let r = crate::api::mcp_tools::call(&e, "apply_project_config", json!({ "name": "shop" })).await.unwrap_or_else(|e| panic!("{}", e.message));
        let site = e.project_config_site("shop").unwrap();
        assert!(!site.scheduler_enabled(), "the scheduler runs: {r}");
        assert!(!site.queue_workers.iter().any(|w| w["label"] == "emails"), "the worker runs: {r}");
        assert!(site.processes.is_empty(), "{r}");
        assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["aliases", "queue_worker:off"]), json!([])), "{r}");
        let left: Vec<&str> = r["leftOut"].as_array().unwrap().iter().map(|l| l["key"].as_str().unwrap()).collect();
        assert_eq!(left, ["scheduler", "queue_worker:emails", "process:vite"], "{r}");
        assert!(r["leftOut"][0]["why"].as_str().unwrap().contains("runs the project's code"), "{r}");
        // Named, they are applied.
        let r = crate::api::mcp_tools::call(&e, "apply_project_config", json!({ "name": "shop", "items": ["scheduler"] })).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!((r["applied"].clone(), r.get("leftOut")), (json!(["scheduler"]), None), "{r}");
        // Where PHP is installed (Linux), the scheduler really runs by now.
        e.supervisor.stop_all().await;
    }

    /// A php.ini that can't be read is not an empty one: the plan names the problem instead of
    /// showing every value as a change.
    #[tokio::test]
    async fn a_php_ini_that_cannot_be_read_is_named() {
        let t = tempfile::tempdir().unwrap();
        let e = shop(t.path(), json!({ "schema": 2, "php": { "ini": { "memory_limit": "512M" } } }));
        crate::test_engine::install_php(&e.data, "8.5.1");
        let Some((_, ini, ..)) = e.php_target(Some("8.5.1")) else {
            crate::test_tools::note("this system's own PHP is used");
            return;
        };
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        // UTF-16, as Notepad saves it.
        std::fs::write(&ini, "\u{feff}memory_limit = 512M\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()).unwrap();
        let plan = e.project_config_plan("shop").await.unwrap();
        let item = &plan["items"][0];
        assert_eq!((item["key"].as_str(), item["state"].as_str(), item["reasonCode"].as_str()), (Some("php_ini:memory_limit"), Some("blocked"), Some("phpIniUnreadable")), "{plan}");
        let why = item["reason"].as_str().unwrap();
        assert!(why.contains("UTF-16") && why.contains("php.ini"), "{why}");
    }

    /// Another site stored with the short version uses the same php.ini.
    #[tokio::test]
    async fn a_site_with_a_short_version_shares_the_php() {
        let t = tempfile::tempdir().unwrap();
        let e = shop(t.path(), json!({}));
        for v in ["8.3.20", "8.5.1"] {
            crate::test_engine::install_php(&e.data, v);
        }
        if e.php_target(Some("8.3.20")).is_none() {
            crate::test_tools::note("this system's own PHP is used");
            return;
        }
        let root = t.path().join("projects").join("blog");
        std::fs::create_dir_all(&root).unwrap();
        e.config.add_site(Site { name: "blog".into(), root, framework: Some("laravel".into()), php: Some("8.3".into()), ..Default::default() }).unwrap();
        let site = e.project_config_site("shop").unwrap();
        let rt = e.project_php_runtime(&site, "8.3.20", &ProjectConfig::default(), Some("8.5.1")).unwrap();
        assert_eq!(rt.shared_with, ["blog"]);
    }
}
