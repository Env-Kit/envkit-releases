//! Database list/create/drop through each engine's own command-line client, over the
//! local socket the daemon started it with. No driver crates. MariaDB's root has an empty
//! password unless the user saved one (`services.mysql.root_password`, sent as MYSQL_PWD,
//! never on the argv); Postgres' `postgres` uses trust.

use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};

use crate::settings::config::Ports;
use crate::databases::db_users as du;
use crate::base::paths::DataDir;

pub mod names;

/// Reads the saved root password for the server on a port (the engine registers one that
/// reads its live config). Only the ACTIVE MySQL/MariaDB's port has one, as in Electron's
/// mysql-root-password.ts: an extra version on its own port keeps a passwordless root.
type PasswordSource = Box<dyn Fn(u16) -> Option<String> + Send + Sync>;
static ROOT_PASSWORD: std::sync::RwLock<Option<PasswordSource>> = std::sync::RwLock::new(None);

pub fn set_root_password_source(f: PasswordSource) {
    if let Ok(mut s) = ROOT_PASSWORD.write() {
        *s = Some(f);
    }
}

/// Which MySQL/MariaDB listens on a port, by the live config. An extra version has its own
/// socket (`run/mysqld-<version>.sock`) and its own client programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MysqlOn {
    Main,
    Extra(String),
    /// No server of EnvKit's: reached over TCP on that port, never through the main one's socket.
    Unknown,
}

type ServerSource = Box<dyn Fn(u16) -> Option<MysqlOn> + Send + Sync>;
static SERVER_ON: std::sync::RwLock<Option<ServerSource>> = std::sync::RwLock::new(None);

pub(crate) fn set_server_source(f: ServerSource) {
    if let Ok(mut s) = SERVER_ON.write() {
        *s = Some(f);
    }
}

/// (Without an engine, as in a unit test, there is only the main one.)
pub(crate) fn mysql_on(port: u16) -> MysqlOn {
    SERVER_ON.read().map_or(MysqlOn::Main, |s| placed(s.as_ref(), port))
}

fn placed(source: Option<&ServerSource>, port: u16) -> MysqlOn {
    source.map_or(MysqlOn::Main, |on| on(port).unwrap_or(MysqlOn::Unknown))
}

/// The unix socket of that server, None when only its TCP port is known.
fn mysql_socket(data: &DataDir, on: &MysqlOn) -> Option<PathBuf> {
    match on {
        MysqlOn::Main => Some(data.run().join("mysqld.sock")),
        MysqlOn::Extra(v) => Some(data.run().join(format!("mysqld-{v}.sock"))),
        MysqlOn::Unknown => None,
    }
}

/// The saved root password for the server on `port`, if any.
pub fn root_password_for(port: u16) -> Option<String> {
    ROOT_PASSWORD.read().ok()?.as_ref()?(port).filter(|p| !p.is_empty())
}

/// A MariaDB client spawned as root gets the saved password through MYSQL_PWD. Unset
/// changes nothing (the client inherits the daemon's own environment).
pub(crate) fn root_env(cmd: &mut Command, engine: &str, ports: &Ports) {
    if engine == "mariadb" {
        if let Some(pw) = root_password_for(ports.mysql) {
            cmd.env("MYSQL_PWD", pw);
        }
    }
}

/// Takes the saved password out of text that may reach a reply, a log or telemetry.
pub fn redact(text: &str, port: u16) -> String {
    match root_password_for(port) {
        Some(pw) => text.replace(&pw, "***"),
        None => text.to_string(),
    }
}

/// ERROR 1130 for EnvKit's own loopback login: "Host '127.0.0.1' is not allowed to connect to
/// this MySQL server" (Databases list). EnvKit logs in as
/// root over TCP to 127.0.0.1 on Windows, and the my.ini it seeds has `skip-name-resolve`, so
/// that login is root@127.0.0.1, never root@localhost. Data folders EnvKit sets up have that
/// account (mariadb-install-db makes root@127.0.0.1 and root@::1; Oracle MySQL's gets them from
/// oracle_mysql's init file); one made elsewhere (another tool's, an older setup, or with those
/// accounts dropped) may have root@localhost alone. Newer MariaDB clients wrap it in a TLS
/// notice ("1130 - Host '127.0.0.1' is not allowed").
pub(crate) fn loopback_host_refused(err: &str) -> bool {
    err.contains("1130") && ["Host '127.0.0.1' is not allowed", "Host '::1' is not allowed"].iter().any(|m| err.contains(m))
}

/// [`loopback_refused_message`] while the next start can add the account (root_tcp.rs).
fn loopback_repair_message(err: &str) -> String {
    format!(
        "MySQL refused EnvKit's root login from 127.0.0.1: this data folder has a root account for localhost only. \
Restart MySQL in Services and EnvKit adds the missing account, with the password root has on localhost. Your databases are not changed. MySQL said: {err}"
    )
}

fn loopback_refused_message(err: &str) -> String {
    format!(
        "MySQL refused EnvKit's root login from 127.0.0.1: this data folder has no root account for 127.0.0.1, only for localhost, and my.ini's skip-name-resolve keeps 127.0.0.1 from counting as localhost. \
To fix it, open MySQL → Settings → Open my.ini, delete the skip-name-resolve line and restart MySQL. Then, if you like, give root its TCP account back in a SQL client: \
CREATE USER 'root'@'127.0.0.1' IDENTIFIED BY '' (or root's password); GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION; (and put skip-name-resolve back). MySQL said: {err}"
    )
}

/// The MariaDB client's output around an error that is not the error: in batch mode it echoes
/// the failing statement between two `--------------` lines (the
/// Users page showed the whole SELECT before the error), and newer clients warn about
/// `--ssl-verify-server-cert` on every passwordless login.
pub(crate) fn strip_client_noise(stderr: &str) -> String {
    let mut out: Vec<&str> = vec![];
    let mut echo = false;
    for line in stderr.lines() {
        let l = line.trim_end_matches('\r');
        if l == "--------------" {
            echo = !echo;
            continue;
        }
        if echo || l.starts_with("WARNING: option --ssl-verify-server-cert") {
            continue;
        }
        out.push(l);
    }
    // An unpaired marker is not an echo: the text stays as it came.
    if echo {
        return stderr.trim().to_string();
    }
    out.join("\n").trim().to_string()
}

/// A client's failure as the user reads it: the saved password taken out, the MariaDB client's
/// noise around the error dropped, and a PostgreSQL server that wants a password EnvKit doesn't
/// have explained instead of libpq's "fe_sendauth: no password supplied"
/// (Databases list and Users).
pub(crate) fn client_error(data: &DataDir, ports: &Ports, engine: &str, stderr: &str) -> String {
    explained(data, ports, engine, stderr, redact(stderr.trim(), ports.mysql))
}

/// [`client_error`] with the password already taken out in `text`. PostgreSQL's fixed messages are
/// looked for in `raw`: a saved password that is a word of theirs ("postgres") would hide them.
/// `raw` itself is never shown.
fn explained(data: &DataDir, ports: &Ports, engine: &str, raw: &str, text: String) -> String {
    if engine == "mariadb" {
        let text = strip_client_noise(&text);
        if loopback_host_refused(&text) {
            // (Elsewhere this login is not EnvKit's own server's: that one is reached by its socket.)
            if cfg!(windows) && mysql_on(ports.mysql) != MysqlOn::Unknown && crate::databases::root_tcp::ask(data, ports.mysql) {
                return loopback_repair_message(&text);
            }
            return loopback_refused_message(&text);
        }
        if socket_refused(&text) {
            let socket = mysql_socket(data, &mysql_on(ports.mysql)).is_some_and(|s| s.exists());
            let tcp = std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, ports.mysql).into(), std::time::Duration::from_millis(500)).is_ok();
            return format!("{text}{}", socket_refused_note(socket, tcp, ports.mysql));
        }
        return text;
    }
    if pg_login_role_missing(raw) {
        let spec = pg_launch_spec(data, ports);
        let dir = spec.as_ref().and_then(cluster_dir_of);
        let own = spec.as_ref().zip(dir.as_deref()).and_then(|(s, d)| pg_cluster_answers(d, &s.pid_file, ports.postgres));
        return pg_role_message(ports.postgres, dir.as_deref(), own);
    }
    if !is_pg_password_demand(raw) {
        return text;
    }
    let hba = pg_cluster_dir(data, ports).map(|d| d.join("pg_hba.conf"));
    let trusted = hba.as_deref().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| pg_hba_trusts_envkit(&t, cfg!(windows)));
    pg_password_message(ports.postgres, hba.as_deref().filter(|_| trusted.is_some()), trusted)
}

/// macOS refusing to load a client EnvKit installed: the program was built for a newer macOS
/// than the Mac runs. The mirrored MariaDB 11.8.9 / 10.11.19 (and MySQL 8.0.46 / 8.4.11) came
/// from Homebrew's macOS 26 bottles, whose `mariadb` links `_vidattr$NCURSES60`; on macOS 15 it
/// dies with `dyld[…]: Symbol not found: _vidattr$NCURSES60 … (built for macOS 26.0 which is
/// newer than running OS)` (Databases and Users on
/// three Macs). The builds offered now (the build's catalog and the remote one) are made from
/// source for macOS 12; an installed copy stays as it was until the user updates it.
pub(crate) fn built_for_newer_macos(text: &str) -> bool {
    text.contains("dyld") && (text.contains("which is newer than running OS") || (text.contains("Symbol not found") && text.contains("NCURSES")))
}

/// What the Databases page says for [`built_for_newer_macos`]: `active` is the installed version,
/// `target` the patch of its line this build offers (the update that keeps the databases).
pub(crate) fn newer_macos_message(active: Option<&str>, target: Option<&str>) -> String {
    let what = active.map(|v| format!("The MySQL / MariaDB {v} installed on this Mac")).unwrap_or_else(|| "The MySQL / MariaDB installed on this Mac".into());
    let fix = match target {
        Some(t) => format!("Update it to {t} in Services → MySQL / MariaDB (Update): that build runs on macOS 12 and later, and your databases are kept."),
        None => "Install a newer version in Services → MySQL / MariaDB: newer builds run on macOS 12 and later.".into(),
    };
    format!("{what} was built for a newer macOS than this Mac runs, so its client tools can't start. {fix}")
}

/// The client's "ERROR 2002 … Can't connect to local MySQL server through socket '…' (61)" (macOS,
/// Linux): EnvKit's MySQL/MariaDB counts as running (db() checks that first), yet nothing
/// answers on its socket. A real message, from Databases on two Macs; why it happens isn't known yet.
fn socket_refused(text: &str) -> bool {
    text.contains("ERROR 2002 ") && text.contains("through socket")
}

/// What to do, and what EnvKit saw, for [`socket_refused`]: whether the socket file is there
/// (a stale one left by a server that stopped, or none) and whether the TCP port answers (a
/// server that runs without that socket, or another program's MySQL on the port).
fn socket_refused_note(socket_exists: bool, tcp_answers: bool, port: u16) -> String {
    format!(
        "\n\nMySQL counts as running, but its socket doesn't answer. Restart it (Services → MySQL); if that doesn't help, its error log is on the Logs page.\n[diag] socketFile={}; tcp{port}={}",
        if socket_exists { "exists" } else { "missing" },
        if tcp_answers { "answers" } else { "refused" },
    )
}

/// libpq's answers when the server asks for a password: none given (`-w`), or one refused.
fn is_pg_password_demand(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("fe_sendauth") || t.contains("no password supplied") || t.contains("password authentication failed") || t.contains("28p01")
}

/// The server knows no `postgres` role, the one EnvKit logs in as (`FATAL:  role "postgres" does
/// not exist`). FATAL is a refused login; a statement naming a missing role is an ERROR. The line
/// must be the tool's own (`psql: `) or libpq's: a statement can raise this very text, behind its
/// `ERROR:` or on a line of its own.
fn pg_login_role_missing(text: &str) -> bool {
    text.lines()
        .filter_map(|l| l.trim_end().strip_suffix("FATAL:  role \"postgres\" does not exist"))
        .any(|before| ["psql: ", "pg_dump: ", "pg_restore: ", "connection to server "].iter().any(|own| before.starts_with(own)))
}

/// Whether the server listening on `port` is the one running the cluster in `dir`: the pid in its
/// postmaster.pid holds the port, and is the process EnvKit started (`started`, its pid file). The
/// first alone proves nothing: a server that crashed leaves the file, and its pid may be another
/// PostgreSQL's by now. None when that can't be told.
fn pg_cluster_answers(dir: &std::path::Path, started: &std::path::Path, port: u16) -> Option<bool> {
    let platform = envkit_platform::current();
    let listeners = platform.listeners().ok()?;
    let holders: Vec<&[u32]> = listeners.iter().filter(|l| l.port == port).map(|l| l.pids.as_slice()).collect();
    if holders.iter().all(|pids| pids.is_empty()) {
        return None;
    }
    match std::fs::read_to_string(dir.join("postmaster.pid")) {
        Ok(t) => {
            let pid = t.lines().next()?.trim().parse().ok()?;
            held_by(&holders, pid).filter(|held| !held || started_by_envkit(&*platform, started, pid))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Whether `pid` is the process in EnvKit's pid file, by its creation time too, or that one's child
/// (Windows: a restricted launcher starts the server).
fn started_by_envkit(platform: &dyn envkit_platform::Platform, file: &std::path::Path, pid: u32) -> bool {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let Some((root, Some(at))) = crate::base::pid_file::parse(&text) else { return false };
    platform.process_started(root) == Some(at) && (root == pid || platform.parent(pid) == Some(root))
}

/// Whether `pid` holds one of a port's listeners, each given by its pids. A listener without any has
/// an owner EnvKit may not see (Linux): that one could be `pid`'s, so it is unknown, not "no".
fn held_by(listeners: &[&[u32]], pid: u32) -> Option<bool> {
    if listeners.iter().any(|pids| pids.contains(&pid)) {
        return Some(true);
    }
    listeners.iter().all(|pids| !pids.is_empty()).then_some(false)
}

/// What the Databases page says for [`pg_login_role_missing`]. `own`: whether the server that
/// answered runs EnvKit's cluster in `dir`. One EnvKit made has the role (initdb `-U postgres`);
/// one made by another tool has the account name it was made under instead.
fn pg_role_message(port: u16, dir: Option<&std::path::Path>, own: Option<bool>) -> String {
    let lead = "PostgreSQL has no role named postgres, the one EnvKit connects as.";
    let add = "Connect with the superuser it does have (often the name of the account that set it up) and run: CREATE ROLE postgres SUPERUSER LOGIN;";
    let other = "Stop that server, or give EnvKit's PostgreSQL another port in Settings → Ports.";
    match (own, dir) {
        (Some(false), _) => format!("{lead} Another PostgreSQL is answering on port {port}. {other}"),
        (Some(true), Some(d)) => format!("{lead} Its data folder ({}) was set up with another superuser. {add}", d.display()),
        _ => format!("{lead} Either another PostgreSQL is answering on port {port}, or this data folder was set up with another superuser. In the first case: {other} In the second: {add}"),
    }
}

/// The cluster folder EnvKit's PostgreSQL runs (`-D` of its launch spec).
pub(crate) fn pg_cluster_dir(data: &DataDir, ports: &Ports) -> Option<PathBuf> {
    cluster_dir_of(&pg_launch_spec(data, ports)?)
}

fn pg_launch_spec(data: &DataDir, ports: &Ports) -> Option<crate::settings::manifest::LaunchSpec> {
    crate::settings::manifest::builtin().ok()?.into_iter().find(|m| m.id == "postgres")?.launch_spec(data, ports).ok()
}

fn cluster_dir_of(spec: &crate::settings::manifest::LaunchSpec) -> Option<PathBuf> {
    let i = spec.args.iter().position(|a| a == "-D")?;
    spec.args.get(i + 1).map(PathBuf::from)
}

/// Whether the first pg_hba.conf line that matches EnvKit's own connection (user `postgres`;
/// over TCP to 127.0.0.1 on Windows, the unix socket elsewhere) is `trust`, as initdb
/// `-A trust` (both apps) writes it. pg_hba.conf is first-match.
pub(crate) fn pg_hba_trusts_envkit(text: &str, tcp: bool) -> bool {
    let any = |v: &str| v.split(',').any(|x| matches!(x, "all" | "postgres" | "sameuser" | "samerole" | "samegroup"));
    for line in text.lines() {
        let f: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        let Some(kind) = f.first() else { continue };
        let (matches, method) = match (*kind, tcp) {
            ("local", false) if f.len() >= 4 => (any(f[1]) && any(f[2]), f[3]),
            ("host" | "hostnossl", true) if f.len() >= 5 => {
                // `127.0.0.1 255.255.255.255` (address and mask) puts the method one further.
                let masked = f[3] == "127.0.0.1" && f.len() >= 6;
                let v4 = masked || matches!(f[3], "all" | "samehost" | "samenet" | "127.0.0.1/32" | "127.0.0.0/8" | "0.0.0.0/0");
                (any(f[1]) && any(f[2]) && v4, if masked { f[5] } else { f[4] })
            }
            _ => continue,
        };
        if matches {
            return method == "trust";
        }
    }
    false
}

/// What the Databases page says when PostgreSQL wants a password: `trusted` is whether EnvKit's
/// own cluster (its pg_hba.conf at `hba`) lets EnvKit in, None when it couldn't be read.
fn pg_password_message(port: u16, hba: Option<&std::path::Path>, trusted: Option<bool>) -> String {
    let lead = "PostgreSQL asked for a password; EnvKit connects as postgres without one.";
    match (trusted, hba) {
        (Some(true), _) => format!("{lead} EnvKit's own PostgreSQL needs none, so another PostgreSQL is answering on port {port}. Stop that server, or give EnvKit's PostgreSQL another port in Settings → Ports."),
        (Some(false), Some(p)) => format!(
            "{lead} Its pg_hba.conf ({}) no longer trusts local logins: set the method of its {} line back to trust and restart PostgreSQL.",
            p.display(),
            if cfg!(windows) { "127.0.0.1" } else { "local" }
        ),
        _ => format!("{lead} Either another PostgreSQL is answering on port {port}, or this server's pg_hba.conf asks for a password: stop the other server, or set the method of its local lines back to trust."),
    }
}

/// What EnvKit names a new database: letters, digits and `_`, not starting with a digit, at most
/// 63 characters, valid unquoted in both engines. One that is there already can have any name:
/// [`names::check`].
pub fn validate_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.as_bytes()[0].is_ascii_digit();
    if ok {
        Ok(())
    } else {
        Err(format!("invalid database name {name:?}: use letters, digits and _ (not starting with a digit)"))
    }
}

/// A new database's name made from a site name so that [`validate_name`] takes it:
/// `my-app` → `my_app`, `2048` → `db_2048` (a site name may have `-` and lead with a digit).
pub fn name_for_site(site: &str) -> String {
    let mut out = String::new();
    for c in site.trim().to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let mut out = out.trim_end_matches('_').to_string();
    if out.is_empty() {
        out = "app".into();
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert_str(0, "db_");
    }
    out.chars().take(63).collect::<String>().trim_end_matches('_').to_string()
}

/// System databases that are never listed.
pub(crate) fn is_system(engine: &str, name: &str) -> bool {
    match engine {
        "mariadb" => matches!(name, "mysql" | "information_schema" | "performance_schema" | "sys"),
        "postgres" => matches!(name, "postgres" | "template0" | "template1"),
        _ => false,
    }
}

/// One of the engine's command-line tools (`client`, `dump`): the distro's on Linux, the one
/// next to the installed server on macOS and Windows.
pub(crate) fn tool(data: &DataDir, engine: &str, which: &str) -> Result<PathBuf, String> {
    tool_for(data, engine, which, None)
}

/// [`tool`] for the server on these ports: an extra MySQL/MariaDB version's own programs first
/// (MariaDB's client can't log in to every MySQL, and a 5.7 dump comes from 5.7's mysqldump).
pub(crate) fn tool_on(data: &DataDir, ports: &Ports, engine: &str, which: &str) -> Result<PathBuf, String> {
    match mysql_on(ports.mysql) {
        MysqlOn::Extra(v) if engine == "mariadb" => tool_for(data, engine, which, Some(&v)),
        _ => tool(data, engine, which),
    }
}

fn tool_for(data: &DataDir, engine: &str, which: &str, version: Option<&str>) -> Result<PathBuf, String> {
    let names: &[&str] = match (engine, which) {
        ("mariadb", "client") => &["mariadb", "mysql"],
        ("mariadb", _) => &["mariadb-dump", "mysqldump"],
        ("postgres", "client") => &["psql"],
        ("postgres", _) => &["pg_dump"],
        _ => return Err(format!("unknown database engine {engine:?}")),
    };
    let mut cands: Vec<String> = vec![];
    for n in names {
        match engine {
            "mariadb" if cfg!(any(windows, target_os = "macos")) => {
                let exe = format!("{n}{}", std::env::consts::EXE_SUFFIX);
                cands.push(format!("{{active:mysql}}/*/bin/{exe}"));
                cands.push(format!("{{active:mysql}}/bin/{exe}"));
            }
            _ if cfg!(any(windows, target_os = "macos")) => {
                let exe = format!("{n}{}", std::env::consts::EXE_SUFFIX);
                cands.push(format!("{{active:postgres}}/bin/{exe}"));
                cands.push(format!("{{active:postgres}}/*/bin/{exe}"));
            }
            _ => cands.extend(linux_candidates(engine, n)),
        }
    }
    let own = version.and_then(|v| crate::settings::manifest::resolve_candidates_for(&cands, data, v));
    own.or_else(|| crate::settings::manifest::resolve_candidates(&cands, data)).ok_or_else(|| missing_tool_message(engine, which, cfg!(any(windows, target_os = "macos"))))
}

/// Linux: the distro's tool in /usr/bin (or PostgreSQL's versioned folder), then the bare name
/// found on PATH, the way the server manifest finds `mariadbd` (a server outside /usr, e.g.
/// /usr/local or a Nix profile, has its client there too).
fn linux_candidates(engine: &str, name: &str) -> Vec<String> {
    let mut c = vec![];
    if engine == "postgres" {
        c.push(format!("/usr/lib/postgresql/*/bin/{name}"));
    }
    c.push(format!("/usr/bin/{name}"));
    c.push(name.to_string());
    c
}

/// The error when no tool is found. On Linux the client comes from the distro, not from
/// EnvKit, so say which package to install.
fn missing_tool_message(engine: &str, which: &str, bundled: bool) -> String {
    let base = format!("no {engine} {which} tool found");
    if bundled {
        return base;
    }
    let pkg = match engine {
        "mariadb" => "mariadb-client",
        _ => "postgresql-client",
    };
    format!("{base}: install your distribution's {pkg} package (it provides the {} command)", if engine == "mariadb" { "mariadb / mysql" } else { "psql / pg_dump" })
}

/// Whether the server of `engine` refuses connections: nothing listens any more. One that is only
/// slow, or can't be asked, is not.
pub(crate) fn server_gone(data: &DataDir, ports: &Ports, engine: &str) -> bool {
    use std::io::ErrorKind::ConnectionRefused;
    let port = if engine == "mariadb" { ports.mysql } else { ports.postgres };
    #[cfg(unix)]
    {
        let socket = if engine == "mariadb" { mysql_socket(data, &mysql_on(port)) } else { Some(data.run().join(format!(".s.PGSQL.{port}"))) };
        if socket.is_some_and(|s| std::os::unix::net::UnixStream::connect(s).is_ok()) {
            return false;
        }
    }
    #[cfg(not(unix))]
    let _ = data;
    // (Windows asks a closed port three times, for about two seconds, before it says so.)
    let to = (std::net::Ipv4Addr::LOCALHOST, port).into();
    std::net::TcpStream::connect_timeout(&to, std::time::Duration::from_secs(4)).is_err_and(|e| e.kind() == ConnectionRefused)
}

/// The port of the EnvKit MySQL/MariaDB server whose unix socket `path` is.
pub(crate) fn port_of_socket(data: &DataDir, cfg: &crate::settings::config::Config, path: &str) -> Option<u16> {
    let real = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let is = |on: MysqlOn| mysql_socket(data, &on).is_some_and(|s| real(&s) == real(std::path::Path::new(path)));
    if is(MysqlOn::Main) {
        return Some(cfg.ports.mysql);
    }
    cfg.mysql_instances.iter().find(|(v, _)| is(MysqlOn::Extra((*v).clone()))).map(|(_, i)| i.port)
}

/// How the engine's own account reaches the running server: the unix socket the daemon
/// started that one with, or TCP on Windows (no socket there; install-db made root reachable, and
/// initdb trusts local logins).
pub(crate) fn conn_args(data: &DataDir, ports: &Ports, engine: &str, database: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    if engine == "mariadb" {
        a.extend(["--no-defaults".into(), "-u".into(), "root".into()]);
        match mysql_socket(data, &mysql_on(ports.mysql)).filter(|_| !cfg!(windows)) {
            Some(socket) => a.push(format!("--socket={}", socket.display())),
            None => a.extend(["--protocol=TCP".into(), "-h".into(), "127.0.0.1".into(), "-P".into(), ports.mysql.to_string()]),
        }
        a.extend(database.map(names::mysql_client_arg));
    } else {
        let host = if cfg!(windows) { "127.0.0.1".to_string() } else { data.run().to_string_lossy().into_owned() };
        a.extend(["-U".into(), "postgres".into(), "-h".into(), host, "-p".into(), ports.postgres.to_string(), "-w".into()]);
        a.extend(["-d".into(), database.map_or("postgres".to_string(), names::pg_uri)]);
    }
    a
}

/// Runs a statement (or a script of several) as the engine's own account, in `database`
/// (None: `postgres`, or none for MySQL). Rows come back tab-separated, one per line.
pub(crate) fn sql(data: &DataDir, ports: &Ports, engine: &str, database: Option<&str>, statement: &str) -> Result<String, String> {
    run_sql(data, ports, engine, database, statement, false)
}

/// [`sql`] for a statement that carries a password in clear (MySQL's `CREATE USER … IDENTIFIED
/// BY`, `ALTER USER`): the client reads it from stdin, so it never shows on a command line,
/// which every local process can read (Task Manager, `ps`, `/proc/<pid>/cmdline`).
pub(crate) fn sql_secret(data: &DataDir, ports: &Ports, engine: &str, database: Option<&str>, statement: &str) -> Result<String, String> {
    run_sql(data, ports, engine, database, statement, true)
}

/// The client's own arguments after the connection ones. `on_stdin`: the statement is not
/// among them (MySQL/MariaDB reads its standard input as the script).
fn statement_args(engine: &str, statement: &str, on_stdin: bool) -> Vec<String> {
    let mut a: Vec<String> = match engine {
        "mariadb" => vec!["--default-character-set=utf8mb4".into(), "-N".into(), "-B".into(), "--raw".into()],
        _ => vec!["-X".into(), "-q".into(), "-A".into(), "-t".into(), "-F".into(), "\t".into(), "-v".into(), "ON_ERROR_STOP=1".into()],
    };
    match (engine, on_stdin) {
        ("mariadb", true) => {}
        ("mariadb", false) => a.extend(["-e".to_string(), statement.to_string()]),
        // psql runs a `-c` string as one transaction; a script on stdin would not. Its
        // statements carry a SCRAM verifier, never the password itself.
        _ => a.extend(["-c".to_string(), statement.to_string()]),
    }
    a
}

/// Why a database's own client program (mariadb, psql, mysqldump, pg_dump) could not be started:
/// EnvKit talks to the server through it, so this is no answer from the server.
pub(crate) fn client_not_started(client: &std::path::Path, e: &std::io::Error) -> String {
    crate::base::process::spawn_refusal(client, e).unwrap_or_else(|| e.to_string())
}

fn run_sql(data: &DataDir, ports: &Ports, engine: &str, database: Option<&str>, statement: &str, secret: bool) -> Result<String, String> {
    use std::io::Write;
    // (On a command line Windows' code page would change what isn't ASCII.)
    let on_stdin = engine == "mariadb" && (secret || !statement.is_ascii());
    let client = tool_on(data, ports, engine, "client")?;
    let not_started = |e: std::io::Error| client_not_started(&client, &e);
    let mut cmd = crate::base::process::std_command(&client);
    cmd.args(conn_args(data, ports, engine, database));
    root_env(&mut cmd, engine, ports);
    cmd.args(statement_args(engine, statement, on_stdin));
    cmd.env_remove("PGPASSWORD").env("PGCLIENTENCODING", "UTF8");
    let out = if on_stdin {
        let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(not_started)?;
        // Written and closed before the output is read: the script is a few lines, far below
        // a pipe's buffer, so the client can't block on it. A client that died early (no
        // server) gives a broken pipe here; its own error, read below, says why.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(statement.as_bytes()).and_then(|()| stdin.write_all(b"\n"));
        }
        child.wait_with_output().map_err(|e| e.to_string())?
    } else {
        cmd.output().map_err(not_started)?
    };
    if !out.status.success() {
        return Err(client_error(data, ports, engine, &String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// MariaDB/MySQL ER_DB_CREATE_EXISTS: `ERROR 1007 (HY000) at line 1: Can't create database 'x'; database exists`.
fn is_mysql_db_exists(err: &str) -> bool {
    err.contains("ERROR 1007 ")
}

/// The statement that counts the tables `name` holds, system schemas left out. Postgres runs it
/// inside `name` (see [`table_count`]); MariaDB asks information_schema for that schema.
fn table_count_sql(engine: &str, name: &str) -> String {
    match engine {
        "mariadb" => format!("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = {}", names::text(name)),
        _ => "SELECT count(*) FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema')".to_string(),
    }
}

/// How many tables the database `name` holds.
pub fn table_count(data: &DataDir, ports: &Ports, engine: &str, name: &str) -> Result<u64, String> {
    validate_name(name)?;
    let database = (engine != "mariadb").then_some(name);
    let out = sql(data, ports, engine, database, &table_count_sql(engine, name))?;
    out.lines().map(str::trim).find(|l| !l.is_empty()).and_then(|l| l.parse().ok()).ok_or_else(|| format!("unexpected table count {:?}", out.trim()))
}

/// What a new project says when the database its name maps to is already there with tables
/// (kept out of error telemetry, error_report::rust_benign): migrate would stop on the first
/// table it makes, after the whole download and build
/// (`relation "users" already exists (SQLSTATE 42P07)`).
pub fn db_has_tables_message(engine: &str, name: &str, tables: u64) -> String {
    let label = if engine == "mariadb" { "MariaDB" } else { "PostgreSQL" };
    let what = if tables == 1 { "1 table".to_string() } else { format!("{tables} tables") };
    format!("The database \"{name}\" already exists on {label} with {what} from another app. Drop it under Databases, or pick another project name, then try again.")
}

/// What creating a database whose name is taken says (kept out of error telemetry,
/// error_report::rust_benign).
pub fn db_exists_message(name: &str) -> String {
    format!("A database named \"{name}\" already exists.")
}

pub fn run(data: &DataDir, ports: &Ports, engine: &str, action: &str, name: Option<&str>) -> Result<Value, String> {
    let need = || name.ok_or_else(|| format!("{action} needs a database name"));
    match action {
        "list" => {
            let names: Vec<String> = every_database(data, ports, engine)?.into_iter().filter(|n| !is_system(engine, n)).collect();
            Ok(json!(names))
        }
        "create" => {
            let n = need()?;
            names::check(engine, n)?;
            let ident = names::ident(engine, n);
            let q = match engine {
                "mariadb" => format!("CREATE DATABASE {ident} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
                _ => format!("CREATE DATABASE {ident} ENCODING 'UTF8'"),
            };
            if let Err(e) = sql(data, ports, engine, None, &q) {
                // An existing name is the user's choice, not a failure: a calm message (as
                // db.createUser's "A user named … already exists."), never a raw client error.
                // MariaDB's code is stable; psql's text is localized (lc_messages), so Postgres
                // is checked by listing.
                let exists = match engine {
                    "mariadb" => is_mysql_db_exists(&e),
                    _ if e.contains("42P04") => true,
                    _ => crate::databases::db_snapshots::database_exists(data, ports, engine, n).unwrap_or(false),
                };
                return Err(if exists { db_exists_message(n) } else { e });
            }
            Ok(json!({ "ok": true, "name": n }))
        }
        "drop" => {
            let n = need()?;
            names::check(engine, n)?;
            // (`MySQL` is `mysql` on Windows and macOS.)
            if du::is_system_database(engine, n) {
                return Err(system_drop_refusal(n));
            }
            drop_database(data, ports, engine, n)?;
            Ok(json!({ "ok": true, "name": n }))
        }
        other => Err(format!("unknown database action {other:?}")),
    }
}

pub(crate) fn system_drop_refusal(name: &str) -> String {
    format!("{name} is a system database and is never dropped")
}

/// Drop asks for the database to be gone, so one that is already gone is done, not a failure:
/// a second click, or a list older than a drop made elsewhere, answered "ERROR 1008 … Can't
/// drop database 'x'; database doesn't exist".
fn drop_statement(engine: &str, n: &str) -> String {
    format!("DROP DATABASE IF EXISTS {}", names::ident(engine, n))
}

/// MariaDB/MySQL ER_DB_DROP_RMDIR: the tables are gone, the database's folder could not be
/// removed. The code is the same in every language, the rest of the line is not.
fn is_drop_folder_left(err: &str) -> bool {
    err.contains("ERROR 1010 ")
}

/// Drops `n`. MySQL/MariaDB removes the files it knows and then the folder, and answers ERROR
/// 1010 when something is still in it. On Windows
/// that can be a table's file another program still has open for a moment, so the drop is tried
/// again; for files that stay, the user is told which and where. EnvKit
/// never deletes them: they can be the only copy of something.
fn drop_database(data: &DataDir, ports: &Ports, engine: &str, n: &str) -> Result<(), String> {
    let q = drop_statement(engine, n);
    let mut last = match sql(data, ports, engine, None, &q) {
        Err(e) if engine == "mariadb" && is_drop_folder_left(&e) => e,
        r => return r.map(|_| ()),
    };
    for wait in [300, 1000] {
        std::thread::sleep(std::time::Duration::from_millis(wait));
        match sql(data, ports, engine, None, &q) {
            Err(e) if is_drop_folder_left(&e) => last = e,
            r => return r.map(|_| ()),
        }
    }
    // Asked of the server: the data folder can be moved.
    let folder = sql(data, ports, engine, None, "SELECT @@datadir").ok().map(|d| PathBuf::from(d.trim()).join(n));
    Err(folder.and_then(|f| drop_folder_left_message(n, &f)).unwrap_or(last))
}

/// What a drop says when `folder` still holds files the server doesn't own (kept out of error
/// telemetry, error_report::rust_benign). None when it can't be read or is empty: then the
/// server's own error is all there is to say.
pub(crate) fn drop_folder_left_message(name: &str, folder: &std::path::Path) -> Option<String> {
    const SHOWN: usize = 5;
    let mut files: Vec<String> = std::fs::read_dir(folder).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    if files.is_empty() {
        return None;
    }
    files.sort();
    let more = files.len().saturating_sub(SHOWN);
    files.truncate(SHOWN);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    // `@@datadir` uses the server's slashes; one kind reads better and pastes into Explorer.
    let folder = folder.display().to_string();
    let folder = if cfg!(windows) { folder.replace('/', "\\") } else { folder };
    Some(format!(
        "The database \"{name}\" could not be removed completely: its folder still has files the database server did not remove ({}{more}). Move or delete what is left in {folder}, then drop the database again.",
        files.join(", ")
    ))
}

// ---- Users (Databases → Users), db_users.rs holds the rules and the SQL ----

/// Every database by its exact name (which can have spaces at its ends, or a line break), the
/// system ones too.
pub(crate) fn every_database(data: &DataDir, ports: &Ports, engine: &str) -> Result<Vec<String>, String> {
    databases_where(data, ports, engine, "")
}

/// [`every_database`] but PostgreSQL's templates: those a user can have rights on.
fn all_databases(data: &DataDir, ports: &Ports, engine: &str) -> Result<Vec<String>, String> {
    databases_where(data, ports, engine, "WHERE NOT datistemplate")
}

fn databases_where(data: &DataDir, ports: &Ports, engine: &str, only: &str) -> Result<Vec<String>, String> {
    if engine == "mariadb" {
        return Ok(mysql_schemas(data, ports)?.1.into_iter().map(|s| s.name).collect());
    }
    let q = format!("SELECT encode(textsend(datname::text), 'hex') FROM pg_database {only} ORDER BY datname");
    Ok(sql(data, ports, engine, None, &q)?.lines().filter(|l| !l.trim().is_empty()).map(names::from_hex).collect())
}

/// A MySQL/MariaDB database, with what a new one of its name would not have.
pub(crate) struct Schema {
    pub name: String,
    pub character_set: String,
    pub collation: String,
}

/// Whether names that differ only by case are one database on this server, and its databases.
pub(crate) fn mysql_schemas(data: &DataDir, ports: &Ports) -> Result<(bool, Vec<Schema>), String> {
    let q = "SELECT @@lower_case_table_names; SELECT HEX(CONVERT(SCHEMA_NAME USING utf8mb4)), DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME;";
    let out = sql(data, ports, "mariadb", None, q)?;
    let mut lines = out.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty());
    let one_case = lines.next().is_some_and(|l| l != "0");
    let schemas = lines.filter_map(|l| {
        let mut f = l.split('\t');
        Some(Schema { name: names::from_hex(f.next()?), character_set: f.next()?.into(), collation: f.next()?.into() })
    });
    Ok((one_case, schemas.collect()))
}

fn mysql_read(data: &DataDir, ports: &Ports) -> Result<(Vec<du::User>, Vec<du::MysqlDbRow>), String> {
    let out = match sql(data, ports, "mariadb", None, &du::mysql_read_sql()) {
        Ok(out) => out,
        Err(e) if du::mysql_user_view_broken(&e) => {
            sql(data, ports, "mariadb", None, &du::mysql_read_sql_global_priv()).map_err(|_| du::mysql_user_view_message(&e))?
        }
        Err(e) => return Err(e),
    };
    let rows = du::parse_mysql_rows(&out);
    Ok((du::group_mysql_users(&out, &rows), rows))
}

fn pg_users(data: &DataDir, ports: &Ports) -> Result<Vec<du::User>, String> {
    Ok(du::parse_pg_users(&sql(data, ports, "postgres", None, du::PG_READ_USERS)?))
}

fn pg_schemas(data: &DataDir, ports: &Ports, database: &str) -> Result<Vec<String>, String> {
    Ok(sql(data, ports, "postgres", Some(database), du::PG_SCHEMAS)?.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// The user list of one engine (Electron's listDbUsersFor).
pub fn users(data: &DataDir, ports: &Ports, engine: &str) -> Result<Value, String> {
    if engine == "mariadb" {
        let (users, _) = mysql_read(data, ports)?;
        return Ok(json!({ "users": users.iter().map(du::User::to_value).collect::<Vec<_>>() }));
    }
    let users = pg_users(data, ports)?;
    let trust = sql(data, ports, engine, None, du::PG_TRUSTS_LOGINS).map(|o| o.contains("trust")).unwrap_or(false);
    let mut v = json!({ "users": users.iter().map(du::User::to_value).collect::<Vec<_>>() });
    if trust {
        v["passwordsNotChecked"] = json!(true);
    }
    Ok(v)
}

fn new_name(engine: &str, name: Option<&str>) -> Result<String, String> {
    let name = name.filter(|n| du::valid_user_name(n)).ok_or("Invalid user name: use letters, digits, _ . - (max 32 characters), starting with a letter, digit or _.")?;
    if du::is_protected(engine, name) {
        return Err(format!("\"{name}\" is a system account, so EnvKit won't create, change or delete it."));
    }
    Ok(name.to_string())
}

fn password_of(v: Option<&Value>) -> Result<String, String> {
    v.and_then(Value::as_str).filter(|p| du::valid_password(p)).map(str::to_string).ok_or_else(|| "Enter a password of up to 128 characters, without line breaks or control characters.".to_string())
}

pub fn create_user(data: &DataDir, ports: &Ports, engine: &str, input: &Value) -> Result<Value, String> {
    let name = new_name(engine, input.get("name").and_then(Value::as_str))?;
    let password = password_of(input.get("password"))?;
    let databases = all_databases(data, ports, engine)?;
    if engine == "mariadb" {
        let hosts: Vec<String> = match input.get("hosts").and_then(Value::as_array).filter(|h| !h.is_empty()) {
            Some(h) => h.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect(),
            None => du::LOCAL_MYSQL_HOSTS.iter().map(|s| s.to_string()).collect(),
        };
        let mut uniq: Vec<String> = vec![];
        for h in hosts {
            if !du::valid_mysql_host(&h) {
                return Err(format!("Invalid host \"{h}\": use a host name, an IP address or a pattern like 192.168.1.%."));
            }
            if !uniq.contains(&h) {
                uniq.push(h);
            }
        }
        let grants = du::checked_grants(engine, input.get("grants").unwrap_or(&Value::Null), &[], |db| databases.iter().any(|d| d.eq_ignore_ascii_case(db)))?;
        if mysql_read(data, ports)?.0.iter().any(|u| u.name == name) {
            return Err(format!("A user named \"{name}\" already exists."));
        }
        let escaped = du::mysql_string(&password);
        let secrets = [password.as_str(), &escaped[1..escaped.len() - 1]];
        if let Err(e) = sql_secret(data, ports, engine, None, &du::mysql_create_user_sql(&name, &password, &uniq, &grants)) {
            // The name was free a moment ago, so whatever got created is ours: no half-made user.
            let _ = sql(data, ports, engine, None, &du::mysql_drop_user_sql(&name, &uniq));
            return Err(du::scrub(&e, &secrets));
        }
        return users(data, ports, engine);
    }
    let grants = du::checked_grants(engine, input.get("grants").unwrap_or(&Value::Null), &[], |db| databases.iter().any(|d| d == db))?;
    if pg_users(data, ports)?.iter().any(|u| u.name == name) {
        return Err(format!("A user or role named \"{name}\" already exists."));
    }
    let verifier = du::pg_scram_verifier(&password, &du::random_salt());
    sql(data, ports, engine, None, &format!("CREATE ROLE {} LOGIN PASSWORD {};", du::pg_ident(&name), du::pg_string(&verifier))).map_err(|e| du::scrub(&e, &[&password, &verifier]))?;
    if let Err(e) = pg_apply_grants(data, ports, &name, &[], &grants) {
        let _ = pg_drop_role(data, ports, &name);
        return Err(e);
    }
    users(data, ports, engine)
}

fn pg_apply_grants(data: &DataDir, ports: &Ports, role: &str, current: &[du::Grant], desired: &[du::Grant]) -> Result<(), String> {
    for g in current {
        if desired.iter().any(|d| d.database == g.database) {
            continue;
        }
        if g.access == "custom" {
            return Err(format!("\"{role}\" has rights on \"{}\" that EnvKit didn't set (it may own it), so remove them from a database client.", g.database));
        }
        let schemas = pg_schemas(data, ports, &g.database)?;
        sql(data, ports, "postgres", Some(&g.database), &du::pg_revoke_sql(role, &g.database, &schemas))?;
    }
    for g in desired.iter().filter(|g| g.access != "custom") {
        let before = current.iter().find(|c| c.database == g.database);
        if before.is_some_and(|b| b.access == g.access) {
            continue;
        }
        let schemas = pg_schemas(data, ports, &g.database)?;
        if before.is_some() {
            sql(data, ports, "postgres", Some(&g.database), &du::pg_revoke_sql(role, &g.database, &schemas))?;
        }
        sql(data, ports, "postgres", Some(&g.database), &du::pg_grant_sql(role, &g.database, &schemas, &g.access))?;
    }
    Ok(())
}

fn pg_drop_role(data: &DataDir, ports: &Ports, role: &str) -> Result<(), String> {
    for db in all_databases(data, ports, "postgres")? {
        sql(data, ports, "postgres", Some(&db), &du::pg_disown_sql(role))?;
    }
    sql(data, ports, "postgres", None, &format!("DROP ROLE IF EXISTS {};", du::pg_ident(role)))?;
    Ok(())
}

/// A user this feature may change: an existing, unprotected one.
fn managed(engine: &str, users: &[du::User], name: &str) -> Result<du::User, String> {
    if du::is_protected(engine, name) {
        return Err(format!("\"{name}\" is a system account, so EnvKit won't create, change or delete it."));
    }
    let u = users.iter().find(|u| u.name == name).ok_or_else(|| format!("There is no user named \"{name}\" on this server."))?;
    if u.protected {
        return Err(if engine == "mariadb" { format!("\"{name}\" is a role, so EnvKit won't change or delete it.") } else { format!("\"{name}\" is a superuser or a group role, so EnvKit won't change or delete it.") });
    }
    Ok(u.clone())
}

pub fn update_user(data: &DataDir, ports: &Ports, engine: &str, name: &str, patch: &Value) -> Result<Value, String> {
    let password = patch.get("password").map(|p| password_of(Some(p))).transpose()?;
    let databases = all_databases(data, ports, engine)?;
    if engine == "mariadb" {
        let (all, rows) = mysql_read(data, ports)?;
        let user = managed(engine, &all, name)?;
        let mut statements: Vec<String> = vec![];
        let mut secrets: Vec<String> = vec![];
        if let Some(p) = &password {
            let escaped = du::mysql_string(p);
            secrets.push(p.clone());
            secrets.push(escaped[1..escaped.len() - 1].to_string());
            statements.extend(user.hosts.iter().map(|h| format!("ALTER USER {} IDENTIFIED BY {};", du::mysql_account(name, h), du::mysql_string(p))));
        }
        if let Some(g) = patch.get("grants") {
            let grants = du::checked_grants(engine, g, &user.grants, |db| databases.iter().any(|d| d.eq_ignore_ascii_case(db)))?;
            for host in &user.hosts {
                let current: Vec<&du::MysqlDbRow> = rows.iter().filter(|r| r.user == name && &r.host == host).collect();
                statements.extend(du::mysql_access_statements(name, host, &current, &grants));
            }
        }
        if !statements.is_empty() {
            let script = std::iter::once(du::MYSQL_SCRIPT_HEADER.to_string()).chain(statements).collect::<Vec<_>>().join("\n");
            let s: Vec<&str> = secrets.iter().map(String::as_str).collect();
            sql_secret(data, ports, engine, None, &script).map_err(|e| du::scrub(&e, &s))?;
        }
        return users(data, ports, engine);
    }
    let user = managed(engine, &pg_users(data, ports)?, name)?;
    // Before the password: a refused list changes nothing.
    let grants = patch.get("grants").map(|g| du::checked_grants(engine, g, &user.grants, |db| databases.iter().any(|d| d == db))).transpose()?;
    if let Some(p) = &password {
        let verifier = du::pg_scram_verifier(p, &du::random_salt());
        sql(data, ports, engine, None, &format!("ALTER ROLE {} PASSWORD {};", du::pg_ident(name), du::pg_string(&verifier))).map_err(|e| du::scrub(&e, &[p, &verifier]))?;
    }
    if let Some(grants) = grants {
        pg_apply_grants(data, ports, name, &user.grants, &grants)?;
    }
    users(data, ports, engine)
}

pub fn delete_user(data: &DataDir, ports: &Ports, engine: &str, name: &str) -> Result<Value, String> {
    if engine == "mariadb" {
        let user = managed(engine, &mysql_read(data, ports)?.0, name)?;
        sql(data, ports, engine, None, &format!("{}\n{}", du::MYSQL_SCRIPT_HEADER, du::mysql_drop_user_sql(name, &user.hosts)))?;
    } else {
        managed(engine, &pg_users(data, ports)?, name)?;
        pg_drop_role(data, ports, name)?;
    }
    users(data, ports, engine)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_new_project_on_a_database_with_tables_says_what_to_do() {
        let m = super::db_has_tables_message("postgres", "shop", 9);
        assert_eq!(m, "The database \"shop\" already exists on PostgreSQL with 9 tables from another app. Drop it under Databases, or pick another project name, then try again.");
        assert!(super::db_has_tables_message("mariadb", "shop", 1).contains("on MariaDB with 1 table from"));
        assert!(super::table_count_sql("mariadb", "shop").contains("table_schema = _utf8mb4 0x73686f70"));
        assert!(super::table_count_sql("postgres", "shop").contains("NOT IN ('pg_catalog', 'information_schema')"));
    }

    #[test]
    fn a_client_built_for_a_newer_macos_is_named_and_the_update_offered() {
        // A real message (Databases → Users), the home folder shortened.
        let e = "dyld[46803]: Symbol not found: _vidattr$NCURSES60
  Referenced from: <A97B423F-9E8D-326E-A1A4-6CC73C7BE340> ~/Library/Application Support/envkit/services/mysql/11.8.9/bin/mariadb (built for macOS 26.0 which is newer than running OS)
  Expected in:     <8A5F0C2B-7B6D-3C3E-9F43-A1E4D3B0A1C2> /usr/lib/libncurses.5.4.dylib";
        assert!(super::built_for_newer_macos(e));
        assert!(super::built_for_newer_macos("dyld[1]: Library not loaded: x (built for macOS 26.0 which is newer than running OS)"));
        assert!(!super::built_for_newer_macos("ERROR 2002 (HY000): Can't connect to local MySQL server through socket '/tmp/x.sock' (61)"));
        assert!(!super::built_for_newer_macos("dyld[2]: Library not loaded: /opt/homebrew/opt/zstd/lib/libzstd.1.dylib"), "a missing library is another problem");
        let m = super::newer_macos_message(Some("11.8.9"), Some("11.8.10"));
        assert!(m.starts_with("The MySQL / MariaDB 11.8.9 installed on this Mac was built for a newer macOS"), "{m}");
        assert!(m.contains("Update it to 11.8.10 in Services → MySQL / MariaDB"), "{m}");
        assert!(super::newer_macos_message(None, None).contains("Install a newer version"));
    }

    #[test]
    fn a_running_mysql_whose_socket_refuses_says_what_envkit_saw() {
        // A real message (but the home folder).
        let e = "ERROR 2002 (HY000): Can't connect to local MySQL server through socket '/Users/u/Library/Application Support/envkit/run/mysqld.sock' (61)";
        assert!(super::socket_refused(e));
        assert!(!super::socket_refused("ERROR 2002 (HY000): Can't connect to server on '127.0.0.1' (10061)"), "TCP on Windows: not this case");
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let ports = Ports { mysql: free_port(), ..Ports::default() };
        let shown = super::client_error(&data, &ports, "mariadb", e);
        assert!(shown.starts_with(e), "{shown}");
        assert!(shown.ends_with(&format!("\n[diag] socketFile=missing; tcp{}=refused", ports.mysql)), "{shown}");
        assert!(shown.contains("Restart it (Services → MySQL)"), "{shown}");
        assert!(super::socket_refused_note(true, true, 3306).ends_with("[diag] socketFile=exists; tcp3306=answers"));
    }

    /// A loopback port nothing listens on (bound, then let go).
    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_drop_that_leaves_files_names_them_and_their_folder() {
        // Two real messages.
        for e in [
            "ERROR 1010 (HY000) at line 1: Error dropping database (can't rmdir '.\\shop_db', errno: 41 \"Directory not empty\")",
            "ERROR 1010 (HY000) at line 1: Error dropping database (can't rmdir '.\\blog_db', errno: 41 \"Directory not empty\")",
        ] {
            assert!(super::is_drop_folder_left(e), "{e}");
        }
        assert!(!super::is_drop_folder_left("ERROR 1008 (HY000) at line 1: Can't drop database 'x'; database doesn't exist"));

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("shop_db");
        assert_eq!(super::drop_folder_left_message("shop_db", &dir), None, "no folder to look in");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(super::drop_folder_left_message("shop_db", &dir), None, "nothing left to name");
        std::fs::write(dir.join("orders.ibd"), "x").unwrap();
        let one = super::drop_folder_left_message("shop_db", &dir).unwrap();
        assert!(one.contains("(orders.ibd)") && one.contains(&format!("in {}, then", dir.display())), "{one}");
        for i in 0..6 {
            std::fs::write(dir.join(format!("a{i}.ibd")), "x").unwrap();
        }
        let many = super::drop_folder_left_message("shop_db", &dir).unwrap();
        assert!(many.contains("(a0.ibd, a1.ibd, a2.ibd, a3.ibd, a4.ibd and 2 more)"), "{many}");
    }

    #[test]
    fn dropping_a_database_that_is_already_gone_is_not_an_error() {
        assert_eq!(super::drop_statement("mariadb", "shop_base"), "DROP DATABASE IF EXISTS `shop_base`");
        assert_eq!(super::drop_statement("postgres", "shop"), "DROP DATABASE IF EXISTS \"shop\"");
    }

    use super::*;

    #[test]
    fn an_extra_version_has_its_own_socket_and_an_unknown_port_has_none() {
        let d = DataDir::new("/data");
        assert_eq!(mysql_socket(&d, &MysqlOn::Main), Some(d.run().join("mysqld.sock")));
        assert_eq!(mysql_socket(&d, &MysqlOn::Extra("5.7.44".into())), Some(d.run().join("mysqld-5.7.44.sock")));
        assert_eq!(mysql_socket(&d, &MysqlOn::Unknown), None, "over TCP on its port, never the main server's socket");
        assert_eq!(placed(Some(&(Box::new(|_| None) as ServerSource)), 3307), MysqlOn::Unknown, "nobody can say");
    }

    // "Error occurred in handler for 'envkit:db:list': Error: no mariadb client tool found"
    #[test]
    fn linux_client_lookup_falls_back_to_path() {
        assert_eq!(linux_candidates("mariadb", "mariadb"), vec!["/usr/bin/mariadb".to_string(), "mariadb".to_string()]);
        assert_eq!(
            linux_candidates("postgres", "psql"),
            vec!["/usr/lib/postgresql/*/bin/psql".to_string(), "/usr/bin/psql".to_string(), "psql".to_string()]
        );
    }

    #[test]
    fn missing_linux_client_names_the_package() {
        let reported = "Error occurred in handler for 'envkit:db:list': Error: no mariadb client tool found";
        let linux = missing_tool_message("mariadb", "client", false);
        assert!(linux.starts_with(reported.rsplit("Error: ").next().unwrap()));
        assert!(linux.contains("mariadb-client package"), "{linux}");
        assert!(missing_tool_message("postgres", "dump", false).contains("postgresql-client package"));
        assert_eq!(missing_tool_message("mariadb", "client", true), "no mariadb client tool found");
    }

    #[test]
    fn a_refused_loopback_login_says_how_to_let_root_in() {
        // MySQL's wording, and MariaDB 12.3.3's (a server with root@localhost only and
        // skip-name-resolve).
        // Without a run folder no note can be left for the next start: the steps.
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let ports = Ports::default();
        for e in [
            "ERROR 1130 (HY000): Host '127.0.0.1' is not allowed to connect to this MySQL server",
            "ERROR 2002 (HY000): Received error packet before completion of TLS handshake. The authenticity of the following error cannot be verified: 1130 - Host '127.0.0.1' is not allowed to connect to this MariaDB server",
        ] {
            let m = client_error(&data, &ports, "mariadb", e);
            assert!(m.starts_with("MySQL refused EnvKit's root login from 127.0.0.1") && m.contains("Open my.ini") && m.contains("skip-name-resolve") && m.ends_with(e), "{m}");
        }
        // While the next start can add the account (mysql_root_tcp_e2e.rs has the whole way).
        let e = "ERROR 1130 (HY000): Host '127.0.0.1' is not allowed to connect to this MySQL server";
        let m = loopback_repair_message(e);
        assert!(m.contains("Restart MySQL in Services") && m.ends_with(e), "{m}");
        // Another host, or another error, is passed through.
        let other = "ERROR 1130 (HY000): Host '192.168.1.5' is not allowed to connect to this MySQL server";
        assert_eq!(client_error(&data, &ports, "mariadb", other), other);
        assert_eq!(client_error(&data, &ports, "mariadb", "ERROR 1045 (28000): Access denied"), "ERROR 1045 (28000): Access denied");
    }

    #[test]
    fn the_mariadb_clients_statement_echo_is_not_the_error() {
        // The Users page showed the SELECT first.
        let raw = "WARNING: option --ssl-verify-server-cert is disabled, because of an insecure passwordless login.
--------------
SELECT 'u', User, Host, Select_priv FROM mysql.user ORDER BY User, Host
--------------

ERROR 1356 (HY000) at line 1: View 'mysql.user' references invalid table(s)
";
        assert_eq!(strip_client_noise(raw), "ERROR 1356 (HY000) at line 1: View 'mysql.user' references invalid table(s)");
        let ports = Ports::default();
        assert_eq!(client_error(&DataDir::new("/d"), &ports, "mariadb", raw), "ERROR 1356 (HY000) at line 1: View 'mysql.user' references invalid table(s)");
        assert_eq!(strip_client_noise("ERROR 1045 (28000): Access denied"), "ERROR 1045 (28000): Access denied");
        assert_eq!(strip_client_noise("a
--------------
b"), "a
--------------
b", "an unpaired marker is kept");
    }

    #[test]
    fn a_statement_with_a_password_never_goes_on_the_command_line() {
        let script = crate::databases::db_users::mysql_create_user_sql("app", "s3cret pass", &["localhost".to_string()], &[]);
        assert!(script.contains("s3cret pass"));
        // on stdin: the client's arguments carry neither the script nor `-e`
        let args = statement_args("mariadb", &script, true);
        assert_eq!(args, ["--default-character-set=utf8mb4", "-N", "-B", "--raw"]);
        assert!(!args.iter().any(|a| a.contains("s3cret")));
        // an ordinary statement goes as before
        assert_eq!(statement_args("mariadb", "SHOW DATABASES", false)[3..], ["--raw", "-e", "SHOW DATABASES"]);
        let pg = statement_args("postgres", "SELECT 1", false);
        assert_eq!(&pg[pg.len() - 2..], ["-c", "SELECT 1"]);
    }

    #[test]
    fn a_postgres_password_demand_is_explained() {
        // db.list / db.listUsers sent psql's raw "fe_sendauth: no
        // password supplied".
        let raw = "psql: error: connection to server at \"127.0.0.1\", port 5432 failed: fe_sendauth: no password supplied";
        assert!(is_pg_password_demand(raw));
        assert!(is_pg_password_demand("psql: error: FATAL:  password authentication failed for user \"postgres\""));
        assert!(!is_pg_password_demand("psql: error: connection refused"));
        // initdb -A trust (both apps).
        let initdb = "# TYPE  DATABASE        USER            ADDRESS                 METHOD\nlocal   all             all                                     trust\nhost    all             all             127.0.0.1/32            trust\nhost    all             all             ::1/128                 trust\n";
        assert!(pg_hba_trusts_envkit(initdb, true) && pg_hba_trusts_envkit(initdb, false));
        // A user's scram line instead: the first match wins.
        let scram = initdb.replace("127.0.0.1/32            trust", "127.0.0.1/32            scram-sha-256");
        assert!(!pg_hba_trusts_envkit(&scram, true) && pg_hba_trusts_envkit(&scram, false));
        assert!(!pg_hba_trusts_envkit("host all all 0.0.0.0/0 md5\nhost all all 127.0.0.1/32 trust\n", true));
        assert!(pg_hba_trusts_envkit("host all all 127.0.0.1 255.255.255.255 trust\n", true));
        assert!(!pg_hba_trusts_envkit("host all app 127.0.0.1/32 trust\n", true), "another user's line");

        let other = pg_password_message(5432, None, Some(true));
        assert!(other.contains("another PostgreSQL is answering on port 5432") && other.contains("Settings → Ports"), "{other}");
        let own = pg_password_message(5432, Some(std::path::Path::new("/d/pg/data/pg_hba.conf")), Some(false));
        assert!(own.contains("/d/pg/data/pg_hba.conf") && own.contains("back to trust"), "{own}");
        for m in [other, own, pg_password_message(5432, None, None)] {
            assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:db:list': Error: {m}")), "{m}");
        }
        // No cluster here: the message without a pg_hba path; MariaDB text untouched.
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let ports = Ports::default();
        assert!(client_error(&data, &ports, "postgres", raw).starts_with("PostgreSQL asked for a password"));
        assert_eq!(client_error(&data, &ports, "mariadb", "ERROR 1045 (28000): Access denied"), "ERROR 1045 (28000): Access denied");
    }

    #[test]
    fn a_postgres_without_the_postgres_role_is_explained() {
        let raw = "psql: error: connection to server at \"127.0.0.1\", port 5432 failed: FATAL:  role \"postgres\" does not exist";
        assert!(pg_login_role_missing(raw));
        // Another role, and a statement's own error, are not this.
        assert!(!pg_login_role_missing(&raw.replace("postgres", "shop")));
        assert!(!pg_login_role_missing("ERROR:  role \"postgres\" does not exist"));
        for raised in ["psql:<stdin>:3: ERROR:  FATAL:  role \"postgres\" does not exist", "ERROR:  FATAL:  role \"postgres\" does not exist", "ERROR:  import stopped\nFATAL:  role \"postgres\" does not exist"] {
            assert!(!pg_login_role_missing(raised), "a statement that raises the same text: {raised}");
            assert_eq!(client_error(&DataDir::new("/d"), &Ports::default(), "postgres", raised), raised);
        }
        // The socket's folder is in the message; older psql names no connection.
        for login in ["psql: error: connection to server on socket \"/home/me/ERROR: x/.s.PGSQL.5432\" failed: FATAL:  role \"postgres\" does not exist", "psql: FATAL:  role \"postgres\" does not exist"] {
            assert!(pg_login_role_missing(login), "{login}");
        }

        let dir = std::path::Path::new("/d/pg/data");
        let sql = "CREATE ROLE postgres SUPERUSER LOGIN;";
        let own = pg_role_message(5432, Some(dir), Some(true));
        assert!(own.contains("/d/pg/data") && own.contains(sql) && !own.contains("nother PostgreSQL"), "{own}");
        let other = pg_role_message(5433, Some(dir), Some(false));
        assert!(other.contains("Another PostgreSQL is answering on port 5433") && !other.contains(sql), "never a role for a server that isn't EnvKit's: {other}");
        let unknown = pg_role_message(5432, None, None);
        assert!(unknown.contains("another PostgreSQL is answering on port 5432") && unknown.contains(sql), "{unknown}");
        for m in [&own, &other, &unknown] {
            assert!(crate::app::error_report::is_benign(m), "the page says what to do: {m}");
        }

        let d = tempfile::tempdir().unwrap();
        let shown = client_error(&DataDir::new(d.path()), &Ports::default(), "postgres", raw);
        assert!(shown.starts_with("PostgreSQL has no role named postgres"), "{shown}");
        // The saved MySQL root password is taken out of the text first; it may be that very word.
        let shown = |raw: &str, password: &str| explained(&DataDir::new(d.path()), &Ports::default(), "postgres", raw, raw.replace(password, "***"));
        assert!(shown(raw, "postgres").starts_with("PostgreSQL has no role named postgres"));
        assert!(shown("fe_sendauth: no password supplied", "password").starts_with("PostgreSQL asked for a password"));
        assert_eq!(shown("ERROR:  syntax error at \"hunter2\"", "hunter2"), "ERROR:  syntax error at \"***\"", "any other error stays without it");
        assert_eq!(client_error(&DataDir::new(d.path()), &Ports::default(), "mariadb", raw), raw);
    }

    #[test]
    fn the_cluster_that_answers_is_known_by_its_pid() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let d = tempfile::tempdir().unwrap();
        let (me, started) = (std::process::id(), d.path().join("postgres.pid"));
        let answers = || pg_cluster_answers(d.path(), &started, port);
        assert_eq!(answers(), Some(false), "a stopped cluster doesn't answer");
        std::fs::write(d.path().join("postmaster.pid"), format!("{me}\n/d/pg/data\n")).unwrap();
        assert_eq!(answers(), None, "a pid EnvKit didn't record may be another server's by now");
        let platform = envkit_platform::current();
        crate::base::pid_file::write(&*platform, &started, me).unwrap();
        assert_eq!(answers(), Some(true));
        // Both files left by a server that crashed, their pid now this process's.
        std::fs::write(&started, format!("{me} {}", platform.process_started(me).unwrap() - 1)).unwrap();
        assert_eq!(answers(), None, "the same pid, another process");
        std::fs::write(d.path().join("postmaster.pid"), "").unwrap();
        assert_eq!(answers(), None, "an unreadable pid is unknown");

        assert_eq!(held_by(&[&[7], &[8, 9]], 9), Some(true));
        assert_eq!(held_by(&[&[7], &[8]], 9), Some(false));
        assert_eq!(held_by(&[&[7], &[]], 9), None, "the listener with a hidden owner may be the cluster's");
        assert_eq!(held_by(&[&[9], &[]], 9), Some(true));
    }

    #[test]
    fn an_existing_database_is_a_calm_message() {
        // db.create on a taken name sent the raw client error.
        assert!(is_mysql_db_exists("ERROR 1007 (HY000) at line 1: Can't create database 'web'; database exists"));
        assert!(!is_mysql_db_exists("ERROR 1044 (42000) at line 1: Access denied for user"));
        let m = db_exists_message("web");
        assert_eq!(m, "A database named \"web\" already exists.");
        assert!(crate::app::error_report::is_benign(&m), "kept out of error telemetry");
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:db:create': Error: {m}")));
    }

    #[test]
    fn names_are_safe_unquoted() {
        for ok in ["blog", "my_app", "App2"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "2db", "a-b", "a b", "a`b", "a\"b", "x;drop", &"x".repeat(64)] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
        // A site name always gives a name the engine creates.
        for (site, db) in [("my-app", "my_app"), ("go-maria", "go_maria"), ("2048", "db_2048"), ("Shop.v2", "shop_v2"), ("--", "app"), ("blog", "blog")] {
            assert_eq!(name_for_site(site), db, "{site}");
            assert!(validate_name(db).is_ok(), "{db}");
        }
        assert!(validate_name(&name_for_site(&"a-".repeat(60))).is_ok());
    }

    #[test]
    fn system_databases_are_protected() {
        assert!(is_system("mariadb", "mysql"));
        assert!(is_system("postgres", "template1"));
        assert!(!is_system("postgres", "blog"));
        let d = DataDir::new("/nowhere");
        assert!(run(&d, &Ports::default(), "postgres", "drop", Some("postgres")).unwrap_err().contains("system database"));
    }
}
