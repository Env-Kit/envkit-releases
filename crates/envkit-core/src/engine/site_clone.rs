//! Sites → Duplicate on the engine (`sites.clonePlan`, `sites.clone`): the site's folder copied
//! to `<target>/<new>.cloning` and renamed when everything else worked, its database dumped and
//! imported into a new one, the config pointed at both, a WordPress database's URLs and paths
//! moved with the bundled search-replace script, then the copy added like `sites.add` (same PHP
//! version, document root and framework). A failure removes the `.cloning` folder and drops the
//! database only when this run created it. The pure parts are in `site_clone.rs`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{foreign_site_db_port, site_db_root, Engine, Making};
use crate::settings::config::Site;
use crate::sites::site_clone::{self as sc, Kind, UrlMap};
use crate::services::supervisor::State;

/// The database a copy gets.
#[derive(Debug, Clone)]
struct DbPlan {
    /// "mysql" | "postgres".
    engine: &'static str,
    /// The supervisor unit: "mariadb" | "postgres".
    unit: &'static str,
    source: String,
    target: String,
    /// Where the name is written: wp-config.php (None) or this .env key.
    env_key: Option<&'static str>,
}

struct Prep {
    source: Site,
    kind: Kind,
    new_name: String,
    target_dir: PathBuf,
    final_root: PathBuf,
    cloning: PathBuf,
    /// The folder (inside the root) whose .env names the database: the root, or Laravel's `core/`.
    env_dir: PathBuf,
    url: UrlMap,
    old_url: String,
    db: Option<DbPlan>,
    /// Why the database is not copied (the copy keeps using it), when the config names one EnvKit
    /// can't point elsewhere.
    db_note: Option<String>,
    prefix: String,
    /// A URL the WordPress config names that is not on the site's host (an imported site).
    extra_home: Option<String>,
    blockers: Vec<String>,
}

fn unit_of(engine: &str) -> &'static str {
    if engine == "mysql" { "mariadb" } else { "postgres" }
}

fn label(engine: &str) -> &'static str {
    if engine == "mysql" { "MySQL/MariaDB" } else { "PostgreSQL" }
}

impl Engine {
    fn clone_say(&self, message: &str, percent: f64) {
        if let Some(sink) = crate::base::progress::current() {
            sink.send(message, Some(percent));
        }
    }

    fn clone_prepare(&self, name: &str, new_name: Option<&str>, db_name: Option<&str>, target_dir: Option<&str>) -> Result<Prep, String> {
        let cfg = self.config.get();
        let source = cfg.sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site not found: {name}"))?;
        let mut blockers: Vec<String> = vec![];
        let root = source.root.clone();
        if source.proxy_port.is_some() || root.as_os_str().is_empty() {
            blockers.push("A proxy site has no folder to copy.".into());
        } else if !root.is_dir() {
            blockers.push(format!("The site's folder is missing: {}", root.display()));
        }
        let kind = if root.is_dir() { sc::detect(&root) } else { Kind::Generic };
        if let Some(why) = sc::refusal(&root, kind) {
            blockers.push(why);
        }
        let target_dir = match target_dir.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => match self.create_projects_dir(Some(t)) {
                Ok(d) => d,
                Err(e) => {
                    blockers.push(e);
                    root.parent().map(Path::to_path_buf).unwrap_or_default()
                }
            },
            None => root.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        let folders = crate::settings::site_root::Rule::new(self.data.root());
        blockers.extend(folders.site(&source).or_else(|| folders.refusal(&target_dir.join("new-site"))));
        let taken = |n: &str| cfg.sites.iter().any(|s| s.name.eq_ignore_ascii_case(n)) || target_dir.join(n).exists() || target_dir.join(format!("{n}{}", sc::CLONING_SUFFIX)).exists();
        let new_name = match new_name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => sc::suggest_name(name, &taken),
        };
        if crate::settings::config::validate_site_name(&new_name).is_err() {
            blockers.push(format!("\"{new_name}\" can't be a site name: use letters, digits, '-', '_' and '.' (at most 63)."));
        }
        let new_site = Site { name: new_name.clone(), ..Default::default() };
        let (old_host, new_host) = (source.hostname(&cfg.tld), new_site.hostname(&cfg.tld));
        if cfg.sites.iter().any(|s| s.name.eq_ignore_ascii_case(&new_name)) {
            blockers.push(format!("There is already a site named {new_name}."));
        } else if cfg.sites.iter().any(|s| s.hostnames(&cfg.tld).contains(&new_host)) {
            blockers.push(format!("{new_host} is already a site's address."));
        }
        let (final_root, cloning) = sc::target_paths(&target_dir, &new_name);
        if final_root.exists() {
            blockers.push(format!("A folder named {new_name} already exists in {}.", target_dir.display()));
        } else if cloning.exists() && !cloning.join(sc::MARKER).is_file() {
            blockers.push(format!("A folder named {} is in the way in {}.", cloning.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), target_dir.display()));
        }
        if !target_dir.as_os_str().is_empty() && !target_dir.is_dir() {
            blockers.push(format!("The folder for the copy is missing: {}", target_dir.display()));
        }
        if crate::settings::project_roots::same_or_nested(&final_root, &root) {
            blockers.push("The copy can't go inside the site's own folder.".into());
        }
        let https = crate::services::web_server::site_ports(&cfg).1;
        let port = if https == 443 { String::new() } else { format!(":{https}") };
        let url = UrlMap { old_host: old_host.clone(), new_host: new_host.clone(), new_url: format!("https://{new_host}{port}") };
        let old_url = format!("https://{old_host}{port}");

        // The database.
        let env_dir = site_db_root(&source);
        let detected = if root.is_dir() { crate::sites::doctor::site_database_detail(&env_dir) } else { None };
        let (mut db, mut db_note, mut prefix, mut extra_home) = (None, None, "wp_".to_string(), None);
        if let Some(Err(e @ crate::databases::db_server::Elsewhere::Socket(_))) = detected.as_ref().map(|_| self.site_config_server(&env_dir)) {
            blockers.push(format!("{name}: {e}: EnvKit can only copy a database it runs."));
        }
        let target_db = db_name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| sc::suggest_db_name(&new_name));
        let want = |engine: &'static str, source_db: String, env_key: Option<&'static str>, host: Option<String>, port: Option<u16>, blockers: &mut Vec<String>| {
            if let Some(h) = host.as_deref() {
                let (local, p) = sc::db_host(h);
                if !local {
                    blockers.push(format!("{name}'s database is on another server ({h}): EnvKit can only copy a database it runs."));
                }
                if let Some(p) = port.or(p) {
                    if let Err(e) = foreign_site_db_port(&cfg, name, engine, p, "copy it with that server's own tools", "duplicating a site on an extra version is not in this build yet") {
                        blockers.push(e);
                    }
                }
            } else if let Some(p) = port {
                if let Err(e) = foreign_site_db_port(&cfg, name, engine, p, "copy it with that server's own tools", "duplicating a site on an extra version is not in this build yet") {
                    blockers.push(e);
                }
            }
            if let Err(e) = crate::databases::db::validate_name(&target_db) {
                blockers.push(format!("Database name: {e}"));
            } else if target_db == source_db {
                blockers.push("The copy needs a database of its own: choose another name.".into());
            }
            let unit = unit_of(engine);
            let installed = self.manifests.iter().find(|m| m.id == unit).is_some_and(|m| m.resolve_binary(&self.data).is_some());
            if !installed || crate::databases::db::tool(&self.data, unit, "dump").is_err() || crate::databases::db::tool(&self.data, unit, "client").is_err() {
                blockers.push(format!("{} is not installed in EnvKit, so the database can't be copied.", label(engine)));
            }
            Some(DbPlan { engine, unit, source: source_db, target: target_db.clone(), env_key })
        };
        if kind.is_wordpress() {
            let (host, p) = sc::wp_db_host_and_prefix(&root, kind);
            prefix = p;
            match detected.as_ref().filter(|d| !d.from_url && d.engine == "mysql") {
                Some(d) => db = want("mysql", d.name.clone(), (kind == Kind::Bedrock).then_some("DB_NAME"), host, d.port, &mut blockers),
                None => blockers.push(format!("No database name in {}.", if kind == Kind::Bedrock { ".env" } else { "wp-config.php" })),
            }
            if kind == Kind::WordPress {
                extra_home = sc::wp_define(&std::fs::read_to_string(root.join("wp-config.php")).unwrap_or_default(), "WP_HOME");
            } else {
                extra_home = sc::env_value(&root, "WP_HOME");
            }
        } else if let Some(d) = &detected {
            if d.from_url || d.source != ".env" {
                db_note = Some(format!("The database is named in {} ({}): the copy keeps using the same database.", d.source, d.name));
            } else {
                db = want(d.engine, d.name.clone(), Some("DB_DATABASE"), sc::env_value(&env_dir, "DB_HOST"), d.port, &mut blockers);
            }
        }
        Ok(Prep { source, kind, new_name, target_dir, final_root, cloning, env_dir, url, old_url, db, db_note, prefix, extra_home, blockers })
    }

    /// sites.clonePlan: what Duplicate would do, read-only. `{ name, kind, root, newName,
    /// targetDir, targetRoot, oldUrl, newUrl, size, files, uploadsSize, database: {engine,
    /// source, target} | null, databaseNote, searchReplace, php, blockers }`. `blockers` (empty
    /// when the copy can be made) also names a database the server already has.
    pub async fn site_clone_plan(&self, name: &str, new_name: Option<&str>, db_name: Option<&str>, target_dir: Option<&str>) -> Result<Value, String> {
        let mut p = self.clone_prepare(name, new_name, db_name, target_dir)?;
        if let Some(db) = &p.db {
            if self.supervisor.status(db.unit).map(|s| s.state) == Some(State::Running) {
                if let Ok(list) = self.db("list", db.unit, None).await {
                    if list.as_array().into_iter().flatten().any(|n| n.as_str() == Some(db.target.as_str())) {
                        p.blockers.push(format!("A database named {} already exists.", db.target));
                    }
                }
            }
        }
        let (root, kind) = (p.source.root.clone(), p.kind);
        let size = if root.is_dir() { tokio::task::spawn_blocking(move || sc::measure(&root, kind)).await.map_err(|e| e.to_string())? } else { sc::Size::default() };
        Ok(json!({
            "name": name,
            "kind": p.kind.as_str(),
            "root": p.source.root,
            "newName": p.new_name,
            "targetDir": p.target_dir,
            "targetRoot": p.final_root,
            "oldUrl": p.old_url,
            "newUrl": p.url.new_url,
            "size": size.bytes,
            "files": size.files,
            "uploadsSize": size.uploads,
            "database": p.db.as_ref().map(|d| json!({ "engine": d.engine, "source": d.source, "target": d.target })),
            "databaseNote": p.db_note,
            "searchReplace": p.kind.is_wordpress(),
            "php": p.source.php,
            "blockers": p.blockers,
        }))
    }

    /// sites.clone: makes the copy (see the module docs). `{ site, name, url, root, database:
    /// {engine, name} | null, databaseNote, searchReplace: {tables, rows, cells, skipped} | null,
    /// leftOut, sites }`.
    pub async fn clone_site(&self, name: &str, new_name: &str, db_name: Option<&str>, target_dir: Option<&str>, skip_uploads: bool) -> Result<Value, String> {
        if new_name.trim().is_empty() {
            return Err("Enter a name for the copy.".into());
        }
        let p = self.clone_prepare(name, Some(new_name), db_name, target_dir)?;
        if let Some(b) = p.blockers.first() {
            return Err(b.clone());
        }
        // Auto-park leaves both folders alone while the copy is made.
        let _making = Making::new(&self.creating, p.final_root.clone());
        let _making_tmp = Making::new(&self.creating, p.cloning.clone());
        if let Some(db) = &p.db {
            self.clone_say(&format!("Starting {}…", label(db.engine)), 1.0);
            self.want_up(db.unit).await.map_err(|e| format!("{} did not start: {e}", label(db.engine)))?;
            let list = self.db("list", db.unit, None).await?;
            if list.as_array().into_iter().flatten().any(|n| n.as_str() == Some(db.target.as_str())) {
                return Err(format!("A database named {} already exists.", db.target));
            }
            if !list.as_array().into_iter().flatten().any(|n| n.as_str() == Some(db.source.as_str())) {
                return Err(format!("There is no database {} on {}.", db.source, label(db.engine)));
            }
        }
        if p.cloning.join(sc::MARKER).is_file() {
            std::fs::remove_dir_all(&p.cloning).map_err(|e| format!("{}: {e}", p.cloning.display()))?;
        }
        std::fs::create_dir_all(&p.cloning).map_err(|e| format!("{}: {e}", p.cloning.display()))?;
        let _ = std::fs::write(p.cloning.join(sc::MARKER), "EnvKit is making a copy of a site here.\n");
        let mut created_db = false;
        let out = self.clone_steps(&p, skip_uploads, &mut created_db).await;
        match out {
            Ok(v) => {
                self.emit_sites();
                Ok(v)
            }
            Err(e) => {
                if p.cloning.exists() {
                    if let Err(err) = std::fs::remove_dir_all(&p.cloning) {
                        tracing::warn!("clone cleanup: {}: {err}", p.cloning.display());
                    }
                }
                if let (Some(db), true) = (&p.db, created_db) {
                    if let Err(err) = self.db("drop", db.unit, Some(&db.target)).await {
                        tracing::warn!("clone cleanup: drop {}: {err}", db.target);
                    }
                }
                Err(e)
            }
        }
    }

    async fn clone_steps(&self, p: &Prep, skip_uploads: bool, created_db: &mut bool) -> Result<Value, String> {
        let (root, cloning, kind) = (p.source.root.clone(), p.cloning.clone(), p.kind);
        // 1. Files (5–50%).
        self.clone_say(&format!("Copying {}…", root.display()), 3.0);
        let sink = crate::base::progress::current();
        let report = tokio::task::spawn_blocking(move || {
            let size = sc::measure(&root, kind);
            let total = if skip_uploads { size.bytes.saturating_sub(size.uploads) } else { size.bytes }.max(1);
            let mut last = 0u64;
            sc::copy_tree(&root, &cloning, kind, skip_uploads, &mut |done| {
                // About one line per 2% of the bytes.
                if done.saturating_sub(last) * 50 >= total {
                    last = done;
                    if let Some(s) = &sink {
                        s.send(&format!("Copied {} of {} MB", done / 1_048_576, total / 1_048_576), Some(5.0 + 45.0 * (done.min(total) as f64 / total as f64)));
                    }
                }
            })
        })
        .await
        .map_err(|e| e.to_string())??;

        // 2. The config points at the copy's database and URL.
        self.clone_say("Pointing the copy at its own database and address…", 52.0);
        let env_rel = p.env_dir.strip_prefix(&p.source.root).map(Path::to_path_buf).unwrap_or_default();
        let target_db = p.db.as_ref().map(|d| d.target.clone());
        match p.kind {
            Kind::WordPress => {
                let f = p.cloning.join("wp-config.php");
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                let out = sc::rewrite_wp_config(&text, target_db.as_deref(), &p.url)?;
                crate::base::atomic::write_atomic(&f, out.as_bytes()).map_err(|e| format!("{}: {e}", f.display()))?;
            }
            Kind::Bedrock | Kind::Generic => {
                let f = p.cloning.join(&env_rel).join(".env");
                if let Ok(text) = std::fs::read_to_string(&f) {
                    let set: Vec<(&str, String)> = p.db.as_ref().and_then(|d| d.env_key.map(|k| (k, d.target.clone()))).into_iter().collect();
                    let urls: &[&str] = if p.kind == Kind::Bedrock { &["WP_HOME", "WP_SITEURL"] } else { &["APP_URL"] };
                    let out = sc::rewrite_env(&text, &set, urls, &p.url);
                    if out != text {
                        crate::base::atomic::write_atomic(&f, out.as_bytes()).map_err(|e| format!("{}: {e}", f.display()))?;
                    }
                }
            }
        }

        // 3. The database (55–80%).
        let mut search = Value::Null;
        if let Some(db) = &p.db {
            let cfg = self.config.get();
            let tmp = self.data.root().join("tmp");
            std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let dump = tmp.join(format!("clone-{}-{stamp}.sql", p.new_name));
            self.clone_say(&format!("Exporting database {}…", db.source), 55.0);
            let (data, ports, unit, src) = (self.data.clone(), cfg.ports.clone(), db.unit, db.source.clone());
            let file = dump.clone();
            let dumped = tokio::task::spawn_blocking(move || crate::databases::db_snapshots::dump_to(&data, &ports, unit, &src, &file)).await.map_err(|e| e.to_string())?;
            let imported = async {
                dumped?;
                self.clone_say(&format!("Creating database {}…", db.target), 65.0);
                self.db("create", db.unit, Some(&db.target)).await?;
                *created_db = true;
                self.clone_say(&format!("Importing into {}…", db.target), 68.0);
                let (data, ports, unit, target, file) = (self.data.clone(), cfg.ports.clone(), db.unit, db.target.clone(), dump.clone());
                tokio::task::spawn_blocking(move || crate::databases::db_snapshots::import_into(&data, &ports, unit, &target, &file)).await.map_err(|e| e.to_string())?
            }
            .await;
            let _ = std::fs::remove_file(&dump);
            imported.map_err(|e| format!("The database was not copied: {e}"))?;

            // 4. WordPress: the old URL and folder → the copy's, in every table (80–92%).
            if p.kind.is_wordpress() {
                self.clone_say("Replacing the old address in the copied database…", 80.0);
                let job = json!({
                    "pairs": sc::pairs(&p.url, &p.source.root, &p.final_root, p.extra_home.as_deref()),
                    "prefix": p.prefix,
                    "newUrl": p.url.new_url,
                    "skipColumns": ["guid"],
                });
                let (php, ini) = self.php_cli(p.source.php.as_deref())?;
                let (data, ports, target) = (self.data.clone(), cfg.ports.clone(), db.target.clone());
                search = tokio::task::spawn_blocking(move || run_search_replace(&php, ini.as_deref(), &data, &ports, &target, &job)).await.map_err(|e| e.to_string())??;
            }
        }

        // 5. The folder gets its name, and the copy is added (92–100%).
        self.clone_say(&format!("Adding {}…", p.new_name), 92.0);
        let _ = std::fs::remove_file(p.cloning.join(sc::MARKER));
        std::fs::rename(&p.cloning, &p.final_root).map_err(|e| format!("{} → {}: {e}", p.cloning.display(), p.final_root.display()))?;
        let s = &p.source;
        let cfg_now = self.config.get();
        let record = Site {
            name: p.new_name.clone(),
            root: p.final_root.clone(),
            doc_root: s.doc_root.clone(),
            php: s.php.clone(),
            framework: s.framework.clone(),
            force_https: s.force_https,
            rewrite: s.rewrite.clone(),
            serve_mode: s.serve_mode.clone(),
            build_script: s.build_script.clone(),
            start_script: s.start_script.clone(),
            output_dir: s.output_dir.clone(),
            group: s.group.clone(),
            ..cfg_now.share_protection_of(s)
        };
        let site = match Box::pin(self.add_site_record(record)).await {
            Ok(site) => site,
            Err(e) => {
                // Back under the .cloning name, which the failure cleanup removes.
                let _ = std::fs::rename(&p.final_root, &p.cloning);
                return Err(e);
            }
        };
        self.clone_say("Done", 100.0);
        Ok(json!({
            "site": site,
            "name": p.new_name,
            "url": p.url.new_url,
            "root": p.final_root,
            "database": p.db.as_ref().map(|d| json!({ "engine": d.engine, "name": d.target })),
            "databaseNote": p.db_note,
            "searchReplace": search,
            "leftOut": report.left_out,
            "sites": self.sites_json(&self.config.get()),
        }))
    }

}

/// `php -n` with mysqli (the copy's PHP has no php.ini here: its auto_prepend_file and other
/// settings are for serving), the script and the job written to the data folder's tmp and
/// removed after. Answers the script's `{tables, rows, cells, skipped, home}`.
fn run_search_replace(php: &Path, ini: Option<&Path>, data: &crate::base::paths::DataDir, ports: &crate::settings::config::Ports, database: &str, job: &Value) -> Result<Value, String> {
    let tmp = data.root().join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let (script, job_file) = (tmp.join(format!("wp-search-replace-{stamp}.php")), tmp.join(format!("wp-search-replace-{stamp}.json")));
    let result = (|| {
        std::fs::write(&script, sc::SEARCH_REPLACE_PHP).map_err(|e| format!("{}: {e}", script.display()))?;
        std::fs::write(&job_file, job.to_string()).map_err(|e| format!("{}: {e}", job_file.display()))?;
        let mut cmd = crate::base::process::std_command(php);
        cmd.arg("-n");
        if let Some(dir) = extension_dir(php, ini) {
            cmd.arg("-d").arg(format!("extension_dir={}", dir.display()));
        }
        cmd.args(["-d", "extension=mysqli", "-d", "memory_limit=-1", "-d", "display_errors=stderr", "-d", "log_errors=0"]);
        cmd.arg(&script).arg(&job_file);
        cmd.env("PHP_INI_SCAN_DIR", "").env("ENVKIT_SR_USER", "root").env("ENVKIT_SR_DB", database).env("ENVKIT_SR_PASS", crate::databases::db::root_password_for(ports.mysql).unwrap_or_default());
        if cfg!(windows) {
            cmd.env("ENVKIT_SR_HOST", "127.0.0.1").env("ENVKIT_SR_PORT", ports.mysql.to_string());
        } else {
            cmd.env("ENVKIT_SR_HOST", "localhost").env("ENVKIT_SR_PORT", ports.mysql.to_string()).env("ENVKIT_SR_SOCKET", data.run().join("mysqld.sock"));
        }
        let o = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| format!("{}: {e}", php.display()))?;
        let stdout = String::from_utf8_lossy(&o.stdout);
        let stderr = crate::databases::db::redact(&String::from_utf8_lossy(&o.stderr), ports.mysql);
        if !o.status.success() {
            let tail: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            return Err(format!("The address search-replace failed: {}", tail[tail.len().saturating_sub(3)..].join(" — ")));
        }
        stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).ok_or_else(|| format!("The address search-replace gave no result: {}", stdout.trim()))
    })();
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&job_file);
    result
}

/// The `extension_dir` the version's php.ini sets, else `<php dir>/ext` on Windows (PHP's
/// built-in default there is C:\php\ext); elsewhere the built-in default is the right one.
fn extension_dir(php: &Path, ini: Option<&Path>) -> Option<PathBuf> {
    let from_ini = ini.and_then(|i| crate::base::atomic::read_to_edit(i).ok()).and_then(|t| {
        t.lines().map(str::trim).filter(|l| !l.starts_with(';')).find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "extension_dir").then(|| PathBuf::from(v.trim().trim_matches(['"', '\''])))
        })
    });
    let dir = php.parent().map(Path::to_path_buf).unwrap_or_default();
    match from_ini {
        Some(d) if d.is_absolute() => Some(d),
        Some(d) => Some(dir.join(d)),
        None if cfg!(windows) => Some(dir.join("ext")),
        None => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn extension_dir_from_ini_or_next_to_php() {
        let d = std::env::temp_dir().join(format!("ek-clone-ext-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let php = d.join("php.exe");
        let ini = d.join("php.ini");
        std::fs::write(&ini, "; extension_dir = \"nope\"\nextension_dir = \"ext2\"\n").unwrap();
        assert_eq!(extension_dir(&php, Some(&ini)), Some(d.join("ext2")));
        std::fs::write(&ini, "memory_limit=1G\n").unwrap();
        assert_eq!(extension_dir(&php, Some(&ini)), if cfg!(windows) { Some(d.join("ext")) } else { None });
        std::fs::remove_dir_all(&d).unwrap();
    }
}
