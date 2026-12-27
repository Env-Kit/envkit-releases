//! Laravel for Go (beta) on the engine: a new app made, configured, built, migrated and served in
//! one go (`create_laravel_go_app`), an existing one prepared (`laravel_go_prepare_plan` /
//! `laravel_go_prepare`), and the site page's commands (migrate, route:list, release build). The
//! pure parts are in `laravel_go.rs`; the shared steps (the Laravel CLI, Node, Git, the database
//! server, streamed commands, the proxy) are the Laravel for Rust flow's (`engine_laravel_rust.rs`).
//!
//! The app is served like the Rust one: `laravel dev` (server + queue worker + Vite, the server
//! rebuilt on every .go change) as the site's supervised dev process on a free port (SERVER_PORT,
//! set on the process), proxied at https://<name>.test. Go needs no C compiler (SQLite is pure Go).

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use super::laravel_rust_flow::{at, command_path, find_cli, route_list_json, Toolchain};
use super::Engine;
use crate::sites::laravel_go::{self as lg, STEP_GO, STEP_MODULES};
use crate::sites::laravel_rust::{self as lr, step};
use crate::sites::laravel_setup::{self as ls, Db};

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// `go version` in `bin`.
fn probe_go(bin: &Path) -> Option<(u64, u64, u64)> {
    let go = bin.join(exe("go"));
    if !go.is_file() {
        return None;
    }
    let mut cmd = crate::base::process::std_command(&go);
    cmd.arg("version").env("GOTOOLCHAIN", "local");
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(30)).ok()?;
    if !out.status.success() {
        return None;
    }
    lg::parse_go_version(String::from_utf8_lossy(&out.stdout).lines().next()?)
}

/// Every Go EnvKit has installed (`services/go/<version>`), newest first.
#[allow(clippy::type_complexity)]
fn envkit_go_bins(data: &crate::base::paths::DataDir) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(data.root().join("services").join("go")) else { return vec![] };
    let mut v: Vec<(Option<(u64, u64, u64)>, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let bin = crate::services::runtimes::find_binary("go", &dir)?.parent()?.to_path_buf();
            Some((lg::parse_go_version(&format!("go{}", e.file_name().to_string_lossy())), bin))
        })
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.0));
    v.into_iter().map(|(_, b)| b).collect()
}

/// Go's defaults to set on a command of `go` in `bin` when its GOPROXY lists no proxy
/// (`lg::go_env_fixes`); nothing when `go env` can't be read.
fn go_env_fixes(bin: &Path) -> Vec<(&'static str, &'static str)> {
    let mut cmd = crate::base::process::std_command(bin.join(exe("go")));
    cmd.args(["env", "GOPROXY", "GOSUMDB"]).env("GOTOOLCHAIN", "local");
    match crate::base::process::output_within(cmd, std::time::Duration::from_secs(30)) {
        Ok(out) if out.status.success() => lg::go_env_fixes(&String::from_utf8_lossy(&out.stdout)),
        _ => vec![],
    }
}

/// The user's own Go: GOROOT's, PATH's, then the official installers' folders.
fn system_go_bins() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::env::var_os("GOROOT").map(|r| PathBuf::from(r).join("bin")).into_iter().collect();
    v.extend(crate::base::user_path::dirs().into_iter().filter(|d| d.join(exe("go")).is_file()));
    if cfg!(windows) {
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        v.push(pf.join("Go").join("bin"));
    } else {
        v.extend(["/usr/local/go/bin", "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    v
}

/// The first Go ≥ 1.27 here: EnvKit's active Go, its other installed versions, then the user's.
pub(crate) fn find_go(data: &crate::base::paths::DataDir, envkit_go: Option<PathBuf>) -> Option<Toolchain> {
    let fmt = |v: (u64, u64, u64)| format!("{}.{}.{}", v.0, v.1, v.2);
    let active = envkit_go.and_then(|g| g.parent().map(Path::to_path_buf));
    let mut seen: Vec<PathBuf> = vec![];
    let candidates = active.into_iter().chain(envkit_go_bins(data)).map(|b| (b, "envkit")).chain(system_go_bins().into_iter().map(|b| (b, "system")));
    for (bin, source) in candidates {
        if seen.contains(&bin) {
            continue;
        }
        seen.push(bin.clone());
        if let Some(v) = probe_go(&bin).filter(|v| lg::go_new_enough(*v)) {
            return Some(Toolchain { bin_dir: bin, version: fmt(v), source, extra: vec![] });
        }
    }
    None
}

/// The extra environment of a Laravel Go site's dev process: the server on 127.0.0.1:<port>,
/// Go, the CLI, Node and git on PATH, and Go kept to the version found (no toolchain download).
/// Returns (env, the command to run in place of `laravel dev` when the CLI is missing).
pub(crate) fn dev_env(data: &crate::base::paths::DataDir, envkit_go: Option<PathBuf>, node: Option<&Path>, port: u16, command: &str) -> (Vec<(String, String)>, String) {
    let tc = find_go(data, envkit_go);
    let cli = find_cli(data);
    let git = crate::sites::git::exe(data).ok();
    let path = command_path(tc.as_ref(), cli.as_deref(), node, git.as_deref());
    let env = vec![
        ("SERVER_HOST".to_string(), "127.0.0.1".to_string()),
        ("SERVER_PORT".to_string(), port.to_string()),
        ("PATH".to_string(), path.to_string_lossy().into_owned()),
    ];
    let command = match (command.trim(), &cli) {
        ("laravel dev", Some(c)) => format!("{} dev", crate::base::process::shell_word(c)),
        ("laravel dev", None) => "npm run dev".to_string(),
        (other, _) => other.to_string(),
    };
    (env, command)
}

/// The folders a Laravel Go site's terminal puts first: Go, the CLI's folder and git's.
pub(crate) fn terminal_dirs(tc: Option<&Toolchain>, cli: Option<&Path>, git: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for d in tc.map(|t| t.bin_dir.clone()).into_iter().chain(cli.and_then(|c| c.parent().map(Path::to_path_buf))).chain(git.and_then(|g| g.parent().map(Path::to_path_buf))) {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// The program `go build` makes in the app root (what `laravel new` and the docs name it).
pub fn release_binary(root: &Path) -> PathBuf {
    root.join(exe("app"))
}

/// Options of a new Laravel (Go) app from the dialog.
pub struct NewLaravelGo<'a> {
    pub name: &'a str,
    pub database: Db,
    pub target_dir: Option<&'a str>,
}

impl Engine {
    fn envkit_go(&self) -> Option<PathBuf> {
        Some(PathBuf::from(self.raw_binary("go"))).filter(|p| p.is_file())
    }

    async fn find_go_now(&self) -> Option<Toolchain> {
        let data = self.data.clone();
        let envkit = self.envkit_go();
        tokio::task::spawn_blocking(move || find_go(&data, envkit)).await.ok().flatten()
    }

    /// `go <args>` of the toolchain in `app`, streamed as `step_id`.
    async fn go_step(&self, step_id: &str, app: &Path, tc: &Toolchain, args: &[&str]) -> Result<String, String> {
        let mut cmd = self.app_command(&tc.bin_dir.join(exe("go")), args, app, Some(tc));
        self.go_env(&mut cmd, tc).await;
        self.stream_step(step_id, cmd, "go").await.map_err(|e| lg::explain_go_error(&e))
    }

    /// The Go environment of a command that runs `go`: the Go found is new enough, so never
    /// download another toolchain behind the user's back; and Go's default module proxy when the
    /// user's Go has none (a Go without its go.env file).
    async fn go_env(&self, cmd: &mut tokio::process::Command, tc: &Toolchain) {
        cmd.env("GOTOOLCHAIN", "local");
        let bin = tc.bin_dir.clone();
        for (k, v) in tokio::task::spawn_blocking(move || go_env_fixes(&bin)).await.unwrap_or_default() {
            cmd.env(k, v);
        }
    }

    /// An app console command: `go run . <args>` (what `laravel <args>` runs).
    async fn go_console(&self, step_id: &str, app: &Path, tc: &Toolchain, args: &[&str]) -> Result<String, String> {
        let mut all = vec!["run", "."];
        all.extend_from_slice(args);
        self.go_step(step_id, app, tc, &all).await
    }

    /// Go ≥ 1.27: one already here (EnvKit's or the user's) is used as it is, else EnvKit's Go
    /// runtime is installed (the catalog's newest).
    pub(crate) async fn ensure_go_toolchain(&self) -> Result<Toolchain, String> {
        self.rstep(STEP_GO, "Checking Go…");
        if let Some(tc) = self.find_go_now().await {
            self.rstep(STEP_GO, &format!("Go {} ({})", tc.version, if tc.source == "envkit" { "EnvKit" } else { "your install" }));
            return Ok(tc);
        }
        self.rstep(STEP_GO, &format!("Installing Go (Laravel for Go needs {}.{} or newer)…", lg::MIN_GO.0, lg::MIN_GO.1));
        let sink = crate::base::progress::current();
        let report: super::InstallReport = std::sync::Arc::new(move |m: &str, p: Option<f64>| {
            if let Some(s) = &sink {
                s.send(&ls::step_line(STEP_GO, m), p);
            }
        });
        Box::pin(self.install_service_with("go", None, report)).await.map_err(|e| at(STEP_GO, e))?;
        let tc = self.find_go_now().await.ok_or_else(|| at(STEP_GO, format!("Go was installed but no Go {}.{} or newer runs here.", lg::MIN_GO.0, lg::MIN_GO.1)))?;
        self.rstep(STEP_GO, &format!("Go {} ready", tc.version));
        Ok(tc)
    }

    fn go_env_entries(&self, app_url: &str, db: Db, db_name: &str) -> Vec<(String, String)> {
        let (h, p, u, pw, mariadb) = self.rust_db_server(db);
        lg::env_entries(app_url, db, &lr::DbServer { host: &h, port: p, user: &u, password: &pw, mariadb }, db_name)
    }

    /// The database driver in bootstrap/app.go switched to `db`, then `go mod tidy`.
    async fn go_switch_driver(&self, root: &Path, tc: &Toolchain, db: Db) -> Result<bool, String> {
        let app_go = root.join("bootstrap").join("app.go");
        let text = std::fs::read_to_string(&app_go).map_err(|e| at(step::FEATURES, format!("{}: {e}", app_go.display())))?;
        match lg::switch_db_driver(&text, db).map_err(|e| at(step::FEATURES, e))? {
            Some(new) => {
                self.rstep(step::FEATURES, &format!("bootstrap/app.go uses {}.Driver", lg::driver_package(db)));
                std::fs::write(&app_go, new).map_err(|e| at(step::FEATURES, e.to_string()))?;
                self.rstep(STEP_MODULES, "go mod tidy…");
                self.go_step(STEP_MODULES, root, tc, &["mod", "tidy"]).await.map_err(|e| at(STEP_MODULES, e))?;
                Ok(true)
            }
            None => {
                self.rstep(step::FEATURES, &format!("{}.Driver (the starter's)", lg::driver_package(db)));
                // The checklist shows the modules step either way: nothing to tidy here.
                self.rstep(STEP_MODULES, "Modules already match the driver");
                Ok(false)
            }
        }
    }

    /// What the New Laravel (Go) dialog shows before it starts.
    pub async fn laravel_go_create_plan(&self) -> Value {
        let tc = self.find_go_now().await;
        let db = |id: &str| json!({ "installed": self.service_installed(id), "running": self.service_running(id) });
        json!({
            "go": { "found": tc.is_some(), "version": tc.as_ref().map(|t| t.version.clone()), "source": tc.as_ref().map(|t| t.source), "min": format!("{}.{}", lg::MIN_GO.0, lg::MIN_GO.1) },
            "cli": { "found": super::laravel_rust_flow::current_cli(&self.data), "version": lr::CLI_VERSION },
            "node": crate::services::node_runtime::bin_dir(&self.data).is_some(),
            "git": crate::sites::git::exe(&self.data).is_ok(),
            "databases": { "pgsql": db("postgres"), "mysql": db("mariadb"), "sqlite": { "installed": true, "running": true } },
        })
    }

    /// Sites → New project → Laravel (Go): Go, Node, Git, the CLI and the database server made
    /// ready, `laravel new <name> --go`, the database driver, .env for EnvKit's servers, the
    /// database, a build, migrate, then served through `laravel dev`. Runs inside `with_create`; a
    /// failure rolls back the folder, site and database it made.
    pub async fn create_laravel_go_app(&self, o: NewLaravelGo<'_>) -> Result<Value, String> {
        let r = Box::pin(self.create_laravel_go_steps(&o)).await;
        if let Err(e) = &r {
            if let Some(op) = crate::sites::create_op::current().filter(|op| !op.cancelled() && e != crate::sites::create_op::CANCELLED) {
                self.say("Rolling back…");
                for c in self.roll_back_create(&op).await {
                    tracing::warn!("laravel go create roll-back: {c}");
                }
            }
        }
        r
    }

    async fn create_laravel_go_steps(&self, o: &NewLaravelGo<'_>) -> Result<Value, String> {
        let safe = crate::sites::laravel_create::safe_project_name(o.name);
        let site_name = safe.to_lowercase();
        if site_name.is_empty() {
            return Err("Project name is required".into());
        }
        crate::settings::config::validate_site_name(&site_name).map_err(|e| e.to_string())?;
        if self.config.get().sites.iter().any(|s| s.name == site_name) {
            return Err(format!("A site named \"{site_name}\" already exists."));
        }
        let projects = self.create_projects_dir(o.target_dir)?;
        let target = projects.join(&safe);
        if target.exists() {
            return Err(format!("Folder already exists: {}", target.display()));
        }

        let tc = self.ensure_go_toolchain().await?;
        self.rstep(step::NODE, "Checking Node.js…");
        self.ensure_installed(step::NODE, "nodejs", "Node.js").await.map_err(|e| at(step::NODE, e))?;
        self.rstep(step::NODE, "Node.js ready");
        self.rstep(step::GIT, "Checking Git…");
        self.ensure_git().await.map_err(|e| at(step::GIT, e))?;
        self.rstep(step::GIT, "Git ready");
        self.rstep(step::CLI, "Checking the Laravel CLI…");
        let cli = self.ensure_laravel_cli().await.map_err(|e| at(step::CLI, e))?;
        self.rstep(step::CLI, &format!("{}", cli.display()));
        if let Some(svc) = o.database.service() {
            self.ensure_installed(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
            self.ensure_running(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
            let db_name = crate::databases::db::name_for_site(&site_name);
            self.rstep(step::DATABASE, &format!("Creating database {db_name}…"));
            if self.ensure_new_project_database(svc, &db_name).await.map_err(|e| at(step::DATABASE, e))? {
                if let Some(op) = crate::sites::create_op::current() {
                    op.record_database_on(svc, &db_name);
                }
            }
        } else {
            self.rstep(step::DATABASE, "SQLite (a file in the app)");
        }

        // laravel new: the starter, .env + APP_KEY, npm install and a first build.
        std::fs::create_dir_all(&projects).map_err(|e| format!("{}: {e}", projects.display()))?;
        if let Some(op) = crate::sites::create_op::current() {
            op.claim_folder(target.clone());
        }
        let _making = super::Making::new(&self.creating, target.clone());
        self.rstep(step::CREATE, &format!("laravel new {safe} --go (downloads the starter, installs npm packages and compiles the app)…"));
        let started = Instant::now();
        let mut cmd = self.app_command(&cli, &["new", &safe, "--go"], &projects, Some(&tc));
        self.go_env(&mut cmd, &tc).await;
        self.stream_step(step::CREATE, cmd, "laravel new").await.map_err(|e| if e == crate::sites::create_op::CANCELLED { e } else { at(step::CREATE, lg::explain_go_error(&e)) })?;
        if !lg::is_project(&target) {
            return Err(at(step::CREATE, format!("{} is not a Laravel for Go app (no go.mod requiring go.laravel.com).", target.display())));
        }
        let create_secs = started.elapsed().as_secs();

        // The database driver: the starter is built for Postgres.
        self.go_switch_driver(&target, &tc, o.database).await?;

        // .env: laravel new wrote it from .env.example with APP_KEY.
        self.rstep(step::ENV, "Writing .env…");
        let host = format!("{site_name}.{}", self.config.get().tld);
        let db_name = crate::databases::db::name_for_site(&site_name);
        let env_path = target.join(".env");
        if !env_path.is_file() {
            std::fs::copy(target.join(".env.example"), &env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let (text, changed) = ls::patch_env(&content, &self.go_env_entries(&self.https_url(&host), o.database, &db_name));
        std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;
        self.rstep(step::ENV, &format!("Set {}", changed.join(", ")));
        if o.database == Db::Sqlite {
            std::fs::create_dir_all(target.join("storage")).map_err(|e| at(step::ENV, e.to_string()))?;
            self.rstep(step::ENV, "SQLite: storage/database.sqlite (made on first use)");
        }

        // A build with the chosen driver.
        self.rstep(step::BUILD, "go build…");
        let b = Instant::now();
        let out = release_binary(&target);
        self.go_step(step::BUILD, &target, &tc, &["build", "-o", &out.to_string_lossy(), "."]).await.map_err(|e| at(step::BUILD, e))?;
        let build_secs = b.elapsed().as_secs();
        self.rstep(step::BUILD, &format!("Built in {build_secs} s"));

        self.rstep(step::MIGRATE, "migrate --force…");
        self.go_console(step::MIGRATE, &target, &tc, &["migrate", "--force"]).await.map_err(|e| at(step::MIGRATE, e))?;

        self.rstep(step::SITE, &format!("Serving {}…", self.https_url(&host)));
        self.add_site_idempotent(&site_name, &target.to_string_lossy(), "").await.map_err(|e| at(step::SITE, e))?;
        let url = self.site_field(&site_name, "url");
        if let Ok(content) = std::fs::read_to_string(&env_path) {
            let (text, changed) = ls::patch_env(&content, &[("APP_URL".to_string(), url.trim_end_matches('/').to_string())]);
            if !changed.is_empty() {
                let _ = std::fs::write(&env_path, text);
            }
        }
        let port = self.free_dev_port();
        self.rstep(step::SITE, &format!("laravel dev on 127.0.0.1:{port}…"));
        self.set_dev_server(&site_name, Some(port), Some(&crate::services::node_runtime::dev_command("laravel-go", port))).await.map_err(|e| at(step::SITE, e))?;
        self.ensure_proxy().await.map_err(|e| at(step::SITE, e))?;
        self.say("Done");
        Ok(json!({
            "sites": self.sites_json(&self.config.get()),
            "laravelGo": {
                "name": site_name, "hostname": self.site_hostname(&site_name), "url": url, "root": target, "port": port,
                "database": o.database.connection(), "dbName": if o.database == Db::Sqlite { Value::Null } else { json!(db_name) },
                "go": tc.version, "createSeconds": create_secs, "buildSeconds": build_secs,
            },
        }))
    }

    /// The .env values EnvKit would set on an existing app, from the driver bootstrap/app.go lists.
    fn go_prepare_target(&self, site_name: &str, root: &Path, content: &str) -> (Option<Db>, Vec<(String, String)>) {
        let drivers = std::fs::read_to_string(root.join("bootstrap").join("app.go")).map(|t| lg::db_drivers(&t)).unwrap_or_default();
        let current = ls::env_value(content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u));
        let from_url = current.as_ref().and_then(|(s, ..)| lr::scheme_db(s));
        let db = match drivers.as_slice() {
            [one] => Some(*one),
            _ => from_url,
        };
        let db_name = current.as_ref().map(|(.., d)| d.clone()).filter(|d| !d.is_empty() && from_url == db && db != Some(Db::Sqlite)).unwrap_or_else(|| crate::databases::db::name_for_site(site_name));
        let url = self.site_field(site_name, "url");
        let app_url = || vec![("APP_URL".to_string(), url.trim_end_matches('/').to_string())];
        let entries = match db {
            // SQLite keeps the app's own file; only APP_URL changes.
            Some(Db::Sqlite) if from_url == Some(Db::Sqlite) => app_url(),
            Some(d) => self.go_env_entries(&url, d, &db_name),
            None => app_url(),
        };
        (db, entries)
    }

    /// Site → Prepare Laravel (Go), before anything runs.
    pub async fn laravel_go_prepare_plan(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lg::is_project(&site.root) {
            return Err(format!("\"{name}\" is not a Laravel for Go app (go.mod does not require go.laravel.com)."));
        }
        let root = site.root.clone();
        let env_path = root.join(".env");
        let env_exists = env_path.is_file();
        let content = std::fs::read_to_string(if env_exists { env_path.clone() } else { root.join(".env.example") }).unwrap_or_default();
        let (db, entries) = self.go_prepare_target(name, &root, &content);
        let changes: Vec<Value> = ls::env_diff(&content, &entries).into_iter().map(|(k, cur, new)| json!({ "key": k, "current": cur, "value": new })).collect();
        let url_db = entries.iter().find(|(k, _)| k == "DATABASE_URL").and_then(|(_, v)| lr::parse_database_url(v)).map(|(.., d)| d);
        let service = db.and_then(Db::service);
        let running = service.is_some_and(|s| self.service_running(s));
        let db_name = url_db.or_else(|| ls::env_value(&content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u)).map(|(.., d)| d)).unwrap_or_default();
        let db_exists = match service {
            Some(s) if running && !db_name.is_empty() => self.db("list", s, None).await.ok().map(|l| l.as_array().is_some_and(|a| a.iter().any(|d| d == db_name.as_str()))),
            _ => None,
        };
        let tc = self.find_go_now().await;
        let cfg = self.config.get();
        let s = cfg.sites.iter().find(|s| s.name == name);
        Ok(json!({
            "root": root,
            "go": { "found": tc.is_some(), "version": tc.as_ref().map(|t| t.version.clone()), "min": format!("{}.{}", lg::MIN_GO.0, lg::MIN_GO.1) },
            "cli": find_cli(&self.data).is_some(),
            "npmInstall": !root.join("node_modules").is_dir(),
            "envExists": env_exists, "envExampleExists": root.join(".env.example").is_file(),
            "envChanges": changes,
            "keyGenerate": ls::app_key_missing(&content),
            "database": { "kind": db.map(Db::connection), "name": if service.is_some() && !db_name.is_empty() { json!(db_name) } else { Value::Null }, "service": service, "installed": service.map(|s| self.service_installed(s)), "running": running, "exists": db_exists },
            "built": release_binary(&root).is_file(),
            "devServer": s.is_some_and(|s| s.command.is_some()),
            "port": s.and_then(|s| s.proxy_port),
        }))
    }

    /// Site → Prepare Laravel (Go): Go, npm install when node_modules is missing, .env from
    /// .env.example when there is none (an existing .env changes only with `set_env`), the
    /// database on EnvKit's server, a build, APP_KEY when empty, migrate only with `migrate`,
    /// then `laravel dev` as the site's dev process. A failure puts back the .env and drops the
    /// database this run made.
    pub async fn laravel_go_prepare(&self, name: &str, set_env: bool, migrate: bool) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lg::is_project(&site.root) {
            return Err(format!("\"{name}\" is not a Laravel for Go app."));
        }
        let env_path = site.root.join(".env");
        // Put back when this fails. One that can't be read stops it here: the roll-back would take
        // it for a file this run made and delete it.
        let before = crate::base::atomic::read_if_there(&env_path).map_err(|e| format!("{}: {e}", env_path.display()))?;
        let mut made_db: Option<(String, String)> = None;
        let r = Box::pin(self.laravel_go_prepare_steps(name, &site.root, set_env, migrate, &mut made_db)).await;
        if r.is_err() {
            self.say("Rolling back…");
            let restored = match &before {
                Some(b) => std::fs::write(&env_path, b),
                None if env_path.exists() => std::fs::remove_file(&env_path),
                None => Ok(()),
            };
            if let Err(e) = restored {
                tracing::warn!("laravel go prepare roll-back .env: {e}");
            }
            if let Some((svc, db)) = made_db {
                if let Err(e) = self.db("drop", &svc, Some(&db)).await {
                    tracing::warn!("laravel go prepare roll-back database {db}: {e}");
                }
            }
        }
        r
    }

    async fn laravel_go_prepare_steps(&self, name: &str, root: &Path, set_env: bool, migrate: bool, made_db: &mut Option<(String, String)>) -> Result<Value, String> {
        let mut done: Vec<&str> = vec![];
        let tc = self.ensure_go_toolchain().await?;
        self.ensure_installed(step::NODE, "nodejs", "Node.js").await.map_err(|e| at(step::NODE, e))?;
        // Optional here: `laravel dev` falls back to `npm run dev` without it.
        if let Err(e) = self.ensure_laravel_cli().await {
            self.rstep(step::CLI, &format!("The Laravel CLI didn't install ({e}); the dev process runs `npm run dev` instead."));
        }
        if !root.join("node_modules").is_dir() {
            self.rstep(step::NPM, "npm install…");
            self.npm_step(step::NPM, root, &["install", "--no-audit", "--no-fund"], Some(&tc)).await.map_err(|e| at(step::NPM, e))?;
            done.push(step::NPM);
        }
        let env_path = root.join(".env");
        let created = !env_path.is_file();
        if created {
            let example = root.join(".env.example");
            if !example.is_file() {
                return Err(at(step::ENV, "the app has neither .env nor .env.example.".into()));
            }
            self.rstep(step::ENV, "Creating .env from .env.example…");
            std::fs::copy(&example, &env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let (db, entries) = self.go_prepare_target(name, root, &content);
        if created || set_env {
            let (text, changed) = ls::patch_env(&content, &entries);
            if !changed.is_empty() {
                self.rstep(step::ENV, &format!("Setting {}", changed.join(", ")));
                std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;
                done.push(step::ENV);
            }
        }
        // The database the .env names now, when it is on EnvKit's server.
        let content = std::fs::read_to_string(&env_path).unwrap_or_default();
        let url = ls::env_value(&content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u));
        match (db, url) {
            (Some(Db::Sqlite), Some((_, _, _, file))) => {
                let file = if Path::new(&file).is_absolute() { PathBuf::from(&file) } else { root.join(&file) };
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| at(step::DATABASE, e.to_string()))?;
                }
            }
            (Some(d), Some((_, host, port, name_in_url))) if d.service().is_some() => {
                let svc = d.service().unwrap_or_default();
                let (_, our_port, ..) = self.rust_db_server(d);
                let ours = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]") && port.unwrap_or(if d == Db::Pgsql { 5432 } else { 3306 }) == our_port;
                if ours && !name_in_url.is_empty() {
                    self.ensure_installed(step::DATABASE, svc, d.label()).await.map_err(|e| at(step::DATABASE, e))?;
                    self.ensure_running(step::DATABASE, svc, d.label()).await.map_err(|e| at(step::DATABASE, e))?;
                    self.rstep(step::DATABASE, &format!("Database {name_in_url}…"));
                    if self.ensure_database(svc, &name_in_url).await.map_err(|e| at(step::DATABASE, e))? {
                        *made_db = Some((svc.to_string(), name_in_url.clone()));
                        done.push(step::DATABASE);
                    }
                } else {
                    self.rstep(step::DATABASE, &format!("DATABASE_URL points at {host}, not EnvKit's {} — left as it is.", d.label()));
                }
            }
            _ => {}
        }
        self.rstep(step::BUILD, "go build…");
        let b = Instant::now();
        let out = release_binary(root);
        self.go_step(step::BUILD, root, &tc, &["build", "-o", &out.to_string_lossy(), "."]).await.map_err(|e| at(step::BUILD, e))?;
        self.rstep(step::BUILD, &format!("Built in {} s", b.elapsed().as_secs()));
        done.push(step::BUILD);
        if ls::app_key_missing(&content) {
            self.rstep(step::BUILD, "key:generate…");
            self.go_console(step::BUILD, root, &tc, &["key:generate"]).await.map_err(|e| at(step::ENV, e))?;
        }
        if migrate {
            self.rstep(step::MIGRATE, "migrate --force…");
            self.go_console(step::MIGRATE, root, &tc, &["migrate", "--force"]).await.map_err(|e| at(step::MIGRATE, e))?;
            done.push(step::MIGRATE);
        }
        let site = self.site_record(name)?;
        let port = match site.proxy_port.filter(|_| site.command.is_some()) {
            Some(p) => p,
            None => self.free_dev_port(),
        };
        self.rstep(step::SITE, &format!("laravel dev on 127.0.0.1:{port}…"));
        self.set_dev_server(name, Some(port), Some(&crate::services::node_runtime::dev_command("laravel-go", port))).await.map_err(|e| at(step::SITE, e))?;
        if let Err(e) = self.ensure_proxy().await {
            self.rstep(step::SITE, &format!("The site isn't served yet: {e}"));
        }
        done.push(step::SITE);
        self.say("Done");
        Ok(json!({ "done": done, "url": self.site_field(name, "url"), "sites": self.sites_json(&self.config.get()) }))
    }

    /// Site page commands of a Laravel (Go) site: `migrate` (migrate --force), `routes`
    /// (route:list), `build` (npm run build + go build -o app .; the binary's path back).
    pub async fn laravel_go_run(&self, name: &str, action: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lg::is_project(&site.root) {
            return Err(format!("\"{name}\" is not a Laravel for Go app."));
        }
        let root = site.root.clone();
        let tc = self.find_go_now().await.ok_or_else(|| format!("No Go {}.{} or newer — run Prepare first.", lg::MIN_GO.0, lg::MIN_GO.1))?;
        match action {
            "migrate" => {
                let content = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
                if let Some(svc) = ls::env_value(&content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u)).and_then(|(s, ..)| lr::scheme_db(&s)).and_then(Db::service) {
                    if self.service_installed(svc) {
                        self.ensure_running(step::DATABASE, svc, svc).await?;
                    }
                }
                let out = self.go_console(step::MIGRATE, &root, &tc, &["migrate", "--force"]).await?;
                Ok(json!({ "output": out }))
            }
            "routes" => {
                let out = self.go_console(step::BUILD, &root, &tc, &["route:list", "--json"]).await?;
                if let Some(routes) = route_list_json(&out) {
                    let rest: Vec<&str> = out.lines().filter(|l| !l.trim_start().starts_with('[')).collect();
                    return Ok(json!({ "output": rest.join("\n"), "routes": routes }));
                }
                let out = self.go_console(step::BUILD, &root, &tc, &["route:list"]).await?;
                Ok(json!({ "output": out, "routes": null }))
            }
            "build" => {
                self.rstep(step::NPM, "npm run build…");
                if !root.join("node_modules").is_dir() {
                    self.npm_step(step::NPM, &root, &["install", "--no-audit", "--no-fund"], Some(&tc)).await?;
                }
                let mut out = self.npm_step(step::NPM, &root, &["run", "build"], Some(&tc)).await?;
                self.rstep(step::BUILD, "go build -o app .…");
                let bin = release_binary(&root);
                out.push_str(&self.go_step(step::BUILD, &root, &tc, &["build", "-o", &bin.to_string_lossy(), "."]).await?);
                Ok(json!({ "output": out, "binary": bin }))
            }
            other => Err(format!("Unknown Laravel (Go) action {other:?} — use migrate, routes or build.")),
        }
    }

    /// A Laravel Go site's terminal: its PATH folders and the Go version for the banner.
    pub(super) fn laravel_go_terminal(&self) -> (Vec<PathBuf>, Option<String>) {
        let tc = find_go(&self.data, self.envkit_go());
        let cli = find_cli(&self.data);
        let git = crate::sites::git::exe(&self.data).ok();
        (terminal_dirs(tc.as_ref(), cli.as_deref(), git.as_deref()), tc.map(|t| t.version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_env_sets_the_server_address_and_falls_back_to_npm() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        let (env, cmd) = dev_env(&data, None, None, 3009, "laravel dev");
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("SERVER_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get("SERVER_PORT").as_deref(), Some("3009"));
        if find_cli(&data).is_none() {
            assert_eq!(cmd, "npm run dev");
        }
        assert_eq!(dev_env(&data, None, None, 3009, "npm run dev:server").1, "npm run dev:server");
    }

    #[test]
    fn finds_envkit_go_versions_newest_first() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        for v in ["1.26.11", "1.27.4", "1.27.1"] {
            let bin = t.path().join("services").join("go").join(v).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(exe("go")), "").unwrap();
        }
        let bins = envkit_go_bins(&data);
        let names: Vec<String> = bins.iter().map(|b| b.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["1.27.4", "1.27.1", "1.26.11"]);
    }

    #[test]
    fn a_site_terminal_gets_go_the_cli_and_git() {
        let tc = Toolchain { bin_dir: PathBuf::from("G0"), version: "1.27.1".into(), source: "envkit", extra: vec![] };
        let cli = PathBuf::from("C").join(exe("laravel"));
        let git = PathBuf::from("G").join(exe("git"));
        assert_eq!(terminal_dirs(Some(&tc), Some(&cli), Some(&git)), ["G0", "C", "G"].map(PathBuf::from));
        assert!(terminal_dirs(None, None, None).is_empty());
        assert_eq!(release_binary(Path::new("r")), Path::new("r").join(exe("app")));
    }
}
