//! The database admin UIs (Electron's engine/admin-ui): pgAdmin for PostgreSQL and
//! mongo-express for MongoDB. Each runs as a supervised unit on its loopback port and the web
//! server proxies it at its `.test` host (`render::admin_ui_block`, Caddy's `ui` blocks).
//!
//! Layout, Electron's own: the extracted bundle in `<data>/services/pgadmin` (embedded Python +
//! the pgadmin4 package) and `<data>/services/mongo-express` (app.js + its node_modules), each
//! with an `.envkit-version` marker; pgAdmin's writable data in `<data>/pgadmin`. Neither is a
//! catalog service (no version folder, no manifest.json record).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::settings::config::{AdminUi, Config};
use crate::engine::Engine;
use crate::services::installer::{Artifact, Format};
use crate::base::paths::DataDir;
use crate::services::supervisor::{Prepare, State};

/// Pinned to 8.14 (Electron's PGADMIN_VERSION: 9.x crosses MAX_PATH on Windows).
pub const PGADMIN_VERSION: &str = "8.14";
pub const MONGO_EXPRESS_VERSION: &str = "1.0.2";
pub const PGADMIN_UNIT: &str = "pgadmin";
pub const MONGO_EXPRESS_UNIT: &str = "mongo-express";

const MIRROR: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services";

/// How long a pgAdmin start may go without start-up progress (Electron's manager.ts).
const PGADMIN_READY_TIMEOUT: Duration = Duration::from_secs(45);
const PGADMIN_FIRST_RUN_READY_TIMEOUT: Duration = Duration::from_secs(90);
const PGADMIN_READY_MAX: Duration = Duration::from_secs(300);
const PGADMIN_FIRST_PROGRESS: Duration = Duration::from_secs(150);
const PGADMIN_STACK_DUMP_LEAD_SECS: u64 = 5;
const PGADMIN_SEED_TIMEOUT: Duration = Duration::from_secs(120);
const PGADMIN_SETUP_DB_TIMEOUT: Duration = Duration::from_secs(300);

/// The enabled UIs and their unit/log names, pgAdmin first (Electron's render order).
pub fn served(cfg: &Config) -> Vec<(&AdminUi, &'static str)> {
    let mut out: Vec<(&AdminUi, &'static str)> = [(&cfg.pgadmin, PGADMIN_UNIT), (&cfg.mongo_express, MONGO_EXPRESS_UNIT)].into_iter().filter(|(u, _)| u.enabled).collect();
    // https://mercure.test → the Mercure hub: the same streaming proxy (proxy_buffering off,
    // 24 h read timeout, X-Forwarded-Proto) is all Server-Sent Events need (Electron's nginx.ts).
    if cfg.mercure_host().is_some() {
        out.push((&cfg.mercure, MERCURE_PROXY));
    }
    out
}

/// The Mercure hub's vhost name (its certificate `_mercure`, its logs `logs/sites/mercure`).
pub const MERCURE_PROXY: &str = "mercure";

/// The certificate name of a UI's vhost (`certs/sites/_pgadmin.crt`); never a site name.
pub fn cert_name(name: &str) -> String {
    format!("_{name}")
}

/// Before the web server's files are written: each served UI's certificate and its log folder
/// (nginx opens `logs/sites/<name>/access.log` at start and does not create the folder).
pub(crate) fn render_prepare(cfg: &Config, data: &DataDir, ca: &crate::os::ca::LocalCa) -> Result<(), String> {
    for (ui, name) in served(cfg) {
        ca.ensure_site_cert(data, &cert_name(name), &ui.hostname, &[]).map_err(|e| e.to_string())?;
        let dir = data.logs().join("sites").join(name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(())
}

// ---- pgAdmin 4 (self-contained bundle: embedded Python + pgadmin4 package) ----

/// The bundle on the `services` mirror for this machine (Electron's pgAdminBundleAsset); the
/// digests are the GitHub asset digests. None where no bundle is built (Linux, Intel Mac).
pub fn pgadmin_artifact() -> Option<Artifact> {
    let (name, sha, format) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => (format!("pgadmin4-{PGADMIN_VERSION}-darwin-arm64.tar.gz"), "4069f6676ab726f68c63bf12d4be1a4807b18daaaf837f090f25c5503b3437f9", Format::TarGz),
        ("windows", "x86_64") => (format!("pgadmin4-{PGADMIN_VERSION}-win-x64.zip"), "e3f060610bf244bdb9f2465465e0289ef23f367483429fb2148d2b62ac195b32", Format::Zip),
        _ => return None,
    };
    Some(Artifact {
        id: "pgadmin".into(),
        version: PGADMIN_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format,
        sha256: std::env::var("ENVKIT_PGADMIN_SHA256").unwrap_or_else(|_| sha.into()),
        mirror: std::env::var("ENVKIT_PGADMIN_URL").unwrap_or_else(|_| format!("{MIRROR}/{name}")),
        urls: vec![],
    })
}

/// mongo-express's prebuilt bundle (one zip for every OS: a Node app).
pub fn mongo_express_artifact() -> Artifact {
    Artifact {
        id: "mongo-express".into(),
        version: MONGO_EXPRESS_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: Format::Zip,
        sha256: "a8506cc5afc8fb3cb43aa53d4332cec968d9534d0375bac79e1bd60e49c84244".into(),
        mirror: format!("{MIRROR}/mongo-express-{MONGO_EXPRESS_VERSION}.zip"),
        urls: vec![],
    }
}

pub fn pgadmin_dir(data: &DataDir) -> PathBuf {
    crate::services::installer::services_dir(data).join("pgadmin")
}

/// The embedded interpreter: python/python.exe (Windows) | python/bin/python3.
pub fn pgadmin_python(data: &DataDir) -> PathBuf {
    let py = pgadmin_dir(data).join("python");
    if cfg!(windows) {
        py.join("python.exe")
    } else {
        py.join("bin").join("python3")
    }
}

/// The installed `pgadmin4` package (pgAdmin4.py, config_local.py, setup.py).
pub fn pgadmin_package_dir(data: &DataDir) -> PathBuf {
    let py = pgadmin_dir(data).join("python");
    if cfg!(windows) {
        return py.join("Lib").join("site-packages").join("pgadmin4");
    }
    let lib = py.join("lib");
    let v = std::fs::read_dir(&lib).ok().and_then(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.starts_with("python3.")));
    lib.join(v.unwrap_or_else(|| "python3".into())).join("site-packages").join("pgadmin4")
}

fn pgadmin_entry(data: &DataDir) -> PathBuf {
    pgadmin_package_dir(data).join("pgAdmin4.py")
}

/// pgAdmin's writable data (config DB, sessions, storage): `<data>/pgadmin`.
pub fn pgadmin_data_dir(data: &DataDir) -> PathBuf {
    data.root().join("pgadmin")
}

fn pgadmin_servers_json(data: &DataDir) -> PathBuf {
    pgadmin_dir(data).join("servers.json")
}

fn pgadmin_progress_file(data: &DataDir) -> PathBuf {
    pgadmin_data_dir(data).join(".envkit-startup-progress")
}

pub fn pgadmin_config_db(data: &DataDir) -> PathBuf {
    pgadmin_data_dir(data).join("pgadmin4.db")
}

fn seeded_marker(data: &DataDir) -> PathBuf {
    pgadmin_data_dir(data).join(".envkit-servers-seeded")
}

fn seed_pending_marker(data: &DataDir) -> PathBuf {
    pgadmin_data_dir(data).join(".envkit-servers-pending")
}

fn pgadmin_log_file(data: &DataDir) -> PathBuf {
    data.logs().join("pgadmin.log")
}

pub fn pgadmin_installed(data: &DataDir) -> bool {
    pgadmin_python(data).is_file() && pgadmin_entry(data).is_file()
}

fn version_marker(dir: &Path) -> PathBuf {
    dir.join(".envkit-version")
}

/// The extracted bundle's version: its marker, or the pinned one for a pre-marker install.
fn installed_version(dir: &Path, pinned: &str) -> String {
    std::fs::read_to_string(version_marker(dir)).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| pinned.to_string())
}

/// Electron's pgAdminPythonEnv: the embedded interpreter sees only its own stdlib and
/// site-packages. An empty value counts as unset for CPython, so the supervisor's spawn (which
/// can only set variables) clears an inherited PYTHONHOME/PYTHONPATH this way.
fn pgadmin_python_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("PYTHONHOME", ""),
        ("PYTHONPATH", ""),
        ("PYTHONSTARTUP", ""),
        ("PYTHONUSERBASE", ""),
        ("PYTHONDONTWRITEBYTECODE", ""),
        ("PYTHONPYCACHEPREFIX", ""),
        ("PYTHONNOUSERSITE", "1"),
        ("PYTHONUNBUFFERED", "1"),
    ]
}

/// verifyPgAdminRuntime: `python -I -c pass` succeeds (a corrupt bundle passes the file checks
/// and then crash-loops). Cached per interpreter path for the daemon's life.
static HEALTH: std::sync::Mutex<Option<(PathBuf, bool)>> = std::sync::Mutex::new(None);

pub fn verify_pgadmin_runtime(data: &DataDir) -> bool {
    use crate::base::sync::Lock;
    let python = pgadmin_python(data);
    if let Some((p, ok)) = HEALTH.guard().as_ref() {
        if *p == python {
            return *ok;
        }
    }
    let ok = python.is_file()
        && crate::base::process::std_command(&python)
            .args(["-I", "-c", "pass"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    *HEALTH.guard() = Some((python, ok));
    ok
}

/// The next verify re-checks (a fresh extract replaced the bundle).
fn forget_pgadmin_health() {
    use crate::base::sync::Lock;
    *HEALTH.guard() = None;
}

/// Downloads (checksum checked) and extracts `art` into `<services>/<dir name>` through a temp
/// folder next to it, so a failed step leaves nothing half-made in place.
fn download_and_extract(data: &DataDir, art: &Artifact, target: &Path, top: Option<&str>) -> Result<(), String> {
    let services = crate::services::installer::services_dir(data);
    std::fs::create_dir_all(&services).map_err(|e| format!("{}: {e}", services.display()))?;
    let tmp = services.join(format!(".tmp-{}-{}", art.id, std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = tmp.join("download");
        crate::services::installer::download_into(art, &crate::services::installer::HttpFetch, &archive, &|_, _| {})?;
        let unpacked = tmp.join("unpacked");
        std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
        crate::services::installer::extract(art, &archive, &unpacked)?;
        let root = match top {
            Some(t) => unpacked.join(t),
            None => unpacked,
        };
        if !root.is_dir() {
            return Err(format!("{} archive has no {} folder", art.id, top.unwrap_or(".")));
        }
        let _ = std::fs::remove_dir_all(target);
        std::fs::rename(&root, target).map_err(|e| format!("{}: {e}", target.display()))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// ensurePgAdmin: a present, runnable bundle of the pinned version is kept; anything else
/// (missing, outdated, corrupt) is replaced by a fresh download.
pub fn ensure_pgadmin(data: &DataDir, say: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
    let dir = pgadmin_dir(data);
    // A second enable (a double toggle) waits for the first and keeps the bundle it made: two
    // at once shared `.tmp-pgadmin-<pid>` and cleared each other's download,
    // or replaced the bundle under the first one's Python check.
    let _one = crate::services::installer::one_at_a_time(&dir);
    if pgadmin_installed(data) && installed_version(&dir, PGADMIN_VERSION) == PGADMIN_VERSION && verify_pgadmin_runtime(data) {
        return Ok(());
    }
    let art = pgadmin_artifact().ok_or_else(|| format!("pgAdmin has no build for {} {} yet.", std::env::consts::OS, std::env::consts::ARCH))?;
    say("Downloading pgAdmin…");
    // The archive's top-level entry is `pgadmin/`.
    let extracted = download_and_extract(data, &art, &dir, Some("pgadmin"));
    if let Err(e) = extracted {
        return Err(if e.contains("could not download") { "pgAdmin download failed (empty file). Check your internet connection.".into() } else { e });
    }
    say("Extracting pgAdmin…");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(pgadmin_python(data), std::fs::Permissions::from_mode(0o755));
    }
    if !pgadmin_installed(data) {
        let services = crate::services::installer::services_dir(data);
        let missing: Vec<String> = [pgadmin_python(data), pgadmin_entry(data)]
            .iter()
            .filter(|p| !p.is_file())
            .map(|p| p.strip_prefix(&services).unwrap_or(p).display().to_string())
            .collect();
        return Err(format!(
            "pgAdmin install failed: {} missing after extracting the download. Antivirus usually quarantines the embedded Python — check its quarantine and exclude the EnvKit data directory, then enable pgAdmin again.",
            missing.join(" and ")
        ));
    }
    forget_pgadmin_health();
    if !verify_pgadmin_runtime(data) {
        return Err("pgAdmin's embedded Python failed to start after a fresh install — its files may be getting quarantined. Add an antivirus exclusion for the EnvKit data directory, then enable pgAdmin again.".into());
    }
    let _ = std::fs::write(version_marker(&dir), PGADMIN_VERSION);
    Ok(())
}

/// pgAdminColdStart: no config DB yet, or no compiled bytecode in the bundle.
fn pgadmin_cold_start(data: &DataDir) -> bool {
    !pgadmin_config_db(data).is_file() || !pgadmin_package_dir(data).join("pgadmin").join("__pycache__").is_dir()
}

/// A Python string literal (JSON's escaping is a subset of Python's).
fn py(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "''".into())
}

/// renderPgAdminConfigLocal, word for word: desktop mode, bound to 127.0.0.1:<port>, a writable
/// DATA_DIR, and (when `stack_dump_after` is set) the startup watchdog that dumps the stacks of
/// a start that never binds and records start-up progress in `progress_file`.
pub fn render_config_local(port: u16, data_dir: &Path, log_file: &Path, stack_dump_after: Option<u64>, progress_file: Option<&Path>) -> String {
    let mut text = format!(
        "# Generated by EnvKit — do not edit (regenerated on every enable).
import os
SERVER_MODE = False
MASTER_PASSWORD_REQUIRED = False
UPGRADE_CHECK_ENABLED = False
ENHANCED_COOKIE_PROTECTION = False
DEFAULT_SERVER = '127.0.0.1'
DEFAULT_SERVER_PORT = {port}
DATA_DIR = {}
SQLITE_PATH = os.path.join(DATA_DIR, 'pgadmin4.db')
SESSION_DB_PATH = os.path.join(DATA_DIR, 'sessions')
STORAGE_DIR = os.path.join(DATA_DIR, 'storage')
LOG_FILE = {}
",
        py(&data_dir.to_string_lossy()),
        py(&log_file.to_string_lossy())
    );
    if let Some(secs) = stack_dump_after.filter(|s| *s > 0) {
        let progress = progress_file
            .map(|f| {
                format!(
                    "
            _now = (len(_sys.modules), round(_time.process_time(), 1))
            if _now != _last:
                _last = _now
                _deadline = _time.monotonic() + {secs}
                _faulthandler.dump_traceback_later({secs}, exit=False)
                try:
                    with open({}, 'w') as _f:
                        _f.write('%d %.1f\\n' % _now)
                except OSError:
                    pass",
                    py(&f.to_string_lossy())
                )
            })
            .unwrap_or_default();
        text.push_str(&format!(
            "
# Startup watchdog: dump the stacks to stderr if the port is not open after {secs}s{}.
import sys as _sys
if os.path.basename(getattr(_sys.modules.get('__main__'), '__file__', None) or '') == 'pgAdmin4.py':
    import faulthandler as _faulthandler
    import socket as _socket
    import threading as _threading
    import time as _time
    _faulthandler.dump_traceback_later({secs}, exit=False)
    def _envkit_watch_startup():
        _last = None
        _deadline = _time.monotonic() + {secs}
        while _time.monotonic() < _deadline:
            try:
                _socket.create_connection(('127.0.0.1', {port}), 0.5).close()
            except OSError:
                pass
            else:
                _faulthandler.cancel_dump_traceback_later()
                return{progress}
            _time.sleep(0.5)
    _threading.Thread(target=_envkit_watch_startup, daemon=True).start()
",
            if progress_file.is_some() { " without start-up progress" } else { "" }
        ));
    }
    text
}

/// generatePgAdminConfig: config_local.py and a servers.json pre-registering the local
/// PostgreSQL. Rewritten on every start so the ports stay current.
fn generate_pgadmin_config(cfg: &Config, data: &DataDir, port: u16, stack_dump_after: Option<u64>, progress_file: Option<&Path>) -> Result<(), String> {
    let dd = pgadmin_data_dir(data);
    for d in [dd.join("sessions"), dd.join("storage"), data.logs()] {
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let local = render_config_local(port, &dd, &pgadmin_log_file(data), stack_dump_after, progress_file);
    let file = pgadmin_package_dir(data).join("config_local.py");
    std::fs::write(&file, local).map_err(|e| format!("{}: {e}", file.display()))?;
    let servers = json!({ "Servers": { "1": {
        "Name": "EnvKit PostgreSQL", "Group": "Servers", "Host": "127.0.0.1", "Port": cfg.ports.postgres,
        "MaintenanceDB": "postgres", "Username": "postgres", "SSLMode": "prefer"
    } } });
    let file = pgadmin_servers_json(data);
    std::fs::write(&file, serde_json::to_string_pretty(&servers).unwrap_or_default()).map_err(|e| format!("{}: {e}", file.display()))
}

/// markPgAdminSeedPending: the config DB about to be created is EnvKit's to seed.
fn mark_seed_pending(data: &DataDir) {
    if seeded_marker(data).exists() {
        return;
    }
    let _ = std::fs::create_dir_all(pgadmin_data_dir(data));
    let _ = std::fs::write(seed_pending_marker(data), crate::services::installer::iso_now());
}

/// A config DB a failed setup-db may have left half-made, with SQLite's side files.
fn remove_partial_config_db(data: &DataDir) {
    let db = pgadmin_config_db(data);
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
    }
}

struct PyRun {
    code: Option<i32>,
    timed_out: bool,
    output: String,
}

/// runPythonHelper: the bundle's interpreter on `args` in the package folder, never blocking the
/// runtime; killed at `timeout`. Keeps the last 8 KB of stdout+stderr.
async fn run_python(data: &DataDir, args: &[&str], timeout: Duration) -> PyRun {
    let mut cmd = crate::base::process::command(pgadmin_python(data));
    cmd.args(args).current_dir(pgadmin_package_dir(data)).stdin(std::process::Stdio::null()).kill_on_drop(true);
    for k in ["PYTHONHOME", "PYTHONPATH", "PYTHONSTARTUP", "PYTHONUSERBASE", "PYTHONDONTWRITEBYTECODE", "PYTHONPYCACHEPREFIX"] {
        cmd.env_remove(k);
    }
    cmd.env("PYTHONNOUSERSITE", "1").env("PYTHONUNBUFFERED", "1");
    match tokio::time::timeout(timeout, cmd.output()).await {
        Err(_) => PyRun { code: None, timed_out: true, output: String::new() },
        Ok(Err(e)) => PyRun { code: None, timed_out: false, output: e.to_string() },
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            let start = text.len().saturating_sub(8192);
            let start = (start..text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len());
            PyRun { code: out.status.code(), timed_out: false, output: text[start..].to_string() }
        }
    }
}

/// Names in a setup.py servers JSON (`{ "Servers": { "1": { "Name": … } } }`).
fn server_names(raw: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let servers = v.get("Servers")?.as_object()?;
    Some(servers.values().filter_map(|s| s.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string)).collect())
}

/// seedPgAdminServersOnce: registers servers.json's server in a config DB EnvKit created, once.
/// dump-servers first, load-servers (never --replace) only when it is not there yet; the done
/// marker only after it is.
async fn seed_servers(data: &DataDir) -> &'static str {
    if seeded_marker(data).exists() {
        return "already";
    }
    if !seed_pending_marker(data).exists() {
        return "not-pending";
    }
    let setup = pgadmin_package_dir(data).join("setup.py");
    let servers = pgadmin_servers_json(data);
    if !setup.is_file() || !servers.is_file() {
        return "unavailable";
    }
    if !pgadmin_config_db(data).is_file() {
        return "no-db";
    }
    let Some(want) = std::fs::read_to_string(&servers).ok().and_then(|t| server_names(&t)).and_then(|n| n.into_iter().next()) else {
        return "unavailable";
    };
    let (setup_s, servers_s) = (setup.to_string_lossy().into_owned(), servers.to_string_lossy().into_owned());
    let dump = pgadmin_data_dir(data).join(".envkit-servers-dump.json");
    let dump_s = dump.to_string_lossy().into_owned();
    let r = run_python(data, &[&setup_s, "dump-servers", &dump_s], PGADMIN_SEED_TIMEOUT).await;
    let names = if r.code == Some(0) && r.output.contains("servers dumped to ") { std::fs::read_to_string(&dump).ok().and_then(|t| server_names(&t)) } else { None };
    let _ = std::fs::remove_file(&dump);
    let Some(names) = names else { return "failed" };
    if !names.contains(&want) {
        let r = run_python(data, &[&setup_s, "load-servers", &servers_s], PGADMIN_SEED_TIMEOUT).await;
        let added = r.output.split("Added ").nth(1).and_then(|t| t.split(" Server Group(s) and ").nth(1)).and_then(|t| t.split(' ').next()).and_then(|n| n.parse::<u32>().ok());
        if r.timed_out || r.code != Some(0) || added.unwrap_or(0) < 1 {
            return "failed";
        }
    }
    let _ = std::fs::write(seeded_marker(data), crate::services::installer::iso_now());
    let _ = std::fs::remove_file(seed_pending_marker(data));
    "seeded"
}

/// preparePgAdminFirstRun: `setup.py setup-db` (creates the config DB and compiles what a start
/// imports) when there is no DB, then the seed. Best-effort: a failure is logged, and pgAdmin's
/// own first start creates the DB.
async fn prepare_first_run(cfg: &Config, data: &DataDir, port: u16, say: &(dyn Fn(&str) + Sync)) {
    let setup = pgadmin_package_dir(data).join("setup.py");
    if !setup.is_file() {
        return;
    }
    if !pgadmin_config_db(data).is_file() {
        if let Err(e) = generate_pgadmin_config(cfg, data, port, None, None) {
            tracing::warn!("pgAdmin first-run setup skipped: {e}");
            return;
        }
        mark_seed_pending(data);
        say("Preparing pgAdmin (one-time setup)…");
        let r = run_python(data, &[&setup.to_string_lossy(), "setup-db"], PGADMIN_SETUP_DB_TIMEOUT).await;
        if r.timed_out || r.code != Some(0) || !pgadmin_config_db(data).is_file() {
            remove_partial_config_db(data);
            let why = if r.timed_out { "timed out".to_string() } else { format!("exit code {}", r.code.map_or("null".into(), |c| c.to_string())) };
            let tail: Vec<&str> = r.output.lines().filter(|l| !l.trim().is_empty()).collect();
            tracing::warn!("pgAdmin first-run setup skipped: {why}\n{}", tail[tail.len().saturating_sub(8)..].join("\n"));
            return;
        }
    }
    let seed = seed_servers(data).await;
    tracing::info!("pgAdmin servers seed: {seed}");
}

/// The pgAdmin unit's launch: config_local.py (with the watchdog sized to this start) and
/// servers.json rewritten, the old progress record dropped, the entry run by the embedded
/// Python. `ready_port` is 0: readiness is `wait_pgadmin`'s progress-aware wait, not the
/// supervisor's fixed timeout (a cold start imports for a minute or more).
fn pgadmin_prepare(config: std::sync::Arc<crate::settings::config::ConfigStore>, data: DataDir) -> Prepare {
    std::sync::Arc::new(move || {
        let cfg = config.get();
        let port = cfg.pgadmin.port;
        let ready = if pgadmin_cold_start(&data) { PGADMIN_FIRST_RUN_READY_TIMEOUT } else { PGADMIN_READY_TIMEOUT };
        if !pgadmin_config_db(&data).is_file() {
            mark_seed_pending(&data);
        }
        let progress = pgadmin_progress_file(&data);
        let _ = std::fs::remove_file(&progress);
        let dump_after = ready.as_secs().saturating_sub(PGADMIN_STACK_DUMP_LEAD_SECS).max(5);
        generate_pgadmin_config(&cfg, &data, port, Some(dump_after), Some(&progress))?;
        Ok(crate::settings::manifest::LaunchSpec {
            web_lan_access: None,
            id: PGADMIN_UNIT.into(),
            program: pgadmin_python(&data),
            args: vec![pgadmin_entry(&data).to_string_lossy().into_owned()],
            env: pgadmin_python_env().into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ready_port: 0,
            ports: vec![port],
            stop_signal: envkit_platform::Signal::Term,
            stop_timeout: Duration::from_secs(10),
            log_file: data.logs().join("pgadmin.stderr.log"),
            pid_file: data.pid_file(PGADMIN_UNIT),
            cwd: Some(pgadmin_package_dir(&data)),
            signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
        })
    })
}

// ---- mongo-express (a prebuilt Node app) ----

pub fn mongo_express_dir(data: &DataDir) -> PathBuf {
    crate::services::installer::services_dir(data).join("mongo-express")
}

/// mongoExpressInstalled: the entry, the bundled driver and the webpack build output.
pub fn mongo_express_installed(data: &DataDir) -> bool {
    let dir = mongo_express_dir(data);
    dir.join("app.js").is_file() && dir.join("node_modules").join("mongodb").is_dir() && dir.join("build").join("css").join("bootstrap.min.css").is_file()
}

/// ensureMongoExpress.
pub fn ensure_mongo_express(data: &DataDir, say: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
    let dir = mongo_express_dir(data);
    let _one = crate::services::installer::one_at_a_time(&dir);
    if mongo_express_installed(data) && installed_version(&dir, MONGO_EXPRESS_VERSION) == MONGO_EXPRESS_VERSION {
        return Ok(());
    }
    say("Downloading mongo-express…");
    if let Err(e) = download_and_extract(data, &mongo_express_artifact(), &dir, None) {
        return Err(if e.contains("could not download") { "mongo-express download failed (empty file). Check your internet connection.".into() } else { e });
    }
    say("Extracting mongo-express…");
    if !mongo_express_installed(data) {
        return Err("mongo-express install failed (entry not found after extract).".into());
    }
    let _ = std::fs::write(version_marker(&dir), MONGO_EXPRESS_VERSION);
    Ok(())
}

/// buildMongoExpressSpawn: EnvKit's Node on app.js, pointed at the local MongoDB, no basic auth.
fn mongo_express_prepare(config: std::sync::Arc<crate::settings::config::ConfigStore>, data: DataDir) -> Prepare {
    std::sync::Arc::new(move || {
        let cfg = config.get();
        let port = cfg.mongo_express.port;
        let node = crate::services::node_runtime::bin_dir(&data).ok_or("A Node.js runtime is required to run mongo-express")?;
        std::fs::create_dir_all(data.logs()).map_err(|e| e.to_string())?;
        let env: [(&str, String); 11] = [
            ("ME_CONFIG_MONGODB_URL", format!("mongodb://127.0.0.1:{}", cfg.ports.mongodb)),
            ("ME_CONFIG_MONGODB_ENABLE_ADMIN", "true".into()),
            ("ME_CONFIG_BASICAUTH", "false".into()),
            ("ME_CONFIG_BASICAUTH_USERNAME", String::new()),
            ("ME_CONFIG_BASICAUTH_PASSWORD", String::new()),
            ("ME_CONFIG_SITE_COOKIESECRET", "envkit-mongo-express".into()),
            ("ME_CONFIG_SITE_SESSIONSECRET", "envkit-mongo-express".into()),
            ("VCAP_APP_PORT", port.to_string()),
            ("VCAP_APP_HOST", "127.0.0.1".into()),
            ("PORT", port.to_string()),
            ("PATH", crate::services::node_runtime::path_with(Some(&node)).to_string_lossy().into_owned()),
        ];
        Ok(crate::settings::manifest::LaunchSpec {
            web_lan_access: None,
            id: MONGO_EXPRESS_UNIT.into(),
            program: node.join(if cfg!(windows) { "node.exe" } else { "node" }),
            args: vec![mongo_express_dir(&data).join("app.js").to_string_lossy().into_owned()],
            env: env.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            ready_port: port,
            ports: vec![port],
            stop_signal: envkit_platform::Signal::Term,
            stop_timeout: Duration::from_secs(10),
            log_file: data.logs().join("mongo-express.stderr.log"),
            pid_file: data.pid_file(MONGO_EXPRESS_UNIT),
            cwd: Some(mongo_express_dir(&data)),
            signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
        })
    })
}

fn port_accepts(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(300)).is_ok()
}

/// Electron's ServiceStatus state for a unit: `starting` while pgAdmin runs but doesn't serve.
fn ui_state(engine: &Engine, unit: &str, port: u16) -> &'static str {
    match engine.supervisor.status(unit).map(|s| s.state) {
        Some(State::Running) if unit == PGADMIN_UNIT && !port_accepts(port) => "starting",
        Some(State::Running) => "running",
        Some(State::Starting) | Some(State::Backoff) => "starting",
        Some(State::Stopping) => "stopping",
        Some(State::Failed) => "error",
        _ => "stopped",
    }
}

impl Engine {
    /// getAdminUiStatus.
    pub fn admin_ui_status(&self) -> Value {
        let cfg = self.config.get();
        let one = |ui: &AdminUi, unit: &str, installed: bool| json!({ "enabled": ui.enabled, "port": ui.port, "hostname": ui.hostname, "installed": installed, "state": ui_state(self, unit, ui.port) });
        json!({
            "pgadmin": one(&cfg.pgadmin, PGADMIN_UNIT, pgadmin_installed(&self.data)),
            "mongoExpress": one(&cfg.mongo_express, MONGO_EXPRESS_UNIT, mongo_express_installed(&self.data)),
        })
    }

    pub(crate) fn service_installed(&self, id: &str) -> bool {
        self.manifests.iter().find(|m| m.id == id).is_some_and(|m| m.resolve_binary(&self.data).is_some())
    }

    async fn start_if_stopped(&self, id: &str, label: &str, say: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
        if self.service_installed(id) {
            if !self.service_running(id) {
                say(&format!("Starting {label}…"));
            }
            self.want_up(id).await.map_err(|e| format!("{label} did not start: {e}"))?;
        }
        Ok(())
    }

    /// ensureWebServerRunning: the UIs are reachable only through the web server's proxy.
    async fn ensure_web_server_running(&self, say: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.start_if_stopped(web, crate::services::web_server::label(web), say).await
    }

    /// AdminUiManager.sync: each UI runs while it is on, installed and its database is not
    /// switched off in Settings → Services; otherwise its unit goes. Starts don't wait for the
    /// port (`wait_ready` does, for an explicit toggle). Returns the starts that were refused:
    /// a refusal is not in the unit's status, which stays a plain "stopped".
    pub async fn sync_admin_uis(&self) -> Vec<(&'static str, String)> {
        let mut refused = vec![];
        let cfg = self.config.get();
        let want_pg = cfg.pgadmin.enabled && pgadmin_installed(&self.data) && verify_pgadmin_runtime(&self.data) && !cfg.services_off.contains("postgres");
        let want_me = cfg.mongo_express.enabled && mongo_express_installed(&self.data) && !cfg.services_off.contains("mongodb") && crate::services::node_runtime::bin_dir(&self.data).is_some();
        for (unit, want) in [(PGADMIN_UNIT, want_pg), (MONGO_EXPRESS_UNIT, want_me)] {
            if want {
                if self.supervisor.status(unit).is_none_or(|s| s.state != State::Running) {
                    let prepare = if unit == PGADMIN_UNIT { pgadmin_prepare(self.config.clone(), self.data.clone()) } else { mongo_express_prepare(self.config.clone(), self.data.clone()) };
                    let _ = self.supervisor.remove(unit).await;
                    self.supervisor.add(unit, prepare);
                    match self.supervisor.start(unit).await {
                        Err(e) => {
                            tracing::warn!("{unit} failed to start:\n{e}");
                            refused.push((unit, e));
                        }
                        // In the unit's status, which wait_ready reads.
                        Ok(s) => {
                            if let Err(e) = s.started() {
                                tracing::warn!("{unit} failed to start:\n{e}");
                            }
                        }
                    }
                }
            } else if self.supervisor.status(unit).is_some() {
                let _ = self.supervisor.remove(unit).await;
            }
        }
        refused
    }

    /// The refusal for a web UI whose database is switched off in Settings → Services
    /// (sync_admin_uis never runs it then).
    fn admin_ui_db_off(&self, unit: &str) -> Option<String> {
        let (db, label) = if unit == PGADMIN_UNIT { ("postgres", "PostgreSQL") } else { ("mongodb", "MongoDB") };
        self.config.get().services_off.contains(db).then(|| admin_ui_db_off_message(label))
    }

    /// Why sync_admin_uis left `unit` out (its conditions, in its order).
    fn admin_ui_not_started(&self, unit: &str) -> String {
        if let Some(why) = self.admin_ui_db_off(unit) {
            return why;
        }
        if unit == MONGO_EXPRESS_UNIT && crate::services::node_runtime::bin_dir(&self.data).is_none() {
            return "Install a Node version from Services → Node.js to run mongo-express.".into();
        }
        if unit == MONGO_EXPRESS_UNIT && !mongo_express_installed(&self.data) {
            return "mongo-express's files are missing; turn it off and on again to download them.".into();
        }
        let cfg = self.config.get();
        let (label, on) = if unit == PGADMIN_UNIT { ("pgAdmin", cfg.pgadmin.enabled) } else { ("mongo-express", cfg.mongo_express.enabled) };
        if !on {
            return format!("{label} was turned off while it was starting.");
        }
        if unit == PGADMIN_UNIT && !pgadmin_installed(&self.data) {
            return "pgAdmin's files are missing (an antivirus may have quarantined them); turn it off and on again to download them.".into();
        }
        if unit == PGADMIN_UNIT && !verify_pgadmin_runtime(&self.data) {
            return "pgAdmin's embedded Python doesn't start. Add an antivirus exclusion for the EnvKit data directory, then turn pgAdmin off and on again.".into();
        }
        format!("{label} was stopped while it was starting.")
    }

    /// The wait after an explicit start (Electron's ManagedProcess readiness for pgAdmin): the
    /// port must answer; every change of pgAdmin's start-up progress record restarts the
    /// window, the first record may take PGADMIN_FIRST_PROGRESS, and PGADMIN_READY_MAX caps it.
    async fn wait_ready(&self, unit: &str, port: u16, refused: Vec<(&'static str, String)>) -> Result<(), String> {
        // A refused start left nothing to wait for, and the status says no reason ("pgAdmin failed
        // to start: stopped").
        if let Some((_, why)) = refused.into_iter().find(|(u, _)| *u == unit) {
            return Err(start_failed(if unit == PGADMIN_UNIT { "pgAdmin" } else { "mongo-express" }, &why));
        }
        let cold = unit == PGADMIN_UNIT && pgadmin_cold_start(&self.data);
        let window = if unit != PGADMIN_UNIT { Duration::from_secs(30) } else if cold { PGADMIN_FIRST_RUN_READY_TIMEOUT } else { PGADMIN_READY_TIMEOUT };
        let start = Instant::now();
        let progress_file = pgadmin_progress_file(&self.data);
        let (mut last, mut last_at) = (None::<String>, start);
        loop {
            if port_accepts(port) {
                return Ok(());
            }
            let st = self.supervisor.status(unit);
            if st.as_ref().is_none_or(|s| matches!(s.state, State::Failed | State::Stopped)) {
                // No unit at all: sync_admin_uis didn't start it, and "stopped" told nothing
                // ("mongo-express failed to start: stopped").
                let why = st.and_then(|s| s.reason).unwrap_or_else(|| self.admin_ui_not_started(unit));
                return Err(start_failed(if unit == PGADMIN_UNIT { "pgAdmin" } else { "mongo-express" }, &why));
            }
            if unit == PGADMIN_UNIT {
                let now = std::fs::read_to_string(&progress_file).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
                if now.is_some() && now != last {
                    last = now;
                    last_at = Instant::now();
                }
            }
            let limit = if unit == PGADMIN_UNIT && last.is_none() { PGADMIN_FIRST_PROGRESS.max(window) } else { window };
            if last_at.elapsed() > limit || start.elapsed() > PGADMIN_READY_MAX {
                let _ = self.supervisor.remove(unit).await;
                let label = if unit == PGADMIN_UNIT { "pgAdmin" } else { "mongo-express" };
                let log = if unit == PGADMIN_UNIT { "pgadmin" } else { "mongo-express" };
                let tail = crate::engine::tail_lines(&self.data.logs().join(format!("{log}.stderr.log")), 20);
                return Err(format!("{label} failed to start:\n{unit}: not listening on port {port} after {}s{}", start.elapsed().as_secs(), if tail.is_empty() { String::new() } else { format!("\n{tail}") }));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    fn save_admin_ui(&self, pg: bool, enabled: bool) -> Result<(), String> {
        self.config
            .update(|c| {
                if pg {
                    c.pgadmin.enabled = enabled;
                } else {
                    c.mongo_express.enabled = enabled;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())
    }

    /// setPgAdminEnabled: the bundle (downloaded on first enable), the one-time setup, PostgreSQL
    /// started, saved, rendered, the web server started, then pgAdmin, waited for until it
    /// serves; hosts entries last. Its steps go to the op's progress.
    pub async fn set_pgadmin(&self, enabled: bool) -> Result<Value, String> {
        let rec = crate::base::progress::Recorder::default();
        let say = |m: &str| rec.say(m, None);
        if enabled {
            // Before the ~90 MB download, the database start and the save: sync_admin_uis never
            // runs pgAdmin while PostgreSQL is off, so the toggle used to download, start the
            // switched-off PostgreSQL, save pgAdmin as on and only then fail.
            if let Some(why) = self.admin_ui_db_off(PGADMIN_UNIT) {
                return Err(why);
            }
            let (data, r2) = (self.data.clone(), rec.clone());
            tokio::task::spawn_blocking(move || ensure_pgadmin(&data, &|m| r2.say(m, None))).await.map_err(|e| e.to_string())??;
            if !self.service_installed("postgres") {
                return Err("PostgreSQL is not installed. Install it from Services first — pgAdmin is its web UI.".into());
            }
            let cfg = self.config.get();
            prepare_first_run(&cfg, &self.data, cfg.pgadmin.port, &say).await;
            self.start_if_stopped("postgres", "PostgreSQL", &say).await?;
        }
        self.finish_admin_ui(true, enabled, &rec).await
    }

    /// The toggle from the save on. The web server's failure is told at the end: the tool is on (or
    /// off) by then, so its own start and its hosts entry (or its stop) still happen.
    async fn finish_admin_ui(&self, pg: bool, enabled: bool, rec: &crate::base::progress::Recorder) -> Result<Value, String> {
        let say = |m: &str| rec.say(m, None);
        let (unit, label) = if pg { (PGADMIN_UNIT, "pgAdmin") } else { (MONGO_EXPRESS_UNIT, "mongo-express") };
        self.save_admin_ui(pg, enabled)?;
        let turned = if enabled { "on" } else { "off" };
        let server = crate::services::web_server::label(crate::services::web_server::unit(&self.config.get().web_server));
        let mut web = self.apply_after_tool_change().await.map_err(|e| format!("{label} is turned {turned}, but {server} did not take the change: {e}"));
        if enabled {
            let running = self.ensure_web_server_running(&say).await.map_err(|e| format!("{label} is turned on, but {e}"));
            web = web.and(running);
            say(&format!("Starting {label}…"));
        }
        let refused = self.sync_admin_uis().await;
        if enabled {
            match (web, self.open_admin_ui(pg, unit, label, refused).await) {
                (Err(web), Err(e)) => return Err(format!("{web}\n\n{e}")),
                (web, opened) => web.and(opened)?,
            }
        } else {
            web?;
        }
        let mut out = self.admin_ui_status();
        out["progress"] = json!(rec.lines());
        Ok(out)
    }

    /// Waits until the UI serves; then pgAdmin's server list and the hosts entry.
    async fn open_admin_ui(&self, pg: bool, unit: &'static str, label: &str, refused: Vec<(&'static str, String)>) -> Result<(), String> {
        let cfg = self.config.get();
        let (host, port) = if pg { (&cfg.pgadmin.hostname, cfg.pgadmin.port) } else { (&cfg.mongo_express.hostname, cfg.mongo_express.port) };
        self.wait_ready(unit, port, refused).await?;
        if pg && seed_servers(&self.data).await == "failed" {
            tracing::warn!("pgAdmin: could not pre-register the local PostgreSQL server (will retry)");
        }
        self.admin_ui_hosts(host, label, port).await
    }

    /// The admin UI's name in the hosts file, or an error saying it isn't there: the window opens
    /// `https://<host>/` right after this, which can't resolve then (#209: pgAdmin opened on
    /// ERR_NAME_NOT_RESOLVED after an approved prompt).
    async fn admin_ui_hosts(&self, host: &str, label: &str, port: u16) -> Result<(), String> {
        let r = self.sync_hosts_with(true).await;
        if r["ok"] == json!(false) {
            let err = r["error"].as_str().unwrap_or("unknown error");
            let file = if cfg!(windows) { "the hosts file" } else { "/etc/hosts" };
            return Err(format!("{label} is running (http://127.0.0.1:{port}/), but {host} couldn't be added to {file}: {err}. The browser can't find {host} until {file} maps it to 127.0.0.1."));
        }
        self.warn_hosts(&r);
        Ok(())
    }

    /// setMongoExpressEnabled: needs a Node; the bundle (downloaded on first enable), MongoDB
    /// started when installed, saved, rendered, the web server, then mongo-express.
    pub async fn set_mongo_express(&self, enabled: bool) -> Result<Value, String> {
        let rec = crate::base::progress::Recorder::default();
        let say = |m: &str| rec.say(m, None);
        if enabled {
            // Linux has no MongoDB service (the Electron app has no Linux build): mongo-express would
            // start and fail to reach a server, so it is refused before anything is downloaded.
            if !self.manifests.iter().any(|m| m.id == "mongodb") {
                return Err("MongoDB is not available on this platform — mongo-express is its web UI.".into());
            }
            if let Some(why) = self.admin_ui_db_off(MONGO_EXPRESS_UNIT) {
                return Err(why);
            }
            if crate::services::node_runtime::bin_dir(&self.data).is_none() {
                return Err("Install a Node version from Services → Node.js to run mongo-express.".into());
            }
            let (data, r2) = (self.data.clone(), rec.clone());
            tokio::task::spawn_blocking(move || ensure_mongo_express(&data, &|m| r2.say(m, None))).await.map_err(|e| e.to_string())??;
            self.start_if_stopped("mongodb", "MongoDB", &say).await?;
        }
        self.finish_admin_ui(false, enabled, &rec).await
    }
}

/// "<database> is turned off in Settings → Services; …": an instruction the window shows, which
/// only the user can act on (`error_report` keeps it out of telemetry).
pub fn admin_ui_db_off_message(label: &str) -> String {
    format!("{label} is turned off in Settings → Services; turn it on to use its web UI.")
}

/// "<label> failed to start:\n<why>", plus what to do when Windows' application control blocked
/// a file (pgAdmin's Python refused _sqlite3, and the error said only that).
fn start_failed(label: &str, why: &str) -> String {
    if crate::os::app_control::mentions_block(why) {
        let file = crate::os::app_control::blocked_file(why);
        return format!("{label} failed to start:\n{why}\n{}", crate::os::app_control::hint(file.as_deref()));
    }
    format!("{label} failed to start:\n{why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real message, the supervisor's reason verbatim.
    #[test]
    fn a_pgadmin_blocked_by_app_control_says_what_to_do() {
        let why = "pgadmin exited with exit code: 1:   File \"~\\AppData\\Local\\envkit\\services\\pgadmin\\python\\Lib\\sqlite3\\__init__.py\", line 57, in <module> |     from sqlite3.dbapi2 import * |   File \"~\\AppData\\Local\\envkit\\services\\pgadmin\\python\\Lib\\sqlite3\\dbapi2.py\", line 27, in <module> |     from _sqlite3 import * | ImportError: DLL load failed while importing _sqlite3: Una directiva de Control de aplicaciones bloque\u{fffd} este archivo. (gave up after 5 crashes)";
        let m = start_failed("pgAdmin", why);
        assert!(m.starts_with(&format!("pgAdmin failed to start:\n{why}\n")), "{m}");
        assert!(m.ends_with("Windows blocked a program or DLL (Smart App Control or an application control policy): it carries no signature Windows trusts. Turn off Smart App Control in Windows Security > App & browser control > Smart App Control settings, or ask your administrator to allow EnvKit's services folder."), "{m}");
        assert_eq!(start_failed("mongo-express", "stopped"), "mongo-express failed to start:\nstopped");
    }

    #[test]
    fn config_local_matches_electron() {
        let t = render_config_local(8200, Path::new("/d/pgadmin"), Path::new("/d/logs/pgadmin.log"), None, None);
        assert!(t.starts_with("# Generated by EnvKit — do not edit (regenerated on every enable).\nimport os\nSERVER_MODE = False\n"));
        assert!(t.contains("DEFAULT_SERVER_PORT = 8200\nDATA_DIR = \"/d/pgadmin\"\n"));
        assert!(t.ends_with("LOG_FILE = \"/d/logs/pgadmin.log\"\n"));
        let w = render_config_local(8200, Path::new("/d/pgadmin"), Path::new("/l"), Some(40), Some(Path::new("/d/p")));
        assert!(w.contains("# Startup watchdog: dump the stacks to stderr if the port is not open after 40s without start-up progress.\n"));
        assert!(w.contains("_socket.create_connection(('127.0.0.1', 8200), 0.5).close()"));
        assert!(w.contains("with open(\"/d/p\", 'w') as _f:\n                        _f.write('%d %.1f\\n' % _now)"));
        assert!(w.ends_with("    _threading.Thread(target=_envkit_watch_startup, daemon=True).start()\n"));
    }

    #[test]
    fn server_names_read_setup_json() {
        assert_eq!(server_names(r#"{"Servers":{"1":{"Name":"EnvKit PostgreSQL"},"2":{"Name":""}}}"#), Some(vec!["EnvKit PostgreSQL".to_string()]));
        assert_eq!(server_names("{}"), None);
        assert_eq!(server_names("nope"), None);
    }

    #[test]
    fn artifacts_point_at_the_mirror() {
        assert_eq!(mongo_express_artifact().mirror, "https://github.com/Env-Kit/envkit-releases/releases/download/services/mongo-express-1.0.2.zip");
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            let a = pgadmin_artifact().unwrap();
            assert!(a.mirror.ends_with("/pgadmin4-8.14-darwin-arm64.tar.gz"));
        }
    }
}
