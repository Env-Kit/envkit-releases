//! RabbitMQ (rabbitmq/rabbitmq-server, MPL-2.0) as a local message broker
//! (Env-Kit/envkit-releases#106). Windows only: the `rabbitmq-server-windows` zip runs on the
//! official Erlang/OTP Windows zip (erlang/otp releases, Apache-2.0), which unpacks and runs from
//! any folder (no installer, no registry). EnvKit installs that Erlang next to RabbitMQ as the
//! hidden catalog id `erlang`. Checked by hand against RabbitMQ 4.4.1 on OTP 28.5:
//!   - `sbin\rabbitmq-server.bat` runs the node in the foreground (no Windows service);
//!     `ERLANG_HOME` names the Erlang folder;
//!   - everything the node keeps lives under `RABBITMQ_BASE` (`<data>/rabbitmq`): the config
//!     file, the plugin list, the database, and the Erlang cookie, because HOMEDRIVE/HOMEPATH/
//!     USERPROFILE point there too (the user's own `%USERPROFILE%\.erlang.cookie` is untouched);
//!   - `RABBITMQ_LOGS=-` sends the log to stdout (EnvKit's `logs/rabbitmq/rabbitmq.log`);
//!   - the node name is `rabbit@localhost`, epmd (4369) and the inter-node port (AMQP + 20000)
//!     stay on loopback; the guest user only signs in from this machine (RabbitMQ's default);
//!   - epmd is one per machine, and it lists a node by the part before the `@`: with another
//!     RabbitMQ on the PC (its installer's Windows service, another EnvKit) `rabbit` is taken and
//!     the node stops with `duplicate_node_name`, whatever its AMQP port. It then gets an epmd of
//!     its own ([`epmd_port`]). Not another node name: the database folder is named after it.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

pub const DEFAULT_PORT: u16 = 5672;
pub const DEFAULT_MANAGEMENT_PORT: u16 = 15672;
pub const NODE_NAME: &str = "rabbit@localhost";
pub const USER: &str = "guest";

fn port_of(s: &Map<String, Value>, k: &str, default: u16) -> u16 {
    s.get(k).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(default)
}

/// (AMQP port, management UI port) from the section.
pub fn ports(s: &Map<String, Value>) -> (u16, u16) {
    (port_of(s, "port", DEFAULT_PORT), port_of(s, "management_port", DEFAULT_MANAGEMENT_PORT))
}

/// The inter-node (distribution) port RabbitMQ derives from the AMQP port.
pub fn dist_port(amqp: u16) -> Option<u16> {
    amqp.checked_add(20000)
}

/// The port epmd answers on when nobody says otherwise.
const EPMD_PORT: u16 = 4369;

/// The node's own epmd port (`ERL_EPMD_PORT`), when the machine's epmd lists another broker's
/// `rabbit` node; None for the shared one. Our own node is the one on our inter-node port, so a
/// restart and the CLI tools get the same answer as the first start.
pub fn epmd_port(amqp: u16, management: u16) -> Option<u16> {
    own_epmd_port(rabbit_node_port(EPMD_PORT), amqp, management)
}

fn own_epmd_port(listed: Option<u16>, amqp: u16, management: u16) -> Option<u16> {
    listed.filter(|p| Some(*p) != dist_port(amqp))?;
    [19000, 19001].into_iter().filter_map(|n| amqp.checked_add(n)).find(|p| *p != management)
}

/// The inter-node port of the `rabbit` node that the epmd on loopback `epmd` lists (its NAMES
/// request: `name rabbit at port 25672`).
fn rabbit_node_port(epmd: u16) -> Option<u16> {
    use std::io::{Read, Write};
    let wait = std::time::Duration::from_millis(500);
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], epmd).into(), wait).ok()?;
    s.set_read_timeout(Some(wait)).ok()?;
    s.write_all(&[0, 1, b'n']).ok()?;
    let mut answer = Vec::new();
    // (Whatever answers on that port: a node list is short.)
    let _ = s.take(64 * 1024).read_to_end(&mut answer);
    let name = NODE_NAME.split('@').next()?;
    // epmd's own port comes first, in four bytes.
    String::from_utf8_lossy(answer.get(4..)?).lines().find_map(|l| l.strip_prefix("name ")?.strip_prefix(name)?.strip_prefix(" at port ")?.trim().parse().ok())
}

pub fn base(data: &crate::base::paths::DataDir) -> PathBuf {
    data.root().join("rabbitmq")
}

/// `rabbitmq-server.bat` in a version folder: `sbin\` at its top or one folder down (the zip
/// keeps its `rabbitmq_server-<ver>` folder).
pub fn launcher_in(dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "rabbitmq-server.bat" } else { "rabbitmq-server" };
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    dirs.into_iter().map(|d| d.join("sbin").join(name)).find(|p| p.is_file())
}

/// The Erlang folder (the one with `bin\erl.exe`) in an `erlang` version folder.
pub fn erlang_home_in(dir: &Path) -> Option<PathBuf> {
    let erl = format!("erl{}", std::env::consts::EXE_SUFFIX);
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    dirs.into_iter().find(|d| d.join("bin").join(&erl).is_file())
}

/// rabbitmq.conf, rewritten on every start. With LAN access off the AMQP listener and the
/// management UI bind loopback only (`::1` too when the machine has it).
pub fn render_conf(port: u16, management: u16, lan_access: bool, v6_loopback: bool) -> String {
    let mut out = String::from("# Generated by EnvKit — rewritten on every RabbitMQ start (Services → RabbitMQ → Settings).\n");
    if lan_access {
        out.push_str(&format!("listeners.tcp.default = {port}\nmanagement.tcp.port = {management}\n"));
    } else {
        out.push_str(&format!("listeners.tcp.1 = 127.0.0.1:{port}\n"));
        if v6_loopback {
            out.push_str(&format!("listeners.tcp.2 = ::1:{port}\n"));
        }
        out.push_str(&format!("management.tcp.port = {management}\nmanagement.tcp.ip = 127.0.0.1\n"));
    }
    out.push_str("loopback_users.guest = true\n");
    out
}

/// Writes `<data>/rabbitmq`: rabbitmq.conf (every start) and enabled_plugins (once, with the
/// management UI, so plugins the user enables later stay).
pub fn prepare_base(data: &crate::base::paths::DataDir, s: &Map<String, Value>, lan_access: bool) -> Result<PathBuf, String> {
    let b = base(data);
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir_all(&b).map_err(|e| io(&b, e))?;
    let (port, management) = ports(s);
    let conf = b.join("rabbitmq.conf");
    crate::base::atomic::write_atomic(&conf, render_conf(port, management, lan_access, !lan_access && envkit_platform::netif::has_ipv6_loopback()).as_bytes()).map_err(|e| io(&conf, e))?;
    let plugins = b.join("enabled_plugins");
    if !plugins.is_file() {
        std::fs::write(&plugins, "[rabbitmq_management].\n").map_err(|e| io(&plugins, e))?;
    }
    let logs = data.logs().join("rabbitmq");
    std::fs::create_dir_all(&logs).map_err(|e| io(&logs, e))?;
    Ok(b)
}

/// A path as a plain string: the verbatim prefix (backslash backslash ? backslash) dropped, which
/// batch files and Erlang's HOMEDRIVE/HOMEPATH lookup don't understand.
fn plain(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

/// `rabbitmq-server.bat` runs in the OEM code page, which mangles a non-ASCII folder name: the
/// node then starts in (or writes to) a folder that doesn't exist. Refuses those paths, naming
/// the first one.
pub fn check_ascii_paths(paths: &[&Path]) -> Result<(), String> {
    match paths.iter().map(|p| plain(p)).find(|p| !p.is_ascii()) {
        Some(p) => Err(format!("RabbitMQ can't start from \"{p}\": its launcher (rabbitmq-server.bat) can't read non-ASCII folder names. Move EnvKit's data folder to a path with only English letters, digits and spaces.")),
        None => Ok(()),
    }
}

/// The environment of the node and of its CLI tools (rabbitmq-diagnostics needs the same
/// cookie and node name). `epmd`: [`epmd_port`]'s answer.
pub fn spawn_env(erlang_home: &Path, base: &Path, amqp: u16, epmd: Option<u16>) -> Vec<(String, String)> {
    let b = plain(base);
    // HOMEDRIVE + HOMEPATH is where Erlang looks for the cookie on Windows.
    let (drive, rest) = match b.find(':') {
        Some(1) => (b[..2].to_string(), b[2..].to_string()),
        _ => (String::new(), b.clone()),
    };
    let mut env = vec![
        ("ERLANG_HOME".to_string(), plain(erlang_home)),
        ("RABBITMQ_BASE".into(), b.clone()),
        ("RABBITMQ_CONFIG_FILE".into(), plain(&base.join("rabbitmq.conf"))),
        ("RABBITMQ_ENABLED_PLUGINS_FILE".into(), plain(&base.join("enabled_plugins"))),
        ("RABBITMQ_NODENAME".into(), NODE_NAME.into()),
        ("RABBITMQ_LOGS".into(), "-".into()),
        ("HOMEDRIVE".into(), drive),
        ("HOMEPATH".into(), rest),
        ("USERPROFILE".into(), b.clone()),
        ("HOME".into(), b),
        ("ERL_EPMD_ADDRESS".into(), "127.0.0.1".into()),
        ("RABBITMQ_SERVER_ADDITIONAL_ERL_ARGS".into(), "-kernel inet_dist_use_interface {127,0,0,1}".into()),
    ];
    if let Some(d) = dist_port(amqp) {
        env.push(("RABBITMQ_DIST_PORT".into(), d.to_string()));
    }
    if let Some(p) = epmd {
        env.push(("ERL_EPMD_PORT".into(), p.to_string()));
    }
    env
}

/// How the node is stopped. On Windows there is no signal to send, and ending the process loses what
/// it had not written yet: `rabbitmqctl stop`, in the environment of the start ([`spawn_env`]: the
/// node's own epmd and cookie, whatever other broker came or went since), so it never reaches
/// another broker's node. A command that fails ends the process, as before.
pub fn stop() -> (envkit_platform::Signal, std::time::Duration, std::collections::BTreeMap<String, Vec<String>>) {
    let term = envkit_platform::Signal::Term;
    let by_command = [(term.name().to_string(), vec!["@rabbitmqctl.bat".to_string(), "stop".into()])];
    (term, std::time::Duration::from_secs(30), if cfg!(windows) { by_command.into() } else { Default::default() })
}

/// The Settings tab: ports, the management UI and what an app's .env needs.
pub fn settings(s: &Map<String, Value>, lan_access: bool) -> Value {
    let (port, management) = ports(s);
    json!({
        "port": port, "managementPort": management, "lanAccess": lan_access,
        "user": USER, "password": USER, "vhost": "/",
        "managementUrl": format!("http://127.0.0.1:{management}/"),
        "amqpUrl": format!("amqp://{USER}:{USER}@127.0.0.1:{port}/"),
        "env": format!("RABBITMQ_HOST=127.0.0.1
RABBITMQ_PORT={port}
RABBITMQ_USER={USER}
RABBITMQ_PASSWORD={USER}
RABBITMQ_VHOST=/
"),
    })
}

/// A save on the section: both ports 1–65535, different, and the inter-node port (AMQP +
/// 20000) must exist.
pub fn save(s: &mut Map<String, Value>, patch: &Map<String, Value>) -> Result<(), String> {
    let (mut port, mut management) = ports(s);
    if let Some(v) = patch.get("port").filter(|v| !v.is_null()) {
        port = crate::settings::extra_settings::usable_port(Some(v)).filter(|p| dist_port(*p).is_some()).ok_or_else(|| format!("RabbitMQ port {v} is not usable (1–45535: RabbitMQ also takes that port + 20000)."))?;
    }
    if let Some(v) = patch.get("managementPort").filter(|v| !v.is_null()) {
        management = crate::settings::extra_settings::usable_port(Some(v)).ok_or_else(|| format!("RabbitMQ management port {v} is not a valid TCP port (1–65535)."))?;
    }
    if port == management {
        return Err(format!("RabbitMQ's AMQP and management ports must differ (both {port})."));
    }
    if dist_port(port) == Some(management) {
        return Err(format!("RabbitMQ's management port {management} is its inter-node port (AMQP port {port} + 20000): pick another one."));
    }
    s.insert("port".into(), json!(port));
    s.insert("management_port".into(), json!(management));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn conf_follows_lan_access() {
        assert_eq!(
            render_conf(5672, 15672, false, true),
            "# Generated by EnvKit — rewritten on every RabbitMQ start (Services → RabbitMQ → Settings).\nlisteners.tcp.1 = 127.0.0.1:5672\nlisteners.tcp.2 = ::1:5672\nmanagement.tcp.port = 15672\nmanagement.tcp.ip = 127.0.0.1\nloopback_users.guest = true\n"
        );
        assert!(!render_conf(5672, 15672, false, false).contains("::1"));
        let on = render_conf(5673, 15673, true, true);
        assert!(on.contains("listeners.tcp.default = 5673\nmanagement.tcp.port = 15673\n") && !on.contains("127.0.0.1"), "{on}");
    }

    #[test]
    fn env_keeps_the_cookie_and_node_in_the_data_dir() {
        let env = spawn_env(Path::new(r"C:\d\services\erlang\28.5.0.9"), Path::new(r"C:\Program Data\envkit\rabbitmq"), 5672, None);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!((get("HOMEDRIVE"), get("HOMEPATH"), get("USERPROFILE")), ("C:".into(), r"\Program Data\envkit\rabbitmq".into(), r"C:\Program Data\envkit\rabbitmq".into()));
        assert_eq!((get("RABBITMQ_NODENAME"), get("RABBITMQ_DIST_PORT"), get("ERL_EPMD_ADDRESS")), ("rabbit@localhost".into(), "25672".into(), "127.0.0.1".into()));
        assert_eq!(get("ERLANG_HOME"), r"C:\d\services\erlang\28.5.0.9");
        assert!(!env.iter().any(|(k, _)| k == "ERL_EPMD_PORT"), "the machine's epmd");
        let own = spawn_env(Path::new(r"C:\d\erl"), Path::new(r"C:\d\rabbitmq"), 5673, Some(24673));
        assert!(own.contains(&("ERL_EPMD_PORT".into(), "24673".into())), "{own:?}");
    }

    #[test]
    fn another_brokers_node_gives_ours_its_own_epmd() {
        // Nobody listed, or our own node (a restart): the machine's epmd.
        assert_eq!((own_epmd_port(None, 5672, 15672), own_epmd_port(Some(25672), 5672, 15672)), (None, None));
        assert_eq!(own_epmd_port(Some(25672), 5673, 15673), Some(24673));
        assert_eq!(own_epmd_port(Some(25672), 5673, 24673), Some(24674), "not the management port");
    }

    #[test]
    fn reads_the_rabbit_node_from_epmds_list() {
        use std::io::{Read, Write};
        let ask = |list: &'static str| {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = l.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut req = [0; 3];
                s.read_exact(&mut req).unwrap();
                s.write_all(&[0, 0, 0x11, 0x11]).unwrap();
                s.write_all(list.as_bytes()).unwrap();
                req
            });
            (rabbit_node_port(port), server.join().unwrap())
        };
        assert_eq!(ask("name shop at port 50100\nname rabbit at port 25672\n"), (Some(25672), [0, 1, b'n']));
        assert_eq!(ask("name rabbitmqcli-1 at port 50100\nname my_rabbit at port 50101\n").0, None);
        assert_eq!(ask("").0, None);
    }

    #[test]
    fn verbatim_paths_lose_their_prefix_in_the_env() {
        let env = spawn_env(Path::new(r"\\?\C:\d\services\erlang\28"), Path::new(r"\\?\C:\Data\rabbitmq"), 5672, None);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!((get("HOMEDRIVE"), get("HOMEPATH"), get("HOME")), ("C:".into(), r"\Data\rabbitmq".into(), r"C:\Data\rabbitmq".into()));
        assert_eq!(get("ERLANG_HOME"), r"C:\d\services\erlang\28");
        // The file name is joined with this OS's separator.
        assert_eq!(get("RABBITMQ_CONFIG_FILE"), format!(r"C:\Data\rabbitmq{}rabbitmq.conf", std::path::MAIN_SEPARATOR));
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\x")), r"\\srv\share\x");
    }

    #[test]
    fn non_ascii_folders_are_refused() {
        assert!(check_ascii_paths(&[Path::new(r"C:\Data\rabbitmq"), Path::new(r"\\?\D:\ok")]).is_ok());
        let e = check_ascii_paths(&[Path::new(r"C:\ok"), Path::new("C:/Users/Zo\u{eb}/envkit")]).unwrap_err();
        assert!(e.contains("Zo\u{eb}") && e.contains("non-ASCII"), "{e}");
    }

    #[test]
    fn save_checks_ports() {
        let mut s = Map::new();
        save(&mut s, &map(json!({ "port": 5680, "managementPort": 15680 }))).unwrap();
        assert_eq!(ports(&s), (5680, 15680));
        assert!(save(&mut s, &map(json!({ "port": 50000 }))).unwrap_err().contains("not usable"));
        assert!(save(&mut s, &map(json!({ "managementPort": 5680 }))).unwrap_err().contains("must differ"));
        assert!(save(&mut s, &map(json!({ "managementPort": 25680 }))).unwrap_err().contains("inter-node"));
        assert_eq!(ports(&s), (5680, 15680));
        let st = settings(&s, true);
        assert_eq!((st["amqpUrl"].as_str(), st["managementUrl"].as_str()), (Some("amqp://guest:guest@127.0.0.1:5680/"), Some("http://127.0.0.1:15680/")));
    }
}
