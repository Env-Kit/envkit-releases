//! Shared by the end-to-end tests that run on Linux and Windows.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use envkitd::client::Client;

pub mod db_rounds;
#[path = "../../../envkit-core/src/test_tools.rs"]
pub mod test_tools;

/// A workspace binary. Cross-built tests run on another computer, where the build-time path doesn't
/// exist: `target/<triple>/release/deps/<test>.exe` → `target/<triple>/release/<name>.exe`.
pub fn bin(name: &str, baked: &str) -> PathBuf {
    let p = PathBuf::from(baked);
    if p.exists() {
        return p;
    }
    let exe = std::env::current_exe().unwrap();
    exe.parent().and_then(Path::parent).unwrap().join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// A part that needs what this machine lacks: says so and lets the caller go on. A failure under
/// ENVKIT_REQUIRE_E2E, for a machine that is meant to have everything.
pub fn skip(what: &str) {
    assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: {what}");
    eprintln!("SKIP: {what}");
}

/// Whether EnvKit has the service `id` (on Linux: whether the distribution's package is there).
pub async fn has_service(c: &Client, id: &str) -> bool {
    let st = c.call("status", serde_json::json!({})).await.unwrap();
    st["services"].as_array().unwrap().iter().any(|s| s["id"] == id && s["installed"] == true)
}

pub fn envkitd() -> PathBuf {
    bin("envkitd", env!("CARGO_BIN_EXE_envkitd"))
}

pub fn envkit_mcp() -> PathBuf {
    bin("envkit-mcp", env!("CARGO_BIN_EXE_envkit-mcp"))
}

/// The daemon, stopped when dropped (SIGTERM on unix; on Windows it is killed, and the
/// kill-on-close job it was adopted into takes anything it started).
pub struct Daemon {
    pub child: Child,
    pub socket: PathBuf,
}

/// Daemons spawn_env started and not yet dropped, for the watchdog.
static LIVE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// One per test binary: past ENVKIT_E2E_DEADLINE_SECS (default 25 min) the binary is hung, not
/// slow. It stops the live daemons (an orphan keeps the gate's output pipe open) and fails with
/// a message instead of stalling the gate. On Windows the kill-on-close job takes them on exit.
fn watchdog() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let secs = std::env::var("ENVKIT_E2E_DEADLINE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500u64);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            let exe = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_default();
            // Straight to the stderr handle: eprintln! in a thread spawned from a test is captured
            // and lost when the process exits.
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "e2e deadline: {exe} still running after {secs} s; stopping its daemons and failing");
            #[cfg(unix)]
            for pid in LIVE.lock().map(|l| l.clone()).unwrap_or_default() {
                let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL);
            }
            std::process::exit(101);
        });
    });
}

impl Daemon {
    /// Ends the daemon by force, as a crash does.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let id = self.child.id();
        if let Ok(mut live) = LIVE.lock() {
            live.retain(|p| *p != id);
        }
        #[cfg(unix)]
        {
            let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.child.id() as i32), nix::sys::signal::Signal::SIGTERM);
            let until = Instant::now() + Duration::from_secs(30);
            while Instant::now() < until {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts envkitd on `data` with `home` as HOME and waits until its socket (pipe) answers.
/// A port nothing listens on right now.
pub fn free_port() -> u16 {
    // Windows refuses UDP binds inside its excluded port ranges (Caddy's HTTP/3 listener hit one on the
    // box), so a port only counts as free when UDP binds on it too.
    // The OS may hand the same ephemeral port out twice once the probe socket is closed; a test that
    // asks for several ports must get different ones (a dev-server port equal to a service port is refused).
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut given = GIVEN.lock().unwrap();
        if !given.contains(&port) && std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok() {
            given.push(port);
            return port;
        }
    }
}

/// A free port in classic's dev-server range (5170-5199, node-dev-ports.ts), the ports a
/// dev server in classic's shape gets by itself; a different one each call.
pub fn free_classic_dev_port() -> u16 {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let mut given = GIVEN.lock().unwrap();
    // The engine's own check: it also sees a server on [::1] alone (Vite), which the engine would
    // move away from. From the top down: an engine picking a port itself takes the lowest free one.
    let port = (5170..=5199).rev().find(|p| !given.contains(p) && !envkit_core::base::process::port_in_use(*p)).expect("a free port in 5170-5199");
    given.push(port);
    port
}

pub async fn spawn(data: &Path, home: &Path) -> (Daemon, Client) {
    spawn_env(data, home, &[]).await
}

/// A headless "terminal" for the site-terminal tests (ENVKIT_TERMINAL_OPENER): a dev-* launcher
/// is copied to `<launcher>.out`; any other is run with `command -v php` (`where php`) on stdin
/// and its output saved there.
pub fn test_opener(home: &Path) -> PathBuf {
    if cfg!(windows) {
        let f = home.join("envkit-test-opener.cmd");
        // envkitd starts the opener detached, with no console: there a pipe or a stdin redirect into
        // another program ends the script, so it first restarts itself in a console of its own.
        std::fs::write(&f, "@echo off\r\nif not \"%~2\"==\"inner\" (start \"\" /min cmd /d /c \"\"%~f0\" \"%~1\" inner\"& exit /b 0)\r\necho %~n1| findstr /b \"dev-\" >nul && (copy /y \"%~1\" \"%~1.out\" >nul & exit /b 0)\r\necho where php| cmd /k \"%~1\" > \"%~1.out.tmp\" 2>&1\r\nmove /y \"%~1.out.tmp\" \"%~1.out\" >nul\r\n").unwrap();
        f
    } else {
        let f = home.join("envkit-test-opener.sh");
        std::fs::write(&f, "#!/bin/sh\ncase \"$(basename \"$1\")\" in dev-*) cp \"$1\" \"$1.out\"; exit 0 ;; esac\necho 'command -v php' | SHELL=/bin/sh sh \"$1\" > \"$1.out.tmp\" 2>&1\nmv \"$1.out.tmp\" \"$1.out\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }
}

/// The program every test daemon hands a DB client launch to: it writes its arguments to
/// `<home>/db-client-opened.txt` (`a|b|c|` on unix, the raw command line on Windows).
pub fn db_client_recorder(home: &Path) -> PathBuf {
    let out = home.join("db-client-opened.txt");
    if cfg!(windows) {
        let f = home.join("envkit-db-client-opener.cmd");
        std::fs::write(&f, format!("@echo %*> \"{}\"\r\n", out.display())).unwrap();
        f
    } else {
        let f = home.join("envkit-db-client-opener.sh");
        std::fs::write(&f, format!("#!/bin/sh\nprintf '%s|' \"$@\" > '{}'\n", out.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }
}

/// Databases → Open in (HeidiSQL / TablePlus) against the running MySQL/MariaDB on `port`:
/// detection (a fake TablePlus.app in the test HOME on macOS, a fake EnvKit HeidiSQL on
/// Windows that counts only with its client DLL), the launch argv each client gets, the
/// refusals, and on Windows the real portable HeidiSQL from the mirror into the data dir.
pub async fn db_clients_round(c: &Client, data: &Path, home: &Path, port: u16) {
    use serde_json::{json, Value};
    let record = home.join("db-client-opened.txt");
    let client = |list: &Value, id: &str| list.as_array().unwrap().iter().find(|x| x["id"] == id).cloned().unwrap_or_else(|| panic!("no {id}: {list}"));
    let list = c.call("databases.listClients", json!({})).await.unwrap();
    let (heidi, tp) = (client(&list, "heidisql"), client(&list, "tableplus"));
    assert_eq!((heidi["engines"].clone(), heidi["opensDatabase"].clone(), heidi["installable"].clone()), (json!(["mysql", "postgres"]), json!(false), json!(cfg!(windows))), "{list}");
    assert_eq!((tp["engines"].clone(), tp["opensDatabase"].clone(), tp["installable"].clone()), (json!(["mysql", "postgres", "mongodb"]), json!(true), json!(true)), "{list}");

    let err = |r: Result<Value, envkitd::client::RpcError>| r.map(|v| panic!("expected an error, got {v}")).unwrap_err().message;
    assert_eq!(err(c.call("databases.openClient", json!({ "engine": "redis", "clientId": "tableplus" })).await), "No desktop client is set up for redis.");
    assert_eq!(err(c.call("databases.openClient", json!({ "engine": "mongodb", "clientId": "tableplus" })).await), "MongoDB is not installed.");
    assert_eq!(err(c.call("databases.installClient", json!({ "clientId": "tableplus" })).await), "TablePlus is commercial — download it from tableplus.com.");
    let opened = || async {
        until("the DB client launch", || record.is_file() && std::fs::metadata(&record).is_ok_and(|m| m.len() > 0)).await;
        let text = std::fs::read_to_string(&record).unwrap();
        std::fs::remove_file(&record).unwrap();
        // (Windows: std puts each argument of the recorder, a .cmd, in quotes.)
        text.trim().replace('"', "")
    };

    if cfg!(target_os = "macos") {
        assert_eq!(err(c.call("databases.installClient", json!({ "clientId": "heidisql" })).await), "HeidiSQL is Windows-only.");
        assert_eq!(err(c.call("databases.openClient", json!({ "engine": "mysql", "clientId": "heidisql" })).await), "HeidiSQL isn't installed — install it, then try again.");
        std::fs::create_dir_all(home.join("Applications").join("TablePlus.app")).unwrap();
        assert_eq!(client(&c.call("databases.listClients", json!({})).await.unwrap(), "tableplus")["available"], true);
        c.call("databases.openClient", json!({ "engine": "mysql", "clientId": "tableplus", "database": "shop" })).await.unwrap();
        let argv = opened().await;
        assert!(argv.starts_with("tableplus|open|-a|") && argv.contains("TablePlus.app|") && argv.ends_with(&format!("|mysql://root@127.0.0.1:{port}/shop|")), "{argv}");
    }
    if cfg!(windows) {
        // An EnvKit copy without its client DLL is a broken install: not available.
        let tools = data.join("tools").join("heidisql");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(tools.join("heidisql.exe"), "").unwrap();
        assert_eq!(client(&c.call("databases.listClients", json!({})).await.unwrap(), "heidisql")["available"], false);
        std::fs::remove_dir_all(&tools).unwrap();
        // The real portable bundle from the mirror, into the data dir only.
        let after = c.call("databases.installClient", json!({ "clientId": "heidisql" })).await.unwrap_or_else(|e| panic!("install HeidiSQL: {}", e.message));
        assert_eq!(client(&after, "heidisql")["available"], true, "{after}");
        assert!(tools.join("heidisql.exe").is_file() && tools.join("libmariadb.dll").is_file());
        c.call("databases.openClient", json!({ "engine": "mysql", "clientId": "heidisql", "database": "shop" })).await.unwrap();
        let argv = opened().await;
        assert!(argv.starts_with("heidisql ") && argv.contains("heidisql.exe") && argv.ends_with(&format!("-h=127.0.0.1 -u=root -P={port} -n=0 --library=libmariadb.dll")), "{argv}");
    }
}

/// `spawn` with extra environment for the daemon.
pub async fn spawn_env(data: &Path, home: &Path, env: &[(&str, &Path)]) -> (Daemon, Client) {
    spawn_env_cmd(Command::new(envkitd()), data, home, env).await
}

/// `spawn` with the envkitd at `exe`: a copy in a test's own install folder.
pub async fn spawn_from(exe: &Path, data: &Path, home: &Path) -> (Daemon, Client) {
    spawn_env_cmd(Command::new(exe), data, home, &[]).await
}

/// The daemon as a terminal command starts it while EnvKit is closed; it ends `idle` seconds after
/// nothing uses it.
pub async fn spawn_on_demand(data: &Path, home: &Path, idle: u64) -> (Daemon, Client) {
    let mut cmd = Command::new(envkitd());
    cmd.arg(format!("--on-demand={idle}"));
    spawn_env_cmd(cmd, data, home, &[]).await
}

/// `spawn` with the daemon's own log (envkitd.log: its INFO lines and up) in `log`.
pub async fn spawn_logged(data: &Path, home: &Path, log: &Path) -> (Daemon, Client) {
    let mut cmd = Command::new(envkitd());
    cmd.stderr(std::fs::OpenOptions::new().create(true).append(true).open(log).unwrap());
    spawn_env_cmd(cmd, data, home, &[("ENVKIT_LOG", Path::new("info"))]).await
}

/// Windows: the daemon as a normal user, through the restricted launch services use
/// (envkit_platform::restricted: Administrators deny-only, no privileges), so everything it
/// starts runs without administrator rights too.
#[cfg(windows)]
pub async fn spawn_env_restricted(data: &Path, home: &Path, env: &[(&str, &Path)]) -> (Daemon, Client) {
    let mut cmd = restricted_launcher();
    cmd.arg(envkitd());
    spawn_env_cmd(cmd, data, home, env).await
}

/// `envkitd --envkit-restricted …` started the way the supervisor starts it: a hidden console and
/// a process group of its own, so the program shares neither the test terminal's console nor its
/// Ctrl+C.
#[cfg(windows)]
pub fn restricted_launcher() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let mut cmd = Command::new(envkitd());
    cmd.arg(envkit_platform::restricted::MARKER).creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    cmd
}

/// Windows: the processes under `root` (pid and lower-case image name, `root` first) and, for each
/// console host among their children (conhost.exe, or OpenConsole.exe with Windows Terminal), the
/// pid and image name of the process that got that console. A process whose image can't be read
/// while it still runs fails the test: it could be a console host.
#[cfg(windows)]
pub type Procs = Vec<(u32, String)>;

#[cfg(windows)]
pub fn console_hosts_under(root: u32) -> (Procs, Procs) {
    let platform = envkit_platform::current();
    let read = |pid: u32| envkit_platform::windows::image_by_pid(pid).and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()));
    // Still the same process: a child of `parent` (`children` checks it was born after the parent,
    // so a reused pid doesn't count), or for the root, any process with that pid.
    let alive = |pid: u32, parent: Option<u32>| match parent {
        Some(parent) => platform.children(parent).contains(&pid),
        None => platform.all_pids().contains(&pid),
    };
    // None when the process is gone. A short-lived worker can exit between the listing and the
    // read: read once more after a moment, and fail only when it still runs and still can't be read.
    let name = |pid: u32, parent: Option<u32>| -> Option<String> {
        if let Some(n) = read(pid) {
            return Some(n);
        }
        if !alive(pid, parent) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
        let n = read(pid);
        if n.is_none() && alive(pid, parent) {
            panic!("can't read the image of running process {pid}");
        }
        n
    };
    let (mut tree, mut stack, mut hosts) = (vec![], vec![(root, None)], vec![]);
    while let Some((pid, parent)) = stack.pop() {
        let Some(me) = name(pid, parent) else { continue }; // gone meanwhile
        for child in platform.children(pid) {
            match name(child, Some(pid)).as_deref() {
                Some("conhost.exe" | "openconsole.exe") => hosts.push((pid, me.clone())),
                Some(_) => stack.push((child, Some(pid))),
                None => {}
            }
        }
        tree.push((pid, me));
    }
    (tree, hosts)
}

/// Auto-park is on by default (Electron's defaults): the e2e daemons run with it off unless a
/// test turns it on, so folders a test makes in `<data>/projects` stay unregistered.
pub fn auto_park_off(data: &Path) {
    let file = data.join("config.toml");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|l| l.trim_start().starts_with("auto_park")) {
        return;
    }
    let out = match text.find("[general]\n") {
        Some(i) => format!("{}[general]\nauto_park = false\n{}", &text[..i], &text[i + "[general]\n".len()..]),
        None => format!("{text}{}[general]\nauto_park = false\n", if text.is_empty() || text.ends_with('\n') { "" } else { "\n" }),
    };
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(&file, out).unwrap();
}

async fn spawn_env_cmd(mut cmd: Command, data: &Path, home: &Path, env: &[(&str, &Path)]) -> (Daemon, Client) {
    // One Composer download cache for every e2e run (laravel/octane and the skeletons come from it
    // after the first run: Packagist/GitHub rate-limit anonymous downloads). Docker mounts a volume
    // (ENVKIT_COMPOSER_CACHE_DIR); elsewhere it is a fixed folder in the temp dir.
    let composer_cache = std::env::var_os("COMPOSER_CACHE_DIR").or_else(|| std::env::var_os("ENVKIT_COMPOSER_CACHE_DIR")).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("envkit-rust-composer-cache"));
    cmd.env("COMPOSER_CACHE_DIR", composer_cache);
    cmd.env("ENVKIT_DATA_DIR", data).env("HOME", home).env("ENVKIT_LOG", "warn").env("ENVKIT_LIVE_RELOAD_PORT", free_port().to_string());
    // The PATH sync (env.sync, and the one after nvm / Composer-global / settings changes)
    // writes here, never the registry, the user PATH or the real shell profiles. Composer's
    // global home too (Windows would otherwise read %APPDATA%\Composer).
    cmd.env("ENVKIT_PATH_TARGET", home.join("path-target")).env("COMPOSER_HOME", home.join("composer-home"));
    // nvm-windows as nvm_round lays it out under the test home (never the machine's own).
    cmd.env("NVM_HOME", home.join("nvm-home")).env("NVM_SYMLINK", home.join("nvm-link"));
    // Extra MySQL/MariaDB servers stay off 3307+, which a real EnvKit on the machine may hold.
    cmd.env("ENVKIT_MYSQL_INSTANCE_BASE_PORT", "43307");
    // Caddy's admin endpoint off 2019, which a real Caddy on the machine may hold.
    cmd.env("ENVKIT_CADDY_ADMIN_PORT", free_port().to_string());
    // The on-demand Xdebug twin off 9100, which a real EnvKit on the machine may hold.
    cmd.env("ENVKIT_XDEBUG_PORT", free_port().to_string());
    cmd.env("ENVKIT_ERD_PORT", free_port().to_string());
    // FrankenPHP's off 2029, which a real EnvKit's FrankenPHP may hold.
    cmd.env("ENVKIT_FRANKENPHP_ADMIN_PORT", free_port().to_string());
    // "Open config.inc.php" runs a do-nothing program, never a real editor window.
    cmd.env("ENVKIT_PHPMYADMIN_EDITOR", if cfg!(windows) { r"C:\Windows\System32\where.exe" } else { "/usr/bin/true" });
    // Site terminals run headless: the opener runs the launcher with a fixed line on stdin for
    // its interactive shell and keeps the output next to it (`<launcher>.out`). A dev-server
    // launcher would never end, so it is only copied.
    let _ = std::fs::create_dir_all(home);
    cmd.env("ENVKIT_TERMINAL_OPENER", test_opener(home));
    // Databases → Open in: a recorder, never a real HeidiSQL/TablePlus window.
    cmd.env("ENVKIT_DB_CLIENT_OPENER", db_client_recorder(home));
    // Windows: the hosts block goes through the elevated helper (envkit-helper.exe next to
    // envkitd); a test daemon's is always a file of its own, never the machine's hosts file (a
    // test-seams helper writes ENVKIT_HOSTS_FILE; a shipped one is never packed with the tests).
    #[cfg(windows)]
    {
        let hosts = home.join("hosts");
        if !hosts.exists() {
            std::fs::write(&hosts, "127.0.0.1 localhost\r\n").unwrap();
        }
        cmd.env("ENVKIT_HOSTS_FILE", hosts);
    }
    // migration.rs looks for an EnvKit (Electron) install here, never the machine's own.
    cmd.env("ENVKIT_ELECTRON_BASE", home.join("electron-base"));
    // The login-shell PATH (user_path.rs) is not read from the developer's own shell; a test
    // that wants it passes ENVKIT_LOGIN_SHELL (a fake shell), which wins over this.
    cmd.env("ENVKIT_LOGIN_PATH", "off");
    // AI answers (commit message, Explain with AI) look for an agent CLI only here: an empty
    // folder unless the test puts a fake one in, never a real claude/codex/opencode.
    cmd.env("ENVKIT_AGENT_PATH", home.join("ai-agents"));
    // Windows: install/update/feedback markers come from the data dir only, never from
    // HKLM\SOFTWARE\EnvKit (a machine that ran classic EnvKit has FeedbackPrompted=1 there).
    cmd.env("ENVKIT_MACHINE_REG_KEY", "");
    for (k, v) in env {
        cmd.env(k, v);
    }
    // ENVKIT_TEST_KEEP_AUTO_PARK: a test of auto-park's own default keeps the data folder as it is.
    if !env.iter().any(|(k, _)| *k == "ENVKIT_TEST_KEEP_AUTO_PARK") {
        auto_park_off(data);
    }
    watchdog();
    let child = cmd.spawn().unwrap();
    #[cfg(windows)]
    envkit_platform::current().adopt(child.id()).unwrap();
    if let Ok(mut live) = LIVE.lock() {
        live.push(child.id());
    }
    let socket = envkit_core::DataDir::new(data).socket();
    let until = Instant::now() + Duration::from_secs(15);
    let client = loop {
        match Client::connect(&socket, None).await {
            Ok(c) => break c,
            Err(e) => {
                assert!(Instant::now() < until, "daemon never answered on {}: {e}", socket.display());
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    (Daemon { child, socket }, client)
}

/// Databases → Snapshots, Export .sql and Import against a running server, the same for every
/// engine and OS. `q(database, sql)` runs SQL as a login that can read and write `shop` and
/// returns its output (panics on failure); `shop` exists and is not `copy`.
pub async fn snapshot_round(c: &Client, data: &Path, engine: &str, q: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let call = |op: &'static str, p: Value| async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{engine} {op}: {}", e.message)) };
    q("shop", "CREATE TABLE snap_t (v varchar(20)); INSERT INTO snap_t VALUES ('one');");
    let snap = call("db.snapshot", json!({ "engine": engine, "name": "shop" })).await;
    let id = snap["id"].as_str().unwrap().to_string();
    assert!(snap["size"].as_u64().unwrap() > 0, "{snap}");
    let dir = data.join("snapshots").join(if engine == "mariadb" { "mysql" } else { "postgres" }).join("shop");
    assert!(dir.join(format!("{id}.sql")).is_file() && dir.join(format!("{id}.json")).is_file(), "{snap}");
    let listed = call("db.snapshots", json!({ "engine": engine, "name": "shop" })).await;
    assert_eq!(listed.as_array().unwrap().iter().map(|s| s["id"].clone()).collect::<Vec<_>>(), vec![json!(id)], "{listed}");

    // Restore puts the data back and keeps what was there as a safety snapshot.
    q("shop", "DELETE FROM snap_t;");
    let r = call("db.restoreSnapshot", json!({ "engine": engine, "name": "shop", "id": id })).await;
    let safety = r["safetySnapshot"]["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    assert_ne!(safety, id);
    assert_eq!(q("shop", "SELECT v FROM snap_t;").trim(), "one");
    assert_eq!(call("db.snapshots", json!({ "engine": engine, "name": "shop" })).await.as_array().unwrap().len(), 2);
    assert!(c.call("db.restoreSnapshot", json!({ "engine": engine, "name": "shop", "id": "../x" })).await.is_err());

    // Export .sql, then import it gzipped into a database that doesn't exist yet.
    let out = dir.parent().unwrap().parent().unwrap().parent().unwrap().join("export dir");
    std::fs::create_dir_all(&out).unwrap();
    let dump = out.join("shop.sql");
    let e = call("db.export", json!({ "engine": engine, "name": "shop", "path": dump })).await;
    assert!(e["size"].as_u64().unwrap() > 0 && std::fs::read_to_string(&dump).unwrap().contains("snap_t"), "{e}");
    let gz = out.join("shop.sql.gz");
    envkit_core::databases::db_snapshots::gzip(&std::fs::read(&dump).unwrap(), &gz).unwrap();
    let i = call("db.import", json!({ "engine": engine, "name": "copy", "path": gz })).await;
    assert_eq!((i["created"].clone(), i["safetySnapshot"].clone()), (json!(true), Value::Null), "{i}");
    assert_eq!(q("copy", "SELECT v FROM snap_t;").trim(), "one");

    // Databases → ER diagram: the structure only (tables and the foreign key, no rows), with the
    // diagram tool's dialect name; MySQL/MariaDB answers to "mysql" too, as the Databases page names it.
    q("shop", "CREATE TABLE erd_author (id int PRIMARY KEY, name varchar(40)); CREATE TABLE erd_book (id int PRIMARY KEY, author_id int NOT NULL, title varchar(80), FOREIGN KEY (author_id) REFERENCES erd_author(id)); INSERT INTO erd_author VALUES (1, 'kept-out');");
    let (dialect, engines) = if engine == "mariadb" { ("mysql", vec!["mariadb", "mysql"]) } else { ("postgres", vec!["postgres"]) };
    for e in engines {
        let s = call("db.schema", json!({ "engine": e, "database": "shop" })).await;
        assert_eq!(s["dialect"], dialect, "{s}");
        let sql = s["sql"].as_str().unwrap_or_else(|| panic!("{s}"));
        let fk = sql.contains("FOREIGN KEY") && sql.contains("REFERENCES");
        assert!(sql.contains("CREATE TABLE") && sql.contains("erd_author") && sql.contains("erd_book") && sql.contains("snap_t") && fk, "{sql}");
        assert!(!sql.contains("kept-out") && !sql.contains("INSERT INTO") && !sql.contains("FROM stdin"), "no data: {sql}");
        assert!(!sql.lines().any(|l| l.starts_with('\\')), "no psql meta lines: {sql}");
    }
    for bad in [json!({ "engine": engine, "database": "no_such_db" }), json!({ "engine": engine, "database": "../x" }), json!({ "engine": "sqlite", "database": "shop" }), json!({ "engine": engine })] {
        assert!(c.call("db.schema", bad.clone()).await.is_err(), "{bad}");
        assert!(c.call("db.schemaOpen", bad.clone()).await.is_err(), "{bad}");
    }
    erd_open_round(c, engine, dialect).await;
    q("shop", "DROP TABLE erd_book; DROP TABLE erd_author;");

    // A broken file fails and names the safety snapshot taken before it.
    let bad = out.join("bad.sql");
    std::fs::write(&bad, "THIS IS NOT SQL;\n").unwrap();
    let err = c.call("db.import", json!({ "engine": engine, "name": "shop", "path": bad })).await.unwrap_err();
    assert!(err.message.contains("Failed to import bad.sql") && err.message.contains("kept as snapshot"), "{}", err.message);

    // Delete is idempotent; every snapshot can go.
    for s in call("db.snapshots", json!({ "engine": engine, "name": "shop" })).await.as_array().unwrap() {
        for _ in 0..2 {
            call("db.deleteSnapshot", json!({ "engine": engine, "name": "shop", "id": s["id"] })).await;
        }
    }
    assert_eq!(call("db.snapshots", json!({ "engine": engine, "name": "shop" })).await, json!([]));
    call("db.drop", json!({ "engine": engine, "name": "copy" })).await;
    q("shop", "DROP TABLE snap_t;");
    std::fs::remove_dir_all(&out).unwrap();
}

/// Two drops of one database at once, and a snapshot next to a drop: one drop does it with a copy
/// that restores whole, the other finds the database gone and has nothing to copy.
pub async fn drops_at_once_round(c: &Client, engine: &str, q: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let call = |op: &'static str, p: serde_json::Value| async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{engine} {op}: {}", e.message)) };
    let on = json!({ "engine": engine, "name": "twice" });
    call("db.create", on.clone()).await;
    q("twice", "CREATE TABLE t (v varchar(9)); INSERT INTO t VALUES ('kept');");
    let drop = json!({ "engine": engine, "name": "twice", "snapshotFirst": true });
    let (a, b) = tokio::join!(call("db.drop", drop.clone()), call("db.drop", drop.clone()));
    assert_eq!([&a, &b].iter().filter(|r| r["snapshotId"].is_string()).count(), 1, "{a} {b}");
    let done = if a["snapshotId"].is_string() { a } else { b };
    let snaps = call("db.snapshots", on.clone()).await;
    assert_eq!((snaps.as_array().unwrap().len(), &snaps[0]["id"]), (1, &done["snapshotId"]), "{snaps}");
    let back = json!({ "engine": engine, "name": "twice", "id": done["snapshotId"] });
    call("db.restoreSnapshot", back).await;
    assert_eq!(q("twice", "SELECT v FROM t;").trim(), "kept");

    let (snap, gone) = tokio::join!(c.call("db.snapshot", on.clone()), c.call("db.drop", drop));
    let gone = gone.unwrap_or_else(|e| panic!("drop: {}", e.message));
    let mut ids = vec![gone["snapshotId"].clone()];
    ids.extend(snap.ok().map(|s| s["id"].clone()));
    for id in ids {
        call("db.restoreSnapshot", json!({ "engine": engine, "name": "twice", "id": id, "safetySnapshot": false })).await;
        assert_eq!(q("twice", "SELECT v FROM t;").trim(), "kept", "{id}");
    }
    call("db.drop", on.clone()).await;
    for s in call("db.snapshots", on).await.as_array().unwrap() {
        call("db.deleteSnapshot", json!({ "engine": engine, "name": "twice", "id": s["id"] })).await;
    }
}

/// A WordPress blueprint with a dump, given a database that is another project's: refused, what is
/// in it stays, and the new project folder goes again. An empty one takes the dump.
pub async fn blueprint_database_round(c: &Client, dir: &Path, q: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    use std::io::Write;
    let zip = dir.join("starter-wp.zip");
    let mut w = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    let config = "<?php\ndefine( 'DB_NAME', 'x' );\ndefine( 'DB_USER', 'x' );\ndefine( 'DB_PASSWORD', 'x' );\ndefine( 'DB_HOST', 'x' );\n$table_prefix = 'wp_';\n";
    let dump = "DROP TABLE IF EXISTS wp_posts;\nCREATE TABLE wp_posts (v varchar(20));\nINSERT INTO wp_posts VALUES ('blueprint');\nCREATE TABLE wp_options (option_name varchar(64), option_value text);\n";
    for (name, body) in [("wp-config.php", config), ("wp-load.php", "<?php\n"), ("index.php", "<?php\n"), ("db/site.sql", dump)] {
        w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap();
    let bp = c.call("blueprints.add", json!({ "name": "WP starter", "zipPath": zip, "kind": "wordpress", "createDatabase": true })).await.unwrap();
    for db in ["taken_db", "empty_db"] {
        c.call("db.create", json!({ "engine": "mariadb", "name": db })).await.unwrap();
    }
    q("taken_db", "CREATE TABLE wp_posts (v varchar(20)); INSERT INTO wp_posts VALUES ('mine');");
    let projects = PathBuf::from(c.call("settings.paths", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
    let r = c.call("blueprints.createSite", json!({ "blueprintId": bp["id"], "name": "bptaken", "dbName": "taken_db" })).await;
    assert_eq!(q("taken_db", "SELECT v FROM wp_posts;").trim(), "mine", "{r:?}");
    let e = r.unwrap_err();
    assert!(e.message.contains("taken_db") && e.message.contains("1 table"), "{}", e.message);
    assert!(!projects.join("bptaken").exists());
    c.call("blueprints.createSite", json!({ "blueprintId": bp["id"], "name": "bpempty", "dbName": "empty_db" })).await.unwrap_or_else(|e| panic!("createSite: {}", e.message));
    assert_eq!(q("empty_db", "SELECT v FROM wp_posts;").trim(), "blueprint");
    c.call("sites.delete", json!({ "name": "bpempty", "deleteFiles": true })).await.unwrap();
    for db in ["taken_db", "empty_db"] {
        c.call("db.drop", json!({ "engine": "mariadb", "name": db })).await.unwrap();
    }
    c.call("blueprints.remove", json!({ "id": bp["id"] })).await.unwrap();
    std::fs::remove_file(&zip).unwrap();
}

/// Runs SQL as root with an optional password: Ok(stdout) or Err(stderr).
pub type RootSql<'a> = &'a dyn Fn(&str, Option<&str>) -> Result<String, String>;

/// Databases → the saved MySQL root password (a root with a
/// password locked EnvKit's DB tools out with ERROR 1045). The server's root gets a real
/// password; EnvKit's tools fail until it is saved, then list, snapshot, import and the user
/// list work again through MYSQL_PWD; `config` shows "(saved)", never the password; clearing it
/// removes the key. Both go back to no password. `root(sql, password)` runs SQL as root the
/// way EnvKit connects and returns Err with the client's stderr.
pub async fn mysql_root_password_round(c: &Client, data: &Path, root: RootSql<'_>) {
    use serde_json::json;
    let pw = "Ek-r00t pass";
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap_or_default();
    assert_eq!(c.call("databases.hasMysqlRootPassword", json!({})).await.unwrap(), json!(false));
    assert_eq!(c.call("databases.setMysqlRootPassword", json!({ "password": 5 })).await.unwrap_err().message, "The root password must be text.");
    assert_eq!(c.call("databases.setMysqlRootPassword", json!({ "password": "" })).await.unwrap(), json!({ "saved": false }));

    // The root accounts EnvKit connects as (socket = localhost, TCP 127.0.0.1 / ::1) get it.
    let hosts = root("SELECT host FROM mysql.user WHERE user = 'root' AND host IN ('localhost', '127.0.0.1', '::1')", None).unwrap();
    let alter = |to: &str| hosts.lines().map(str::trim).filter(|h| !h.is_empty()).map(|h| format!("ALTER USER 'root'@'{h}' IDENTIFIED BY '{to}';")).collect::<String>();
    root(&alter(pw), None).unwrap();
    let locked = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap_err().message;
    assert!(locked.contains("1045") || locked.contains("Access denied"), "{locked}");

    assert_eq!(c.call("databases.setMysqlRootPassword", json!({ "password": pw })).await.unwrap(), json!({ "saved": true }));
    assert_eq!(c.call("databases.hasMysqlRootPassword", json!({})).await.unwrap(), json!(true));
    assert!(toml().contains("root_password = \"Ek-r00t pass\""), "{}", toml());
    let cfg = c.call("config", json!({})).await.unwrap().to_string();
    assert!(cfg.contains("(saved)") && !cfg.contains(pw), "{cfg}");
    // Connection details (Databases → Connect, the .env block) use the saved root login.
    let conn = c.call("db_connections", json!({})).await.unwrap();
    assert_eq!((conn["mysql"]["username"].clone(), conn["mysql"]["password"].clone()), (json!("root"), json!(pw)), "{conn}");

    c.call("db.create", json!({ "engine": "mariadb", "name": "pwcheck" })).await.unwrap_or_else(|e| panic!("create with the saved password: {}", e.message));
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().contains(&json!("pwcheck")));
    root("CREATE TABLE pwcheck.t (v int); INSERT INTO pwcheck.t VALUES (7);", Some(pw)).unwrap();
    let snap = c.call("db.snapshot", json!({ "engine": "mariadb", "name": "pwcheck" })).await.unwrap_or_else(|e| panic!("snapshot: {}", e.message));
    root("DELETE FROM pwcheck.t;", Some(pw)).unwrap();
    c.call("db.restoreSnapshot", json!({ "engine": "mariadb", "name": "pwcheck", "id": snap["id"] })).await.unwrap_or_else(|e| panic!("restore: {}", e.message));
    assert_eq!(root("SELECT v FROM pwcheck.t", Some(pw)).unwrap().trim(), "7");
    c.call("db.listUsers", json!({ "engine": "mariadb" })).await.unwrap_or_else(|e| panic!("users: {}", e.message));
    for s in c.call("db.snapshots", json!({ "engine": "mariadb", "name": "pwcheck" })).await.unwrap().as_array().unwrap() {
        c.call("db.deleteSnapshot", json!({ "engine": "mariadb", "name": "pwcheck", "id": s["id"] })).await.unwrap();
    }
    c.call("db.drop", json!({ "engine": "mariadb", "name": "pwcheck" })).await.unwrap();

    // Back to no password, on the server and in EnvKit.
    root(&alter(""), Some(pw)).unwrap();
    assert_eq!(c.call("databases.setMysqlRootPassword", json!({ "password": "" })).await.unwrap(), json!({ "saved": false }));
    assert!(!toml().contains("root_password"), "{}", toml());
    c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap();
}

/// MySQL/MariaDB → Settings against a running server: my.ini values read and written, a hand
/// edit in the file kept, the server restarted with the new values, a port change and back,
/// and Restart. `q(database, sql)` runs SQL as root over the socket (TCP on Windows, so the
/// port must be back where it was when it returns).
pub async fn mysql_settings_round(c: &Client, q: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let s = c.call("mysql.settings", json!({})).await.unwrap();
    let ini = PathBuf::from(s["iniPath"].as_str().unwrap_or_else(|| panic!("{s}")));
    assert!(ini.is_file(), "{s}");
    assert_eq!((s["settings"]["max_connections"].clone(), s["settings"]["character_set_server"].clone()), (json!(151), json!("utf8mb4")), "{s}");
    let port = s["port"].as_u64().unwrap() as u16;
    assert_eq!(c.call("mysql.settings", json!({ "version": "0.0.1" })).await.unwrap(), serde_json::Value::Null);

    // A hand edit the form doesn't know about survives a save (#107).
    let text = std::fs::read_to_string(&ini).unwrap();
    std::fs::write(&ini, text.replace("[client]", "# tuned by hand\nmax_heap_table_size=32M\n\n[client]")).unwrap();
    let saved = c
        .call("mysql.saveSettings", json!({ "patch": { "max_connections": 77, "slow_query_log": true, "sql_mode": "STRICT_ALL_TABLES" } }))
        .await
        .unwrap();
    assert_eq!((saved["settings"]["max_connections"].clone(), saved["settings"]["slow_query_log"].clone()), (json!(77), json!(true)), "{saved}");
    let text = std::fs::read_to_string(&ini).unwrap();
    assert!(text.contains("# tuned by hand") && text.contains("max_heap_table_size=32M") && text.contains("max_connections=77"), "{text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("max_connections=")).count(), 1);
    // …and the restarted server runs with all of it.
    assert_eq!(q("mysql", "SELECT @@max_connections, @@max_heap_table_size, @@slow_query_log, @@sql_mode").trim(), "77\t33554432\t1\tSTRICT_ALL_TABLES");
    assert!(c.call("mysql.saveSettings", json!({ "patch": { "sql_mode": "X\n[client]" } })).await.is_err(), "a line break is refused");

    // A new port is written to my.ini ([mysqld] and [client]) and config, and the server moves.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let moved = c.call("mysql.saveSettings", json!({ "patch": { "port": other } })).await.unwrap();
    assert_eq!(moved["port"], json!(other), "{moved}");
    assert_eq!(std::fs::read_to_string(&ini).unwrap().lines().filter(|l| *l == format!("port={other}")).count(), 2);
    let listens = |p: u16| envkit_platform::current().listeners().unwrap().iter().any(|l| l.port == p);
    assert!(listens(other) && !listens(port), "the server moved to {other}");
    c.call("mysql.saveSettings", json!({ "patch": { "port": port, "max_connections": 151, "slow_query_log": false } })).await.unwrap();
    assert!(listens(port));

    let st = c.call("mysql.restart", json!({})).await.unwrap();
    let svc = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mariadb").unwrap().clone();
    assert_eq!(svc["state"], "running", "{svc}");
    assert_eq!(q("mysql", "SELECT @@max_connections").trim(), "151");
}

/// The Electron app's MCP database tools (create_db, *_db_user, *_database_snapshot, and for
/// MySQL list/create/drop_database) on a running engine, by their Electron names and arguments.
pub async fn mcp_db_round(c: &Client, engine: &str) {
    use serde_json::json;
    let call = |tool: &'static str, a: serde_json::Value| async move { c.call(tool, a).await.unwrap_or_else(|e| panic!("{engine} {tool}: {}", e.message)) };
    let dbs = call("create_db", json!({ "engine": engine, "name": "mcp_db" })).await;
    assert!(dbs.as_array().unwrap().contains(&json!("mcp_db")), "{dbs}");
    assert!(c.call("create_db", json!({ "engine": engine, "name": "x", "instance": "10.11.9" })).await.is_err(), "extra instances are refused");
    let users = call("create_db_user", json!({ "engine": engine, "name": "mcp_user", "password": "s3cret", "grants": [{ "database": "mcp_db", "access": "read" }] })).await;
    let u = users.as_array().unwrap().iter().find(|u| u["name"] == "mcp_user").unwrap_or_else(|| panic!("{users}")).clone();
    assert_eq!(u["grants"], json!([{ "database": "mcp_db", "access": "read" }]));
    // The Databases page: this engine's card is running and lists the database and the user.
    for tool in ["databases_overview", "databases.overview"] {
        let o = call(tool, json!({})).await;
        let card = o["engines"].as_array().unwrap().iter().find(|e| e["engine"] == engine).cloned().unwrap_or_else(|| panic!("{o}"));
        assert_eq!((card["installed"].clone(), card["running"].clone(), card.get("error").cloned()), (json!(true), json!(true), None), "{card}");
        assert!(card["databases"].as_array().unwrap().contains(&json!("mcp_db")), "{card}");
        assert!(card["users"].as_array().unwrap().iter().any(|u| u["name"] == "mcp_user"), "{card}");
        assert_eq!(o["engines"].as_array().unwrap().iter().map(|e| e["engine"].clone()).collect::<Vec<_>>(), [json!("mysql"), json!("postgres"), json!("mongodb"), json!("redis")]);
    }
    let shell = call("databases.shell", json!({})).await;
    assert_eq!(shell["engines"].as_array().unwrap().iter().find(|e| e["engine"] == engine).unwrap()["databases"], json!([]), "{shell}");
    let users = call("update_db_user", json!({ "engine": engine, "name": "mcp_user", "grants": [{ "database": "mcp_db", "access": "full" }] })).await;
    assert_eq!(users.as_array().unwrap().iter().find(|u| u["name"] == "mcp_user").unwrap()["grants"], json!([{ "database": "mcp_db", "access": "full" }]));
    assert!(call("list_db_users", json!({ "engine": engine })).await["users"].as_array().unwrap().iter().any(|u| u["name"] == "mcp_user"));
    let users = call("delete_db_user", json!({ "engine": engine, "name": "mcp_user" })).await;
    assert!(!users.as_array().unwrap().iter().any(|u| u["name"] == "mcp_user"));

    let snap = call("snapshot_database", json!({ "engine": engine, "name": "mcp_db" })).await;
    let id = snap["id"].as_str().unwrap().to_string();
    let listed = call("list_database_snapshots", json!({ "engine": engine, "name": "mcp_db" })).await;
    assert_eq!(listed["snapshots"][0]["id"], json!(id), "{listed}");
    let r = call("restore_database_snapshot", json!({ "engine": engine, "name": "mcp_db", "id": id, "safety_snapshot": false })).await;
    assert_eq!((r["restored"]["id"].clone(), r["safetySnapshot"].clone()), (json!(id), serde_json::Value::Null), "{r}");
    c.call("db.deleteSnapshot", json!({ "engine": if engine == "mysql" { "mariadb" } else { engine }, "name": "mcp_db", "id": id })).await.unwrap();
    let dropped = call("drop_db", json!({ "engine": engine, "name": "mcp_db" })).await;
    let kept = call("list_database_snapshots", json!({ "engine": engine, "name": "mcp_db" })).await;
    assert!(dropped["snapshotId"].is_string() && kept["snapshots"][0]["id"] == dropped["snapshotId"] && kept["snapshots"][0]["origin"] == "before-drop", "{dropped} {kept}");
    let dbs = dropped["databases"].clone();
    assert!(!dbs.as_array().unwrap().contains(&json!("mcp_db")));

    if engine == "mysql" {
        assert!(call("create_database", json!({ "name": "mcp_main" })).await.as_array().unwrap().contains(&json!("mcp_main")));
        assert!(call("list_databases", json!({})).await.as_array().unwrap().contains(&json!("mcp_main")));
        assert!(!call("drop_database", json!({ "name": "mcp_main" })).await["databases"].as_array().unwrap().contains(&json!("mcp_main")));
    }
}

/// The Electron app's MCP service tools on a running service (`name` as the Electron app calls
/// it: mysql, postgres, …; `id` as this build lists it): list, stop/start/restart, status_live,
/// stop_all/start_all, and its logs.
pub async fn mcp_service_round(c: &Client, name: &str, id: &str) {
    use serde_json::json;
    let call = |tool: &'static str, a: serde_json::Value| async move { c.call(tool, a).await.unwrap_or_else(|e| panic!("{name} {tool}: {}", e.message)) };
    let state = |st: &serde_json::Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap();
    assert!(call("list_services", json!({})).await.as_array().unwrap().iter().any(|s| s["id"] == id && s["installed"] == true));
    assert_eq!(state(&call("stop_service", json!({ "name": name })).await), json!("stopped"));
    assert_eq!(state(&call("start_service", json!({ "name": name })).await), json!("running"));
    assert_eq!(state(&call("restart_service", json!({ "name": name })).await), json!("running"));
    assert_eq!(state(&call("status_live", json!({})).await), json!("running"));
    assert_eq!(state(&call("stop_all", json!({})).await), json!("stopped"));
    assert_eq!(state(&call("start_all", json!({})).await), json!("running"));
    service_doctor_round(c, name, id).await;
    let logs = call("list_logs", json!({})).await;
    let log = logs.as_array().unwrap().first().unwrap_or_else(|| panic!("no logs: {logs}"))["name"].as_str().unwrap().to_string();
    let t = call("tail_log", json!({ "id": log, "lines": 5 })).await;
    assert!(t["lines"].as_array().is_some_and(|l| l.len() <= 5), "{t}");
}

/// diagnose_service / repair_service on a running service: running with no conflict; stopped
/// with its port held by this test process (the conflict names our pid); repaired once the port
/// is free again (configuration regenerated, started).
async fn service_doctor_round(c: &Client, name: &str, id: &str) {
    use serde_json::json;
    let call = |tool: &'static str, a: serde_json::Value| async move { c.call(tool, a).await.unwrap_or_else(|e| panic!("{name} {tool}: {}", e.message)) };
    let d = call("diagnose_service", json!({ "name": name })).await;
    assert_eq!(d["running"], true, "{d}");
    assert!(!d["issues"].as_array().unwrap().iter().any(|i| i["kind"] == "port-conflict"), "{d}");
    let st = call("list_services", json!({})).await;
    let port = st.as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["ports"][0].as_u64().unwrap() as u16;
    call("stop_service", json!({ "name": name })).await;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let holder = loop {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => break l,
            Err(e) if std::time::Instant::now() > until => panic!("bind {port}: {e}"),
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
        }
    };
    let d = call("diagnose_service", json!({ "name": name })).await;
    let conflict = d["issues"].as_array().unwrap().iter().find(|i| i["kind"] == "port-conflict").unwrap_or_else(|| panic!("no conflict: {d}")).clone();
    assert_eq!(conflict["conflictPid"], std::process::id(), "{d}");
    assert_eq!((d["running"].clone(), conflict["port"].clone()), (json!(false), json!(port)));
    // killConflicting never ends a program that is not EnvKit's: the holder is this test, which
    // the daemon used to hard-kill here.
    let r = call("repair_service", json!({ "name": name, "killConflicting": true })).await;
    assert_eq!(r["diagnosis"]["running"], false, "{r}");
    assert!(r["conflictNotStopped"].as_str().is_some_and(|m| m.contains("is not one of EnvKit's programs, so EnvKit won't stop it.")), "{r}");
    assert!(!r["applied"].as_array().unwrap().iter().any(|a| a.as_str().is_some_and(|a| a.starts_with("stopped "))), "{r}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(), "the foreign holder is untouched");
    drop(holder);
    let r = call("repair_service", json!({ "name": name })).await;
    assert_eq!(r["started"], true, "{r}");
    assert!(r["applied"].as_array().unwrap().contains(&json!("regenerated configuration")), "{r}");
    assert_eq!(r["diagnosis"]["running"], true, "{r}");
    // The Services page's ops (the same engine calls).
    let d = c.call("services.diagnose", json!({ "id": id })).await.unwrap();
    assert_eq!((d["service"].as_str(), d["running"].as_bool()), (Some(id), Some(true)), "{d}");
    let r = c.call("services.repair", json!({ "id": id })).await.unwrap();
    assert_eq!(r["started"], true, "{r}");
}

/// doctor_site for a running web server and a served site: the stack is ok, the site's home page
/// answers (a redirect to HTTPS counts) and its folder and PHP lines are there.
pub async fn doctor_http_round(c: &Client, site: &str) {
    use serde_json::json;
    // set_site_php_version with no version: the site runs on the default PHP.
    let pinned = c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["php"].clone();
    if pinned.is_null() {
        let s = c.call("set_site_php_version", json!({ "name": site, "version": "" })).await.unwrap();
        assert_eq!((s["name"].as_str(), s["php"].clone()), (Some(site), serde_json::Value::Null), "{s}");
    }
    let r = c.call("doctor_site", json!({ "name": site })).await.unwrap();
    let line = |id: &str| r["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).cloned().unwrap_or_else(|| panic!("no {id}: {r}"));
    assert_eq!(r["scope"], "site", "{r}");
    assert_eq!(line("site.http")["status"], "ok", "{r}");
    assert_eq!(line("service.nginx")["status"], "ok", "{r}");
    assert_eq!(line("site.folder")["status"], "ok", "{r}");
    assert_eq!(line("ports.web")["status"], "ok", "{r}");
    assert_eq!(line("data_dir.writable")["status"], "ok", "{r}");
    assert!(line("site.php")["message"].as_str().unwrap().starts_with("Runs PHP "), "{r}");
    let stack = c.call("doctor_site", json!({})).await.unwrap();
    assert_eq!(stack["scope"], "stack");
    assert!(stack["checks"].as_array().unwrap().iter().all(|c| !c["id"].as_str().unwrap().starts_with("site.")), "{stack}");
    let none = c.call("doctor_site", json!({ "name": "no-such-site" })).await.unwrap();
    assert_eq!((none["checks"][0]["id"].clone(), none["ok"].clone()), (json!("site.found"), json!(false)));
}

/// doctor_site on a Laravel-style project whose .env names a database on `engine` ('mysql' |
/// 'postgres', which runs): the database line fails until the database exists, the project lines
/// name what is missing, and the site's services include the database server.
pub async fn doctor_db_round(c: &Client, engine: &str) {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("docapp");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("artisan"), "").unwrap();
    let conn = if engine == "mysql" { "mysql" } else { "pgsql" };
    std::fs::write(root.join(".env"), format!("APP_KEY=\nDB_CONNECTION={conn}\nDB_DATABASE=doctor_db\n")).unwrap();
    c.call("add_site", json!({ "path": root, "name": "docapp" })).await.unwrap();
    let run = || async { c.call("doctor_site", json!({ "name": "docapp" })).await.unwrap() };
    let line = |r: &serde_json::Value, id: &str| r["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).cloned().unwrap_or_else(|| panic!("no {id}: {r}"));
    let db_id = format!("site.database.{engine}");
    let svc_id = format!("service.{engine}");
    let r = run().await;
    assert_eq!(line(&r, &db_id)["status"], "fail", "{r}");
    assert_eq!(line(&r, &svc_id)["status"], "ok", "{r}");
    assert!(line(&r, &svc_id)["message"].as_str().unwrap().ends_with("(docapp needs it)."), "{r}");
    assert_eq!(line(&r, "site.vendor")["status"], "fail");
    assert_eq!(line(&r, "site.env")["status"], "ok");
    assert_eq!(line(&r, "site.app_key")["status"], "fail");
    assert_eq!(r["ok"], false);
    c.call("create_db", json!({ "engine": engine, "name": "doctor_db" })).await.unwrap();
    assert_eq!(line(&run().await, &db_id)["status"], "ok");
    c.call("drop_db", json!({ "engine": engine, "name": "doctor_db" })).await.unwrap();
    c.call("remove_site", json!({ "name": "docapp" })).await.unwrap();
}

/// The Electron app's MCP PHP tools: versions, the default, extensions, and `pick` turned off and
/// on again through set_php_extension (`version` None = the default PHP).
pub async fn mcp_php_round(c: &Client, pick: &str, version: Option<&str>) {
    use serde_json::json;
    let versions = c.call("php_versions", json!({})).await.unwrap();
    let default = c.call("default_php", json!({})).await.unwrap();
    assert!(versions.as_array().unwrap().iter().any(|v| v["version"] == default && v["default"] == true), "{versions} {default}");
    let v = version.map(|v| json!(v)).unwrap_or(serde_json::Value::Null);
    let list = c.call("php_extensions", json!({ "version": v })).await.unwrap();
    let state = |l: &serde_json::Value| l["extensions"].as_array().unwrap().iter().find(|e| e["name"] == pick).map(|e| e["enabled"].clone()).unwrap();
    let was = state(&list);
    let flipped = !was.as_bool().unwrap();
    assert_eq!(state(&c.call("set_php_extension", json!({ "name": pick, "enabled": flipped, "version": v })).await.unwrap()), json!(flipped));
    assert_eq!(state(&c.call("set_php_extension", json!({ "name": pick, "enabled": !flipped, "version": v })).await.unwrap()), was);
}

/// The HTTP status of a POST of `n` bytes to `https://<host>:<https>/` through curl with only
/// EnvKit's CA trusted (`curl` = the OS's curl and its own flags).
pub fn post_status(curl: &[&str], ca: &Path, host: &str, https: u16, n: usize) -> String {
    let out = Command::new(curl[0])
        .args(&curl[1..])
        .args(["-sS", "--max-time", "15", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{http_code}", "--cacert"])
        .arg(ca)
        .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), "--data-binary", &"a".repeat(n), &format!("https://{host}:{https}/")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// nginx's Settings tab against the running nginx: values nginx would refuse are refused,
/// a saved option lands in envkit-http.conf and config.toml and nginx serves with it
/// (a 1 KB body limit answers 413), and Restart brings nginx back.
pub async fn nginx_settings_round(c: &Client, data: &Path, post: &dyn Fn(usize) -> String) {
    use serde_json::json;
    let s = c.call("nginx.settings", json!({})).await.unwrap();
    assert!(!s["version"].as_str().unwrap().is_empty(), "{s}");
    assert_eq!((s["settings"]["fastcgi_read_timeout"].as_str(), s["settings"]["gzip"].as_bool()), (Some("300s"), Some(true)), "{s}");
    let http_conf = PathBuf::from(s["httpConfPath"].as_str().unwrap());
    assert!(http_conf.ends_with("envkit-http.conf"), "{s}");
    let e = c.call("nginx.saveSettings", json!({ "patch": { "fastcgi_read_timeout": "forever" } })).await.unwrap_err();
    assert!(e.message.contains("Invalid nginx value for fastcgi_read_timeout"), "{}", e.message);
    let e = c.call("nginx.saveSettings", json!({ "patch": { "port": 70000 } })).await.unwrap_err();
    assert!(e.message.contains("Invalid nginx HTTP port 70000"), "{}", e.message);
    assert_ne!(post(4096), "413", "the default 1024m takes 4 KB");

    let saved = c.call("nginx.saveSettings", json!({ "patch": { "client_max_body_size": "1KB", "fastcgi_read_timeout": "5 min" } })).await.unwrap();
    assert_eq!((saved["settings"]["client_max_body_size"].as_str(), saved["settings"]["fastcgi_read_timeout"].as_str()), (Some("1k"), Some("5m")), "{saved}");
    let conf = std::fs::read_to_string(&http_conf).unwrap();
    assert!(conf.contains("client_max_body_size 1k;"), "{conf}");
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.contains("[services.nginx.options]") && toml.contains("fastcgi_read_timeout = \"5m\""), "{toml}");
    let main_conf = std::fs::read_to_string(s["configPath"].as_str().unwrap()).unwrap();
    assert!(main_conf.contains("fastcgi_read_timeout 5m;") && main_conf.contains("envkit-http.conf"), "{main_conf}");
    assert_eq!(post(4096), "413", "nginx enforces the saved body size");

    c.call("nginx.saveSettings", json!({ "patch": { "client_max_body_size": "1024m", "fastcgi_read_timeout": "300s" } })).await.unwrap();
    assert_ne!(post(4096), "413");
    let st = c.call("nginx.restart", json!({})).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "{st}");
    assert_ne!(post(64), "000", "nginx answers after Restart");
}

/// Site Sleep and enable/disable against the running nginx (`post` = the HTTP status of a POST
/// of n bytes to the site): asleep answers 503 with the sleep page, "Wake for 1 hour" sets the
/// deadline and a plain wake drops it, a disabled site has no vhost and can't sleep, and the
/// flags land in sites.json the way Electron writes them.
pub async fn site_state_round(c: &Client, data: &Path, site: &str, post: &dyn Fn(usize) -> String) {
    use serde_json::{json, Value};
    let row = |v: &Value| v.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap();
    let awake = post(0);
    assert!(awake != "503" && awake != "000", "{site} answers before sleeping: {awake}");

    let slept = c.call("sites.sleep", json!({ "name": site })).await.unwrap();
    assert_eq!(row(&slept)["asleep"], true, "{slept}");
    assert!(row(&slept)["asleep_since"].as_str().unwrap().ends_with('Z'), "{slept}");
    assert_eq!(post(0), "503", "an asleep site shows the sleep page");
    let page = std::fs::read_to_string(data.join("generated/sleep").join(site).join("local.html")).unwrap();
    assert!(page.contains(&format!("{site}.test is asleep")), "{page}");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!(row(&sites)["asleep"], true, "{sites}");
    c.call("sites.sleep", json!({ "name": site })).await.unwrap();

    let e = c.call("sites.wake", json!({ "name": site, "minutes": 30 })).await.unwrap_err();
    assert!(e.message.contains("Wake duration must be 60 minutes"), "{}", e.message);
    let woke = c.call("sites.wake", json!({ "name": site, "minutes": 60 })).await.unwrap();
    assert_eq!((row(&woke)["asleep"].clone(), row(&woke)["wake_until"].is_string()), (json!(false), true), "{woke}");
    assert_ne!(post(0), "503", "awake again");
    let plain = c.call("sites.wake", json!({ "name": site })).await.unwrap();
    assert!(row(&plain)["wake_until"].is_null(), "a plain wake keeps it awake: {plain}");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!((row(&sites)["asleep"].clone(), row(&sites)["asleep_since"].clone(), row(&sites)["wake_until"].clone()), (json!(false), Value::Null, Value::Null), "{sites}");

    // The MCP tools by name.
    let s = c.call("sleep_site", json!({ "name": site })).await.unwrap();
    assert_eq!((s["name"].as_str(), s["asleep"].clone()), (Some(site), json!(true)), "{s}");
    let s = c.call("wake_site", json!({ "name": site })).await.unwrap();
    assert_eq!(s["asleep"], false, "{s}");

    let off = c.call("set_site_enabled", json!({ "name": site, "enabled": false })).await.unwrap();
    assert_eq!(row(&off)["enabled"], false, "{off}");
    let gone = post(0);
    assert!(gone != "200" && gone != "503", "a disabled site has no vhost: {gone}");
    let e = c.call("sites.sleep", json!({ "name": site })).await.unwrap_err();
    assert!(e.message.contains("is disabled, so it can't show the sleep page"), "{}", e.message);
    let on = c.call("sites.setEnabled", json!({ "name": site, "enabled": true })).await.unwrap();
    assert_eq!(row(&on)["enabled"], true, "{on}");
    assert_eq!(post(0), awake, "enabled again, it answers as before");
    assert!(c.call("sites.sleep", json!({ "name": "no-such-site" })).await.unwrap_err().message.contains("Site not found"));
}

/// The sleep page's wake listener (wake_server.rs, Electron's engine/sleep/wake-server.ts):
/// the asleep site's https page, fetched through the web server from loopback, carries the
/// listener's URL and the site's token; a foreign Host, a wrong token and another site's token
/// are refused; the right one wakes the site (202, polled to `awake`) and the real site answers
/// again. `get(host, path)` is the page body, `post(n)` the HTTP status of a POST.
pub async fn wake_listener_round(c: &Client, data: &Path, site: &str, get: &dyn Fn(&str, &str) -> String, post: &dyn Fn(usize) -> String) {
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    let http = |port: u16, raw: String| {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    c.call("sites.sleep", json!({ "name": site })).await.unwrap();
    assert_eq!(post(0), "503");
    let host = format!("{site}.test");
    let page = get(&host, "/");
    assert!(page.contains(">Wake it up</button>") && page.contains(">Wake for 1 hour</button>"), "the loopback page has the wake buttons: {page}");
    let field = |k: &str| page.split(&format!("\"{k}\":\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no {k} in {page}")).to_string();
    let (url, token) = (field("url"), field("token"));
    let port: u16 = url.strip_prefix("http://127.0.0.1:").unwrap().parse().unwrap();
    let wake_json: Value = serde_json::from_str(&std::fs::read_to_string(data.join("wake.json")).unwrap()).unwrap();
    assert_eq!(wake_json["port"], json!(port), "{wake_json}");
    let secret = wake_json["secret"].as_str().unwrap();
    assert_eq!(token, envkit_core::sites::wake_server::token_with(secret, site));
    assert!(page.contains(&format!("connect-src 'self' {url};")), "{page}");
    // The LAN page (another machine) has no token and no buttons.
    let lan = std::fs::read_to_string(data.join("generated/sleep").join(site).join("lan.html")).unwrap();
    assert!(!lan.contains(&token) && !lan.contains("Wake it up") && lan.contains("Open this site on the computer running EnvKit to wake it."), "{lan}");

    let post_wake = |host_hdr: &str, body: Value| {
        let b = body.to_string();
        http(port, format!("POST /wake?site={site} HTTP/1.1\r\nHost: {host_hdr}\r\nOrigin: https://{host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len()))
    };
    let me = format!("127.0.0.1:{port}");
    let r = post_wake("evil.test", json!({ "site": site, "token": token }));
    assert!(r.starts_with("HTTP/1.1 403"), "a foreign Host is refused: {r}");
    let r = post_wake(&me, json!({ "site": site, "token": "0".repeat(64) }));
    assert!(r.starts_with("HTTP/1.1 403") && r.contains("forbidden"), "a wrong token is refused: {r}");
    let r = post_wake(&me, json!({ "site": site, "token": envkit_core::sites::wake_server::token_with(secret, "another-site") }));
    assert!(r.starts_with("HTTP/1.1 403"), "another site's token is refused: {r}");
    let r = http(port, format!("POST /wake HTTP/1.1\r\nHost: {me}\r\nContent-Length: 4097\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    let r = http(port, format!("OPTIONS /wake?site={site} HTTP/1.1\r\nHost: {me}\r\nOrigin: https://{host}\r\nAccess-Control-Request-Private-Network: true\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 204") && r.contains(&format!("Access-Control-Allow-Origin: https://{host}")) && r.contains("Access-Control-Allow-Private-Network: true"), "{r}");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert!(sites.as_array().unwrap().iter().any(|s| s["name"] == site && s["asleep"] == true), "refused requests leave it asleep: {sites}");

    let r = post_wake(&me, json!({ "site": site, "token": token }));
    assert!(r.starts_with("HTTP/1.1 202") && r.contains("\"ok\":true") && r.contains(&format!("Access-Control-Allow-Origin: https://{host}")), "{r}");
    let status = || http(port, format!("GET /status?site={site}&token={token} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"));
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let r = status();
        if r.ends_with("{\"state\":\"awake\"}") {
            break;
        }
        assert!(!r.contains("\"failed\"") && Instant::now() < until, "{r}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let until = Instant::now() + Duration::from_secs(15);
    while post(0) == "503" {
        assert!(Instant::now() < until, "the real site is back after the wake");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!get(&host, "/").contains("is asleep"));
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert!(sites.as_array().unwrap().iter().any(|s| s["name"] == site && s["asleep"] == false), "{sites}");
}

/// The body of a GET to `https://<host>:<https><path>` through curl with only EnvKit's CA trusted.
pub fn get_body(curl: &[&str], ca: &Path, host: &str, https: u16, path: &str) -> String {
    let out = Command::new(curl[0])
        .args(&curl[1..])
        .args(["-sS", "--max-time", "15", "--cacert"])
        .arg(ca)
        .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}{path}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A server EnvKit doesn't run: answers every request with `<tag> <path>`. Lives with the test.
pub fn tiny_http(tag: &'static str) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut first = String::new();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let _ = r.read_line(&mut first);
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let body = format!("{tag} {}", first.split(' ').nth(1).unwrap_or(""));
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    port
}

/// Reverse-proxy sites (Electron's createProxySite / setSiteProxyPort / MCP add_proxy_site) and a
/// site's served folder (setSiteDocRoot) against the running nginx. `site` has PHP and a root.
pub async fn proxy_and_docroot_round(c: &Client, data: &Path, site: &str, root: &Path, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let (a, b) = (tiny_http("first"), tiny_http("second"));
    let row = |v: &Value, n: &str| v.as_array().unwrap().iter().find(|s| s["name"] == n).cloned().unwrap();
    let r = c.call("sites.createProxy", json!({ "name": "api", "port": a })).await.unwrap();
    assert_eq!(r["proxyPort"], json!(a), "{r}");
    assert!(data.join("proxy-sites").join("api").is_dir(), "the placeholder root");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!((row(&rec, "api")["framework"].clone(), row(&rec, "api")["proxy_port"].clone()), (json!("proxy"), json!(a)), "{rec}");
    assert_eq!(get("api.test", "/v1/ping?x=1"), "first /v1/ping?x=1");
    let v = c.call("sites.setProxyPort", json!({ "name": "api", "port": b })).await.unwrap();
    assert_eq!(row(&v, "api")["proxyPort"], json!(b));
    assert_eq!(get("api.test", "/"), "second /");
    let s = c.call("set_site_proxy_port", json!({ "name": "api", "port": a.to_string() })).await.unwrap();
    assert_eq!(s["proxyPort"], json!(a), "{s}");
    assert!(c.call("sites.createProxy", json!({ "name": "api", "port": a })).await.unwrap_err().message.contains("already registered"));
    assert!(c.call("sites.createProxy", json!({ "name": "bad", "port": 70000 })).await.unwrap_err().message.contains("between 1 and 65535"));
    assert!(c.call("sites.setProxyPort", json!({ "name": site, "port": a })).await.unwrap_err().message.contains("Only reverse-proxy sites"));
    let m = c.call("add_proxy_site", json!({ "name": "api2", "port": b.to_string() })).await.unwrap();
    assert_eq!(m["proxyPort"], json!(b), "{m}");
    assert_eq!(get("api2.test", "/z"), "second /z");
    // The dialog's custom hostname is the site's domain (lowercased); one another site answers to is refused.
    c.call("sites.createProxy", json!({ "name": "api3", "port": b, "domain": "API3-Custom.test" })).await.unwrap_or_else(|e| panic!("createProxy with a domain: {}", e.message));
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!(row(&rec, "api3")["domain"], json!("api3-custom.test"), "{rec}");
    assert_eq!(get("api3-custom.test", "/d"), "second /d");
    let taken = c.call("sites.createProxy", json!({ "name": "api4", "port": b, "domain": "api.test" })).await.unwrap_err().message;
    assert!(taken.contains("already used by site \"api\""), "{taken}");
    assert!(!data.join("proxy-sites").join("api4").exists(), "no folder for a refused site");
    c.call("sites.remove", json!({ "name": "api3" })).await.unwrap();
    c.call("sites.remove", json!({ "name": "api2" })).await.unwrap();
    c.call("sites.remove", json!({ "name": "api" })).await.unwrap();

    // Proxy routes (setSiteProxyRoutes / MCP get_ and set_site_proxy_routes) in front of `site`.
    let host = format!("{site}.test");
    std::fs::write(root.join("proxy-route-check.txt"), "site itself").unwrap();
    let v = c.call("sites.setProxyRoutes", json!({ "name": site, "routes": [{ "path": "/users/", "port": a }, { "path": "/users/admin", "port": b, "strip_prefix": true }] })).await.unwrap();
    assert_eq!(v["routes"][0], json!({ "path": "/users", "port": a, "target": format!("http://127.0.0.1:{a}") }), "{v}");
    assert_eq!(get(&host, "/users"), "first /users", "the exact path, not a 301");
    assert_eq!(get(&host, "/users/42?x=1"), "first /users/42?x=1");
    assert_eq!(get(&host, "/users/admin/7"), "second /7", "the longer prefix wins and is stripped");
    assert!(!get(&host, "/usersx").starts_with("first"), "/usersx is the site's own");
    assert_eq!(get(&host, "/proxy-route-check.txt"), "site itself");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!(row(&rec, site)["proxy_routes"], json!([{ "path": "/users", "port": a }, { "path": "/users/admin", "port": b, "strip_prefix": true }]), "stored as Electron stores them");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(row(&st["sites"], site)["proxy_routes"].as_array().map(Vec::len), Some(2));
    let e = c.call("sites.setProxyRoutes", json!({ "name": site, "routes": [{ "path": "/ok", "port": a }, { "path": "/a b", "port": a }] })).await.unwrap_err();
    assert!(e.message.contains("Proxy route 2 (/a b): A route path can use letters"), "{}", e.message);
    assert_eq!(c.call("get_site_proxy_routes", json!({ "name": site })).await.unwrap()["routes"].as_array().unwrap().len(), 2, "a refused list changes nothing");
    assert!(c.call("set_site_proxy_routes", json!({ "name": site, "routes": [{ "path": "/", "port": a }] })).await.unwrap_err().message.contains("that is the whole site"));
    let m = c.call("set_site_proxy_routes", json!({ "name": site, "routes": format!("[{{\"path\":\"/api\",\"port\":{b}}}]") })).await.unwrap();
    assert_eq!((m["site"].clone(), m["max_routes"].clone(), m["routes"][0]["port"].clone()), (json!(site), json!(50), json!(b)), "{m}");
    assert_eq!(get(&host, "/api/x"), "second /api/x");
    assert!(!get(&host, "/users").starts_with("first"), "replaced, not added");
    c.call("set_site_proxy_routes", json!({ "name": site, "routes": [] })).await.unwrap();
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert!(row(&rec, site).get("proxy_routes").is_none(), "an empty list removes the key");
    assert!(!get(&host, "/api/x").starts_with("second"));
    std::fs::remove_file(root.join("proxy-route-check.txt")).unwrap();

    // The served folder: public/ inside the project, then back to the project folder.
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("public").join("where.txt"), "public folder").unwrap();
    std::fs::write(root.join("where.txt"), "project folder").unwrap();
    assert_eq!(get(&format!("{site}.test"), "/where.txt"), "project folder");
    let v = c.call("sites.setDocRoot", json!({ "name": site, "docRoot": " public " })).await.unwrap();
    assert_eq!(row(&v, site)["docRoot"], "public", "{v}");
    assert_eq!(get(&format!("{site}.test"), "/where.txt"), "public folder");
    assert!(c.call("sites.setDocRoot", json!({ "name": site, "docRoot": "a$b" })).await.is_err(), "a path nginx would read as a variable");
    let v = c.call("sites.setDocRoot", json!({ "name": site, "docRoot": null })).await.unwrap();
    assert_eq!(row(&v, site)["docRoot"], "", "{v}");
    assert_eq!(get(&format!("{site}.test"), "/where.txt"), "project folder");
}

/// One Redis command over RESP, its first reply line.
pub fn redis_cmd(port: u16, cmds: &[&str]) -> Vec<String> {
    use std::io::{BufRead, BufReader, Write};
    let s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut w = s;
    cmds.iter()
        .map(|c| {
            let parts: Vec<&str> = c.split(' ').collect();
            let mut out = format!("*{}\r\n", parts.len());
            for p in parts {
                out.push_str(&format!("${}\r\n{p}\r\n", p.len()));
            }
            w.write_all(out.as_bytes()).unwrap();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            // An array reply (CONFIG GET): read its two bulk strings and give the value.
            if line.starts_with('*') {
                let mut v = String::new();
                for _ in 0..4 {
                    v.clear();
                    r.read_line(&mut v).unwrap();
                }
                return v.trim_end().to_string();
            }
            line.trim_end().to_string()
        })
        .collect()
}

/// Redis's Settings tab against the running redis-server: a password then needs AUTH, the
/// memory cap/policy and appendonly reach the server, clearing the password opens it again.
pub async fn redis_settings_round(c: &Client, port: u16) {
    use serde_json::json;
    let s = c.call("redis.settings", json!({})).await.unwrap();
    assert_eq!((s["port"].clone(), s["password"].clone(), s["appendonly"].clone()), (json!(port), json!(""), json!(false)), "{s}");
    assert!(s["configPath"].as_str().unwrap().ends_with("redis.conf"), "{s}");
    let e = c.call("redis.saveSettings", json!({ "patch": { "password": "a\nb" } })).await.unwrap_err();
    assert!(e.message.contains("one line"), "{}", e.message);
    let s = c.call("redis.saveSettings", json!({ "patch": { "password": "s3cret", "maxmemory": "64mb", "maxmemoryPolicy": "allkeys-lru", "appendonly": true } })).await.unwrap();
    assert_eq!((s["password"].as_str(), s["maxmemoryPolicy"].as_str(), s["appendonly"].clone()), (Some("s3cret"), Some("allkeys-lru"), json!(true)), "{s}");
    assert!(redis_cmd(port, &["PING"])[0].starts_with("-NOAUTH"), "a password asks for AUTH");
    let r = redis_cmd(port, &["AUTH s3cret", "CONFIG GET maxmemory-policy", "CONFIG GET maxmemory", "CONFIG GET appendonly"]);
    assert_eq!(r, ["+OK", "allkeys-lru", "67108864", "yes"], "{r:?}");
    let s = c.call("redis.saveSettings", json!({ "patch": { "password": "", "maxmemory": "", "maxmemoryPolicy": "", "appendonly": false } })).await.unwrap();
    assert_eq!(s["password"], "", "{s}");
    assert_eq!(redis_cmd(port, &["PING", "CONFIG GET appendonly"]), ["+PONG", "no"]);
    let st = c.call("redis.restart", json!({})).await.unwrap();
    assert_eq!(st["state"], "running", "{st}");
}

/// The Databases page's Redis browser against the running redis-server, with a password set
/// (the browser signs in with the configured one): add each key type, scan, read with TTL,
/// edit keeping the TTL, expire/persist, delete, flush, and the expected-condition codes.
pub async fn redis_browser_round(c: &Client, port: u16) {
    use serde_json::{json, Value};
    c.call("redis.saveSettings", json!({ "patch": { "password": "br0wse" } })).await.unwrap();
    let call = |op: &'static str, a: Value| async move {
        let r = c.call(op, a).await.unwrap_or_else(|e| panic!("{op}: {}", e.message));
        assert_eq!(r["ok"], true, "{op}: {r}");
        r["value"].clone()
    };
    let code = |op: &'static str, a: Value| async move { c.call(op, a).await.unwrap()["code"].as_str().unwrap_or("ok").to_string() };
    call("redisBrowser.flushDb", json!({ "db": 3 })).await;
    for (key, value) in [
        ("app:name", json!({ "type": "string", "value": "EnvKit é" })),
        ("app:user:1", json!({ "type": "hash", "value": [["name", "Ada"], ["role", "admin"]] })),
        ("app:queue", json!({ "type": "list", "value": ["a", "b", "c"] })),
        ("app:tags", json!({ "type": "set", "value": ["z", "x", "y"] })),
        ("app:scores", json!({ "type": "zset", "value": [["low", 1], ["high", 9.5]] })),
        ("other[1]", json!({ "type": "string", "value": "x" })),
    ] {
        call("redisBrowser.set", json!({ "db": 3, "key": key, "value": value, "mode": "create" })).await;
    }
    assert_eq!(code("redisBrowser.set", json!({ "db": 3, "key": "app:name", "value": { "type": "string", "value": "y" }, "mode": "create" })).await, "exists");
    let info = call("redisBrowser.info", json!({})).await;
    assert!(info["dbsWithKeys"].as_array().unwrap().contains(&json!(3)) && info["keys"].as_u64().unwrap() >= 6, "{info}");
    let page = call("redisBrowser.scan", json!({ "db": 3, "query": "app:*" })).await;
    let mut keys: Vec<String> = serde_json::from_value(page["keys"].clone()).unwrap();
    keys.sort();
    assert_eq!((keys, page["cursor"].clone()), (vec!["app:name".to_string(), "app:queue".into(), "app:scores".into(), "app:tags".into(), "app:user:1".into()], json!("0")));
    assert_eq!(call("redisBrowser.scan", json!({ "db": 3, "query": "her[1" })).await["keys"], json!(["other[1]"]), "plain text is matched literally");
    let g = call("redisBrowser.get", json!({ "db": 3, "key": "app:name" })).await;
    assert_eq!(g, json!({ "type": "string", "value": "EnvKit é", "length": 9, "truncated": false, "binary": false, "ttlSeconds": null }));
    assert_eq!(call("redisBrowser.get", json!({ "db": 3, "key": "app:user:1" })).await["value"], json!([["name", "Ada"], ["role", "admin"]]));
    assert_eq!(call("redisBrowser.get", json!({ "db": 3, "key": "app:tags" })).await["value"], json!(["x", "y", "z"]));
    assert_eq!(call("redisBrowser.get", json!({ "db": 3, "key": "app:scores" })).await["value"], json!([["low", "1"], ["high", "9.5"]]));
    assert_eq!(call("redisBrowser.get", json!({ "db": 3, "key": "app:queue" })).await["length"], 3);
    // Expiry, kept by an edit; null removes it.
    call("redisBrowser.expire", json!({ "db": 3, "key": "app:queue", "seconds": 600 })).await;
    call("redisBrowser.set", json!({ "db": 3, "key": "app:queue", "value": { "type": "list", "value": ["only"] }, "mode": "replace" })).await;
    let g = call("redisBrowser.get", json!({ "db": 3, "key": "app:queue" })).await;
    assert_eq!(g["value"], json!(["only"]));
    assert!((590..=600).contains(&g["ttlSeconds"].as_i64().unwrap()), "{g}");
    call("redisBrowser.expire", json!({ "db": 3, "key": "app:queue", "seconds": null })).await;
    assert_eq!(call("redisBrowser.get", json!({ "db": 3, "key": "app:queue" })).await["ttlSeconds"], Value::Null);
    assert_eq!(code("redisBrowser.expire", json!({ "db": 3, "key": "app:queue", "seconds": 0 })).await, "invalid");
    call("redisBrowser.delete", json!({ "db": 3, "key": "app:queue" })).await;
    assert_eq!(code("redisBrowser.get", json!({ "db": 3, "key": "app:queue" })).await, "gone");
    assert_eq!(code("redisBrowser.expire", json!({ "db": 3, "key": "app:queue", "seconds": 5 })).await, "gone");
    assert_eq!(code("redisBrowser.set", json!({ "db": 3, "key": "app:queue", "value": { "type": "list", "value": ["a"] }, "mode": "replace" })).await, "gone");
    assert_eq!(code("redisBrowser.scan", json!({ "db": 16, "query": "" })).await, "invalid");
    call("redisBrowser.flushDb", json!({ "db": 3 })).await;
    assert_eq!(call("redisBrowser.scan", json!({ "db": 3, "query": "" })).await["keys"], json!([]));
    assert_eq!(redis_cmd(port, &["PING"])[0].get(..7), Some("-NOAUTH"), "the password stayed on");
    c.call("redis.saveSettings", json!({ "patch": { "password": "" } })).await.unwrap();
    // A stopped server is `stopped`, not an error.
    c.call("services.stop", json!({ "id": "redis" })).await.unwrap();
    assert_eq!(code("redisBrowser.info", json!({})).await, "stopped");
    c.call("services.start", json!({ "id": "redis" })).await.unwrap();
}

/// A site's own domain and aliases (Electron's setSiteDomain / MCP set_site_domain) against the
/// running nginx: the vhost answers on every name with a certificate the CA vouches for, the
/// hosts list carries the names a hosts file can hold, a taken or invalid name is refused, and
/// clearing both brings `<site>.test` back. `root/where.txt` must be served by `site`.
pub async fn domain_round(c: &Client, data: &Path, site: &str, root: &Path, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let row = |v: &Value, n: &str| v.as_array().unwrap().iter().find(|s| s["name"] == n).cloned().unwrap();
    std::fs::write(root.join("where.txt"), "project folder").unwrap();
    let v = c
        .call("sites.setDomain", json!({ "name": site, "domain": " Shop.Example.COM ", "aliases": ["www.shop.example.com", "*.tenants.test", "WWW.shop.example.com", ""], "allowPublic": true }))
        .await
        .unwrap_or_else(|e| panic!("setDomain: {}", e.message));
    let r = row(&v, site);
    assert_eq!((r["hostname"].clone(), r["aliases"].clone()), (json!("shop.example.com"), json!(["www.shop.example.com", "*.tenants.test"])), "{r}");
    assert_eq!(r["defaultHostname"], json!(format!("{site}.test")));
    assert_eq!(r["url"].as_str().unwrap().split(':').nth(1), Some("//shop.example.com"), "{r}");
    for host in ["shop.example.com", "www.shop.example.com", "acme.tenants.test"] {
        assert_eq!(eventually(&|| get(host, "/where.txt"), "project folder"), "project folder", "{host}");
    }
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!((row(&rec, site)["domain"].clone(), row(&rec, site)["aliases"].clone()), (json!("shop.example.com"), json!(["www.shop.example.com", "*.tenants.test"])), "{rec}");
    let h = c.call("hosts.status", json!({})).await.unwrap();
    let names = h["hostnames"].as_array().unwrap();
    // A public custom domain the user confirmed (allowPublic) goes to the helper with --domain
    // (envkit-releases#256); unconfirmed, it would be neither mapped nor in the certificate. A
    // wildcard can't go in a hosts file at all.
    assert!(names.contains(&json!("shop.example.com")) && names.contains(&json!("www.shop.example.com")) && !names.contains(&json!("*.tenants.test")), "{h}");
    assert_eq!(h["skipped"], json!([]), "{h}");

    let other = tiny_http("other");
    c.call("sites.createProxy", json!({ "name": "other", "port": other })).await.unwrap();
    let e = c.call("sites.setDomain", json!({ "name": "other", "domain": "www.shop.example.com" })).await.unwrap_err();
    assert_eq!(e.message, format!("Hostname www.shop.example.com is already used by site \"{site}\""));
    let e = c.call("sites.setDomain", json!({ "name": site, "domain": "*.shop.test" })).await.unwrap_err();
    assert!(e.message.contains("Invalid hostname"), "a wildcard is only an alias: {}", e.message);
    let e = c.call("sites.setDomain", json!({ "name": site, "domain": "ok.test", "aliases": ["a.*.test"] })).await.unwrap_err();
    assert!(e.message.contains("Invalid hostname: a.*.test"), "{}", e.message);
    assert_eq!(eventually(&|| get("shop.example.com", "/where.txt"), "project folder"), "project folder", "a refused change leaves the site as it was");
    c.call("sites.remove", json!({ "name": "other" })).await.unwrap();

    // The MCP tool: a real internet name new to the site is refused (only the user confirms one,
    // in the window), a local one is set. Then the window's save (allowPublic), then back to the
    // default name.
    let e = c.call("set_site_domain", json!({ "name": site, "domain": "", "aliases": ["extra.example.com"] })).await.unwrap_err();
    assert!(e.message.contains("extra.example.com") && e.message.contains("confirm"), "{}", e.message);
    let e = c.call("sites.setDomain", json!({ "name": site, "domain": "mybank.com" })).await.unwrap_err();
    assert_eq!(e.code, "PUBLIC_DOMAIN_NEEDS_CONFIRM", "{}", e.message);
    // A domain EnvKit itself needs is refused even confirmed (review of envkit-releases#256).
    let e = c.call("sites.setDomain", json!({ "name": site, "domain": "github.com", "aliases": ["objects.githubusercontent.com"], "allowPublic": true })).await.unwrap_err();
    assert!(e.message.contains("EnvKit itself needs github.com"), "{}", e.message);
    let m = c.call("sites.setDomain", json!({ "name": site, "domain": null, "aliases": ["extra.example.com"], "allowPublic": true })).await.unwrap();
    let m = row(&m, site);
    assert_eq!((m["hostname"].clone(), m["aliases"].clone()), (json!(format!("{site}.test")), json!(["extra.example.com"])), "{m}");
    assert_eq!(eventually(&|| get("extra.example.com", "/where.txt"), "project folder"), "project folder");
    // Use on this computer off, then on: the leaf drops the real name and carries it again. The
    // switch alone used to leave the old certificate in place, so the name failed over HTTPS.
    let sans = || {
        let meta: Value = serde_json::from_str(&std::fs::read_to_string(data.join("certs").join("sites").join(format!("{site}.json"))).unwrap()).unwrap();
        meta["sans"].as_array().unwrap().iter().any(|n| n == "extra.example.com")
    };
    assert!(sans(), "confirmed: in the certificate");
    c.call("sites.setPublicHosts", json!({ "name": site, "enabled": false })).await.unwrap();
    assert!(!sans(), "switch off: out of the certificate");
    c.call("sites.setPublicHosts", json!({ "name": site, "enabled": true })).await.unwrap();
    assert!(sans(), "switch on again: back in the certificate");
    assert_eq!(eventually(&|| get("extra.example.com", "/where.txt"), "project folder"), "project folder", "served with the new certificate");
    let v = match c.call("sites.setDomain", json!({ "name": site, "domain": null, "aliases": [] })).await {
        Ok(v) => v,
        Err(e) => {
            // Evidence (P29, Windows): is the pair on disk mismatched, or did nginx read it mid-change?
            let again = c.call("apply", json!({})).await.err().map(|e| e.message).unwrap_or_else(|| "apply: nginx -t and reload OK now".into());
            let dir = data.join("certs").join("sites");
            let mut files = vec![];
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let m = e.metadata().unwrap();
                files.push(format!("{} {} {:?}", e.file_name().to_string_lossy(), m.len(), m.modified().ok()));
            }
            let meta = std::fs::read_to_string(dir.join(format!("{site}.json"))).unwrap_or_default();
            panic!("setDomain: {}\n--- {again}\n--- files: {files:#?}\n--- meta: {meta}", e.message);
        }
    };
    assert_eq!((row(&v, site)["hostname"].clone(), row(&v, site)["aliases"].clone()), (json!(format!("{site}.test")), json!([])));
    assert_eq!(eventually(&|| get(&format!("{site}.test"), "/where.txt"), "project folder"), "project folder");
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert!(row(&rec, site).get("domain").is_none(), "{rec}");
}

/// Retries `f` for up to 20 s until it returns `want` (nginx on Windows can keep its old
/// workers answering for a few seconds after a reload); the last answer otherwise.
pub fn eventually(f: &dyn Fn() -> String, want: &str) -> String {
    let until = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let got = f();
        if got == want || std::time::Instant::now() > until {
            return got;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `(status, Location)` of a plain-HTTP request to `http://<host>:<http><path>`.
pub fn http_head(curl: &[&str], host: &str, http: u16, path: &str) -> (String, String) {
    let sink = std::env::temp_dir().join(format!("envkit-head-{}", std::process::id()));
    let out = Command::new(curl[0])
        .args(&curl[1..])
        .args(["-sS", "--max-time", "15", "-o"])
        .arg(&sink)
        .args(["-w", "%{http_code} %{redirect_url}", "--resolve", &format!("{host}:{http}:127.0.0.1"), &format!("http://{host}:{http}{path}")])
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&sink);
    let w = String::from_utf8_lossy(&out.stdout).to_string();
    let (code, loc) = w.split_once(' ').unwrap_or((&w, ""));
    (code.to_string(), loc.trim().to_string())
}

/// Plain HTTP to `addr:port` with a Host header; the body, or "" when nothing answers.
fn http_at(curl: &[&str], addr: &str, port: u16, host: &str, path: &str) -> String {
    let out = Command::new(curl[0])
        .args(&curl[1..])
        .args(["-s", "--max-time", "5", "-H", &format!("Host: {host}"), &format!("http://{addr}:{port}{path}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// LAN access (general.lan_access), a site's LAN port, lan.info / lan.exportCa and
/// settings.save against the running nginx. Expects LAN access unset (Electron's default: every
/// IPv4 interface) and web ports of 1024 or higher.
pub async fn lan_round(c: &Client, data: &Path, site: &str, http: u16, curl: &[&str]) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let root = std::path::PathBuf::from(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["root"].as_str().unwrap());
    std::fs::write(root.join("lan-check.txt"), "lan ok").unwrap();
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap_or_default();
    let row = |v: &Value| v.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap();

    let info = c.call("lan.info", json!({ "site": site })).await.unwrap();
    assert_eq!((info["lanAccess"].clone(), info["webPorts"]["http"].clone(), info["hostnames"][0].clone()), (json!(true), json!(http), json!(host)), "{info}");
    assert_eq!(info["caFingerprint"].as_str().unwrap().split(':').count(), 32, "{info}");
    assert!(info["caFingerprint"].as_str().unwrap().chars().all(|ch| ch == ':' || ch.is_ascii_hexdigit() && !ch.is_ascii_lowercase()));
    if let Some(first) = info["addresses"][0]["address"].as_str() {
        assert_eq!(info["hostsLines"], json!(format!("{first} {host}")), "{info}");
    }
    // The first address this machine can reach itself on (a VPN tunnel's own address may not
    // answer locally): checked with a plain listener on every interface first.
    let probe = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let probe_port = probe.local_addr().unwrap().port();
    let lan_ip = info["addresses"].as_array().unwrap().iter().filter_map(|a| a["address"].as_str()).find(|ip| {
        std::net::TcpStream::connect_timeout(&format!("{ip}:{probe_port}").parse().unwrap(), std::time::Duration::from_millis(500)).is_ok()
    }).map(str::to_string);
    drop(probe);
    if let Some(ip) = &lan_ip {
        assert_eq!(eventually(&|| http_at(curl, ip, http, &host, "/lan-check.txt"), "lan ok"), "lan ok", "LAN access on: the LAN address answers");
    }
    let all = c.call("lan.info", json!({})).await.unwrap();
    assert!(all["hostnames"].as_array().unwrap().contains(&json!(host)));

    // The CA for another device.
    let dest = data.join("exported-ca.crt");
    let r = c.call("lan.exportCa", json!({ "path": dest })).await.unwrap();
    assert_eq!(r["ok"], json!(true));
    assert_eq!(std::fs::read(&dest).unwrap(), std::fs::read(data.join("certs").join("ca.crt")).unwrap());

    // A site's LAN port: any Host, plain HTTP.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let v = c.call("sites.setLanPort", json!({ "name": site, "port": port })).await.unwrap();
    assert_eq!(row(&v)["lanPort"], json!(port), "{}", row(&v));
    assert_eq!(eventually(&|| http_at(curl, "127.0.0.1", port, "anything.example", "/lan-check.txt"), "lan ok"), "lan ok");
    if let Some(ip) = &lan_ip {
        assert!(row(&v)["lanPortUrls"].as_array().unwrap().contains(&json!(format!("http://{ip}:{port}"))));
        assert_eq!(http_at(curl, ip, port, ip, "/lan-check.txt"), "lan ok");
    }
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    assert_eq!(row(&rec)["lan_port"], json!(port));
    let e = c.call("sites.setLanPort", json!({ "name": site, "port": http })).await.unwrap_err();
    assert_eq!(e.message, format!("Port {http} is already used by EnvKit (http). Pick another port."));
    assert!(c.call("sites.setLanPort", json!({ "name": site, "port": 70000 })).await.unwrap_err().message.contains("between 1 and 65535"));
    let busy = tiny_http("busy");
    assert_eq!(c.call("sites.setLanPort", json!({ "name": site, "port": busy })).await.unwrap_err().message, format!("Port {busy} is already in use by another process."));
    assert_eq!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["lanPort"], json!(port), "refusals change nothing");
    let m = c.call("set_site_lan_port", json!({ "name": site, "port": "off" })).await.unwrap();
    assert!(m["lanPort"].is_null(), "{m}");
    assert_eq!(eventually(&|| http_at(curl, "127.0.0.1", port, &host, "/lan-check.txt"), ""), "", "the LAN port is closed");
    let m = c.call("set_site_lan_port", json!({ "name": site, "port": port.to_string() })).await.unwrap();
    assert_eq!(m["lanPort"], json!(port));

    // LAN access off: loopback only, no LAN ports; other Settings keys are kept as given.
    let g = c.call("settings.save", json!({ "patch": { "general": { "lan_access": false, "start_minimized": true } } })).await.unwrap();
    assert_eq!((g["lan_access"].clone(), g["start_minimized"].clone()), (json!(false), json!(true)), "{g}");
    assert!(toml().contains("lan_access = false") && toml().contains("start_minimized = true"), "{}", toml());
    let general = c.call("settings.general", json!({})).await.unwrap();
    assert_eq!((general["lan_access"].clone(), general["start_minimized"].clone(), general["tld"].clone()), (json!(false), json!(true), json!("test")), "{general}");
    assert_eq!(eventually(&|| http_at(curl, "127.0.0.1", http, &host, "/lan-check.txt"), "lan ok"), "lan ok", "loopback still answers");
    assert_eq!(eventually(&|| http_at(curl, "127.0.0.1", port, &host, "/lan-check.txt"), ""), "", "no LAN port while LAN access is off");
    if let Some(ip) = &lan_ip {
        assert_eq!(eventually(&|| http_at(curl, ip, http, &host, "/lan-check.txt"), ""), "", "the LAN address no longer answers");
    }
    assert!(c.call("sites.setLanPort", json!({ "name": site, "port": port + 1 })).await.unwrap_err().message.starts_with("LAN access is off"));
    assert_eq!(c.call("lan.info", json!({})).await.unwrap()["lanAccess"], json!(false));

    let g = c.call("settings.save", json!({ "patch": { "general": { "lan_access": true, "start_minimized": null } } })).await.unwrap();
    assert!(g.get("lan_access").is_none() && g.get("start_minimized").is_none(), "{g}");
    assert!(!toml().contains("lan_access") && !toml().contains("start_minimized"), "turning it back on deletes the key: {}", toml());
    assert_eq!(eventually(&|| http_at(curl, "127.0.0.1", port, "x", "/lan-check.txt"), "lan ok"), "lan ok", "the LAN port is back");
    assert!(c.call("settings.save", json!({ "patch": { "general": { "default_serve_mode": "fast" } } })).await.is_err());
    c.call("sites.setLanPort", json!({ "name": site, "port": null })).await.unwrap();
    std::fs::remove_file(root.join("lan-check.txt")).unwrap();
}

/// Custom config (setSiteCustomConfig / openSiteWebConfig) against the running nginx: the
/// site's own vhost is seeded once, a hand edit is served and survives a re-apply, the sleep
/// page and a LAN port are refused, and turning it off hands the vhost back to EnvKit.
pub async fn custom_config_round(c: &Client, data: &Path, site: &str, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let root = std::path::PathBuf::from(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["root"].as_str().unwrap());
    std::fs::write(root.join("cc-check.txt"), "served").unwrap();
    let record = || -> Value {
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        rec.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap()
    };
    let file = data.join("conf").join("nginx").join("custom").join(format!("{site}.conf"));
    let main = || std::fs::read_to_string(data.join("conf").join("nginx").join("nginx.conf")).unwrap();

    let v = c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap();
    assert_eq!(v.as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["custom_config"], json!(true));
    assert_eq!(record()["custom_config"], json!(true));
    let seeded = std::fs::read_to_string(&file).unwrap();
    assert!(seeded.starts_with("# EnvKit — user-owned nginx vhost.") && seeded.contains(&format!("server_name {host}")), "{seeded}");
    assert!(!main().contains(&format!("# site {site}\n")) && main().contains("custom") && main().contains("*.conf"), "left out of nginx.conf, included instead");
    assert_eq!(eventually(&|| get(&host, "/cc-check.txt"), "served"), "served", "served from its own file");
    let w = c.call("sites.webConfig", json!({ "name": site, "open": false })).await.unwrap();
    assert_eq!(std::path::PathBuf::from(w["path"].as_str().unwrap()), file);

    // A hand edit is the user's: served, and never overwritten by a re-apply.
    let at = seeded.rfind('}').unwrap();
    let edited = format!("{}    location = /custom-check {{ default_type text/plain; return 200 \"custom ok\"; }}\n{}", &seeded[..at], &seeded[at..]);
    std::fs::write(&file, &edited).unwrap();
    c.call("services.restart", json!({ "id": "nginx" })).await.unwrap();
    assert_eq!(eventually(&|| get(&host, "/custom-check"), "custom ok"), "custom ok");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited, "kept as edited");

    assert!(c.call("sites.sleep", json!({ "name": site })).await.unwrap_err().message.contains("uses a custom vhost, so it can't show the sleep page"));
    assert!(c.call("sites.setLanPort", json!({ "name": site, "port": 18999 })).await.unwrap_err().message.contains("custom vhost file"));

    c.call("sites.setCustomConfig", json!({ "name": site, "enabled": false })).await.unwrap();
    assert!(record().get("custom_config") == Some(&json!(false)), "{}", record());
    assert!(!file.exists(), "the file goes with the switch");
    assert!(main().contains(&format!("# site {site}\n")));
    let gone = || if get(&host, "/custom-check") == "custom ok" { "still".to_string() } else { "gone".to_string() };
    assert_eq!(eventually(&gone, "gone"), "gone", "the generated vhost again");
    assert_eq!(get(&host, "/cc-check.txt"), "served");
    let w = c.call("sites.webConfig", json!({ "name": site, "open": false })).await.unwrap();
    assert!(w["path"].as_str().unwrap().ends_with("nginx.conf"), "{w}");
    std::fs::remove_file(root.join("cc-check.txt")).unwrap();
}

/// A site's extra nginx directives and its force-HTTPS switch (Electron's setSiteRewrite)
/// against the running nginx: the directives are served, a php.ini line is refused by the lint
/// and a directive nginx rejects is rolled back, both leaving the site as it was; HTTP is served
/// until the site forces HTTPS. Expects `[general] force_https` unset.
pub async fn rewrite_round(c: &Client, data: &Path, site: &str, http: u16, https: u16, get: &dyn Fn(&str, &str) -> String, head: &dyn Fn(&str, &str) -> (String, String)) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let row = |v: &Value| v.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap();
    let record = || -> Value {
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        rec.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap()
    };
    assert_eq!(eventually(&|| head(&host, "/x?y=1").0, "200"), "200", "plain HTTP is served by default");

    let extra = "location /extra-check {\n  default_type text/plain;\n  return 200 \"extra ok\";\n}";
    let v = c.call("sites.setRewrite", json!({ "name": site, "patch": { "nginx_extra": extra } })).await.unwrap_or_else(|e| panic!("setRewrite: {}", e.message));
    assert_eq!(row(&v)["nginx_extra"], json!(extra));
    let got = eventually(&|| get(&host, "/extra-check"), "extra ok");
    if got != "extra ok" {
        // Evidence for the Windows reload that did not take (P29): the error log and the vhost.
        let log = std::fs::read_to_string(data.join("logs").join("nginx-error.log")).unwrap_or_default();
        let conf = std::fs::read_to_string(data.join("conf").join("nginx").join("nginx.conf")).unwrap_or_default();
        let tail: Vec<&str> = log.lines().rev().take(40).collect();
        panic!("extra directives not served: {got:?}\n--- nginx-error.log (newest first)\n{}\n--- has extra-check: {}", tail.join("\n"), conf.contains("extra-check"));
    }

    let e = c.call("sites.setRewrite", json!({ "name": site, "patch": { "nginx_extra": "max_input_vars = 1000" } })).await.unwrap_err();
    assert!(e.message.starts_with("Custom nginx directives: Line 1: “max_input_vars” looks like a php.ini setting"), "{}", e.message);
    let e = c.call("sites.setRewrite", json!({ "name": site, "patch": { "nginx_extra": "envkit_no_such_directive on;" } })).await.unwrap_err();
    assert!(e.message.contains("envkit_no_such_directive"), "nginx -t names it: {}", e.message);
    assert_eq!(record()["nginx_extra"], json!(extra), "rolled back");
    assert_eq!(eventually(&|| get(&host, "/extra-check"), "extra ok"), "extra ok", "nginx kept serving");

    c.call("sites.setRewrite", json!({ "name": site, "patch": { "force_https": true } })).await.unwrap();
    assert_eq!(record()["force_https"], json!(true));
    let want = format!("301 https://{host}:{https}/x?y=1");
    let got = eventually(&|| { let (c, l) = head(&host, "/x?y=1"); format!("{c} {l}") }, &want);
    let (code, loc) = got.split_once(' ').map(|(c, l)| (c.to_string(), l.to_string())).unwrap_or_default();
    assert_eq!((code.as_str(), loc), ("301", format!("https://{host}:{https}/x?y=1")), "http :{http}");
    assert_eq!(eventually(&|| get(&host, "/extra-check"), "extra ok"), "extra ok", "HTTPS unaffected");
    let v = c.call("sites.setRewrite", json!({ "name": site, "patch": { "force_https": null, "nginx_extra": "" } })).await.unwrap();
    assert!(row(&v)["force_https"].is_null() && row(&v)["nginx_extra"].is_null(), "{}", row(&v));
    assert!(record().get("force_https").is_none() && record().get("nginx_extra").is_none(), "{}", record());
    assert_eq!(eventually(&|| head(&host, "/x").0, "200"), "200");
    assert!(c.call("sites.setRewrite", json!({ "name": site, "patch": { "force_https": "yes" } })).await.is_err());

    // Rewrite templates (the `location /` fallback).
    let root = c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["root"].as_str().unwrap().to_string();
    let root = std::path::PathBuf::from(root);
    std::fs::write(root.join("index.html"), "spa shell").unwrap();
    let v = c.call("sites.setRewrite", json!({ "name": site, "patch": { "rewrite": "spa" } })).await.unwrap();
    assert_eq!(row(&v)["rewrite"], "spa");
    assert_eq!(eventually(&|| get(&host, "/deep/client/route"), "spa shell"), "spa shell");
    c.call("sites.setRewrite", json!({ "name": site, "patch": { "rewrite": "static" } })).await.unwrap();
    assert_eq!(eventually(&|| head(&host, "/deep/client/route").0, "404"), "404");
    assert_eq!(eventually(&|| head(&host, "/index.html").0, "200"), "200");
    let e = c.call("sites.setRewrite", json!({ "name": site, "patch": { "rewrite": "rails" } })).await.unwrap_err();
    assert!(e.message.contains("Unknown rewrite template: rails"), "{}", e.message);
    c.call("sites.setRewrite", json!({ "name": site, "patch": { "rewrite": null } })).await.unwrap();
    assert!(record().get("rewrite").is_none(), "{}", record());
    let php = eventually(&|| if get(&host, "/deep/client/route") == "spa shell" { "spa".into() } else { "php".into() }, "php");
    assert_eq!(php, "php", "back to the PHP front controller");
    std::fs::remove_file(root.join("index.html")).unwrap();
    ssl_round(c, data, site, &root, get).await;
    artisan_round(c, root.parent().unwrap()).await;
    workers_round(c, root.parent().unwrap()).await;
    processes_round(c, root.parent().unwrap()).await;
    create_round(c, get).await;
}

/// Polls `f` for up to 20 s until it holds.
pub async fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Electron's queue workers and scheduler with the real PHP: a stand-in artisan records each
/// run (args, pid) in runs/ and keeps queue:work alive like the real one.
pub async fn workers_round(c: &Client, parent: &Path) {
    use serde_json::{json, Value};
    let root = parent.join("qw");
    let runs = root.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    std::fs::write(
        root.join("artisan"),
        r#"<?php
$a = array_slice($argv, 1);
file_put_contents(__DIR__ . '/runs/' . str_replace(':', '_', $a[0]) . '-' . getmypid() . '.txt', implode(' ', $a));
if (in_array($a[0], ['queue:work', 'queue:listen'], true)) { while (true) { sleep(1); } }
"#,
    )
    .unwrap();
    let seen = |prefix: &str| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&runs).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(prefix)).map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect();
        v.sort();
        v
    };
    let clear = || {
        for e in std::fs::read_dir(&runs).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    };
    c.call("sites.add", json!({ "name": "qw", "root": root })).await.unwrap();
    let status = || async { c.call("sites.workersStatus", json!({ "name": "qw" })).await.unwrap() };

    let v = c
        .call("sites.setQueueWorkers", json!({ "name": "qw", "workers": [
            { "label": "", "enabled": true, "processes": 2, "queue": "emails", "tries": 3 },
            { "label": "Off", "enabled": false },
        ] }))
        .await
        .unwrap_or_else(|e| panic!("setQueueWorkers: {}", e.message));
    let ws = v.as_array().unwrap().iter().find(|s| s["name"] == "qw").unwrap()["queue_workers"].clone();
    assert_eq!((ws[0]["label"].clone(), ws[0]["processes"].clone(), ws[1]["enabled"].clone()), (json!("Worker 1"), json!(2), json!(false)), "{ws}");
    let id = ws[0]["id"].as_str().unwrap().to_string();
    let off = ws[1]["id"].as_str().unwrap().to_string();
    until("two queue:work processes", || seen("queue_work").len() == 2).await;
    assert_eq!(seen("queue_work"), ["queue:work --queue=emails --tries=3", "queue:work --queue=emails --tries=3"]);
    let st = status().await;
    assert_eq!(st["queueWorkers"][0], json!({ "workerId": id, "label": "Worker 1", "running": 2, "total": 2, "state": "running", "log": format!("queue:qw:{id}") }), "{st}");
    assert_eq!(st["queueWorkers"][1]["state"], "stopped");

    // The scheduler: no schedule:work in this app, so schedule:run in a 60 s loop.
    c.call("sites.setScheduler", json!({ "name": "qw", "patch": { "enabled": true } })).await.unwrap();
    until("schedule:run", || seen("schedule_run").len() == 1).await;
    assert_eq!(status().await["scheduler"]["state"], "running");

    // An edit restarts that worker with its new arguments.
    clear();
    let mut edited = ws.clone();
    edited[0]["queue"] = json!("high");
    edited[0]["processes"] = json!(1);
    // The MCP tools take the same path and return the site.
    let site = c.call("set_site_queue_workers", json!({ "name": "qw", "workers": edited })).await.unwrap();
    assert_eq!(site["queue_workers"][0]["queue"], "high", "{site}");
    until("the edited worker", || seen("queue_work") == ["queue:work --queue=high --tries=3"]).await;
    assert_eq!(status().await["queueWorkers"][0]["total"], 1);
    clear();
    let site = c.call("restart_site_queue_worker", json!({ "name": "qw", "workerId": id })).await.unwrap();
    assert_eq!(site["name"], "qw", "{site}");
    until("a restarted worker", || seen("queue_work").len() == 1).await;
    assert_eq!(c.call("sites.restartQueueWorker", json!({ "name": "qw", "workerId": "nope" })).await.unwrap_err().message, "Queue worker not found: nope");
    assert_eq!(c.call("sites.restartQueueWorker", json!({ "name": "qw", "workerId": off })).await.unwrap_err().message, "Queue worker is not enabled for this site");
    c.call("sites.restartScheduler", json!({ "name": "qw" })).await.unwrap();

    // Asleep: nothing runs; awake: everything again.
    c.call("sites.sleep", json!({ "name": "qw" })).await.unwrap();
    let st = status().await;
    assert_eq!((st["queueWorkers"][0]["running"].clone(), st["scheduler"]["state"].clone()), (json!(0), json!("stopped")), "{st}");
    c.call("sites.wake", json!({ "name": "qw" })).await.unwrap();
    assert_eq!(status().await["queueWorkers"][0]["state"], "running");
    let m = c.call("get_site_workers", json!({ "name": "qw" })).await.unwrap();
    assert_eq!(m["queueWorkers"][0]["workerId"], json!(id));

    let e = c.call("sites.setQueueWorkers", json!({ "name": "qw", "workers": [{ "label": "a" }, { "label": "A" }] })).await.unwrap_err();
    assert_eq!(e.message, "Duplicate queue worker label: A");
    let plain = parent.join("plain-site");
    std::fs::create_dir_all(&plain).unwrap();
    c.call("sites.add", json!({ "name": "plain-site", "root": plain })).await.unwrap();
    let e = c.call("sites.setQueueWorkers", json!({ "name": "plain-site", "workers": [] })).await.unwrap_err();
    assert_eq!(e.message, "Queue workers are only available for Laravel sites");
    assert_eq!(c.call("sites.setScheduler", json!({ "name": "plain-site", "patch": { "enabled": true } })).await.unwrap_err().message, "Scheduler is only available for Laravel sites");
    c.call("sites.remove", json!({ "name": "plain-site" })).await.unwrap();

    c.call("sites.setQueueWorkers", json!({ "name": "qw", "workers": [] })).await.unwrap();
    c.call("set_site_scheduler", json!({ "name": "qw", "enabled": false })).await.unwrap();
    let st = status().await;
    assert_eq!((st["queueWorkers"].clone(), st["scheduler"]["state"].clone()), (json!([]), json!("stopped")), "{st}");
    assert_eq!(c.call("sites.restartScheduler", json!({ "name": "qw" })).await.unwrap_err().message, "Scheduler is not enabled for this site");
    c.call("sites.remove", json!({ "name": "qw" })).await.unwrap();
    let _ = Value::Null;
}

/// Electron's sites:artisan / sites:tinkerEval / setFramework with the real PHP: a stand-in
/// `artisan` (prints what it was given) in a shared-hosting layout (public_html/ boots ../core/).
pub async fn artisan_round(c: &Client, parent: &Path) {
    use serde_json::{json, Value};
    let root = parent.join("artie");
    let write = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write("core/bootstrap/app.php", "<?php");
    write("public_html/index.php", "<?php require __DIR__.'/../core/vendor/autoload.php';\n$app = require_once __DIR__.'/../core/bootstrap/app.php';");
    write(
        "core/artisan",
        r#"<?php
$a = array_slice($argv, 1);
$cmd = $a[0] ?? '';
if ($cmd === 'tinker') { echo 'TINKER:' . $a[2]; exit(0); }
if ($cmd === 'optimize:clear') { fwrite(STDERR, 'There are no commands defined in the "optimize" namespace.'); exit(1); }
if ($cmd === 'view:clear') { fwrite(STDERR, 'Command "view:clear" is not defined.'); exit(1); }
if ($cmd === 'fail') { exit(3); }
echo 'ARGS:' . implode('|', $a) . ' CWD:' . basename(getcwd());
"#,
    );
    c.call("sites.add", json!({ "name": "artie", "root": root })).await.unwrap_or_else(|e| panic!("add: {}", e.message));
    let v = c.call("sites.list", json!({})).await.unwrap();
    let row = |v: &Value| v.as_array().unwrap().iter().find(|s| s["name"] == "artie").cloned().unwrap();
    assert_eq!(row(&v)["framework"], "laravel", "public_html/index.php boots ../core");
    let out = c.call("sites.artisan", json!({ "name": "artie", "args": ["route:list", "--json"] })).await.unwrap_or_else(|e| panic!("artisan: {}", e.message));
    assert_eq!(out, json!("ARGS:route:list|--json CWD:core"));
    let out = c.call("sites.artisan", json!({ "name": "artie", "args": ["optimize:clear"] })).await.unwrap();
    assert_eq!(
        out.as_str().unwrap().lines().collect::<Vec<_>>(),
        [
            "This Laravel version has no optimize:clear, so EnvKit cleared each cache instead.",
            "ARGS:cache:clear CWD:core",
            "ARGS:config:clear CWD:core",
            "ARGS:route:clear CWD:core",
            "artisan view:clear: skipped (this Laravel version doesn't have it).",
        ]
    );
    let e = c.call("sites.artisan", json!({ "name": "artie", "args": ["fail"] })).await.unwrap_err();
    assert_eq!(e.message, "artisan fail exited with code 3 (no output — try Open terminal to debug).");
    assert_eq!(c.call("sites.tinkerEval", json!({ "name": "artie", "code": "1 + 1;" })).await.unwrap(), json!("TINKER:dump((1 + 1));"));
    assert_eq!(c.call("run_artisan", json!({ "name": "artie", "args": ["about"] })).await.unwrap(), json!("ARGS:about CWD:core"));
    assert_eq!(c.call("tinker_eval", json!({ "name": "artie", "code": "echo 5;" })).await.unwrap(), json!("TINKER:echo 5;"));

    c.call("sites.setFramework", json!({ "name": "artie", "framework": "generic" })).await.unwrap();
    assert_eq!(c.call("sites.artisan", json!({ "name": "artie", "args": ["about"] })).await.unwrap_err().message, "Not a Laravel project");
    c.call("sites.setFramework", json!({ "name": "artie", "framework": null })).await.unwrap();
    std::fs::remove_file(root.join("core/artisan")).unwrap();
    std::fs::write(root.join("core/artisan.bak"), "").unwrap();
    assert_eq!(c.call("sites.artisan", json!({ "name": "artie", "args": ["about"] })).await.unwrap_err().message, "artisan not found in project root");
    c.call("sites.remove", json!({ "name": "artie" })).await.unwrap();
}

/// Electron's sites:setSsl / sites:sslStatus: a site in letsencrypt mode serves
/// certs/letsencrypt/<host>/ once those files exist (nginx reads them: a mismatched pair there
/// is refused by `nginx -t` and rolled back), local mode drops the ACME fields.
pub async fn ssl_round(c: &Client, data: &Path, site: &str, root: &Path, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let record = || -> Value {
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        rec.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap()
    };
    let conf = || std::fs::read_to_string(data.join("conf").join("nginx").join("nginx.conf")).unwrap_or_default();
    std::fs::write(root.join("tls.txt"), "tls ok").unwrap();
    assert_eq!(c.call("sites.sslStatus", json!({ "name": site })).await.unwrap(), Value::Null);

    // A pair that doesn't match: the local certificate next to another key.
    let dd = envkit_core::DataDir::new(data);
    let (crt, key) = envkit_core::os::ca::site_cert_paths(&dd, site);
    let ca = envkit_core::os::ca::LocalCa::load_or_create(&dd).unwrap();
    ca.ensure_site_cert(&dd, "ssl-probe", "ssl-probe.test", &[]).unwrap();
    let (_, other_key) = envkit_core::os::ca::site_cert_paths(&dd, "ssl-probe");
    let (le_crt, le_key) = envkit_core::os::ca::le_cert_paths(&dd, &host);
    std::fs::create_dir_all(le_crt.parent().unwrap()).unwrap();
    std::fs::write(&le_crt, std::fs::read(&crt).unwrap()).unwrap();
    std::fs::write(&le_key, std::fs::read(&other_key).unwrap()).unwrap();
    let e = c.call("sites.setSsl", json!({ "name": site, "patch": { "mode": "letsencrypt", "email": "me@example.com" } })).await.unwrap_err();
    assert!(e.message.contains("privkey.pem"), "nginx loaded the Let's Encrypt key: {}", e.message);
    assert!(record().get("ssl").is_none(), "rolled back: {}", record());
    assert_eq!(eventually(&|| get(&host, "/tls.txt"), "tls ok"), "tls ok", "nginx kept serving");

    std::fs::write(&le_key, std::fs::read(&key).unwrap()).unwrap();
    let v = c.call("sites.setSsl", json!({ "name": site, "patch": { "mode": "letsencrypt", "email": "me@example.com" } })).await.unwrap();
    let row = v.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap();
    assert_eq!(row["ssl"], json!({ "mode": "letsencrypt", "email": "me@example.com" }));
    assert!(conf().contains("fullchain.pem") && conf().contains("privkey.pem"), "vhost serves the Let's Encrypt pair");
    assert_eq!(eventually(&|| get(&host, "/tls.txt"), "tls ok"), "tls ok");
    c.call("sites.setSsl", json!({ "name": site, "patch": { "email": null, "status": "issued" } })).await.unwrap();
    assert_eq!(c.call("sites.sslStatus", json!({ "name": site })).await.unwrap(), json!({ "mode": "letsencrypt", "status": "issued" }));
    let e = c.call("sites.setSsl", json!({ "name": site, "patch": { "mode": "acme" } })).await.unwrap_err();
    assert!(e.message.contains("Unknown SSL mode"), "{}", e.message);

    c.call("sites.setSsl", json!({ "name": site, "patch": { "mode": "local" } })).await.unwrap();
    assert_eq!(record()["ssl"], json!({ "mode": "local" }), "local drops the ACME fields");
    assert!(!conf().contains("privkey.pem"), "back on the local pair");
    assert_eq!(eventually(&|| get(&host, "/tls.txt"), "tls ok"), "tls ok");
    assert!(c.call("sites.sslStatus", json!({ "name": "no-such-site" })).await.is_err());
    let _ = std::fs::remove_dir_all(le_crt.parent().unwrap());
    std::fs::remove_file(root.join("tls.txt")).unwrap();
}

/// Re-apply, the TLD and Reload all (Electron's apply / setTld / reloadAll) against the running
/// stack: every vhost and certificate moves to the new TLD, config.toml keeps it, an empty TLD is
/// "test" again, and Reload all brings nginx back with a new pid. `root/where.txt` is `site`'s.
pub async fn tld_round(c: &Client, data: &Path, site: &str, root: &Path, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    std::fs::write(root.join("where.txt"), "project folder").unwrap();
    let nginx = |st: &Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").cloned().unwrap();
    let st = c.call("apply", json!({})).await.unwrap_or_else(|e| panic!("apply: {}", e.message));
    assert_eq!(nginx(&st)["state"], "running", "{st}");
    assert_eq!(eventually(&|| get(&format!("{site}.test"), "/where.txt"), "project folder"), "project folder");

    let st = c.call("general.setTld", json!({ "tld": " .Local! " })).await.unwrap_or_else(|e| panic!("setTld: {}", e.message));
    assert_eq!(st["tld"], "local", "{st}");
    assert!(st["sites"].as_array().unwrap().iter().any(|s| s["name"] == site && s["hostname"] == format!("{site}.local")), "{st}");
    assert_eq!(eventually(&|| get(&format!("{site}.local"), "/where.txt"), "project folder"), "project folder", "a certificate for the new name");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("tld = \"local\""));
    let st = c.call("general.setTld", json!({ "tld": "" })).await.unwrap();
    assert_eq!(st["tld"], "test");
    assert_eq!(eventually(&|| get(&format!("{site}.test"), "/where.txt"), "project folder"), "project folder");

    let before = nginx(&c.call("status", json!({})).await.unwrap())["pid"].clone();
    let st = c.call("reloadAll", json!({})).await.unwrap_or_else(|e| panic!("reloadAll: {}", e.message));
    let after = nginx(&st);
    assert_eq!(after["state"], "running", "{st}");
    assert_ne!(after["pid"], before, "nginx was restarted");
    assert_eq!(eventually(&|| get(&format!("{site}.test"), "/where.txt"), "project folder"), "project folder");
}

/// Custom site processes (Electron's setSiteProcesses and the per-process start/stop/restart,
/// #189) with the daemon's own PHP as the command: it must be first on the process's PATH,
/// the working folder and env must reach it, and the quoted `-r` code must survive cmd.exe.
pub async fn processes_round(c: &Client, parent: &Path) {
    use serde_json::{json, Value};
    let root = parent.join("cp");
    let out = parent.join("cp-out");
    std::fs::create_dir_all(root.join("web")).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let runs = || -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = std::fs::read_dir(&out).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap_or_default())).filter(|(_, t)| !t.is_empty()).collect();
        v.sort();
        v
    };
    let clear = || {
        for e in std::fs::read_dir(&out).unwrap().flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    };
    c.call("sites.add", json!({ "name": "cp", "root": root })).await.unwrap();
    let status = || async { c.call("sites.workersStatus", json!({ "name": "cp" })).await.unwrap() };
    let proc_of = |st: &Value, label: &str| st["processes"].as_array().unwrap().iter().find(|p| p["label"] == label).cloned().unwrap();
    let echo = r#"php -r "file_put_contents(getenv('OUT') . '/' . getmypid(), str_replace(chr(92), '/', getcwd()) . '#' . getenv('GREETING')); sleep(120);""#;
    let list = json!([
        { "label": "Echo", "enabled": true, "command": echo, "cwd": root.join("web"), "env": { "GREETING": "hi", "OUT": out } },
        { "label": "Once", "enabled": true, "command": r#"php -r "sleep(2); exit(3);""#, "restart": "never" },
        { "label": "Off", "enabled": false, "command": "php -r \"sleep(120);\"" },
    ]);
    let site = c.call("set_site_processes", json!({ "name": "cp", "processes": list })).await.unwrap();
    let saved = site["processes"].as_array().cloned().unwrap_or_default();
    assert_eq!(saved.len(), 3, "{site}");
    assert_eq!((saved[0]["cwd"].clone(), saved[1]["restart"].clone()), (json!("web"), json!("never")), "an absolute folder inside the site is stored relative: {site}");
    let id = |label: &str| saved.iter().find(|p| p["label"] == label).unwrap()["id"].as_str().unwrap().to_string();
    let (echo_id, off_id) = (id("Echo"), id("Off"));

    until("the Echo process", || runs().len() == 1).await;
    let (pid1, text) = runs()[0].clone();
    assert!(text.ends_with("/web#hi"), "cwd and env reach the process: {text}");
    let st = status().await;
    assert_eq!((proc_of(&st, "Echo")["running"].clone(), proc_of(&st, "Off")["running"].clone()), (json!(true), json!(false)), "{st}");
    assert!(proc_of(&st, "Echo")["pid"].is_u64(), "{st}");
    // restart: never leaves an exited process down, with its exit code.
    let mut once = Value::Null;
    for _ in 0..100 {
        once = proc_of(&status().await, "Once");
        if once["lastExit"] == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!((once["running"].clone(), once["lastExit"].clone(), once["restarts"].clone()), (json!(false), json!(3), json!(0)), "{once}");

    // A hand stop holds through a save that leaves the process unchanged (#189).
    let stopped = c.call("stop_site_process", json!({ "name": "cp", "processId": echo_id })).await.unwrap();
    assert_eq!(stopped["running"], false, "{stopped}");
    clear();
    c.call("sites.setProcesses", json!({ "name": "cp", "processes": saved })).await.unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(runs().is_empty() && proc_of(&status().await, "Echo")["running"] == false, "a stopped process stayed down through the save");
    let started = c.call("start_site_process", json!({ "name": "cp", "processId": echo_id })).await.unwrap();
    assert_eq!(started["running"], true, "{started}");
    until("the started Echo", || runs().len() == 1).await;
    let pid2 = runs()[0].0.clone();
    assert_ne!(pid1, pid2);
    clear();
    let restarted = c.call("restart_site_process", json!({ "name": "cp", "processId": echo_id })).await.unwrap();
    assert_eq!(restarted["running"], true, "{restarted}");
    until("the restarted Echo", || runs().len() == 1).await;
    assert_ne!(runs()[0].0, pid2);
    assert_eq!(c.call("sites.startProcess", json!({ "name": "cp", "processId": off_id })).await.unwrap_err().message, "Process is not enabled for this site");
    assert_eq!(c.call("sites.restartProcess", json!({ "name": "cp", "processId": "nope" })).await.unwrap_err().message, "Process not found: nope");
    assert_eq!(c.call("sites.stopProcess", json!({ "name": "cp", "processId": "nope" })).await.unwrap_err().message, "Process not found: nope");

    // Asleep: nothing runs; awake: it comes back.
    c.call("sites.sleep", json!({ "name": "cp" })).await.unwrap();
    assert_eq!(proc_of(&status().await, "Echo")["running"], false);
    clear();
    c.call("sites.wake", json!({ "name": "cp" })).await.unwrap();
    until("Echo after wake", || runs().len() == 1).await;

    // The Sites page's usage pills (sites.usage): the running Echo is measured under its own
    // label (waking also restarted the short-lived Once, which may still run), the disabled
    // Off never is, and a site nobody opened has no last visit.
    let usage = c.call("sites.usage", json!({})).await.unwrap();
    let cp = &usage["cp"];
    assert!(cp["running"].as_u64().unwrap_or(0) >= 1, "{usage}");
    let groups = cp["groups"].as_array().unwrap();
    let echo_group = groups.iter().find(|g| g["label"] == "Echo").unwrap_or_else(|| panic!("no Echo group: {usage}"));
    assert_eq!(echo_group["kind"], "custom", "{usage}");
    assert!(echo_group["processes"].as_u64().unwrap() >= 1 && echo_group["rssBytes"].as_u64().unwrap() > 0, "{usage}");
    assert!(groups.iter().all(|g| g["label"] == "Echo" || g["label"] == "Once"), "a disabled process is not counted: {usage}");
    assert_eq!(cp["lastVisit"], Value::Null, "{usage}");
    let detail = c.call("site_detail", json!({ "name": "cp" })).await.unwrap();
    assert!(detail["usage"]["groups"].as_array().is_some_and(|g| g.iter().any(|g| g["label"] == "Echo")), "{detail}");

    // The Monitor page (monitor.processes): the site's Echo under `site:cp` with its role,
    // every running service under `service:<id>`, the daemon itself under `app`. The first
    // listing of a daemon may have no CPU window yet; one taken over a second later has.
    let monitor = c.call("monitor.processes", json!({})).await.unwrap();
    assert_eq!(monitor["measured"], true, "{monitor}");
    // macOS: footprint when Apple's /usr/bin/footprint answers on this machine; when it hangs (it can,
    // system-wide) the engine gives up after 5 s and reports rss.
    let metric = if cfg!(target_os = "windows") { "workingSet" } else if cfg!(target_os = "macos") { if footprint_answers() { "footprint" } else { "rss" } } else { "rss" };
    assert_eq!(monitor["memoryMetric"], metric, "{monitor}");
    let mgroups = monitor["groups"].as_array().unwrap();
    let mgroup = |id: &str| mgroups.iter().find(|g| g["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} group: {monitor}"));
    let site_group = mgroup("site:cp");
    assert_eq!((site_group["kind"].clone(), site_group["label"].clone()), (json!("site"), json!("cp")), "{site_group}");
    assert!(site_group["processes"].as_array().unwrap().iter().any(|p| p["role"] == json!({ "kind": "custom", "label": "Echo" })), "{site_group}");
    let app_group = mgroup("app");
    assert!(app_group["processes"].as_array().unwrap().iter().any(|p| p["role"]["type"] == "Daemon" && p["name"].as_str().is_some_and(|n| n.starts_with("envkitd"))), "{app_group}");
    let st = c.call("status", json!({})).await.unwrap();
    for svc in st["services"].as_array().unwrap().iter().filter(|s| s["state"] == "running" && s["pid"].is_u64()) {
        let id = svc["id"].as_str().unwrap();
        // A PHP version only one site uses is listed as a part of that site.
        if mgroups.iter().any(|g| g["kind"] == "site" && g["processes"].as_array().is_some_and(|p| p.iter().any(|p| p["part"] == format!("php:{id}")))) {
            continue;
        }
        let g = mgroup(&format!("service:{id}"));
        assert!(g["kind"] == "service" && g["processes"].as_array().is_some_and(|p| p.iter().any(|p| p["pid"] == svc["pid"])), "{svc} → {g}");
    }
    // "End process" refuses the daemon and a pid whose start time is another's.
    let daemon = app_group["processes"].as_array().unwrap().iter().find(|p| p["role"]["type"] == "Daemon").unwrap();
    let end = |p: &Value, started: &str| json!({ "pid": p["pid"], "started": started });
    let kept = c.call("monitor.endProcess", end(daemon, daemon["started"].as_str().unwrap_or("0"))).await.unwrap();
    assert_eq!(kept, json!({ "ended": false, "reason": "app" }), "{daemon}");
    // (Windows runs the command through cmd, so its php.exe has the same role and may be ended: the
    // process EnvKit started and manages is the one at the top.)
    let echoes: Vec<&Value> = site_group["processes"].as_array().unwrap().iter().filter(|p| p["role"]["label"] == "Echo").collect();
    let echo = *echoes.iter().find(|p| echoes.iter().all(|q| q["pid"] != p["ppid"])).unwrap();
    assert_eq!((echo["part"].as_str().unwrap_or("").split(':').next(), echo["end"].as_str()), (Some("process"), Some("managed")), "{echo}");
    let other = c.call("monitor.endProcess", end(echo, "1")).await.unwrap();
    assert_eq!(other["ended"], false, "{other}");
    let total: u64 = mgroups.iter().map(|g| g["rssBytes"].as_u64().unwrap()).sum();
    assert_eq!(monitor["rssBytes"].as_u64(), Some(total), "{monitor}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let again = c.call("monitor.processes", json!({})).await.unwrap();
    assert_eq!(again["cpuReady"], true, "{again}");
    assert!(again["sampledAt"].as_str().is_some_and(|t| t.ends_with('Z')), "{again}");

    // A missing working folder fails that process alone, by name.
    let bad = json!([{ "label": "Lost", "enabled": true, "command": "php -r \"sleep(120);\"", "cwd": "gone" }]);
    c.call("sites.setProcesses", json!({ "name": "cp", "processes": bad })).await.unwrap();
    let lost = proc_of(&status().await, "Lost");
    assert!(lost["running"] == false && lost["reason"].as_str().unwrap_or_default().contains("does not exist"), "{lost}");
    assert!(c.call("sites.setProcesses", json!({ "name": "cp", "processes": [{ "command": "x", "cwd": "../up" }] })).await.unwrap_err().message.contains("outside the site folder"));

    c.call("sites.setProcesses", json!({ "name": "cp", "processes": [] })).await.unwrap();
    assert_eq!(status().await["processes"], json!([]));
    c.call("sites.remove", json!({ "name": "cp" })).await.unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

/// Electron's createEmptySite (and the create_empty_site MCP tool): the starter page in the
/// projects folder, served at once; refusals named as in Electron.
pub async fn create_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let served = |host: &str| -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let page = get(host, "/");
            if page.contains("Site is live") || Instant::now() > end {
                return page;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let root_of = |list: &Value, name: &str| list.as_array().unwrap().iter().find(|s| s["name"] == name).map(|s| std::path::PathBuf::from(s["root"].as_str().unwrap()));
    c.call("sites.create", json!({ "name": "fresh", "starter": "php" })).await.unwrap_or_else(|e| panic!("sites.create: {}", e.message));
    let list = c.call("sites.list", json!({})).await.unwrap();
    let root = root_of(&list, "fresh").expect("the new site is listed");
    assert!(root.join("index.php").is_file() && root.join("info.php").is_file() && !root.join("index.html").exists());
    let page = served("fresh.test");
    assert!(page.contains("<title>fresh</title>") && page.contains("Site is live · PHP 8."), "the PHP starter runs: {page}");
    let list = c.call("create_empty_site", json!({ "name": "fresh-html" })).await.unwrap();
    let html_root = root_of(&list, "fresh-html").expect("the MCP tool returns the sites");
    assert!(html_root.join("index.html").is_file());
    assert!(served("fresh-html.test").contains("Site is live</div>"));
    let e = c.call("sites.create", json!({ "name": "fresh" })).await.unwrap_err();
    assert_eq!(e.message, "A folder named \"fresh\" already exists in your projects directory.");
    assert_eq!(c.call("sites.create", json!({ "name": "  " })).await.unwrap_err().message, "Enter a project name.");
    for (name, dir) in [("fresh", root), ("fresh-html", html_root)] {
        c.call("sites.remove", json!({ "name": name })).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Electron's createWordPressSite on a running MariaDB, nginx and PHP: the wizard mode through
/// the op (files, database, wp-config, the setup page served) and the auto-install through
/// the MCP tool (the site's title on its home page); refusals as in Electron. Downloads the
/// WordPress zip from EnvKit's mirror once (~27 MB).
pub async fn wordpress_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let until_has = |host: &str, path: &str, want: &str| -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let page = get(host, path);
            if page.contains(want) || Instant::now() > end {
                return page;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let root_of = |list: &Value, name: &str| list.as_array().unwrap().iter().find(|s| s["name"] == name).map(|s| std::path::PathBuf::from(s["root"].as_str().unwrap()));
    let t = Instant::now();
    let r = c.call("sites.createWordPress", json!({ "name": "press" })).await.unwrap_or_else(|e| panic!("createWordPress: {}", e.message));
    eprintln!("wordpress site created in {:.1}s", t.elapsed().as_secs_f32());
    let wp = &r["wordpress"];
    assert_eq!((wp["outcome"].clone(), wp["dbName"].clone(), wp["version"].clone()), (json!("wizard"), json!("press"), json!("7.1.4")), "{r}");
    assert!(wp["installUrl"].as_str().unwrap().ends_with("/wp-admin/install.php"), "{r}");
    let root = root_of(&r["sites"], "press").expect("the new site is listed");
    let config = std::fs::read_to_string(root.join("wp-config.php")).unwrap();
    assert!(config.contains("define( 'DB_NAME', 'press' )") && config.contains("define( 'DB_HOST', '127.0.0.1:") && !config.contains("put your unique phrase here"), "{config}");
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().iter().any(|d| d == "press"));
    let setup = until_has("press.test", "/wp-admin/install.php", "weblog_title");
    assert!(setup.contains("weblog_title"), "the setup wizard is served: {setup}");

    let r = c
        .call("create_wordpress_site", json!({ "name": "press2", "title": "Press Two", "admin_user": "admin", "admin_password": "s3cret-pass!", "admin_email": "admin@example.com" }))
        .await
        .unwrap_or_else(|e| panic!("create_wordpress_site: {}", e.message));
    assert_eq!(r["wordpress"]["outcome"], "installed", "{r}");
    let root2 = root_of(&r["sites"], "press2").unwrap();
    let home = until_has("press2.test", "/", "Press Two");
    assert!(home.contains("Press Two"), "the installed site serves its title: {home}");
    assert!(get("press2.test", "/wp-admin/install.php").contains("already installed"));

    let e = c.call("sites.createWordPress", json!({ "name": "press" })).await.unwrap_err();
    assert_eq!(e.message, "A folder named \"press\" already exists in your projects directory.");
    let e = c.call("sites.createWordPress", json!({ "name": "press3", "dbName": "bad name" })).await.unwrap_err();
    assert_eq!(e.message, "Invalid database name \"bad name\" — use letters, digits and _ (not starting with a digit, max 63).");
    assert!(!root.with_file_name("press3").exists(), "nothing left behind");

    for (name, dir) in [("press", root), ("press2", root2)] {
        c.call("sites.remove", json!({ "name": name })).await.unwrap();
        c.call("db.drop", json!({ "engine": "mariadb", "name": name })).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Composer and a new Laravel project (Electron's composer.ts + createLaravelSite): the phar
/// installed from the mirror, `composer create-project laravel/laravel` run with EnvKit's PHP,
/// the site served from public/ with APP_URL and the Vite cert keys in its .env. Needs PHP and
/// the web server running, and network for Packagist.
pub async fn laravel_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let st = c.call("composer.status", json!({})).await.unwrap();
    if st["installed"] == false {
        let e = c.call("sites.createLaravel", json!({ "name": "shop" })).await.unwrap_err();
        assert_eq!(e.message, "Composer is not installed yet — install it from Settings (it needs PHP), then create the project.");
    }
    let st = c.call("composer.install", json!({})).await.unwrap_or_else(|e| panic!("composer.install: {}", e.message));
    assert_eq!((st["installed"].clone(), st["source"].clone()), (json!(true), json!("envkit")), "{st}");
    let launcher = std::path::PathBuf::from(st["launcher"].as_str().unwrap());
    let body = std::fs::read_to_string(&launcher).unwrap();
    assert!(if cfg!(windows) { body.contains("%~dp0composer.phar") } else { body.starts_with("#!/usr/bin/env php") }, "{body}");
    if cfg!(windows) {
        assert!(std::fs::read_to_string(launcher.with_file_name("composer")).unwrap().contains("/composer.phar' \"$@\""), "the Git Bash twin");
    }

    let e = c.call("create_laravel_site", json!({ "name": "kit", "starter_kit": "acme/kit;rm -rf" })).await.unwrap_err();
    assert!(e.message.starts_with("Invalid starter kit"), "{}", e.message);
    let t = Instant::now();
    let list = c.call("sites.createLaravel", json!({ "name": "Shop App!" })).await.unwrap_or_else(|e| panic!("createLaravel: {}", e.message));
    eprintln!("laravel project created in {:.1}s", t.elapsed().as_secs_f32());
    let site = list.as_array().unwrap().iter().find(|s| s["name"] == "shopapp").cloned().unwrap_or_else(|| panic!("listed: {list}"));
    let root = std::path::PathBuf::from(site["root"].as_str().unwrap());
    assert_eq!((root.file_name().unwrap().to_str(), site["docRoot"].as_str()), (Some("ShopApp"), Some("public")), "{site}");
    assert!(root.join("artisan").is_file() && root.join("vendor").join("autoload.php").is_file());
    assert!(root.join("node_modules").join("vite").is_dir(), "npm install ran after create-project");
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(env.contains(&format!("APP_URL=\"{}\"", https_url(c, "shopapp.test").await)) && env.contains("VITE_DEV_SERVER_CERT=\"") && env.contains("shopapp.crt\""), "{env}");
    assert_eq!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == "shopapp").unwrap()["framework"], "laravel");
    let end = Instant::now() + Duration::from_secs(30);
    let page = loop {
        let page = get("shopapp.test", "/");
        if page.contains("Laravel") || Instant::now() > end {
            break page;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    assert!(page.contains("Laravel"), "the welcome page is served: {page}");
    let e = c.call("sites.createLaravel", json!({ "name": "ShopApp" })).await.unwrap_err();
    assert_eq!(e.message, format!("Folder already exists: {}", root.display()));

    c.call("sites.remove", json!({ "name": "shopapp" })).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// The CLI's Laravel commands against a real daemon with PHP and Composer installed (run after
/// `laravel_round`): `sites-new` creates a project, and `php` / `composer` / `artisan` run the site's
/// tools from its folder and exit with their exit code.
pub async fn cli_tools_round(c: &Client, data: &Path, curl: &[&str], ca: &Path) {
    use envkitd::cli::{self, BufIo, Confirm, Ctx};
    use serde_json::json;
    async fn run(data: &Path, cwd: &Path, args: &[&str]) -> (i32, String, String) {
        let io = BufIo::default();
        let mut ctx = Ctx { data: envkit_core::DataDir::new(data), cwd: cwd.to_path_buf(), io: Box::new(io.clone()), daemon_bin: Some(envkitd()), confirm: Confirm::NoTty };
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = cli::run(&argv, &mut ctx).await;
        (code, io.stdout(), io.stderr())
    }
    let t = Instant::now();
    let (code, out, err) = run(data, data, &["sites-new", "clikit"]).await;
    eprintln!("envkit sites-new took {:.1}s", t.elapsed().as_secs_f32());
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.ends_with("Created Laravel project: clikit\n"), "{out}");
    let list = c.call("sites.list", json!({})).await.unwrap();
    let site = list.as_array().unwrap().iter().find(|s| s["name"] == "clikit").cloned().unwrap_or_else(|| panic!("listed: {list}"));
    let root = PathBuf::from(site["root"].as_str().unwrap());
    assert!(root.join("artisan").is_file());
    let sub = root.join("app");
    assert_eq!(run(data, &sub, &["php", "-r", "exit(3);"]).await.0, 3, "php: the tool's exit code is ours");
    assert_eq!(run(data, &sub, &["php", "-r", "exit(file_exists('artisan') ? 0 : 9);"]).await.0, 9, "php runs in the current folder");
    assert_eq!(run(data, &sub, &["composer", "--version"]).await.0, 0, "composer");
    assert_eq!(run(data, &sub, &["artisan", "--version"]).await.0, 0, "artisan from a sub folder");
    assert_ne!(run(data, &sub, &["artisan", "no:such-command", "--no-interaction"]).await.0, 0, "artisan's failure is ours");
    // Today's skeleton locks guzzle 8 / psr7 3, which no Reverb release accepts yet, so a plain
    // `composer require laravel/reverb` (Electron's command too) fails on a fresh Laravel 13
    // project. Octane's RoadRunner install asks before it adds its spiral packages, and without a
    // terminal the answer is "no". Bring the project to what an app already using both looks like.
    let t = Instant::now();
    let (code, out, err) = run(data, &root, &["composer", "require", "guzzlehttp/guzzle:^7.8", "--with-all-dependencies", "--no-interaction"]).await;
    if code != 0 {
        let (_, vout, verr) = run(data, &root, &["composer", "require", "guzzlehttp/guzzle:^7.8", "--with-all-dependencies", "--no-interaction", "-vvv"]).await;
        let boot = "require 'vendor/autoload.php'; $app = require 'bootstrap/app.php'; try { $app->make(Illuminate\\Contracts\\Console\\Kernel::class)->bootstrap(); echo 'BOOT OK'; } catch (Throwable $e) { for (; $e; $e = $e->getPrevious()) { echo 'BOOT ', get_class($e), ': ', $e->getMessage(), ' @ ', $e->getFile(), ':', $e->getLine(), PHP_EOL; } }";
        let (_, iout, ierr) = run(data, &root, &["php", "-d", "display_errors=stderr", "-r", boot]).await;
        let _ = run(data, &root, &["php", "-m"]).await;
        panic!("guzzle 7 exited {code}: {out}{err}\n-- -vvv: {vout}{verr}\n-- php: {iout}{ierr}");
    }
    if !cfg!(windows) {
        let (code, out, err) = run(data, &root, &["composer", "require", "spiral/roadrunner-http:^3.3.0", "spiral/roadrunner-cli:^2.6.0", "--with-all-dependencies", "--no-interaction"]).await;
        assert_eq!(code, 0, "spiral: {out}{err}");
    }
    eprintln!("project prepared in {:.1}s", t.elapsed().as_secs_f32());
    reverb_round(c, &root, "clikit", curl, ca).await;
    octane_round(c, &root, "clikit", curl, ca).await;
    // The terminals put EnvKit's own PHP first; a distro PHP (services_e2e) has no launcher pin to
    // check, and the MariaDB e2e runs this on every OS with EnvKit's PHP.
    if data.join("services").join("php").is_dir() {
        terminal_round(c, data, &root, "clikit").await;
    }
    // Laravel Boost: refused until the project requires it.
    let st = c.call("sites.boostGuidelineStatus", json!({ "name": "clikit" })).await.unwrap();
    if st["state"] == "unavailable" {
        let e = c.call("sites.addBoostGuideline", json!({ "name": "clikit" })).await.unwrap_err();
        assert_eq!(e.message, "Laravel Boost is not installed in this project (laravel/boost in composer.json).");
        let (code, out, err) = run(data, &root, &["composer", "require", "laravel/boost", "--dev", "--with-all-dependencies", "--no-interaction"]).await;
        assert_eq!(code, 0, "laravel/boost: {out}{err}");
    }
    boost_round(c, &root, "clikit").await;
    let (code, out, _) = run(data, data, &["sites-remove", "clikit"]).await;
    assert_eq!((code, out.ends_with("Removed site: clikit\n")), (0, true), "{out}");
    let launchers = data.join("launchers");
    let left: Vec<_> = std::fs::read_dir(&launchers).map(|d| d.flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("clikit") && !n.to_string_lossy().ends_with(".out")).collect()).unwrap_or_default();
    // `.out` files are the test opener's captured output, not launchers.
    assert!(left.is_empty(), "removing the site removes its launchers: {left:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// CodeIgniter 4 and Roots Bedrock through Composer (Electron's createCodeIgniterSite /
/// createBedrockSite and their prepare steps). Runs after `laravel_round` (Composer installed);
/// needs PHP, the web server and MariaDB running, and network for Packagist.
pub async fn ci_bedrock_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let until_has = |host: &str, path: &str, want: &str| -> String {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let page = get(host, path);
            if page.contains(want) || Instant::now() > end {
                return page;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let t = Instant::now();
    let r = c.call("create_codeigniter_site", json!({ "name": "CI Shop" })).await.unwrap_or_else(|e| panic!("create_codeigniter_site: {}", e.message));
    eprintln!("codeigniter project created in {:.1}s", t.elapsed().as_secs_f32());
    let ci = &r["codeigniter"];
    assert_eq!((ci["name"].as_str(), ci["prepare"]["envCreated"].as_bool(), ci["prepare"]["dbCreated"].as_bool(), ci["prepare"]["dbName"].as_str()), (Some("cishop"), Some(true), Some(true), Some("cishop")), "{r}");
    let site = r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "cishop").cloned().unwrap();
    assert_eq!(site["docRoot"], "public", "{site}");
    let root = std::path::PathBuf::from(site["root"].as_str().unwrap());
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(env.contains("CI_ENVIRONMENT = development") && env.contains(&format!("app.baseURL = '{}/'", https_url(c, "cishop.test").await)) && env.contains("email.SMTPCrypto = ''"), "{env}");
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().iter().any(|d| d == "cishop"));
    let page = until_has("cishop.test", "/", "CodeIgniter");
    assert!(page.contains("CodeIgniter"), "the welcome page is served: {page}");
    let again = c.call("sites.prepareCodeIgniter", json!({ "name": "cishop" })).await.unwrap();
    assert_eq!((again["envCreated"].clone(), again["changedKeys"].clone()), (json!(false), json!([])), "{again}");
    // The other entry points: the app's op creates one more, the MCP tool prepares it.
    // A target folder must be one of the configured project roots; the primary one is.
    let bogus = root.parent().unwrap().join("not-a-root");
    let e = c.call("sites.createCodeIgniter", json!({ "name": "ci3", "targetDir": bogus.to_string_lossy() })).await.unwrap_err();
    assert!(e.message.starts_with("Not a configured project root"), "{}", e.message);
    assert!(!bogus.join("ci3").exists());
    let r = c.call("sites.createCodeIgniter", json!({ "name": "ci2", "targetDir": root.parent().unwrap().to_string_lossy() })).await.unwrap_or_else(|e| panic!("sites.createCodeIgniter: {}", e.message));
    assert_eq!(r["codeigniter"]["prepare"]["dbCreated"], true, "{r}");
    let ci2 = std::path::PathBuf::from(r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "ci2").unwrap()["root"].as_str().unwrap());
    assert!(until_has("ci2.test", "/", "CodeIgniter").contains("CodeIgniter"));
    std::fs::remove_file(ci2.join(".env")).unwrap();
    let p = c.call("prepare_codeigniter_site", json!({ "name": "ci2" })).await.unwrap();
    assert_eq!((p["envCreated"].clone(), p["baseUrl"].clone()), (json!(true), json!(format!("{}/", https_url(c, "ci2.test").await))), "{p}");

    // Bedrock needs PHP 8.3+ as the default: every e2e stack has one (8.4), so this is a real
    // project, created and served, never only the refusal.
    let all = c.call("php.versions", json!({})).await.unwrap();
    let default_php = all.as_array().unwrap().iter().find(|v| v["default"] == true).and_then(|v| v["version"].as_str()).unwrap_or("").to_string();
    assert!(default_php.split('.').take(2).map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>() >= vec![8, 3], "default PHP {default_php}");
    let t = Instant::now();
    let r = c.call("create_bedrock_site", json!({ "name": "bed" })).await.unwrap_or_else(|e| panic!("create_bedrock_site: {}", e.message));
    eprintln!("bedrock project created in {:.1}s", t.elapsed().as_secs_f32());
    let b = &r["bedrock"];
    assert_eq!((b["prepare"]["envCreated"].as_bool(), b["prepare"]["dbCreated"].as_bool(), b["prepare"]["homeUrl"].as_str()), (Some(true), Some(true), Some(https_url(c, "bed.test").await.as_str())), "{r}");
    let site = r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "bed").cloned().unwrap();
    assert_eq!(site["docRoot"], "web", "{site}");
    let bed_root = std::path::PathBuf::from(site["root"].as_str().unwrap());
    let env = std::fs::read_to_string(bed_root.join(".env")).unwrap();
    assert!(env.contains("DB_NAME='bed'") && env.contains(&format!("WP_HOME='{}'", https_url(c, "bed.test").await)) && !env.contains("generateme"), "{env}");
    let setup = until_has("bed.test", "/wp/wp-admin/install.php", "weblog_title");
    assert!(setup.contains("weblog_title"), "WordPress setup is served from web/wp: {setup}");
    let again = c.call("prepare_bedrock_site", json!({ "name": "bed" })).await.unwrap();
    assert_eq!((again["envCreated"].clone(), again["suggestions"].clone()), (json!(false), json!([])), "a user's .env is never rewritten: {again}");
    let r = c.call("sites.createBedrock", json!({ "name": "bed2" })).await.unwrap_or_else(|e| panic!("sites.createBedrock: {}", e.message));
    assert_eq!(r["bedrock"]["prepare"]["dbCreated"], true, "{r}");
    let bed2 = std::path::PathBuf::from(r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "bed2").unwrap()["root"].as_str().unwrap());
    assert!(until_has("bed2.test", "/wp/wp-admin/install.php", "weblog_title").contains("weblog_title"));
    std::fs::write(bed2.join(".env"), "DB_NAME='mine'\n").unwrap();
    let p = c.call("sites.prepareBedrock", json!({ "name": "bed2" })).await.unwrap();
    assert_eq!((p["envCreated"].clone(), p["dbName"].clone()), (json!(false), json!("mine")), "{p}");
    assert!(p["suggestions"].as_array().unwrap().iter().any(|s| s["key"] == "WP_HOME"), "{p}");
    assert_eq!(std::fs::read_to_string(bed2.join(".env")).unwrap(), "DB_NAME='mine'\n", "the user's .env is untouched");
    // Cancelling a create in flight (cancelCreate) stops composer and rolls back what it made.
    let gone = root.parent().unwrap().join("cancelme");
    let (r, cancelled, late) = tokio::join!(c.call("sites.createBedrock", json!({ "name": "cancelme", "opId": "op-cancel-1" })), async {
        let end = Instant::now() + Duration::from_secs(30);
        while !gone.exists() && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        c.call("sites.cancelCreate", json!({ "opId": "op-cancel-1" })).await.unwrap()
    }, async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        c.call("sites.cancelCreate", json!({ "opId": "op-unknown" })).await.unwrap()
    });
    let r = r.unwrap_or_else(|e| panic!("cancelled createBedrock: {}", e.message));
    assert_eq!((cancelled, late), (json!(true), json!(false)), "{r}");
    assert_eq!((r["cancelled"].clone(), r["cleanupErrors"].clone()), (json!(true), json!([])), "{r}");
    assert!(!gone.exists(), "the folder is removed");
    assert!(!c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().any(|s| s["name"] == "cancelme"));
    assert!(!c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().iter().any(|d| d == "cancelme"));
    assert_eq!(c.call("sites.cancelCreate", json!({ "opId": "op-cancel-1" })).await.unwrap(), json!(false), "a finished op can't be cancelled");
    let cleanup = vec![("cishop", root), ("ci2", ci2), ("bed", bed_root), ("bed2", bed2), ("mine", std::path::PathBuf::new())];
    let e = c.call("sites.prepareBedrock", json!({ "name": "cishop" })).await.unwrap_err();
    assert!(e.message.starts_with("\"cishop\" is not a Bedrock project"), "{}", e.message);
    for (name, dir) in cleanup {
        if name != "mine" {
            c.call("sites.remove", json!({ "name": name })).await.unwrap();
            let _ = std::fs::remove_dir_all(dir);
        }
        c.call("db.drop", json!({ "engine": "mariadb", "name": name })).await.unwrap();
    }
}

/// EnvKit's Node.js and new Node projects (Electron's `nodejs` service and createNodeProject):
/// Node installed from the mirror (nodejs.org on Linux), a plain Node project (MCP) and a Vite
/// project (the app's op) scaffolded on it and served through their dev servers. Needs the web
/// server running and network for npm.
pub async fn node_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let until_has = |host: &str, path: &str, want: &str| -> String {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let page = get(host, path);
            if page.contains(want) || Instant::now() > end {
                return page;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    let r = c.call("services.install", json!({ "id": "nodejs" })).await.unwrap_or_else(|e| panic!("install nodejs: {}", e.message));
    // The catalog's default Node (the last entry): 26.x.
    let node = r["service"]["version"].as_str().unwrap_or_default().to_string();
    assert!(r["service"]["installed"] == true && node.starts_with("26."), "{r}");
    let e = c.call("create_node_site", json!({ "name": "x", "framework": "rails" })).await.unwrap_err();
    assert!(e.message.starts_with("Unknown framework \"rails\""), "{}", e.message);

    let list = c.call("create_node_site", json!({ "name": "Node App", "framework": "node" })).await.unwrap_or_else(|e| panic!("create_node_site: {}", e.message));
    let site = list.as_array().unwrap().iter().find(|s| s["name"] == "nodeapp").cloned().unwrap_or_else(|| panic!("{list}"));
    assert!(site["proxyPort"].as_u64().is_some_and(|p| p >= 3000) && site["command"] == "npm run dev", "{site}");
    let node_root = std::path::PathBuf::from(site["root"].as_str().unwrap());
    let page = until_has("nodeapp.test", "/", "<h1>NodeApp</h1>");
    assert!(page.contains("<h1>NodeApp</h1>") && page.contains("EnvKit Node app is running on port"), "served by its dev server on EnvKit's Node: {page}");
    let e = c.call("sites.createNode", json!({ "name": "Node App", "framework": "node" })).await.unwrap_err();
    assert_eq!(e.message, format!("Folder already exists: {}", node_root.display()));
    // The dev server's own controls (Site → Overview): stopped until restarted.
    let st = c.call("sites.stopDevServer", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!(st["state"], "stopped", "{st}");
    let st = c.call("sites.restartDevServer", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!(st["state"], "running", "{st}");
    let s = c.call("restart_dev_server", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!(s["devServer"]["state"], "running", "{s}");
    assert!(until_has("nodeapp.test", "/", "<h1>NodeApp</h1>").contains("<h1>NodeApp</h1>"), "back after the restarts");

    // The site's Node: EnvKit's own, then pinned through .nvmrc (Electron's site Node pin).
    let info = c.call("node.siteInfo", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!((info["nvmrc"].clone(), info["resolved"]["from"].clone(), info["resolved"]["source"].clone(), info["resolved"]["version"].clone()), (json!(null), json!("envkit"), json!("bundled"), json!(node)), "{info}");
    assert_eq!(info["envkitVersions"], json!([node]), "{info}");
    let info = c.call("set_site_node_version", json!({ "name": "nodeapp", "version": "v26" })).await.unwrap();
    assert_eq!((info["nvmrc"].clone(), info["resolved"]["source"].clone(), info["resolved"]["version"].clone(), info["pinRemovable"].clone()), (json!("26"), json!("nvmrc"), json!(node), json!(true)), "{info}");
    assert_eq!(std::fs::read_to_string(node_root.join(".nvmrc")).unwrap(), "26\n");
    assert!(until_has("nodeapp.test", "/", "<h1>NodeApp</h1>").contains("<h1>NodeApp</h1>"), "the dev server came back on the pinned Node");
    let info = c.call("node.setSiteVersion", json!({ "name": "nodeapp", "version": "" })).await.unwrap();
    assert_eq!((info["nvmrc"].clone(), info["pinFile"].clone()), (json!(null), json!(null)), "{info}");
    assert!(!node_root.join(".nvmrc").exists(), "EnvKit's own .nvmrc is removed");
    std::fs::write(node_root.join(".nvmrc"), "18\n").unwrap();
    let info = c.call("node.siteInfo", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!((info["pinLock"].clone(), info["resolved"]["pin"].clone(), info["resolved"]["source"].clone()), (json!("not-ours"), json!("18"), json!("bundled")), "an unmet pin falls back: {info}");
    let e = c.call("node.setSiteVersion", json!({ "name": "nodeapp" })).await.unwrap_err();
    assert!(e.message.starts_with("Left .nvmrc alone: it holds \"18\""), "{}", e.message);
    assert!(c.call("node.setSiteVersion", json!({ "name": "nodeapp", "version": "lts/*" })).await.unwrap_err().message.starts_with("Invalid Node version"));

    let t = Instant::now();
    let list = c.call("sites.createNode", json!({ "name": "vite app", "framework": "vite" })).await.unwrap_or_else(|e| panic!("sites.createNode vite: {}", e.message));
    eprintln!("vite project created in {:.1}s", t.elapsed().as_secs_f32());
    let site = list.as_array().unwrap().iter().find(|s| s["name"] == "viteapp").cloned().unwrap_or_else(|| panic!("{list}"));
    assert_eq!(site["framework"], "vite", "{site}");
    assert!(site["command"].as_str().unwrap().contains("node_modules/vite/bin/vite.js --host 127.0.0.1 --port"), "{site}");
    let vite_root = std::path::PathBuf::from(site["root"].as_str().unwrap());
    let page = until_has("viteapp.test", "/", "<div id=\"root\">");
    assert!(page.contains("<div id=\"root\">") && page.contains("/@vite/client"), "Vite's dev server answers through the .test host: {page}");

    scripts_checks(c, &node_root).await;
    prod_serve_checks(c, &until_has, &node_root).await;
    let moved = set_root_checks(c, &until_has, &node_root, &vite_root).await;

    for (name, dir) in [("nodeapp", node_root), ("viteapp", vite_root)] {
        c.call("sites.remove", json!({ "name": name })).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
    let _ = std::fs::remove_dir_all(moved);
}

/// package.json scripts (Electron's Site → Scripts): listed with the package manager's
/// commands, and run inside EnvKit on the site's Node with their output kept.
async fn scripts_checks(c: &Client, node_root: &std::path::Path) {
    use serde_json::json;
    let info = c.call("list_site_scripts", json!({ "name": "viteapp" })).await.unwrap();
    assert_eq!((info["runner"].clone(), info["installCommand"].clone(), info["devScript"].clone()), (json!("npm"), json!("npm install"), json!("dev")), "{info}");
    let build = info["scripts"].as_array().unwrap().iter().find(|s| s["name"] == "build").cloned().unwrap_or_else(|| panic!("{info}"));
    assert_eq!((build["runnable"].clone(), build["runCommand"].clone()), (json!(true), json!("npm run build")), "{build}");

    // Scripts that print, fail and keep running, all on the site's Node (there may be none on PATH).
    for (file, body) in [("hello.js", "console.log('hi from ' + process.version); console.error('to stderr');"), ("bad.js", "process.exit(3);"), ("loop.js", "setInterval(() => console.log('tick'), 200);")] {
        std::fs::write(node_root.join(file), body).unwrap();
    }
    let mut pkg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(node_root.join("package.json")).unwrap()).unwrap();
    for (k, v) in [("hello", "node hello.js"), ("bad", "node bad.js"), ("loop", "node loop.js"), ("a b", "echo no")] {
        pkg["scripts"][k] = json!(v);
    }
    std::fs::write(node_root.join("package.json"), serde_json::to_string_pretty(&pkg).unwrap()).unwrap();
    let info = c.call("sites.scripts", json!({ "name": "nodeapp" })).await.unwrap();
    let row = |n: &str| info["scripts"].as_array().unwrap().iter().find(|s| s["name"] == n).cloned().unwrap();
    assert_eq!((row("a b")["runnable"].clone(), row("a b")["runCommand"].clone(), row("hello")["command"].clone()), (json!(false), json!(null), json!("node hello.js")), "{info}");
    assert_eq!(info["devScript"], "dev", "{info}");

    let done = |script: &'static str| async move {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let out = c.call("sites.scriptRunOutput", json!({ "name": "nodeapp", "script": script })).await.unwrap();
            if out["info"]["state"] != "running" || Instant::now() > end {
                return out;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let run = c.call("sites.startScriptRun", json!({ "name": "nodeapp", "script": "hello" })).await.unwrap_or_else(|e| panic!("startScriptRun: {}", e.message));
    assert_eq!((run["state"].clone(), run["command"].clone()), (json!("running"), json!("npm run hello")), "{run}");
    let out = done("hello").await;
    assert_eq!((out["info"]["state"].clone(), out["info"]["exitCode"].clone()), (json!("exited"), json!(0)), "{out}");
    let text = out["text"].as_str().unwrap();
    assert!(text.starts_with("$ npm run hello\n") && text.contains("hi from v26.") && text.contains("to stderr") && !text.contains('\r'), "{text}");
    c.call("sites.startScriptRun", json!({ "name": "nodeapp", "script": "bad" })).await.unwrap();
    let out = done("bad").await;
    assert!(out["info"]["state"] == "failed" && out["info"]["exitCode"].as_i64().is_some_and(|c| c != 0), "{out}");

    c.call("sites.startScriptRun", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap();
    let e = c.call("sites.startScriptRun", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap_err();
    assert_eq!(e.message, "\"loop\" is already running.");
    let end = Instant::now() + Duration::from_secs(30);
    while !c.call("sites.scriptRunOutput", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap()["text"].as_str().unwrap().contains("tick") && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let runs = c.call("sites.scriptRuns", json!({ "name": "nodeapp" })).await.unwrap();
    let order: Vec<&str> = runs.as_array().unwrap().iter().map(|r| r["script"].as_str().unwrap()).collect();
    assert_eq!(order, ["loop", "bad", "hello"], "newest first: {runs}");
    assert_eq!(c.call("sites.stopScriptRun", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap(), json!(true));
    let out = done("loop").await;
    assert_eq!(out["info"]["state"], "stopped", "{out}");
    assert!(out["text"].as_str().unwrap().contains("tick"), "{out}");
    assert_eq!(c.call("sites.stopScriptRun", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap(), json!(false));
    c.call("sites.clearScriptRun", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap();
    assert_eq!(c.call("sites.scriptRunOutput", json!({ "name": "nodeapp", "script": "loop" })).await.unwrap(), json!(null));

    // Git status straight from .git (there may be no git binary on PATH).
    assert_eq!(c.call("sites.gitStatus", json!({ "name": "nodeapp" })).await.unwrap(), json!({ "isRepo": false }));
    let g = node_root.join(".git");
    std::fs::create_dir_all(g.join("refs").join("heads")).unwrap();
    std::fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(g.join("refs").join("heads").join("main"), format!("{}\n", "a".repeat(40))).unwrap();
    std::fs::write(g.join("config"), "[remote \"origin\"]\n\turl = https://github.com/acme/shop.git\n").unwrap();
    let st = c.call("sites.gitStatus", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!((st["branch"].clone(), st["sync"].clone(), st["github"]["url"].clone()), (json!("main"), json!("no-upstream"), json!("https://github.com/acme/shop")), "{st}");

    let refuse = |script: &'static str| async move { c.call("sites.startScriptRun", json!({ "name": "nodeapp", "script": script })).await.unwrap_err().message };
    assert_eq!(refuse("nope").await, "No \"nope\" script in package.json.");
    assert_eq!(refuse("a b").await, "The script name \"a b\" can't be run from EnvKit — run it in a terminal.");
}

/// The site Git panel (Electron's git-ops.ts and Tools → Git): EnvKit's own git installed
/// (Windows: PortableGit; macOS: the mirrored build; Linux refuses and uses the system git),
/// then a repository with a local "remote" driven only through EnvKit's ops and MCP tools.
pub async fn git_round(c: &Client) {
    use serde_json::json;
    let st = c.call("git.status", json!({})).await.unwrap();
    if cfg!(any(windows, target_os = "macos")) {
        let t = Instant::now();
        let st = c.call("git.install", json!({})).await.unwrap_or_else(|e| panic!("git.install: {}", e.message));
        eprintln!("installed git {} in {:.1}s", st["version"], t.elapsed().as_secs_f32());
        assert_eq!((st["installed"].clone(), st["source"].clone(), st["updateAvailable"].clone()), (json!(true), json!("bundled"), json!(false)), "{st}");
        assert_eq!(c.call("git.status", json!({})).await.unwrap()["gitExe"], st["gitExe"]);
    } else {
        assert_eq!(c.call("git.install", json!({})).await.unwrap_err().message, "Git install is only supported on Windows and macOS.");
        assert_eq!((st["installed"].clone(), st["source"].clone()), (json!(true), json!("system")), "{st}");
    }
    let git = std::path::PathBuf::from(c.call("git.status", json!({})).await.unwrap()["gitExe"].as_str().unwrap());
    let sh = |dir: &std::path::Path, args: &[&str]| {
        let out = std::process::Command::new(&git).arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let projects = std::path::PathBuf::from(c.call("status", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
    let (root, remote, other) = (projects.join("gitsite"), projects.join("gitsite-remote.git"), projects.join("gitsite-other"));
    for d in [&root, &remote] {
        std::fs::create_dir_all(d).unwrap();
    }
    sh(&remote, &["init", "--bare", "-b", "main"]);
    std::fs::write(root.join("index.php"), "<?php echo 'v1';\n").unwrap();
    sh(&root, &["init", "-b", "main"]);
    let identity = |d: &std::path::Path| {
        sh(d, &["config", "user.name", "EnvKit Test"]);
        sh(d, &["config", "user.email", "test@envkit.test"]);
        sh(d, &["config", "core.autocrlf", "false"]);
    };
    identity(&root);
    sh(&root, &["remote", "add", "origin", remote.to_str().unwrap()]);
    c.call("sites.add", json!({ "name": "gitsite", "root": root.to_string_lossy() })).await.unwrap();

    let ov = c.call("git_overview", json!({ "name": "gitsite" })).await.unwrap();
    let d = &ov["detail"];
    assert_eq!((d["branch"].clone(), d["clean"].clone(), d["files"][0]["path"].clone(), d["files"][0]["kind"].clone(), ov["log"].clone()), (json!("main"), json!(false), json!("index.php"), json!("untracked"), json!([])), "{ov}");
    let run = |action: &'static str, payload: serde_json::Value| async move { c.call("sites.gitRun", json!({ "name": "gitsite", "action": action, "payload": payload })).await };
    let files = || async { c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap()["detail"]["files"].clone() };
    run("stage", json!({ "file": "index.php" })).await.unwrap();
    assert_eq!((files().await[0]["staged"].clone(), files().await[0]["kind"].clone()), (json!(true), json!("added")));
    assert_eq!(run("stage", json!({})).await.unwrap_err().message, "No file specified to stage.");
    assert_eq!(run("commit", json!({ "message": " " })).await.unwrap_err().message, "A commit message is required.");
    c.call("git_action", json!({ "name": "gitsite", "action": "commit", "payload": { "message": "first" } })).await.unwrap_or_else(|e| panic!("commit: {}", e.message));
    let ov = c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap();
    assert_eq!((ov["log"][0]["subject"].clone(), ov["log"][0]["author"].clone(), ov["detail"]["clean"].clone()), (json!("first"), json!("EnvKit Test"), json!(true)), "{ov}");
    run("push", json!({})).await.unwrap_or_else(|e| panic!("push: {}", e.message));
    let ov = c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap();
    assert_eq!((ov["detail"]["upstream"].clone(), ov["branches"]["list"][0]["upstream"].clone(), ov["branches"]["current"].clone()), (json!("origin/main"), json!("origin/main"), json!("main")), "{ov}");
    assert_eq!(c.call("sites.gitStatus", json!({ "name": "gitsite" })).await.unwrap()["sync"], "synced");

    // A diff, then a discard that keeps a copy (MCP asks for confirm first).
    std::fs::write(root.join("index.php"), "<?php echo 'v2';\n").unwrap();
    run("stage", json!({ "file": "index.php" })).await.unwrap();
    assert_eq!((files().await[0]["staged"].clone(), files().await[0]["kind"].clone()), (json!(true), json!("modified")));
    let staged = c.call("sites.gitDiff", json!({ "name": "gitsite", "file": "index.php", "staged": true })).await.unwrap();
    assert!(staged.as_str().unwrap().contains("-<?php echo 'v1';"), "{staged}");
    run("unstage", json!({ "file": "index.php" })).await.unwrap();
    assert_eq!(files().await[0]["staged"], false);
    let diff = c.call("sites.gitDiff", json!({ "name": "gitsite", "file": "index.php" })).await.unwrap();
    assert!(diff.as_str().unwrap().contains("+<?php echo 'v2';"), "{diff}");
    let e = c.call("git_action", json!({ "name": "gitsite", "action": "discardFile", "payload": { "file": "index.php" } })).await.unwrap_err();
    assert!(e.message.starts_with("discardFile overwrites uncommitted changes"), "{}", e.message);
    let r = c.call("git_action", json!({ "name": "gitsite", "action": "discardFile", "payload": { "file": "index.php", "confirm": true } })).await.unwrap();
    let out = r["output"].as_str().unwrap();
    let backup = out.split("A copy was saved to ").nth(1).unwrap_or_else(|| panic!("{out}"));
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "<?php echo 'v2';\n");
    assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap(), "<?php echo 'v1';\n");
    assert!(run("discardFile", json!({ "file": "../x", "confirm": true })).await.unwrap_err().message.starts_with("Refusing to discard a path outside the repository"));
    // The confirmation is the op's own: the raw op refuses without it too, not only the MCP tool.
    std::fs::write(root.join("index.php"), "<?php echo 'v3';\n").unwrap();
    assert!(run("discardFile", json!({ "file": "index.php" })).await.unwrap_err().message.starts_with("discardFile overwrites uncommitted changes"));
    assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap(), "<?php echo 'v3';\n", "nothing was discarded");
    run("discardFile", json!({ "file": "index.php", "confirm": true })).await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap(), "<?php echo 'v1';\n");
    std::fs::write(root.join("new.txt"), "hello\n").unwrap();
    let diff = c.call("sites.gitDiff", json!({ "name": "gitsite", "file": "new.txt" })).await.unwrap();
    assert!(diff.as_str().unwrap().contains("+hello"), "an untracked file diffs as added: {diff}");
    run("ignore", json!({ "file": "new.txt" })).await.unwrap();
    run("ignore", json!({ "file": "new.txt" })).await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join(".gitignore")).unwrap(), "new.txt\n");

    // Branches: create, switch, refusals.
    run("createBranch", json!({ "branch": "feature" })).await.unwrap();
    assert_eq!(c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap()["branches"]["current"], "feature");
    let out = run("checkout", json!({ "branch": "main" })).await.unwrap();
    assert!(out["output"].as_str().unwrap().ends_with("Switched to branch \"main\"."), "{out}");
    assert!(run("checkout", json!({ "branch": "." })).await.unwrap_err().message.starts_with("No branch named \".\""));
    assert_eq!(run("checkout", json!({ "branch": "-f" })).await.unwrap_err().message, "Invalid branch name: \"-f\"");

    // Someone else pushes to the remote: fetch shows it, pull brings it, a remote branch is tracked.
    sh(&projects, &["clone", remote.to_str().unwrap(), other.to_str().unwrap()]);
    identity(&other);
    std::fs::write(other.join("second.txt"), "2\n").unwrap();
    sh(&other, &["add", "-A"]);
    sh(&other, &["commit", "-m", "second"]);
    sh(&other, &["push", "origin", "main"]);
    sh(&other, &["checkout", "-b", "remote-only"]);
    sh(&other, &["push", "origin", "remote-only"]);
    run("fetch", json!({})).await.unwrap_or_else(|e| panic!("fetch: {}", e.message));
    let ov = c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap();
    assert_eq!(ov["detail"]["behind"], 1, "{ov}");
    assert!(ov["branches"]["list"].as_array().unwrap().iter().any(|b| b["ref"] == "origin/remote-only" && b["local"] == false), "{ov}");
    assert!(ov["branches"]["lastFetchedAt"].as_u64().is_some(), "{ov}");
    run("pull", json!({})).await.unwrap_or_else(|e| panic!("pull: {}", e.message));
    assert_eq!(c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap()["log"][0]["subject"], "second");
    let out = run("checkout", json!({ "branch": "origin/remote-only" })).await.unwrap();
    assert!(out["output"].as_str().unwrap().ends_with("Switched to new branch \"remote-only\", tracking origin/remote-only."), "{out}");
    assert_eq!(run("fetchTry", json!({})).await.unwrap()["ok"], true);
    assert_eq!(run("rebase", json!({})).await.unwrap_err().message, "Unknown git action: rebase");

    // Branches deleted on the remote: a merged one goes, one with its own commit is kept until forced.
    run("checkout", json!({ "branch": "main" })).await.unwrap();
    run("createBranch", json!({ "branch": "done" })).await.unwrap();
    run("push", json!({})).await.unwrap_or_else(|e| panic!("push done: {}", e.message));
    run("checkout", json!({ "branch": "main" })).await.unwrap();
    run("createBranch", json!({ "branch": "wip" })).await.unwrap();
    std::fs::write(root.join("wip.txt"), "wip\n").unwrap();
    run("commit", json!({ "message": "wip" })).await.unwrap();
    run("push", json!({})).await.unwrap();
    run("checkout", json!({ "branch": "main" })).await.unwrap();
    sh(&other, &["push", "origin", "--delete", "done", "wip", "remote-only"]);
    run("fetch", json!({})).await.unwrap();
    let gone: Vec<String> = c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap()["branches"]["list"].as_array().unwrap().iter().filter(|b| b["upstreamGone"] == true).map(|b| b["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(gone.len(), 3, "{gone:?}");
    let e = c.call("git_action", json!({ "name": "gitsite", "action": "deleteGoneBranches" })).await.unwrap_err();
    assert!(e.message.starts_with("deleteGoneBranches deletes local branches"), "{}", e.message);
    let r = c.call("git_action", json!({ "name": "gitsite", "action": "deleteGoneBranches", "payload": { "confirm": true } })).await.unwrap();
    let res = |b: &str| r["results"].as_array().unwrap().iter().find(|x| x["branch"] == b).cloned().unwrap_or_else(|| panic!("{r}"));
    assert_eq!((res("done")["deleted"].clone(), res("remote-only")["deleted"].clone(), r["ok"].clone()), (json!(true), json!(true), json!(false)), "{r}");
    // The base: the remote's default branch when fetch recorded origin/HEAD (git 2.48+ does), else the current branch.
    let base = res("wip")["base"].as_str().unwrap_or_default().to_string();
    assert!(base == "origin/main" || base == "main", "{r}");
    assert_eq!((res("wip")["deleted"].clone(), res("wip")["unmerged"].clone(), res("wip")["unmergedCount"].clone()), (json!(false), json!(true), json!(1)), "{r}");
    assert!(r["output"].as_str().unwrap().contains(&format!("Kept wip: 1 commit(s) not merged into {base}.")), "{r}");
    assert!(run("deleteGoneBranches", json!({ "branches": ["wip"] })).await.unwrap_err().message.starts_with("deleteGoneBranches deletes local branches"));
    assert!(run("forceDeleteGoneBranch", json!({ "branch": "wip" })).await.unwrap_err().message.starts_with("forceDeleteGoneBranch deletes a branch WITH"));
    let r = run("deleteGoneBranches", json!({ "branches": ["main", "nope"], "confirm": true })).await.unwrap();
    assert!(r["results"][0]["output"].as_str().unwrap().contains("still has its upstream") && r["results"][1]["output"] == "No local branch named \"nope\".", "{r}");
    assert!(run("forceDeleteGoneBranch", json!({ "branch": "main", "confirm": true })).await.unwrap_err().message.contains("still has its upstream"));
    assert!(c.call("git_action", json!({ "name": "gitsite", "action": "forceDeleteGoneBranch", "payload": { "branch": "wip" } })).await.unwrap_err().message.starts_with("forceDeleteGoneBranch deletes a branch WITH"));
    let r = c.call("git_action", json!({ "name": "gitsite", "action": "forceDeleteGoneBranch", "payload": { "branch": "wip", "confirm": true } })).await.unwrap();
    assert_eq!(r["output"], format!("Deleted wip. 1 unmerged commit(s) were dropped (not in {base})."), "{r}");
    assert_eq!(c.call("sites.gitOverview", json!({ "name": "gitsite" })).await.unwrap()["branches"]["all"], json!(["main", "feature"]));

    // Clone from Git (Electron's cloneGitSite): the pushed repository becomes a new site.
    let url = remote.to_string_lossy().replace('\\', "/");
    assert_eq!(c.call("sites.cloneGit", json!({ "url": " " })).await.unwrap_err().message, "Repository URL is required");
    // Only real repository addresses reach git: an option, a remote helper (ext:: runs a
    // command) and plain http from another machine are refused before anything is spawned.
    let marker = projects.join("ext-ran.txt");
    let ext = format!("ext::sh -c \"echo ran > '{}'\"", marker.to_string_lossy().replace('\\', "/"));
    for (bad, want) in [
        (ext.as_str(), "Git remote helpers"),
        ("--upload-pack=touch /tmp/x", "can't start with a dash"),
        ("-oProxyCommand=calc", "can't start with a dash"),
        ("http://example.com/repo.git", "only cloned from this machine"),
        ("ssh://-oProxyCommand=calc/x", "no valid host"),
        ("git://example.com/repo.git", "not supported"),
        ("fd::17/foo", "Git remote helpers"),
    ] {
        let e = c.call("sites.cloneGit", json!({ "url": bad, "name": "evil" })).await.unwrap_err();
        assert!(e.message.contains(want), "{bad}: {}", e.message);
        let e = c.call("clone_git_site", json!({ "url": bad, "name": "evil" })).await.unwrap_err();
        assert!(e.message.contains(want), "{bad}: {}", e.message);
    }
    assert!(!marker.exists() && !projects.join("evil").exists(), "nothing ran and no folder was made");
    let e = c.call("sites.cloneGit", json!({ "url": url, "name": "gitsite" })).await.unwrap_err();
    assert_eq!(e.message, format!("Folder already exists: {}", root.display()));
    let e = c.call("sites.cloneGit", json!({ "url": projects.join("no-such-repo.git").to_string_lossy().replace('\\', "/") })).await.unwrap_err();
    assert!(e.message.starts_with("git clone failed: "), "{}", e.message);
    assert!(!projects.join("no-such-repo").exists(), "a failed clone leaves no folder");
    let r = c.call("clone_git_site", json!({ "url": url, "name": "Cloned Site" })).await.unwrap_or_else(|e| panic!("clone_git_site: {}", e.message));
    assert_eq!((r["site"].clone(), r["notes"].clone()), (json!("clonedsite"), json!([])), "a plain PHP repo leaves nothing to run: {r}");
    let sites = &r["sites"];
    let cloned = projects.join("ClonedSite");
    let me = sites.as_array().unwrap().iter().find(|s| s["name"] == "clonedsite").cloned().unwrap_or_else(|| panic!("listed: {sites}"));
    assert_eq!(std::path::PathBuf::from(me["root"].as_str().unwrap()), cloned, "{me}");
    // Git for Windows checks out with core.autocrlf=true.
    assert_eq!(std::fs::read_to_string(cloned.join("index.php")).unwrap().replace("\r\n", "\n"), "<?php echo 'v1';\n", "the pushed commit");
    let e = c.call("sites.cloneGit", json!({ "url": url, "targetDir": std::env::temp_dir().to_string_lossy() })).await.unwrap_err();
    assert!(e.message.starts_with("Not a configured project root: "), "{}", e.message);
    c.call("sites.remove", json!({ "name": "clonedsite" })).await.unwrap();
    let _ = std::fs::remove_dir_all(&cloned);

    c.call("sites.remove", json!({ "name": "gitsite" })).await.unwrap();
    for d in [root, remote, other] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// "Delete site completely" against a running database server (`engine` "mariadb" or
/// "postgres"): the plan names the folder and the database its .env names; a folder that holds
/// the projects root is refused; a delete drops the database, removes the site and the folder;
/// a database on a port EnvKit doesn't run is reported, never dropped elsewhere; a plain remove
/// keeps both. Also through MCP remove_site.
pub async fn site_delete_round(c: &Client, engine: &str) {
    use serde_json::{json, Value};
    let (conn, db_engine) = if engine == "postgres" { ("pgsql", "postgres") } else { ("mysql", "mysql") };
    let projects = std::path::PathBuf::from(c.call("settings.paths", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
    let dbs = |v: Value| -> Vec<String> { serde_json::from_value(v).unwrap() };
    let make = |name: &str, db: &str, port: Option<u16>| {
        let root = projects.join(name);
        std::fs::create_dir_all(root.join("public")).unwrap();
        let port = port.map(|p| format!("DB_PORT={p}\n")).unwrap_or_default();
        std::fs::write(root.join(".env"), format!("APP_NAME=x\nDB_CONNECTION={conn}\nDB_DATABASE={db}\n{port}")).unwrap();
        std::fs::write(root.join("public").join("index.php"), "<?php echo 1;").unwrap();
        root
    };
    for (site, db, port) in [("deleteme", "deleteme_db", None), ("foreign", "foreign_db", Some(1)), ("keepme", "keepme_db", None)] {
        let root = make(site, db, port);
        c.call("db.create", json!({ "engine": engine, "name": db })).await.unwrap();
        c.call("sites.add", json!({ "name": site, "root": root })).await.unwrap();
    }
    // A database whose copy can't be made (a view whose table is gone stops mysqldump) is kept.
    if engine == "mariadb" {
        let root = make("broken", "broken_db", None);
        c.call("sites.add", json!({ "name": "broken", "root": root })).await.unwrap();
        let sql = projects.join("broken.sql");
        std::fs::write(&sql, "CREATE TABLE t (v int); CREATE VIEW w AS SELECT v FROM t; DROP TABLE t;\n").unwrap();
        c.call("db.import", json!({ "engine": engine, "name": "broken_db", "path": sql })).await.unwrap();
        std::fs::remove_file(&sql).unwrap();
        let r = c.call("sites.delete", json!({ "name": "broken", "deleteFiles": true, "dropDatabases": true })).await.unwrap();
        assert!(r["problems"][0]["params"]["reason"].as_str().is_some_and(|w| w.starts_with("The snapshot failed, so nothing was dropped: ")), "{r}");
        assert!(!r["sites"].as_array().unwrap().iter().any(|s| s["name"] == "broken"), "{r}");
        let e = c.call("db.drop", json!({ "engine": engine, "name": "broken_db", "snapshotFirst": true })).await.unwrap_err();
        assert!(e.message.starts_with("The snapshot failed, so nothing was dropped: "), "{}", e.message);
        assert!(dbs(c.call("db.list", json!({ "engine": engine })).await.unwrap()).contains(&"broken_db".to_string()));
        c.call("db.drop", json!({ "engine": engine, "name": "broken_db" })).await.unwrap();
    }
    let plan = c.call("sites.deletePlan", json!({ "name": "deleteme" })).await.unwrap();
    assert_eq!((plan["rootExists"].clone(), plan["rootBlocker"].clone(), plan["databases"].clone()), (json!(true), Value::Null, json!([{ "engine": db_engine, "name": "deleteme_db" }])), "{plan}");
    assert!(c.call("sites.deletePlan", json!({ "name": "nope" })).await.is_err());

    // A site whose folder is the projects root: its folder may never be deleted.
    let outer = projects.clone();
    c.call("sites.add", json!({ "name": "outer", "root": outer })).await.unwrap();
    assert_eq!(c.call("sites.deletePlan", json!({ "name": "outer" })).await.unwrap()["rootBlocker"], "protected");
    let e = c.call("sites.delete", json!({ "name": "outer", "deleteFiles": true })).await.unwrap_err();
    assert!(e.message.starts_with("Refusing to delete"), "{}", e.message);
    assert!(outer.exists() && projects.exists());
    c.call("sites.remove", json!({ "name": "outer" })).await.unwrap();

    let r = c.call("sites.delete", json!({ "name": "deleteme", "deleteFiles": true, "dropDatabases": true })).await.unwrap();
    assert_eq!((r["deletedRoot"].clone(), &r["droppedDatabases"][0]["name"], r["errors"].clone()), (json!(projects.join("deleteme")), &json!("deleteme_db"), json!([])), "{r}");
    assert!(!projects.join("deleteme").exists());
    assert!(!r["sites"].as_array().unwrap().iter().any(|s| s["name"] == "deleteme"));
    let list = dbs(c.call("db.list", json!({ "engine": engine })).await.unwrap());
    assert!(!list.contains(&"deleteme_db".to_string()) && list.contains(&"foreign_db".to_string()), "{list:?}");
    // What was in it can be brought back.
    let snaps = c.call("db.snapshots", json!({ "engine": engine, "name": "deleteme_db" })).await.unwrap();
    assert_eq!((snaps.as_array().unwrap().len(), &snaps[0]["origin"]), (1, &json!("before-drop")), "{snaps}");
    assert_eq!(snaps[0]["id"], r["droppedDatabases"][0]["snapshotId"], "{r}");
    let gone = c.call("db.snapshotDatabases", json!({ "engine": engine })).await.unwrap();
    assert!(gone.as_array().unwrap().iter().any(|d| d["database"] == "deleteme_db"), "{gone}");
    c.call("db.restoreSnapshot", json!({ "engine": engine, "name": "deleteme_db", "id": snaps[0]["id"] })).await.unwrap_or_else(|e| panic!("restore: {}", e.message));
    c.call("db.drop", json!({ "engine": engine, "name": "deleteme_db" })).await.unwrap();

    // MCP remove_site with drop_databases: the foreign port is reported, the database stays.
    let r = c.call("remove_site", json!({ "name": "foreign", "drop_databases": true })).await.unwrap();
    assert_eq!(r["droppedDatabases"], json!([]), "{r}");
    assert!(r["errors"][0].as_str().unwrap().contains("port 1"), "{r}");
    assert!(projects.join("foreign").exists(), "files were not asked for");
    assert!(dbs(c.call("db.list", json!({ "engine": engine })).await.unwrap()).contains(&"foreign_db".to_string()));

    // A plain remove keeps the folder and the database.
    c.call("remove_site", json!({ "name": "keepme" })).await.unwrap();
    assert!(projects.join("keepme").exists());
    assert!(dbs(c.call("db.list", json!({ "engine": engine })).await.unwrap()).contains(&"keepme_db".to_string()));
    for db in ["foreign_db", "keepme_db"] {
        c.call("db.drop", json!({ "engine": engine, "name": db })).await.unwrap();
    }
    for dir in ["foreign", "keepme"] {
        std::fs::remove_dir_all(projects.join(dir)).unwrap();
    }
}

/// Production serving (Site → Serving): Vite built and served from dist/ by nginx, its cache
/// cleared and rebuilt, the Node app run as a production server, all back to development, and
/// a failing build that keeps the site in development.
async fn prod_serve_checks(c: &Client, until_has: &dyn Fn(&str, &str, &str) -> String, node_root: &Path) {
    use serde_json::{json, Value};
    let site = |list: &Value, n: &str| list.as_array().unwrap().iter().find(|s| s["name"] == n).cloned().unwrap();
    assert_eq!(c.call("sites.buildStatus", json!({ "name": "viteapp" })).await.unwrap()["state"], "idle");
    let list = c.call("sites.setServeMode", json!({ "name": "viteapp", "mode": "prod" })).await.unwrap_or_else(|e| panic!("viteapp prod: {}", e.message));
    let v = site(&list, "viteapp");
    assert_eq!((v["serveMode"].clone(), v["devServer"].clone()), (json!("prod"), Value::Null), "the dev server is gone: {v}");
    assert_eq!(c.call("sites.buildStatus", json!({ "name": "viteapp" })).await.unwrap()["state"], "built");
    let page = until_has("viteapp.test", "/", "/assets/index-");
    assert!(page.contains("<div id=\"root\">") && page.contains("/assets/index-") && !page.contains("/@vite/client"), "the built page: {page}");
    let st = c.call("sites.clearCache", json!({ "name": "viteapp" })).await.unwrap();
    assert_eq!(st["state"], "built", "{st}");
    std::fs::remove_dir_all(vite_dist(c).await).unwrap();
    let st = c.call("sites.build", json!({ "name": "viteapp" })).await.unwrap();
    assert_eq!(st["state"], "built", "{st}");
    assert!(vite_dist(c).await.join("index.html").is_file(), "sites.build wrote dist/ again");

    let list = c.call("sites.setServeMode", json!({ "name": "nodeapp", "mode": "prod" })).await.unwrap_or_else(|e| panic!("nodeapp prod: {}", e.message));
    let n = site(&list, "nodeapp");
    assert_eq!((n["serveMode"].clone(), n["devServer"]["state"].clone()), (json!("prod"), json!("running")), "{n}");
    assert!(until_has("nodeapp.test", "/", "<h1>NodeApp</h1>").contains("<h1>NodeApp</h1>"), "served by the production server");

    let list = c.call("sites.setAllServeMode", json!({ "mode": "dev" })).await.unwrap()["sites"].clone();
    assert!(list.as_array().unwrap().iter().filter(|s| s["name"] == "viteapp" || s["name"] == "nodeapp").all(|s| s["serveMode"] == "dev"), "{list}");
    assert_eq!(c.call("status", json!({})).await.unwrap()["defaultServeMode"], "dev");
    assert!(until_has("viteapp.test", "/", "/@vite/client").contains("/@vite/client"), "Vite's dev server again");

    // A failing build: the site stays in development, the status says why.
    let pkg = node_root.join("package.json");
    let mut p: Value = serde_json::from_str(&std::fs::read_to_string(&pkg).unwrap()).unwrap();
    p["scripts"]["build"] = json!("node -e \"process.exit(3)\"");
    std::fs::write(&pkg, serde_json::to_string_pretty(&p).unwrap()).unwrap();
    let e = c.call("sites.setServeMode", json!({ "name": "nodeapp", "mode": "prod" })).await.unwrap_err();
    let log = e.message.strip_prefix("Build failed for \"nodeapp\" (exit 3). The build log says why: ").unwrap_or_else(|| panic!("{}", e.message));
    assert!(std::fs::read_to_string(log).unwrap().contains("process.exit(3)"), "{log}");
    let st = c.call("sites.buildStatus", json!({ "name": "nodeapp" })).await.unwrap();
    assert_eq!((st["state"].clone(), st["message"].clone()), (json!("failed"), json!(e.message)));
    let n = site(&c.call("sites.list", json!({})).await.unwrap(), "nodeapp");
    assert_eq!((n["serveMode"].clone(), n["devServer"]["state"].clone()), (json!("dev"), json!("running")), "{n}");
    assert!(c.call("sites.setServeMode", json!({ "name": "nodeapp", "mode": "live" })).await.is_err());
}

async fn vite_dist(c: &Client) -> PathBuf {
    use serde_json::json;
    let list = c.call("sites.list", json!({})).await.unwrap();
    let root = list.as_array().unwrap().iter().find(|s| s["name"] == "viteapp").unwrap()["root"].as_str().unwrap().to_string();
    PathBuf::from(root).join("dist")
}

/// Site → change the project folder: the dev server comes back serving the new folder under
/// the same name; a missing path, a file and another site's folder are refused. Returns the
/// new folder (the caller removes it).
async fn set_root_checks(c: &Client, until_has: &dyn Fn(&str, &str, &str) -> String, node_root: &Path, other: &Path) -> PathBuf {
    use serde_json::json;
    let moved = node_root.with_file_name("nodeapp-moved");
    std::fs::create_dir_all(&moved).unwrap();
    for f in ["package.json", "index.js"] {
        std::fs::copy(node_root.join(f), moved.join(f)).unwrap();
    }
    let js = std::fs::read_to_string(moved.join("index.js")).unwrap();
    std::fs::write(moved.join("index.js"), js.replace("<h1>", "<h1>Moved ")).unwrap();
    let err = |r: Result<serde_json::Value, envkitd::client::RpcError>| r.unwrap_err().message;
    assert!(err(c.call("sites.setRoot", json!({ "name": "nodeapp", "root": moved.join("nope") })).await).starts_with("Path not found: "));
    assert!(err(c.call("sites.setRoot", json!({ "name": "nodeapp", "root": moved.join("index.js") })).await).starts_with("Not a folder: "));
    let e = err(c.call("sites.setRoot", json!({ "name": "nodeapp", "root": other })).await);
    assert!(e.ends_with("is already the folder of site \"viteapp\"."), "{e}");
    assert!(until_has("nodeapp.test", "/", "<h1>NodeApp</h1>").contains("<h1>NodeApp</h1>"), "a refused folder leaves the site running");
    let list = c.call("sites.setRoot", json!({ "name": "nodeapp", "root": moved })).await.unwrap_or_else(|e| panic!("setRoot: {}", e.message));
    let site = list.as_array().unwrap().iter().find(|s| s["name"] == "nodeapp").cloned().unwrap();
    assert_eq!(site["root"], json!(moved), "{site}");
    assert!(until_has("nodeapp.test", "/", "<h1>Moved NodeApp</h1>").contains("<h1>Moved NodeApp</h1>"), "served from the new folder");
    let pid = |l: &serde_json::Value| l.as_array().unwrap().iter().find(|s| s["name"] == "nodeapp").unwrap()["devServer"]["pid"].clone();
    let before = pid(&c.call("sites.list", json!({})).await.unwrap());
    let same = c.call("sites.setRoot", json!({ "name": "nodeapp", "root": moved })).await.unwrap();
    assert_eq!(pid(&same), before, "the same folder restarts nothing");
    // Electron's setRegisteredSiteRoot: the old folder (still on disk) goes on the removed list
    // (sites-ignored.json), so its auto-park doesn't register it again; the new one is not on it.
    let data = c.call("settings.paths", json!({})).await.unwrap()["dataDir"].as_str().unwrap().to_string();
    let ignored = envkit_core::settings::sites_ignored::file_for(&Path::new(&data).join("sites.json"));
    assert!(envkit_core::settings::sites_ignored::contains(&ignored, node_root), "{}", std::fs::read_to_string(&ignored).unwrap_or_default());
    assert!(!envkit_core::settings::sites_ignored::contains(&ignored, &moved));
    moved
}

/// `https://<host>` as the sites answer it: with the web server's HTTPS port when it isn't 443.
async fn https_url(c: &Client, host: &str) -> String {
    let st = c.call("status", serde_json::json!({})).await.unwrap();
    match st["ports"]["https"].as_u64() {
        Some(443) | None => format!("https://{host}"),
        Some(port) => format!("https://{host}:{port}"),
    }
}

/// A second PHP version from the catalog (macOS, Windows), served as `<?php echo 'hello from
/// php ' . PHP_VERSION …` by `site`: installing it leaves the default as it is; made the
/// default it serves the site, and back again; a site pinned to the older one is served by
/// that version's own pool, unpinned it is back on the default; removing the older version
/// stops its pool.
/// The older PHP the e2e rounds install next to the default: the catalog's 8.3 patch
/// (8.3.37 since php.net's 2026-11-19 releases, on Windows and macOS).
pub fn second_php() -> &'static str {
    "8.3.37"
}

pub async fn php_pin_round(c: &Client, site: &str, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let older = second_php();
    let default = c.call("default_php", json!({})).await.unwrap().as_str().unwrap().to_string();
    let services = c.call("services.list", json!({})).await.unwrap();
    let php = services.as_array().unwrap().iter().find(|s| s["id"] == "php").unwrap().clone();
    let offered: Vec<&str> = php["installableVersions"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(offered.contains(&older) && offered.contains(&default.as_str()), "{php}");
    assert!(c.call("services.install", json!({ "id": "php", "version": "5.6.40" })).await.unwrap_err().to_string().contains("not offered"));
    assert!(c.call("install_service", json!({ "id": "php", "version": "5.6.40" })).await.is_err());
    let body = |b: String, v: &str| assert!(b.starts_with(&format!("hello from php {v} ")), "want {v}: {b}");

    let r = c.call("services.install", json!({ "id": "php", "version": older })).await.unwrap();
    assert_eq!(r["service"]["state"], "running", "{r}");
    assert!(r["note"].as_str().is_some_and(|n| n.contains(&default)), "the answer says which PHP stays the default: {r}");
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), default.as_str(), "an install keeps the default");
    body(get(&host, "/"), &default);
    c.call("php.setDefault", json!({ "version": older })).await.unwrap();
    body(get(&host, "/"), older);
    // The page just served is the site's last visit (its own nginx access log).
    let usage = c.call("sites.usage", json!({})).await.unwrap();
    let visited = usage[site]["lastVisit"].as_str().unwrap_or_else(|| panic!("no last visit: {usage}")).to_string();
    assert!(visited.ends_with('Z') && visited.len() == 24, "{visited}");
    let versions = c.call("php.versions", json!({})).await.unwrap();
    let listed: Vec<(&str, bool)> = versions.as_array().unwrap().iter().map(|v| (v["version"].as_str().unwrap(), v["default"] == true)).collect();
    assert_eq!(listed, vec![(default.as_str(), false), (older, true)], "the active version is the default, listed last: {versions}");

    c.call("php.setDefault", json!({ "version": default })).await.unwrap();
    body(get(&host, "/"), &default);
    let set = c.call("sites.setPhp", json!({ "name": site, "version": older })).await.unwrap();
    assert_eq!(set["php"], older, "{set}");
    body(get(&host, "/"), older);
    let unit = format!("php-{older}");
    let st = c.call("status", json!({})).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == unit.as_str() && s["state"] == "running"), "{st}");
    assert!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().any(|s| s["name"] == site && s["php"] == older));

    // Services → PHP → "Move sites": every site pinned to the older version onto the default.
    assert_eq!(c.call("services.movePhpSites", json!({ "from": older, "to": "5.6.40" })).await.unwrap_err().message, "PHP 5.6.40 is not installed");
    assert_eq!(c.call("services.movePhpSites", json!({ "from": older, "to": default })).await.unwrap(), json!({ "sitesMoved": 1 }));
    body(get(&host, "/"), &default);
    assert_eq!(c.call("services.movePhpSites", json!({ "from": older, "to": default })).await.unwrap(), json!({ "sitesMoved": 0 }));
    c.call("sites.setPhp", json!({ "name": site, "version": Value::Null })).await.unwrap();
    body(get(&host, "/"), &default);
    let st = c.call("services.uninstall", json!({ "id": "php", "version": older })).await.unwrap();
    assert!(!st["services"].as_array().unwrap().iter().any(|s| s["id"] == unit.as_str() && s["state"] == "running"), "{st}");
    let versions = c.call("php.versions", json!({})).await.unwrap();
    assert!(versions.as_array().unwrap().iter().all(|v| v["version"] != older), "{versions}");
    body(get(&host, "/"), &default);
}

/// Custom log paths (#143) and a Laravel site's storage/logs channels on the Logs page: a
/// glob gets a "newest file" source plus one per file, a plain name is listed before it
/// exists, envkit.json's `logs` add to the site's own, a path leaving the project is refused,
/// a custom log can be read and cleared, and the Laravel app log resolves to its channel once
/// written. Uses its own linked folder (`logsite`) and removes it.
pub async fn log_paths_round(c: &Client, home: &Path) {
    use serde_json::{json, Value};
    let root = home.join("logsite");
    std::fs::create_dir_all(root.join("var/log")).unwrap();
    std::fs::write(root.join("var/log/a.log"), "first line\nsecond line\n").unwrap();
    std::fs::write(root.join("var/log/b.log"), "b\n").unwrap();
    std::fs::write(root.join("var/log/notes.md"), "not a log").unwrap();
    std::fs::write(home.join("outside.log"), "secret").unwrap();
    c.call("sites.add", json!({ "name": "logsite", "root": root })).await.unwrap();
    let ids = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().filter_map(|r| r["name"].as_str().or(r["id"].as_str()).map(str::to_string)).collect() };

    let err = c.call("sites.setLogPaths", json!({ "name": "logsite", "paths": ["../outside.log"] })).await.unwrap_err().to_string();
    assert!(err.contains("Log path 1 (../outside.log)"), "{err}");
    assert!(c.call("sites.setLogPaths", json!({ "name": "logsite", "paths": [".env"] })).await.is_err());
    let set = c.call("sites.setLogPaths", json!({ "name": "logsite", "paths": ["var/log/*.log", "./logs/later.log"] })).await.unwrap();
    let got = ids(&set);
    for want in ["custom:logsite:newest:var/log/*.log", "custom:logsite:var/log/a.log", "custom:logsite:var/log/b.log", "custom:logsite:logs/later.log"] {
        assert!(got.iter().any(|g| g == want), "{want} in {set}");
    }
    assert!(!got.iter().any(|g| g.contains("notes.md") || g.contains("outside")), "{set}");
    let site = c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == "logsite").unwrap().clone();
    assert_eq!(site["log_paths"], json!(["var/log/*.log", "logs/later.log"]), "normalized and saved");

    let list = c.call("logs.list", json!({})).await.unwrap();
    let row = list.as_array().unwrap().iter().find(|r| r["name"] == "custom:logsite:var/log/a.log").unwrap().clone();
    assert_eq!((row["kind"].clone(), row["site"].clone(), row["origin"].clone()), (json!("custom"), json!("logsite"), json!("site")), "{row}");
    let t = c.call("logs.tail", json!({ "name": "custom:logsite:var/log/a.log", "lines": 10 })).await.unwrap();
    assert_eq!(t["lines"], json!(["first line", "second line"]), "{t}");
    c.call("logs.clear", json!({ "name": "custom:logsite:var/log/a.log" })).await.unwrap();
    assert_eq!(std::fs::read(root.join("var/log/a.log")).unwrap().len(), 0);
    assert!(c.call("logs.tail", json!({ "name": "custom:logsite:../outside.log" })).await.is_err());

    // envkit.json's `logs` add on top (MCP set_site_log_paths keeps them; an empty list removes the site's own).
    std::fs::create_dir_all(root.join("jobs")).unwrap();
    std::fs::write(root.join("jobs/run.out"), "ran\n").unwrap();
    std::fs::write(root.join("envkit.json"), r#"{"logs":["jobs/*.out","/etc/passwd.log"]}"#).unwrap();
    let mcp = c.call("set_site_log_paths", json!({ "name": "logsite", "paths": [] })).await.unwrap();
    let got = ids(&mcp);
    assert!(got.iter().any(|g| g == "custom:logsite:jobs/run.out") && !got.iter().any(|g| g.contains("var/log")), "{mcp}");
    assert!(mcp.as_array().unwrap().iter().all(|r| r["origin"] == "project"), "{mcp}");

    // A Laravel site's storage/logs: no app log yet, then the channel's newest file.
    assert_eq!(c.call("sites.resolveLog", json!({ "name": "logsite" })).await.unwrap(), Value::Null);
    c.call("sites.setFramework", json!({ "name": "logsite", "framework": "laravel" })).await.unwrap();
    assert_eq!(c.call("sites.resolveLog", json!({ "name": "logsite" })).await.unwrap(), Value::Null, "nothing written yet");
    std::fs::create_dir_all(root.join("storage/logs")).unwrap();
    std::fs::write(root.join("storage/logs/laravel-2026-11-06.log"), "[2026-11-06 10:00:00] local.ERROR: old\n").unwrap();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(root.join("storage/logs/laravel-2026-11-07.log"), "[2026-11-07 10:00:00] local.ERROR: today\n").unwrap();
    std::fs::write(root.join("storage/logs/payments-2026-11-07.log"), "paid\n").unwrap();
    let id = c.call("sites.resolveLog", json!({ "name": "logsite" })).await.unwrap();
    assert_eq!(id, json!("laravel:logsite:latest:laravel"));
    let t = c.call("logs.tail", json!({ "name": id, "lines": 5 })).await.unwrap();
    assert!(t["lines"][0].as_str().unwrap().contains("today"), "the newest daily file: {t}");
    let got = ids(&c.call("logs.list", json!({})).await.unwrap());
    for want in ["laravel:logsite:latest:payments", "laravel:logsite:laravel-2026-11-06.log", "laravel:logsite:payments-2026-11-07.log"] {
        assert!(got.iter().any(|g| g == want), "{want} in {got:?}");
    }
    // A "newest file" source is marked logical (Electron's flag): the site Logs tab opens on it,
    // not on the first id in the sorted list (#260: an empty browser.log of Laravel Boost).
    std::fs::write(root.join("storage/logs/browser.log"), "").unwrap();
    let rows = c.call("logs.list", json!({})).await.unwrap();
    let row = |id: &str| rows.as_array().unwrap().iter().find(|r| r["name"] == id).cloned().unwrap_or_else(|| panic!("{id} in {rows}"));
    assert_eq!(row("laravel:logsite:latest:laravel")["logical"], json!(true));
    assert_eq!(row("laravel:logsite:browser.log")["logical"], Value::Null);
    assert_eq!(row("laravel:logsite:laravel-2026-11-07.log")["logical"], Value::Null);
    c.call("sites.remove", json!({ "name": "logsite" })).await.unwrap();
    assert!(!ids(&c.call("logs.list", json!({})).await.unwrap()).iter().any(|g| g.contains("logsite")));
    assert!(root.join("var/log/b.log").is_file(), "removing the site keeps its files");
}

/// Browser auto-refresh (#128) on a served PHP site: turning it on injects the EventSource
/// client into an HTML page; the event stream through the site's own vhost gets `reload` after
/// a file in the project changes; turning it off (MCP) takes the client out and clears EnvKit's
/// `auto_prepend_file` from php.ini again.
pub async fn live_reload_round(c: &Client, data: &Path, site: &str, curl: &[&str], ca: &Path, https: u16) {
    use serde_json::json;
    let host = format!("{site}.test");
    // A page as a browser asks for it; any other request is left alone.
    let browser: Vec<&str> = curl.iter().copied().chain(["-H", "Accept: text/html"]).collect();
    let root = PathBuf::from(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["root"].as_str().unwrap());
    std::fs::write(root.join("lr.php"), "<?php echo '<html><head><title>t</title></head><body>live</body></html>';").unwrap();
    assert!(!get_body(&browser, ca, &host, https, "/lr.php").contains("live-reload"), "off by default");
    assert!(c.call("sites.setLiveReload", json!({ "name": "no-such-site", "enabled": true })).await.is_err());

    let sites = c.call("sites.setLiveReload", json!({ "name": site, "enabled": true })).await.unwrap();
    let me = sites.as_array().unwrap().iter().find(|s| s["name"] == site).unwrap().clone();
    assert_eq!((me["liveReload"]["enabled"].clone(), me["liveReloadStatus"].clone()), (json!(true), json!("watching")), "{me}");
    let page = get_body(&browser, ca, &host, https, "/lr.php");
    assert!(page.contains("/__envkit/live-reload/events?site=") && page.find("EventSource").unwrap() < page.find("</head>").unwrap(), "{page}");
    if root.join("static.txt").is_file() {
        assert_eq!(get_body(curl, ca, &host, https, "/static.txt"), "plain file", "non-PHP files are untouched");
    }
    let ini = std::fs::read_to_string(data.join("conf/php/php.ini")).unwrap();
    assert!(ini.contains("auto_prepend_file") && ini.contains("prepend.php"), "{ini}");

    // The event stream, through the vhost, gets a reload after a save.
    let stream = Command::new(curl[0])
        .args(&curl[1..])
        .args(["-sS", "-N", "--max-time", "8", "--cacert"])
        .arg(ca)
        .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}/__envkit/live-reload/events?site={site}")])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(2000)).await;
    std::fs::write(root.join("lr-style.css"), format!("body{{color:red}} /* {:?} */", Instant::now())).unwrap();
    let out = tokio::task::spawn_blocking(move || stream.wait_with_output().unwrap()).await.unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("retry: 1000") && text.contains(&format!("event: reload\ndata: {{\"site\":\"{site}\"}}")), "{text}");

    // Reload on database changes: a write request on the site, reported by the prepend, reaches
    // the open tab as db-change naming the page it came from (that tab skips itself).
    let sites = c.call("sites.setLiveReload", json!({ "name": site, "database": true })).await.unwrap();
    let me = sites.as_array().unwrap().iter().find(|s| s["name"] == site).unwrap().clone();
    assert_eq!(me["liveReload"], json!({ "enabled": true, "database": true }), "{me}");
    // The WordPress dashboard left alone: kept next to the other two, and gone again.
    for on in [true, false] {
        let sites = c.call("sites.setLiveReload", json!({ "name": site, "skipAdmin": on })).await.unwrap();
        let me = sites.as_array().unwrap().iter().find(|s| s["name"] == site).unwrap().clone();
        let want = if on { json!({ "enabled": true, "database": true, "skip_admin": true }) } else { json!({ "enabled": true, "database": true }) };
        assert_eq!(me["liveReload"], want);
        assert_eq!(std::fs::read_to_string(data.join("generated/live-reload/skip-admin.php")).unwrap().contains(&format!("'{site}'")), on);
    }
    let open_stream = || {
        Command::new(curl[0])
            .args(&curl[1..])
            .args(["-sS", "-N", "--max-time", "8", "--cacert"])
            .arg(ca)
            .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}/__envkit/live-reload/events?site={site}")])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    std::fs::write(root.join("wp-login.php"), "<?php echo 'login';").unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let stream = open_stream();
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let save = |path: &str| {
        Command::new(curl[0])
            .args(&curl[1..])
            .args(["-sS", "-o", "-", "-X", "POST", "-d", "title=x", "-H", &format!("Referer: https://{host}:{https}/edit.php?id=1"), "--cacert"])
            .arg(ca)
            .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}{path}")])
            .output()
            .unwrap()
    };
    assert!(save("/lr.php").status.success());
    let out = tokio::task::spawn_blocking(move || stream.wait_with_output().unwrap()).await.unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("event: db-change") && text.contains(&format!("https://{host}:{https}/edit.php")), "{text}");
    // A login POST is background noise: no db-change.
    let stream = open_stream();
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let _ = save("/wp-login.php");
    let out = tokio::task::spawn_blocking(move || stream.wait_with_output().unwrap()).await.unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("db-change"), "{}", String::from_utf8_lossy(&out.stdout));

    let off = c.call("set_site_live_reload", json!({ "name": site, "enabled": false })).await.unwrap();
    assert_eq!((off["liveReload"]["enabled"].clone(), off["liveReloadStatus"].clone()), (json!(false), json!("off")), "{off}");
    assert!(!get_body(&browser, ca, &host, https, "/lr.php").contains("live-reload"));
    let ini = std::fs::read_to_string(data.join("conf/php/php.ini")).unwrap();
    assert!(crate_ini_prepend(&ini).is_empty(), "{ini}");
}

fn crate_ini_prepend(ini: &str) -> String {
    ini.lines().filter(|l| l.trim_start().starts_with("auto_prepend_file")).filter_map(|l| l.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string())).next_back().unwrap_or_default()
}

/// Several MySQL/MariaDB versions at once (#105), on a running main server (11.8.x) on
/// `main_port`: MariaDB 10.11 installs side by side (11.8 stays active), runs next to it on its
/// own port with its own data, comes back with Start all until it is stopped, and is reachable
/// through the ops, the MCP tools and the Settings tab; uninstalling it frees its port.
pub async fn mysql_instances_round(c: &Client, data: &Path, main_port: u16) {
    use serde_json::{json, Value};
    const V: &str = if cfg!(windows) { "10.11.20" } else { "10.11.19" };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned();
    let status = || async { c.call("status", json!({})).await.unwrap() };
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap();

    let r = c.call("services.install", json!({ "id": "mariadb", "version": V })).await.unwrap_or_else(|e| panic!("install {V}: {e}"));
    assert!(r["note"].as_str().is_some_and(|n| n.contains("side by side") && n.contains("11.8")), "{r}");
    let main = svc(&status().await, "mariadb").unwrap();
    assert!(main["version"].as_str().unwrap().starts_with("11.8") && main["state"] == "running", "the active server stays: {main}");
    assert!(main["installedVersions"].as_array().unwrap().iter().any(|v| v == V), "{main}");

    // Its own client, over TCP on Windows and its own socket elsewhere.
    let dir = data.join("services").join("mysql").join(V);
    let root = if dir.join("bin").is_dir() { dir } else { std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()).unwrap() };
    let client = root.join("bin").join(if cfg!(windows) { "mariadb.exe" } else { "mariadb" });
    let q = |port: u16, sock: &str, sql: &str| -> String {
        let mut cmd = std::process::Command::new(&client);
        cmd.args(["--no-defaults", "-u", "root"]);
        if cfg!(windows) {
            cmd.args(["--protocol=TCP", "-h", "127.0.0.1", "-P", &port.to_string()]);
        } else {
            cmd.arg(format!("--socket={}", data.join("run").join(sock).display()));
        }
        let out = cmd.args(["-N", "-B", "-e", sql]).output().unwrap();
        assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let instance_sock = format!("mysqld-{V}.sock");

    let st = c.call("mysql.startVersion", json!({ "version": V })).await.unwrap_or_else(|e| panic!("startVersion: {e}"));
    let inst = svc(&st, &format!("mysql-{V}")).unwrap_or_else(|| panic!("no instance in {st}"));
    assert_eq!((inst["state"].clone(), inst["kind"].clone(), inst["version"].clone()), (json!("running"), json!("mysql-instance"), json!(V)), "{inst}");
    let port: u16 = inst["port"].as_str().unwrap().parse().unwrap();
    assert!(port != main_port && port >= 43307, "{port}");
    assert!(q(port, &instance_sock, "SELECT VERSION()").starts_with(V), "the instance answers as {V}");
    assert!(q(main_port, "mysqld.sock", "SELECT VERSION()").starts_with("11.8"), "the main server still answers");
    // Separate data: a database made on the instance is not on the main server.
    q(port, &instance_sock, "CREATE DATABASE only_on_1011");
    assert!(!q(main_port, "mysqld.sock", "SHOW DATABASES").lines().any(|l| l == "only_on_1011"));
    assert!(root.join("data").join("only_on_1011").is_dir(), "its data lives in its own folder");
    assert!(toml().contains(&format!("\"{V}\" = {{ port = {port}, autostart = true }}")), "{}", toml());

    // The database ops on that version: its own databases, users and snapshots, never the main
    // server's, where a database of the same name stays as it is.
    let on = |instance: Value| json!({ "engine": "mariadb", "name": "both_have", "instance": instance });
    let count = |port: u16, sock: &str| q(port, sock, "SELECT GROUP_CONCAT(v) FROM both_have.t");
    for (instance, port, sock, row) in [(Value::Null, main_port, "mysqld.sock", "main"), (json!(V), port, instance_sock.as_str(), "side")] {
        c.call("db.create", on(instance)).await.unwrap_or_else(|e| panic!("create: {}", e.message));
        q(port, sock, &format!("CREATE TABLE both_have.t (v varchar(9)); INSERT INTO both_have.t VALUES ('{row}')"));
    }
    let snap = c.call("db.snapshot", on(json!(V))).await.unwrap_or_else(|e| panic!("snapshot: {}", e.message));
    assert_eq!((&snap["instance"], &snap["port"]), (&json!(V), &json!(port)), "{snap}");
    assert!(std::fs::read_to_string(snap["path"].as_str().unwrap()).unwrap().contains("'side'"), "{snap}");
    assert_eq!(c.call("db.snapshots", on(Value::Null)).await.unwrap(), json!([]), "not the main server's");
    assert_eq!(c.call("db.snapshots", on(json!(V))).await.unwrap()[0]["id"], snap["id"]);
    let restore = |instance: Value| json!({ "engine": "mariadb", "name": "both_have", "id": snap["id"], "instance": instance });
    assert!(c.call("db.restoreSnapshot", restore(Value::Null)).await.unwrap_err().message.contains("not from this server"));
    q(port, &instance_sock, "DELETE FROM both_have.t");
    c.call("db.restoreSnapshot", restore(json!(V))).await.unwrap_or_else(|e| panic!("restore: {}", e.message));
    assert_eq!((count(port, &instance_sock), count(main_port, "mysqld.sock")), ("side".into(), "main".into()));
    let user = json!({ "engine": "mariadb", "input": { "name": "side_user", "password": "x", "grants": [] }, "instance": V });
    c.call("db.createUser", user).await.unwrap_or_else(|e| panic!("createUser: {}", e.message));
    let users = c.call("db.listUsers", json!({ "engine": "mariadb" })).await.unwrap();
    assert!(!users["users"].as_array().unwrap().iter().any(|u| u["name"] == "side_user"), "{users}");
    assert_eq!(c.call("db.drop", on(json!("9.9"))).await.unwrap_err().message, "MySQL 9.9 is not set up in EnvKit.");
    // A drop with a copy: events too, which go with the database.
    q(port, &instance_sock, "CREATE EVENT both_have.ev ON SCHEDULE EVERY 1 YEAR DO DELETE FROM both_have.t WHERE v = 'none'");
    let mut with_copy = on(json!(V));
    with_copy["snapshotFirst"] = json!(true);
    let gone = c.call("db.drop", with_copy).await.unwrap_or_else(|e| panic!("drop: {}", e.message));
    let mut back = on(json!(V));
    back["id"] = gone["snapshotId"].clone();
    c.call("db.restoreSnapshot", back).await.unwrap_or_else(|e| panic!("restore {gone}: {}", e.message));
    assert_eq!(q(port, &instance_sock, "SELECT GROUP_CONCAT(v) FROM both_have.t; SELECT EVENT_NAME FROM information_schema.EVENTS WHERE EVENT_SCHEMA = 'both_have'").replace('\r', ""), "side\nev");
    c.call("db.drop", on(json!(V))).await.unwrap_or_else(|e| panic!("drop: {}", e.message));
    assert!(!q(port, &instance_sock, "SHOW DATABASES").lines().any(|l| l == "both_have"));
    assert_eq!(count(main_port, "mysqld.sock"), "main", "the main server's is still there");
    c.call("db.drop", on(Value::Null)).await.unwrap();

    // Settings for that version: its own my.ini and port.
    let s = c.call("mysql.settings", json!({ "version": V })).await.unwrap();
    assert_eq!(s["port"], json!(port), "{s}");
    assert!(PathBuf::from(s["iniPath"].as_str().unwrap()).starts_with(&root), "{s}");
    let saved = c.call("mysql.saveSettings", json!({ "patch": { "max_connections": 66 }, "version": V })).await.unwrap();
    assert_eq!(saved["settings"]["max_connections"], json!(66), "{saved}");
    assert_eq!(q(port, &instance_sock, "SELECT @@max_connections"), "66", "restarted with the new value");
    assert_ne!(q(main_port, "mysqld.sock", "SELECT @@max_connections"), "66", "the main server is untouched");
    assert!(c.call("mysql.saveSettings", json!({ "patch": { "port": main_port }, "version": V })).await.is_err(), "the main port is refused");
    c.call("mysql.restart", json!({ "version": V })).await.unwrap();
    assert_eq!(svc(&status().await, &format!("mysql-{V}")).unwrap()["state"], "running");

    // Stop all, Start all: it comes back on the same port.
    c.call("services.stopAll", json!({})).await.unwrap();
    assert!(svc(&status().await, &format!("mysql-{V}")).is_none());
    c.call("services.startAll", json!({})).await.unwrap();
    let st = status().await;
    assert_eq!(svc(&st, &format!("mysql-{V}")).map(|s| s["port"].clone()), Some(json!(port.to_string())), "{st}");
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "running");
    assert!(q(port, &instance_sock, "SHOW DATABASES").lines().any(|l| l == "only_on_1011"), "its data survived");

    // Stopped by the user: the port stays reserved, Start all leaves it off.
    c.call("mysql.stopVersion", json!({ "version": V })).await.unwrap();
    assert!(svc(&status().await, &format!("mysql-{V}")).is_none());
    assert!(toml().contains(&format!("\"{V}\" = {{ port = {port} }}")), "{}", toml());
    c.call("services.startAll", json!({})).await.unwrap();
    assert!(svc(&status().await, &format!("mysql-{V}")).is_none(), "Start all leaves a stopped version off");

    // The MCP tools by their Electron names.
    let st = c.call("start_mysql_version", json!({ "version": V })).await.unwrap_or_else(|e| panic!("start_mysql_version: {}", e.message));
    assert_eq!(svc(&st, &format!("mysql-{V}")).unwrap()["state"], "running", "{st}");
    let st = c.call("stop_mysql_version", json!({ "version": V })).await.unwrap();
    assert!(svc(&st, &format!("mysql-{V}")).is_none());
    assert!(c.call("start_mysql_version", json!({ "version": "9.9.9" })).await.is_err(), "not installed");

    // The active version through the same ops is the main server.
    let st = c.call("mysql.stopVersion", json!({ "version": main["version"] })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "stopped");
    let st = c.call("mysql.startVersion", json!({ "version": main["version"] })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "running");

    // Uninstalling it frees its port entry; the main server keeps running.
    c.call("mysql.startVersion", json!({ "version": V })).await.unwrap();
    let st = c.call("services.uninstall", json!({ "id": "mariadb", "version": V })).await.unwrap();
    assert!(svc(&st, &format!("mysql-{V}")).is_none() && svc(&st, "mariadb").unwrap()["state"] == "running", "{st}");
    assert!(!root.exists() && !toml().contains(V), "{}", toml());
}

/// phpMyAdmin on a running nginx + PHP + MySQL/MariaDB (`get(host, path)` = an HTTPS GET with
/// only EnvKit's CA): turning it on installs it from the mirror and serves it at
/// phpmyadmin.test, logged in as root through the generated config.inc.php; Settings round-trip
/// through the file (a save rewrites it, an apply keeps hand edits); turning it off removes the
/// vhost.
pub async fn phpmyadmin_round(c: &Client, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    assert_eq!(c.call("phpmyadmin.settings", json!({})).await.unwrap(), serde_json::Value::Null, "not installed yet");
    let on = c.call("adminUi.setPhpMyAdmin", json!({ "enabled": true })).await.unwrap_or_else(|e| panic!("setPhpMyAdmin: {}", e.message));
    assert_eq!((on["enabled"].clone(), on["hostname"].clone()), (json!(true), json!("phpmyadmin.test")), "{on}");
    assert!(on["url"].as_str().unwrap().starts_with("https://phpmyadmin.test"), "{on}");

    // Logged in as root: the home page names the server, and the database list reads it.
    let home = get("phpmyadmin.test", "/");
    assert!(home.contains("phpMyAdmin") && home.contains("MariaDB") && !home.contains("Cannot log in"), "{}", &home[..home.len().min(3000)]);
    let dbs = get("phpmyadmin.test", "/index.php?route=/server/databases");
    assert!(dbs.contains("information_schema"), "{}", &dbs[..dbs.len().min(3000)]);

    let s = c.call("phpmyadmin.settings", json!({})).await.unwrap();
    assert_eq!((s["version"].clone(), s["settings"]["auth_type"].clone(), s["settings"]["mysql_user"].clone()), (json!("5.2.3"), json!("config"), json!("root")), "{s}");
    let file = PathBuf::from(s["configPath"].as_str().unwrap());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Generated by EnvKit") && text.contains("$cfg['Servers'][$i]['extension'] = 'mysqli';"), "{text}");
    assert_eq!(c.call("config.open", json!({ "kind": "phpmyadmin" })).await.unwrap()["path"], json!(file), "the file the Settings tab opens");

    // A hand edit survives an apply (turning it on again); a Settings save rewrites the file.
    std::fs::write(&file, format!("{text}\n$cfg['ThemeDefault'] = 'pmahomme'; // by hand\n")).unwrap();
    c.call("adminUi.setPhpMyAdmin", json!({ "enabled": true })).await.unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("// by hand"));
    let saved = c.call("phpmyadmin.saveSettings", json!({ "patch": { "auth_type": "cookie", "max_size": "64M", "default_lang": "de" } })).await.unwrap();
    assert_eq!((saved["settings"]["auth_type"].clone(), saved["settings"]["max_size"].clone(), saved["settings"]["default_lang"].clone()), (json!("cookie"), json!("64M"), json!("de")), "{saved}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("// by hand") && !text.contains("['user']") && text.contains("$cfg['MaxSize'] = '64M';"), "{text}");
    let login = get("phpmyadmin.test", "/");
    assert!(login.contains("pma_username") && login.contains("pma_password"), "cookie auth shows the login form");
    c.call("phpmyadmin.saveSettings", json!({ "patch": { "auth_type": "config", "default_lang": "en" } })).await.unwrap();
    assert!(get("phpmyadmin.test", "/").contains("information_schema") || get("phpmyadmin.test", "/index.php?route=/server/databases").contains("information_schema"));

    // Off: no vhost (the unknown-host server answers 404), the install stays.
    let off = c.call("adminUi.setPhpMyAdmin", json!({ "enabled": false })).await.unwrap();
    assert_eq!(off["enabled"], json!(false));
    assert!(!get("phpmyadmin.test", "/").contains("phpMyAdmin"));
    assert!(c.call("phpmyadmin.settings", json!({})).await.unwrap()["version"] == "5.2.3");
}

/// Settings → Web server (Electron's setWebServer) with Caddy on every OS: install it, switch
/// from a running nginx (nginx stops, Caddy starts on its own ports), a PHP site served over
/// HTTPS through Caddy's php_fastcgi, a new site picked up by `caddy reload` (same pid), Start
/// all bringing only the active server, the refusals, and the switch back. Needs PHP and nginx
/// running; `curl` and `ca` as for get_body.
pub async fn caddy_round(c: &Client, data: &Path, curl: &[&str], ca: &Path) {
    use serde_json::{json, Value};
    // Polls until the body starts with `want` (eventually() wants an exact body).
    let starts = |f: &dyn Fn() -> String, want: &str| {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let got = f();
            if got.starts_with(want) || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null);
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "nginx")), (json!("nginx"), json!("running")), "{st}");
    let nginx_https = st["ports"]["https"].as_u64().unwrap() as u16;
    let (http, https) = (free_port(), free_port());
    let ports = c.call("ports.set", json!({ "patch": { "caddyHttp": http, "caddySsl": https } })).await.unwrap();
    assert_eq!((ports["caddyHttp"].as_u64(), ports["caddySsl"].as_u64()), (Some(u64::from(http)), Some(u64::from(https))));

    // Apache and FrankenPHP run on Windows and macOS (apache_round / apache_mac_round,
    // frankenphp_round); Linux refuses both.
    let refusals: &[(&str, &str)] = if cfg!(any(windows, target_os = "macos")) {
        &[("iis", "Unknown web server: iis")]
    } else {
        &[
            ("apache", "Apache is not available on this platform — the web servers here are Nginx, Caddy."),
            ("frankenphp", "FrankenPHP is not available in this build yet — the web servers here are Nginx and Caddy."),
            ("iis", "Unknown web server: iis"),
        ]
    };
    for &(server, want) in refusals {
        let e = c.call("set_web_server", json!({ "server": server })).await.unwrap_err();
        assert_eq!(e.message, want);
    }
    let t = Instant::now();
    c.call("install_service", json!({ "id": "caddy", "version": "2.11.4" })).await.unwrap_or_else(|e| panic!("install caddy: {}", e.message));
    eprintln!("installed caddy in {:.1}s", t.elapsed().as_secs_f32());

    let root = data.join("caddy-site");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 'caddy-site ' . $_SERVER['SERVER_SOFTWARE'] . ' ' . ($_SERVER['HTTPS'] ?? 'off');\n").unwrap();
    c.call("sites.add", json!({ "name": "caddysite", "root": root })).await.unwrap();
    // Custom config turned on under nginx: a broken Caddy file refuses the switch, a good one is
    // served after it (from the site's own file, imported by the Caddyfile).
    custom_config_switch_round(c, data, "caddy", "caddysite").await;

    let general = c.call("set_web_server", json!({ "server": "caddy" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    assert_eq!(general["web_server"], "caddy", "{general}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "caddy"), svc(&st, "nginx")), (json!("caddy"), json!("running"), json!("stopped")), "{st}");
    let caddyfile = std::fs::read_to_string(data.join("conf").join("caddy").join("Caddyfile")).unwrap();
    let own = std::fs::read_to_string(data.join("conf").join("caddy").join("custom").join("caddysite.caddy")).unwrap();
    assert!(caddyfile.contains("auto_https off") && caddyfile.contains("*.caddy\"") && own.contains(&format!("https://caddysite.test:{https}")), "{caddyfile}\n{own}");
    let body = starts(&|| get_body(curl, ca, "caddysite.test", https, "/"), "caddy-site Caddy");
    assert!(body.starts_with("caddy-site Caddy") && body.ends_with(" on"), "PHP through Caddy over HTTPS, from its own file: {body}");
    c.call("sites.setCustomConfig", json!({ "name": "caddysite", "enabled": false })).await.unwrap();
    let caddyfile = std::fs::read_to_string(data.join("conf").join("caddy").join("Caddyfile")).unwrap();
    assert!(caddyfile.contains(&format!("https://caddysite.test:{https}")), "{caddyfile}");
    assert!(starts(&|| get_body(curl, ca, "caddysite.test", https, "/"), "caddy-site Caddy").starts_with("caddy-site Caddy"));
    assert_eq!(get_body(curl, ca, "caddysite.test", nginx_https, "/"), "", "nginx no longer answers");
    let config_toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(config_toml.contains("web_server = \"caddy\""), "{config_toml}");

    // A new site is served after a reload, by the same Caddy process.
    let pid = |st: &Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "caddy").map(|s| s["pid"].clone()).unwrap();
    let before = pid(&c.call("status", json!({})).await.unwrap());
    let second = data.join("caddy-second");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("index.html"), "second site\n").unwrap();
    c.call("sites.add", json!({ "name": "caddysecond", "root": second })).await.unwrap();
    c.call("sites.setRewrite", json!({ "name": "caddysecond", "patch": { "rewrite": "static" } })).await.unwrap_or_else(|e| panic!("setRewrite: {}", e.message));
    assert_eq!(eventually(&|| get_body(curl, ca, "caddysecond.test", https, "/"), "second site\n"), "second site\n");
    assert_eq!(pid(&c.call("status", json!({})).await.unwrap()), before, "reloaded, not restarted");

    caddy_custom_config_round(c, data, "caddy", "caddysite", "caddy-site Caddy", &|h, p| get_body(curl, ca, h, https, p)).await;

    // Start all brings only the active web server.
    c.call("services.stopAll", json!({})).await.unwrap();
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((svc(&st, "caddy"), svc(&st, "nginx")), (json!("running"), json!("stopped")), "{st}");
    assert!(starts(&|| get_body(curl, ca, "caddysite.test", https, "/"), "caddy-site").starts_with("caddy-site"));

    // And back: nginx serves again, Caddy stops.
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap_or_else(|e| panic!("setWebServer: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "caddy"), svc(&st, "nginx")), (json!("nginx"), json!("stopped"), json!("running")), "{st}");
    let body = starts(&|| get_body(curl, ca, "caddysite.test", nginx_https, "/"), "caddy-site");
    assert!(body.starts_with("caddy-site") && !body.contains("Caddy"), "nginx serves it again: {body}");
    for s in ["caddysite", "caddysecond"] {
        c.call("sites.remove", json!({ "name": s })).await.unwrap();
    }
}

/// Custom config under Caddy or FrankenPHP (`unit`, the active web server, serving `site` on
/// `get(host, path)`): the site's own `custom/<site>.caddy` is seeded from its blocks and imported in
/// place of the generated ones, a hand edit is served and survives a re-apply, turning it off
/// parks the edited file and the generated block is back, and a file Caddy refuses is rolled
/// back with the site still served. `served` is the start of the site's normal page.
pub async fn caddy_custom_config_round(c: &Client, data: &Path, unit: &str, site: &str, served: &str, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let label = if unit == "caddy" { "Caddy" } else { "FrankenPHP" };
    let get_body_of = get;
    let get = |path: &str| get_body_of(&host, path);
    let starts = |path: &str, want: &str| {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let got = get(path);
            if got.starts_with(want) || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let record = || -> Value {
        let rec: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        rec.as_array().unwrap().iter().find(|s| s["name"] == site).cloned().unwrap()
    };
    let dir = data.join("conf").join(unit);
    let file = dir.join("custom").join(format!("{site}.caddy"));
    let parked = dir.join("custom").join(format!("{site}.caddy.disabled"));
    let caddyfile = || std::fs::read_to_string(dir.join("Caddyfile")).unwrap();
    let snippet = format!("(envkit_site_{site}) {{");
    let root = PathBuf::from(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["root"].as_str().unwrap());

    // On: seeded from the site's blocks, imported instead of generated, served as before.
    let v = c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap_or_else(|e| panic!("setCustomConfig under {label}: {}", e.message));
    assert_eq!(v.as_array().unwrap().iter().find(|s| s["name"] == site).unwrap()["custom_config"], json!(true));
    assert_eq!(record()["custom_config"], json!(true));
    let seeded = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    assert!(seeded.starts_with(&format!("# EnvKit — user-owned {label} vhost.")) && seeded.contains(&snippet) && seeded.contains(&format!("https://{host}:")), "{seeded}");
    assert!(!caddyfile().contains(&snippet) && caddyfile().contains("*.caddy\""), "left out of the Caddyfile, imported instead: {}", caddyfile());
    assert!(starts("/", served).starts_with(served), "served from its own file");

    // Dot-names are skipped as Caddy skips them (the import uses the OS's separators): a
    // `.old.caddy` folder and a broken `.shop.caddy` file don't refuse the config.
    let custom = dir.join("custom");
    std::fs::create_dir_all(custom.join(".old.caddy")).unwrap();
    std::fs::write(custom.join(".shop.caddy"), "this is { not valid\n").unwrap();
    assert_eq!(c.call("services.restart", json!({ "id": unit })).await.unwrap_or_else(|e| panic!("restart {unit} with dot-names: {}", e.message))["state"], "running");
    assert!(caddyfile().contains("*.caddy\"") && !caddyfile().contains("not valid"), "{}", caddyfile());
    assert!(starts("/", served).starts_with(served), "still served from its own file");
    std::fs::remove_dir(custom.join(".old.caddy")).unwrap();
    std::fs::remove_file(custom.join(".shop.caddy")).unwrap();
    let w = c.call("sites.webConfig", json!({ "name": site, "open": false })).await.unwrap();
    assert_eq!(PathBuf::from(w["path"].as_str().unwrap()), file);

    // A hand edit is the user's: served, and kept through a re-apply.
    let other = data.join(format!("{site}-custom-root"));
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("cc-check.txt"), "custom ok").unwrap();
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    assert!(seeded.contains(&fwd(&root)), "the seed names the site root: {seeded}");
    // The edit also declares a name of its own (it is reserved from then on).
    let extra = format!("cc-extra-{site}.test");
    let edited = format!("{}\nhttp://{extra} {{\n\trespond \"extra\"\n}}\n", seeded.replace(&fwd(&root), &fwd(&other)));
    std::fs::write(&file, &edited).unwrap();
    c.call("services.restart", json!({ "id": unit })).await.unwrap_or_else(|e| panic!("restart {unit}: {}", e.message));
    assert_eq!(starts("/cc-check.txt", "custom ok"), "custom ok");
    let tmp_name = format!("{site}reapply");
    let tmp_site = data.join(format!("{site}-reapply"));
    std::fs::create_dir_all(&tmp_site).unwrap();
    c.call("sites.add", json!({ "name": tmp_name, "root": tmp_site })).await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited, "kept as edited");
    assert_eq!(starts("/cc-check.txt", "custom ok"), "custom ok");
    // Another site can't take a name the custom vhost declares (Caddy would refuse it twice).
    let e = c.call("sites.setDomain", json!({ "name": tmp_name, "aliases": [extra] })).await.unwrap_err();
    assert!(e.message.starts_with(&format!("{extra} is declared in the Custom config vhost of site \"{site}\"")), "{}", e.message);
    // Review H1/M2: an edit that writes another site's address exactly as its generated block does
    // (Caddy would refuse both) never fails an apply or a start: that block is left out (the file
    // serves the name), the window says so (status.warnings), and every service still starts.
    let https_port: String = {
        let at = seeded.find(&format!("https://{host}:")).unwrap() + format!("https://{host}:").len();
        seeded[at..].chars().take_while(char::is_ascii_digit).collect()
    };
    let taken_addr = format!("https://{tmp_name}.test:{https_port}");
    std::fs::write(&file, format!("{edited}\n{taken_addr} {{\n\trespond \"taken\"\n}}\n")).unwrap();
    c.call("sites.setRewrite", json!({ "name": tmp_name, "patch": { "rewrite": "static" } })).await.unwrap_or_else(|e| panic!("an apply with a clashing custom file: {}", e.message));
    // Only that address leaves the generated config (checked against Caddy's own `adapt`): its http block stays.
    assert!(!caddyfile().contains(&format!("{taken_addr} {{")) && caddyfile().contains(&format!("http://{tmp_name}.test:")), "only the https address is left out: {}", caddyfile());
    let st = c.call("status", json!({})).await.unwrap();
    let warned = st["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap_or_default().contains(&format!("declares {taken_addr} exactly as site \"{tmp_name}\"'s generated block does")));
    assert!(warned, "a warning in the window: {}", st["warnings"]);
    for id in [unit, "php"] {
        assert_eq!(c.call("services.restart", json!({ "id": id })).await.unwrap_or_else(|e| panic!("restart {id}: {}", e.message))["state"], "running", "{id} starts with the clashing file");
    }
    assert_eq!(starts("/cc-check.txt", "custom ok"), "custom ok", "{label} serves the other sites");
    std::fs::write(&file, &edited).unwrap();
    c.call("sites.setRewrite", json!({ "name": tmp_name, "patch": { "rewrite": "static" } })).await.unwrap();
    assert!(caddyfile().contains(&format!("{taken_addr} {{")), "its https address is back");
    let st = c.call("status", json!({})).await.unwrap();
    assert!(!st["warnings"].to_string().contains(&taken_addr), "{}", st["warnings"]);
    // A removed Custom config site: its edited file is parked, untouched seeds go.
    c.call("sites.setCustomConfig", json!({ "name": tmp_name, "enabled": true })).await.unwrap();
    let tmp_file = dir.join("custom").join(format!("{tmp_name}.caddy"));
    let nginx_tmp = data.join("conf").join("nginx").join("custom").join(format!("{tmp_name}.conf"));
    assert!(tmp_file.is_file() && nginx_tmp.is_file());
    std::fs::write(&tmp_file, format!("{}# mine\n", std::fs::read_to_string(&tmp_file).unwrap())).unwrap();
    c.call("sites.remove", json!({ "name": tmp_name })).await.unwrap();
    assert!(!tmp_file.exists() && dir.join("custom").join(format!("{tmp_name}.caddy.disabled")).is_file(), "edited: parked");
    assert!(!nginx_tmp.exists() && !nginx_tmp.with_extension("conf.disabled").exists(), "untouched: removed");
    std::fs::remove_file(dir.join("custom").join(format!("{tmp_name}.caddy.disabled"))).unwrap();

    // Off: the edited file is parked (never deleted), the generated block is back.
    c.call("sites.setCustomConfig", json!({ "name": site, "enabled": false })).await.unwrap();
    assert_eq!(record()["custom_config"], json!(false));
    assert!(!file.exists() && std::fs::read_to_string(&parked).unwrap() == edited, "parked as edited");
    assert!(caddyfile().contains(&snippet));
    let gone = || if get("/cc-check.txt") == "custom ok" { "still".to_string() } else { "gone".to_string() };
    assert_eq!(eventually(&gone, "gone"), "gone", "the generated block again");
    assert!(starts("/", served).starts_with(served));

    // A file Caddy refuses: the switch is rolled back, the file parked again, the site served.
    std::fs::write(&parked, format!("https://{host} {{\n\tenvkit_no_such_directive on\n}}\n")).unwrap();
    let e = c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap_err();
    assert!(e.message.starts_with(&format!("{label} refused the new config:")), "{}", e.message);
    assert_eq!(record()["custom_config"], json!(false), "rolled back");
    assert!(!file.exists() && parked.is_file(), "the refused file is parked again");
    assert!(caddyfile().contains(&snippet));
    assert!(starts("/", served).starts_with(served), "{label} kept serving");
    std::fs::remove_file(&parked).unwrap();
    let _ = std::fs::remove_dir_all(&other);

    // Disabled and enabled again with an untouched seed: removed with the site's vhost, seeded
    // again when it comes back, still served from it.
    c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap();
    assert!(file.is_file());
    c.call("sites.setEnabled", json!({ "name": site, "enabled": false })).await.unwrap();
    assert!(!file.exists() && !parked.exists(), "an untouched seed is removed, not parked");
    c.call("sites.setEnabled", json!({ "name": site, "enabled": true })).await.unwrap();
    assert!(file.is_file() && !caddyfile().contains(&snippet));
    assert!(starts("/", served).starts_with(served));
    c.call("sites.setCustomConfig", json!({ "name": site, "enabled": false })).await.unwrap();
    assert!(!file.exists() && !parked.exists() && caddyfile().contains(&snippet));

    // A turn-on whose file can't be written for the running server is undone: the generated
    // vhost keeps serving (a folder sits where the file would go).
    std::fs::create_dir_all(&file).unwrap();
    let e = c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap_err();
    assert!(e.message.starts_with("Custom config wasn't turned on"), "{}", e.message);
    assert_eq!(record()["custom_config"], json!(false));
    assert!(caddyfile().contains(&snippet), "{}", caddyfile());
    assert!(starts("/", served).starts_with(served), "the generated vhost serves it");
    std::fs::remove_dir(&file).unwrap();
}

/// Custom config turned on under nginx seeds the Caddy/FrankenPHP file too; a broken
/// one makes the switch refuse (the previous server keeps running with its setting, the message
/// names the file); a good one is served after the switch. Called with nginx active and `site`
/// served; leaves Custom config on and `unit` not switched to.
pub async fn custom_config_switch_round(c: &Client, data: &Path, unit: &str, site: &str) {
    use serde_json::{json, Value};
    let label = if unit == "caddy" { "Caddy" } else { "FrankenPHP" };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null);
    c.call("sites.setCustomConfig", json!({ "name": site, "enabled": true })).await.unwrap_or_else(|e| panic!("setCustomConfig under nginx: {}", e.message));
    let file = data.join("conf").join(unit).join("custom").join(format!("{site}.caddy"));
    let good = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("seeded for {label} under nginx: {}: {e}", file.display()));
    std::fs::write(&file, format!("https://{site}.test {{\n\tenvkit_no_such_directive on\n}}\n")).unwrap();
    let e = c.call("set_web_server", json!({ "server": unit })).await.unwrap_err();
    assert!(e.message.starts_with(&format!("{label} refused its config, so the web server stays Nginx:")), "{}", e.message);
    assert!(e.message.contains(&format!("the Custom config vhost of site \"{site}\"")), "names the file: {}", e.message);
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "nginx")), (json!("nginx"), json!("running")), "{st}");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().lines().all(|l| l.trim() != format!("web_server = \"{unit}\"")));
    std::fs::write(&file, good).unwrap();
}

/// Settings → Web server with FrankenPHP (Windows and macOS, as in the Electron app): refused
/// before it is installed, installed from the mirror, a switch from a running nginx, a PHP site
/// over HTTPS run by the embedded PHP (`php_sapi_name()` = frankenphp) whose upload limit follows
/// nginx's body size (a changed php.ini restarts it), a proxy site, a new site picked up by a
/// reload of the same process, and the switch back to nginx. Needs PHP and nginx running; `curl`
/// and `ca` as for get_body.
pub async fn frankenphp_round(c: &Client, data: &Path, curl: &[&str], ca: &Path) {
    use serde_json::{json, Value};
    let starts = |f: &dyn Fn() -> String, want: &str| {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let got = f();
            if got.starts_with(want) || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null);
    let pid = |st: &Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "frankenphp").map(|s| s["pid"].clone()).unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "nginx"), svc(&st, "frankenphp")), (json!("nginx"), json!("running"), json!("stopped")), "{st}");
    let nginx_https = st["ports"]["https"].as_u64().unwrap() as u16;

    let (http, https) = (free_port(), free_port());
    let ports = c.call("ports.set", json!({ "patch": { "frankenphpHttp": http, "frankenphpSsl": https } })).await.unwrap();
    assert_eq!((ports["frankenphpHttp"].as_u64(), ports["frankenphpSsl"].as_u64()), (Some(u64::from(http)), Some(u64::from(https))));
    let t = Instant::now();
    c.call("install_service", json!({ "id": "frankenphp", "version": "1.13.0" })).await.unwrap_or_else(|e| panic!("install frankenphp: {}", e.message));
    eprintln!("installed frankenphp in {:.1}s", t.elapsed().as_secs_f32());
    let bin = data.join("services").join("frankenphp").join("1.13.0").join(if cfg!(windows) { "frankenphp.exe" } else { "frankenphp" });
    assert!(bin.is_file(), "{}", bin.display());

    let site = data.join("fp-site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.php"), "<?php echo 'fp-site ' . php_sapi_name() . ' ' . ini_get('upload_max_filesize') . ' ' . ($_SERVER['HTTPS'] ?? 'off') . ' ' . (extension_loaded('mbstring') ? 'mb' : 'nomb');\n").unwrap();
    c.call("sites.add", json!({ "name": "fpsite", "root": site })).await.unwrap();
    let backend = tiny_http("backend");
    c.call("sites.createProxy", json!({ "name": "fpproxy", "port": backend })).await.unwrap_or_else(|e| panic!("createProxy: {}", e.message));
    custom_config_switch_round(c, data, "frankenphp", "fpsite").await;

    let general = c.call("set_web_server", json!({ "server": "frankenphp" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    assert_eq!(general["web_server"], "frankenphp", "{general}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "frankenphp"), svc(&st, "nginx")), (json!("frankenphp"), json!("running"), json!("stopped")), "{st}");
    let dir = data.join("conf").join("frankenphp");
    let own = std::fs::read_to_string(dir.join("custom").join("fpsite.caddy")).unwrap();
    assert!(own.contains("\tphp_server") && own.contains(&format!("https://fpsite.test:{https}")), "{own}");
    let body = starts(&|| get_body(curl, ca, "fpsite.test", https, "/"), "fp-site");
    assert_eq!(body, "fp-site frankenphp 1024m on mb", "PHP inside FrankenPHP over HTTPS with EnvKit's php.ini, from the site's own file");
    c.call("sites.setCustomConfig", json!({ "name": "fpsite", "enabled": false })).await.unwrap();
    let caddyfile = std::fs::read_to_string(dir.join("Caddyfile")).unwrap();
    assert!(caddyfile.contains("\tphp_server") && !caddyfile.contains("php_fastcgi") && caddyfile.contains(&format!("https://fpsite.test:{https}")), "{caddyfile}");
    assert_eq!(starts(&|| get_body(curl, ca, "fpsite.test", https, "/"), "fp-site"), "fp-site frankenphp 1024m on mb");
    assert_eq!(starts(&|| get_body(curl, ca, "fpproxy.test", https, "/x"), "backend"), "backend /x");
    assert_eq!(get_body(curl, ca, "fpsite.test", nginx_https, "/"), "", "nginx no longer answers");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("web_server = \"frankenphp\""));

    // nginx's body size is PHP's upload limit: the new php.ini restarts FrankenPHP.
    let before = pid(&c.call("status", json!({})).await.unwrap());
    c.call("nginx.saveSettings", json!({ "patch": { "client_max_body_size": "48m" } })).await.unwrap_or_else(|e| panic!("nginx.saveSettings: {}", e.message));
    assert!(std::fs::read_to_string(dir.join("php.ini")).unwrap().contains("\nupload_max_filesize = 48m\n"));
    assert_eq!(starts(&|| get_body(curl, ca, "fpsite.test", https, "/"), "fp-site frankenphp 48m"), "fp-site frankenphp 48m on mb");
    let after = pid(&c.call("status", json!({})).await.unwrap());
    assert_ne!(after, before, "restarted on the new php.ini");
    // A new site is served after a reload, by the same process.
    let second = data.join("fp-second");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("index.html"), "second site\n").unwrap();
    c.call("sites.add", json!({ "name": "fpsecond", "root": second })).await.unwrap();
    c.call("sites.setRewrite", json!({ "name": "fpsecond", "patch": { "rewrite": "static" } })).await.unwrap_or_else(|e| panic!("setRewrite: {}", e.message));
    assert_eq!(eventually(&|| get_body(curl, ca, "fpsecond.test", https, "/"), "second site\n"), "second site\n");
    assert_eq!(pid(&c.call("status", json!({})).await.unwrap()), after, "reloaded, not restarted");
    c.call("nginx.saveSettings", json!({ "patch": { "client_max_body_size": "1024m" } })).await.unwrap();
    caddy_custom_config_round(c, data, "frankenphp", "fpsite", "fp-site frankenphp", &|h, p| get_body(curl, ca, h, https, p)).await;

    // And back: nginx serves again with php-fpm/php-cgi, FrankenPHP stops and frees its port.
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap_or_else(|e| panic!("setWebServer: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "frankenphp"), svc(&st, "nginx")), (json!("nginx"), json!("stopped"), json!("running")), "{st}");
    let body = starts(&|| get_body(curl, ca, "fpsite.test", nginx_https, "/"), "fp-site");
    assert!(body.starts_with("fp-site ") && !body.contains("frankenphp"), "nginx serves it again: {body}");
    assert_eq!(get_body(curl, ca, "fpsite.test", https, "/"), "", "FrankenPHP no longer answers");
    for s in ["fpsite", "fpproxy", "fpsecond"] {
        c.call("sites.remove", json!({ "name": s })).await.unwrap();
    }
}

/// Settings → Web server with Apache (Windows only, as in the Electron app): install it from the
/// mirror (mod_fcgid fetched next to it and loaded by httpd.conf), switch from a running nginx,
/// a PHP site over HTTPS through mod_fcgid with the site's own PHP version, a proxy site, a new
/// site picked up by a restart (no graceful reload on Windows), Start all bringing only Apache,
/// and the switch back to nginx. Needs PHP and nginx running and a second PHP version
/// installable (`older`); `curl` and `ca` as for get_body.
pub async fn apache_round(c: &Client, data: &Path, curl: &[&str], ca: &Path, older: &str) {
    use serde_json::{json, Value};
    let starts = |f: &dyn Fn() -> String, want: &str| {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let got = f();
            if got.starts_with(want) || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null);
    let pid = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["pid"].clone()).unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "nginx")), (json!("nginx"), json!("running")), "{st}");
    let nginx_https = st["ports"]["https"].as_u64().unwrap() as u16;
    let (http, https) = (free_port(), free_port());
    let ports = c.call("ports.set", json!({ "patch": { "apacheHttp": http, "apacheSsl": https } })).await.unwrap();
    assert_eq!((ports["apacheHttp"].as_u64(), ports["apacheSsl"].as_u64()), (Some(u64::from(http)), Some(u64::from(https))));

    let t = Instant::now();
    let r = c.call("install_service", json!({ "id": "apache", "version": "2.4.68" })).await.unwrap_or_else(|e| panic!("install apache: {}", e.message));
    eprintln!("installed apache in {:.1}s: {r}", t.elapsed().as_secs_f32());
    let root = data.join("services").join("apache").join("2.4.68").join("Apache24");
    assert!(root.join("bin").join("httpd.exe").is_file() && root.join("modules").join("mod_fcgid.so").is_file(), "{}", root.display());
    let conf = std::fs::read_to_string(root.join("conf").join("httpd.conf")).unwrap();
    assert!(conf.contains("LoadModule fcgid_module modules/mod_fcgid.so") && conf.contains("# BEGIN envkit") && !conf.contains("\"C:/Apache24\""), "{conf}");

    // A PHP site on the default PHP, a second one pinned to another version, and a proxy site.
    let site = data.join("apache-site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.php"), "<?php echo 'apache-site ' . PHP_VERSION . ' ' . $_SERVER['SERVER_SOFTWARE'] . ' ' . ($_SERVER['HTTPS'] ?? 'off') . ' ' . (extension_loaded('mbstring') ? 'mb' : 'nomb');\n").unwrap();
    c.call("sites.add", json!({ "name": "apachesite", "root": site })).await.unwrap();
    c.call("services.install", json!({ "id": "php", "version": older })).await.unwrap_or_else(|e| panic!("install php {older}: {}", e.message));
    let default = c.call("php.versions", json!({})).await.unwrap().as_array().unwrap().iter().find(|v| v["version"] != older).unwrap()["version"].as_str().unwrap().to_string();
    c.call("php.setDefault", json!({ "version": default })).await.unwrap();
    let pinned = data.join("apache-pinned");
    std::fs::create_dir_all(&pinned).unwrap();
    std::fs::write(pinned.join("index.php"), "<?php echo 'pinned ' . PHP_VERSION;\n").unwrap();
    c.call("sites.add", json!({ "name": "apachepinned", "root": pinned })).await.unwrap();
    c.call("sites.setPhp", json!({ "name": "apachepinned", "version": older })).await.unwrap();
    let backend = tiny_http("backend");
    c.call("sites.createProxy", json!({ "name": "apacheproxy", "port": backend })).await.unwrap_or_else(|e| panic!("createProxy: {}", e.message));

    let general = c.call("set_web_server", json!({ "server": "apache" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    assert_eq!(general["web_server"], "apache", "{general}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "apache"), svc(&st, "nginx")), (json!("apache"), json!("running"), json!("stopped")), "{st}");
    let vhosts = std::fs::read_to_string(data.join("conf").join("apache").join("envkit-apache.conf")).unwrap();
    assert!(vhosts.contains(&format!("<VirtualHost *:{https}>")) && vhosts.contains("FcgidWrapper"), "{vhosts}");
    let body = starts(&|| get_body(curl, ca, "apachesite.test", https, "/"), "apache-site");
    assert!(body.starts_with(&format!("apache-site {default} Apache")) && body.ends_with(" on mb"), "PHP through mod_fcgid over HTTPS with EnvKit's php.ini: {body}");
    assert_eq!(starts(&|| get_body(curl, ca, "apachepinned.test", https, "/"), "pinned"), format!("pinned {older}"), "the site's own PHP version");
    assert_eq!(starts(&|| get_body(curl, ca, "apacheproxy.test", https, "/x"), "backend"), "backend /x");
    assert_eq!(get_body(curl, ca, "apachesite.test", nginx_https, "/"), "", "nginx no longer answers");

    // Custom config under Apache: the site's own custom/<site>.conf, seeded and served; a file
    // httpd -t refuses rolls the switch back; off removes the untouched seed.
    let own = data.join("conf").join("apache").join("custom").join("apachesite.conf");
    let parked = own.with_extension("conf.disabled");
    c.call("sites.setCustomConfig", json!({ "name": "apachesite", "enabled": true })).await.unwrap_or_else(|e| panic!("setCustomConfig under Apache: {}", e.message));
    let seeded = std::fs::read_to_string(&own).unwrap();
    assert!(seeded.starts_with("# EnvKit — user-owned apache vhost.") && seeded.contains("ServerName apachesite.test"), "{seeded}");
    assert!(!std::fs::read_to_string(data.join("conf").join("apache").join("envkit-apache.conf")).unwrap().contains("ServerName apachesite.test"));
    assert!(starts(&|| get_body(curl, ca, "apachesite.test", https, "/"), "apache-site").starts_with("apache-site"), "served from its own file");
    let w = c.call("sites.webConfig", json!({ "name": "apachesite", "open": false })).await.unwrap();
    assert_eq!(PathBuf::from(w["path"].as_str().unwrap()), own);
    c.call("sites.setCustomConfig", json!({ "name": "apachesite", "enabled": false })).await.unwrap();
    assert!(!own.exists() && !parked.exists(), "an untouched seed is removed");
    std::fs::write(&parked, "<VirtualHost *:80>\n  EnvkitNoSuchDirective on\n</VirtualHost>\n").unwrap();
    let e = c.call("sites.setCustomConfig", json!({ "name": "apachesite", "enabled": true })).await.unwrap_err();
    assert!(e.message.starts_with("Apache refused the new config:"), "{}", e.message);
    assert!(!own.exists() && parked.is_file(), "the refused file is parked again");
    std::fs::remove_file(&parked).unwrap();
    assert!(starts(&|| get_body(curl, ca, "apachesite.test", https, "/"), "apache-site").starts_with("apache-site"), "Apache kept serving");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("web_server = \"apache\""));

    // A new site restarts Apache (a new pid) and is served.
    let before = pid(&c.call("status", json!({})).await.unwrap(), "apache");
    let second = data.join("apache-second");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("index.html"), "second site\n").unwrap();
    c.call("sites.add", json!({ "name": "apachesecond", "root": second })).await.unwrap();
    c.call("sites.setRewrite", json!({ "name": "apachesecond", "patch": { "rewrite": "static" } })).await.unwrap_or_else(|e| panic!("setRewrite: {}", e.message));
    assert_eq!(eventually(&|| get_body(curl, ca, "apachesecond.test", https, "/"), "second site\n"), "second site\n");
    assert_ne!(pid(&c.call("status", json!({})).await.unwrap(), "apache"), before, "restarted on the new config");

    // Start all brings only the active web server.
    c.call("services.stopAll", json!({})).await.unwrap();
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((svc(&st, "apache"), svc(&st, "nginx")), (json!("running"), json!("stopped")), "{st}");
    assert!(starts(&|| get_body(curl, ca, "apachesite.test", https, "/"), "apache-site").starts_with("apache-site"));

    // And back: nginx serves again, Apache stops and frees its ports.
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap_or_else(|e| panic!("setWebServer: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "apache"), svc(&st, "nginx")), (json!("nginx"), json!("stopped"), json!("running")), "{st}");
    let body = starts(&|| get_body(curl, ca, "apachesite.test", nginx_https, "/"), "apache-site");
    assert!(body.starts_with("apache-site") && !body.contains("Apache"), "nginx serves it again: {body}");
    assert_eq!(get_body(curl, ca, "apachesite.test", https, "/"), "", "Apache no longer answers");
    for s in ["apachesite", "apachepinned", "apacheproxy", "apachesecond"] {
        c.call("sites.remove", json!({ "name": s })).await.unwrap();
    }
    c.call("services.uninstall", json!({ "id": "php", "version": older })).await.unwrap();
}

/// Apache on macOS (EnvKit's own httpd build from the mirror): install, the patched httpd.conf
/// (mod_proxy_fcgi on, EnvKit's block, no build path left), the switch from nginx, a PHP site
/// over HTTPS through the default PHP's php-fpm, the site's own `.htaccess` (rewrite, redirect,
/// header: what a cPanel-style site needs), and the switch back to nginx with
/// Apache stopped. Needs nginx and PHP running; `curl` and `ca` as for get_body.
pub async fn apache_mac_round(c: &Client, data: &Path, curl: &[&str], ca: &Path) {
    use serde_json::{json, Value};
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null);
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "nginx"), svc(&st, "php")), (json!("nginx"), json!("running"), json!("running")), "{st}");
    let nginx_https = st["ports"]["https"].as_u64().unwrap() as u16;
    let (http, https) = (free_port(), free_port());
    c.call("ports.set", json!({ "patch": { "apacheHttp": http, "apacheSsl": https } })).await.unwrap();

    let t = Instant::now();
    // The window's Install (no version: the catalog's default, 2.4.68).
    let r = c.call("services.install", json!({ "id": "apache" })).await.unwrap_or_else(|e| panic!("install apache: {}", e.message));
    assert_eq!((r["service"]["installed"].clone(), r["service"]["version"].clone()), (json!(true), json!("2.4.68")), "{r}");
    eprintln!("installed apache in {:.1}s: {r}", t.elapsed().as_secs_f32());
    let dir = data.join("services").join("apache").join("2.4.68");
    let root = [dir.clone(), dir.join("httpd-2.4.68-darwin-arm64")].into_iter().find(|d| d.join("bin").join("httpd").is_file()).unwrap_or_else(|| panic!("no bin/httpd under {}", dir.display()));

    // A PHP site whose own .htaccess routes, redirects and sets a header.
    let site = data.join("apache-mac-site");
    std::fs::create_dir_all(site.join("old")).unwrap();
    std::fs::write(site.join("index.php"), "<?php echo 'apache-mac ' . PHP_VERSION . ' ' . $_SERVER['SERVER_SOFTWARE'] . ' page=' . ($_GET['page'] ?? '-');\n").unwrap();
    std::fs::write(site.join(".htaccess"), "RewriteEngine On\nRewriteRule ^pretty/(\\w+)$ index.php?page=$1 [L,QSA]\nRedirect 301 /old/ /new/\nHeader set X-EnvKit-Htaccess \"works\"\n").unwrap();
    c.call("sites.add", json!({ "name": "apachemac", "root": site })).await.unwrap();

    let general = c.call("set_web_server", json!({ "server": "apache" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    assert_eq!(general["web_server"], "apache", "{general}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "apache"), svc(&st, "nginx")), (json!("apache"), json!("running"), json!("stopped")), "{st}");
    let conf = std::fs::read_to_string(root.join("conf").join("httpd.conf")).unwrap();
    assert!(conf.contains("\nLoadModule proxy_fcgi_module modules/mod_proxy_fcgi.so") && conf.contains("# BEGIN envkit") && !conf.contains("envkit-mac-services"), "{conf}");
    let vhosts = std::fs::read_to_string(data.join("conf").join("apache").join("envkit-apache.conf")).unwrap();
    assert!(vhosts.contains("proxy:fcgi://127.0.0.1:") && !vhosts.contains("FcgidWrapper"), "{vhosts}");

    let default = c.call("php.versions", json!({})).await.unwrap().as_array().unwrap().iter().find(|v| v["default"] == true).unwrap()["version"].as_str().unwrap().to_string();
    // SERVER_SOFTWARE also names OpenSSL once mod_ssl is loaded ("Apache/2.4.68 (Unix) OpenSSL/3.x").
    let want = format!("apache-mac {default} Apache/2.4.68 (Unix)");
    let page = |path: &str| {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let got = get_body(curl, ca, "apachemac.test", https, path);
            if got.starts_with(&want) || Instant::now() > until {
                return got;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let body = page("/");
    assert!(body.starts_with(&want) && body.ends_with(" page=-"), "PHP through php-fpm over HTTPS: {body}");
    let body = page("/pretty/about");
    assert!(body.starts_with(&want) && body.ends_with(" page=about"), ".htaccess RewriteRule: {body}");
    let head = |path: &str| {
        let out = Command::new(curl[0])
            .args(&curl[1..])
            .args(["-sS", "--max-time", "15", "-o", "/dev/null", "-D", "-", "--cacert"])
            .arg(ca)
            .args(["--resolve", &format!("apachemac.test:{https}:127.0.0.1"), &format!("https://apachemac.test:{https}{path}")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_lowercase()
    };
    let redirect = head("/old/x");
    assert!(redirect.starts_with("http/1.1 301") && redirect.contains(&format!("location: https://apachemac.test:{https}/new/x")), ".htaccess Redirect: {redirect}");
    // `Header set` applies to successful responses (Apache's own rule; `Header always set` covers
    // redirects too), so it is checked on the page itself.
    let ok = head("/");
    assert!(ok.starts_with("http/1.1 200") && ok.contains("x-envkit-htaccess: works"), ".htaccess Header: {ok}");
    assert_eq!(get_body(curl, ca, "apachemac.test", nginx_https, "/"), "", "nginx no longer answers");

    // And back: nginx serves the site again and Apache stops.
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap_or_else(|e| panic!("setWebServer: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), svc(&st, "apache"), svc(&st, "nginx")), (json!("nginx"), json!("stopped"), json!("running")), "{st}");
    let body = eventually(&|| get_body(curl, ca, "apachemac.test", nginx_https, "/").chars().take(10).collect(), "apache-mac");
    assert_eq!(body, "apache-mac", "nginx serves it again");
    assert_eq!(get_body(curl, ca, "apachemac.test", https, "/"), "", "Apache no longer answers");
    c.call("sites.remove", json!({ "name": "apachemac" })).await.unwrap();
}

/// Laravel Reverb on a real Laravel project (Electron's Site → Reverb): the refusals, install
/// through Composer, enable on a port in 8080–8099, Reverb's HTTP API answering the same
/// directly and through the web server over HTTPS while /appointments stays the app's, the .env
/// keys, a restart (new pid), and off again. Needs PHP, Composer, nginx and network.
pub async fn reverb_round(c: &Client, root: &Path, name: &str, curl: &[&str], ca: &Path) {
    use serde_json::{json, Value};
    let st = c.call("status", json!({})).await.unwrap();
    let https = st["ports"]["https"].as_u64().unwrap() as u16;
    let host = format!("{name}.test");
    let site = |st: &Value| st["sites"].as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();
    assert_eq!(site(&st)["hasReverb"], false, "{}", site(&st));
    let e = c.call("sites.restartReverb", json!({ "name": name })).await.unwrap_err();
    assert_eq!(e.message, "Reverb is not enabled for this site");
    let e = c.call("sites.applyReverbEnv", json!({ "name": name })).await.unwrap_err();
    assert_eq!(e.message, "Enable Reverb for this site first");

    let t = Instant::now();
    if let Err(e) = c.call("sites.installReverb", json!({ "name": name })).await {
        let env = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
        let lines: Vec<&str> = env.lines().filter(|l| l.starts_with("BROADCAST") || l.starts_with("REVERB_") || l.starts_with("PUSHER_")).collect();
        let reverb = std::fs::read_to_string(root.join("composer.json")).unwrap_or_default().contains("laravel/reverb");
        panic!("installReverb: {}\n.env: {lines:?}\nchannels.php: {}, laravel/reverb in composer.json: {reverb}", e.message, root.join("routes").join("channels.php").exists());
    }
    eprintln!("reverb installed in {:.1}s", t.elapsed().as_secs_f32());
    assert!(root.join("vendor").join("laravel").join("reverb").is_dir());
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(env.contains("BROADCAST_CONNECTION=reverb") && env.contains("REVERB_APP_KEY="), "{env}");
    assert_eq!(site(&c.call("status", json!({})).await.unwrap())["hasReverb"], true);
    let env_before = std::fs::read_to_string(root.join(".env")).unwrap();
    let app_key = env_before.lines().find(|l| l.starts_with("REVERB_APP_KEY=")).map(str::to_string);

    let e = c.call("sites.setReverb", json!({ "name": name, "patch": { "enabled": true, "port": 9000 } })).await.unwrap_err();
    assert_eq!(e.message, "Reverb port must be an integer between 8080 and 8099");
    let port = (8080..=8099)
        .find(|p| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok() && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok() && std::net::TcpStream::connect(("127.0.0.1", *p)).is_err())
        .expect("a free port in 8080-8099");
    let sites = c.call("sites.setReverb", json!({ "name": name, "patch": { "enabled": true, "port": port } })).await.unwrap_or_else(|e| panic!("setReverb: {}", e.message));
    let me = sites.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();
    assert_eq!(me["reverb"], json!({ "enabled": true, "port": port }), "{me}");
    assert!(me["reverbEnvSuggestionText"].as_str().unwrap().contains(&format!("REVERB_SERVER_PORT=\"{port}\"")), "{me}");
    let state = || async { c.call("sites.reverbStatus", json!({ "name": name })).await.unwrap() };
    let until = Instant::now() + Duration::from_secs(30);
    while state().await["state"] != "running" {
        assert!(Instant::now() < until, "Reverb never ran: {}", state().await);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Reverb's HTTP API, straight from its port and through the web server's HTTPS vhost.
    let fetch = |url: &str, resolve: Option<String>| {
        let mut cmd = Command::new(curl[0]);
        cmd.args(&curl[1..]).args(["-sS", "--max-time", "15", "--cacert"]).arg(ca).args(["-w", " %{http_code}"]);
        if let Some(r) = resolve {
            cmd.args(["--resolve", &r]);
        }
        String::from_utf8_lossy(&cmd.arg(url).output().unwrap().stdout).to_string()
    };
    let path = "/apps/envkit-test/channels";
    let direct = fetch(&format!("http://127.0.0.1:{port}{path}"), None);
    assert!(!direct.ends_with(" 000"), "Reverb answers on its port: {direct}");
    let proxied = fetch(&format!("https://{host}:{https}{path}"), Some(format!("{host}:{https}:127.0.0.1")));
    assert_eq!(proxied, direct, "the web server passes Reverb's paths to it");
    let page = fetch(&format!("https://{host}:{https}/appointments"), Some(format!("{host}:{https}:127.0.0.1")));
    assert!(page.ends_with(" 404") && page != direct, "an app route that only starts with /app stays the app's: {page}");

    let keys = c.call("sites.applyReverbEnv", json!({ "name": name })).await.unwrap();
    assert!(keys.as_array().unwrap().contains(&json!("REVERB_SERVER_PORT")), "{keys}");
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(env.contains(&format!("REVERB_SERVER_PORT=\"{port}\"")) && env.contains(&format!("REVERB_HOST=\"{host}\"")), "{env}");
    assert_eq!(env.lines().find(|l| l.starts_with("REVERB_APP_KEY=")).map(str::to_string), app_key, "the app's secrets stay");

    let pid = state().await["pid"].clone();
    let st = c.call("sites.restartReverb", json!({ "name": name })).await.unwrap();
    assert_eq!(st["state"], "running", "{st}");
    assert_ne!(st["pid"], pid, "a new process");

    c.call("sites.setReverb", json!({ "name": name, "patch": { "enabled": false } })).await.unwrap();
    assert_eq!(state().await["state"], "stopped");
    let after = fetch(&format!("https://{host}:{https}{path}"), Some(format!("{host}:{https}:127.0.0.1")));
    assert!(after.ends_with(" 404") && after != direct, "off: the path is the app's again: {after}");
}

/// Laravel Octane on a Laravel site (Electron's setSiteOctane / installSiteOctane /
/// restartSiteOctane / stopSiteOctane, and the set_octane / restart_octane tools). Windows refuses
/// it (octane:start needs pcntl); elsewhere RoadRunner, which is what install picks without a
/// FrankenPHP of EnvKit's own.
pub async fn octane_round(c: &Client, root: &Path, name: &str, curl: &[&str], ca: &Path) {
    use serde_json::{json, Value};
    let site = |st: &Value| st["sites"].as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    let https = st["ports"]["https"].as_u64().unwrap() as u16;
    let host = format!("{name}.test");
    assert_eq!((site(&st)["hasOctane"].clone(), site(&st)["octaneServer"].clone()), (json!(false), Value::Null), "{}", site(&st));
    let state = || async { c.call("sites.octaneStatus", json!({ "name": name })).await.unwrap() };
    assert_eq!(state().await, json!({ "name": format!("octane:{name}"), "state": "stopped" }));
    for op in ["sites.restartOctane", "restart_octane"] {
        let e = c.call(op, json!({ "name": name })).await.unwrap_err();
        assert_eq!(e.message, "Octane is not enabled for this site", "{op}");
    }
    let refusal = if cfg!(windows) {
        "Laravel Octane can’t run on Windows: php artisan octane:start needs PHP’s pcntl extension, which PHP doesn’t provide on Windows. Turn Octane off for this site (it is then served through PHP as usual), or run the project under WSL."
    } else {
        "Laravel Octane is not installed in this project — install it first (composer require laravel/octane + php artisan octane:install)."
    };
    for op in ["sites.setOctane", "set_octane"] {
        let e = c.call(op, json!({ "name": name, "patch": { "enabled": true } })).await.unwrap_err();
        assert_eq!(e.message, refusal, "{op}");
    }
    assert_eq!(c.call("sites.stopOctane", json!({ "name": name })).await.unwrap()["state"], "stopped");
    if cfg!(windows) {
        assert!(site(&c.call("status", json!({})).await.unwrap())["octane"].is_null(), "nothing saved");
        return;
    }

    let t = Instant::now();
    // octane:install fetches RoadRunner through GitHub's API (`rr get-binary`, 60 requests an
    // hour per IP, shared by every session here) unless a compatible `rr` is already in the
    // project. The binary from an earlier run waits in the download cache; no token, on purpose.
    let rr_cache = std::env::var_os("ENVKIT_DOWNLOAD_CACHE").map(|d| PathBuf::from(d).join("roadrunner").join(std::env::consts::OS).join("rr"));
    if let Some(cached) = rr_cache.as_ref().filter(|p| p.is_file()) {
        std::fs::copy(cached, root.join("rr")).unwrap();
        eprintln!("roadrunner from the download cache");
    }
    if let Err(e) = c.call("sites.installOctane", json!({ "name": name })).await {
        // RoadRunner 3.5.1 has a .rpm beside its .tar.gz, and its own PHP installer takes that one.
        let rpm = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|f| {
            let n = f.file_name().to_string_lossy().into_owned();
            n.starts_with("roadrunner-") && n.ends_with(".rpm")
        });
        if cfg!(target_os = "linux") && rpm {
            skip("Octane: RoadRunner's installer downloaded a .rpm it can't open; put its rr binary in $ENVKIT_DOWNLOAD_CACHE/roadrunner/linux/rr");
            return;
        }
        panic!("installOctane: {}", e.message.replace('\n', " ⏎ "));
    }
    if let Some(cached) = rr_cache.as_ref().filter(|p| !p.is_file()) {
        if let Some(dir) = cached.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::copy(root.join("rr"), cached);
    }
    eprintln!("octane installed in {:.1}s", t.elapsed().as_secs_f32());
    assert!(root.join("vendor").join("laravel").join("octane").is_dir() && root.join("rr").is_file(), "Octane and the RoadRunner binary");
    let me = site(&c.call("status", json!({})).await.unwrap());
    assert_eq!((me["hasOctane"].clone(), me["octaneServer"].clone()), (json!(true), json!("roadrunner")), "{me}");
    let app = std::fs::read_to_string(root.join("bootstrap").join("app.php")).unwrap();
    assert!(app.contains("$middleware->trustProxies(at: ['127.0.0.1', '::1', '::ffff:127.0.0.1']);"), "loopback proxy trust: {app}");

    let e = c.call("sites.setOctane", json!({ "name": name, "patch": { "enabled": true, "port": 9000 } })).await.unwrap_err();
    assert_eq!(e.message, "Octane port must be an integer between 8000 and 8049");
    let port = (8000..=8049)
        .find(|p| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok() && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok() && std::net::TcpStream::connect(("127.0.0.1", *p)).is_err())
        .expect("a free port in 8000-8049");
    let me = c.call("set_octane", json!({ "name": name, "patch": { "enabled": true, "port": port, "workers": 2 } })).await.unwrap_or_else(|e| panic!("set_octane: {}", e.message));
    assert_eq!(me["octane"], json!({ "enabled": true, "port": port, "workers": 2 }), "{me}");
    let until = Instant::now() + Duration::from_secs(60);
    while state().await["state"] != "running" {
        assert!(Instant::now() < until, "Octane never ran: {}", state().await);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let fetch = |url: &str| {
        let mut cmd = Command::new(curl[0]);
        cmd.args(&curl[1..]).args(["-sS", "--max-time", "15", "--cacert"]).arg(ca).args(["-D", "-", "-w", "\n%{http_code}"]);
        cmd.args(["--resolve", &format!("{host}:{https}:127.0.0.1")]);
        String::from_utf8_lossy(&cmd.arg(url).output().unwrap().stdout).to_string()
    };
    let page = fetch(&format!("https://{host}:{https}/"));
    assert!(page.ends_with("\n200") && page.contains("Laravel"), "the app through Octane: {}", &page[..page.len().min(600)]);
    let robots = fetch(&format!("https://{host}:{https}/robots.txt"));
    assert!(robots.ends_with("\n200"), "static files off disk: {robots}");

    // Stopped, the vhost still proxies to Octane: a 502 shows the page came from it, not PHP.
    assert_eq!(c.call("sites.stopOctane", json!({ "name": name })).await.unwrap()["state"], "stopped");
    let down = fetch(&format!("https://{host}:{https}/"));
    assert!(down.ends_with("\n502"), "no Octane, no page: {}", &down[..down.len().min(600)]);
    assert!(fetch(&format!("https://{host}:{https}/robots.txt")).ends_with("\n200"), "static files still from disk");

    let st = c.call("sites.restartOctane", json!({ "name": name })).await.unwrap_or_else(|e| panic!("restartOctane: {}", e.message));
    assert_eq!(st["state"], "running", "{st}");
    let pid = st["pid"].clone();
    let me = c.call("restart_octane", json!({ "name": name })).await.unwrap();
    assert_eq!(me["octaneStatus"]["state"], "running", "{me}");
    assert_ne!(me["octaneStatus"]["pid"], pid, "a new process");
    assert!(fetch(&format!("https://{host}:{https}/")).ends_with("\n200"), "back up");

    let sites = c.call("sites.setOctane", json!({ "name": name, "patch": { "enabled": false } })).await.unwrap();
    let me = sites.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();
    assert_eq!(me["octane"], json!({ "enabled": false, "port": port, "workers": 2 }), "{me}");
    assert_eq!(state().await["state"], "stopped");
    let page = fetch(&format!("https://{host}:{https}/"));
    assert!(page.ends_with("\n200") && page.contains("Laravel"), "off: PHP serves the app again: {}", &page[..page.len().min(600)]);
}

/// Site terminals (Electron's openSiteTerminal / openSiteTinker / openDevServerTerminal /
/// runSiteScript and run_site_script). The daemon's opener runs each launcher headless with
/// `command -v php` (`where php` on Windows) on stdin for the shell it ends in, and keeps the
/// output in `<launcher>.out`.
pub async fn terminal_round(c: &Client, data: &Path, root: &Path, name: &str) {
    use serde_json::{json, Value};
    let launchers = data.join("launchers");
    let ext = if cfg!(windows) { "bat" } else { "command" };
    let output = |key: &str| {
        let f = launchers.join(format!("{key}-{name}.{ext}.out"));
        let _ = std::fs::remove_file(&f);
        f
    };
    let read = |f: PathBuf| async move {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(t) = std::fs::read_to_string(&f) {
                return t;
            }
            assert!(Instant::now() < until, "the terminal never ran: {}", f.display());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let st = c.call("status", json!({})).await.unwrap();
    let php_version = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").and_then(|s| s["version"].as_str()).map(str::to_string);

    // The site terminal: banner, then the shell it stays in finds the site's PHP first.
    let out = output("term");
    c.call("sites.terminal", json!({ "name": name })).await.unwrap_or_else(|e| panic!("terminal: {}", e.message));
    let text = read(out.clone()).await;
    let banner = format!("EnvKit: {name}.test - PHP ");
    assert!(text.contains(&banner), "banner: {text}");
    // The banner names the site's PHP as configured ("8.4"), status the installed build ("8.4.27").
    if let Some(v) = &php_version {
        let shown: String = text.split(&banner).nth(1).unwrap_or_default().chars().take_while(|ch| ch.is_ascii_digit() || *ch == '.').collect();
        let shown = shown.trim_end_matches('.');
        assert!(!shown.is_empty() && (v == shown || v.starts_with(&format!("{shown}."))), "the site's PHP version {v}: {text}");
    }
    let php_line = text.lines().find(|l| l.contains("php") && (l.contains(&*data.to_string_lossy()) || l.to_lowercase().contains(&data.to_string_lossy().to_lowercase()))).map(str::to_string);
    assert!(php_line.is_some(), "`php` in the terminal is EnvKit's: {text}");
    let script = std::fs::read_to_string(launchers.join(format!("term-{name}.{ext}"))).unwrap();
    assert!(script.contains("PHPRC") && script.contains("ENVKIT_SITE_PATH"), "the PHP pin is exported: {script}");

    // Tinker runs in the project with the site's PHP (stdin ends it).
    let out = output("tinker");
    c.call("sites.tinker", json!({ "name": name })).await.unwrap_or_else(|e| panic!("tinker: {}", e.message));
    let text = read(out.clone()).await;
    // The shell line on stdin reaches Tinker first, as PHP: its parse error shows Tinker ran.
    assert!(!text.contains("Could not open input file") && text.to_lowercase().contains("parse"), "tinker ran: {text}");

    // A package.json script, re-checked against package.json. Gone: Install says why.
    let pkg_path = root.join("package.json");
    std::fs::rename(&pkg_path, root.join("package.json.away")).unwrap();
    let e = c.call("sites.runScript", json!({ "name": name, "script": null })).await.unwrap_err();
    assert_eq!(e.message, format!("No package.json in {}: it was moved or deleted, or EnvKit can't read it.", root.display()));
    std::fs::rename(root.join("package.json.away"), &pkg_path).unwrap();
    let mut pkg: Value = serde_json::from_str(&std::fs::read_to_string(&pkg_path).unwrap()).unwrap();
    pkg["scripts"]["envkit-hello"] = json!("node -e \"console.log('hello from node ' + process.version)\"");
    pkg["scripts"]["bad;name"] = json!("echo no");
    std::fs::write(&pkg_path, serde_json::to_string_pretty(&pkg).unwrap()).unwrap();
    let e = c.call("sites.runScript", json!({ "name": name, "script": "nope" })).await.unwrap_err();
    assert_eq!(e.message, "No \"nope\" script in package.json.");
    let e = c.call("run_site_script", json!({ "name": name, "script": "bad;name" })).await.unwrap_err();
    assert_eq!(e.message, "The script name \"bad;name\" can't be run from EnvKit — run it in a terminal.");
    let out = output("script");
    let r = c.call("run_site_script", json!({ "name": name, "script": "envkit-hello" })).await.unwrap_or_else(|e| panic!("run_site_script: {}", e.message));
    assert!(r["command"].as_str().unwrap().ends_with("run envkit-hello"), "{r}");
    let text = read(out.clone()).await;
    assert!(text.contains("hello from node v"), "the script ran with Node: {text}");

    // The dev terminal: Laravel's `composer run dev` (composer.json has a dev script).
    let out = output("dev");
    c.call("sites.devTerminal", json!({ "name": name })).await.unwrap_or_else(|e| panic!("devTerminal: {}", e.message));
    let text = read(out.clone()).await;
    // On Windows the composer.json dev script's own commands run inline: Laravel's skeleton of
    // 2026-12 has `"dev": "@php artisan dev"`, older ones the concurrently line.
    assert!(text.contains("composer run dev") || text.contains("call php artisan dev") || text.contains("concurrently"), "{text}");

    let e = c.call("sites.terminal", json!({ "name": "no-such-site" })).await.unwrap_err();
    assert_eq!(e.message, "Site not found: no-such-site");
}

/// The Laravel Boost guideline (Electron's getBoostGuidelineStatus / addBoostGuideline and the
/// add_boost_guideline tool) on a project that requires laravel/boost.
pub async fn boost_round(c: &Client, root: &Path, name: &str) {
    use serde_json::json;
    let file = root.join(".ai").join("guidelines").join("envkit.md");
    let _ = std::fs::remove_file(root.join("boost.json"));
    let st = c.call("sites.boostGuidelineStatus", json!({ "name": name })).await.unwrap();
    assert_eq!((st["state"].clone(), st["boost"].clone(), st["boostConfig"].clone(), st["currentVersion"].clone()), (json!("missing"), json!(true), json!("missing"), json!(1)), "{st}");
    // No boost.json: the file is written, Boost's update refuses, the file stays.
    let r = c.call("add_boost_guideline", json!({ "name": name })).await.unwrap_or_else(|e| panic!("add_boost_guideline: {}", e.message));
    assert_eq!((r["file"].clone(), r["version"].clone(), r["update"]["ok"].clone(), r["update"]["command"].clone()), (json!("created"), json!(1), json!(false), json!("php artisan boost:update --no-interaction")), "{r}");
    assert!(r["update"]["output"].as_str().unwrap().contains("boost:install"), "Boost asks for boost:install first: {r}");
    assert!(std::fs::read_to_string(&file).unwrap().starts_with("<!-- envkit-guideline v1"), "the file stays");
    assert_eq!(c.call("sites.boostGuidelineStatus", json!({ "name": name })).await.unwrap()["state"], "current");
    assert_eq!(c.call("sites.addBoostGuideline", json!({ "name": name })).await.unwrap()["file"], "unchanged");
    // Someone else's envkit.md is never replaced unless asked.
    std::fs::write(&file, "my notes\n").unwrap();
    assert_eq!(c.call("sites.boostGuidelineStatus", json!({ "name": name })).await.unwrap()["state"], "foreign");
    let e = c.call("sites.addBoostGuideline", json!({ "name": name })).await.unwrap_err();
    assert_eq!(e.message, ".ai/guidelines/envkit.md already exists and was not written by EnvKit — pass overwrite to replace it.");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "my notes\n");
    let r = c.call("add_boost_guideline", json!({ "name": name, "overwrite": true })).await.unwrap();
    assert_eq!(r["file"], "updated", "{r}");
    let e = c.call("sites.boostGuidelineStatus", json!({ "name": "no-such-site" })).await.unwrap_err();
    assert_eq!(e.message, "Site not found: no-such-site");
}

/// Branch sites (createSiteWorktree) on the main MariaDB: a worktree in <root>/.worktrees/<slug>
/// served at <slug>.<site host> with the parent's database, a copy with its rows, or an empty
/// one; the refusals before git is touched; an existing branch database refused, then replaced
/// with a snapshot; deleting a branch site drops only its own database and unregisters the
/// worktree from git, while a sharing one drops nothing. Also through MCP.
pub async fn worktree_round(c: &Client, get: &dyn Fn(&str, &str) -> String, q: &dyn Fn(&str, &str) -> String) {
    use serde_json::json;
    let git = std::path::PathBuf::from(c.call("git.status", json!({})).await.unwrap()["gitExe"].as_str().unwrap());
    let sh = |dir: &Path, args: &[&str]| -> String {
        let out = std::process::Command::new(&git).arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let projects = std::path::PathBuf::from(c.call("settings.paths", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
    let root = projects.join("wtsite");
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("public").join("index.php"), "<?php echo 'branch:' . basename(dirname(__DIR__));\n").unwrap();
    std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
    let parent_env = "APP_NAME=wt\nAPP_URL=https://wtsite.test\nSESSION_DOMAIN=wtsite.test\nDB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_DATABASE=wt_main\n";
    std::fs::write(root.join(".env"), parent_env).unwrap();
    sh(&root, &["init", "-b", "main"]);
    sh(&root, &["config", "user.name", "EnvKit Test"]);
    sh(&root, &["config", "user.email", "test@envkit.test"]);
    sh(&root, &["config", "core.autocrlf", "false"]);
    sh(&root, &["add", "-A"]);
    sh(&root, &["commit", "-m", "first"]);
    c.call("db.create", json!({ "engine": "mariadb", "name": "wt_main" })).await.unwrap();
    q("wt_main", "CREATE TABLE t (v VARCHAR(20)); INSERT INTO t VALUES ('from-parent');");
    c.call("sites.add", json!({ "name": "wtsite", "root": root, "docRoot": "public" })).await.unwrap();
    let create = |branch: &'static str, mode: Option<&'static str>, replace: bool| async move {
        c.call("sites.createWorktree", json!({ "name": "wtsite", "branch": branch, "ownDatabase": mode, "replaceDatabase": replace })).await
    };
    let dbs = || async { serde_json::from_value::<Vec<String>>(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap()).unwrap() };

    // Refusals, all before git is touched.
    assert_eq!(create("x", Some("copy"), false).await.unwrap_err().message, "Unknown database option \"copy\" — use shared, clone or empty.");
    assert_eq!(create("a..b", None, false).await.unwrap_err().message, "\"a..b\" is not a valid branch name.");
    assert_eq!(create("///", None, false).await.unwrap_err().message, "Can't make a site name from branch \"///\"");
    assert!(c.call("sites.createWorktree", json!({ "name": "nope", "branch": "x" })).await.unwrap_err().message.contains("nope"));
    assert!(!root.join(".worktrees").exists());

    // Shared: a new branch from HEAD, served on its own subdomain with the parent's database.
    let r = create("feature/Login", None, false).await.unwrap_or_else(|e| panic!("shared: {}", e.message));
    assert_eq!((r["site"].clone(), r["hostname"].clone(), r.get("ownDatabase").cloned()), (json!("wtsite-feature-login"), json!("feature-login.wtsite.test"), None), "{r}");
    let dir = root.join(".worktrees").join("feature-login");
    assert_eq!(sh(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "feature/Login");
    let env = std::fs::read_to_string(dir.join(".env")).unwrap();
    assert!(env.contains(&format!("APP_URL={}\n", https_url(c, "feature-login.wtsite.test").await)) && env.contains("SESSION_DOMAIN=\n") && env.contains("DB_DATABASE=wt_main\n"), "{env}");
    assert!(!env.contains("REDIS_PREFIX"), "only a Laravel project's .env gets one (site_ops_e2e has that): {env}");
    assert_eq!(std::fs::read_to_string(root.join(".env")).unwrap(), parent_env, "the parent's .env is never changed");
    assert!(std::fs::read_to_string(root.join(".git").join("info").join("exclude")).unwrap().contains("/.worktrees/"));
    assert!(sh(&root, &["status", "--porcelain"]).is_empty(), "the worktree folder doesn't show in the parent repo");
    let wt = c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == "wtsite-feature-login").cloned().unwrap();
    assert_eq!((wt["docRoot"].clone(), wt["domain"].clone()), (json!("public"), json!("feature-login.wtsite.test")), "{wt}");
    assert_eq!(get("feature-login.wtsite.test", "/"), "branch:feature-login");
    assert_eq!(get("wtsite.test", "/"), "branch:wtsite");
    let plan = c.call("sites.deletePlan", json!({ "name": "wtsite-feature-login" })).await.unwrap();
    assert_eq!((plan["databases"].clone(), plan["sharesParentDatabase"].clone()), (json!([]), json!(true)), "{plan}");
    assert_eq!(create("feature/Login", None, false).await.unwrap_err().message, "A site named \"wtsite-feature-login\" already exists.");

    // Clone: <parent>_<slug> on the same server, with the parent's rows.
    let r = create("clone-me", Some("clone"), false).await.unwrap_or_else(|e| panic!("clone: {}", e.message));
    assert_eq!(r["ownDatabase"], json!({ "engine": "mysql", "port": c.call("status", json!({})).await.unwrap()["ports"]["mysql"], "name": "wt_main_clone_me" }), "{r}");
    assert_eq!(q("wt_main_clone_me", "SELECT v FROM t").trim(), "from-parent");
    assert!(std::fs::read_to_string(root.join(".worktrees").join("clone-me").join(".env")).unwrap().contains("DB_DATABASE=wt_main_clone_me\n"));
    assert_eq!(std::fs::read_to_string(root.join(".env")).unwrap(), parent_env);
    let plan = c.call("sites.deletePlan", json!({ "name": "wtsite-clone-me" })).await.unwrap();
    assert_eq!(plan["databases"], json!([{ "engine": "mysql", "name": "wt_main_clone_me" }]), "{plan}");

    // An existing branch database is refused (nothing made), then replaced after a snapshot.
    c.call("db.create", json!({ "engine": "mariadb", "name": "wt_main_taken" })).await.unwrap();
    q("wt_main_taken", "CREATE TABLE old (v INT);");
    let e = create("taken", Some("empty"), false).await.unwrap_err().message;
    assert_eq!(e, "A database named \"wt_main_taken\" already exists on that server. Drop it, or replace it (EnvKit snapshots it first).");
    assert!(!root.join(".worktrees").join("taken").exists());
    let r = c.call("create_worktree_site", json!({ "name": "wtsite", "branch": "taken", "own_database": "empty", "replace_database": true })).await.unwrap_or_else(|e| panic!("mcp empty: {}", e.message));
    assert!(r["replacedSnapshot"].is_string(), "{r}");
    assert_eq!(q("wt_main_taken", "SHOW TABLES").trim(), "", "a new, empty database");
    let snaps = c.call("db.snapshots", json!({ "engine": "mariadb", "name": "wt_main_taken" })).await.unwrap();
    assert!(snaps.to_string().contains(r["replacedSnapshot"].as_str().unwrap()), "{snaps}");
    // Copied and dropped in one step, as every other drop does: nothing gets in between.
    let kept = snaps.as_array().into_iter().flatten().chain(snaps["snapshots"].as_array().into_iter().flatten()).find(|s| s["id"] == r["replacedSnapshot"]);
    assert_eq!(kept.map(|s| s["origin"].clone()), Some(json!("before-drop")), "{snaps}");

    // Delete: only the branch's own database goes, and git forgets the worktree.
    let r = c.call("sites.delete", json!({ "name": "wtsite-clone-me", "deleteFiles": true, "dropDatabases": true })).await.unwrap();
    assert_eq!((&r["droppedDatabases"][0]["name"], r["errors"].clone()), (&json!("wt_main_clone_me"), json!([])), "{r}");
    assert!(!root.join(".worktrees").join("clone-me").exists());
    assert!(!sh(&root, &["worktree", "list"]).contains("clone-me"));
    assert!(sh(&root, &["branch", "--list", "clone-me"]).contains("clone-me"), "the branch is kept");
    let r = c.call("remove_site", json!({ "name": "wtsite-feature-login", "delete_files": true, "drop_databases": true })).await.unwrap();
    assert_eq!(r["droppedDatabases"], json!([]), "{r}");
    let list = dbs().await;
    assert!(list.contains(&"wt_main".to_string()) && !list.contains(&"wt_main_clone_me".to_string()), "{list:?}");
    // The branch can be served again once its site is gone.
    let r = create("feature/Login", None, false).await.unwrap_or_else(|e| panic!("again: {}", e.message));
    assert_eq!(r["site"], "wtsite-feature-login");

    for s in ["wtsite-feature-login", "wtsite-taken"] {
        c.call("sites.delete", json!({ "name": s, "deleteFiles": true, "dropDatabases": true })).await.unwrap();
    }
    c.call("sites.remove", json!({ "name": "wtsite" })).await.unwrap();
    for db in ["wt_main", "wt_main_taken"] {
        let _ = c.call("db.drop", json!({ "engine": "mariadb", "name": db })).await;
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Settings → Services on/off: Start all skips a service that is off and,
/// with every installed one off, fails naming them; its own Start still runs it; Stop all
/// stops it anyway. Stored as `[services.<key>] enabled` in config.toml. Expects nginx
/// installed and running.
pub async fn services_off_round(c: &Client, data: &Path) {
    use serde_json::{json, Value};
    const KEYS: &[&str] = &["nginx", "apache", "caddy", "frankenphp", "php", "mysql", "postgres", "redis", "memcached", "mailpit", "mongodb", "meilisearch", "minio", "mercure", "valkey", "typesense", "rustfs"];
    let all = |on: bool| json!({ "services": KEYS.iter().map(|k| (k.to_string(), json!({ "enabled": on }))).collect::<serde_json::Map<String, Value>>() });
    let nginx = || async { c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").cloned().unwrap() };

    c.call("settings.save", json!({ "patch": { "services": { "nginx": { "enabled": false }, "bogus": { "enabled": false } } } })).await.unwrap();
    assert_eq!(c.call("status", json!({})).await.unwrap()["servicesOff"], json!(["nginx"]));
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.contains("[services.nginx]") && toml.contains("enabled = false") && !toml.contains("bogus"), "{toml}");
    c.call("services.stopAll", json!({})).await.unwrap();
    match c.call("services.startAll", json!({})).await {
        Ok(started) => assert!(!started.as_array().unwrap().iter().any(|s| s["id"] == "nginx"), "{started}"),
        Err(e) => assert!(e.message.starts_with("Nothing to start: ") && e.message.contains("Nginx"), "{}", e.message),
    }
    assert_eq!(nginx().await["state"], "stopped");
    // Its own row still starts it, and Stop all stops it though it is off.
    assert_eq!(c.call("services.start", json!({ "id": "nginx" })).await.unwrap()["state"], "running");
    let stopped = c.call("services.stopAll", json!({})).await.unwrap();
    assert!(stopped.as_array().unwrap().iter().all(|s| s["state"] != "running"), "{stopped}");

    // Every installed service off: Start all (and MCP start_all) says why instead of nothing.
    c.call("settings.save", json!({ "patch": all(false) })).await.unwrap();
    let e = c.call("services.startAll", json!({})).await.unwrap_err().message;
    assert!(e.starts_with("Nothing to start: ") && e.contains("Nginx") && e.ends_with(" turned off in Settings → Services. Turn them back on there, or start one from its own row."), "{e}");
    assert_eq!(c.call("start_all", json!({})).await.unwrap_err().message, e);
    assert_eq!(nginx().await["state"], "stopped");

    c.call("settings.save", json!({ "patch": all(true) })).await.unwrap();
    assert_eq!(c.call("status", json!({})).await.unwrap()["servicesOff"], json!([]));
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("enabled = true"));
    let started = c.call("services.startAll", json!({})).await.unwrap();
    assert!(started.as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "{started}");
}

/// node.nvmStatus / MCP nvm_status: nvm-windows read from disk under the
/// daemon's NVM_HOME / NVM_SYMLINK (spawn_env points them into the test home). Not installed
/// without nvm.exe; then the versions under settings.txt `root:`, newest first, only folders
/// with a node.exe; the active one from the junction (a symlink off Windows).
pub async fn nvm_round(c: &Client, home: &Path) {
    use serde_json::json;
    let (nvm, store, link) = (home.join("nvm-home"), home.join("nvm-store"), home.join("nvm-link"));
    let s = c.call("node.nvmStatus", json!({})).await.unwrap();
    assert_eq!((s["installed"].clone(), s["installedVersions"].clone()), (json!(false), json!([])), "{s}");
    std::fs::create_dir_all(&nvm).unwrap();
    std::fs::write(nvm.join("nvm.exe"), "").unwrap();
    for (dir, node) in [("v20.11.0", true), ("v18.20.4", true), ("v22.0.0", false)] {
        std::fs::create_dir_all(store.join(dir)).unwrap();
        if node {
            std::fs::write(store.join(dir).join("node.exe"), "").unwrap();
        }
    }
    std::fs::write(nvm.join("settings.txt"), format!("root: {}\r\narch: 64\r\n", store.display())).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(store.join("v20.11.0"), &link).unwrap();
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(store.join("v20.11.0")).output().unwrap();
        assert!(out.status.success(), "mklink /J: {}", String::from_utf8_lossy(&out.stderr));
    }
    let s = c.call("nvm_status", json!({})).await.unwrap();
    assert_eq!((s["installed"].clone(), s["version"].clone(), s["current"].clone()), (json!(true), serde_json::Value::Null, json!("20.11.0")), "{s}");
    assert_eq!((s["installedVersions"].clone(), s["root"].clone(), s["home"].clone()), (json!(["20.11.0", "18.20.4"]), json!(store), json!(nvm)), "{s}");
    let _ = std::fs::remove_dir_all(&nvm);
}

/// A folder copied with its contents (symlinks kept as links on unix).
pub fn copy_tree(from: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let ok = Command::new("/bin/cp").arg("-R").arg(from).arg(to).status().unwrap().success();
        assert!(ok, "cp -R {} {}", from.display(), to.display());
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let dest = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy_tree(&e.path(), &dest);
            } else {
                std::fs::copy(e.path(), &dest).unwrap();
            }
        }
    }
}

/// Services → PHP → "Update to PHP <patch>" (#153), on the macOS/Windows mirror PHP. The mirror
/// offers one patch per branch, so the "older patch" is a copy of the 8.3 patch in a `8.3.30` folder.
/// The site pinned to it, a line in its php.ini that names its folder and an extension file
/// the user added must all reach the new patch; the default stays where it was and the old
/// version stays installed. Updating again onto the installed target carries nothing.
pub async fn php_patch_round(c: &Client, data: &Path, site: &str, get: &dyn Fn(&str, &str) -> String) {
    use serde_json::{json, Value};
    let host = format!("{site}.test");
    let (older, fake) = (second_php(), "8.3.30");
    let default = c.call("default_php", json!({})).await.unwrap().as_str().unwrap().to_string();
    let err = |e: envkitd::client::RpcError| e.message;
    assert!(err(c.call("services.updatePhpPatch", json!({ "from": older, "to": default })).await.unwrap_err()).contains(&format!("PHP {default} is not on the 8.3 branch of PHP {older}")));
    assert!(err(c.call("services.updatePhpPatch", json!({ "from": older, "to": "8.3.2x" })).await.unwrap_err()).contains("Not a PHP release version: 8.3.2x"));
    assert!(err(c.call("services.updatePhpPatch", json!({ "from": "8.3.20", "to": older })).await.unwrap_err()).contains("PHP 8.3.20 is not installed"));

    let php_dir = data.join("services").join("php");
    // Services → PHP → Update to a version of another line installs it beside the default, which
    // stays. The active version again changes nothing (the same PHP keeps running).
    c.call("services.update", json!({ "id": "php", "version": older })).await.unwrap();
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), default.as_str(), "another line leaves the default alone");
    c.call("php.setDefault", json!({ "version": older })).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "php" && s["version"] == older && s["state"] == "running"), "{st}");
    let pid = |st: &Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").map(|s| s["pid"].clone()).unwrap();
    let again = c.call("services.update", json!({ "id": "php", "version": older })).await.unwrap();
    assert_eq!(pid(&again), pid(&st), "no restart for the version already active");
    assert!(err(c.call("services.update", json!({ "id": "php", "version": "5.6.40" })).await.unwrap_err()).contains("not offered"));
    c.call("php.setDefault", json!({ "version": default })).await.unwrap();
    copy_tree(&php_dir.join(older), &php_dir.join(fake));
    c.call("services.uninstall", json!({ "id": "php", "version": older })).await.unwrap();
    let pinned = c.call("sites.setPhp", json!({ "name": site, "version": fake })).await.unwrap();
    let body = |v: &str| {
        let want = format!("hello from php {v} ");
        let mut b = get(&host, "/");
        for _ in 0..10 {
            if b.starts_with(&want) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            b = get(&host, "/");
        }
        b
    };
    // Every page check reports the PHP units, the version's log and php.ini when it fails.
    let expect = |v: &str, unit_ver: &str, what: &str| {
        let b = body(v);
        if !b.starts_with(&format!("hello from php {v} ")) {
            let tail = |p: PathBuf| {
                let t = std::fs::read_to_string(&p).unwrap_or_else(|e| format!("({}: {e})", p.display()));
                t.chars().rev().take(2500).collect::<Vec<_>>().into_iter().rev().collect::<String>()
            };
            let rt = tokio::runtime::Handle::current();
            let st = tokio::task::block_in_place(|| rt.block_on(c.call("status", json!({})))).unwrap();
            let units: Vec<String> = st["services"].as_array().unwrap().iter().filter(|s| s["id"].as_str().is_some_and(|i| i.starts_with("php"))).map(|s| s.to_string()).collect();
            let ini = tail(data.join("conf").join(format!("php-{unit_ver}")).join("php.ini"));
            let ini: Vec<&str> = ini.lines().filter(|l| { let l = l.trim(); !l.is_empty() && !l.starts_with(';') || l.contains("envkit-patch") }).collect();
            panic!("{what}: want {v}, got {b}\nunits: {units:?}\nlog php-{unit_ver}: {}\nphp.ini (active lines): {ini:?}", tail(data.join("logs").join(format!("php-{unit_ver}.log"))));
        }
    };
    let _ = &pinned;
    expect(older, fake, "pinned to the copied older patch (the binary still reports the copied version)");

    let fake_root = php_dir.join(fake);
    let old_ini = data.join("conf").join(format!("php-{fake}")).join("php.ini");
    let ext = if cfg!(windows) { "php_envkitpatch.dll" } else { "envkitpatch.so" };
    // The macOS archive installs one folder deeper (`php-8.3.37-darwin-arm64/ext`, next to an
    // AppleDouble `._` entry); Windows' is flat.
    let ext_dir = |root: &Path| -> PathBuf {
        if root.join("ext").is_dir() {
            return root.join("ext");
        }
        std::fs::read_dir(root).unwrap().flatten().map(|e| e.path().join("ext")).find(|p| p.is_dir()).unwrap_or_else(|| panic!("no ext folder in {}", root.display()))
    };
    let fake_ext = ext_dir(&fake_root);
    let mut text = std::fs::read_to_string(&old_ini).unwrap();
    text.push_str(&format!("\n; envkit-patch-marker {}\n", fake_ext.display()));
    std::fs::write(&old_ini, text).unwrap();
    std::fs::write(fake_ext.join(ext), "not a real extension").unwrap();

    let mut r = c.call("services.updatePhpPatch", json!({ "from": fake, "to": older })).await.unwrap();
    // The install's own lines come back as `progress` (also sent live); this check is about the move.
    assert!(r.as_object_mut().unwrap().remove("progress").is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty())), "{r}");
    assert_eq!(r, json!({ "to": older, "sitesMoved": 1, "carried": { "ini": true, "extensions": [ext] } }));
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), json!(default), "the default stays where it was");
    assert!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().any(|s| s["name"] == site && s["php"] == older));
    expect(older, older, "after the update");
    let new_root = php_dir.join(older);
    let new_ini = std::fs::read_to_string(data.join("conf").join(format!("php-{older}")).join("php.ini")).unwrap();
    assert!(new_ini.contains(&format!("; envkit-patch-marker {}", ext_dir(&new_root).display())), "{new_ini}");
    assert!(!new_ini.contains(&fake_root.to_string_lossy().to_string()), "{new_ini}");
    assert!(ext_dir(&new_root).join(ext).is_file());
    let versions = c.call("php.versions", json!({})).await.unwrap();
    assert!(versions.as_array().unwrap().iter().any(|v| v["version"] == fake), "the old version stays for a rollback: {versions}");

    let mut again = c.call("services.updatePhpPatch", json!({ "from": fake, "to": older })).await.unwrap();
    assert!(again.as_object_mut().unwrap().remove("progress").is_some_and(|p| p.as_array().is_some_and(|a| !a.is_empty())), "{again}");
    assert_eq!(again, json!({ "to": older, "sitesMoved": 0, "carried": { "ini": false, "extensions": [] } }));

    c.call("sites.setPhp", json!({ "name": site, "version": Value::Null })).await.unwrap();
    for v in [older, fake] {
        c.call("services.uninstall", json!({ "id": "php", "version": v })).await.unwrap();
    }
    let b = body(&default);
    assert!(b.starts_with(&format!("hello from php {default} ")), "{b}");
}

/// Services page badges and Python status agree with the system's own `python --version`.
pub async fn python_badges_round(c: &Client) {
    use serde_json::{json, Value};
    let py = c.call("python.status", json!({})).await.unwrap();
    let badges = c.call("services.badges", json!({})).await.unwrap();
    assert_eq!(badges["python"], py, "{badges}");
    if cfg!(windows) {
        assert!(badges["nvm"].is_object(), "{badges}");
    } else {
        assert_eq!(badges["nvm"], Value::Null, "{badges}");
    }
    if py["installed"] == true {
        assert_eq!(py["source"], "system");
        let exe = PathBuf::from(py["exe"].as_str().unwrap());
        assert!(exe.is_file() && !exe.to_string_lossy().to_lowercase().contains("windowsapps"), "{py}");
        let out = Command::new(&exe).arg("--version").output().unwrap();
        let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).trim().to_string();
        assert_eq!(text.strip_prefix("Python ").unwrap_or(&text), py["version"].as_str().unwrap(), "{py}");
    } else {
        assert_eq!(py, json!({ "installed": false, "exe": null, "version": null, "source": null }));
    }
}

/// On-demand Xdebug through the real nginx and PHP (macOS: the mirror PHP ships xdebug.so;
/// Windows: fetched through PECL). Plain requests stay on the fast PHP without Xdebug; the
/// XDEBUG_SESSION cookie and both query triggers reach the twin, which has it; turning the
/// setting off routes everything back and stops the twin.
pub async fn xdebug_round(c: &Client, data: &Path, site_dir: &Path, curl: &[&str], ca: &Path, https: u16) {
    use serde_json::json;
    std::fs::write(site_dir.join("xd.php"), "<?php echo extension_loaded('xdebug') ? 'x' : '-';").unwrap();
    let get = |extra: &[&str], path: &str| {
        let mut cv = curl.to_vec();
        cv.extend_from_slice(extra);
        get_body(&cv, ca, "hello.test", https, path).trim().to_string()
    };
    let cookie = ["-b", "XDEBUG_SESSION=PHPSTORM"];
    let st = c.call("xdebug.status", json!({})).await.unwrap();
    assert!(!st["phpVersion"].as_str().unwrap_or("").is_empty(), "{st}");
    assert_eq!(st["canInstall"], cfg!(windows), "{st}");
    // Windows fetches it; macOS's PHP already has it, so this returns the status unchanged.
    let st = c.call("xdebug.install", json!({})).await.unwrap_or_else(|e| panic!("xdebug.install: {}", e.message));
    assert_eq!(st["available"], true, "{st}");
    assert_eq!(get(&[], "/xd.php"), "-", "Xdebug stays off in php.ini");
    assert_eq!(get(&cookie, "/xd.php"), "-", "no routing while on-demand Xdebug is off");

    c.call("settings.save", json!({ "patch": { "general": { "xdebug": true } } })).await.unwrap();
    let until = Instant::now() + Duration::from_secs(40);
    let mut got = String::new();
    while Instant::now() < until {
        got = get(&cookie, "/xd.php");
        if got == "x" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    if got != "x" {
        let conf = std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap_or_default();
        let routed = conf.lines().filter(|l| l.contains("XDEBUG") || l.contains("fastcgi_pass")).collect::<Vec<_>>().join("\n");
        let log = |n: &str| std::fs::read_to_string(data.join("logs").join(n)).unwrap_or_else(|e| format!("({e})"));
        let st = c.call("xdebug.status", json!({})).await.unwrap();
        let cfg = std::fs::read_to_string(data.join("config.toml")).unwrap_or_default();
        panic!("the cookie never reached the Xdebug twin ({got}); status {st}\nnginx:\n{routed}\ntwin log:\n{}\nconfig general:\n{}", log("php-xdebug.log"), cfg.lines().skip_while(|l| !l.starts_with("[general]")).take(12).collect::<Vec<_>>().join("\n"));
    }
    assert_eq!(get(&[], "/xd.php?XDEBUG_TRIGGER=1"), "x");
    assert_eq!(get(&[], "/xd.php?XDEBUG_SESSION_START=1"), "x");
    assert_eq!(get(&[], "/xd.php"), "-", "plain requests stay on the fast PHP");

    c.call("settings.save", json!({ "patch": { "general": { "xdebug": null } } })).await.unwrap();
    assert_eq!(get(&cookie, "/xd.php"), "-", "routing gone with the setting");
    let _ = std::fs::remove_file(site_dir.join("xd.php"));
}

// ---- renderer batch 3, group B (debug, dumps, logs follow, backups, Mailpit notify) ----

/// A recording ENVKIT_EDITOR_OPENER: each launch writes `<kind>|<path>` to the returned file.
pub fn recording_opener(home: &Path) -> (PathBuf, PathBuf) {
    std::fs::create_dir_all(home).unwrap();
    let record = home.join("opener-record.txt");
    let opener = home.join(if cfg!(windows) { "opener-record.cmd" } else { "opener-record.sh" });
    if cfg!(windows) {
        std::fs::write(&opener, format!("@echo %~1^|%~2 > \"{}\"\r\n", record.display())).unwrap();
    } else {
        std::fs::write(&opener, format!("#!/bin/sh\necho \"$1|$2\" > '{}'\n", record.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    (opener, record)
}

/// The opener's `<kind>|<path>` line once written (removed, so the next launch is seen).
pub async fn opened(record: &Path) -> String {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(t) = std::fs::read_to_string(record) {
            if !t.trim().is_empty() {
                let _ = std::fs::remove_file(record);
                return t.trim().to_string();
            }
        }
        assert!(Instant::now() < until, "{} never written", record.display());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A second connection that receives the daemon's pushed events.
pub async fn event_stream(data: &Path) -> (Client, tokio::sync::mpsc::Receiver<serde_json::Value>) {
    let (tx, rx) = tokio::sync::mpsc::channel(4096);
    let c = Client::connect(&envkit_core::DataDir::new(data).socket(), Some(tx)).await.unwrap();
    c.subscribe().await.unwrap();
    (c, rx)
}

/// The next pushed event of `kind` that `want` accepts (others are skipped); panics after `secs`.
pub async fn next_event(rx: &mut tokio::sync::mpsc::Receiver<serde_json::Value>, kind: &str, secs: u64, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let ev = tokio::time::timeout(left, rx.recv()).await.unwrap_or_else(|_| panic!("no {kind} event in {secs} s")).expect("event stream closed");
        if ev["type"] == kind && want(&ev["data"]) {
            return ev["data"].clone();
        }
    }
}

/// A raw HTTP request to the debug-ingest server: (status code, JSON body).
pub fn debug_ingest(port: u16, token: Option<&str>, body: &str) -> (u16, serde_json::Value) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let auth = token.map(|t| format!("X-EnvKit-Token: {t}\r\n")).unwrap_or_default();
    write!(s, "POST /ingest HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let json = out.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(serde_json::Value::Null);
    (code, json)
}

/// A small in-memory MongoDB that answers OP_MSG on 127.0.0.1 (top-level equality filters,
/// skip/limit, _id uniqueness): what the MongoDB browser round needs where no MongoDB build is
/// mirrored (Linux). Dropping it closes the listener, so the browser then sees `stopped`.
pub struct FakeMongo {
    pub port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for FakeMongo {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Wake the accept loop so it sees the flag and drops the listener.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

pub fn fake_mongo() -> FakeMongo {
    use bson::{doc, Bson, Document};
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::{atomic::Ordering, Arc, Mutex};
    type Store = BTreeMap<String, BTreeMap<String, Vec<Document>>>;
    fn frame(req: i32, d: &Document) -> Vec<u8> {
        let mut body = vec![];
        d.to_writer(&mut body).unwrap();
        let len = (21 + body.len()) as i32;
        let mut out = vec![];
        for n in [len, 1, req, 2013] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0, 0, 0, 0]);
        out.extend_from_slice(&body);
        out
    }
    fn matches(d: &Document, f: &Document) -> bool {
        f.iter().all(|(k, v)| d.get(k) == Some(v))
    }
    fn cursor(ns: String, docs: Vec<Document>) -> Document {
        doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": ns, "firstBatch": docs } }
    }
    fn answer(store: &Mutex<Store>, c: &Document) -> Document {
        let mut st = store.lock().unwrap();
        let db = c.get_str("$db").unwrap_or_default().to_string();
        let name = c.keys().next().cloned().unwrap_or_default();
        let coll = c.get_str(&name).unwrap_or_default().to_string();
        let int = |k: &str| match c.get(k) {
            Some(Bson::Int32(i)) => i64::from(*i),
            Some(Bson::Int64(i)) => *i,
            _ => 0,
        };
        let rows = |st: &Store| st.get(&db).and_then(|m| m.get(&coll)).cloned().unwrap_or_default();
        match name.as_str() {
            "listDatabases" => {
                let mut names: Vec<Bson> = ["admin", "config", "local"].iter().map(|n| Bson::Document(doc! { "name": *n })).collect();
                names.extend(st.keys().map(|n| Bson::Document(doc! { "name": n })));
                doc! { "ok": 1.0, "databases": names }
            }
            "listCollections" => cursor(format!("{db}.$cmd.listCollections"), st.get(&db).map(|m| m.keys().map(|n| doc! { "name": n, "type": "collection" }).collect()).unwrap_or_default()),
            "find" => {
                let f = c.get_document("filter").cloned().unwrap_or_default();
                let docs = rows(&st).into_iter().filter(|d| matches(d, &f)).skip(int("skip") as usize).take(int("limit").max(1) as usize).collect();
                cursor(format!("{db}.{coll}"), docs)
            }
            "count" => doc! { "ok": 1.0, "n": rows(&st).len() as i32 },
            "aggregate" => {
                let p = c.get_array("pipeline").unwrap()[0].as_document().unwrap().get_document("$match").unwrap().clone();
                let n = rows(&st).iter().filter(|d| matches(d, &p)).count() as i32;
                cursor(format!("{db}.{coll}"), if n == 0 { vec![] } else { vec![doc! { "_id": 1, "n": n }] })
            }
            "insert" => {
                let list = st.entry(db.clone()).or_default().entry(coll.clone()).or_default();
                for d in c.get_array("documents").unwrap().iter().filter_map(Bson::as_document) {
                    if list.iter().any(|x| x.get("_id") == d.get("_id")) {
                        return doc! { "ok": 1.0, "n": 0, "writeErrors": [{ "index": 0, "code": 11000, "errmsg": format!("E11000 duplicate key error collection: {db}.{coll} index: _id_") }] };
                    }
                    list.push(d.clone());
                }
                doc! { "ok": 1.0, "n": 1 }
            }
            "update" => {
                let u = c.get_array("updates").unwrap()[0].as_document().unwrap().clone();
                let (q, new) = (u.get_document("q").unwrap().clone(), u.get_document("u").unwrap().clone());
                let list = st.entry(db).or_default().entry(coll).or_default();
                let Some(d) = list.iter_mut().find(|d| matches(d, &q)) else { return doc! { "ok": 1.0, "n": 0, "nModified": 0 } };
                if new.keys().any(|k| k.starts_with('$')) {
                    for (k, v) in new.get_document("$set").cloned().unwrap_or_default() {
                        d.insert(k, v);
                    }
                    for k in new.get_document("$unset").cloned().unwrap_or_default().keys() {
                        d.remove(k);
                    }
                    return doc! { "ok": 1.0, "n": 1, "nModified": 1 };
                }
                let mut with_id = doc! { "_id": d.get("_id").cloned().unwrap_or(Bson::Null) };
                for (k, v) in new {
                    with_id.insert(k, v);
                }
                *d = with_id;
                doc! { "ok": 1.0, "n": 1, "nModified": 1 }
            }
            "delete" => {
                let q = c.get_array("deletes").unwrap()[0].as_document().unwrap().get_document("q").unwrap().clone();
                let list = st.entry(db).or_default().entry(coll).or_default();
                let found = list.iter().position(|d| matches(d, &q));
                if let Some(i) = found {
                    list.remove(i);
                }
                doc! { "ok": 1.0, "n": i32::from(found.is_some()) }
            }
            _ => doc! { "ok": 0.0, "errmsg": format!("no such command: '{name}'"), "code": 59 },
        }
    }
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (flag, store) = (stop.clone(), Arc::new(Mutex::new(Store::new())));
    std::thread::spawn(move || {
        for s in l.incoming() {
            if flag.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut s) = s else { continue };
            let (store, flag) = (store.clone(), flag.clone());
            std::thread::spawn(move || loop {
                let mut head = [0u8; 4];
                if flag.load(Ordering::SeqCst) || s.read_exact(&mut head).is_err() {
                    return;
                }
                let mut msg = vec![0u8; i32::from_le_bytes(head) as usize];
                msg[..4].copy_from_slice(&head);
                if s.read_exact(&mut msg[4..]).is_err() {
                    return;
                }
                let req = i32::from_le_bytes(msg[4..8].try_into().unwrap());
                let cmd = Document::from_reader(&msg[21..]).unwrap();
                let _ = s.write_all(&frame(req, &answer(&store, &cmd)));
            });
        }
    });
    FakeMongo { port, stop }
}

/// One memcached text-protocol exchange: `cmd` (CRLF added) and the reply up to `end` (a line).
pub fn memcached_cmd(port: u16, cmd: &str, end: &str) -> String {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(format!("{cmd}\r\n").as_bytes()).unwrap();
    let mut out = String::new();
    let mut buf = [0u8; 4096];
    while !out.split("\r\n").any(|l| l == end) {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0, "memcached closed: {out:?}");
        out.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    out
}

/// A memcached stand-in for the text protocol (stats with a fixed version and the item count,
/// set/get, flush_all), where no memcached build is mirrored (Linux).
pub fn fake_memcached() -> u16 {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let items: Arc<Mutex<std::collections::BTreeMap<String, String>>> = Arc::default();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let items = items.clone();
            std::thread::spawn(move || {
                let mut w = s.try_clone().unwrap();
                let mut r = BufReader::new(s);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let parts: Vec<String> = line.split_whitespace().map(str::to_string).collect();
                    let reply = match parts.first().map(String::as_str) {
                        Some("stats") => format!("STAT pid 1\r\nSTAT uptime 5\r\nSTAT version 1.6.0-fake\r\nSTAT curr_items {}\r\nSTAT limit_maxbytes 67108864\r\nSTAT get_hits 1\r\nSTAT get_misses 3\r\nEND\r\n", items.lock().unwrap().len()),
                        Some("flush_all") => {
                            items.lock().unwrap().clear();
                            "OK\r\n".into()
                        }
                        Some("set") if parts.len() >= 5 => {
                            let mut value = String::new();
                            r.read_line(&mut value).unwrap();
                            items.lock().unwrap().insert(parts[1].clone(), value.trim_end().to_string());
                            "STORED\r\n".into()
                        }
                        Some("get") if parts.len() >= 2 => match items.lock().unwrap().get(&parts[1]) {
                            Some(v) => format!("VALUE {} 0 {}\r\n{v}\r\nEND\r\n", parts[1], v.len()),
                            None => "END\r\n".into(),
                        },
                        _ => "ERROR\r\n".into(),
                    };
                    if w.write_all(reply.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// Memcached's panel against a running server on `port`: an item counts in stats, flush drops
/// it, and the stats carry the server's version and limit.
pub async fn memcached_stats_round(c: &Client, port: u16, limit_bytes: u64) {
    use serde_json::json;
    assert_eq!(memcached_cmd(port, "set envkit:k 0 0 2\r\nhi", "STORED"), "STORED\r\n");
    let s = c.call("memcached.stats", json!({})).await.unwrap();
    assert!(s["currItems"].as_u64().unwrap() >= 1 && s["limitBytes"] == json!(limit_bytes) && !s["version"].as_str().unwrap().is_empty(), "{s}");
    assert!(s["uptimeSeconds"].is_u64() && s["evictions"].is_u64(), "{s}");
    assert_eq!(c.call("memcached.flush", json!({})).await.unwrap(), serde_json::Value::Null);
    assert_eq!(memcached_cmd(port, "get envkit:k", "END"), "END\r\n", "flushed");
}

/// The Databases page's MongoDB browser through envkitd against a running server (EnvKit's
/// mongod, or [`fake_mongo`]): status/install, list, insert (generated and own `_id`, a Date),
/// find with a filter and paging, count, replace and delete, with the `gone`, `invalid`,
/// `badJson` and duplicate-key (`server`) answers.
pub async fn mongo_browser_round(c: &Client) {
    use serde_json::{json, Value};
    let st = c.call("mongoBrowser.status", json!({})).await.unwrap();
    assert_eq!((st["moduleInstalled"].clone(), st["moduleSizeBytes"].clone()), (json!(true), json!(0)), "{st}");
    let inst = c.call("mongoBrowser.install", json!({ "opId": "mongo-1" })).await.unwrap();
    assert_eq!(inst["progress"], json!(["Installed successfully"]), "{inst}");
    let call = |op: &'static str, a: Value| async move {
        let r = c.call(op, a).await.unwrap_or_else(|e| panic!("{op}: {}", e.message));
        assert_eq!(r["ok"], true, "{op}: {r}");
        r["value"].clone()
    };
    let code = |op: &'static str, a: Value| async move { c.call(op, a).await.unwrap()["code"].as_str().unwrap_or("ok").to_string() };
    let (db, coll) = ("envkit_e2e", "users");
    let id = call("mongoBrowser.insert", json!({ "db": db, "coll": coll, "doc": r#"{"name":"Ada","n":1}"# })).await;
    let oid = id["$oid"].as_str().unwrap_or_else(|| panic!("generated _id: {id}")).to_string();
    assert_eq!(call("mongoBrowser.insert", json!({ "db": db, "coll": coll, "doc": r#"{"_id":"bo","name":"Bo","born":{"$date":"1990-01-02T03:04:05.006Z"}}"# })).await, json!("bo"));
    assert_eq!(code("mongoBrowser.insert", json!({ "db": db, "coll": coll, "doc": r#"{"_id":"bo"}"# })).await, "server", "duplicate _id");
    let dbs = call("mongoBrowser.listDatabases", json!({})).await;
    let names: Vec<&str> = dbs.as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(names.contains(&db) && !names.iter().any(|d| ["admin", "config", "local"].contains(d)), "{dbs}");
    assert_eq!(call("mongoBrowser.listCollections", json!({ "db": db })).await, json!([coll]));
    let all = call("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": "" })).await;
    assert_eq!(all["docs"].as_array().unwrap().len(), 2, "{all}");
    let bo = call("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": r#"{"name":"Bo"}"# })).await;
    assert_eq!(bo["docs"], json!([{ "_id": "bo", "name": "Bo", "born": { "$date": "1990-01-02T03:04:05.006Z" } }]));
    assert_eq!(call("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": null, "skip": 1 })).await["docs"].as_array().unwrap().len(), 1);
    assert_eq!(call("mongoBrowser.count", json!({ "db": db, "coll": coll, "filter": "" })).await, json!(2));
    assert_eq!(call("mongoBrowser.count", json!({ "db": db, "coll": coll, "filter": r#"{"name":"Ada"}"# })).await, json!(1));
    let id_text = format!(r#"{{"$oid":"{oid}"}}"#);
    let doc = format!(r#"{{"_id":{id_text},"name":"Ada L","n":2}}"#);
    assert_eq!(call("mongoBrowser.replace", json!({ "db": db, "coll": coll, "id": id_text, "doc": doc })).await, Value::Null);
    let ada = call("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": r#"{"n":2}"# })).await;
    assert_eq!(ada["docs"], json!([{ "_id": { "$oid": oid }, "name": "Ada L", "n": 2 }]));
    assert_eq!(code("mongoBrowser.replace", json!({ "db": db, "coll": coll, "id": r#""nope""#, "doc": "{}" })).await, "gone");
    let set = r#"{"big":{"$numberLong":"9007199254740993"},"price":{"$numberDecimal":"19.90"}}"#;
    assert_eq!(call("mongoBrowser.update", json!({ "db": db, "coll": coll, "id": id_text, "set": set, "unset": ["n"] })).await, Value::Null);
    let ada = call("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": r#"{"name":"Ada L"}"# })).await;
    let canonical = format!(r#"{{"_id":{id_text},"name":"Ada L","big":{{"$numberLong":"9007199254740993"}},"price":{{"$numberDecimal":"19.90"}}}}"#);
    assert_eq!(ada["canonical"], json!([canonical]));
    assert_eq!(code("mongoBrowser.update", json!({ "db": db, "coll": coll, "id": r#""nope""#, "set": "{\"a\":1}", "unset": [] })).await, "gone");
    assert_eq!(code("mongoBrowser.update", json!({ "db": db, "coll": coll, "id": id_text, "set": "{x", "unset": [] })).await, "badJson");
    assert_eq!(call("mongoBrowser.delete", json!({ "db": db, "coll": coll, "id": r#""bo""# })).await, Value::Null);
    assert_eq!(code("mongoBrowser.delete", json!({ "db": db, "coll": coll, "id": r#""bo""# })).await, "gone");
    assert_eq!(code("mongoBrowser.listCollections", json!({ "db": "bad name" })).await, "invalid");
    assert_eq!(code("mongoBrowser.find", json!({ "db": db, "coll": coll, "filter": "{x" })).await, "badJson");
    assert_eq!(code("mongoBrowser.delete", json!({ "db": db, "coll": coll, "id": "" })).await, "invalid");
    call("mongoBrowser.delete", json!({ "db": db, "coll": coll, "id": id_text })).await;
}

/// Group A on a full stack's daemon (stack, macOS and Windows e2e): the MongoDB browser and the
/// Memcached panel against in-test servers (their ports saved through ports.set, then put back),
/// and SILO absent from a data dir that never installed it.
pub async fn group_a_round(c: &Client) {
    use serde_json::json;
    let (mongo, memcached) = (fake_mongo(), fake_memcached());
    let before = c.call("ports.get", json!({})).await.unwrap();
    c.call("ports.set", json!({ "patch": { "mongodb": mongo.port, "memcached": memcached } })).await.unwrap();
    mongo_browser_round(c).await;
    memcached_stats_round(c, memcached, 67_108_864).await;
    c.call("ports.set", json!({ "patch": { "mongodb": before["mongodb"], "memcached": before["memcached"] } })).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert!(!st["services"].as_array().unwrap().iter().any(|s| s["id"] == "silo"), "no SILO without its install");
    assert_eq!(c.call("silo.info", json!({})).await.unwrap()["installed"], false);
    assert_eq!(c.call("silo.settings", json!({})).await.unwrap_err().message, "SILO is not installed.");
}

// ---- group B rounds: each runs its own daemon on a throwaway data folder and HOME ----
use serde_json::{json, Value};

/// Renderer batch 3, group B: the Debug window, the Dumps page, following logs, site backups
/// and Mailpit's live notices, each against its own daemon (the stack test's is left alone).
pub async fn group_b_round() {
    debug_window_round().await;
    dumps_page_round().await;
    logs_follow_round().await;
    logs_entries_round().await;
    backup_round().await;
    mailpit_prefs_round().await;
}

pub fn groupb_setup(tmp: &Path) -> (PathBuf, PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let p = free_port;
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n[services.php]\nport = {}\n", p(), p(), p())).unwrap();
    (data, home)
}

/// Every file under `dir` whose text contains `needle`.
pub fn groupb_files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(groupb_files_containing(&p, needle));
        } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle)) {
            out.push(p);
        }
    }
    out
}

pub async fn debug_window_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let (_daemon, c) = spawn(&data, &home).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let shop = home.join("Sites").join("shop");
    std::fs::create_dir_all(shop.join(".git")).unwrap();
    std::fs::create_dir_all(shop.join("bootstrap")).unwrap();
    std::fs::write(shop.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(shop.join("index.php"), "<?php echo 1;\n").unwrap();
    std::fs::write(shop.join("artisan"), "#!/usr/bin/env php\n").unwrap();
    let providers = "<?php\n\nreturn [\n    App\\Providers\\AppServiceProvider::class,\n];\n";
    std::fs::write(shop.join("bootstrap/providers.php"), providers).unwrap();
    call("sites.add", json!({ "name": "shop", "root": shop })).await;

    // debug.status: the defaults, the collector (a Laravel project, not installed), the branch.
    let st = call("debug.status", json!({ "name": "shop" })).await;
    assert_eq!(st, json!({ "enabled": false, "passthrough": false, "slowMs": 100, "captureWorkers": false, "collector": { "framework": "laravel", "installed": false }, "branch": "main" }));
    let e = c.call("debug.status", json!({ "name": "nope" })).await.unwrap_err();
    assert_eq!((e.code.as_str(), e.message.as_str()), ("FAILED", "Site not found: nope"));
    assert_eq!(c.call("debug.setPassthrough", json!({ "name": "nope", "on": true })).await.unwrap_err().message, "Site not found: nope");

    // The toggles land in the state file the collector reads (keyed by the root's hash).
    assert_eq!(call("debug.setPassthrough", json!({ "name": "shop", "on": true })).await, Value::Null);
    assert_eq!(call("debug.setSlowMs", json!({ "name": "shop", "ms": 12.6 })).await, Value::Null);
    call("debug.setCaptureWorkers", json!({ "name": "shop", "on": true })).await;
    let st = call("debug.status", json!({ "name": "shop" })).await;
    assert_eq!((st["passthrough"].clone(), st["slowMs"].clone(), st["captureWorkers"].clone()), (json!(true), json!(13), json!(true)), "{st}");
    call("debug.setSlowMs", json!({ "name": "shop", "ms": -5 })).await;
    assert_eq!(call("debug.status", json!({ "name": "shop" })).await["slowMs"], 0, "never below 0");
    let states: Vec<_> = std::fs::read_dir(data.join("debug/state")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(states.len(), 1, "{states:?}");
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&states[0]).unwrap()).unwrap();
    assert_eq!(file, json!({ "site": "shop", "enabled": false, "passthrough": true, "slowMs": 0, "captureWorkers": true }));
    call("debug.setSlowMs", json!({ "name": "shop", "ms": 100 })).await;

    // Enabling re-renders: every PHP site's vhost carries the machine-global ingest params, with
    // or without Dumps (the collector needs them), and no Dumps gate.
    assert_eq!(call("debug.setEnabled", json!({ "name": "shop", "on": true })).await, Value::Null);
    assert_eq!(call("debug.status", json!({ "name": "shop" })).await["enabled"], true);
    let dj: Value = serde_json::from_str(&std::fs::read_to_string(data.join("debug/debug.json")).unwrap()).unwrap();
    let (port, token) = (dj["port"].as_u64().unwrap() as u16, dj["token"].as_str().unwrap().to_string());
    let vhosts = groupb_files_containing(&data.join("conf"), &format!("ENVKIT_DEBUG_INGEST \"http://127.0.0.1:{port}/ingest\""));
    assert!(!vhosts.is_empty(), "the vhost carries the ingest address");
    let vhost = std::fs::read_to_string(&vhosts[0]).unwrap();
    assert!(vhost.contains(&format!("ENVKIT_DEBUG_TOKEN \"{token}\"")) && !vhost.contains("ENVKIT_DUMPS"), "{vhost}");

    // The collector: copied into app/EnvKit and registered, then taken out again.
    assert_eq!(call("debug.installCollector", json!({ "name": "shop" })).await, json!({ "framework": "laravel", "installed": true }));
    assert!(shop.join("app/EnvKit/EnvKitDebugServiceProvider.php").is_file() && shop.join("app/EnvKit/Client.php").is_file());
    assert!(std::fs::read_to_string(shop.join("bootstrap/providers.php")).unwrap().contains("    App\\EnvKit\\EnvKitDebugServiceProvider::class,\n];"));
    assert_eq!(call("debug.status", json!({ "name": "shop" })).await["collector"]["installed"], true);
    assert_eq!(call("debug.removeCollector", json!({ "name": "shop" })).await, json!({ "framework": "laravel", "installed": false }));
    assert!(!shop.join("app/EnvKit").exists());
    assert_eq!(std::fs::read_to_string(shop.join("bootstrap/providers.php")).unwrap(), providers);
    let plain = home.join("Sites").join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    call("sites.add", json!({ "name": "plain", "root": plain })).await;
    assert_eq!(c.call("debug.installCollector", json!({ "name": "plain" })).await.unwrap_err().message, "Not a Laravel or Symfony project (no artisan / bin/console).");
    assert_eq!(call("debug.removeCollector", json!({ "name": "plain" })).await, json!({ "framework": null, "installed": false }));

    // Live events: what the collector POSTs is stored and pushed, N+1 re-flags pushed again.
    let (_ev, mut rx) = event_stream(&data).await;
    let root = shop.to_string_lossy().to_string();
    let q = |id: u32| json!({ "type": "query", "label": "select", "requestId": "r1", "durationMs": 1, "data": { "sql": format!("select * from users where id = {id}") } });
    let batch = json!({ "site": "shop", "root": root, "events": [q(1), q(2), q(3), q(4), { "type": "mail", "label": "Welcome" }] });
    assert_eq!(debug_ingest(port, None, &batch.to_string()).0, 401);
    assert_eq!(debug_ingest(port, Some(&token), &batch.to_string()), (200, json!({ "ok": true, "count": 5 })));
    let first = next_event(&mut rx, "debug.event", 10, |_| true).await;
    assert_eq!((first["site"].clone(), first["branch"].clone(), first["type"].clone()), (json!("shop"), json!("main"), json!("query")), "{first}");
    let mut live = vec![first];
    while live.len() < 8 {
        live.push(next_event(&mut rx, "debug.event", 10, |_| true).await);
    }
    let reflagged: Vec<u64> = live[3..6].iter().map(|e| e["id"].as_u64().unwrap()).collect();
    assert_eq!(reflagged, [live[0]["id"].as_u64().unwrap(), live[1]["id"].as_u64().unwrap(), live[2]["id"].as_u64().unwrap()], "the first three again, now N+1");
    assert!(live[3..7].iter().all(|e| e["flags"] == json!(["n+1"])), "{live:?}");
    assert_eq!(live[7]["type"], "mail");

    // debug.tail: the renderer's query (branch, type, limit), oldest first.
    let all = call("debug.tail", json!({ "name": "shop" })).await;
    assert_eq!(all.as_array().unwrap().len(), 5, "{all}");
    assert_eq!(call("debug.tail", json!({ "name": "shop", "type": "mail" })).await.as_array().unwrap().len(), 1);
    assert_eq!(call("debug.tail", json!({ "name": "shop", "branch": "main", "limit": 2 })).await[1]["type"], "mail");
    assert_eq!(call("debug.tail", json!({ "name": "shop", "branch": "feature" })).await, json!([]));
    std::fs::write(shop.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
    let one = json!({ "site": "shop", "root": root, "events": [{ "type": "job", "label": "SendMail" }] });
    assert_eq!(debug_ingest(port, Some(&token), &one.to_string()).0, 200);
    let job = next_event(&mut rx, "debug.event", 10, |e| e["type"] == "job").await;
    assert_eq!(job["branch"], "feature");
    assert_eq!(call("debug.status", json!({ "name": "shop" })).await["branch"], "feature");

    // debug.branches: most recent first; debug.clear: one branch, then all.
    assert_eq!(call("debug.branches", json!({ "name": "shop" })).await, json!(["feature", "main"]));
    assert_eq!(call("debug.branches", json!({ "name": "nope" })).await, json!([]));
    assert_eq!(call("debug.clear", json!({ "name": "shop", "branch": "feature" })).await, Value::Null);
    assert_eq!(call("debug.branches", json!({ "name": "shop" })).await, json!(["main"]));
    call("debug.clear", json!({ "name": "shop" })).await;
    assert_eq!(call("debug.tail", json!({ "name": "shop" })).await, json!([]));
    assert_eq!(call("debug.branches", json!({ "name": "shop" })).await, json!([]));
}

pub async fn dumps_page_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let (_daemon, c) = spawn(&data, &home).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    assert_eq!(call("dumps.status", json!({})).await, json!({ "global": false, "sites": [], "ingestReady": true }));
    for name in ["shop", "blog", "custom"] {
        let root = home.join("Sites").join(name);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.php"), "<?php echo 1;\n").unwrap();
        call("sites.add", json!({ "name": name, "root": root })).await;
    }
    call("sites.setCustomConfig", json!({ "name": "custom", "enabled": true })).await;
    call("sites.createProxy", json!({ "name": "api", "port": free_port() })).await;

    // Only PHP sites are rows; a custom_config site is flagged.
    let st = call("dumps.status", json!({})).await;
    assert_eq!(st["sites"], json!([{ "name": "shop", "enabled": false }, { "name": "blog", "enabled": false }, { "name": "custom", "enabled": false, "unavailable": "custom_config" }]), "{st}");

    // One site: its flag, the prepend, its vhost gate; the answer is the site list.
    let sites = call("dumps.setSite", json!({ "name": "shop", "on": true })).await;
    assert!(!sites.is_null(), "{sites}");
    assert!(data.join("debug/envkit-dumps.php").is_file());
    let st = call("dumps.status", json!({})).await;
    assert_eq!((st["global"].clone(), st["sites"][0]["enabled"].clone(), st["sites"][1]["enabled"].clone()), (json!(false), json!(true), json!(false)), "{st}");
    let shop_vhost = groupb_files_containing(&data.join("conf"), "fastcgi_param ENVKIT_SITE \"shop\";");
    assert_eq!(shop_vhost.len(), 1, "the shop vhost carries the gate");
    assert_eq!(c.call("dumps.setSite", json!({ "name": "custom", "on": true })).await.unwrap_err().message, "Turn off Custom config first — the vhost is user-owned");
    assert_eq!(c.call("dumps.setSite", json!({ "name": "nope", "on": true })).await.unwrap_err().message, "Site not found: nope");

    // Every PHP site: general.dumps, so blog captures too; off again leaves shop's own flag.
    assert_eq!(call("dumps.setGlobal", json!({ "on": true })).await, Value::Null);
    let st = call("dumps.status", json!({})).await;
    assert_eq!((st["global"].clone(), st["sites"][1]["enabled"].clone()), (json!(true), json!(true)), "{st}");
    assert!(!groupb_files_containing(&data.join("conf"), "fastcgi_param ENVKIT_SITE \"blog\";").is_empty(), "blog's vhost carries the gate");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("dumps = true"));
    call("dumps.setGlobal", json!({ "on": false })).await;
    let st = call("dumps.status", json!({})).await;
    assert_eq!((st["global"].clone(), st["sites"][0]["enabled"].clone(), st["sites"][1]["enabled"].clone()), (json!(false), json!(true), json!(false)), "{st}");
    assert!(groupb_files_containing(&data.join("conf"), "fastcgi_param ENVKIT_SITE \"blog\";").is_empty());

    // tail / clear over what the prepend POSTs (dumps of two sites, and a non-dump event).
    let dj: Value = serde_json::from_str(&std::fs::read_to_string(data.join("debug/debug.json")).unwrap()).unwrap();
    let (port, token) = (dj["port"].as_u64().unwrap() as u16, dj["token"].as_str().unwrap().to_string());
    let (_ev, mut rx) = event_stream(&data).await;
    for (site, n) in [("shop", 3), ("blog", 1)] {
        let events: Vec<Value> = (0..n).map(|i| json!({ "type": "dump", "label": "dump", "data": { "text": format!("{site}-{i}") } })).chain([json!({ "type": "mail", "label": "m" })]).collect();
        let body = json!({ "site": site, "root": "", "events": events });
        assert_eq!(debug_ingest(port, Some(&token), &body.to_string()).0, 200);
    }
    let live = next_event(&mut rx, "debug.event", 10, |e| e["type"] == "dump" && e["site"] == "blog").await;
    assert_eq!(live["data"]["text"], "blog-0", "a dump goes out live as a debug event");
    let all = call("dumps.tail", json!({})).await;
    let texts: Vec<&str> = all.as_array().unwrap().iter().map(|e| e["data"]["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["shop-0", "shop-1", "shop-2", "blog-0"]);
    assert_eq!(call("dumps.tail", json!({ "site": "shop", "limit": 2 })).await.as_array().unwrap().len(), 2);
    assert_eq!(call("dumps.tail", json!({ "limit": 0 })).await, json!([]));
    assert_eq!(call("dumps.clear", json!({ "site": "shop" })).await, Value::Null);
    assert_eq!(call("dumps.tail", json!({})).await.as_array().unwrap().len(), 1);
    assert_eq!(call("debug.tail", json!({ "name": "shop" })).await.as_array().unwrap().len(), 1, "the mail event stays");
    call("dumps.clear", json!({})).await;
    assert_eq!(call("dumps.tail", json!({})).await, json!([]));
}


pub fn groupb_append(p: &Path, s: &str) {
    std::io::Write::write_all(&mut std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap(), s.as_bytes()).unwrap();
}

/// logs.entries (Electron's logs:entries / LogService.readEntries) and the sources logs.list adds
/// for it: a window of the file parsed into entries with its format detected, the 2 MB default
/// window and "Load older" (8 MB), the 64 KB floor, a window around an old anchor, Laravel
/// stacks grouped under their head, access fields, and the per-site sources with Electron's
/// "<owner> <file>" labels.
pub async fn logs_entries_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let logs = data.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 1;\n").unwrap();
    let (_daemon, c) = spawn(&data, &home).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    call("sites.add", json!({ "name": "shop", "root": root })).await;

    // An access log over 2 MB: 30000 fixed-width lines (100 bytes each), the oldest one marked.
    let line = |i: usize, status: u16| format!("127.0.0.1 - - [14/Oct/2026:18:20:01 +0200] \"GET /p{i:011} HTTP/1.1\" {status} 12 \"-\" \"curl/8.7.1\" 0.0\n");
    assert_eq!(line(0, 200).len(), 100);
    let body: String = (0..30_000).map(|i| line(i, if i == 29_999 { 503 } else { 200 })).collect();
    std::fs::write(logs.join("nginx-access.log"), &body).unwrap();
    let size = body.len() as u64;

    let w = call("logs.entries", json!({ "name": "nginx-access.log" })).await;
    assert_eq!((w["file"].as_str(), w["size"].as_u64(), w["format"].as_str(), w["end"].as_u64()), (Some("nginx-access.log"), Some(size), Some("access"), Some(size)), "{}", w["format"]);
    let start = w["start"].as_u64().unwrap();
    let whole = |at: u64| at.div_ceil(100) * 100;
    assert_eq!(start, whole(size - 2 * 1024 * 1024), "the window starts on the first whole line of the last 2 MB");
    let entries = w["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, (size - start) / 100);
    let last = entries.last().unwrap();
    assert_eq!((last["level"].as_str(), last["message"].as_str(), last["offset"].as_u64(), last["length"].as_u64()), (Some("error"), Some("GET /p00000029999"), Some(size - 100), Some(100)));
    assert_eq!(last["access"], json!({ "ip": "127.0.0.1", "method": "GET", "path": "/p00000029999", "protocol": "HTTP/1.1", "status": 503, "bytes": 12, "referer": null, "agent": "curl/8.7.1", "durationMs": 0.0 }));
    assert_eq!(last["ts"], "14/Oct/2026:18:20:01 +0200");
    assert_eq!(last["time"], 1_792_002_001_000_i64 - 7_200_000);
    assert!(w["mtime"].as_u64().is_some() && w["parseMs"].as_f64().is_some());

    // "Load older": an 8 MB window reaches the start of this 3 MB file; a tiny one is 64 KB.
    let older = call("logs.entries", json!({ "name": "nginx-access.log", "maxBytes": 8 * 1024 * 1024 })).await;
    assert_eq!((older["start"].as_u64(), older["entries"].as_array().unwrap().len()), (Some(0), 30_000));
    assert_eq!(older["entries"][0]["message"], "GET /p00000000000");
    let tiny = call("logs.entries", json!({ "name": "nginx-access.log", "maxBytes": 10 })).await;
    assert_eq!(tiny["entries"].as_array().unwrap().len(), 64 * 1024 / 100);

    // An anchor older than the window: the window starts a quarter of it before the anchor.
    let anchor = 8_000 * 100;
    let a = call("logs.entries", json!({ "name": "nginx-access.log", "anchor": anchor })).await;
    let (astart, aend) = (a["start"].as_u64().unwrap(), a["end"].as_u64().unwrap());
    assert_eq!(astart, whole(anchor - 512 * 1024), "{}", a["start"]);
    assert!(aend < size && aend - astart <= 2 * 1024 * 1024);
    assert!(a["entries"].as_array().unwrap().iter().any(|e| e["offset"] == anchor && e["message"] == "GET /p00000008000"));
    // An anchor inside the latest window reads the latest window.
    assert_eq!(call("logs.entries", json!({ "name": "nginx-access.log", "anchor": size - 100 })).await["start"], w["start"]);

    // A Laravel log (a worker's): heads with their stack lines, context cut from the message.
    let laravel = "[2026-10-14 18:20:01] local.ERROR: Boom {\"exception\":\"[object] (RuntimeException(code: 0): Boom at /app/routes/web.php:3)\n[stacktrace]\n#0 /app/vendor/laravel/framework/src/Illuminate/Routing/Route.php(205): {closure}()\n#1 /app/public/index.php(17): handle()\n#2 {main}\n\"} \n[2026-10-14 18:20:02] local.INFO: Queue ready {\"queue\":\"default\"} []\n";
    std::fs::write(logs.join("worker.log"), laravel).unwrap();
    let l = call("logs.entries", json!({ "name": "worker.log" })).await;
    assert_eq!(l["format"], "laravel");
    let le = l["entries"].as_array().unwrap();
    assert_eq!(le.len(), 2);
    assert_eq!((le[0]["level"].as_str(), le[0]["channel"].as_str(), le[0]["message"].as_str(), le[0]["lines"].as_u64()), (Some("error"), Some("local"), Some("Boom"), Some(6)));
    assert!(le[0]["text"].as_str().unwrap().contains("#0 /app/vendor/laravel/framework"));
    assert_eq!((le[1]["level"].as_str(), le[1]["message"].as_str(), le[1]["offset"].as_u64()), (Some("info"), Some("Queue ready"), le[0]["length"].as_u64()));

    // nginx's error log: its own format, from the file name and kind.
    std::fs::write(logs.join("nginx-error.log"), "2026/10/14 18:20:01 [crit] 12#0: *3 connect() failed\n2026/10/14 18:20:02 [notice] 12#0: signal process started\n").unwrap();
    let ne = call("logs.entries", json!({ "name": "nginx-error.log" })).await;
    assert_eq!(ne["format"], "nginx-error");
    assert_eq!((ne["entries"][0]["level"].as_str(), ne["entries"][0]["message"].as_str()), (Some("critical"), Some("connect() failed")));
    assert_eq!(ne["entries"][1]["level"], "notice");

    // logs.list: Electron's labels and kinds, and the site's own sources (no size until written).
    let list = call("logs.list", json!({})).await;
    let row = |name: &str| list.as_array().unwrap().iter().find(|r| r["name"] == name).cloned().unwrap_or_else(|| panic!("no {name} in {list}"));
    assert_eq!((row("nginx-access.log")["label"].as_str(), row("nginx-access.log")["kind"].as_str()), (Some("Nginx access.log"), Some("nginx")));
    assert_eq!(row("nginx-error.log")["label"], "Nginx error.log");
    let php = row("php-project:shop");
    assert_eq!((php["label"].as_str(), php["kind"].as_str(), php["size"].clone()), (Some("shop.test php_error.log"), Some("php"), Value::Null));
    // Electron lists these without a `site` (only custom sources have one: sites.setLogPaths).
    assert!(php.get("site").is_none() && row("site:shop:access").get("site").is_none(), "{list}");
    assert_eq!((row("site:shop:access")["label"].as_str(), row("site:shop:access")["kind"].as_str()), (Some("shop.test access.log"), Some("site")));
    assert_eq!(row("site:shop:error")["label"], "shop.test error.log");
    // Written now: the PHP error log is listed with its size and parses as PHP (its stack too).
    std::fs::write(root.join("php_error.log"), "[14-Oct-2026 18:20:01 UTC] PHP Fatal error:  Uncaught Exception: boom in /app/vendor/acme/lib.php:3\nStack trace:\n#0 /app/index.php(4): Acme\\boom()\n#1 {main}\n  thrown in /app/vendor/acme/lib.php on line 3\n").unwrap();
    let list = call("logs.list", json!({})).await;
    assert!(list.as_array().unwrap().iter().any(|r| r["name"] == "php-project:shop" && r["size"].as_u64().is_some_and(|s| s > 0)), "{list}");
    let pe = call("logs.entries", json!({ "name": "php-project:shop" })).await;
    assert_eq!((pe["format"].as_str(), pe["file"].as_str()), (Some("php"), Some("php_error.log")));
    assert_eq!((pe["entries"][0]["level"].as_str(), pe["entries"][0]["lines"].as_u64(), pe["entries"][0]["time"].as_i64()), (Some("critical"), Some(5), Some(1_792_002_001_000)));

    // A name that isn't a log: an empty window, as Electron's for an unknown id.
    let none = call("logs.entries", json!({ "name": "../config.toml" })).await;
    assert_eq!((none["file"].as_str(), none["entries"].as_array().map(Vec::len)), (Some(""), Some(0)));
}

pub async fn logs_follow_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("logs")).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (opener, record) = recording_opener(&home);
    let (_daemon, c) = spawn_env(&data, &home, &[("ENVKIT_EDITOR_OPENER", &opener)]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let (ev, mut rx) = event_stream(&data).await;
    let log = data.join("logs").join("app.log");
    std::fs::write(&log, "old line\n").unwrap();

    // From the end: only what is written after the follow.
    assert_eq!(call("logs.follow", json!({ "name": "app.log" })).await, Value::Null);
    call("logs.follow", json!({ "name": "app.log" })).await; // a second follow changes nothing
    groupb_append(&log, "new line\n");
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "app.log").await;
    assert_eq!(got, json!({ "id": "app.log", "chunk": "new line\n", "offset": 9 }));

    // From an offset: nothing written in between is lost.
    let other = data.join("logs").join("other.log");
    std::fs::write(&other, "one\ntwo\n").unwrap();
    call("logs.follow", json!({ "name": "other.log", "fromOffset": 4 })).await;
    groupb_append(&other, "three\n");
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "other.log").await;
    assert_eq!(got, json!({ "id": "other.log", "chunk": "two\nthree\n", "offset": 4 }));

    // Clear: the follow reads the emptied file from the top, with no truncation reported.
    call("logs.clear", json!({ "name": "app.log" })).await;
    groupb_append(&log, "after clear\n");
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "app.log").await;
    assert_eq!(got, json!({ "id": "app.log", "chunk": "after clear\n", "offset": 0 }));

    // Emptied by someone else: a truncation event, then the text from the top.
    std::fs::write(&log, "").unwrap();
    groupb_append(&log, "x\n");
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "app.log").await;
    assert_eq!(got, json!({ "id": "app.log", "chunk": "", "event": { "kind": "truncated", "file": "app.log" } }));
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "app.log").await;
    assert_eq!((got["chunk"].clone(), got["offset"].clone()), (json!("x\n"), json!(0)));

    // Unfollowed: nothing more.
    assert_eq!(call("logs.unfollow", json!({ "name": "app.log" })).await, Value::Null);
    groupb_append(&log, "unseen\n");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    while let Ok(e) = rx.try_recv() {
        assert!(!(e["type"] == "logs.append" && e["data"]["id"] == "app.log"), "no append after unfollow: {e}");
    }

    // A missing log of EnvKit's own folder is created to follow; a name that isn't a log is ignored.
    call("logs.follow", json!({ "name": "fresh.log" })).await;
    assert!(data.join("logs/fresh.log").is_file());
    assert_eq!(call("logs.follow", json!({ "name": "../config.toml" })).await, Value::Null);
    groupb_append(&data.join("logs/fresh.log"), "hello\n");
    let got = next_event(&mut rx, "logs.append", 10, |e| e["id"] == "fresh.log").await;
    assert_eq!(got["chunk"], "hello\n");
    // Deleting a followed log stops its follow first.
    call("logs.delete", json!({ "name": "fresh.log" })).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!data.join("logs/fresh.log").exists(), "the follow doesn't bring it back");
    call("logs.unfollow", json!({ "name": "other.log" })).await;

    // Search progress: lines of the caller's op, Electron's payload as JSON; the last one says
    // the whole size was read.
    let big = data.join("logs").join("big.log");
    let line = "[2026-11-08 10:00:00] local.INFO: filler line for the search progress test\n";
    let mut text = String::new();
    while text.len() < 9 * 1024 * 1024 {
        text.push_str(line);
    }
    text.push_str("[2026-11-08 10:00:01] local.ERROR: needle here\n");
    std::fs::write(&big, &text).unwrap();
    let r = ev.call("logs.searchFiles", json!({ "searchId": "s1", "names": ["big.log"], "query": "needle", "opId": "search-1" })).await.unwrap();
    assert_eq!(r["hits"].as_array().unwrap().len(), 1, "{}", r["files"]);
    let mut lines = vec![];
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == "search-1" {
            assert_eq!(e["data"]["op"], "logs.searchFiles");
            lines.push(serde_json::from_str::<Value>(e["data"]["message"].as_str().unwrap()).unwrap());
        }
    }
    assert!(lines.len() >= 2, "every 8 MiB and at the end: {lines:?}");
    let total = text.len() as u64;
    assert_eq!(lines.last().unwrap(), &json!({ "scannedBytes": total, "totalBytes": total, "hits": 1 }));
    assert!(lines[0]["scannedBytes"].as_u64().unwrap() >= 8 * 1024 * 1024, "{lines:?}");

    // logs.open: the log in the editor (the opener); nothing for an unknown name.
    assert_eq!(call("logs.open", json!({ "name": "other.log" })).await, Value::Null);
    assert_eq!(opened(&record).await, format!("file|{}", other.display()));
    assert_eq!(call("logs.open", json!({ "name": "nope.log" })).await, Value::Null);
}

/// The progress lines of op `op_id` already pushed to `rx`, as `(percent, message)`.
pub fn groupb_progress(rx: &mut tokio::sync::mpsc::Receiver<Value>, op_id: &str) -> Vec<(f64, String)> {
    let mut out = vec![];
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == op_id {
            out.push((e["data"]["percent"].as_f64().unwrap_or(-1.0), e["data"]["message"].as_str().unwrap_or_default().to_string()));
        }
    }
    out
}

/// `from`, a backup without databases, as one that also holds a dump of `shop` for `engine` and,
/// with `env`, that `.env`.
fn zip_with_dump(from: &Path, to: &Path, engine: &str, env: Option<&str>) {
    use std::io::{Read, Write};
    let mut old = zip::ZipArchive::new(std::fs::File::open(from).unwrap()).unwrap();
    let mut new = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
    let mut manifest = String::new();
    old.by_name("manifest.json").unwrap().read_to_string(&mut manifest).unwrap();
    let mut manifest: Value = serde_json::from_str(&manifest).unwrap();
    manifest["databases"] = json!([{ "engine": engine, "name": "shop" }]);
    for i in 0..old.len() {
        let entry = old.by_index_raw(i).unwrap();
        if entry.name() != "manifest.json" {
            new.raw_copy_file(entry).unwrap();
        }
    }
    let manifest = manifest.to_string();
    for (name, text) in [("manifest.json", manifest.as_str()), ("db/shop.sql", "SELECT 1;\n")].into_iter().chain(env.map(|e| ("files/.env", e))) {
        new.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        new.write_all(text.as_bytes()).unwrap();
    }
    new.finish().unwrap();
}

/// Site backups without a database server: create (live progress lines with the opId), list,
/// a files restore that keeps the old root aside, remove, openFolder (the opener), and a
/// database on a port EnvKit doesn't run refused for create and for a database restore.
pub async fn backup_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let (opener, record) = recording_opener(&home);
    let (_daemon, c) = spawn_env(&data, &home, &[("ENVKIT_EDITOR_OPENER", &opener)]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let (ev, mut rx) = event_stream(&data).await;
    let shop = home.join("Sites").join("shop");
    std::fs::create_dir_all(shop.join("node_modules").join("x")).unwrap();
    std::fs::create_dir_all(shop.join("src")).unwrap();
    std::fs::write(shop.join("index.php"), "<?php echo 1;\n").unwrap();
    std::fs::write(shop.join("src").join("a.txt"), "before").unwrap();
    std::fs::write(shop.join("node_modules").join("x").join("i.js"), "x").unwrap();
    call("sites.add", json!({ "name": "shop", "root": shop })).await;

    // create: the zip under <data>/backups/shop, node_modules skipped, no database.
    let made = ev.call("backup.create", json!({ "name": "shop", "opId": "bk-1" })).await.unwrap();
    let zip = PathBuf::from(made["path"].as_str().unwrap());
    assert_eq!(zip.parent().unwrap(), data.join("backups").join("shop"), "{made}");
    assert!(zip.is_file() && zip.extension().is_some_and(|e| e == "zip"), "{made}");
    assert_eq!((made["skipped"].clone(), made["databases"].clone()), (json!(["node_modules"]), json!([])), "{made}");
    let lines = groupb_progress(&mut rx, "bk-1");
    assert_eq!(lines.first().unwrap(), &(0.0, "Archiving files…".to_string()), "{lines:?}");
    assert!(lines.iter().any(|(p, m)| *p == 60.0 && m.starts_with("Archiving files (")), "{lines:?}");
    assert!(lines.iter().any(|(p, m)| *p == 95.0 && m == "Writing manifest…"), "{lines:?}");
    assert_eq!(lines.last().unwrap(), &(100.0, "Backup complete.".to_string()), "{lines:?}");

    // list: Electron's items, newest first; a site that doesn't exist is refused.
    let listed = call("backup.list", json!({ "name": "shop" })).await;
    let items = listed.as_array().unwrap();
    assert_eq!(items.len(), 1, "{listed}");
    assert_eq!((items[0]["path"].as_str().map(PathBuf::from), items[0]["siteName"].clone(), items[0]["databases"].clone()), (Some(zip.clone()), json!("shop"), json!([])), "{listed}");
    assert!(items[0]["size"].as_u64().unwrap() > 0 && items[0]["createdAt"].is_string(), "{listed}");
    assert_eq!(c.call("backup.list", json!({ "name": "nope" })).await.unwrap_err().message, "Site not found: nope");

    // restore (files only): the backup's files come back, the current root is kept aside.
    std::fs::write(shop.join("src").join("a.txt"), "after").unwrap();
    std::fs::write(shop.join("new.txt"), "n").unwrap();
    let r = ev.call("backup.restore", json!({ "name": "shop", "zipPath": zip, "files": true, "databases": false, "opId": "rs-1" })).await.unwrap();
    assert_eq!((r["files"].clone(), r["databases"].clone()), (json!(true), json!([])), "{r}");
    let pre = PathBuf::from(r["preRestorePath"].as_str().unwrap());
    assert_eq!(pre.parent().unwrap(), shop.parent().unwrap(), "{r}");
    assert!(pre.file_name().unwrap().to_string_lossy().starts_with("shop.pre-restore-"), "{r}");
    assert_eq!(std::fs::read_to_string(shop.join("src").join("a.txt")).unwrap(), "before");
    assert!(!shop.join("new.txt").exists() && !shop.join("node_modules").exists());
    assert_eq!(std::fs::read_to_string(pre.join("new.txt")).unwrap(), "n");
    let lines: Vec<String> = groupb_progress(&mut rx, "rs-1").into_iter().map(|(p, m)| format!("{p} {m}")).collect();
    assert_eq!(lines, ["5 Extracting files…", "40 Swapping site root…", "100 Restore complete."]);
    let missing = data.join("backups").join("shop").join("nope.zip");
    let e = c.call("backup.restore", json!({ "name": "shop", "zipPath": missing })).await.unwrap_err();
    assert_eq!(e.message, format!("Backup not found: {}", missing.display()));

    // openFolder: the backups folder in the file manager (made when missing).
    assert_eq!(call("backup.openFolder", json!({ "name": "shop" })).await["opened"].as_str().map(PathBuf::from), Some(data.join("backups").join("shop")));
    assert_eq!(opened(&record).await, format!("system|{}", data.join("backups").join("shop").display()));
    let fresh = home.join("Sites").join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    call("sites.add", json!({ "name": "fresh", "root": fresh })).await;
    call("backup.openFolder", json!({ "name": "fresh" })).await;
    assert!(data.join("backups").join("fresh").is_dir());
    assert_eq!(opened(&record).await, format!("system|{}", data.join("backups").join("fresh").display()));
    assert_eq!(c.call("backup.openFolder", json!({ "name": "nope" })).await.unwrap_err().message, "Site not found: nope");

    // A database on a port EnvKit doesn't run: create refused, restore of the files still works.
    std::fs::write(shop.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=1\n").unwrap();
    let e = c.call("backup.create", json!({ "name": "shop" })).await.unwrap_err();
    assert_eq!(e.message, "shop's database is on port 1, which is not a MySQL/MariaDB server EnvKit runs — back it up with that server's own tools.");
    // A backup with a dump: refused when the site is on that port once it is restored, which is
    // what its config says now (databases only) or what the backup's own says (files too).
    let refused = "shop's database is on port 1, which is not a MySQL/MariaDB server EnvKit runs — restore the files only, or import the dump with that server's own tools.";
    let (dumped, dumped_env) = (tmp.path().join("dumped.zip"), tmp.path().join("dumped-env.zip"));
    zip_with_dump(&zip, &dumped, "mysql", None);
    zip_with_dump(&zip, &dumped_env, "mysql", Some("DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=1\n"));
    std::fs::write(shop.join("src").join("a.txt"), "mine").unwrap();
    for (zip, files) in [(&dumped, false), (&dumped_env, false), (&dumped_env, true)] {
        let e = c.call("backup.restore", json!({ "name": "shop", "zipPath": zip, "files": files })).await.unwrap_err();
        assert_eq!(e.message, refused, "{} files={files}", zip.display());
        assert_eq!(std::fs::read_to_string(shop.join("src").join("a.txt")).unwrap(), "mine", "nothing was swapped");
    }
    // Its files alone come back; and a backup without a dump touches no server, so its port is
    // no reason to refuse. (pre-restore folders are stamped to the second, as in Electron)
    for (zip, databases) in [(&dumped, false), (&zip, true)] {
        std::fs::write(shop.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=1\n").unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let r = call("backup.restore", json!({ "name": "shop", "zipPath": zip, "databases": databases })).await;
        assert_eq!((r["files"].clone(), r["databases"].clone()), (json!(true), json!([])), "{r}");
        assert!(!shop.join(".env").exists(), "the backup had no .env");
        assert_eq!(std::fs::read_to_string(shop.join("src").join("a.txt")).unwrap(), "before");
    }
    let dumped_pg = tmp.path().join("dumped-pg.zip");
    zip_with_dump(&zip, &dumped_pg, "postgres", None);

    // remove: zips only; then the list is empty.
    let e = c.call("backup.remove", json!({ "zipPath": shop.join("index.php") })).await.unwrap_err();
    assert_eq!(e.message, "Refusing to delete a non-zip backup path.");
    call("backup.remove", json!({ "zipPath": zip })).await;
    assert!(!zip.exists());
    assert_eq!(call("backup.list", json!({ "name": "shop" })).await, json!([]));
    assert!(c.call("backup.remove", json!({ "zipPath": zip })).await.unwrap_err().message.starts_with("Backup not found: "));

    // backup.database: nothing detected, nothing chosen, no server running.
    let none = json!({ "detected": null, "chosen": null, "chosenNone": false, "effective": null, "available": [], "running": { "mysql": false, "postgres": false } });
    assert_eq!(call("backup.database", json!({ "name": "shop" })).await, none);
    // A choice is saved for the site (sites.json) and is what a backup includes...
    let info = call("backup.setDatabase", json!({ "name": "shop", "engine": "postgres", "database": "crm" })).await;
    assert_eq!((info["chosen"].clone(), info["effective"].clone()), (json!({ "engine": "postgres", "name": "crm" }), json!({ "engine": "postgres", "name": "crm", "from": "chosen" })), "{info}");
    let saved = |data: &Path| -> Value {
        let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        sites.as_array().unwrap().iter().find(|s| s["name"] == "shop").unwrap().get("backup_database").cloned().unwrap_or(Value::Null)
    };
    assert_eq!(saved(&data), json!({ "engine": "postgres", "name": "crm" }));
    // ...and it also wins over a DATABASE_URL (a stock Symfony / Prisma .env names one).
    std::fs::write(shop.join(".env"), "DATABASE_URL=\"mysql://root:@127.0.0.1:3306/shop_db?serverVersion=8.0\"\n").unwrap();
    let info = call("backup.database", json!({ "name": "shop" })).await;
    assert_eq!(info["detected"], json!({ "engine": "mysql", "name": "shop_db", "source": ".env", "url": true }), "{info}");
    assert_eq!(info["effective"], json!({ "engine": "postgres", "name": "crm", "from": "chosen" }), "{info}");
    // "None (files only)" is saved too, and also wins over the URL.
    let info = call("backup.setDatabase", json!({ "name": "shop", "none": true })).await;
    assert_eq!((info["chosen"].clone(), info["chosenNone"].clone(), info["effective"].clone()), (Value::Null, json!(true), Value::Null), "{info}");
    assert_eq!(saved(&data), json!({ "none": true }));
    assert!(c.call("backup.setDatabase", json!({ "name": "shop", "none": true, "engine": "mysql", "database": "x" })).await.is_err());
    // Cleared: the URL's database is the one included.
    call("backup.setDatabase", json!({ "name": "shop" })).await;
    let info = call("backup.database", json!({ "name": "shop" })).await;
    assert_eq!(info["effective"], json!({ "engine": "mysql", "name": "shop_db", "from": "detected" }), "{info}");
    // A DATABASE_URL database EnvKit doesn't have (no PostgreSQL here, or no such database in
    // the distribution's) is left out with the reason; the backup itself succeeds.
    let pg = call("ports.get", json!({})).await["postgres"].as_u64().unwrap();
    std::fs::write(shop.join(".env"), format!("DATABASE_URL=\"postgresql://app:!ChangeMe!@127.0.0.1:{pg}/app?serverVersion=16&charset=utf8\"\n")).unwrap();
    let made = call("backup.create", json!({ "name": "shop" })).await;
    let missing = if has_service(&c, "postgres").await { "there is no database app on PostgreSQL." } else { "PostgreSQL is not installed in EnvKit." };
    let why = format!("database app (PostgreSQL, from DATABASE_URL in .env): {missing}");
    let why = why.as_str();
    assert_eq!((made["databases"].clone(), made["databasesLeftOut"].clone()), (json!([]), json!([why])), "{made}");
    assert!(made["leftOut"].as_array().unwrap().iter().any(|v| v == why), "{made}");
    let made_zip = PathBuf::from(made["path"].as_str().unwrap());
    let mut z = zip::ZipArchive::new(std::fs::File::open(&made_zip).unwrap()).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut z.by_name("manifest.json").unwrap(), &mut text).unwrap();
    let manifest: Value = serde_json::from_str(&text).unwrap();
    assert!(manifest["skipped"].as_array().unwrap().iter().any(|v| v == why), "{manifest}");
    drop(z);
    call("backup.remove", json!({ "zipPath": made_zip })).await;
    // A PostgreSQL URL on a port EnvKit doesn't run (Docker) is refused for backup and restore.
    std::fs::write(shop.join(".env"), "DATABASE_URL=postgresql://app:pw@127.0.0.1:65432/crm\n").unwrap();
    let e = c.call("backup.create", json!({ "name": "shop" })).await.unwrap_err();
    assert_eq!(e.message, "shop's database is on port 65432, which is not a PostgreSQL server EnvKit runs — back it up with that server's own tools.");
    let e = c.call("backup.restore", json!({ "name": "shop", "zipPath": dumped_pg, "files": false })).await.unwrap_err();
    assert!(e.message.starts_with("shop's database is on port 65432, which is not a PostgreSQL server EnvKit runs"), "{}", e.message);
    // A URL without a port means 5432: when EnvKit's PostgreSQL is elsewhere, that is not it.
    if pg != 5432 {
        std::fs::write(shop.join(".env"), "DATABASE_URL=postgresql://app:pw@127.0.0.1/crm\n").unwrap();
        let e = c.call("backup.create", json!({ "name": "shop" })).await.unwrap_err();
        assert_eq!(e.message, "shop's database is on port 5432, which is not a PostgreSQL server EnvKit runs — back it up with that server's own tools.");
    }
    std::fs::remove_file(shop.join(".env")).unwrap();
    // Bad input is refused; clearing removes the key.
    assert_eq!(c.call("backup.setDatabase", json!({ "name": "shop", "engine": "mongodb", "database": "x" })).await.unwrap_err().message, "Unknown database engine \"mongodb\": use mysql or postgres.");
    assert_eq!(c.call("backup.setDatabase", json!({ "name": "shop", "engine": "mysql", "database": "a\nb" })).await.unwrap_err().message, "Invalid database name \"a\\nb\".");
    assert_eq!(c.call("backup.setDatabase", json!({ "name": "shop", "engine": "mysql", "database": "Sys" })).await.unwrap_err().message, "Invalid database name \"Sys\".");
    assert_eq!(c.call("backup.setDatabase", json!({ "name": "shop", "engine": "mysql", "database": "mysql" })).await.unwrap_err().message, "Invalid database name \"mysql\".");
    assert!(c.call("backup.setDatabase", json!({ "name": "shop", "engine": "mysql" })).await.is_err());
    assert_eq!(c.call("backup.setDatabase", json!({ "name": "nope" })).await.unwrap_err().message, "Site not found: nope");
    call("backup.setDatabase", json!({ "name": "shop", "engine": "postgres", "database": "crm" })).await;
    assert_eq!(call("backup.setDatabase", json!({ "name": "shop", "engine": null, "database": null })).await, none);

    // The automatic backup: off by default, stored with the site, told to every window.
    let off = call("backup.schedule", json!({ "name": "shop" })).await;
    assert_eq!((off["enabled"].clone(), off["next"].clone(), off["last"].clone()), (json!(false), Value::Null, Value::Null), "{off}");
    let drive = home.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let on = call("backup.setSchedule", json!({ "name": "shop", "enabled": true, "every": "weekly", "weekday": 5, "time": "18:30", "keep": 3, "folder": drive })).await;
    assert_eq!((on["every"].clone(), on["weekday"].clone(), on["time"].clone(), on["keep"].clone(), on["folderOk"].clone()), (json!("weekly"), json!(5), json!("18:30"), json!(3), json!(true)), "{on}");
    assert_eq!(on["folder"].as_str().map(PathBuf::from), Some(drive.join("shop")), "{on}");
    assert!(on["next"].is_string() && drive.join("shop").is_dir(), "{on}");
    let stored = || {
        let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        sites.as_array().unwrap().iter().find(|s| s["name"] == "shop").and_then(|s| s.get("backup_schedule").cloned())
    };
    assert_eq!(stored().map(|s| s["time"].clone()), Some(json!("18:30")));
    assert!(c.call("backup.setSchedule", json!({ "name": "shop", "folder": shop })).await.unwrap_err().message.contains("outside of your sites"));
    assert_eq!(c.call("backup.setSchedule", json!({ "name": "nope", "enabled": true })).await.unwrap_err().message, "Site not found: nope");
    next_event(&mut rx, "backup.changed", 10, |d| d["site"] == "shop").await;
    assert_eq!(saved(&data), Value::Null);
}

/// A site backup with its database on a running server (`engine` mariadb or postgres): the
/// dump goes into the zip, and a database restore brings the rows back into a database that
/// was dropped (created again). `q(db, sql)` runs SQL as the server's admin.
pub async fn site_backup_db_round(c: &Client, engine: &str, q: &dyn Fn(&str, &str) -> String) {
    let call = |op: &'static str, p: Value| async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{engine} {op}: {}", e.message)) };
    let (conn, db_engine) = if engine == "postgres" { ("pgsql", "postgres") } else { ("mysql", "mysql") };
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());
    let root = projects.join("bk-site");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(".env"), format!("APP_NAME=x\nDB_CONNECTION={conn}\nDB_DATABASE=bk_db\n")).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 1;").unwrap();
    call("db.create", json!({ "engine": engine, "name": "bk_db" })).await;
    q("bk_db", "CREATE TABLE bk_t (v varchar(20)); INSERT INTO bk_t VALUES ('kept');");
    call("sites.add", json!({ "name": "bk-site", "root": root })).await;

    let made = call("backup.create", json!({ "name": "bk-site" })).await;
    assert_eq!(made["databases"], json!([{ "engine": db_engine, "name": "bk_db" }]), "{made}");
    let zip = made["path"].as_str().unwrap().to_string();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    let mut dump = String::new();
    std::io::Read::read_to_string(&mut z.by_name("db/bk_db.sql").unwrap(), &mut dump).unwrap();
    assert!(dump.contains("bk_t"), "the dump holds the table");

    call("db.drop", json!({ "engine": engine, "name": "bk_db" })).await;
    let r = call("backup.restore", json!({ "name": "bk-site", "zipPath": zip, "files": false })).await;
    assert_eq!(r, json!({ "files": false, "databases": ["bk_db"], "preRestorePath": null }));
    assert_eq!(q("bk_db", "SELECT v FROM bk_t;").trim(), "kept");

    // A project whose config names no database: the one chosen in Site → Backups goes in, and
    // a database restore brings it back.
    std::fs::remove_file(root.join(".env")).unwrap();
    let info = call("backup.database", json!({ "name": "bk-site" })).await;
    assert!(info["detected"].is_null() && info["running"][db_engine] == json!(true), "{info}");
    assert!(info["available"].as_array().unwrap().contains(&json!({ "engine": db_engine, "name": "bk_db" })), "{info}");
    // A running server must have the database.
    let e = c.call("backup.setDatabase", json!({ "name": "bk-site", "engine": db_engine, "database": "bk_missing" })).await.unwrap_err();
    assert!(e.message.starts_with("There is no database \"bk_missing\" on "), "{}", e.message);
    call("backup.setDatabase", json!({ "name": "bk-site", "engine": db_engine, "database": "bk_db" })).await;
    tokio::time::sleep(Duration::from_millis(1100)).await; // (backup names are stamped to the second)
    let chosen = call("backup.create", json!({ "name": "bk-site" })).await;
    assert_eq!(chosen["databases"], json!([{ "engine": db_engine, "name": "bk_db" }]), "{chosen}");
    let chosen_zip = chosen["path"].as_str().unwrap().to_string();
    call("db.drop", json!({ "engine": engine, "name": "bk_db" })).await;
    let r = call("backup.restore", json!({ "name": "bk-site", "zipPath": chosen_zip, "files": false })).await;
    assert_eq!(r["databases"], json!(["bk_db"]), "{r}");
    assert_eq!(q("bk_db", "SELECT v FROM bk_t;").trim(), "kept");
    call("backup.remove", json!({ "zipPath": chosen_zip })).await;

    call("backup.remove", json!({ "zipPath": zip })).await;
    call("sites.remove", json!({ "name": "bk-site" })).await;
    call("db.drop", json!({ "engine": engine, "name": "bk_db" })).await;
    std::fs::remove_dir_all(&root).unwrap();
}

/// A site backup with these `db/<name>.sql` dumps next to an `index.php`.
fn backup_zip(to: &Path, engine: &str, dumps: &[(&str, &str)]) {
    use std::io::Write as _;
    let mut z = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    let listed: Vec<Value> = dumps.iter().map(|(name, _)| json!({ "engine": engine, "name": name })).collect();
    let manifest = json!({ "version": 1, "site": { "name": "bk-site" }, "files": 1, "databases": listed, "skipped": [] }).to_string();
    let entries = [("manifest.json".to_string(), manifest.as_str()), ("files/index.php".to_string(), "<?php echo 'from the backup';")];
    for (name, text) in entries.into_iter().chain(dumps.iter().map(|(name, sql)| (format!("db/{name}.sql"), *sql))) {
        z.start_file(name, opts).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

/// A restore whose import fails halfway leaves the site as it was: the files, the database it
/// failed on, one that was imported before that, and none that wasn't there. `q` runs a statement in a database.
pub async fn site_restore_failure_round(c: &Client, data: &Path, engine: &str, q: &dyn Fn(&str, &str) -> String) {
    let call = |op: &'static str, p: Value| async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{engine} {op}: {}", e.message)) };
    let mysql = engine != "postgres";
    let db_engine = if mysql { "mysql" } else { "postgres" };
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());
    let root = projects.join("bk-site");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 'mine';").unwrap();
    call("sites.add", json!({ "name": "bk-site", "root": root })).await;
    for db in ["bk_one", "bk_two"] {
        call("db.create", json!({ "engine": engine, "name": db })).await;
        q(db, "CREATE TABLE bk_t (v varchar(20)); INSERT INTO bk_t VALUES ('mine'); CREATE VIEW bk_v AS SELECT v FROM bk_t;");
    }
    if mysql {
        q("bk_one", "CREATE PROCEDURE bk_p() SELECT 1; CREATE TRIGGER bk_tr BEFORE INSERT ON bk_t FOR EACH ROW SET NEW.v = 'x'; CREATE EVENT bk_e ON SCHEDULE EVERY 1 YEAR DO SELECT 1;");
    } else {
        q("bk_one", "CREATE SCHEMA bk_s; CREATE TYPE bk_s.mood AS ENUM ('ok'); CREATE TABLE bk_s.n (id serial PRIMARY KEY, m bk_s.mood); INSERT INTO bk_s.n (m) VALUES ('ok'); CREATE ROLE bk_role; ALTER TABLE bk_s.n OWNER TO bk_role; CREATE PUBLICATION bk_pub FOR TABLE bk_t;");
    }
    // Everything a database holds, as its dump tells it.
    let state = |db: &'static str| {
        let to = projects.join(format!("{db}-state.sql"));
        async move {
            call("db.export", json!({ "engine": engine, "name": db, "path": to })).await;
            let text = std::fs::read_to_string(&to).unwrap();
            std::fs::remove_file(&to).unwrap();
            text.lines().filter(|l| !l.starts_with("-- ") && !l.contains("restrict ")).map(|l| format!("{l}\n")).collect::<String>()
        }
    };
    let before = (state("bk_one").await, state("bk_two").await);
    let snapshots = |db: &str| std::fs::read_dir(data.join("snapshots").join(db_engine).join(db)).map(|d| d.count()).unwrap_or(0);
    let databases = || async { call("db.list", json!({ "engine": engine })).await.to_string() };
    let beside = || {
        let mut v: Vec<String> = std::fs::read_dir(&projects).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("restore")).collect();
        v.sort();
        v
    };

    let theirs = if mysql {
        "DROP VIEW IF EXISTS bk_v; DROP TABLE IF EXISTS bk_t; CREATE TABLE bk_t (v varchar(20)); INSERT INTO bk_t VALUES ('theirs'); CREATE TABLE bk_extra (v int);\nCREATE VIEW bk_v2 AS SELECT v FROM bk_t;\n"
    } else {
        "DROP VIEW IF EXISTS bk_v; DROP TABLE IF EXISTS bk_t; CREATE TABLE bk_t (v varchar(20)); INSERT INTO bk_t VALUES ('theirs'); CREATE TABLE bk_extra (v int);\nCREATE SCHEMA bk_theirs;\n"
    };
    let broken = format!("{theirs}THIS IS NOT SQL;\n");
    let zip = projects.join("bk-broken.zip");
    backup_zip(&zip, db_engine, &[("bk_one", theirs), ("bk_new", "CREATE TABLE bk_t (v int);\n"), ("bk_two", &broken)]);
    let e = c.call("backup.restore", json!({ "name": "bk-site", "zipPath": zip })).await.unwrap_err().message;
    assert_eq!(state("bk_two").await, before.1, "{e}");
    assert_eq!(state("bk_one").await, before.0, "{e}");
    if !mysql {
        assert_eq!(q("bk_one", "SELECT tableowner FROM pg_tables WHERE tablename = 'n';").trim(), "bk_role");
    }
    assert!(!databases().await.contains("bk_new"), "{e}");
    assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap(), "<?php echo 'mine';", "{e}");
    assert_eq!((beside(), snapshots("bk_one"), snapshots("bk_two")), (vec![], 0, 0), "{e}");
    assert!(e.starts_with("Failed to import database \"bk_two\": ") && e.ends_with("The restore was undone: the site's files and databases are as they were before."), "{e}");
    if mysql {
        assert_eq!(q("bk_one", "SELECT COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA = 'bk_one';").trim(), "1");
        // A database that can't be dumped can't be put back: the restore stops before it starts.
        q("bk_two", "RENAME TABLE bk_t TO bk_gone;");
        let e = c.call("backup.restore", json!({ "name": "bk-site", "zipPath": zip })).await.unwrap_err().message;
        assert!(e.starts_with("Couldn't keep a copy of database \"bk_two\" first") && e.contains("Nothing was changed."), "{e}");
        assert_eq!(q("bk_two", "SELECT v FROM bk_gone;").trim(), "mine");
        assert_eq!(state("bk_one").await, before.0);
        assert_eq!((beside(), snapshots("bk_one"), snapshots("bk_two")), (vec![], 0, 0));
    }

    if !mysql {
        // A dump cut off inside a table's rows: psql itself ends well with it.
        backup_zip(&zip, db_engine, &[("bk_two", "CREATE TABLE bk_t (v text);\nCOPY bk_t (v) FROM stdin;\ntheirs\nthe")]);
        let e = c.call("backup.restore", json!({ "name": "bk-site", "zipPath": zip })).await.unwrap_err().message;
        assert_eq!((state("bk_two").await, snapshots("bk_two")), (before.1.clone(), 0), "{e}");
        assert!(e.contains("ends in the middle of a table's rows") && e.contains("The restore was undone"), "{e}");
    }

    // One that works. MySQL's dumps drop each table first; PostgreSQL's have only CREATE, which
    // always failed over the tables that are there, so that database is replaced. What each one was
    // stays as a snapshot, and restoring it brings back what was made since the backup.
    let theirs = if mysql { theirs } else { "CREATE TABLE bk_t (v varchar(20)); INSERT INTO bk_t VALUES ('theirs'); CREATE PUBLICATION bk_pub FOR ALL TABLES;\n" };
    backup_zip(&zip, db_engine, &[("bk_one", theirs), ("bk_new", "CREATE TABLE bk_t (v int);\n")]);
    let r = call("backup.restore", json!({ "name": "bk-site", "zipPath": zip })).await;
    assert_eq!(r["databases"], json!(["bk_one", "bk_new"]), "{r}");
    assert_eq!(q("bk_one", "SELECT v FROM bk_t;").trim(), "theirs");
    if !mysql {
        assert_eq!(q("bk_one", "SELECT COUNT(*) FROM pg_namespace WHERE nspname = 'bk_s';").trim(), "0");
    }
    let copies = r["databaseCopies"].as_array().unwrap();
    assert_eq!((copies.len(), &copies[0]["database"], snapshots("bk_one")), (1, &json!("bk_one"), 2), "{r} (the dump and its sidecar)");
    let id = Path::new(copies[0]["path"].as_str().unwrap()).file_stem().unwrap().to_string_lossy().into_owned();
    call("db.restoreSnapshot", json!({ "engine": engine, "name": "bk_one", "id": id })).await;
    assert_eq!(state("bk_one").await, before.0, "the snapshot has the database from before");
    std::fs::remove_dir_all(r["preRestorePath"].as_str().unwrap()).unwrap();

    std::fs::remove_file(&zip).unwrap();
    call("sites.remove", json!({ "name": "bk-site" })).await;
    for db in ["bk_one", "bk_two", "bk_new"] {
        call("db.drop", json!({ "engine": engine, "name": db })).await;
    }
    if !mysql {
        q("postgres", "DROP ROLE bk_role;");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// Mailpit's notice preference and a notice's click, without Mailpit: getNotify is on until
/// setNotify saves it off (`<data>/mailpit.json`, Electron's `{notify}`); mailpit.open sends
/// `mailpit.open {id}` to every window; an id that isn't one is refused.
pub async fn mailpit_prefs_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let (_daemon, c) = spawn(&data, &home).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let (_ev, mut rx) = event_stream(&data).await;
    assert_eq!(call("mailpit.getNotify", json!({})).await, json!(true));
    assert_eq!(call("mailpit.setNotify", json!({ "on": false })).await, Value::Null);
    assert_eq!(call("mailpit.getNotify", json!({})).await, json!(false));
    assert_eq!(std::fs::read_to_string(data.join("mailpit.json")).unwrap(), r#"{"notify":false}"#);
    call("mailpit.setNotify", json!({ "on": true })).await;
    assert_eq!(call("mailpit.getNotify", json!({})).await, json!(true));
    assert_eq!(call("mailpit.open", json!({ "id": "AbC123" })).await, Value::Null);
    assert_eq!(next_event(&mut rx, "mailpit.open", 10, |_| true).await, json!({ "id": "AbC123" }));
    assert!(c.call("mailpit.open", json!({ "id": "../x" })).await.is_err());
}

/// Mailpit's live notices with a running Mailpit (`smtp` port, `send(subject)` sends one
/// message): after the watcher has seen the inbox, a new message goes out as
/// `mailpit.new {id, from, subject, notify}` and the counts as `mailpit.stats`; reading it
/// sends new counts. Leaves the inbox empty.
pub async fn mailpit_events_round(c: &Client, data: &Path, send: &dyn Fn(&str)) {
    let (_ev, mut rx) = event_stream(data).await;
    send("Watched one");
    next_event(&mut rx, "mailpit.stats", 15, |s| s["total"].as_u64().is_some_and(|t| t >= 1)).await;
    c.call("mailpit.setNotify", json!({ "on": false })).await.unwrap();
    send("Watched two");
    let got = next_event(&mut rx, "mailpit.new", 15, |m| m["subject"] == "Watched two").await;
    assert_eq!((got["from"].clone(), got["notify"].clone()), (json!("Shop"), json!(false)), "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let stats = next_event(&mut rx, "mailpit.stats", 15, |s| s["total"] == 2).await;
    assert_eq!(stats, json!({ "unread": 2, "total": 2 }));
    c.call("mail.markRead", json!({ "ids": [id] })).await.unwrap();
    assert_eq!(next_event(&mut rx, "mailpit.stats", 15, |s| s["unread"] == 1).await, json!({ "unread": 1, "total": 2 }));
    c.call("mailpit.setNotify", json!({ "on": true })).await.unwrap();
    c.call("mail.delete", json!({})).await.unwrap();
    assert_eq!(next_event(&mut rx, "mailpit.stats", 15, |s| s["total"] == 0).await, json!({ "unread": 0, "total": 0 }));
    // A mail that arrives and is deleted at once is still reported (Electron reads Mailpit's
    // event socket; a 2 s poll of the inbox never saw it).
    send("Blink");
    let t0 = std::time::Instant::now();
    while c.call("mail.list", json!({})).await.unwrap()["total"] != 1 {
        assert!(t0.elapsed() < Duration::from_secs(10), "Blink never arrived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.call("mail.delete", json!({})).await.unwrap();
    assert!(t0.elapsed() < Duration::from_secs(2), "came and went within one old poll: {:?}", t0.elapsed());
    let got = next_event(&mut rx, "mailpit.new", 15, |m| m["subject"] == "Blink").await;
    assert_eq!((got["from"].clone(), got["notify"].clone()), (json!("Shop"), json!(true)), "{got}");
    next_event(&mut rx, "mailpit.stats", 15, |s| s["total"] == 0).await;
}

// ---- group C rounds: Environment Path, runtime tools, Node package managers, Composer-global
// tools and config export/import. Each runs its own daemon on a throwaway data folder and HOME,
// with ENVKIT_PATH_TARGET (set by spawn_env) standing in for the registry and the shell
// profiles, and envkit-testsvc playing composer / node / go / rustc / cargo. Nothing is
// downloaded, no real PATH, profile, npm or Composer is touched.

pub fn testsvc() -> PathBuf {
    bin("envkit-testsvc", env!("CARGO_BIN_EXE_envkit-testsvc"))
}

/// envkit-testsvc copied as `<dir>/<name>` (with .exe on Windows), which makes it play that tool.
pub fn groupc_fake(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let dest = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(testsvc(), &dest).unwrap();
    dest
}

/// This test's PATH without any folder holding `cmd` (`cmd.exe` on Windows), so a tool the
/// machine has installed for itself (its own GitHub CLI) doesn't count as found.
#[allow(dead_code)]
pub fn path_without(cmd: &str) -> std::ffi::OsString {
    let exe = format!("{cmd}{}", std::env::consts::EXE_SUFFIX);
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|d| !d.join(&exe).exists()).collect()).unwrap_or_default();
    std::env::join_paths(dirs).unwrap()
}

/// The PATH of this test without any folder holding a `node`, so "no Node" really is none.
fn groupc_path_without_node() -> std::ffi::OsString {
    let node = format!("node{}", std::env::consts::EXE_SUFFIX);
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|d| !d.join(&node).exists()).collect()).unwrap_or_default();
    std::env::join_paths(dirs).unwrap()
}

/// What EnvKit's PATH sync wrote, as one text: the user scope file on Windows, every profile
/// file (and fish's snippet) elsewhere.
fn groupc_persisted(home: &Path) -> String {
    let t = home.join("path-target");
    if cfg!(windows) {
        return std::fs::read_to_string(t.join("user.path")).unwrap_or_default();
    }
    [".zprofile", ".zshrc", ".profile", &format!(".config/fish/conf.d/{}", envkit_core::base::identity::IDENTITY.fish_file)].iter().map(|f| format!("[{f}]\n{}", std::fs::read_to_string(t.join(f)).unwrap_or_default())).collect::<Vec<_>>().join("\n")
}

/// Whether a process with this pid still runs (a zombie counts as gone).
fn groupc_alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        out.contains(&format!("\"{pid}\""))
    } else {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| !s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z')).unwrap_or_else(|_| Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success()))
    }
}

pub async fn group_c_round() {
    groupc_env_round().await;
    groupc_tools_round().await;
}

/// env.* and runtimeTool.*, and the refusals that need no PHP / no Node.
async fn groupc_env_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    let tools = home.join("tools");
    let (go, rustc) = (groupc_fake(&tools.join("go").join("bin"), "go"), groupc_fake(&tools.join("rust").join("bin"), "rustc"));
    groupc_fake(&tools.join("rust").join("bin"), "cargo");
    let mut cfg = std::fs::read_to_string(data.join("config.toml")).unwrap();
    let toml_path = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
    cfg.push_str(&format!("[services.go]\nbinary = \"{}\"\ninstalled_version = \"1.27.1\"\n[services.rust]\nbinary = \"{}\"\n", toml_path(&go), toml_path(&rustc)));
    std::fs::write(data.join("config.toml"), cfg).unwrap();
    std::fs::create_dir_all(data.join("bin")).unwrap(); // php:shims, a folder inside the data dir
    std::fs::create_dir_all(data.join("mine")).unwrap(); // added to PATH by hand
    let target = home.join("path-target");
    std::fs::create_dir_all(&target).unwrap();
    let sep = if cfg!(windows) { "\\" } else { "/" };
    let d = |rel: &str| format!("{}{sep}{}", data.display(), rel.replace('/', sep));
    if cfg!(windows) {
        std::fs::write(target.join("user.path"), format!(r"C:\Keep\bin;{};C:\laragon\bin\php", d("gone/bin"))).unwrap();
    } else {
        std::fs::write(target.join(".zshrc"), "alias a=b\n").unwrap();
    }
    let no_php = home.join("no-php");
    std::fs::create_dir_all(&no_php).unwrap();
    let path = groupc_path_without_node();
    let (_daemon, c) = spawn_env(&data, &home, &[("ENVKIT_PHP_FPM_DIR", &no_php), ("PATH", Path::new(&path))]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let fails = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_err().message }
    };

    // Nothing is ticked on a fresh config: env.sync writes nothing.
    use envkit_core::os::env_path::{BLOCK_BEGIN, BLOCK_END};
    let info = call("env.info", json!({})).await;
    assert_eq!((info["selected"].clone(), info["paths"].clone(), info["scope"].clone()), (json!([]), json!([]), json!("user")), "{info}");
    let ids: Vec<&str> = info["candidates"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"php:shims") && ids.contains(&"go:bin") && ids.contains(&"rust:bin"), "{info}");
    let r = call("env.sync", json!({})).await;
    let removed: &str = if cfg!(windows) { "Removed envkit paths from your user PATH." } else { &format!("Removed {} paths from your shell profile.", envkit_core::base::identity::IDENTITY.name) };
    assert_eq!((r["ok"].clone(), r["enabled"].clone(), r["paths"].clone()), (json!(true), json!(false), json!([])), "{r}");
    assert!(r["message"].as_str().unwrap().starts_with(removed), "{r}");
    if cfg!(windows) {
        // Stale EnvKit folder (gone) and the competing stack go; the user's own folder stays.
        assert_eq!(std::fs::read_to_string(target.join("user.path")).unwrap(), r"C:\Keep\bin");
        assert_eq!(r["message"], format!("{removed} Removed 2 stale/conflicting entries."));
    } else {
        assert_eq!(std::fs::read_to_string(target.join(".zshrc")).unwrap(), "alias a=b\n");
        assert!(!target.join(".zprofile").exists());
    }

    // env.addToPath ticks only folders inside the data dir that exist.
    let r = call("env.addToPath", json!({ "ids": ["php:shims", "go:bin", "python:bin", "bogus:bin"] })).await;
    assert_eq!(r, json!({ "onPath": ["php:shims"] }));
    let shims = d("bin");
    let persisted = groupc_persisted(&home);
    if cfg!(windows) {
        assert_eq!(std::fs::read_to_string(target.join("user.path")).unwrap(), format!(r"{shims};C:\Keep\bin"));
        assert!(data.join("shell.cmd").exists());
        // The hand-added folder under the data dir (#178) and another of the user's.
        std::fs::write(target.join("user.path"), format!(r"{shims};C:\Keep\bin;{};C:\Other", d("mine"))).unwrap();
    } else {
        assert_eq!(std::fs::read_to_string(target.join(".zshrc")).unwrap(), format!("alias a=b\n{BLOCK_BEGIN}\nexport PATH=\"{shims}:$PATH\"\n{BLOCK_END}\n"));
        assert!(persisted.contains(&format!("[.zprofile]\n{BLOCK_BEGIN}\nexport PATH=\"{shims}:$PATH\"")), "{persisted}");
        assert!(!target.join(".config").exists(), "no fish folder, no fish snippet");
    }
    let managed: Value = serde_json::from_str(&std::fs::read_to_string(data.join("env-paths.json")).unwrap()).unwrap();
    assert_eq!(managed, json!({ "paths": [shims] }));
    let g = call("settings.general", json!({})).await;
    assert_eq!((g["path_env_selected"].clone(), g["path_in_env"].clone()), (json!(["php:shims"]), json!(true)), "{g}");
    assert_eq!(call("env.addToPath", json!({ "ids": ["php:shims"] })).await, json!({ "onPath": ["php:shims"] }), "already ticked: nothing changes");

    // Runtime tools: the stored binary, its version probe, the Environment Path switch.
    let go_info = call("runtimeTool.info", json!({ "id": "go" })).await;
    assert_eq!((go_info["installed"].clone(), go_info["version"].clone(), go_info["onPath"].clone(), go_info["pathCandidateId"].clone()), (json!(true), json!("1.27.1"), json!(false), json!("go:bin")), "{go_info}");
    assert_eq!(go_info["installDir"], json!(tools.join("go").to_string_lossy()), "{go_info}");
    assert_eq!(call("runtimeTool.probe", json!({ "id": "go" })).await, json!(format!("go version go1.27.1 {}/{}", std::env::consts::OS, std::env::consts::ARCH)));
    assert_eq!(call("runtimeTool.probe", json!({ "id": "rust" })).await, json!("rustc 1.91.0 (fake)\ncargo 1.91.0 (fake)"));
    assert_eq!(fails("runtimeTool.probe", json!({ "id": "deno" })).await, "not installed");
    assert_eq!(fails("runtimeTool.info", json!({ "id": "zig" })).await, "Unknown runtime tool: zig");
    assert_eq!(call("runtimeTool.info", json!({ "id": "bun" })).await["installed"], false);
    let on = call("runtimeTool.setOnPath", json!({ "id": "go", "onPath": true })).await;
    assert_eq!(on["onPath"], true, "{on}");
    let go_dir = tools.join("go").join("bin").to_string_lossy().into_owned();
    assert_eq!(call("env.info", json!({})).await["paths"], json!([shims, go_dir]), "candidate order: PHP before Go");
    assert!(groupc_persisted(&home).contains(&go_dir));

    // Unticking through Settings resyncs: only EnvKit's last batch goes.
    call("settings.save", json!({ "patch": { "general": { "path_env_selected": [] } } })).await;
    if cfg!(windows) {
        assert_eq!(std::fs::read_to_string(target.join("user.path")).unwrap(), format!(r"C:\Keep\bin;{};C:\Other", d("mine")));
    } else {
        assert_eq!(std::fs::read_to_string(target.join(".zshrc")).unwrap(), "alias a=b\n");
        assert!(!target.join(".zprofile").exists() && !target.join(".profile").exists(), "an emptied profile is removed");
    }
    assert_eq!(call("runtimeTool.info", json!({ "id": "go" })).await["onPath"], false);

    // Restart: the sync, the broadcast (nothing is sent with the redirect on Windows), no terminal.
    std::fs::create_dir_all(target.join(".config").join("fish")).unwrap();
    call("runtimeTool.setOnPath", json!({ "id": "go", "onPath": true })).await;
    let r = call("env.restart", json!({ "openTerminal": false })).await;
    assert_eq!((r["ok"].clone(), r["broadcast"].clone(), r["openedNewTerminal"].clone()), (json!(true), json!(!cfg!(windows)), json!(false)), "{r}");
    assert!(r["message"].as_str().unwrap().ends_with(" Close and reopen existing terminals to pick up PATH changes."), "{r}");
    if !cfg!(windows) {
        assert_eq!(std::fs::read_to_string(target.join(".config/fish/conf.d").join(envkit_core::base::identity::IDENTITY.fish_file)).unwrap(), format!("{BLOCK_BEGIN}\nset -gx PATH \"{go_dir}\" $PATH\n{BLOCK_END}\n"));
    }
    assert_eq!(call("runtimeTool.setOnPath", json!({ "id": "go", "onPath": false })).await["onPath"], false);

    // No PHP and no Node here: the tools that need them say so.
    assert_eq!(fails("composerGlobal.run", json!({ "id": "laravel", "action": "install" })).await, "PHP is not installed yet — install a PHP version from the Services page, then retry the Laravel installer.");
    assert_eq!(fails("composerGlobal.run", json!({ "id": "laravel", "action": "zap" })).await, "Unknown action \"zap\" — use install, update or remove.");
    assert_eq!(fails("composerGlobal.run", json!({ "id": "drush", "action": "install" })).await, "Unknown Composer global tool \"drush\" — use laravel, statamic, wp.");
    assert_eq!(fails("laravel.install", json!({})).await, "PHP is not installed yet — install a PHP version from the Services page, then install the Laravel installer.");
    // The MCP install_dev_tool routes each Composer-global CLI to the same install (control-server.ts).
    assert_eq!(fails("install_dev_tool", json!({ "tool": "laravel-installer" })).await, "PHP is not installed yet — install a PHP version from the Services page, then install the Laravel installer.");
    assert_eq!(fails("install_dev_tool", json!({ "tool": "statamic-cli" })).await, "PHP is not installed yet — install a PHP version from the Services page, then retry the Statamic CLI.");
    assert_eq!(fails("install_dev_tool", json!({ "tool": "wp-cli" })).await, "PHP is not installed yet — install a PHP version from the Services page, then retry the WP-CLI.");
    assert_eq!(fails("node.pmInstall", json!({ "pm": "npm" })).await, "Unsupported package manager: npm");
    assert_eq!(fails("node.pmInstall", json!({ "pm": "pnpm" })).await, "No Node.js runtime found. Install one in Services → Node.js first.");
    let pm = call("node.pmStatus", json!({})).await;
    assert_eq!((pm["nodeDir"].clone(), pm["pmPath"].clone(), pm["tools"][0].clone()), (Value::Null, Value::Null, json!({ "id": "npm", "available": false, "version": "", "source": null, "path": "" })), "{pm}");

    // The classic app's folders in the SYSTEM Path (the redirect's machine.path stands in for it):
    // listed, then removed exactly as asked; never a folder that isn't EnvKit's.
    if cfg!(windows) {
        std::fs::create_dir_all(data.join("services").join("php").join("8.5.12")).unwrap();
        let classic = [d("services/php/8.5.12"), d("bin"), format!(r"{}\", d("services/mysql/13.0.2/bin")), d("tools/git/cmd"), d("python")];
        let foreign = [r"%SystemRoot%\system32".to_string(), r"C:\Program Files\Git\cmd".into(), d("sites/shop/vendor/bin"), d("mine"), d("services/../../Windows")];
        let raw = format!("{};{};{};{};{};{};{};{};{};{}", foreign[0], classic[0], classic[1], foreign[1], classic[2], foreign[2], classic[3], foreign[3], classic[4], foreign[4]);
        std::fs::write(target.join("machine.path"), &raw).unwrap();
        let m = call("env.machinePath", json!({})).await;
        let listed: Vec<&str> = m["entries"].as_array().unwrap().iter().map(|e| e["entry"].as_str().unwrap()).collect();
        assert_eq!(listed, classic.iter().map(String::as_str).collect::<Vec<_>>(), "{m}");
        assert_eq!((m["supported"].clone(), m["entries"][0]["exists"].clone(), m["entries"][2]["exists"].clone()), (json!(true), json!(true), json!(false)), "{m}");
        // A foreign entry in the request refuses the lot; nothing is written.
        for bad in &foreign {
            let err = fails("env.cleanMachinePath", json!({ "entries": [classic[0], bad] })).await;
            assert!(err.contains("nothing was changed"), "{bad}: {err}");
            assert_eq!(std::fs::read_to_string(target.join("machine.path")).unwrap(), raw);
        }
        assert_eq!(fails("env.cleanMachinePath", json!({ "entries": [] })).await, "Nothing to remove.");
        let r = call("env.cleanMachinePath", json!({ "entries": [classic[0], classic[2]] })).await;
        assert_eq!(r["removed"], json!([classic[0], classic[2]]), "{r}");
        assert_eq!(r["entries"].as_array().unwrap().len(), 3, "{r}");
        assert_eq!(std::fs::read_to_string(target.join("machine.path")).unwrap(), format!("{};{};{};{};{};{};{};{}", foreign[0], classic[1], foreign[1], foreign[2], classic[3], foreign[3], classic[4], foreign[4]));
        // A list read before that cleanup still has the first entry: it is gone already, which is
        // no failure, and the answer has what is left. Next to a foreign entry the lot is refused.
        let before = std::fs::read_to_string(target.join("machine.path")).unwrap();
        let r = call("env.cleanMachinePath", json!({ "entries": [classic[0]] })).await;
        assert_eq!((r["removed"].clone(), r["entries"].as_array().unwrap().len()), (json!([]), 3), "{r}");
        assert!(fails("env.cleanMachinePath", json!({ "entries": [classic[0], foreign[1]] })).await.contains("nothing was changed"));
        assert!(fails("env.cleanMachinePath", json!({ "entries": [r"C:\Tools\gone"] })).await.contains("nothing was changed"), "never EnvKit's, and not there");
        assert_eq!(std::fs::read_to_string(target.join("machine.path")).unwrap(), before);
        let r = call("env.cleanMachinePath", json!({ "entries": [classic[0], classic[1], classic[3], classic[4]] })).await;
        assert_eq!((r["removed"].as_array().unwrap().len(), r["entries"].clone()), (3, json!([])), "{r}");
        assert_eq!(std::fs::read_to_string(target.join("machine.path")).unwrap(), foreign.join(";"));
    } else {
        assert_eq!(call("env.machinePath", json!({})).await, json!({ "supported": false, "entries": [] }));
    }
}

/// A Packagist stand-in: `/p2/<pkg>.json` lists v9.0.0, a 9.1.0 release candidate and 8.4.0,
/// except wp-cli/wp-cli, which is a 404.
fn groupc_packagist() -> u16 {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            use std::io::{Read, Write};
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or_default().to_string();
            let pkg = path.trim_start_matches("/p2/").trim_end_matches(".json").to_string();
            let (status, body) = if pkg == "wp-cli/wp-cli" { ("404 Not Found", "{}".to_string()) } else { ("200 OK", json!({ "packages": { pkg: [{ "version": "v9.0.0" }, { "version": "9.1.0-RC1" }, { "version": "8.4.0" }] } }).to_string()) };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    port
}

/// Composer-global tools with a fake PHP and composer, Node's package managers with a fake
/// EnvKit Node (and npm-cli.js), then config export and import into a second daemon.
async fn groupc_tools_round() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = groupb_setup(tmp.path());
    // A fake PHP the daemon lists (php-fpm8.4) with its CLI next to it; never run.
    let php = home.join("phpdist").join("sbin");
    std::fs::create_dir_all(&php).unwrap();
    std::fs::write(php.join("php-fpm8.4"), "").unwrap();
    std::fs::write(php.join(if cfg!(windows) { "php.exe" } else { "php" }), "").unwrap();
    // The fake composer first on the daemon's PATH (a .bat on Windows, as Composer installs).
    let fakebin = home.join("fakebin");
    groupc_fake(&fakebin, "composer");
    if cfg!(windows) {
        std::fs::write(fakebin.join("composer.bat"), "@\"%~dp0composer.exe\" %*\r\n").unwrap();
    }
    // EnvKit's own Node 22.11.0 (the fake) with npm-cli.js where Node ships it.
    let node_root = data.join("services").join("nodejs").join("22.11.0");
    let node_dir = if cfg!(windows) { node_root.clone() } else { node_root.join("bin") };
    groupc_fake(&node_dir, "node");
    let npm = if cfg!(windows) { node_root.join("node_modules").join("npm") } else { node_root.join("lib").join("node_modules").join("npm") };
    std::fs::create_dir_all(npm.join("bin")).unwrap();
    std::fs::write(npm.join("bin").join("npm-cli.js"), "").unwrap();
    std::fs::write(npm.join("package.json"), r#"{"version":"10.9.0"}"#).unwrap();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "nodejs": { "version": "22.11.0", "path": node_root, "installedAt": "2026-11-08T00:00:00.000Z" } }).to_string()).unwrap();
    std::fs::write(node_dir.join("eexist-once"), "").unwrap();
    let path = std::env::join_paths(std::iter::once(fakebin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()))).unwrap();
    let packagist = format!("http://127.0.0.1:{}", groupc_packagist());
    let (_daemon, c) = spawn_env(&data, &home, &[("ENVKIT_PHP_FPM_DIR", &php), ("PATH", Path::new(&path)), ("ENVKIT_PACKAGIST_URL", Path::new(&packagist)), ("ENVKIT_COMPOSER_IDLE_SECS", Path::new("8"))]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let composer_home = home.join("composer-home");
    let vendor_bin = composer_home.join("vendor").join("bin").to_string_lossy().into_owned();

    // ---- composerGlobal
    let list = call("composerGlobal.list", json!({})).await;
    assert_eq!(list.as_array().unwrap().iter().map(|t| (t["id"].as_str().unwrap(), t["installed"].as_bool().unwrap())).collect::<Vec<_>>(), vec![("laravel", false), ("statamic", false), ("wp", false)]);
    assert_eq!(list[0]["dir"], json!(vendor_bin));
    let r = call("composerGlobal.run", json!({ "id": "laravel", "action": "install", "opId": "c-1" })).await;
    assert_eq!((r["installed"].clone(), r["version"].clone(), r["command"].clone()), (json!(true), json!("5.12.0"), json!("laravel")), "{r}");
    let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!((lines[0], *lines.last().unwrap()), ("Running composer global require laravel/installer…", "Laravel installer installed."), "{lines:?}");
    assert!(lines.contains(&"Using version ^5.12.0 for laravel/installer"), "{lines:?}");
    // Composer's folder, then PHP's, first on its PATH.
    let seen = std::fs::read_to_string(composer_home.join("last-path.txt")).unwrap();
    let first: Vec<PathBuf> = std::env::split_paths(&seen).take(2).collect();
    assert_eq!(first, vec![fakebin.clone(), php.clone()], "{seen}");
    let wp = call("composerGlobal.run", json!({ "id": "wp", "action": "install" })).await;
    assert_eq!(wp["version"], "2.12.0", "the version wp prints (wp-cli/wp-cli), not the bundle's");
    let info = call("env.info", json!({})).await;
    let global = info["candidates"].as_array().unwrap().iter().find(|c| c["id"] == "laravel:bin").cloned().unwrap();
    assert_eq!((global["label"].clone(), global["path"].clone()), (json!("Laravel installer, WP-CLI"), json!(vendor_bin)), "{info}");
    std::fs::write(composer_home.join("fail-next"), "").unwrap();
    let e = c.call("composerGlobal.run", json!({ "id": "statamic", "action": "install" })).await.unwrap_err().message;
    assert!(e.starts_with("composer exited with code 2: ") && e.contains("Your requirements could not be resolved to an installable set of packages."), "{e}");
    // A Composer that goes quiet (a stalled download) is stopped after the idle limit (8 s here,
    // 5 minutes in the app) with a message, its process gone, and the tool not installed.
    std::fs::write(composer_home.join("hang-next"), "").unwrap();
    let t = Instant::now();
    let e = c.call("composerGlobal.run", json!({ "id": "statamic", "action": "install" })).await.unwrap_err().message;
    assert_eq!(e, "Composer printed nothing for 8 seconds and was stopped — check your internet connection or network proxy, then retry the Statamic CLI.");
    assert!(t.elapsed() < Duration::from_secs(40), "{:?}", t.elapsed());
    let hung: u32 = std::fs::read_to_string(composer_home.join("hang-pid.txt")).unwrap().trim().parse().unwrap();
    until("the stuck composer to be stopped", || !groupc_alive(hung)).await;
    assert_eq!(call("composerGlobal.list", json!({})).await[1]["installed"], false);
    let latest = call("composerGlobal.latest", json!({ "force": true })).await;
    assert_eq!(latest[0], json!({ "id": "laravel", "latest": "9.0.0", "updateAvailable": true }), "{latest}");
    assert_eq!(latest[1], json!({ "id": "statamic", "latest": "9.0.0", "updateAvailable": false }), "not installed");
    assert_eq!(latest[2]["error"], "Packagist returned HTTP 404 for wp-cli/wp-cli", "{latest}");
    let gone = call("composerGlobal.run", json!({ "id": "laravel", "action": "remove" })).await;
    assert_eq!((gone["installed"].clone(), gone["progress"].as_array().unwrap().last().cloned()), (json!(false), Some(json!("Laravel installer removed."))), "{gone}");

    // ---- laravel.* (Electron's envkit:laravel:status / install / progress): the installer alone,
    // its Composer lines live with the opId and in the answer.
    let laravel_exe = composer_home.join("vendor").join("bin").join(if cfg!(windows) { "laravel.bat" } else { "laravel" });
    assert_eq!(call("laravel.status", json!({})).await, json!({ "installed": false, "dir": vendor_bin, "exePath": laravel_exe }));
    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let ev = Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();
    let r = ev.call("laravel.install", json!({ "opId": "lv-1" })).await.unwrap_or_else(|e| panic!("laravel.install: {}", e.message));
    let lines: Vec<String> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
    assert_eq!((lines[0].as_str(), lines.last().unwrap().as_str()), ("Running composer global require laravel/installer…", "Laravel installer installed."), "{lines:?}");
    assert!(lines.iter().any(|l| l == "Using version ^5.12.0 for laravel/installer"), "{lines:?}");
    assert_eq!((r["installed"].clone(), r["dir"].clone(), r["exePath"].clone()), (json!(true), json!(vendor_bin), json!(laravel_exe)), "{r}");
    let mut live = vec![];
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == "lv-1" {
            assert_eq!(e["data"]["op"], "laravel.install", "{e}");
            live.push(e["data"]["message"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(live, lines, "every line went out live, in order");
    assert_eq!(call("laravel.status", json!({})).await["installed"], true);
    call("composerGlobal.run", json!({ "id": "laravel", "action": "remove" })).await;

    // ---- MCP install_dev_tool / dev_tools_status for the Composer-global CLIs: Electron's
    // control-server.ts answers each tool's status, without the progress lines.
    let r = call("install_dev_tool", json!({ "tool": "laravel-installer" })).await;
    assert_eq!(r, json!({ "installed": true, "dir": vendor_bin, "exePath": laravel_exe }));
    let r = call("install_dev_tool", json!({ "tool": "statamic-cli" })).await;
    assert_eq!((r["id"].clone(), r["installed"].clone(), r["command"].clone(), r.get("progress").is_none()), (json!("statamic"), json!(true), json!("statamic"), true), "{r}");
    let r = call("install_dev_tool", json!({ "tool": "wp-cli" })).await;
    assert_eq!((r["id"].clone(), r["installed"].clone(), r["version"].clone(), r.get("progress").is_none()), (json!("wp"), json!(true), json!("2.12.0"), true), "{r}");
    let tools = call("dev_tools_status", json!({})).await;
    assert_eq!(tools["laravelInstaller"], json!({ "installed": true, "dir": vendor_bin, "exePath": laravel_exe }), "{tools}");
    assert_eq!(tools["composerGlobalTools"], call("composerGlobal.list", json!({})).await, "{tools}");
    let installed: Vec<bool> = tools["composerGlobalTools"].as_array().unwrap().iter().map(|t| t["installed"].as_bool().unwrap()).collect();
    assert_eq!(installed, [true, true, true], "{tools}");
    for id in ["laravel", "statamic", "wp"] {
        call("composerGlobal.run", json!({ "id": id, "action": "remove" })).await;
    }

    // ---- node package managers
    let node_dir_s = node_dir.to_string_lossy().into_owned();
    let pm = call("node.pmStatus", json!({})).await;
    assert_eq!((pm["nodeDir"].clone(), pm["nodeVersion"].clone(), pm["corepack"].clone()), (json!(node_dir_s), json!("22.11.0"), json!(false)), "{pm}");
    assert_eq!((pm["tools"][0]["available"].clone(), pm["tools"][0]["version"].clone()), (json!(true), json!("10.9.0")), "{pm}");
    assert_ne!(pm["tools"][1]["source"], "global", "{pm}");
    let r = call("node.pmInstall", json!({ "pm": "pnpm", "opId": "pm-1" })).await;
    let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert!(lines.contains(&"npm error code EEXIST") && lines.contains(&"Replacing an existing shim (--force)…"), "{lines:?}");
    assert_eq!(r["output"], "added 1 package in 1s", "{r}");
    let pm = call("node.pmStatus", json!({})).await;
    assert_eq!((pm["tools"][1]["source"].clone(), pm["tools"][1]["version"].clone()), (json!("global"), json!("10.20.0")), "{pm}");
    assert_eq!(pm["pmPath"], json!({ "dir": node_dir_s, "onPath": false, "addable": true }), "{pm}");
    let added = call("node.pmAddToPath", json!({})).await;
    assert_eq!(added["pmPath"]["onPath"], true, "{added}");
    assert!(groupc_persisted(&home).contains(&node_dir_s));
    assert!(call("settings.general", json!({})).await["path_env_selected"].as_array().unwrap().contains(&json!("nodejs:bin")));

    // ---- config export
    let projects = data.join("projects");
    std::fs::create_dir_all(projects.join("shop")).unwrap();
    call("sites.add", json!({ "name": "shop", "root": projects.join("shop") })).await;
    call("cron.save", json!({ "id": "job1", "name": "Nightly", "schedule": "0 3 * * *", "command": "echo hi", "site": "shop" })).await;
    call("settings.save", json!({ "patch": { "general": { "start_minimized": true } } })).await;
    let file = tmp.path().join("envkit-config.envkit.json");
    // Outside the home folder the op writes only a path the user confirmed; the window
    // sends confirm with the path of its Save dialog.
    let e = c.call("portable.export", json!({ "path": file })).await.unwrap_err();
    assert!(e.message.contains("outside your home folder") && !file.exists(), "{}", e.message);
    assert_eq!(call("portable.export", json!({ "path": file, "confirm": true })).await, json!({ "ok": true, "path": file }));
    let in_home = home.join("envkit-config.envkit.json");
    assert_eq!(call("portable.export", json!({ "path": in_home })).await, json!({ "ok": true, "path": in_home }));
    assert!(c.call("portable.export", json!({ "path": "relative.json" })).await.unwrap_err().message.contains("is not an absolute path"));
    let mut exp: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((exp["schema"].clone(), exp["services"].clone()), (json!(1), json!([{ "id": "nodejs", "version": "22.11.0" }])), "{exp}");
    assert_eq!((exp["sites"][0]["name"].clone(), exp["sites"][0]["rel"].clone()), (json!("shop"), json!("shop")), "{exp}");
    assert_eq!(exp["cron"], json!([{ "name": "Nightly", "schedule": "0 3 * * *", "command": "echo hi", "site": "shop", "enabled": true }]));
    assert_eq!(exp["config"]["general"]["start_minimized"], true);
    assert!(exp["config"]["general"].get("path_env_selected").is_none(), "machine paths never travel");

    // ---- config import, into a second daemon: the service is on disk, one site folder is
    // missing, the other comes with a group and a proxy route.
    let tmp2 = tempfile::tempdir().unwrap();
    let (data2, home2) = groupb_setup(tmp2.path());
    // An installed Node.js is a folder that holds node (engine::node_version_installed).
    let node2 = data2.join("services").join("nodejs").join("22.11.0");
    let node_bin = if cfg!(windows) { node2.join("node.exe") } else { node2.join("bin").join("node") };
    std::fs::create_dir_all(node_bin.parent().unwrap()).unwrap();
    std::fs::write(&node_bin, b"").unwrap();
    std::fs::create_dir_all(data2.join("projects").join("shop")).unwrap();
    exp["sites"][0]["group"] = json!("Clients");
    exp["sites"][0]["proxy_routes"] = json!([{ "path": "/api", "port": 3001 }]);
    exp["sites"].as_array_mut().unwrap().push(json!({ "name": "gone", "rel": "gone" }));
    std::fs::write(&file, exp.to_string()).unwrap();
    let (_d2, c2) = spawn(&data2, &home2).await;
    let r = c2.call("portable.import", json!({ "path": file, "opId": "imp-1" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(
        (r["alreadyInstalled"].clone(), r["installedServices"].clone(), r["addedSites"].clone(), r["skippedSites"].clone(), r["addedCron"].clone(), r["errors"].clone()),
        (json!(["nodejs 22.11.0"]), json!([]), json!(["shop"]), json!(["gone"]), json!(["Nightly"]), json!([])),
        "{r}"
    );
    assert_eq!(r["progress"], json!(["Applying settings…"]), "{r}");
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data2.join("sites.json")).unwrap()).unwrap();
    assert_eq!((sites[0]["group"].clone(), sites[0]["proxy_routes"][0]["port"].clone()), (json!("Clients"), json!(3001)), "{sites}");
    let jobs = c2.call("cron.list", json!({})).await.unwrap();
    assert_eq!((jobs[0]["name"].clone(), jobs[0]["site"].clone(), jobs[0]["enabled"].clone()), (json!("Nightly"), json!("shop"), json!(false)), "{jobs}");
    assert_eq!(r["switchedOff"], json!(["Nightly"]), "what would run a command arrives switched off: {r}");
    assert_eq!(c2.call("settings.general", json!({})).await.unwrap()["start_minimized"], true);
    std::fs::write(&file, r#"{"schema":5}"#).unwrap();
    assert_eq!(c2.call("portable.import", json!({ "path": file })).await.unwrap_err().message, "This config was exported by a newer EnvKit (schema 5). Update EnvKit and try again.");
}

/// Whether `/usr/bin/footprint` measures this test process within 5 s (the engine's limit).
pub fn footprint_answers() -> bool {
    let Ok(mut child) = std::process::Command::new("/usr/bin/footprint")
        .args(["-f", "bytes", "--noCategories", "-p", &std::process::id().to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                eprintln!("footprint did not answer within 5 s on this machine: the Monitor reports rss");
                return false;
            }
        }
    }
}

/// A GET through a real HTTP client (ureq): (status, headers as lowercase "name: value" lines, body).
pub fn http_fetch(url: &str) -> (u16, String, Vec<u8>) {
    use std::io::Read;
    let resp = match ureq::get(url).timeout(Duration::from_secs(10)).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{url}: {e}"),
    };
    let status = resp.status();
    let head = resp.headers_names().iter().map(|n| format!("{n}: {}", resp.header(n).unwrap_or(""))).collect::<Vec<_>>().join("\n").to_lowercase();
    let mut body = Vec::new();
    resp.into_reader().read_to_end(&mut body).unwrap();
    (status, head, body)
}

/// One raw HTTP/1.1 GET with a forged Host header (a client sets Host from the URL): the status.
pub fn http_status_with_host(port: u16, path: &str, host: &str) -> u16 {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(c, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).unwrap();
    String::from_utf8_lossy(&out).split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(&out)))
}

/// Databases → ER diagram → Open in browser: db.schemaOpen returns a one-time link to EnvKit's
/// local diagram server; the page, its script, the token's data (once), the tool and its assets
/// come back over real HTTP, and another Host is refused.
async fn erd_open_round(c: &Client, engine: &str, dialect: &str) {
    let r = c.call("db.schemaOpen", json!({ "engine": engine, "database": "shop", "theme": "light" })).await.unwrap_or_else(|e| panic!("db.schemaOpen: {}", e.message));
    let url = r["url"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap_or_else(|| panic!("{url}"));
    let (port, path) = rest.split_once('/').unwrap();
    let port: u16 = port.parse().unwrap();
    // ENVKIT_ERD_PORT (spawn_env) keeps test daemons off the real app's port.
    assert_ne!(port, envkit_core::databases::erd_server::PREFERRED_PORT);
    let path = format!("/{path}");
    let token = path.strip_prefix("/open/").unwrap();
    assert!(token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()), "{url}");
    assert!(url.len() < 100, "the schema stays out of the link: {url}");
    let base = format!("http://127.0.0.1:{port}");

    let (st, head, body) = http_fetch(&url);
    let page = String::from_utf8_lossy(&body);
    assert_eq!(st, 200, "{head}");
    for h in ["content-type: text/html", "x-content-type-options: nosniff", "x-frame-options: deny", "cross-origin-resource-policy: same-origin", "cache-control: no-store", "content-security-policy: default-src 'none'; script-src 'self'", "frame-ancestors 'none'"] {
        assert!(head.contains(h), "{h}: {head}");
    }
    assert!(page.contains(r#"<script src="/envkit-open.js">"#), "{page}");

    let (st, head, js) = http_fetch(&format!("http://localhost:{port}/envkit-open.js"));
    assert_eq!(st, 200);
    assert!(head.contains("content-type: text/javascript") && head.contains("nosniff"), "{head}");
    assert!(String::from_utf8_lossy(&js).contains("location.replace('/index.html#s=' + payload)"));

    // Another site's page (DNS rebinding) can't read it.
    assert_eq!(http_status_with_host(port, &format!("{path}/data"), &format!("rebind.example:{port}")), 403);
    let (st, head, data) = http_fetch(&format!("{url}/data"));
    assert_eq!(st, 200, "{head}");
    assert!(head.contains("content-type: application/json") && head.contains("no-store"), "{head}");
    let d: Value = serde_json::from_slice(&data).unwrap();
    let sql = d["sql"].as_str().unwrap_or_else(|| panic!("{d}"));
    assert!(sql.contains("erd_author") && sql.contains("erd_book") && !sql.contains("kept-out") && !sql.contains('\r'), "{sql}");
    let name = format!("shop ({})", if dialect == "mysql" { "MySQL" } else { "PostgreSQL" });
    assert_eq!((d["dialect"].as_str(), d["key"].as_str(), d["name"].as_str(), d["theme"].as_str()), (Some(dialect), Some(format!("{engine}:shop").as_str()), Some(name.as_str()), Some("light")), "{d}");
    // Single use.
    assert_eq!(http_fetch(&format!("{url}/data")).0, 410);

    let (st, head, index) = http_fetch(&format!("{base}/index.html"));
    let index = String::from_utf8_lossy(&index).into_owned();
    assert_eq!(st, 200);
    assert!(head.contains("content-type: text/html") && head.contains("nosniff"), "{head}");
    assert!(index.contains("Content-Security-Policy") && index.contains("script-src 'self'"), "the tool keeps its own CSP");
    let asset = index.split("src=\"./").nth(1).and_then(|s| s.split('"').next()).unwrap_or_else(|| panic!("{index}"));
    let (st, head, _) = http_fetch(&format!("{base}/{asset}"));
    assert!(st == 200 && head.contains("content-type: text/javascript"), "{asset}: {head}");
    assert_eq!(http_status_with_host(port, "/../Cargo.toml", &format!("127.0.0.1:{port}")), 404);
    // The same server answers the next open (started once per daemon); "mysql" (the Databases
    // page's name) lands on MariaDB's entry.
    let alias = if engine == "mariadb" { "mysql" } else { engine };
    let again = c.call("db.schemaOpen", json!({ "engine": alias, "database": "shop" })).await.unwrap();
    let again = again["url"].as_str().unwrap();
    assert!(again.starts_with(&format!("{base}/open/")), "{again}");
    let d: Value = serde_json::from_slice(&http_fetch(&format!("{again}/data")).2).unwrap();
    assert_eq!((d["key"].as_str(), d["theme"].as_str()), (Some(format!("{engine}:shop").as_str()), Some("dark")), "{d}");
}
