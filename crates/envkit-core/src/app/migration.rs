//! Taking over an Electron install, and handing it back.
//!
//! Since 0.34 this build IS EnvKit: it resolves the data folder exactly as the Electron app does
//! and uses the same hosts block, CA and PATH block, so the opt-in update finds everything in
//! place and nothing is copied. What is left to take over on the first start is what points at
//! the Electron EXECUTABLE: the `envkit` launcher and the login item. `adopt` does that once and
//! records what it replaced in `<data>/switch-state.json`; `unadopt` reverses it from that record
//! ("Switch back to classic EnvKit"). `migration.adopt` on another data folder (a scratch one, a
//! test's) still also writes the pointer, as "Use existing data directory" does.
//!
//! - Where the Electron data is: src/shared/paths.ts getDataDir: the `ENVKIT_DATA_DIR`-free
//!   resolution, i.e. `<base>/envkit.datadir` (the pointer), else `datadir.txt` next to the
//!   installed EnvKit.exe (the NSIS "Data directory" page), else `<base>/envkit`; `<base>` is
//!   `%LOCALAPPDATA%` whenever it is set (every OS), else `~/AppData/Local` on Windows,
//!   `~/Library/Application Support` on macOS, `$XDG_DATA_HOME` or `~/.local/share` on Linux.
//!   `ENVKIT_ELECTRON_BASE` replaces `<base>` (tests: never a real install).
//! - Whether the Electron app runs: src/cli/sleep-commands.ts probeAppRunning, the CLI's own
//!   test: `<data>/wake.json`'s port answers `GET /status` on 127.0.0.1.
//! - The `envkit` command: src/engine/php-shims.ts generateCliLauncher writes `<data>/bin/envkit`
//!   (`envkit.cmd` + an `sh` twin on Windows) running EnvKit.exe as Node. Adoption rewrites the
//!   same files to run this build's `envkit` (same folder, already on PATH: one launcher).
//! - The PATH block: the unix profiles' `# >>> envkit PATH >>>` block and `<data>/env-paths.json`
//!   are shared by both builds (env_path.rs), so a sync after adoption replaces Electron's entries
//!   instead of adding a second set.
//! - The login item: Electron's app.setLoginItemSettings registers, on Windows, the HKCU Run value
//!   `electron.app.EnvKit` (Electron's default name is the AppUserModelID, `electron.app.<name>`).
//!   Adoption removes it and carries `general.launch_on_login` (the shared config.toml) over, so
//!   this build registers its own on its next launch: one login item. Linux: Electron registers
//!   none. macOS: SMAppService items belong to the other app bundle and can't be removed from here
//!   (reported as `loginItem.macos = "electron-keeps-its-own"`).
//! - Hosts: the real app (`real_identity`) writes EnvKit's own `# BEGIN envkit` block through
//!   envkit-helper `hosts-set --electron-block`, and drops a scratch `envkit-next` block: one
//!   block. A scratch instance keeps the scratch block.
//! - The CA: `<data>/certs/ca.crt` is the same file, so it is the same CA; trust is checked by the
//!   certificate's thumbprint, as Electron's ssl-trust.ts does.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

/// Electron's Windows login item (app.setLoginItemSettings with no `name`).
pub const ELECTRON_LOGIN_ITEM: &str = "electron.app.EnvKit";
/// This build's Run value (tauri-plugin-autostart: the product name).
pub const THIS_LOGIN_ITEM: &str = "EnvKit";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
/// Files and folders an adoption must leave exactly as they were (it only adds a pointer and
/// rewrites the launcher; the daemon then reads the same files).
pub const KEPT: &[&str] = &["config.toml", "sites.json", "services", "certs", "cron.json", "share.json", "analytics.json", "env-paths.json", "wake.json", "mcp.json", "sites-ignored.json"];

/// Electron's baseDir().
pub fn electron_base() -> PathBuf {
    if let Some(b) = std::env::var_os("ENVKIT_ELECTRON_BASE").filter(|v| !v.is_empty()) {
        return PathBuf::from(b);
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(l);
    }
    let home = crate::base::paths::home_dir();
    if cfg!(windows) {
        home.join("AppData").join("Local")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share"))
    }
}

/// Where an installed EnvKit.exe may sit (its `datadir.txt` is the NSIS installer's choice):
/// `ENVKIT_ELECTRON_INSTALL_DIR` (tests), else the per-user and per-machine NSIS folders.
pub(crate) fn install_dirs() -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os("ENVKIT_ELECTRON_INSTALL_DIR").filter(|v| !v.is_empty()) {
        return vec![PathBuf::from(d)];
    }
    if !cfg!(windows) {
        return vec![];
    }
    let mut v = vec![];
    // Since 0.34 this build is installed where the Electron app was: its own folder first, as
    // data_dir::installer_choice reads it (a custom install folder is in neither default below).
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(d);
    }
    if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        v.push(PathBuf::from(l).join("Programs").join("EnvKit"));
    }
    for k in ["ProgramFiles", "ProgramW6432"] {
        if let Some(p) = std::env::var_os(k).filter(|v| !v.is_empty()) {
            v.push(PathBuf::from(p).join("EnvKit"));
        }
    }
    v
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    /// `pointer`, `datadir.txt` or `default`.
    pub source: &'static str,
}

/// The Electron app's data folder, resolved as its getDataDir does (read-only: a corrupt pointer
/// is skipped here, never moved aside; that is the Electron app's job). None when that folder
/// doesn't hold EnvKit data, and in EnvKit Dev (identity.rs), which never offers to take an installed
/// EnvKit's folder over.
pub fn find() -> Option<Found> {
    if !crate::base::identity::acts_as_installed() {
        return None;
    }
    let base = electron_base();
    let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|s| crate::app::data_dir::sanitize(&s));
    let pointed = read(&base.join("envkit.datadir")).map(|d| (d, "pointer"));
    let found = pointed
        .or_else(|| install_dirs().iter().find_map(|d| read(&d.join("datadir.txt"))).map(|d| (d, "datadir.txt")))
        .unwrap_or_else(|| (base.join("envkit"), "default"));
    let (dir, source) = found;
    looks_like_data(&dir).then_some(Found { dir, source })
}

/// data_dir::check_existing's test: config.toml, services, certs, sites.json or generated.
fn looks_like_data(dir: &Path) -> bool {
    dir.is_dir() && ["config.toml", "services", "certs", "sites.json", "generated"].iter().any(|m| dir.join(m).exists())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| crate::app::data_dir::resolve(&p.to_string_lossy()));
    let (a, b) = (canon(a), canon(b));
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// True when this build took an Electron install's data folder over (and has not handed it back).
pub fn is_adopted(current: &Path) -> bool {
    state(current).is_some()
}

/// Whether this process is the user's real EnvKit, which owns EnvKit's system identity (the
/// `# BEGIN envkit` hosts block): the official build (identity.rs) started without `ENVKIT_DATA_DIR`, or any build
/// on a folder it took over. A scratch instance (a test, a debug build, an `ENVKIT_DATA_DIR`
/// run) keeps the scratch hosts block, so it can never rewrite the real app's names (the same
/// rule as the scratch pointer in data_dir.rs).
pub fn real_identity(current: &Path) -> bool {
    state(current).is_some() || (crate::base::identity::OFFICIAL && std::env::var_os("ENVKIT_DATA_DIR").is_none_or(|v| v.is_empty()))
}

/// probeAppRunning: `wake.json`'s port answers an HTTP request on 127.0.0.1 within `timeout`.
pub fn electron_running(dir: &Path, timeout: Duration) -> bool {
    let port = std::fs::read_to_string(dir.join("wake.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.get("port").and_then(Value::as_u64))
        .filter(|p| *p > 0 && *p <= 65535);
    let Some(port) = port else { return false };
    // This build's own wake listener (an adopted folder shares wake.json): the loopback bind is
    // exclusive, so while this process holds the port the Electron app does not.
    if crate::sites::wake_server::holds_port(port as u16) {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port as u16));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, timeout) else { return false };
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    if s.write_all(b"GET /status HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    matches!(s.read(&mut buf), Ok(n) if n > 0)
}

// ── the `envkit` command ────────────────────────────────────────────────────

/// Who `<data>/bin/envkit` runs: `electron` (ELECTRON_RUN_AS_NODE), `this` (written by
/// adoption), `other`, or `none`.
pub fn launcher_owner(dir: &Path) -> &'static str {
    let bin = dir.join("bin");
    let file = if cfg!(windows) { bin.join("envkit.cmd") } else { bin.join("envkit") };
    match std::fs::read_to_string(&file) {
        Err(_) => "none",
        Ok(t) if t.contains("ELECTRON_RUN_AS_NODE") => "electron",
        Ok(t) if t.contains(LAUNCHER_MARK) => "this",
        Ok(_) => "other",
    }
}

const LAUNCHER_MARK: &str = "envkit (rust) launcher";

/// The CLI's file name in a Windows install. There the window is `EnvKit.exe` (what every
/// classic shortcut, taskbar pin and scheduled task starts), and on a case-insensitive disk that
/// is also the name `envkit.exe`: the CLI cannot be called that next to it.
pub const WINDOWS_INSTALLED_CLI: &str = "envkit-cli.exe";

/// The CLI's file name in a macOS bundle, for the same reason: the window is `EnvKit` (Squirrel.Mac
/// names the installed app after it), and `envkit` beside it is the same file on an APFS disk.
pub const MAC_BUNDLED_CLI: &str = "envkit-cli";

/// This build's `envkit` CLI: `ENVKIT_CLI`, else the CLI next to the running binary.
pub fn this_cli() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ENVKIT_CLI").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    cli_in(exe.parent()?, cfg!(windows))
}

/// The CLI in `dir`. Windows: `envkit-cli.exe` (an install), else a file whose name is exactly
/// `envkit.exe` (a cargo build): `EnvKit.exe`, which the disk also answers to, is the window.
/// Elsewhere: `envkit-cli` (a macOS bundle, whose window `EnvKit` the disk also answers to as
/// `envkit`), else a file named exactly `envkit` (Linux packages, cargo builds).
pub fn cli_in(dir: &Path, windows: bool) -> Option<PathBuf> {
    let (installed, plain) = if windows { (WINDOWS_INSTALLED_CLI, "envkit.exe") } else { (MAC_BUNDLED_CLI, "envkit") };
    let installed = dir.join(installed);
    if installed.is_file() {
        return Some(installed);
    }
    let exact = std::fs::read_dir(dir).ok()?.flatten().any(|e| e.file_name() == plain && e.path().is_file());
    exact.then(|| dir.join(plain))
}

/// renderUnixCliLauncher's shape, running this build's CLI.
pub fn render_unix_launcher(cli: &Path) -> String {
    format!("#!/bin/sh\n# {LAUNCHER_MARK}\nexec \"{}\" \"$@\"\n", cli.display())
}

/// renderWindowsCliLauncher's shape (`@echo off`, CRLF), running this build's CLI.
pub fn render_windows_launcher(cli: &Path) -> String {
    format!("@echo off\r\nrem {LAUNCHER_MARK}\r\n\"{}\" %*\r\n", crate::base::process::batch_text(&cli.to_string_lossy()))
}

/// renderWindowsCliShLauncher: the extensionless `sh` twin for Git Bash (#133), mixed path form.
pub fn render_windows_sh_launcher(cli: &Path) -> String {
    let mixed = cli.to_string_lossy().replace('\\', "/");
    format!("#!/bin/sh\n# {LAUNCHER_MARK}\nexec '{}' \"$@\"\n", mixed.replace('\'', "'\\''"))
}

/// Rewrites `<data>/bin/envkit` (and on Windows `envkit.cmd` + the twin) to run `cli`.
pub fn write_launcher(dir: &Path, cli: &Path) -> Result<PathBuf, String> {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let write = |p: PathBuf, body: String| -> Result<PathBuf, String> {
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, body).map_err(|e| format!("{}: {e}", p.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        Ok(p)
    };
    if cfg!(windows) {
        write(bin.join("envkit"), render_windows_sh_launcher(cli))?;
        write(bin.join("envkit.cmd"), render_windows_launcher(cli))
    } else {
        write(bin.join("envkit"), render_unix_launcher(cli))
    }
}

/// At the daemon's start: a launcher adoption wrote (`this`) that no longer runs this build's CLI
/// is written again. The CLI moved inside the macOS bundle (`envkit` -> `envkit-cli`),
/// and the old path then names the window on a case-insensitive disk. Some(path) when rewritten.
pub fn refresh_launcher(dir: &Path) -> Option<PathBuf> {
    if launcher_owner(dir) != "this" {
        return None;
    }
    let cli = this_cli()?;
    let want = if cfg!(windows) { render_windows_launcher(&cli) } else { render_unix_launcher(&cli) };
    let file = if cfg!(windows) { dir.join("bin").join("envkit.cmd") } else { dir.join("bin").join("envkit") };
    if std::fs::read_to_string(&file).is_ok_and(|t| t == want) {
        return None;
    }
    write_launcher(dir, &cli).ok()
}

// ── the login item ─────────────────────────────────────────────────────────

/// The Run key the login item lives in; `ENVKIT_REG_ROOT` (tests) replaces it with `<root>\Run`.
fn run_key() -> String {
    std::env::var("ENVKIT_REG_ROOT").ok().filter(|v| !v.is_empty()).map(|r| format!(r"{r}\Run")).unwrap_or_else(|| RUN_KEY.to_string())
}

#[cfg(windows)]
fn reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    crate::base::process::std_command("reg.exe").args(args).output()
}

/// Whether a Run value is the Electron app's login item: its name (`electron.app.EnvKit`), or a
/// command that starts an `EnvKit.exe` under whatever name an AppUserModelID gave it. Never the
/// value named `EnvKit`: that is this build's own login item (tauri-plugin-autostart names it
/// after the product), and in a Windows install its window is `EnvKit.exe` too. Electron names
/// its value after the AppUserModelID, never the bare product name.
pub fn is_electron_login_item(name: &str, command: &str) -> bool {
    if name == ELECTRON_LOGIN_ITEM {
        return true;
    }
    // EnvKit Dev's own (identity.rs) is not Electron's either.
    if name == THIS_LOGIN_ITEM || name == crate::base::identity::DEV_IDENTITY.name {
        return false;
    }
    let cmd = command.trim();
    let exe = match cmd.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => cmd.split_whitespace().next().unwrap_or(""),
    };
    exe.rsplit(['\\', '/']).next().is_some_and(|f| f.eq_ignore_ascii_case("EnvKit.exe"))
}

/// The Run key's values (`reg query` output: `    <name>    REG_SZ    <data>`).
pub fn parse_reg_values(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let l = l.strip_prefix("    ")?;
            let (name, rest) = l.split_once("    REG_")?;
            let (_, data) = rest.split_once("    ").unwrap_or((rest, ""));
            Some((name.to_string(), data.to_string()))
        })
        .collect()
}

/// The names of the Electron login items in the Run key (Windows; none elsewhere).
pub fn electron_login_items() -> Vec<String> {
    #[cfg(windows)]
    {
        let Ok(o) = reg(&["query", &run_key()]) else { return vec![] };
        parse_reg_values(&String::from_utf8_lossy(&o.stdout)).into_iter().filter(|(n, d)| is_electron_login_item(n, d)).map(|(n, _)| n).collect()
    }
    #[cfg(not(windows))]
    {
        let _ = run_key;
        vec![]
    }
}

fn remove_electron_login_item() -> Result<bool, String> {
    let items = electron_login_items();
    #[cfg(windows)]
    for name in &items {
        let o = reg(&["delete", &run_key(), "/v", name, "/f"]).map_err(|e| format!("reg.exe: {e}"))?;
        if !o.status.success() {
            return Err(format!("could not remove the EnvKit (Electron) login item: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
    }
    Ok(!items.is_empty())
}

fn login_item_json() -> Value {
    let macos = if cfg!(target_os = "macos") { json!("electron-keeps-its-own") } else { Value::Null };
    let items = electron_login_items();
    json!({ "electron": !items.is_empty(), "names": items, "macos": macos })
}

/// SHA-1 of a DER certificate, lowercase hex (Windows' and Electron's thumbprint).
pub fn thumbprint(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

// ── detect / adopt ─────────────────────────────────────────────────────────

/// SHA-1 thumbprint of `<dir>/certs/ca.crt` (Electron's getCertSha1Thumbprint), lowercase hex.
pub fn ca_thumbprint(dir: &Path) -> Option<String> {
    let pem = std::fs::read(dir.join("certs").join("ca.crt")).ok()?;
    let der = pem::parse(&pem).ok().filter(|p| p.tag() == "CERTIFICATE")?;
    Some(thumbprint(der.contents()))
}

/// migration.detect: what an adoption would take over, read-only.
pub fn detect(current: &Path) -> Value {
    let Some(f) = find() else {
        return json!({ "found": false, "base": electron_base(), "current": current });
    };
    let contents: serde_json::Map<String, Value> = KEPT.iter().map(|k| (k.to_string(), json!(f.dir.join(k).exists()))).collect();
    json!({
        "found": true,
        "dataDir": f.dir,
        "source": f.source,
        "current": current,
        "adopted": same_dir(&f.dir, current) && state(&f.dir).is_some(),
        "needsAdoption": same_dir(&f.dir, current) && needs_adoption(&f.dir),
        "noticeShown": state(&f.dir).is_some_and(|s| s["noticeShown"] == json!(true)),
        "channel": channel(&f.dir),
        "running": electron_running(&f.dir, Duration::from_millis(800)),
        "contents": contents,
        "caThumbprint": ca_thumbprint(&f.dir),
        "launcher": launcher_owner(&f.dir),
        "cli": this_cli(),
        "loginItem": login_item_json(),
    })
}

// ── adoption state ─────────────────────────────────────────────────────────

/// What an adoption replaced, kept in the data folder so "Switch back to classic EnvKit" reverses
/// exactly that (and so the takeover runs once). The Electron app ignores files it doesn't know.
pub const STATE_FILE: &str = "switch-state.json";
/// The state file's name after a switch back (a trail; a later adoption writes a new one).
pub const STATE_REVERTED: &str = "switch-state.reverted.json";
/// The opt-in flag both apps read: `next` = the Rust app's channel.
pub const CHANNEL_FILE: &str = "update-channel.txt";

fn launcher_files() -> &'static [&'static str] {
    if cfg!(windows) {
        &["envkit", "envkit.cmd"]
    } else {
        &["envkit"]
    }
}

/// The adoption state, when this folder was taken over and not handed back.
pub fn state(dir: &Path) -> Option<Value> {
    let t = std::fs::read_to_string(dir.join(STATE_FILE)).ok()?;
    serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok().filter(|v| v["v"] == json!(1))
}

fn write_state(dir: &Path, st: &Value) -> Result<(), String> {
    let p = dir.join(STATE_FILE);
    let body = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&p, body.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
}

/// `update-channel.txt`: `next` or `classic` (absent, empty or anything else).
pub fn channel(dir: &Path) -> &'static str {
    match std::fs::read_to_string(dir.join(CHANNEL_FILE)) {
        Ok(t) if t.trim() == "next" => "next",
        _ => "classic",
    }
}

/// True when the Electron app left this folder and this build has not taken it over yet: its
/// launcher is still Electron's, its UI state is waiting to be imported (the opt-in update wrote
/// it), or its login item is still registered. A fresh 0.34 install has none of these.
pub fn needs_adoption(dir: &Path) -> bool {
    state(dir).is_none() && looks_like_data(dir) && (launcher_owner(dir) == "electron" || dir.join("ui-state.json").is_file() || !electron_login_items().is_empty())
}

/// The Electron login items as (name, command), to put back on a switch back.
fn electron_login_item_values() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        let Ok(o) = reg(&["query", &run_key()]) else { return vec![] };
        parse_reg_values(&String::from_utf8_lossy(&o.stdout)).into_iter().filter(|(n, d)| is_electron_login_item(n, d)).collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// The sync part of migration.adopt (the engine stops its services first): refuses while the
/// Electron app runs on the folder, then records what it replaces (`switch-state.json`), rewrites
/// the launcher and hands the login item over. When this build does not run on that folder yet
/// (a scratch data folder, a moved one) it also writes the pointer. Returns what changed.
pub fn adopt(current: &Path) -> Result<Value, String> {
    let f = find().ok_or("No EnvKit (Electron) install was found on this computer.")?;
    adopt_found(&f, current, this_cli().as_deref())
}

/// What only the FIRST adoption of a classic data folder does (never a folder an earlier build
/// of this app already took over, whose `switch-state.json` is there):
/// - classic's database folders are marked as the ones that ran last (#207);
/// - classic's Redis dataset is copied into this build's Redis folder, so keys survive the
///   switch. Only here: an install adopted by an earlier beta ran Redis without persistence, and
///   importing classic's dump there later would bring back keys from the day of its switch.
///
/// Neither failing stops the adoption.
fn first_adoption_steps(dir: &Path) {
    let data = crate::base::paths::DataDir::new(dir);
    if let Err(e) = crate::services::installer::stamp_classic_roots(&data) {
        tracing::warn!("adopt: couldn't mark the databases' folders: {e}");
    }
    match crate::services::redis_data::adopt_classic(&data) {
        Ok(Some(from)) => tracing::info!("adopt: carried Redis's data of {} over", from.display()),
        Ok(None) => {}
        Err(e) => tracing::warn!("adopt: couldn't carry Redis's data over: {e}"),
    }
}

/// [`adopt`] on a known Electron data folder with a known CLI (tests pass both).
pub fn adopt_found(f: &Found, current: &Path, cli: Option<&Path>) -> Result<Value, String> {
    let same = same_dir(&f.dir, current);
    if state(&f.dir).is_some() && same {
        return Ok(json!({ "ok": true, "message": "EnvKit is already using that data directory.", "path": f.dir, "changed": false }));
    }
    if !same {
        crate::app::data_dir::check_existing(current, &f.dir)?;
    }
    if electron_running(&f.dir, Duration::from_millis(1500)) {
        return Err("EnvKit (the current app) is running on that data directory. Quit it from its tray menu, then try again.".into());
    }
    let already = state(&f.dir);
    // What is there now, before anything is replaced (kept from an earlier adoption's record
    // when there is one: the launcher on disk is then already this build's).
    let backup: serde_json::Map<String, Value> = match already.as_ref().and_then(|s| s["launcher"].as_object().cloned()) {
        Some(b) => b,
        None => launcher_files()
            .iter()
            .map(|n| (n.to_string(), std::fs::read_to_string(f.dir.join("bin").join(n)).map(Value::String).unwrap_or(Value::Null)))
            .collect(),
    };
    let owner = launcher_owner(&f.dir);
    let take_launcher = matches!(owner, "electron" | "none" | "this") && cli.is_some();
    let items = match already.as_ref().and_then(|s| s["loginItems"].as_array().cloned()) {
        Some(v) => v,
        None => electron_login_item_values().into_iter().map(|(n, c)| json!({ "name": n, "command": c })).collect(),
    };
    let st = json!({
        "v": 1,
        "from": "electron",
        "by": env!("CARGO_PKG_VERSION"),
        "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "launcher": backup,
        "launcherTaken": take_launcher || already.as_ref().is_some_and(|s| s["launcherTaken"] == json!(true)),
        "loginItems": items,
        "pointerWritten": !same || already.as_ref().is_some_and(|s| s["pointerWritten"] == json!(true)),
        "noticeShown": already.as_ref().is_some_and(|s| s["noticeShown"] == json!(true)),
    });
    // Classic ran the databases from the folders its manifest names (#207): marked as last run
    // before the state makes this folder adopted, so the first start doesn't see two copies.
    if already.is_none() {
        first_adoption_steps(&f.dir);
    }
    // The record first: a crash after it leaves something a switch back can still reverse.
    write_state(&f.dir, &st)?;
    let launcher = match (take_launcher, cli) {
        (true, Some(cli)) => Some(write_launcher(&f.dir, cli)?),
        _ => None,
    };
    let login = remove_electron_login_item()?;
    if !same {
        crate::app::data_dir::write_pointer(Some(&f.dir))?;
    }
    let message = if same { "You're on the new EnvKit. Switch back any time in Settings → Updates." } else { "Now using the existing data directory — restarting EnvKit to load it…" };
    Ok(json!({
        "ok": true,
        "message": message,
        "path": f.dir,
        "changed": true,
        "restart": !same,
        "launcher": launcher,
        "electronLoginItemRemoved": login,
    }))
}

/// The calm first-start notice was shown (once per adoption).
pub fn mark_notice_shown(dir: &Path) -> Result<(), String> {
    let Some(mut st) = state(dir) else { return Ok(()) };
    st["noticeShown"] = json!(true);
    write_state(dir, &st)
}

/// migration.unadopt (the sync part; the engine stops its services first): reverses every step of
/// [`adopt`], in reverse order, from the record it left. The data stays where it is.
/// - the pointer this build wrote is removed (never one the Electron app already had);
/// - Electron's login items are registered again (Windows Run values, name and command as saved);
/// - `<data>/bin/envkit` (+ `envkit.cmd` on Windows) get Electron's own text back, byte for byte,
///   or are removed when Electron had none; left alone when someone else rewrote them since;
/// - `update-channel.txt` is cleared (absent = classic), so the classic app stays classic;
/// - the record is renamed to `switch-state.reverted.json`.
///
/// Nothing to reverse for the hosts block, the CA and the PATH block: since 0.34 they are the
/// Electron app's own, so the classic app finds them as its own.
pub fn unadopt(dir: &Path) -> Result<Value, String> {
    // Classic reads php.ini in each PHP's install folder: its own file goes back in place of
    // EnvKit's copy (#221).
    let php_ini_restored = crate::services::php_ini::restore_classic_all(&crate::services::installer::services_dir(&crate::base::paths::DataDir::new(dir)));
    let Some(st) = state(dir) else {
        // A fresh 0.34 install that never took an Electron one over: only the channel flag.
        let _ = std::fs::remove_file(dir.join(CHANNEL_FILE));
        return Ok(json!({ "ok": true, "changed": false, "message": "This EnvKit did not take over a classic install; nothing to hand back.", "phpIniRestored": php_ini_restored }));
    };
    let mut pointer_removed = false;
    if st["pointerWritten"] == json!(true) && crate::app::data_dir::read_pointer().is_some_and(|p| same_dir(&p, dir)) {
        crate::app::data_dir::write_pointer(None)?;
        pointer_removed = true;
    }
    let mut login_restored = vec![];
    for item in st["loginItems"].as_array().cloned().unwrap_or_default() {
        let (Some(name), Some(command)) = (item["name"].as_str(), item["command"].as_str()) else { continue };
        #[cfg(windows)]
        {
            let o = reg(&["add", &run_key(), "/v", name, "/t", "REG_SZ", "/d", command, "/f"]).map_err(|e| format!("reg.exe: {e}"))?;
            if !o.status.success() {
                return Err(format!("could not restore the EnvKit (classic) login item: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
        }
        let _ = command;
        login_restored.push(name.to_string());
    }
    let mut launcher_restored = vec![];
    if st["launcherTaken"] == json!(true) && matches!(launcher_owner(dir), "this" | "none") {
        let bin = dir.join("bin");
        for (name, body) in st["launcher"].as_object().cloned().unwrap_or_default() {
            // Only the launcher's own file names, whatever the record says.
            if !launcher_files().contains(&name.as_str()) {
                continue;
            }
            let p = bin.join(&name);
            match body.as_str() {
                Some(text) => {
                    let _ = std::fs::remove_file(&p);
                    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", p.display()))?;
                    }
                }
                None => {
                    let _ = std::fs::remove_file(&p);
                }
            }
            launcher_restored.push(name);
        }
    }
    let _ = std::fs::remove_file(dir.join(CHANNEL_FILE));
    let reverted = dir.join(STATE_REVERTED);
    let _ = std::fs::remove_file(&reverted);
    std::fs::rename(dir.join(STATE_FILE), &reverted).map_err(|e| format!("{}: {e}", reverted.display()))?;
    Ok(json!({
        "ok": true,
        "changed": true,
        "message": "EnvKit handed the launcher and the login item back to classic EnvKit. Your data stays in place.",
        "path": dir,
        "launcherRestored": launcher_restored,
        "loginItemsRestored": login_restored,
        "pointerRemoved": pointer_removed,
        "phpIniRestored": php_ini_restored,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The child half of the test below: what this build finds of an Electron install.
    #[test]
    fn finds_an_electron_install_child() {
        if std::env::var_os("ENVKIT_TEST_PRINT_FOUND").is_some() {
            println!("FOUND={} BACK={}", find().is_some(), crate::app::switch_back::supported());
        }
    }

    /// EnvKit Dev, a debug run too, never offers to take an installed EnvKit's folder over or to
    /// switch back. A test (or a dev window on the installed EnvKit's own data) says so explicitly.
    #[test]
    fn only_the_official_build_or_an_explicit_test_finds_an_electron_install() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("envkit/services")).unwrap();
        let ask = |stand_in: &str| {
            let out = crate::base::process::std_command(std::env::current_exe().unwrap())
                .args(["--exact", "app::migration::tests::finds_an_electron_install_child", "--nocapture", "--test-threads=1"])
                .env("ENVKIT_TEST_PRINT_FOUND", "1")
                .env("ENVKIT_ELECTRON_BASE", tmp.path())
                .env("ENVKIT_ELECTRON_INSTALL_DIR", tmp.path().join("none"))
                .env("ENVKIT_DEV_AS_INSTALLED", stand_in)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let line = text.lines().find_map(|l| l.split_once("FOUND=").map(|(_, r)| r.trim().to_string()));
            line.unwrap_or_else(|| panic!("{text}"))
        };
        let has_classic = crate::app::switch_back::classic_manifest_name().is_some();
        let answer = |yes: bool| format!("FOUND={yes} BACK={}", yes && has_classic)[6..].to_string();
        assert_eq!(ask(""), answer(crate::base::identity::OFFICIAL));
        assert_eq!(ask("1"), answer(crate::base::identity::OFFICIAL || crate::base::seams::ENABLED));
    }

    /// The `envkit` command and `laravel.cmd` find EnvKit in a folder with cmd's own letters. (Not
    /// with other alphabets: cmd reads these two in the code page of the user's own console.)
    #[cfg(windows)]
    #[test]
    fn command_wrappers_find_envkit_in_any_folder() {
        let tmp = tempfile::tempdir().unwrap();
        for name in crate::base::process::HARD_NAMES.into_iter().filter(|n| n.is_ascii()) {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let cli = dir.join("envkit.cmd");
            std::fs::write(&cli, "@if not defined ENVKIT_LARAVEL_CLI exit 7\r\n@if exist \"%ENVKIT_LARAVEL_CLI%\" exit 7\r\n@exit 3\r\n").unwrap();
            for (file, text) in [("a.cmd", render_windows_launcher(&cli)), ("b.cmd", crate::sites::laravel_rust::render_shim_cmd(&cli, &cli, &dir.to_string_lossy()))] {
                let file = tmp.path().join(file);
                std::fs::write(&file, text).unwrap();
                assert_eq!(crate::base::process::std_shell(&crate::base::process::shell_word(&file)).status().unwrap().code(), Some(7), "{name}: {}", file.display());
            }
        }
    }

    #[test]
    fn login_items_by_name_or_command() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    OneDrive    REG_SZ    \"C:\\Program Files\\Microsoft OneDrive\\OneDrive.exe\" /background\r\n    com.envkit.app    REG_SZ    \"C:\\Program Files\\EnvKit\\EnvKit.exe\"\r\n    EnvKit    REG_SZ    C:\\Program Files\\EnvKit\\envkit-shell.exe\r\n";
        let v = parse_reg_values(out);
        assert_eq!(v.len(), 3, "{v:?}");
        let hits: Vec<&str> = v.iter().filter(|(n, d)| is_electron_login_item(n, d)).map(|(n, _)| n.as_str()).collect();
        assert_eq!(hits, vec!["com.envkit.app"]);
        assert!(is_electron_login_item(ELECTRON_LOGIN_ITEM, ""));
        assert!(!is_electron_login_item("EnvKit", r#""C:\Program Files\EnvKit\envkit-shell.exe""#), "this build's own login item");
        assert!(!is_electron_login_item("EnvKit", r#""C:\Program Files\EnvKit\EnvKit.exe""#), "this build's own login item in an install: the window is EnvKit.exe");
        assert!(!is_electron_login_item("EnvKit Dev", r#""C:\Program Files\EnvKit Dev\EnvKit.exe""#), "a development build's");
        assert!(is_electron_login_item("com.envkit.app", r#""C:\Program Files\EnvKit\EnvKit.exe" --hidden"#));
    }

    #[cfg(not(windows))]
    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if src.is_dir() {
                copy_tree(&src, &dst);
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
    }

    #[cfg(not(windows))]
    fn snapshot(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    out.insert(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap());
                }
            }
        }
        let mut out = Default::default();
        walk(dir, dir, &mut out);
        out
    }

    /// The Electron data folder of tests/fixtures/electron-install (sites, cron, certs, config),
    /// with two PHP versions and a database folder as an install has them.
    #[cfg(not(windows))]
    fn electron_fixture(tmp: &Path) -> PathBuf {
        let dir = tmp.join("envkit");
        copy_tree(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/electron-install/base/envkit"), &dir);
        for (f, body) in [
            ("services/php/8.3.14/php.ini", "memory_limit = 512M\n"),
            ("services/php/8.4.1/php.ini", "memory_limit = 256M\n"),
            ("services/php/8.4.1/php", "#!/bin/sh\n"),
            ("services/mysql/11.4.2/data/shop/db.opt", "default-character-set=utf8mb4\n"),
            ("services/mysql/11.4.2/data/shop/orders.ibd", "\u{0}\u{1}\u{2}orders"),
            ("services/mysql/11.4.2/data/ibdata1", "\u{0}innodb"),
            ("manifest.json", "{\"php\":{\"version\":\"8.4.1\"},\"mysql\":{\"version\":\"11.4.2\"}}\n"),
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        dir
    }

    /// Classic's Redis dump in its install folder; returns this build's Redis folder.
    fn classic_redis(dir: &Path) -> PathBuf {
        let old = dir.join("services/redis/8.2.1/data");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("dump.rdb"), b"REDIS0012-classic").unwrap();
        dir.join("data/redis")
    }

    #[test]
    fn the_first_adoption_carries_classics_redis_data_over() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("envkit");
        let ours = classic_redis(&dir);
        first_adoption_steps(&dir);
        assert_eq!(std::fs::read(ours.join("dump.rdb")).unwrap(), b"REDIS0012-classic");
        assert_eq!(std::fs::read(dir.join("services/redis/8.2.1/data/dump.rdb")).unwrap(), b"REDIS0012-classic", "classic's own folder stays");
    }

    #[test]
    fn an_install_an_earlier_build_adopted_never_imports_classics_redis_dump() {
        // Adopted by an earlier beta (its record is there), which ran Redis without persistence:
        // data/redis is empty, and classic's dump is as old as that switch. It stays out.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("envkit");
        let ours = classic_redis(&dir);
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::write(dir.join(STATE_FILE), r#"{"v":1,"from":"electron","by":"0.34.0-beta.9"}"#).unwrap();
        let found = Found { dir: dir.clone(), source: "default" };
        let r = adopt_found(&found, &dir, None).unwrap();
        assert_eq!(r["changed"], json!(false), "{r}");
        assert!(std::fs::read_dir(&ours).unwrap().next().is_none(), "nothing was imported");
    }

    // The Run key is the real one on Windows unless a test redirects it (the e2e test does, with
    // ENVKIT_REG_ROOT); this round trip stays off Windows so it can never touch a real login item.
    #[cfg(not(windows))]
    #[test]
    fn adopt_then_unadopt_leaves_the_electron_install_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = electron_fixture(tmp.path());
        let before = snapshot(&dir);
        assert!(before.contains_key("sites.json") && before.contains_key("services/php/8.3.14/php.ini") && before.contains_key("services/mysql/11.4.2/data/shop/orders.ibd"));
        let electron_launcher = before["bin/envkit"].clone();
        assert!(String::from_utf8_lossy(&electron_launcher).contains("ELECTRON_RUN_AS_NODE"));
        std::fs::write(dir.join(CHANNEL_FILE), "next\n").unwrap();
        let found = Found { dir: dir.clone(), source: "default" };
        let cli = tmp.path().join("EnvKit").join("envkit");

        // First start on the Electron install: same folder, nothing copied, no pointer.
        assert!(needs_adoption(&dir) && !is_adopted(&dir) && channel(&dir) == "next");
        let r = adopt_found(&found, &dir, Some(&cli)).unwrap();
        assert_eq!((r["changed"].clone(), r["restart"].clone()), (json!(true), json!(false)), "{r}");
        assert_eq!(launcher_owner(&dir), "this");
        assert_eq!(std::fs::read_to_string(dir.join("bin/envkit")).unwrap(), render_unix_launcher(&cli));
        let st = state(&dir).unwrap();
        assert_eq!((st["from"].clone(), st["pointerWritten"].clone(), st["launcherTaken"].clone(), st["noticeShown"].clone()), (json!("electron"), json!(false), json!(true), json!(false)), "{st}");
        assert_eq!(st["launcher"]["envkit"].as_str().unwrap().as_bytes(), &electron_launcher[..]);
        assert!(is_adopted(&dir) && !needs_adoption(&dir));
        // Every other file is byte for byte what Electron left: sites, PHP versions, databases.
        let mut adopted = snapshot(&dir);
        for gone in ["bin/envkit", STATE_FILE, CHANNEL_FILE] {
            adopted.remove(gone);
        }
        let mut rest = before.clone();
        rest.remove("bin/envkit");
        assert!(adopted == rest, "adoption changed a data file");

        // Once: a second start changes nothing; the notice flag is kept.
        mark_notice_shown(&dir).unwrap();
        let again = adopt_found(&found, &dir, Some(&cli)).unwrap();
        assert_eq!(again["changed"], json!(false), "{again}");
        assert_eq!(state(&dir).unwrap()["noticeShown"], json!(true));

        // Switch back: Electron's launcher text is back, the channel is classic, the record is a trail.
        let u = unadopt(&dir).unwrap();
        assert_eq!((u["changed"].clone(), u["launcherRestored"].clone(), u["pointerRemoved"].clone()), (json!(true), json!(["envkit"]), json!(false)), "{u}");
        assert_eq!(launcher_owner(&dir), "electron");
        assert_eq!(channel(&dir), "classic");
        assert!(!dir.join(CHANNEL_FILE).exists() && !is_adopted(&dir));
        let mut after = snapshot(&dir);
        assert!(after.remove(STATE_REVERTED).is_some());
        assert!(after == before, "the Electron install is not what it was");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("bin/envkit")).unwrap().permissions().mode() & 0o111, 0o111);
        }
        // Handing back twice is harmless, and the folder can be taken over again.
        assert_eq!(unadopt(&dir).unwrap()["changed"], json!(false));
        assert!(needs_adoption(&dir));
        assert_eq!(adopt_found(&found, &dir, Some(&cli)).unwrap()["changed"], json!(true));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_launcher_someone_else_rewrote_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = electron_fixture(tmp.path());
        let found = Found { dir: dir.clone(), source: "default" };
        adopt_found(&found, &dir, Some(Path::new("/opt/EnvKit/envkit"))).unwrap();
        std::fs::write(dir.join("bin/envkit"), "#!/bin/sh\nexec /usr/local/bin/my-envkit \"$@\"\n").unwrap();
        let u = unadopt(&dir).unwrap();
        assert_eq!(u["launcherRestored"], json!([]), "{u}");
        assert_eq!(launcher_owner(&dir), "other");
    }

    /// Review of #221: switching back hands classic its own php.ini in the install folder.
    #[test]
    fn switching_back_puts_classics_php_ini_back() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("envkit");
        let root = dir.join("services/php/8.4.1");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(dir.join("conf/php")).unwrap();
        std::fs::write(root.join("php.ini"), "classic
").unwrap();
        std::fs::write(dir.join("conf/php/php.ini"), "extension=gd
").unwrap();
        crate::services::php_ini::sync_install_copy(&dir.join("conf/php/php.ini"), &root, None).unwrap();
        let u = unadopt(&dir).unwrap();
        assert_eq!(u["phpIniRestored"], json!(["8.4.1"]), "{u}");
        assert_eq!(std::fs::read_to_string(root.join("php.ini")).unwrap(), "classic
");
    }

    #[test]
    fn a_fresh_install_needs_no_adoption() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("envkit");
        std::fs::create_dir_all(dir.join("certs")).unwrap();
        std::fs::write(dir.join("config.toml"), "").unwrap();
        // No Electron launcher, no ui-state.json: nothing to take over (the login-item part of the
        // test reads the Run key on Windows, so only the file checks are asserted there).
        assert_eq!(launcher_owner(&dir), "none");
        assert!(state(&dir).is_none() && channel(&dir) == "classic");
        #[cfg(not(windows))]
        assert!(!needs_adoption(&dir));
        assert_eq!(unadopt(&dir).unwrap()["changed"], json!(false));
    }

    #[test]
    fn the_cli_next_to_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        assert_eq!(cli_in(d, true), None);
        // An install: the window is EnvKit.exe, so `envkit.exe` is not the CLI even where the
        // disk answers to both names.
        std::fs::write(d.join("EnvKit.exe"), "window").unwrap();
        assert_eq!(cli_in(d, true), None);
        std::fs::write(d.join(WINDOWS_INSTALLED_CLI), "cli").unwrap();
        assert_eq!(cli_in(d, true), Some(d.join("envkit-cli.exe")));
        // A cargo build: envkit.exe next to envkit-shell.exe.
        let dev = d.join("dev");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("envkit.exe"), "cli").unwrap();
        assert_eq!(cli_in(&dev, true), Some(dev.join("envkit.exe")));
        std::fs::write(dev.join("envkit"), "cli").unwrap();
        assert_eq!(cli_in(&dev, false), Some(dev.join("envkit")));
        // A macOS bundle: the window is EnvKit, so `envkit` is not the CLI even where the disk
        // answers to both names; the CLI is envkit-cli.
        let mac = d.join("mac");
        std::fs::create_dir_all(&mac).unwrap();
        std::fs::write(mac.join("EnvKit"), "window").unwrap();
        assert_eq!(cli_in(&mac, false), None);
        std::fs::write(mac.join(MAC_BUNDLED_CLI), "cli").unwrap();
        assert_eq!(cli_in(&mac, false), Some(mac.join("envkit-cli")));
    }

    #[test]
    fn refresh_launcher_rewrites_only_its_own_stale_launcher() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        assert_eq!(refresh_launcher(d), None, "no launcher");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let file = if cfg!(windows) { d.join("bin").join("envkit.cmd") } else { d.join("bin").join("envkit") };
        std::fs::write(&file, "#!/bin/sh\nELECTRON_RUN_AS_NODE=1 exec x\n").unwrap();
        assert_eq!(refresh_launcher(d), None, "Electron's launcher is not ours to change");
        let Some(cli) = this_cli() else { return };
        let old = Path::new("/Applications/EnvKit.app/Contents/MacOS/envkit");
        write_launcher(d, old).unwrap();
        assert!(refresh_launcher(d).is_some(), "a stale launcher of ours is rewritten");
        let want = if cfg!(windows) { render_windows_launcher(&cli) } else { render_unix_launcher(&cli) };
        assert_eq!(std::fs::read_to_string(&file).unwrap(), want);
        assert_eq!(refresh_launcher(d), None, "an up-to-date launcher is left alone");
    }

    #[test]
    fn thumbprint_is_sha1() {
        assert_eq!(thumbprint(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn launchers_have_electrons_shape() {
        let u = render_unix_launcher(Path::new("/opt/EnvKit app/envkit"));
        assert!(u.starts_with("#!/bin/sh\n") && u.ends_with("exec \"/opt/EnvKit app/envkit\" \"$@\"\n"), "{u}");
        let w = render_windows_launcher(Path::new(r"C:\Program Files\EnvKit\envkit.exe"));
        assert!(w.starts_with("@echo off\r\n") && w.ends_with("\"C:\\Program Files\\EnvKit\\envkit.exe\" %*\r\n"), "{w}");
        let s = render_windows_sh_launcher(Path::new(r"C:\Users\O'Brien\envkit.exe"));
        assert!(s.ends_with("exec 'C:/Users/O'\\''Brien/envkit.exe' \"$@\"\n"), "{s}");
    }
}
