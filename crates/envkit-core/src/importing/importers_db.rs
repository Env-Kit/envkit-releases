//! The shared steps of the `migrateFrom*` imports (Laragon, XAMPP, WampServer), following
//! src/engine/orchestrator.ts: who holds a MySQL port (`mysqlPortOwner`), phase 1 of a
//! logical database move (`dumpImportSource`, `removeImportTempDir`), phase 2
//! (`importDumpedDatabases`, `claimMysqlPortForImport`), the missing runtimes
//! (`installMissingImportRuntimes`) and the PHP extensions another stack had on
//! (`importLaragonPhpExtensions`, `enableImportedPhpExtensions`).
//!
//! Differences from the TS: progress lines go out live as `progress` events (with the
//! request's `opId`) and are also returned with the result (`progress: [..]`); the
//! import client gets EnvKit's saved root password as `MYSQL_PWD` when the user saved one;
//! an extension is enabled through [`Engine::set_php_extension`], which checks that PHP
//! loads it and restarts a running PHP (the TS writes php.ini with `verify: false`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use regex::Regex;
use serde_json::Value;

use crate::engine::Engine;
use crate::importing::laragon_db::{
    existing_databases_note, import_dumps, import_target_note, mysql_port_owner, DumpResult, FailedDb, ImportOptions,
    MysqlPortOwner,
};
use crate::base::sync::Lock;

/// The import's progress lines, in order, each also sent live to the op's progress sink (taken
/// when it is made, on the op's task). Cheap to clone into a blocking task.
#[derive(Debug, Clone)]
pub struct Progress(Arc<Mutex<Vec<String>>>, Option<crate::base::progress::Sink>);

impl Default for Progress {
    fn default() -> Self {
        Self(Arc::default(), crate::base::progress::current())
    }
}

impl Progress {
    pub fn push(&self, line: &str) {
        tracing::info!("[import] {line}");
        self.0.guard().push(line.to_string());
        if let Some(s) = &self.1 {
            s.send(line, None);
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.guard().clone()
    }
}

/// orchestrator.ts `ImportDbSource`: whose MySQL the databases come from.
#[derive(Debug, Clone)]
pub struct ImportDbSource {
    /// "Laragon", "XAMPP", "WampServer".
    pub label: String,
    /// The source's mysqld path(s): WampServer runs MySQL and MariaDB side by side.
    pub mysqld: Vec<String>,
    /// Where the user stops the source's MySQL (None = the XAMPP Control Panel for XAMPP,
    /// else the label).
    pub where_: Option<String>,
}

/// What phase 2 brought across (`importDumpedDatabases`' result).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportedDbs {
    pub databases: Vec<String>,
    pub db_note: Option<String>,
    pub existing_note: Option<String>,
}

/// `path.dirname` for a path in either flavour (a Windows source path on any host).
fn dir_of(p: &str) -> String {
    match p.rfind(['/', '\\']) {
        Some(0) => p[..1].to_string(),
        Some(i) => p[..i].to_string(),
        None => ".".to_string(),
    }
}

/// orchestrator.ts `mysqlPortOwner` once the listener is known: with several source servers
/// (WampServer's MySQL + MariaDB) the port is the source's when ANY of them holds it.
pub fn port_owner_for_sources(listener: Option<Option<&str>>, envkit_dir: Option<&str>, sources: &[String]) -> MysqlPortOwner {
    let sources: Vec<&String> = sources.iter().filter(|m| !m.is_empty()).collect();
    if sources.is_empty() {
        return mysql_port_owner(listener, envkit_dir, None);
    }
    let owners: Vec<MysqlPortOwner> = sources.iter().map(|m| mysql_port_owner(listener, envkit_dir, Some(&dir_of(m)))).collect();
    if owners.contains(&MysqlPortOwner::Source) {
        MysqlPortOwner::Source
    } else {
        owners[0]
    }
}

/// `claimMysqlPortForImport`'s verdict for one look at the port: why the import must not
/// run, or None.
pub fn claim_note(owner: MysqlPortOwner, port: u16, source: &ImportDbSource) -> Option<String> {
    if owner == MysqlPortOwner::Source {
        return Some(crate::importing::xampp_db::import_port_held_note(&source.label, source.where_.as_deref(), port));
    }
    import_target_note(owner, port, &source.label)
}

/// `importDumpedDatabases`' `dbNote`: phase 1's note wins, else the databases that failed
/// either phase.
pub fn import_db_note(dump_note: Option<&str>, dump_failed: &[FailedDb], import_failed: &[FailedDb]) -> Option<String> {
    if let Some(n) = dump_note {
        return Some(n.to_string());
    }
    let all: Vec<&str> = dump_failed.iter().chain(import_failed).map(|f| f.db.as_str()).collect();
    (!all.is_empty()).then(|| format!("{} database(s) need manual fixes: {}", all.len(), all.join(", ")))
}

/// `[a, b].filter(Boolean).join(' ') || undefined`.
pub fn join_notes<S: AsRef<str>>(parts: &[Option<S>]) -> Option<String> {
    let s = parts.iter().flatten().map(AsRef::as_ref).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// `bestCatalogPhpMatch`: the newest offered PHP of the wanted major.minor, else the newest.
/// `offered` is lowest first, as `installer::offered_versions` lists it.
pub fn best_catalog_php(want: &str, offered: &[String]) -> Option<String> {
    let mm = major_minor(want);
    let prefix = format!("{mm}.");
    offered.iter().rev().find(|v| v.starts_with(&prefix)).or_else(|| offered.last()).cloned()
}

/// `version.split('.').slice(0, 2).join('.')`.
pub fn major_minor(version: &str) -> String {
    version.split('.').take(2).collect::<Vec<_>>().join(".")
}

/// One install `installMissingImportRuntimes` runs: (service id, version, label).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeJob {
    pub service: &'static str,
    pub version: String,
    pub label: String,
}

/// What `installMissingImportRuntimes` installs: a MySQL/MariaDB (newest) when the source
/// has a database server and EnvKit has none, and a PHP matching the source's when EnvKit
/// has none. The labels keep the TS wording (`mysql 11.4.2`, `php 8.3.14`).
pub fn import_runtime_jobs(
    want_php: Option<&str>,
    database_server: bool,
    mysql_installed: bool,
    php_installed: bool,
    mysql_newest: Option<&str>,
    php_offered: &[String],
) -> Vec<RuntimeJob> {
    let mut jobs = vec![];
    if database_server && !mysql_installed {
        if let Some(v) = mysql_newest {
            jobs.push(RuntimeJob { service: "mariadb", version: v.to_string(), label: format!("mysql {v}") });
        }
    }
    if let Some(want) = want_php.filter(|w| !w.is_empty()) {
        if !php_installed {
            if let Some(v) = best_catalog_php(want, php_offered) {
                jobs.push(RuntimeJob { service: "php", label: format!("php {v}"), version: v });
            }
        }
    }
    jobs
}

/// The extensions a php.ini turns on (`extension=php_curl.dll`, `extension=gd`), lower-cased
/// and in order without repeats (`importLaragonPhpExtensions`).
#[allow(clippy::unwrap_used)] // constant pattern
pub fn laragon_ini_extensions(ini: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)^\s*extension\s*=\s*(?:php_)?([A-Za-z0-9_]+)(?:\.dll)?\s*$").unwrap());
    let mut out: Vec<String> = vec![];
    for line in ini.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(name) = re.captures(line).and_then(|c| c.get(1)).map(|m| m.as_str().to_lowercase()) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The newest Laragon PHP folder's php.ini (`bin/php/*/php.ini`, sorted as strings, last).
pub fn newest_laragon_php_ini(root: &Path) -> Option<PathBuf> {
    let php_root = root.join("bin").join("php");
    let mut inis: Vec<PathBuf> = std::fs::read_dir(&php_root)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path().join("php.ini"))
        .filter(|p| p.is_file())
        .collect();
    inis.sort();
    inis.pop()
}

/// `enableImportedPhpExtensions`' choice: each wanted extension this PHP has (by name, any
/// case) and has off, never xdebug. `available` = (name, enabled).
pub fn extensions_to_enable(wanted: &[String], available: &[(String, bool)]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for name in wanted {
        let name = name.to_lowercase();
        let Some((ext, enabled)) = available.iter().find(|(n, _)| n.to_lowercase() == name) else { continue };
        if *enabled || name == "xdebug" || out.contains(ext) {
            continue;
        }
        out.push(ext.clone());
    }
    out
}

/// `pinImportedPhp`'s match: the same full version, else the same major.minor.
pub fn match_php_version(version: &str, installed: &[String]) -> Option<String> {
    crate::importing::herd::match_installed_php(version, installed).or_else(|| crate::importing::herd::match_installed_php(&major_minor(version), installed))
}

/// The line `pinImportedPhp` adds for a site whose PHP EnvKit lacks.
pub fn php_missing_line(host: &str, version: &str, source_label: &str) -> String {
    format!("{host} uses PHP {version} in {source_label}; install it in Services → PHP to pin it.")
}

impl Engine {
    /// orchestrator.ts `mysqlPortOwner`: who listens on a MySQL `port` — EnvKit's own mysqld,
    /// the import source's (`sources`), something else, or nothing. A failed scan is an
    /// unidentified listener (`Foreign`), never "nobody listens".
    pub(crate) async fn import_port_owner(&self, port: u16, sources: &[String]) -> MysqlPortOwner {
        let platform = self.platform.clone();
        let envkit = self.mysql_manifest().and_then(|m| m.resolve_binary(&self.data)).map(|b| {
            let b = std::path::absolute(&b).unwrap_or(b);
            b.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
        });
        let sources = sources.to_vec();
        tokio::task::spawn_blocking(move || {
            let listener: Option<Option<String>> = match platform.listeners() {
                Err(_) => Some(None),
                Ok(ls) => ls.iter().find(|l| l.port == port).map(|l| {
                    l.pids.first().and_then(|pid| platform.process_exe(*pid).ok().flatten()).map(|e| e.to_string_lossy().into_owned())
                }),
            };
            port_owner_for_sources(listener.as_ref().map(|l| l.as_deref()), envkit.as_deref(), &sources)
        })
        .await
        .unwrap_or(MysqlPortOwner::Foreign)
    }

    /// `dumpImportSource`: phase 1 of a logical database move from another stack. Stops
    /// EnvKit's MySQL first only when `stop_envkit_mysql` (the listener on its port IS
    /// EnvKit's), then lets `dump` read the source into `<services>/.cache/<tmp_name>`.
    pub(crate) async fn dump_import_source<F>(&self, tmp_name: &str, dump: F, stop_envkit_mysql: bool, p: &Progress) -> DumpResult
    where
        F: FnOnce(&Path, &mut dyn FnMut(&str)) -> DumpResult + Send + 'static,
    {
        if stop_envkit_mysql {
            p.push("Stopping EnvKit MySQL…");
            // Not running — fine.
            let _ = self.supervisor.stop("mariadb").await;
        }
        let tmp = crate::services::installer::services_dir(&self.data).join(".cache").join(tmp_name);
        let (sink, dir) = (p.clone(), tmp.clone());
        let mut res = tokio::task::spawn_blocking(move || dump(&dir, &mut |m: &str| sink.push(m)))
            .await
            .unwrap_or_else(|e| DumpResult { note: Some(e.to_string()), ..Default::default() });
        res.tmp_dir = Some(tmp.to_string_lossy().into_owned());
        res
    }

    /// `removeImportTempDir`: the dump's temp dir goes once phase 2 is over, unless the temp
    /// server would not start and the note points the user at its error log there.
    pub(crate) fn remove_import_temp_dir(&self, dumped: &DumpResult) {
        let Some(dir) = dumped.tmp_dir.as_deref().filter(|_| dumped.err_log.is_none()) else { return };
        if let Err(e) = std::fs::remove_dir_all(dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("import: could not remove {dir}: {e}");
            }
        }
    }

    /// The client and defaults file phase 2 imports through: EnvKit's MariaDB client and the
    /// server's my.ini (when it exists).
    fn import_client(&self) -> (String, Option<String>) {
        let binary = self.mysql_manifest().and_then(|m| m.resolve_binary(&self.data));
        let client = crate::databases::db::tool(&self.data, "mariadb", "client").map(|c| c.to_string_lossy().into_owned()).unwrap_or_else(|_| {
            let dir = binary.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
            dir.join(format!("mysql{}", std::env::consts::EXE_SUFFIX)).to_string_lossy().into_owned()
        });
        let defaults = binary.map(|b| crate::engine::mariadb_files(&self.data, &b).0).filter(|f| f.is_file()).map(|f| f.to_string_lossy().into_owned());
        (client, defaults)
    }

    /// `importDumpedDatabases`: phase 2 — claim EnvKit's MySQL port, start its server and
    /// import what phase 1 dumped. Failures come back as `db_note`, never as an error. A
    /// source server still on EnvKit's port is not killed: the import is skipped and the
    /// note says to stop it and retry.
    pub(crate) async fn import_dumped_databases(&self, dumped: &DumpResult, source: &ImportDbSource, p: &Progress) -> ImportedDbs {
        let mut out = ImportedDbs::default();
        let mut import_failed: Vec<FailedDb> = vec![];
        if !dumped.dumps.is_empty() {
            if let Some(blocked) = self.claim_mysql_port_for_import(source, p).await {
                for d in &dumped.dumps {
                    let _ = std::fs::remove_file(&d.file);
                }
                out.db_note = Some(blocked);
                return out;
            }
            let (client, defaults) = self.import_client();
            let port = self.config.get().ports.mysql;
            let (dumps, sink) = (dumped.dumps.clone(), p.clone());
            let imp = tokio::task::spawn_blocking(move || {
                // EnvKit's saved root password, if any (TS mysqlClientEnv(targetPort)).
                let env = crate::databases::db::root_password_for(port).map(|pw| vec![("MYSQL_PWD".to_string(), pw)]);
                import_dumps(&dumps, &client, port, defaults.as_deref(), &mut |m: &str| sink.push(m), &ImportOptions { env, ..Default::default() })
            })
            .await
            .unwrap_or_else(|e| crate::importing::laragon_db::ImportResult {
                failed: dumped.dumps.iter().map(|d| FailedDb { db: d.db.clone(), error: e.to_string() }).collect(),
                ..Default::default()
            });
            out.databases = imp.imported;
            import_failed = imp.failed;
            out.existing_note = existing_databases_note(&imp.existing);
        }
        out.db_note = import_db_note(dumped.note.as_deref(), &dumped.failed, &import_failed);
        out
    }

    /// `claimMysqlPortForImport`: make sure EnvKit's MySQL — and nothing else — serves its
    /// port. Nothing is killed: another server on it refuses the import with a note. Then
    /// start EnvKit's server and look again (the source's may have started meanwhile).
    pub(crate) async fn claim_mysql_port_for_import(&self, source: &ImportDbSource, p: &Progress) -> Option<String> {
        let port = self.config.get().ports.mysql;
        if let Some(note) = claim_note(self.import_port_owner(port, &source.mysqld).await, port, source) {
            return Some(note);
        }
        p.push("Starting EnvKit MySQL…");
        // Surfaced by the import if the client can't connect.
        if let Err(e) = self.supervisor.start_up("mariadb").await {
            tracing::warn!("import: EnvKit's MySQL did not start: {e}");
        }
        claim_note(self.import_port_owner(port, &source.mysqld).await, port, source)
    }

    /// Whether EnvKit has a MySQL/MariaDB server to import into.
    pub(crate) fn mysql_installed(&self) -> bool {
        self.mysql_manifest().and_then(|m| m.resolve_binary(&self.data)).is_some()
    }

    /// `installMissingImportRuntimes`: install the MySQL/MariaDB and PHP an import needs and
    /// EnvKit lacks, in parallel. Best-effort: returns the labels of what installed.
    /// `reclaim_ports` ends other stacks' web/PHP processes first (never their databases).
    /// `ENVKIT_IMPORT_NO_INSTALL` (tests) installs nothing: a real download is never run there.
    pub(crate) async fn install_missing_import_runtimes(&self, want_php: Option<&str>, database_server: bool, p: &Progress, reclaim_ports: bool) -> Vec<String> {
        let mysql_newest = self.catalog_id("mariadb").ok().and_then(|c| crate::services::installer::find(&c)).map(|a| a.version);
        let php_offered = self.catalog_id("php").ok().map(|c| crate::services::installer::offered_versions(&c)).unwrap_or_default();
        let jobs = import_runtime_jobs(want_php, database_server, self.mysql_installed(), !self.php_versions_all().is_empty(), mysql_newest.as_deref(), &php_offered);
        if jobs.is_empty() || std::env::var_os("ENVKIT_IMPORT_NO_INSTALL").is_some() {
            return vec![];
        }
        if reclaim_ports {
            let _ = self.kill_competing().await;
        }
        p.push(&format!("Installing {} in parallel…", jobs.iter().map(|j| j.label.as_str()).collect::<Vec<_>>().join(" + ")));
        let (a, b) = tokio::join!(Box::pin(self.install_for_import(jobs.first(), p)), Box::pin(self.install_for_import(jobs.get(1), p)));
        [a, b].into_iter().flatten().collect()
    }

    /// `installForImport`: one install of an import, its steps among the import's lines (live
    /// too); its label when it installed.
    async fn install_for_import(&self, job: Option<&RuntimeJob>, p: &Progress) -> Option<String> {
        let j = job?;
        let p = p.clone();
        self.install_service_with(j.service, Some(&j.version), std::sync::Arc::new(move |m: &str, _: Option<f64>| p.push(m))).await.is_ok().then(|| j.label.clone())
    }

    /// `enableImportedPhpExtensions`: turn on, in EnvKit's default PHP, the extensions another
    /// stack had on — only ones this PHP has, never xdebug. Returns the names turned on; one
    /// PHP can't load is left off. No PHP installed = nothing.
    pub(crate) async fn enable_imported_php_extensions(&self, wanted: &[String]) -> Vec<String> {
        if wanted.is_empty() {
            return vec![];
        }
        let Ok(list) = self.php_extensions(None) else { return vec![] };
        let available: Vec<(String, bool)> = list["extensions"]
            .as_array()
            .map(|a| a.iter().filter_map(|e| Some((e["name"].as_str()?.to_string(), e["enabled"].as_bool().unwrap_or(false)))).collect())
            .unwrap_or_default();
        let mut enabled = vec![];
        for name in extensions_to_enable(wanted, &available) {
            if self.set_php_extension(&name, true, None).await.is_ok() {
                enabled.push(name);
            }
        }
        enabled
    }

    /// `importLaragonPhpExtensions`: the extensions the newest Laragon PHP's php.ini loads,
    /// mirrored into EnvKit's default PHP.
    pub(crate) async fn import_laragon_php_extensions(&self, root: Option<&str>) -> Vec<String> {
        let root = PathBuf::from(self.resolve_laragon_root(root));
        let Some(ini) = newest_laragon_php_ini(&root) else { return vec![] };
        let Ok(text) = std::fs::read_to_string(&ini) else { return vec![] };
        self.enable_imported_php_extensions(&laragon_ini_extensions(&text)).await
    }

    /// `pinImportedPhp`: pin each imported site to the PHP its old stack gave it when EnvKit
    /// has that version (full, else major.minor). Returns the note for the ones it lacks.
    /// `not_pinned` (sites the import skipped) only feeds the note.
    pub(crate) async fn pin_imported_php(&self, wanted: &[(String, String, String)], source_label: &str, not_pinned: &[(String, String)]) -> Option<String> {
        if wanted.is_empty() && not_pinned.is_empty() {
            return None;
        }
        let installed: Vec<String> = self.php_versions_all().into_iter().map(|(v, _)| v).collect();
        let mut missing = vec![];
        for (name, host, version) in wanted {
            match match_php_version(version, &installed) {
                // The pin is best-effort: the site is imported either way.
                Some(v) => {
                    let _ = self.set_site_php(name, Some(&v)).await;
                }
                None => missing.push(php_missing_line(host, version, source_label)),
            }
        }
        for (host, version) in not_pinned {
            if match_php_version(version, &installed).is_none() {
                missing.push(php_missing_line(host, version, source_label));
            }
        }
        (!missing.is_empty()).then(|| missing.join(" "))
    }

    /// `applyImportedHostnames`: give an imported site its vhost's hostname and aliases where
    /// EnvKit accepts them, each on its own: an invalid or taken one keeps `<name>.<tld>` /
    /// drops only that alias, never the site or the others.
    pub(crate) async fn apply_imported_hostnames(&self, name: &str, hostname: Option<&str>, aliases: &[String]) {
        // Site::hostname's default: an imported `my_app.test` differs from it (myapp.test, #215),
        // so it is kept as the site's domain instead of moving the site.
        let default_host = format!("{}.{}", crate::settings::config::site_host_slug(name), self.config.get().tld);
        let mut domain: Option<String> = None;
        if let Some(h) = hostname.filter(|h| !h.is_empty() && *h != default_host) {
            match self.set_site_domain(name, Some(h), &[], crate::engine::PublicHosts::KeepOrOff).await {
                Ok(_) => domain = Some(h.to_string()),
                Err(e) => tracing::warn!("import: kept {default_host} for {name}: {e}"),
            }
        }
        if aliases.is_empty() || self.set_site_domain(name, domain.as_deref(), aliases, crate::engine::PublicHosts::KeepOrOff).await.is_ok() {
            return;
        }
        let mut kept: Vec<String> = vec![];
        for alias in aliases {
            let mut next = kept.clone();
            next.push(alias.clone());
            match self.set_site_domain(name, domain.as_deref(), &next, crate::engine::PublicHosts::KeepOrOff).await {
                Ok(_) => kept = next,
                Err(e) => tracing::warn!("import: skipped alias {alias} for {name}: {e}"),
            }
        }
    }

    /// The sites list as the import results return it.
    pub(crate) fn sites_value(&self) -> Value {
        self.status()["sites"].clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(db: &str) -> FailedDb {
        FailedDb { db: db.into(), error: "x".into() }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn port_owner_with_several_sources() {
        let wamp = s(&[r"C:\wamp64\bin\mysql\mysql8.2.0\bin\mysqld.exe", r"C:\wamp64\bin\mariadb\mariadb11.2.2\bin\mysqld.exe"]);
        let maria = Some(Some(r"C:\wamp64\bin\mariadb\mariadb11.2.2\bin\mysqld.exe"));
        assert_eq!(port_owner_for_sources(maria, Some(r"C:\envkit\mysql\bin"), &wamp), MysqlPortOwner::Source);
        assert_eq!(port_owner_for_sources(Some(Some(r"C:\envkit\mysql\bin\mariadbd.exe")), Some(r"C:\envkit\mysql\bin"), &wamp), MysqlPortOwner::Envkit);
        assert_eq!(port_owner_for_sources(Some(Some("/usr/sbin/mysqld")), None, &wamp), MysqlPortOwner::Foreign);
        // A failed scan is never "nobody".
        assert_eq!(port_owner_for_sources(Some(None), None, &wamp), MysqlPortOwner::Foreign);
        assert_eq!(port_owner_for_sources(None, None, &wamp), MysqlPortOwner::None);
        assert_eq!(port_owner_for_sources(None, None, &[]), MysqlPortOwner::None);
        assert_eq!(dir_of("/a/b/mysqld"), "/a/b");
        assert_eq!(dir_of(r"C:\x\mysqld.exe"), r"C:\x");
    }

    #[test]
    fn claim_notes_name_the_source() {
        let xampp = ImportDbSource { label: "XAMPP".into(), mysqld: vec![], where_: None };
        assert_eq!(
            claim_note(MysqlPortOwner::Source, 3306, &xampp).as_deref(),
            Some("XAMPP's MySQL is running on port 3306, the port EnvKit's MySQL uses. Stop MySQL in the XAMPP Control Panel and retry the import.")
        );
        let wamp = ImportDbSource { label: "WampServer".into(), mysqld: vec![], where_: Some(crate::importing::wamp::WAMP_STOP_WHERE.into()) };
        assert!(claim_note(MysqlPortOwner::Source, 3306, &wamp).is_some_and(|n| n.ends_with("Stop MySQL in the WampServer tray menu (Stop All Services) and retry the import.")));
        assert_eq!(
            claim_note(MysqlPortOwner::Foreign, 3310, &wamp).as_deref(),
            Some("another program is using port 3310, the port EnvKit's MySQL uses — stop it and retry.")
        );
        assert_eq!(claim_note(MysqlPortOwner::Envkit, 3306, &wamp), None);
        assert_eq!(claim_note(MysqlPortOwner::None, 3306, &wamp), None);
    }

    #[test]
    fn db_notes() {
        assert_eq!(import_db_note(Some("could not start"), &[failed("a")], &[]).as_deref(), Some("could not start"));
        assert_eq!(import_db_note(None, &[failed("a")], &[failed("b")]).as_deref(), Some("2 database(s) need manual fixes: a, b"));
        assert_eq!(import_db_note(None, &[], &[]), None);
        assert_eq!(join_notes(&[Some("a"), None, Some(""), Some("b")]).as_deref(), Some("a b"));
        assert_eq!(join_notes::<&str>(&[None, None]), None);
    }

    #[test]
    fn runtime_jobs_and_php_choice() {
        let offered = s(&["8.1.31", "8.2.20", "8.2.27", "8.3.14", "8.4.2"]);
        assert_eq!(best_catalog_php("8.2.12", &offered).as_deref(), Some("8.2.27"));
        assert_eq!(best_catalog_php("7.4", &offered).as_deref(), Some("8.4.2"));
        assert_eq!(best_catalog_php("8.2", &[]), None);
        let jobs = import_runtime_jobs(Some("8.2.12"), true, false, false, Some("11.4.5"), &offered);
        assert_eq!(
            jobs,
            vec![
                RuntimeJob { service: "mariadb", version: "11.4.5".into(), label: "mysql 11.4.5".into() },
                RuntimeJob { service: "php", version: "8.2.27".into(), label: "php 8.2.27".into() },
            ]
        );
        // Installed already, or nothing the source needs.
        assert!(import_runtime_jobs(Some("8.2"), true, true, true, Some("11.4.5"), &offered).is_empty());
        assert!(import_runtime_jobs(None, false, false, false, Some("11.4.5"), &offered).is_empty());
        // Nothing offered here (Linux: system packages).
        assert!(import_runtime_jobs(Some("8.2"), true, false, false, None, &[]).is_empty());
    }

    #[test]
    fn php_ini_extensions_and_choice() {
        let ini = "extension=php_curl.dll\r\n;extension=gd\r\n  extension = mbstring \nextension=CURL\nextension=\"bad.dll\"\nzend_extension=xdebug\nextension=php_xdebug.dll\n";
        assert_eq!(laragon_ini_extensions(ini), s(&["curl", "mbstring", "xdebug"]));
        let available = vec![("curl".to_string(), true), ("mbstring".to_string(), false), ("xdebug".to_string(), false), ("Intl".to_string(), false)];
        assert_eq!(extensions_to_enable(&s(&["curl", "mbstring", "xdebug", "intl", "nope", "mbstring"]), &available), s(&["mbstring", "Intl"]));
        assert!(extensions_to_enable(&[], &available).is_empty());
    }

    #[test]
    fn newest_laragon_ini_sorts_as_strings() {
        let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(newest_laragon_php_ini(tmp.path()), None);
        for d in ["php-8.1.10-Win32", "php-8.3.1-Win32", "php-8.10.0-Win32", "php-9.0-no-ini"] {
            std::fs::create_dir_all(tmp.path().join("bin/php").join(d)).unwrap_or_else(|e| panic!("{e}"));
        }
        for d in ["php-8.1.10-Win32", "php-8.3.1-Win32", "php-8.10.0-Win32"] {
            std::fs::write(tmp.path().join("bin/php").join(d).join("php.ini"), "").unwrap_or_else(|e| panic!("{e}"));
        }
        // `.sort().pop()` in the TS: "php-8.3.1" sorts after "php-8.10.0".
        assert_eq!(newest_laragon_php_ini(tmp.path()), Some(tmp.path().join("bin/php/php-8.3.1-Win32/php.ini")));
    }

    #[test]
    fn php_pins_match_full_then_minor() {
        let installed = s(&["8.3.14", "8.1.31"]);
        assert_eq!(match_php_version("8.3.14", &installed).as_deref(), Some("8.3.14"));
        assert_eq!(match_php_version("8.1.26", &installed).as_deref(), Some("8.1.31"));
        assert_eq!(match_php_version("7.4.33", &installed), None);
        assert_eq!(php_missing_line("blog.test", "7.4.33", "WampServer"), "blog.test uses PHP 7.4.33 in WampServer; install it in Services → PHP to pin it.");
        assert_eq!(major_minor("8.2.12"), "8.2");
        assert_eq!(major_minor("8"), "8");
    }
}
