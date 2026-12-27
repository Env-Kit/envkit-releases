//! Services are data: a TOML manifest per service (see `manifests/`).
//! The supervisor only knows how to run a [`LaunchSpec`]; nothing in it is per-service.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use envkit_platform::Signal;
use serde::Deserialize;

use crate::settings::config::Ports;
use crate::base::paths::DataDir;

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub label: String,
    pub kind: String,
    /// Absolute paths (a trailing `*` globs the file name, e.g. `/usr/sbin/php-fpm*`)
    /// or bare names looked up on PATH. First hit wins.
    pub binaries: Vec<String>,
    pub args: Vec<String>,
    /// Names from [`Ports`] this service binds.
    pub ports: Vec<String>,
    pub ready: Ready,
    pub stop: Stop,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Arguments that make the binary print its version (`-v`).
    #[serde(default)]
    pub version_args: Vec<String>,
    /// Folders created before every start (`{data}/data/mailpit`).
    #[serde(default)]
    pub dirs: Vec<String>,
    /// One-time setup, run only while `creates` does not exist (a database's data folder).
    #[serde(default)]
    pub init: Option<Init>,
    /// Catalog id when the binary is downloaded (see installer.rs) instead of a distro package.
    #[serde(default)]
    pub install: Option<String>,
    /// Where its output and errors go, when the server writes its own error log there (MariaDB's
    /// `log-error` in my.ini, `<datadir>/mysql-error.log` as in the Electron app). Default
    /// `<data>/logs/<id>.log`.
    #[serde(default)]
    pub log: Option<String>,
    /// Start it without administrator rights (Windows: Administrators deny-only, as pg_ctl
    /// does; PostgreSQL refuses an elevated session). Ignored elsewhere.
    #[serde(default)]
    pub restricted: bool,
    /// Working folder (`{data}` expanded). The msys2 Redis build reads only a config
    /// path relative to it: a `C:\` path is taken as relative and gets the cwd prefixed.
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Init {
    pub creates: String,
    pub binaries: Vec<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Ready {
    Tcp { port: String },
    /// Answers a PostgreSQL StartupMessage without 57P03 (see pg_probe.rs).
    Postgres { port: String },
}

#[derive(Debug, Clone, Deserialize)]
pub struct Stop {
    pub signal: String,
    pub timeout_secs: u64,
    /// Signal name → arguments for running the service's own binary instead of
    /// signalling it. Windows has no signals: nginx stops with `-s quit` and reloads
    /// with `-s reload` (`QUIT` / `HUP` here).
    #[serde(default)]
    pub commands: BTreeMap<String, Vec<String>>,
}

/// Everything needed to spawn one service, fully resolved.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub id: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub ready_port: u16,
    pub ports: Vec<u16>,
    pub stop_signal: Signal,
    pub stop_timeout: Duration,
    pub log_file: PathBuf,
    pub pid_file: PathBuf,
    /// Working directory (a dev server runs in its project folder).
    pub cwd: Option<PathBuf>,
    /// Signal name (`QUIT`, `HUP`) → arguments for `program` that do the same job
    /// (see [`Stop::commands`]). Empty on Linux.
    pub signal_args: BTreeMap<String, Vec<String>>,
    /// See [`Manifest::restricted`].
    pub restricted: bool,
    /// Ready means a PostgreSQL answer, not just an accepted connection ([`Ready::Postgres`]).
    pub ready_postgres: bool,
    /// How long a start waits for it to answer.
    pub ready_wait: ReadyWait,
    /// What an exit does: services always come back; a site's custom process can say
    /// otherwise.
    pub restart: Restart,
    /// A web server's LAN access setting (`general.lan_access`), None for other units. With it
    /// off the server binds only 127.0.0.1 and [::1], so the start's port check ignores a
    /// listener on another address (envkit-releases#245: Docker on 127.0.0.2:80).
    pub web_lan_access: Option<bool>,
}

/// How patient a start is with a service that does not answer yet (supervisor.rs `Tuning`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadyWait {
    /// 15 s: a web server, a cache, PHP.
    #[default]
    Service,
    /// 2 min: a dev server builds before it listens (`ng serve`).
    DevServer,
    /// Up to 5 min while it shows signs of life: after an unclean shutdown a database recovers
    /// before it listens (InnoDB redo, PostgreSQL's "starting up"), and stopping it then only
    /// makes the next start recover again. A recovering PostgreSQL is never stopped.
    Database,
}

/// The most a one-time setup program (`mariadb-install-db`, `initdb`, `mysqld
/// --initialize-insecure`) may run. It runs inside the unit's start, where no Stop is served and
/// the daemon's exit waits for it: one that hangs is ended, and the start fails.
pub const SETUP_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a `--version` probe may take. `mailpit version`'s own GitHub check gives up after
/// 5 s, so this leaves it room to print its version.
pub const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// Electron's SiteProcessRestart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Restart {
    #[default]
    Always,
    /// Only a non-zero exit (or a signal) restarts it; a clean exit leaves it stopped.
    OnFailure,
    /// An exit of any kind leaves it stopped.
    Never,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("manifest {0}: {1}")]
    Parse(String, toml::de::Error),
    #[error("{0}: no binary found (looked for {1})")]
    NoBinary(String, String),
    #[error("{0}: unknown port name {1:?}")]
    UnknownPort(String, String),
    #[error("{0}: unknown stop signal {1:?}")]
    BadSignal(String, String),
}

#[cfg(windows)]
const BUILTIN: &[(&str, &str)] = &[
    ("nginx", include_str!("../../manifests/windows/nginx.toml")),
    ("php", include_str!("../../manifests/windows/php.toml")),
    ("redis", include_str!("../../manifests/windows/redis.toml")),
    ("mariadb", include_str!("../../manifests/windows/mariadb.toml")),
    ("postgres", include_str!("../../manifests/windows/postgres.toml")),
    ("mailpit", include_str!("../../manifests/windows/mailpit.toml")),
    ("caddy", include_str!("../../manifests/windows/caddy.toml")),
    ("apache", include_str!("../../manifests/windows/apache.toml")),
    ("frankenphp", include_str!("../../manifests/windows/frankenphp.toml")),
    ("mongodb", include_str!("../../manifests/windows/mongodb.toml")),
    ("memcached", include_str!("../../manifests/windows/memcached.toml")),
];

#[cfg(target_os = "macos")]
const BUILTIN: &[(&str, &str)] = &[
    ("nginx", include_str!("../../manifests/macos/nginx.toml")),
    ("php", include_str!("../../manifests/macos/php.toml")),
    ("redis", include_str!("../../manifests/macos/redis.toml")),
    ("mariadb", include_str!("../../manifests/macos/mariadb.toml")),
    ("postgres", include_str!("../../manifests/macos/postgres.toml")),
    ("mailpit", include_str!("../../manifests/mailpit.toml")),
    ("caddy", include_str!("../../manifests/macos/caddy.toml")),
    ("apache", include_str!("../../manifests/macos/apache.toml")),
    ("frankenphp", include_str!("../../manifests/macos/frankenphp.toml")),
    ("mongodb", include_str!("../../manifests/macos/mongodb.toml")),
    ("memcached", include_str!("../../manifests/macos/memcached.toml")),
];

#[cfg(not(any(windows, target_os = "macos")))]
const BUILTIN: &[(&str, &str)] = &[
    ("nginx", include_str!("../../manifests/nginx.toml")),
    ("php", include_str!("../../manifests/php.toml")),
    ("redis", include_str!("../../manifests/redis.toml")),
    ("mariadb", include_str!("../../manifests/mariadb.toml")),
    ("postgres", include_str!("../../manifests/postgres.toml")),
    ("mailpit", include_str!("../../manifests/mailpit.toml")),
    ("caddy", include_str!("../../manifests/caddy.toml")),
];

pub fn builtin() -> Result<Vec<Manifest>, ManifestError> {
    BUILTIN
        .iter()
        .map(|(name, text)| toml::from_str(text).map_err(|e| ManifestError::Parse(name.to_string(), e)))
        .collect()
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default()
}

/// First existing executable among `candidates` (`{data}` and `{active:<id>}` expanded,
/// `*` globbed). A candidate naming a service with no active version is skipped.
pub fn resolve_candidates(candidates: &[String], data: &DataDir) -> Option<PathBuf> {
    let dirs = path_dirs();
    candidates.iter().find_map(|cand| find_binary(&expand_active(cand, data)?.replace("{data}", &data.root().to_string_lossy()), &dirs))
}

/// [`resolve_candidates`] with `{active:<id>}` read as `version`'s install folder.
pub fn resolve_candidates_for(candidates: &[String], data: &DataDir, version: &str) -> Option<PathBuf> {
    candidates.iter().find_map(|cand| {
        let start = cand.find("{active:")?;
        let end = start + cand[start..].find('}')?;
        let dir = crate::services::installer::install_dir(data, &cand[start + 8..end], version);
        find_binary(&format!("{}{}{}", &cand[..start], dir.to_string_lossy(), &cand[end + 1..]), &[])
    })
}

/// [`resolve_candidates`] with `{active:<id>}` read as `dir` (the active folder, already known).
pub fn resolve_candidates_in(candidates: &[String], dir: &std::path::Path) -> Option<PathBuf> {
    candidates.iter().find_map(|cand| {
        let start = cand.find("{active:")?;
        let end = start + cand[start..].find('}')?;
        find_binary(&format!("{}{}{}", &cand[..start], dir.to_string_lossy(), &cand[end + 1..]), &[])
    })
}

/// `{active:<id>}` → that service's active install folder (services/manifest.json).
fn expand_active(s: &str, data: &DataDir) -> Option<String> {
    let Some(start) = s.find("{active:") else { return Some(s.to_string()) };
    let end = start + s[start..].find('}')?;
    let dir = crate::services::installer::active_dir(data, &s[start + 8..end])?;
    Some(format!("{}{}{}", &s[..start], dir.to_string_lossy(), &s[end + 1..]))
}

impl Manifest {
    pub fn resolve_binary(&self, data: &DataDir) -> Option<PathBuf> {
        resolve_candidates(&self.binaries, data)
    }

    /// The binary in the active folder `dir`, already looked up (no second manifest read).
    pub fn resolve_binary_in(&self, dir: &std::path::Path) -> Option<PathBuf> {
        resolve_candidates_in(&self.binaries, dir)
    }

    /// The binary of one installed version: `{active:<id>}` read as that version's folder.
    /// Candidates outside an install folder (the system's PATH) never count.
    pub fn resolve_binary_for(&self, data: &DataDir, version: &str) -> Option<PathBuf> {
        resolve_candidates_for(&self.binaries, data, version)
    }

    /// The launch spec of one installed version (not the active one): `{active:<id>}` is that
    /// version's folder and the ports are the ones given (an extra MySQL server's own port).
    pub fn launch_spec_for(&self, data: &DataDir, ports: &Ports, version: &str) -> Result<LaunchSpec, ManifestError> {
        let program = self
            .resolve_binary_for(data, version)
            .ok_or_else(|| ManifestError::NoBinary(self.id.clone(), self.binaries.join(", ")))?;
        self.launch_spec_at(data, ports, program)
    }

    /// The binary's version as it reports it, e.g. "1.22.1". None when unknown.
    pub fn detect_version(&self, data: &DataDir) -> Option<String> {
        self.detect_version_at(&self.resolve_binary(data)?)
    }

    /// The version `bin` reports with this manifest's version arguments.
    /// The version `bin` reports (`version_args`), None when it says none within
    /// [`VERSION_PROBE_TIMEOUT`].
    pub fn detect_version_at(&self, bin: &Path) -> Option<String> {
        if self.version_args.is_empty() {
            return None;
        }
        let mut cmd = crate::base::process::std_command(bin);
        cmd.args(&self.version_args).env("PHP_INI_SCAN_DIR", "");
        // A deadline: `mailpit version` also asks GitHub for the newest release, and a probe
        // that never came back held a status read (and the runtime thread it ran on).
        let out = crate::base::process::output_within(cmd, VERSION_PROBE_TIMEOUT).map_err(|e| tracing::warn!(binary = %bin.display(), "version probe: {e:?}")).ok()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        first_version(&text)
    }

    /// The version of the nginx at `program`: from its install folder, else what `nginx -v` says
    /// (the system's nginx on Linux, or EnvKit's capped copy of it, has no version in its path).
    /// The answer is kept until the file changes, so a launch spec costs one probe per binary.
    pub fn nginx_version(&self, program: &Path) -> Option<(u32, u32, u32)> {
        type Version = (u32, u32, u32);
        type Stamp = (Option<std::time::SystemTime>, u64);
        static PROBED: Mutex<BTreeMap<PathBuf, (Stamp, Version)>> = Mutex::new(BTreeMap::new());
        if let Some(v) = nginx_version_from_path(program) {
            return Some(v);
        }
        let meta = std::fs::metadata(program).ok()?;
        let stamp = (meta.modified().ok(), meta.len());
        if let Some((s, v)) = PROBED.lock().ok().and_then(|c| c.get(program).copied()) {
            if s == stamp {
                return Some(v);
            }
        }
        let v = version_triple(&self.detect_version_at(program)?)?;
        if let Ok(mut c) = PROBED.lock() {
            c.insert(program.to_path_buf(), (stamp, v));
        }
        Some(v)
    }

    pub fn launch_spec(&self, data: &DataDir, ports: &Ports) -> Result<LaunchSpec, ManifestError> {
        let program = self
            .resolve_binary(data)
            .ok_or_else(|| ManifestError::NoBinary(self.id.clone(), self.binaries.join(", ")))?;
        self.launch_spec_at(data, ports, program)
    }

    fn launch_spec_at(&self, data: &DataDir, ports: &Ports, program: PathBuf) -> Result<LaunchSpec, ManifestError> {
        let root = install_root(&program);
        let expand = |s: &str, data: &DataDir, ports: &Ports| expand_root(&expand(s, data, ports), &root);
        let port = |name: &str| {
            ports.by_name(name).ok_or_else(|| ManifestError::UnknownPort(self.id.clone(), name.to_string()))
        };
        let (ready_name, ready_postgres) = match &self.ready {
            Ready::Tcp { port } => (port, false),
            Ready::Postgres { port } => (port, true),
        };
        let stop_signal = Signal::parse(&self.stop.signal)
            .ok_or_else(|| ManifestError::BadSignal(self.id.clone(), self.stop.signal.clone()))?;
        let mut spec = LaunchSpec {
            web_lan_access: None,
            id: self.id.clone(),
            program,
            args: self.args.iter().map(|a| expand(a, data, ports)).collect(),
            env: self.env.iter().map(|(k, v)| (k.clone(), expand(v, data, ports))).collect(),
            ready_port: port(ready_name)?,
            ports: self.ports.iter().map(|p| port(p)).collect::<Result<_, _>>()?,
            stop_signal,
            stop_timeout: Duration::from_secs(self.stop.timeout_secs),
            log_file: self.log.as_deref().map(|l| PathBuf::from(expand(l, data, ports))).unwrap_or_else(|| data.log_for(&self.id)),
            pid_file: data.pid_file(&self.id),
            cwd: self.cwd.as_ref().map(|c| PathBuf::from(expand(c, data, ports))),
            signal_args: self
                .stop
                .commands
                .iter()
                .map(|(sig, args)| (sig.to_ascii_uppercase(), args.iter().map(|a| expand(a, data, ports)).collect()))
                .collect(),
            restricted: self.restricted,
            ready_postgres,
            ready_wait: if self.kind == "database" { ReadyWait::Database } else { ReadyWait::Service },
            restart: Restart::Always,
        };
        if self.id == "nginx" && self.nginx_version(&spec.program).is_some_and(|v| v < (1, 19, 5)) {
            nginx_drop_error_log_arg(&mut spec);
        }
        if cfg!(windows) && self.id == "nginx" {
            nginx_ansi_safe(&mut spec);
        }
        Ok(spec)
    }
}

/// "1.18.0" as numbers. None for anything but three of them.
fn version_triple(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.split('.').map(|p| p.parse::<u32>().ok());
    match (it.next()??, it.next()??, it.next()??, it.next()) {
        (a, b, c, None) => Some((a, b, c)),
        _ => None,
    }
}

/// The nginx version an install folder names: `services/nginx/<version>/nginx.exe`, or the zip's
/// own `nginx-<version>/` folder inside it. None for any other layout (the system's nginx).
pub fn nginx_version_from_path(program: &Path) -> Option<(u32, u32, u32)> {
    let parse = |name: &str| version_triple(name.strip_prefix("nginx-").unwrap_or(name));
    program.ancestors().skip(1).take(2).find_map(|d| d.file_name().and_then(|n| n.to_str()).and_then(parse))
}

/// nginx before 1.19.5 has no `-e` and refuses to start or test the config ("nginx: invalid
/// option: \"e\""); an earlier EnvKit may have installed one. Without it
/// nginx opens `<prefix>/logs/error.log` before reading the config (the manifest creates that
/// folder), and the config's own `error_log` takes over from there.
fn nginx_drop_error_log_arg(spec: &mut LaunchSpec) {
    let drop = |args: &mut Vec<String>| {
        if let Some(i) = args.iter().position(|a| a == "-e") {
            args.drain(i..(i + 2).min(args.len()));
        }
    };
    drop(&mut spec.args);
    for a in spec.signal_args.values_mut() {
        drop(a);
    }
}

/// nginx for Windows reads its command line in the ANSI code page but opens files by UTF-8 names,
/// so a data folder with a non-ASCII character (a user name like "Zoë Müller") turned
/// `-p`/`-e`/`-c` into invalid names and nginx exited at once: `CreateFile() … failed (1113: No
/// mapping for the Unicode character exists in the target multi-byte code page)`.
/// Then the start, the `-s` signals and `-t` run from the prefix
/// folder with relative paths, which are plain ASCII. Paths inside nginx.conf are UTF-8 and fine.
/// ASCII paths are left as they are.
///
/// The master also starts its workers by its own path in the ANSI code page, so a character
/// outside that code page (an Arabic letter on a Western Windows) still broke the start: `[crit]
/// CreateProcess("…?…\nginx.exe") failed (123: …syntax is incorrect)`. Then it runs by its 8.3
/// short name, whose letters are ASCII (checked on Windows Server 2022: workers start, `-s stop`
/// works). Pid checks compare canonical paths, which resolve the short name.
fn nginx_ansi_safe(spec: &mut LaunchSpec) {
    if !spec.program.as_os_str().to_string_lossy().is_ascii() {
        if let Some(short) = short_path_name(&spec.program).filter(|s| s.to_string_lossy().is_ascii()) {
            spec.program = short;
        }
    }
    let Some((cwd, args)) = nginx_relative_args(&spec.args) else { return };
    let mut signal_args = BTreeMap::new();
    for (sig, a) in &spec.signal_args {
        let Some((c, rel)) = nginx_relative_args(a) else { return };
        if c != cwd {
            return;
        }
        signal_args.insert(sig.clone(), rel);
    }
    spec.cwd = Some(PathBuf::from(cwd));
    spec.args = args;
    spec.signal_args = signal_args;
}

/// The 8.3 short name of an existing path (GetShortPathNameW); None when it can't be had (8.3 names
/// off on the volume) or on other systems.
#[cfg(windows)]
pub(crate) fn short_path_name(p: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated; a null buffer of size 0 asks for the needed length.
    let need = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if need == 0 {
        return None;
    }
    let mut buf = vec![0u16; need as usize];
    // SAFETY: `buf` holds `need` u16s, the size GetShortPathNameW asked for.
    let len = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), need) };
    if len == 0 || len >= need {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize])))
}

#[cfg(not(windows))]
pub(crate) fn short_path_name(_: &Path) -> Option<PathBuf> {
    None
}

/// The prefix folder (`-p`) and `args` with `-p`, `-e` and `-c` made relative to it, when an
/// argument has a non-ASCII character. None when all are ASCII, or a path can't be made relative
/// (another drive).
pub fn nginx_relative_args(args: &[String]) -> Option<(String, Vec<String>)> {
    if args.iter().all(|a| a.is_ascii()) {
        return None;
    }
    let prefix = args.iter().position(|a| a == "-p").and_then(|i| args.get(i + 1))?.clone();
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        out.push(a.clone());
        if matches!(a.as_str(), "-p" | "-e" | "-c") {
            let v = it.next()?;
            out.push(if a == "-p" { "./".to_string() } else { relative_path(&prefix, v)? });
        }
    }
    Some((prefix, out))
}

/// `target` relative to the folder `base`, with `/` (both are absolute Windows paths with either
/// separator). None when they share no root.
fn relative_path(base: &str, target: &str) -> Option<String> {
    let parts = |s: &str| s.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").map(str::to_string).collect::<Vec<_>>();
    let (b, t) = (parts(base), parts(target));
    let common = b.iter().zip(&t).take_while(|(x, y)| x.eq_ignore_ascii_case(y)).count();
    if common == 0 {
        return None;
    }
    let mut rel: Vec<String> = std::iter::repeat_n("..".to_string(), b.len() - common).collect();
    rel.extend(t[common..].iter().cloned());
    Some(rel.join("/"))
}

/// The folder holding a binary's `bin/` (`.../mariadb-11.8.9/bin/mariadbd` → `.../mariadb-11.8.9`),
/// else the binary's own folder: what `{root}` stands for.
pub fn install_root(program: &Path) -> PathBuf {
    let dir = program.parent().unwrap_or(program);
    match dir.file_name().and_then(|n| n.to_str()) {
        Some("bin") => dir.parent().unwrap_or(dir).to_path_buf(),
        _ => dir.to_path_buf(),
    }
}

/// `{root}` → the install folder of the service's binary (a database keeps its data there,
/// as in the Electron app).
pub fn expand_root(s: &str, root: &Path) -> String {
    s.replace("{root}", &root.to_string_lossy())
}

/// `{data}` → data dir, `{port:<name>}` → that port.
pub fn expand(s: &str, data: &DataDir, ports: &Ports) -> String {
    let mut out = s.replace("{data}", &data.root().to_string_lossy());
    for name in Ports::NAMES {
        if let Some(port) = ports.by_name(name) {
            out = out.replace(&format!("{{port:{name}}}"), &port.to_string());
        }
    }
    out
}

/// Creates the manifest's folders and runs its one-time init while `init.creates`
/// is missing. An existing folder is never re-initialised, whatever it contains:
/// initialising starts from an empty folder, so it must not run over real data.
pub fn prepare_dirs_and_init(m: &Manifest, data: &DataDir, ports: &Ports) -> Result<(), String> {
    prepare_dirs_and_init_for(m, data, ports, None)
}

/// [`prepare_dirs_and_init`] for one installed version (None = the active one).
pub fn prepare_dirs_and_init_for(m: &Manifest, data: &DataDir, ports: &Ports, version: Option<&str>) -> Result<(), String> {
    prepare_dirs_and_init_within(m, data, ports, version, SETUP_TIMEOUT)
}

/// [`prepare_dirs_and_init_for`] with the setup's deadline given (tests).
pub fn prepare_dirs_and_init_within(m: &Manifest, data: &DataDir, ports: &Ports, version: Option<&str>, timeout: Duration) -> Result<(), String> {
    let bin = match version {
        Some(v) => m.resolve_binary_for(data, v),
        None => m.resolve_binary(data),
    };
    let root = bin.map(|b| install_root(&b));
    for d in &m.dirs {
        // A `{root}` folder (MongoDB's data next to `bin/`) only once the service is installed.
        if d.contains("{root}") && root.is_none() {
            continue;
        }
        let d = expand_root(&expand(d, data, ports), root.as_deref().unwrap_or(Path::new("")));
        std::fs::create_dir_all(&d).map_err(|e| format!("{d}: {e}"))?;
    }
    let Some(init) = &m.init else { return Ok(()) };
    let root = root.unwrap_or_default();
    let expand = |s: &str, data: &DataDir, ports: &Ports| expand_root(&expand(s, data, ports), &root);
    let creates = PathBuf::from(expand(&init.creates, data, ports));
    // try_exists, not exists: a marker that can't be looked at (permissions, a drive that
    // hiccups) is not "missing", and init must never run over a data folder that may be there.
    match creates.try_exists() {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => return Err(format!("{}: couldn't check whether {} is set up ({e}); nothing was initialised.", m.id, creates.display())),
    }
    let program = match version {
        Some(v) => resolve_candidates_for(&init.binaries, data, v),
        None => resolve_candidates(&init.binaries, data),
    }
    .ok_or_else(|| missing_setup_program(m, &init.binaries, data, version))?;
    let args: Vec<String> = init.args.iter().map(|a| expand(a, data, ports)).collect();
    // What the setup fills, as it is before this run (the parent of a marker file is made below).
    let folder = init_data_folder(&creates, &args);
    let before = FolderState::of(&folder);
    if let Some(parent) = creates.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut cmd = crate::base::process::std_command(&program);
    cmd.args(&args).current_dir(program.parent().unwrap_or(Path::new("."))).env("PHP_INI_SCAN_DIR", "");
    let out = match crate::base::process::output_within(cmd, timeout) {
        Ok(out) => out,
        Err(crate::base::process::SetupError::Spawn(e)) => return Err(crate::base::process::spawn_failure(&program, &e)),
        Err(crate::base::process::SetupError::TimedOut) => {
            // Ended half-way: leave nothing half-made, so the next start tries again from scratch.
            clean_failed_init(&folder, before);
            return Err(format!(
                "{} setup did not finish within {}s and was stopped ({}). Start it again; if it keeps happening, an antivirus or a slow disk may be holding it up.",
                m.id,
                timeout.as_secs(),
                program.display()
            ));
        }
    };
    if !out.status.success() {
        // Leave nothing half-made (below), so the next start tries again from scratch.
        let mut why = format!("{} setup failed ({}): {}", m.id, out.status, setup_failure_text(&out.stdout, &out.stderr));
        // Probed before the clean-up below, while the folder the setup made is still there.
        if cfg!(target_os = "linux") {
            if let Some(hint) = data_folder_denied_hint(&why, &m.label, &folder, data.root()) {
                why = format!("{why}\n\n{hint}");
            }
        }
        clean_failed_init(&folder, before);
        if let Some(server) = bootstrap_server_problem(&program, &m.label) {
            why = format!("{why}\n\n{server}");
        }
        return Err(why);
    }
    Ok(())
}

/// What a failed setup program said: its own `ERROR` lines on stdout, then the end of its stderr
/// without the server's `[Note]` chatter. mariadb-install-db.exe prints the reason on stdout
/// ("ERROR: Can't write to mysqld's stdin") and only its verdict on stderr.
fn setup_failure_text(stdout: &[u8], stderr: &[u8]) -> String {
    let (stdout, stderr) = (String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    let said = stdout.lines().map(str::trim).filter(|l| l.starts_with("ERROR"));
    let mut errs: Vec<&str> = stderr.lines().map(str::trim_end).filter(|l| !l.contains("[Note]")).collect();
    let tail = errs.split_off(errs.len().saturating_sub(5));
    said.chain(tail).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// Windows: why the server that mariadb-install-db.exe runs can't start at all. The setup reports
/// that only as "database creation failed", without the server's exit
/// code, so a missing Visual C++ runtime wasn't recognised and its repair
/// (`Engine::start_service_healing`) never ran. None when the server starts, or for another setup.
fn bootstrap_server_problem(setup: &Path, label: &str) -> Option<String> {
    if !cfg!(windows) || !setup.file_name()?.eq_ignore_ascii_case("mariadb-install-db.exe") {
        return None;
    }
    server_program_problem(setup.parent()?, label).map(|p| p.message)
}

/// Why the MySQL/MariaDB programs of an install can't run, whatever its data folder holds.
#[derive(Debug, PartialEq)]
pub(crate) struct ProgramProblem {
    pub message: String,
    /// A file of the install is gone: installing the same version again brings it back.
    pub missing: bool,
}

/// [`ProgramProblem`] of the server and of the setup program in `bin`: a data folder reset can't
/// help any of these. Runs the server with `--version` (up to [`VERSION_PROBE_TIMEOUT`]).
pub(crate) fn mysql_program_problem(bin: &Path, label: &str, mariadb: bool) -> Option<ProgramProblem> {
    if cfg!(windows) {
        if let Some(p) = server_program_problem(bin, label) {
            return Some(p);
        }
        let setup = "mariadb-install-db.exe";
        let gone = mariadb && matches!(bin.join(setup).try_exists(), Ok(false));
        return gone.then(|| ProgramProblem { message: missing_file_text(setup, label), missing: true });
    }
    let Some(server) = ["mariadbd", "mysqld"].iter().map(|n| bin.join(n)).find(|p| !matches!(p.try_exists(), Ok(false))) else {
        return Some(ProgramProblem { message: missing_file_text(if mariadb { "mariadbd" } else { "mysqld" }, label), missing: true });
    };
    cannot_start(&server)
}

fn server_program_problem(bin: &Path, label: &str) -> Option<ProgramProblem> {
    if let Some(message) = missing_server_file(bin, label) {
        return Some(ProgramProblem { message, missing: true });
    }
    cannot_start(&bin.join("mysqld.exe"))
}

/// Why `server --version` ends without an answer: a DLL that doesn't load, a program Windows
/// blocks or that is damaged. None when it answers, or doesn't within the time given.
fn cannot_start(server: &Path) -> Option<ProgramProblem> {
    crate::services::php_runs::quiet_error_dialogs();
    let name = server.file_name()?.to_string_lossy().into_owned();
    let mut cmd = crate::base::process::std_command(server);
    if let Some(bin) = server.parent() {
        cmd.current_dir(bin);
    }
    cmd.args(["--no-defaults", "--version"]);
    let message = match crate::base::process::output_within(cmd, VERSION_PROBE_TIMEOUT) {
        Ok(out) if !out.status.success() => {
            if crate::services::php_runs::dll_load_failure(out.status.code()) {
                format!("{name} can't start ({}): a DLL it needs could not be loaded.", out.status)
            } else {
                format!("{name} can't start ({}).", out.status)
            }
        }
        Err(crate::base::process::SetupError::Spawn(e)) => crate::base::process::spawn_failure(server, &e),
        _ => return None,
    };
    Some(ProgramProblem { message, missing: false })
}

/// The server file missing from `bin`: mysqld.exe, or the server.dll it loads (a build whose
/// mysqld.exe holds the whole server has none).
/// Reinstalling is the way out, not the Visual C++ runtime.
fn missing_server_file(bin: &Path, label: &str) -> Option<String> {
    let absent = |f: &str| matches!(bin.join(f).try_exists(), Ok(false));
    let stub = || {
        let exe = bin.join("mysqld.exe");
        let small = std::fs::metadata(&exe).is_ok_and(|m| m.len() < 1024 * 1024);
        small && std::fs::read(&exe).is_ok_and(|b| b.windows(10).any(|w| w.eq_ignore_ascii_case(b"server.dll")))
    };
    let gone = if absent("mysqld.exe") {
        "mysqld.exe"
    } else if absent("server.dll") && stub() {
        "server.dll"
    } else {
        return None;
    };
    Some(missing_file_text(gone, label))
}

fn missing_file_text(file: &str, label: &str) -> String {
    format!("{file} is missing from the {label} install folder (an antivirus may have removed it). Reinstall it with Services → {label} → Diagnose & repair.")
}

/// The start's answer when no setup program is in the install folder: that folder and what is
/// missing from it, and the way out (reinstall), not the manifest's `{active:<id>}` patterns.
/// A real message (mysql:startVersion): "mariadb: no setup program found
/// (looked for {active:mysql}/*/bin/mariadb-install-db.exe, {active:mysql}/bin/mariadb-install-db.exe)".
fn missing_setup_program(m: &Manifest, candidates: &[String], data: &DataDir, version: Option<&str>) -> String {
    let fallback = || format!("{}: no setup program found (looked for {})", m.id, candidates.join(", "));
    let Some(cand) = candidates.first() else { return fallback() };
    let (Some(start), Some(len)) = (cand.find("{active:"), cand.find("{active:").and_then(|s| cand[s..].find('}'))) else { return fallback() };
    let id = &cand[start + 8..start + len];
    let Some(ver) = version.map(str::to_string).or_else(|| crate::services::installer::active_version(data, id)) else { return fallback() };
    let folder = crate::services::installer::version_dir(data, id, &ver);
    let program = cand.rsplit(['/', '\\']).next().unwrap_or(cand);
    let label = if id == "mysql" { crate::databases::mysql_instances::engine_label(&ver) } else { m.label.as_str() };
    format!(
        "{label} {ver} can't be set up: {program} is missing from its install folder ({}), so the install looks incomplete (an antivirus may have removed files). Reinstall {label} {ver} from Services → {label}.",
        folder.display()
    )
}

/// The folder a setup program fills: `creates` itself, or its parent when `creates` is a marker
/// file inside the data folder (PostgreSQL's `<data>/PG_VERSION`). Told apart by the setup's
/// own arguments, which name the data folder (`-D <dir>`, `--datadir=<dir>`).
fn init_data_folder(creates: &Path, args: &[String]) -> PathBuf {
    let named = |p: &Path| args.iter().any(|a| Path::new(a) == p || a.split_once('=').is_some_and(|(_, v)| Path::new(v) == p));
    match creates.parent() {
        Some(parent) if !named(creates) && named(parent) => parent.to_path_buf(),
        _ => creates.to_path_buf(),
    }
}

/// A data folder before its setup runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FolderState {
    Missing,
    Empty,
    /// Holds something already (or can't be read): never this run's to remove.
    Other,
}

impl FolderState {
    fn of(folder: &Path) -> Self {
        match std::fs::read_dir(folder) {
            Ok(mut rd) => {
                if rd.next().is_none() {
                    Self::Empty
                } else {
                    Self::Other
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !folder.exists() => Self::Missing,
            Err(_) => Self::Other,
        }
    }
}

/// After a failed setup: removes what THIS run made, so the next start begins from scratch (a
/// half-made cluster blocks every later initdb: "directory exists but is not empty"). A folder
/// that was missing goes; one that was empty is emptied again; one that already held files is
/// left exactly as it is, because those files are not this run's.
fn clean_failed_init(folder: &Path, before: FolderState) {
    match before {
        FolderState::Missing => {
            let _ = std::fs::remove_dir_all(folder);
        }
        FolderState::Empty => {
            for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let p = e.path();
                let _ = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
        FolderState::Other => {}
    }
}

/// Linux: the database server got "Permission denied" (Errcode: 13) in its data folder, so its
/// setup or start aborted. A real message (distro MariaDB): mariadb-install-db,
/// run as the user, made the folder, yet mariadbd couldn't create a file in it ("Can't create/write
/// to file './ddl_recovery.log' (Errcode: 13 \"Permission denied\")"). Which of two causes it is
/// shows by EnvKit writing a probe file there itself: if EnvKit can, the system is keeping the
/// server out (an AppArmor profile for /usr/sbin/mariadbd that allows only /var/lib/mysql, or
/// SELinux); if EnvKit can't either, the folder belongs to another user (root, after a run with
/// sudo). None for anything else, or when the message already carries a hint.
pub fn data_folder_denied_hint(message: &str, label: &str, folder: &Path, data_root: &Path) -> Option<String> {
    if !permission_denied(message) {
        return None;
    }
    let hint = denied_hint_for(label, folder, data_root, can_write_in(folder));
    (!message.contains(&hint)).then_some(hint)
}

/// The server's own report of EACCES: MariaDB/MySQL `Errcode: 13`, `errno: 13`, InnoDB's
/// "Operating system error number 13", or the plain words.
fn permission_denied(message: &str) -> bool {
    use std::sync::LazyLock;
    static RE: LazyLock<Option<regex::Regex>> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)Errcode: 13\b|errno: 13\b|Operating system error number 13\b|Permission denied"#).ok()
    });
    RE.as_ref().is_some_and(|re| re.is_match(message))
}

/// Whether EnvKit itself can create a file in `folder` (or, when that is gone, in the nearest
/// folder above it that exists). The probe file is removed again.
fn can_write_in(folder: &Path) -> bool {
    let Some(dir) = folder.ancestors().find(|d| d.is_dir()) else { return false };
    let probe = dir.join(format!(".envkit-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// [`data_folder_denied_hint`]'s text, for what the probe found.
fn denied_hint_for(label: &str, folder: &Path, data_root: &Path, envkit_can_write: bool) -> String {
    let (folder, root) = (folder.display(), data_root.display());
    if envkit_can_write {
        format!(
            "{label} isn't allowed to write in its data folder ({folder}), although EnvKit can: the system is keeping the {label} server out of that folder, usually an AppArmor profile for /usr/sbin/mariadbd that only allows /var/lib/mysql (SELinux on Fedora/RHEL). Check with `sudo aa-status | grep -i mariadbd` and `sudo dmesg | grep -i apparmor` (DENIED lines naming mariadbd). To allow EnvKit's folder, add these two lines to /etc/apparmor.d/local/usr.sbin.mariadbd:\n  {root}/ r,\n  {root}/** rwk,\nthen run `sudo apparmor_parser -r /etc/apparmor.d/usr.sbin.mariadbd` and start {label} again."
        )
    } else {
        format!(
            "EnvKit itself can't write in {label}'s data folder ({folder}): it, or a folder above it, belongs to another user (often root, after EnvKit or a setup ran with sudo). Give EnvKit's folder back to your user with `sudo chown -R \"$USER\": {root}` and start {label} again."
        )
    }
}

const SYSTEM_MARIADB: &str = "On Linux, EnvKit runs your distribution's MariaDB. Install it with `sudo apt install mariadb-server` (Debian/Ubuntu), `sudo dnf install mariadb-server` (Fedora) or `sudo pacman -S mariadb` (Arch), then start MariaDB again.";

/// Linux: what to do when MariaDB can't start because the distribution's package isn't there, or
/// because MySQL is installed in its place: the manifest took
/// MySQL's `/usr/sbin/mysqld`, which could not open the my.ini EnvKit had just written: Ubuntu's
/// AppArmor profile for mysqld keeps it to its own folders. Only MySQL words it "Failed to open
/// required defaults file"; MariaDB says "Could not open". Once it
/// can read the file, MySQL stops on the data folder, which EnvKit sets up for MariaDB. The
/// `[MY-nnnnnn]` codes are in MySQL 8+'s log lines only, never in MariaDB's.
fn system_mariadb_hint(reason: &str) -> Option<String> {
    if reason.contains(SYSTEM_MARIADB) {
        return None;
    }
    if reason.starts_with("mariadb: no setup program found (looked for ") || reason.starts_with("mariadb: no binary found (looked for ") {
        return Some(SYSTEM_MARIADB.into());
    }
    if !reason.starts_with("mariadb exited while starting") {
        return None;
    }
    let why = if reason.contains("[ERROR] Failed to open required defaults file") {
        "and it can't read EnvKit's settings file (usually Ubuntu's AppArmor profile for mysqld, which keeps it to its own folders)"
    } else if reason.contains("] [MY-") {
        "and it can't use the data folder EnvKit sets up for MariaDB"
    } else {
        return None;
    };
    Some(format!(
        "The database server installed here is MySQL, not MariaDB, {why}. {SYSTEM_MARIADB} On Debian and Ubuntu this removes the MySQL server package, so export the databases you keep in it first."
    ))
}

/// A failed start's reason with [`system_mariadb_hint`] after it (Linux only).
pub(crate) fn with_system_mariadb_hint(reason: String) -> String {
    match cfg!(target_os = "linux").then(|| system_mariadb_hint(&reason)).flatten() {
        Some(hint) => format!("{reason}\n\n{hint}"),
        None => reason,
    }
}

/// First `N.N` or `N.N.N` in `text`.
pub fn first_version(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'v' || b[i - 1] == b'/') {
            let start = i;
            let mut dots = 0;
            while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit() && dots < 2)) {
                if b[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            if dots >= 1 {
                return Some(text[start..i].to_string());
            }
        }
        i += 1;
    }
    None
}

fn find_binary(cand: &str, path_dirs: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(cand);
    if p.is_absolute() {
        // `*` may appear in any segment (`/usr/lib/postgresql/*/bin/postgres`,
        // `/usr/sbin/php-fpm*`); the highest match wins (php-fpm8.3 before 8.2).
        let mut hits = glob(p);
        hits.retain(|q| is_executable(q));
        hits.sort_by_key(|a| version_key(a));
        return hits.pop();
    }
    path_dirs.iter().map(|d| d.join(cand)).find(|q| is_executable(q))
}

/// Paths matching `pattern`, where a segment may hold one `*`.
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut acc = vec![PathBuf::new()];
    for comp in pattern.components() {
        // The root (`/`, or `C:` + `\` on Windows) is joined as it is.
        let std::path::Component::Normal(seg) = comp else {
            acc = acc.into_iter().map(|a| a.join(comp.as_os_str())).collect();
            continue;
        };
        let seg = seg.to_string_lossy();
        acc = match seg.split_once('*') {
            None => acc.into_iter().map(|a| a.join(&*seg)).collect(),
            Some((pre, post)) => acc
                .into_iter()
                .flat_map(|a| {
                    std::fs::read_dir(&a)
                        .map(|rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>())
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|q| {
                            let n = q.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            n.len() >= pre.len() + post.len() && n.starts_with(pre) && n.ends_with(post)
                        })
                })
                .collect(),
        };
    }
    acc.into_iter().filter(|p| p.exists()).collect()
}

/// Sorts `php-fpm8.10` after `php-fpm8.9`: numbers compare as numbers.
fn version_key(p: &Path) -> Vec<(String, u64)> {
    let s = p.to_string_lossy();
    let mut out = vec![];
    let mut text = String::new();
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            if !num.is_empty() || !text.is_empty() {
                out.push((std::mem::take(&mut text), num.parse().unwrap_or(0)));
                num.clear();
            }
            text.push(c);
        }
    }
    out.push((text, num.parse().unwrap_or(0)));
    out
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A binary that does not answer its version args in time (`mailpit version` asks GitHub
    /// for the newest release): given up, not waited on.
    #[test]
    fn a_version_probe_that_does_not_end_is_given_up_at_the_deadline() {
        // A test of the shutdown ends every running setup, this probe included: it would then
        // answer with what PING had printed so far ("127.0.0").
        let _one = crate::base::process::setup_test_lock();
        let (bin, args) = if cfg!(windows) { (r"C:\Windows\System32\PING.EXE", r#"["-n", "30", "127.0.0.1"]"#) } else { ("/bin/sleep", r#"["30"]"#) };
        let text = format!("id = \"slow\"\nlabel = \"Slow\"\nkind = \"cache\"\nbinaries = []\nargs = []\nports = []\nready = {{ kind = \"tcp\", port = \"redis\" }}\nstop = {{ signal = \"TERM\", timeout_secs = 1 }}\nversion_args = {args}\n");
        let m: Manifest = toml::from_str(&text).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(m.detect_version_at(Path::new(bin)), None);
        assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    }

    /// The macOS Apache manifest is compiled into the Mac build only; parse it on every OS so a
    /// mistake shows on Windows and Linux too. httpd must stay in the foreground under the
    /// supervisor, with the install folder as ServerRoot.
    #[test]
    fn macos_apache_manifest_parses() {
        let m: Manifest = toml::from_str(include_str!("../../manifests/macos/apache.toml")).unwrap();
        assert_eq!((m.id.as_str(), m.binaries.last().map(String::as_str)), ("apache", Some("{active:apache}/bin/httpd")));
        assert_eq!(m.args, ["-d", "{root}", "-f", "{root}/conf/httpd.conf", "-DFOREGROUND"]);
    }

    #[test]
    fn linux_without_mariadb_or_with_mysql_in_its_place_says_what_to_install() {
        // Two real reasons. A start quotes its log's errors without the program's name.
        let mysql = "mariadb exited while starting (exit status: 1): mysqld: [ERROR] Failed to open required defaults file: ~/.local/share/envkit/conf/mariadb/my.ini | mysqld: [ERROR] Fatal error in defaults handling. Program aborted!";
        let hint = system_mariadb_hint(mysql).expect("hint");
        assert!(hint.contains("is MySQL, not MariaDB") && hint.contains("AppArmor") && hint.contains("export the databases"), "{hint}");
        assert!(hint.contains("sudo apt install mariadb-server"), "{hint}");
        assert_eq!(system_mariadb_hint(&format!("{mysql}\n\n{hint}")), None, "once only");
        assert_eq!(system_mariadb_hint(&mysql.replace("mysqld: [ERROR]", "[ERROR]")).as_deref(), Some(hint.as_str()));
        assert_eq!(system_mariadb_hint("mariadb exited while starting (exit status: 1): Could not open required defaults file: /x/my.ini"), None, "MariaDB's own words");
        let datadir = "mariadb exited while starting (exit status: 1): 2026-12-24T19:58:53.122516Z 1 [ERROR] [MY-010334] [Server] Failed to initialize DD Storage Engine | 2026-12-24T19:58:53.122689Z 0 [ERROR] [MY-010020] [Server] Data Dictionary initialization failed. | 2026-12-24T19:58:53.122710Z 0 [ERROR] [MY-010119] [Server] Aborting | 2026-12-24T19:58:53.123557Z 0 [System] [MY-010910] [Server] /usr/sbin/mysqld: Shutdown complete (mysqld 8.4.13-0ubuntu0.26.04.1)  (Ubuntu). | 2026-12-24T19:58:53.123568Z 0 [System] [MY-015016] [Server] MySQL Server - end.";
        let hint2 = system_mariadb_hint(datadir).expect("hint");
        assert!(hint2.contains("is MySQL, not MariaDB") && hint2.contains("data folder") && !hint2.contains("AppArmor"), "{hint2}");
        assert!(hint2.contains("sudo apt install mariadb-server") && hint2.contains("export the databases"), "{hint2}");
        assert_eq!(system_mariadb_hint(&format!("{datadir}\n\n{hint2}")), None, "once only");
        let quoted = "mariadb exited while starting (exit status: 1): [ERROR] [MY-010334] [Server] Failed to initialize DD Storage Engine | [ERROR] [MY-010020] [Server] Data Dictionary initialization failed.";
        assert_eq!(system_mariadb_hint(quoted).as_deref(), Some(hint2.as_str()));
        // Nothing installed: the setup's and the server's own "not found".
        for m in [
            "mariadb: no setup program found (looked for /usr/bin/mariadb-install-db, /usr/bin/mysql_install_db)",
            "mariadb: no binary found (looked for /usr/sbin/mariadbd, /usr/sbin/mysqld, mariadbd)",
        ] {
            assert_eq!(system_mariadb_hint(m).as_deref(), Some(SYSTEM_MARIADB), "{m}");
        }
        for m in [
            "redis: no binary found (looked for /usr/bin/redis-server)",
            "mariadb exited while starting (exit status: 1): [ERROR] unknown variable 'foo=1'",
            "mariadb exited while starting (exit status: 1): 2026-12-24 19:58:53 0 [ERROR] InnoDB: The data file './ibdata1' must be writable | 2026-12-24 19:58:53 0 [ERROR] Aborting",
        ] {
            assert_eq!(system_mariadb_hint(m), None, "{m}");
        }
        assert_eq!(with_system_mariadb_hint(mysql.into()).contains(&hint), cfg!(target_os = "linux"));
    }

    #[test]
    fn a_setup_denied_its_data_folder_says_whether_the_system_or_the_owner_blocks_it() {
        // A real message (mariadb), verbatim.
        let m = r#"Error occurred in handler for 'envkit:sites:createLaravel': Error: Database failed: mariadb setup failed (exit status: 1): 2026-12-21  8:27:49 0 [Warning] Can't create test file '~/.local/share/envkit/data/mariadb/my-computer.lower-test' (Errcode: 13 "Permission denied")
2026-12-21  8:27:49 0 [ERROR] mariadbd: Can't create/write to file './ddl_recovery.log' (Errcode: 13 "Permission denied")
2026-12-21  8:27:49 0 [ERROR] DDL_LOG: Failed to create ddl log file: ./ddl_recovery.log
2026-12-21  8:27:49 0 [ERROR] Aborting"#;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("envkit");
        let folder = root.join("data").join("mariadb");
        std::fs::create_dir_all(&folder).unwrap();
        // EnvKit can write there (the probe), so the system keeps mariadbd out: AppArmor.
        let hint = data_folder_denied_hint(m, "MariaDB", &folder, &root).expect("hint");
        assert!(hint.contains("AppArmor") && hint.contains("aa-status") && hint.contains("dmesg"), "{hint}");
        assert!(hint.contains("/etc/apparmor.d/local/usr.sbin.mariadbd") && hint.contains("apparmor_parser -r"), "{hint}");
        assert!(hint.contains(&format!("{}/** rwk,", root.display())) && hint.contains(&folder.display().to_string()), "{hint}");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "the probe file is removed");
        // Gone folder: probed in the nearest one above it.
        assert!(data_folder_denied_hint(m, "MariaDB", &root.join("data").join("gone"), &root).unwrap().contains("AppArmor"));
        // EnvKit can't write either: another user owns it.
        let owner = denied_hint_for("MariaDB", &folder, &root, false);
        assert!(owner.contains(&format!("sudo chown -R \"$USER\": {}", root.display())) && !owner.contains("AppArmor"), "{owner}");
        // Once only, and nothing for other failures.
        assert_eq!(data_folder_denied_hint(&format!("{m}\n\n{hint}"), "MariaDB", &folder, &root), None);
        assert!(data_folder_denied_hint("[ERROR] InnoDB: Operating system error number 13 in a file operation.", "MariaDB", &folder, &root).is_some());
        assert_eq!(data_folder_denied_hint("mariadb setup failed (exit status: 1): [ERROR] unknown variable 'foo=1'", "MariaDB", &folder, &root), None);
        assert_eq!(data_folder_denied_hint("mariadb setup failed: Errcode: 130", "MariaDB", &folder, &root), None);
    }

    #[test]
    fn a_failed_setup_removes_only_what_it_made() {
        let tmp = tempfile::tempdir().unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        // PostgreSQL: `creates` is a marker file in the folder `-D` names
        let pg = tmp.path().join("pg/data");
        let args = vec!["-D".to_string(), s(&pg), "-U".to_string(), "postgres".to_string()];
        assert_eq!(init_data_folder(&pg.join("PG_VERSION"), &args), pg);
        // MariaDB: `creates` is the folder itself (`--datadir=<it>`)
        let my = tmp.path().join("my/data");
        assert_eq!(init_data_folder(&my, &[format!("--datadir={}", s(&my)), "--port=3306".into()]), my);
        // nothing names either: `creates` as before
        assert_eq!(init_data_folder(&my, &[]), my);

        // made by this run: the half-made folder goes, so the next start begins from scratch
        assert_eq!(FolderState::of(&pg), FolderState::Missing);
        std::fs::create_dir_all(pg.join("base")).unwrap();
        std::fs::write(pg.join("PG_VERSION"), "17").unwrap();
        clean_failed_init(&pg, FolderState::Missing);
        assert!(!pg.exists());

        // there but empty before: emptied again, the folder itself stays
        std::fs::create_dir_all(&pg).unwrap();
        assert_eq!(FolderState::of(&pg), FolderState::Empty);
        std::fs::create_dir_all(pg.join("base")).unwrap();
        std::fs::write(pg.join("postgresql.conf"), "x").unwrap();
        clean_failed_init(&pg, FolderState::Empty);
        assert!(pg.is_dir() && std::fs::read_dir(&pg).unwrap().next().is_none());

        // held files before (a damaged cluster, someone's files): nothing is touched
        std::fs::create_dir_all(pg.join("base")).unwrap();
        std::fs::write(pg.join("base/1"), "rows").unwrap();
        let before = FolderState::of(&pg);
        assert_eq!(before, FolderState::Other);
        std::fs::write(pg.join("half"), "x").unwrap();
        clean_failed_init(&pg, before);
        assert_eq!(std::fs::read(pg.join("base/1")).unwrap(), b"rows");
        assert!(pg.join("half").exists());
    }

    #[test]
    fn nginx_before_1_19_5_runs_without_dash_e() {
        let p = |s: &str| nginx_version_from_path(Path::new(s));
        assert_eq!(p("C:/d/services/nginx/1.18.0/nginx-1.18.0/nginx.exe"), Some((1, 18, 0)));
        assert_eq!(p("C:/d/services/nginx/1.28.0/nginx.exe"), Some((1, 28, 0)));
        assert_eq!(p("/usr/sbin/nginx"), None);
        assert_eq!(p("/opt/1.2.3/x/y/nginx"), None, "only the install folder and the one inside it");

        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let m = builtin().unwrap().into_iter().find(|m| m.id == "nginx").unwrap();
        let exe = if cfg!(windows) { "nginx.exe" } else { "nginx" };
        let spec = |version: &str, inner: &str| {
            let dir = crate::services::installer::install_dir(&data, "nginx", version).join(inner);
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join(exe);
            std::fs::write(&bin, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            m.launch_spec_at(&data, &Ports::default(), bin).unwrap()
        };
        let old = spec("1.18.0", "nginx-1.18.0");
        assert!(!old.args.contains(&"-e".to_string()) && old.args.contains(&"-c".to_string()) && old.args.contains(&"-p".to_string()), "{:?}", old.args);
        assert!(old.signal_args.values().all(|a| !a.contains(&"-e".to_string())));
        let new = spec("1.28.0", "");
        assert!(new.args.contains(&"-e".to_string()), "{:?}", new.args);
    }

    /// `Error occurred in handler for 'envkit:nginx:saveSettings':
    /// Error: nginx: invalid option: "e"`. The distro's /usr/sbin/nginx is 1.18 on some releases
    /// and its path says no version, so the binary is asked.
    #[test]
    fn a_system_nginx_before_1_19_5_runs_without_the_error_log_argument() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let m = builtin().unwrap().into_iter().find(|m| m.id == "nginx").unwrap();
        let bin = tmp.path().join(if cfg!(windows) { "nginx.cmd" } else { "nginx" });
        let args = |line: &str| {
            std::fs::write(&bin, if cfg!(windows) { format!("@echo {line} 1>&2\r\n") } else { format!("#!/bin/sh\necho '{line}' >&2\n") }).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            m.launch_spec_at(&data, &Ports::default(), bin.clone()).unwrap().args
        };
        let has_e = |a: &[String]| a.iter().any(|x| x == "-e");
        let old = args("nginx version: nginx/1.18.0 (Ubuntu)");
        assert!(!has_e(&old) && old.contains(&"-c".to_string()) && old.contains(&"-p".to_string()), "{old:?}");
        // The distro upgraded it: the file changed, so it is asked again.
        assert!(has_e(&args("nginx version: nginx/1.24.0 (Ubuntu) ")));
        // No readable version: the arguments stay as the manifest has them.
        assert!(has_e(&args("something else entirely")));
    }

    /// A data folder under a non-ASCII user name. nginx gets its
    /// folders relative to the prefix (its cwd), for the start and for `-s quit`/`reload`.
    #[test]
    fn nginx_args_relative_to_the_prefix_when_the_path_is_not_ascii() {
        let d = r"C:\Users\Zoë Łukasz ز\AppData\Local\envkit";
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let args = v(&["-p", &format!("{d}/run/nginx/"), "-e", &format!("{d}/logs/nginx-error.log"), "-c", &format!("{d}/conf/nginx/nginx.conf"), "-g", "daemon off;"]);
        let (cwd, rel) = nginx_relative_args(&args).unwrap();
        assert_eq!(cwd, format!("{d}/run/nginx/"));
        assert_eq!(rel, v(&["-p", "./", "-e", "../../logs/nginx-error.log", "-c", "../../conf/nginx/nginx.conf", "-g", "daemon off;"]));
        assert!(rel.iter().all(|a| a.is_ascii()));
        let quit = v(&["-p", &format!("{d}/run/nginx/"), "-e", &format!("{d}/logs/nginx-error.log"), "-c", &format!("{d}/conf/nginx/nginx.conf"), "-s", "quit"]);
        assert_eq!(nginx_relative_args(&quit).unwrap().1[6..], v(&["-s", "quit"])[..]);
        // ASCII paths stay absolute, as before.
        let ascii = v(&["-p", r"C:\Users\me\envkit/run/nginx/", "-c", r"C:\Users\me\envkit/conf/nginx/nginx.conf"]);
        assert_eq!(nginx_relative_args(&ascii), None);
        // Another drive can't be relative: left alone.
        let other = v(&["-p", &format!("{d}/run/nginx/"), "-c", r"D:\nginx.conf"]);
        assert_eq!(nginx_relative_args(&other), None);
    }

    #[test]
    fn nginx_launch_spec_is_ansi_safe() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut spec = LaunchSpec {
            web_lan_access: None,
            id: "nginx".into(),
            program: PathBuf::from("nginx.exe"),
            args: v(&["-p", "C:/é/run/nginx/", "-c", "C:/é/conf/nginx/nginx.conf"]),
            env: BTreeMap::new(),
            ready_port: 80,
            ports: vec![80],
            stop_signal: Signal::Term,
            stop_timeout: Duration::from_secs(1),
            log_file: PathBuf::new(),
            pid_file: PathBuf::new(),
            cwd: None,
            signal_args: BTreeMap::from([("QUIT".to_string(), v(&["-p", "C:/é/run/nginx/", "-c", "C:/é/conf/nginx/nginx.conf", "-s", "quit"]))]),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Restart::Always,
        };
        nginx_ansi_safe(&mut spec);
        assert_eq!(spec.cwd.as_deref(), Some(Path::new("C:/é/run/nginx/")));
        assert_eq!(spec.args, v(&["-p", "./", "-c", "../../conf/nginx/nginx.conf"]));
        assert_eq!(spec.signal_args["QUIT"], v(&["-p", "./", "-c", "../../conf/nginx/nginx.conf", "-s", "quit"]));
    }

    #[test]
    fn builtin_manifests_parse() {
        let ms = builtin().unwrap();
        let ids: Vec<_> = ms.iter().map(|m| m.id.as_str()).collect();
        let mut want = vec!["nginx", "php", "redis", "mariadb", "postgres", "mailpit", "caddy"];
        // Apache on Windows and macOS (EnvKit's own httpd build there).
        if cfg!(any(windows, target_os = "macos")) {
            want.extend(["apache", "frankenphp", "mongodb", "memcached"]);
        }
        assert_eq!(ids, want);
        for m in &ms {
            assert!(Signal::parse(&m.stop.signal).is_some(), "{}", m.id);
            for p in &m.ports {
                assert!(Ports::default().by_name(p).is_some(), "{}: {p}", m.id);
            }
        }
    }

    #[test]
    fn a_binary_of_one_installed_version() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().to_path_buf());
        let php = builtin().unwrap().into_iter().find(|m| m.id == "php").unwrap();
        let rel = if cfg!(windows) { "php-cgi.exe" } else { "bin/php-fpm" };
        let bin = crate::services::installer::install_dir(&data, "php", "8.3.36").join(rel);
        assert_eq!(php.resolve_binary_for(&data, "8.3.36"), None);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Linux's manifest reads the distribution's php-fpm, which has no per-version folder.
        let want = if cfg!(target_os = "linux") { None } else { Some(bin) };
        assert_eq!(php.resolve_binary_for(&data, "8.3.36"), want);
        assert_eq!(php.resolve_binary_for(&data, "8.4.27"), None);
    }

    #[test]
    fn php_scan_dir_is_emptied() {
        // A distro conf.d must never load into our PHP.
        let php = builtin().unwrap().into_iter().find(|m| m.id == "php").unwrap();
        assert_eq!(php.env.get("PHP_INI_SCAN_DIR").map(String::as_str), Some(""));
        // No `-d` on the argv: a `-d opcache.file_cache` once beat the ini.
        assert!(!php.args.iter().any(|a| a == "-d" || a.starts_with("-d")), "{:?}", php.args);
    }

    #[test]
    fn nginx_runs_in_foreground_with_our_prefix() {
        let ng = builtin().unwrap().into_iter().find(|m| m.id == "nginx").unwrap();
        let data = DataDir::new("/d");
        let args: Vec<String> = ng.args.iter().map(|a| expand(a, &data, &Ports::default())).collect();
        assert!(args.windows(2).any(|w| w == ["-g", "daemon off;"]));
        assert!(args.contains(&"/d/conf/nginx/nginx.conf".to_string()));
    }

    #[test]
    fn versions_from_banners() {
        assert_eq!(first_version("nginx version: nginx/1.22.1\n").as_deref(), Some("1.22.1"));
        assert_eq!(first_version("PHP 8.2.35 (fpm-fcgi) (built: x)").as_deref(), Some("8.2.35"));
        assert_eq!(first_version("Redis server v=7.0.15 sha=00000000:0").as_deref(), Some("7.0.15"));
        assert_eq!(first_version("no digits"), None);
    }

    #[test]
    fn expands_ports() {
        let ports = Ports { http: 8080, ..Ports::default() };
        assert_eq!(expand("{data}/x:{port:http}", &DataDir::new("/d"), &ports), "/d/x:8080");
    }

    #[cfg(unix)]
    #[test]
    fn glob_picks_highest_executable() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        for (name, mode) in [("php-fpm8.2", 0o755), ("php-fpm8.3", 0o755), ("php-fpm9.0.conf", 0o644)] {
            let p = d.path().join(name);
            std::fs::write(&p, "").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let pattern = format!("{}/php-fpm*", d.path().display());
        assert_eq!(find_binary(&pattern, &[]), Some(d.path().join("php-fpm8.3")));
        assert_eq!(find_binary("definitely-not-a-binary-xyz", &[d.path().to_path_buf()]), None);
    }

    #[cfg(unix)]
    #[test]
    fn glob_in_a_middle_segment_and_numeric_order() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        for v in ["9", "15", "16"] {
            let bin = d.path().join(v).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("postgres"), "").unwrap();
            std::fs::set_permissions(bin.join("postgres"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let pattern = format!("{}/*/bin/postgres", d.path().display());
        assert_eq!(find_binary(&pattern, &[]), Some(d.path().join("16/bin/postgres")));
    }

    /// A setup program that never ends (seen as a daemon that could not quit) is
    /// ended at its deadline; the start fails saying so, and the folder it had begun is not left
    /// behind as if it were a data folder.
    #[test]
    fn a_setup_that_hangs_fails_at_its_deadline_and_leaves_no_folder() {
        let _one = crate::base::process::setup_test_lock();
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let mut m = builtin().unwrap().into_iter().find(|m| m.id == "redis").unwrap();
        let mut args = crate::services::supervisor::fake::args("mkdir-hang:{data}/data/db");
        args.retain(|a| a != "--nocapture");
        m.init = Some(Init { creates: "{data}/data/db".into(), binaries: vec![std::env::current_exe().unwrap().to_string_lossy().into_owned()], args });
        let at = std::time::Instant::now();
        let err = prepare_dirs_and_init_within(&m, &data, &Ports::default(), None, Duration::from_secs(4)).unwrap_err();
        assert!(err.contains("redis setup did not finish within 4s and was stopped"), "{err}");
        assert!(at.elapsed() < Duration::from_secs(30), "{:?}", at.elapsed());
        assert!(!d.path().join("data/db").exists(), "nothing half-made is left");
        assert_eq!(SETUP_TIMEOUT, Duration::from_secs(120));
    }

    /// A real message (mysql:startVersion): the active version's folder had
    /// no setup program, and the start answered with the manifest's patterns, verbatim:
    /// "mariadb: no setup program found (looked for {active:mysql}/*/bin/mariadb-install-db.exe,
    /// {active:mysql}/bin/mariadb-install-db.exe)". It now names the folder and says to reinstall.
    #[test]
    fn a_missing_setup_program_names_the_install_folder_and_says_to_reinstall() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let folder = crate::services::installer::install_dir(&data, "mysql", "11.8.10");
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        crate::services::installer::set_active(&data, "mysql", "11.8.10").unwrap();
        let mut m = builtin().unwrap().into_iter().find(|m| m.id == "mariadb").unwrap();
        m.dirs.clear();
        let binaries: Vec<String> = ["{active:mysql}/*/bin/mariadb-install-db.exe", "{active:mysql}/bin/mariadb-install-db.exe"].map(String::from).to_vec();
        let reported = format!("mariadb: no setup program found (looked for {})", binaries.join(", "));
        m.init = Some(Init { creates: "{data}/data/db".into(), binaries, args: vec![] });
        let err = prepare_dirs_and_init(&m, &data, &Ports::default()).unwrap_err();
        assert_ne!(err, reported);
        assert!(!err.contains("{active:"), "{err}");
        assert!(err.starts_with("MariaDB 11.8.10 can't be set up: mariadb-install-db.exe is missing from its install folder ("), "{err}");
        assert!(err.contains(&folder.display().to_string()), "{err}");
        assert!(err.ends_with("Reinstall MariaDB 11.8.10 from Services → MariaDB."), "{err}");
        // An extra (non-active) version names its own folder.
        let other = crate::services::installer::install_dir(&data, "mysql", "10.11.20");
        std::fs::create_dir_all(other.join("bin")).unwrap();
        let err = prepare_dirs_and_init_for(&m, &data, &Ports::default(), Some("10.11.20")).unwrap_err();
        assert!(err.starts_with("MariaDB 10.11.20 can't be set up:") && err.contains(&other.display().to_string()), "{err}");
        // A candidate with no install folder pattern keeps the plain answer.
        m.init = Some(Init { creates: "{data}/data/db".into(), binaries: vec!["/nowhere/mariadb-install-db".into()], args: vec![] });
        let err = prepare_dirs_and_init(&m, &data, &Ports::default()).unwrap_err();
        assert_eq!(err, "mariadb: no setup program found (looked for /nowhere/mariadb-install-db)");
    }

    /// A real message (mysql:restart), verbatim: "Error occurred in handler for
    /// 'envkit:mysql:restart': Error: mariadb setup failed (exit code: 1): FATAL ERROR: database
    /// creation failed". The streams below are what mariadb-install-db.exe 11.8.10 printed with a
    /// server that couldn't load a DLL: the only other line was on stdout, and it was dropped.
    #[test]
    fn a_failed_mariadb_setup_keeps_the_reason_the_setup_printed() {
        let reported = "Error occurred in handler for 'envkit:mysql:restart': Error: mariadb setup failed (exit code: 1): FATAL ERROR: database creation failed";
        let stdout = b"Running bootstrap\r\nCreating my.ini file\r\nERROR: Can't write to mysqld's stdin\r\n";
        let text = setup_failure_text(stdout, b"FATAL ERROR: database creation failed\r\n");
        assert!(!reported.contains("mysqld's stdin"));
        assert_eq!(text, "ERROR: Can't write to mysqld's stdin\nFATAL ERROR: database creation failed");
        // --verbose-bootstrap: the server's errors, not the notes around them.
        let mut log = String::from("2026-12-22  0:02:44 0 [ERROR] InnoDB: The error means the system cannot find the path specified.\n");
        log.push_str(&"2026-12-22  0:02:44 0 [Note] InnoDB: Opened 3 undo tablespaces\n".repeat(20));
        log.push_str("FATAL ERROR: database creation failed\n");
        let text = setup_failure_text(b"", log.as_bytes());
        assert!(text.starts_with("2026-12-22  0:02:44 0 [ERROR] InnoDB:") && text.ends_with("database creation failed") && !text.contains("[Note]"), "{text}");
        // Other setups (initdb) keep the end of their stderr, and not their stdout progress.
        assert_eq!(setup_failure_text(b"creating subdirectories ... ok\n", b"a\nb\nc\nd\ne\nf\n"), "b\nc\nd\ne\nf");
    }

    #[test]
    fn a_missing_mariadb_server_file_says_to_reinstall() {
        let d = tempfile::tempdir().unwrap();
        let gone = |f: &str| missing_server_file(d.path(), "MariaDB").is_some_and(|m| m.starts_with(&format!("{f} is missing")) && m.contains("Reinstall") && !crate::os::vcredist::runtime_failure(&m));
        assert!(gone("mysqld.exe"));
        // One that holds the whole server needs no server.dll; a stub that loads it does.
        std::fs::write(d.path().join("mysqld.exe"), "MZ").unwrap();
        assert_eq!(missing_server_file(d.path(), "MariaDB"), None);
        std::fs::write(d.path().join("mysqld.exe"), "MZ..server.dll..").unwrap();
        assert!(gone("server.dll"));
        std::fs::write(d.path().join("server.dll"), "").unwrap();
        assert_eq!(missing_server_file(d.path(), "MariaDB"), None);
        assert_eq!(bootstrap_server_problem(&d.path().join("initdb.exe"), "PostgreSQL"), None);
    }

    /// The Windows setup asks the server for its own errors; without it they only reach a log in
    /// the data folder, which the setup deletes again when it fails.
    #[test]
    fn windows_mariadb_setup_prints_the_bootstrap_errors() {
        let m: Manifest = toml::from_str(include_str!("../../manifests/windows/mariadb.toml")).unwrap();
        assert!(m.init.unwrap().args.contains(&"--verbose-bootstrap".to_string()));
        #[cfg(windows)]
        assert!(crate::os::vcredist::runtime_failure("mariadb setup failed (exit code: 1): FATAL ERROR: database creation failed\n\nmysqld.exe can't start (exit code: 0xc0000135): a DLL it needs could not be loaded."));
    }

    #[cfg(unix)]
    #[test]
    fn init_runs_only_while_the_folder_is_missing() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let mut m = builtin().unwrap().into_iter().find(|m| m.id == "redis").unwrap();
        // A stand-in setup program that creates the folder and leaves a marker.
        m.init = Some(Init {
            creates: "{data}/data/db".into(),
            binaries: vec!["/bin/sh".into()],
            args: vec!["-c".into(), "mkdir -p {data}/data/db && echo once >> {data}/marker".into()],
        });
        prepare_dirs_and_init(&m, &data, &Ports::default()).unwrap();
        prepare_dirs_and_init(&m, &data, &Ports::default()).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("marker")).unwrap(), "once\n");
        // A failing setup leaves no half-made folder.
        m.init = Some(Init { creates: "{data}/data/other".into(), binaries: vec!["/bin/sh".into()], args: vec!["-c".into(), "mkdir -p {data}/data/other; echo boom >&2; exit 3".into()] });
        let err = prepare_dirs_and_init(&m, &data, &Ports::default()).unwrap_err();
        assert!(err.contains("boom"), "{err}");
        assert!(!d.path().join("data/other").exists());
    }
}
