//! Taking over an EnvKit (Electron) install: migration.detect / migration.adopt, then a daemon
//! started the normal way (no ENVKIT_DATA_DIR, the data-dir pointer only) on the Electron data.
//!
//! The install is tests/fixtures/electron-install, written by the Electron app's own
//! code: config.toml, sites.json, cron.json, certs/, the
//! PATH block and env-paths.json, the `envkit` launcher, the hosts block. `@ROOT@` in it is this
//! test's folder. Nothing outside the test folder is read or written: the Electron base, the
//! pointer, HOME, the PATH target and (Windows) the Run key are all test seams.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn fixture() -> PathBuf {
    // The packed Windows run has fixtures next to the test executables.
    let packed = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("fixtures").join("electron-install");
    if packed.is_dir() {
        return packed;
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../envkit-core/tests/fixtures/electron-install")
}

/// The empty folders Electron's code left in the install (git keeps no empty folder, so a fresh
/// checkout lacks them; the test passed only in the copy that made the fixture).
const EMPTY_DIRS: [&str; 9] = ["base/envkit/generated", "base/envkit/projects", "base/envkit/run", "base/envkit/logs/redis", "base/envkit/logs/sites", "base/envkit/logs/postgres", "base/envkit/logs/nginx", "base/envkit/logs/mysql", "base/envkit/services/.cache"];

/// Copies the fixture to `to`, `@ROOT@` replaced by `to` (forward slashes, as the fixture has),
/// with Electron's empty folders.
fn materialize_install(from: &Path, to: &Path, root: &str) {
    materialize(from, to, root);
    for d in EMPTY_DIRS {
        std::fs::create_dir_all(to.join(d)).unwrap();
    }
}

fn materialize(from: &Path, to: &Path, root: &str) {
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&dst).unwrap();
            materialize(&e.path(), &dst, root);
        } else {
            let bytes = std::fs::read(e.path()).unwrap();
            let out = match String::from_utf8(bytes.clone()) {
                Ok(t) => t.replace("@ROOT@", root).into_bytes(),
                Err(_) => bytes,
            };
            std::fs::write(&dst, out).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(e.path()).unwrap().permissions().mode();
                std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
    }
}

fn snapshot(dir: &Path, rel: &str) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let p = dir.join(rel);
    if p.is_dir() {
        for e in std::fs::read_dir(&p).unwrap() {
            let name = format!("{rel}/{}", e.unwrap().file_name().to_string_lossy());
            out.extend(snapshot(dir, &name));
        }
    } else if p.is_file() {
        out.insert(rel.to_string(), std::fs::read(&p).unwrap());
    }
    out
}

/// A stand-in for the running Electron app: answers `GET /status` on the port it puts in
/// `<data>/wake.json` (probeAppRunning's test), until dropped.
struct FakeElectron {
    wake: PathBuf,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    port: u16,
}
impl FakeElectron {
    fn start(data: &Path) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        l.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        std::thread::spawn(move || {
            while !s.load(std::sync::atomic::Ordering::SeqCst) {
                match l.accept() {
                    Ok((mut c, _)) => {
                        c.set_nonblocking(false).unwrap();
                        let mut buf = [0u8; 512];
                        let _ = c.read(&mut buf);
                        let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
        });
        let wake = data.join("wake.json");
        std::fs::write(&wake, format!("{{\n  \"port\": {port}\n}}")).unwrap();
        Self { wake, stop, port }
    }
}
impl Drop for FakeElectron {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.wake);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Windows: a throwaway Run key holding Electron's login item (ENVKIT_REG_ROOT), removed on drop.
#[cfg(windows)]
struct RunKey(String);
#[cfg(windows)]
impl RunKey {
    fn with_electron_item() -> Self {
        let root = format!(r"HKCU\Software\EnvKitW17Test\{}", std::process::id());
        // Electron's default name, the same command under another name (an AppUserModelID set
        // elsewhere), and an unrelated program that must stay.
        for (name, data) in [("electron.app.EnvKit", r#""C:\Program Files\EnvKit\EnvKit.exe""#), ("com.envkit.app", r#""C:\Users\me\AppData\Local\Programs\EnvKit\EnvKit.exe""#), ("Other", r#""C:\Tools\other.exe" --tray"#)] {
            let o = std::process::Command::new("reg.exe").args(["add", &format!(r"{root}\Run"), "/v", name, "/t", "REG_SZ", "/d", data, "/f"]).output().unwrap();
            assert!(o.status.success(), "{o:?}");
        }
        Self(root)
    }
    fn has(&self, name: &str) -> bool {
        std::process::Command::new("reg.exe").args(["query", &format!(r"{}\Run", self.0), "/v", name]).output().unwrap().status.success()
    }
}
#[cfg(windows)]
impl Drop for RunKey {
    fn drop(&mut self) {
        let _ = std::process::Command::new("reg.exe").args(["delete", &self.0, "/f"]).output();
        let _ = std::process::Command::new("reg.exe").args(["delete", r"HKCU\Software\EnvKitW17Test", "/f"]).output();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_electron_install_is_taken_over_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy().replace('\\', "/");
    materialize_install(&fixture(), tmp.path(), &root);
    let base = tmp.path().join("base");
    let electron = base.join("envkit");
    let home = tmp.path().join("home");
    // The official build takes Electron's PATH block over under the same markers; this test build has
    // its own (identity.rs), so the profiles get those.
    #[cfg(not(windows))]
    for f in [".zprofile", ".zshrc", ".profile"] {
        use envkit_core::os::env_path::{BLOCK_BEGIN, BLOCK_END};
        use envkit_core::base::identity::OFFICIAL_IDENTITY as O;
        let text = std::fs::read_to_string(home.join(f)).unwrap();
        std::fs::write(home.join(f), text.replace(O.path_begin, BLOCK_BEGIN).replace(O.path_end, BLOCK_END)).unwrap();
    }
    // Windows: the Windows launcher Electron writes there, and env-paths.json + the user PATH as
    // syncWindowsUserPath leaves them (native paths; the PATH target file stands in for the registry).
    #[cfg(windows)]
    let path_target = tmp.path().join("path-target");
    #[cfg(windows)]
    {
        std::fs::remove_file(electron.join("bin").join("envkit")).unwrap();
        for f in ["envkit", "envkit.cmd"] {
            std::fs::copy(tmp.path().join("windows-bin").join(f), electron.join("bin").join(f)).unwrap();
        }
        let batch = [electron.join("bin").to_string_lossy().to_string(), electron.join("services").join("php").join("8.4.1").to_string_lossy().to_string()];
        std::fs::write(electron.join("env-paths.json"), serde_json::to_string_pretty(&json!({ "paths": batch })).unwrap()).unwrap();
        std::fs::create_dir_all(&path_target).unwrap();
        std::fs::write(path_target.join("user.path"), format!("{};{};C:\\Windows", batch[0], batch[1])).unwrap();
    }
    #[cfg(windows)]
    let run_key = RunKey::with_electron_item();
    let kept = ["sites.json", "cron.json", "certs", "share.json", "analytics.json"];
    let before: BTreeMap<String, Vec<u8>> = kept.iter().flat_map(|k| snapshot(&electron, k)).collect();
    let config_before = std::fs::read_to_string(electron.join("config.toml")).unwrap();
    let launcher_file = electron.join("bin").join(if cfg!(windows) { "envkit.cmd" } else { "envkit" });
    let launcher_before = std::fs::read(&launcher_file).unwrap();

    let next_data = tmp.path().join("next-data");
    let pointer = tmp.path().join("envkit.datadir");
    let cli = common::bin("envkit", env!("CARGO_BIN_EXE_envkit"));
    let mut env: Vec<(&str, PathBuf)> = vec![
        ("ENVKIT_DEV_AS_INSTALLED", PathBuf::from("1")),
        ("ENVKIT_ELECTRON_BASE", base.clone()),
        ("ENVKIT_ELECTRON_INSTALL_DIR", tmp.path().join("no-install")),
        ("ENVKIT_DATADIR_POINTER", pointer.clone()),
        ("ENVKIT_CLI", cli.clone()),
    ];
    #[cfg(windows)]
    env.push(("ENVKIT_REG_ROOT", PathBuf::from(&run_key.0)));
    #[cfg(windows)]
    env.push(("ENVKIT_PATH_TARGET", path_target.clone()));
    #[cfg(not(windows))]
    env.push(("ENVKIT_PATH_TARGET", home.clone()));
    let env_ref = |extra: &[(&'static str, PathBuf)]| -> Vec<(&'static str, PathBuf)> { env.iter().cloned().chain(extra.iter().cloned()).collect() };

    // 1. A fresh preview install sees the Electron one, read-only.
    let a_env = env_ref(&[]);
    let a_pairs: Vec<(&str, &Path)> = a_env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (daemon_a, a) = common::spawn_env(&next_data, &home, &a_pairs).await;
    let d = a.call("migration.detect", json!({})).await.unwrap();
    assert_eq!((d["found"].clone(), d["source"].clone(), d["adopted"].clone(), d["running"].clone(), d["launcher"].clone()), (json!(true), json!("default"), json!(false), json!(false), json!("electron")), "{d}");
    assert_eq!(Path::new(d["dataDir"].as_str().unwrap()), electron.as_path(), "{d}");
    for k in ["config.toml", "sites.json", "services", "certs", "cron.json", "share.json", "analytics.json", "env-paths.json"] {
        assert_eq!(d["contents"][k], json!(true), "{k}: {d}");
    }
    let thumb = d["caThumbprint"].as_str().unwrap().to_string();
    assert_eq!(thumb.len(), 40, "{d}");
    assert_eq!(Some(thumb.clone()), envkit_core::app::migration::ca_thumbprint(&electron));
    #[cfg(windows)]
    assert_eq!(d["loginItem"]["names"], json!(["electron.app.EnvKit", "com.envkit.app"]), "{d}");

    // 2. Refused while the Electron app runs on that folder (its wake server answers).
    {
        let _running = FakeElectron::start(&electron);
        assert_eq!(a.call("migration.detect", json!({})).await.unwrap()["running"], true);
        let e = a.call("migration.adopt", json!({})).await.unwrap_err();
        assert!(e.message.contains("is running on that data directory"), "{}", e.message);
        assert!(!pointer.exists(), "nothing written while it runs");
    }

    // 3. Adopted: pointer at the Electron folder, launcher runs this build's CLI, login item handed over.
    let r = a.call("migration.adopt", json!({})).await.unwrap();
    assert_eq!((r["ok"].clone(), r["changed"].clone()), (json!(true), json!(true)), "{r}");
    assert_eq!(Path::new(std::fs::read_to_string(&pointer).unwrap().trim()), electron.as_path());
    let launcher = std::fs::read_to_string(electron.join("bin").join(if cfg!(windows) { "envkit.cmd" } else { "envkit" })).unwrap();
    assert!(!launcher.contains("ELECTRON_RUN_AS_NODE") && launcher.contains(&*cli.to_string_lossy()), "{launcher}");
    #[cfg(windows)]
    {
        assert_eq!(r["electronLoginItemRemoved"], true, "{r}");
        assert!(!run_key.has("electron.app.EnvKit") && !run_key.has("com.envkit.app"), "Electron's Run values are gone");
        assert!(run_key.has("Other"), "an unrelated Run value stays");
        let twin = std::fs::read_to_string(electron.join("bin").join("envkit")).unwrap();
        assert!(twin.starts_with("#!/bin/sh\n") && !twin.contains("ELECTRON_RUN_AS_NODE"), "{twin}");
    }
    let launched = std::process::Command::new(electron.join("bin").join(if cfg!(windows) { "envkit.cmd" } else { "envkit" })).arg("--version").output().unwrap();
    assert!(launched.status.success(), "the rewritten launcher runs this build's CLI: {launched:?}");
    drop(a);
    drop(daemon_a);

    // 4. The next start: no ENVKIT_DATA_DIR, the pointer leads to the Electron data.
    let b_env = env_ref(&[("ENVKIT_DATA_DIR", PathBuf::new())]);
    let b_pairs: Vec<(&str, &Path)> = b_env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (daemon_b, b) = common::spawn_env(&electron, &home, &b_pairs).await;
    let d = b.call("migration.detect", json!({})).await.unwrap();
    assert_eq!((d["adopted"].clone(), d["launcher"].clone()), (json!(true), json!("this")), "{d}");
    let again = b.call("migration.adopt", json!({})).await.unwrap();
    assert_eq!(again["changed"], false, "{again}");
    let sites = b.call("sites.list", json!({})).await.unwrap();
    assert!(sites.as_array().unwrap().iter().any(|s| s["name"] == "shop"), "Electron's site is there: {sites}");
    let cron = b.call("cron.list", json!({})).await.unwrap();
    assert!(cron.to_string().contains("php artisan backup:run"), "Electron's cron job is there: {cron}");
    let ca = b.call("ca.info", json!({})).await.unwrap();
    assert_eq!(Path::new(ca["path"].as_str().unwrap()), electron.join("certs").join("ca.crt").as_path(), "{ca}");
    assert_eq!(ca["pem"].as_str().unwrap(), std::fs::read_to_string(electron.join("certs").join("ca.crt")).unwrap(), "the same CA");

    // 5. One PATH block: Electron's batch is replaced, not added to.
    let on = b.call("env.addToPath", json!({ "ids": ["php:shims"] })).await.unwrap();
    assert_eq!(on["onPath"], json!(["php:shims"]), "{on}");
    let bin = electron.join("bin").to_string_lossy().to_string();
    #[cfg(not(windows))]
    for f in [".zprofile", ".zshrc", ".profile"] {
        let t = std::fs::read_to_string(home.join(f)).unwrap();
        assert_eq!(t.matches(envkit_core::os::env_path::BLOCK_BEGIN).count(), 1, "{f}: {t}");
        assert_eq!(t.matches(&bin).count(), 1, "{f}: {t}");
        assert!(!t.contains("services/php/8.4.1"), "Electron's last batch is pruned: {t}");
    }
    #[cfg(windows)]
    {
        let user = std::fs::read_to_string(path_target.join("user.path")).unwrap();
        let parts: Vec<&str> = user.split(';').collect();
        assert_eq!(parts.iter().filter(|p| p.eq_ignore_ascii_case(&bin)).count(), 1, "{user}");
        assert!(!user.contains("8.4.1") && parts.contains(&"C:\\Windows"), "{user}");
    }
    let managed: Value = serde_json::from_str(&std::fs::read_to_string(electron.join("env-paths.json")).unwrap()).unwrap();
    assert_eq!(managed["paths"], json!([bin]), "env-paths.json in Electron's shape: {managed}");
    drop(b);
    drop(daemon_b);

    // 6. Nothing lost: Electron's files are byte for byte the same; config.toml changed only in
    //    the PATH tick (`general.path_env_selected`) and the note that the assistants were looked at
    //    (`general.mcp_access_checked`).
    let after: BTreeMap<String, Vec<u8>> = kept.iter().flat_map(|k| snapshot(&electron, k)).collect();
    assert_eq!(before.keys().collect::<Vec<_>>(), after.keys().collect::<Vec<_>>());
    for (k, v) in &before {
        assert!(after[k] == *v, "{k} changed");
    }
    let config_after = std::fs::read_to_string(electron.join("config.toml")).unwrap();
    let gone: Vec<&str> = config_before.lines().filter(|l| !config_after.lines().any(|m| m == *l)).collect();
    let new: Vec<&str> = config_after.lines().filter(|l| !config_before.lines().any(|m| m == *l)).collect();
    // Plus the isolated PHP ports table a data dir without one gets once, as Electron's own
    // ensureIsolatedPhpPorts writes it at its start (electron_datadir pins the shape).
    let isolated = |l: &&str| *l == "[services.php.isolated_ports]" || regex_like_port_line(l);
    assert!(gone.iter().all(|l| l.starts_with("path_env_selected")), "config.toml: -{gone:?}");
    // And that AI access was decided once for the apps connected before (`mcp_access_checked`).
    assert!(new.iter().all(|l| l.starts_with("path_env_selected") || *l == "mcp_access_checked = true" || isolated(l)), "config.toml: +{new:?}");
    assert!(new.iter().any(|l| l.contains("php:shims")), "+{new:?}");
    assert!(config_after.contains("launch_on_login = true"), "the login preference carries over");
    // What Rust left, to be read with the Electron app's own readers.
    if let Some(out) = std::env::var_os("ENVKIT_PARITY_OUT") {
        let dst = Path::new(&out).join("adopted-electron");
        std::fs::create_dir_all(&dst).unwrap();
        for f in ["config.toml", "sites.json", "cron.json", "env-paths.json"] {
            std::fs::copy(electron.join(f), dst.join(f)).unwrap();
        }
    }

    // 7. Switch back: the engine's half reverses the adoption from its
    //    record. Electron's launcher text is back byte for byte, the pointer this build wrote is
    //    gone, the opt-in flag is cleared, the Run values are registered again; the data stays.
    assert!(electron.join("switch-state.json").is_file(), "the adoption left its record");
    std::fs::write(electron.join("update-channel.txt"), "next").unwrap();
    let c_env = env_ref(&[("ENVKIT_DATA_DIR", PathBuf::new())]);
    let c_pairs: Vec<(&str, &Path)> = c_env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (daemon_c, c) = common::spawn_env(&electron, &home, &c_pairs).await;
    assert_eq!(c.call("update.current", json!({})).await.unwrap()["channel"], "next");
    let u = c.call("migration.unadopt", json!({})).await.unwrap();
    assert_eq!((u["ok"].clone(), u["changed"].clone(), u["pointerRemoved"].clone()), (json!(true), json!(true), json!(true)), "{u}");
    assert!(std::fs::read(&launcher_file).unwrap() == launcher_before, "Electron's launcher is back");
    assert!(!pointer.exists() && !electron.join("update-channel.txt").exists(), "{u}");
    assert!(!electron.join("switch-state.json").exists() && electron.join("switch-state.reverted.json").is_file());
    #[cfg(windows)]
    assert!(run_key.has("electron.app.EnvKit") && run_key.has("com.envkit.app") && run_key.has("Other"), "Electron's Run values are back: {u}");
    let d = c.call("migration.detect", json!({})).await.unwrap();
    assert_eq!((d["adopted"].clone(), d["launcher"].clone()), (json!(false), json!("electron")), "{d}");
    drop(c);
    drop(daemon_c);
    let after: BTreeMap<String, Vec<u8>> = kept.iter().flat_map(|k| snapshot(&electron, k)).collect();
    for (k, v) in &before {
        assert!(after[k] == *v, "{k} changed by the switch back");
    }
}

/// `"8.3" = 9001`: one entry of services.php.isolated_ports.
fn regex_like_port_line(l: &str) -> bool {
    let Some((k, v)) = l.split_once(" = ") else { return false };
    k.len() > 2 && k.starts_with('"') && k.ends_with('"') && v.parse::<u16>().is_ok()
}

/// Linux test container only (sudo stands in for pkexec, as system_e2e): once adopted, the
/// helper writes EnvKit's own `# BEGIN envkit` block; a scratch `envkit-next` block goes.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_hosts_keep_one_block() {
    let in_container = std::env::var("ENVKIT_ELEVATE").as_deref() == Ok("sudo -n")
        && Path::new("/etc/sudoers.d/envkit-helper").exists()
        && std::env::var_os("ENVKIT_HELPER").is_some_and(|h| Path::new(&h).exists());
    if !in_container {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs the test container (sudo for envkit-helper)");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy().to_string();
    materialize_install(&fixture(), tmp.path(), &root);
    let electron = tmp.path().join("base").join("envkit");
    let home = tmp.path().join("home");
    let original = std::fs::read_to_string("/etc/hosts").unwrap();
    // Only envkit-helper may write /etc/hosts here (sudoers). Its Electron-format block for
    // shop.test must be exactly what the Electron app's hostsAdd appended in the fixture.
    let helper = std::env::var("ENVKIT_HELPER").unwrap();
    let run = |args: &[&str]| {
        let o = std::process::Command::new("sudo").arg("-n").arg(&helper).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {o:?}");
    };
    let restore = || {
        run(&["hosts-clear", "--electron-block"]);
        run(&["hosts-clear"]);
        assert_eq!(std::fs::read_to_string("/etc/hosts").unwrap(), original, "hosts file restored exactly");
    };
    let fixture_hosts = std::fs::read_to_string(tmp.path().join("hosts")).unwrap();
    let electron_tail = fixture_hosts.strip_prefix("127.0.0.1 localhost\n# a line of the user\n").unwrap();
    run(&["hosts-set", "--electron-block", "shop.test"]);
    let planted = std::fs::read_to_string("/etc/hosts").unwrap();
    assert_eq!(planted.strip_prefix(original.as_str()), Some(electron_tail), "Electron's own block shape");
    // A preview block from before the adoption, after it.
    run(&["hosts-set", "shop.test"]);
    let base = tmp.path().join("base");
    let pairs: Vec<(&str, &Path)> = vec![("ENVKIT_DEV_AS_INSTALLED", Path::new("1")), ("ENVKIT_ELECTRON_BASE", base.as_path()), ("ENVKIT_PATH_TARGET", home.as_path())];
    let (daemon, c) = common::spawn_env(&electron, &home, &pairs).await;
    // A test daemon (ENVKIT_DATA_DIR) is a scratch instance and keeps the scratch block; the
    // folder it took over is what makes it write EnvKit's own (migration::real_identity).
    let a = c.call("migration.adopt", json!({})).await.unwrap();
    assert_eq!(a["changed"], true, "{a}");
    let r = c.call("hosts.sync", json!({})).await.unwrap();
    let hosts = std::fs::read_to_string("/etc/hosts").unwrap();
    restore();
    drop(c);
    drop(daemon);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(hosts.matches("# BEGIN envkit").count(), 1, "{hosts}");
    assert!(!hosts.contains("envkit-next"), "{hosts}");
    assert_eq!(hosts.matches("shop.test").count(), 1, "{hosts}");
    assert!(hosts.starts_with(&original) && hosts.contains("# BEGIN envkit\n127.0.0.1 shop.test\n# END envkit\n"), "{hosts}");
}
