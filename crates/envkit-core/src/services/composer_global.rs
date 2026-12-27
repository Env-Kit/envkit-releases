//! Composer-global CLI tools (Electron's composer-global-tools.ts): `laravel`
//! (laravel/installer), `statamic` (statamic/cli) and `wp` (wp-cli/wp-cli-bundle). Each is a
//! `composer global require|remove` through EnvKit's Composer with PHP first on PATH; the
//! installed version comes from Composer's `vendor/composer/installed.json`, the latest from
//! Packagist's p2 metadata (cached 30 minutes).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::engine::Engine;

#[derive(Debug)]
pub struct ToolDef {
    pub id: &'static str,
    pub pkg: &'static str,
    pub bin: &'static str,
    pub label: &'static str,
    /// The package whose version the command reports, when that isn't `pkg` (#172).
    pub version_pkg: Option<&'static str>,
}

pub const TOOLS: [ToolDef; 3] = [
    ToolDef { id: "laravel", pkg: "laravel/installer", bin: "laravel", label: "Laravel installer", version_pkg: None },
    ToolDef { id: "statamic", pkg: "statamic/cli", bin: "statamic", label: "Statamic CLI", version_pkg: None },
    ToolDef { id: "wp", pkg: "wp-cli/wp-cli-bundle", bin: "wp", label: "WP-CLI", version_pkg: Some("wp-cli/wp-cli") },
];

/// getComposerGlobalToolDef.
pub fn def(id: &str) -> Result<&'static ToolDef, String> {
    TOOLS.iter().find(|d| d.id == id).ok_or_else(|| format!("Unknown Composer global tool \"{id}\" — use {}.", TOOLS.iter().map(|d| d.id).collect::<Vec<_>>().join(", ")))
}

/// getComposerGlobalDir, the way Composer's own Factory::getHomeDir() resolves it.
pub fn global_dir() -> PathBuf {
    if let Some(explicit) = std::env::var("COMPOSER_HOME").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return PathBuf::from(explicit);
    }
    let home = crate::base::paths::home_dir();
    if cfg!(windows) {
        let app_data = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"));
        return app_data.join("Composer");
    }
    let mut dirs = vec![];
    let use_xdg = std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("XDG_")) || Path::new("/etc/xdg").is_dir();
    if use_xdg {
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        dirs.push(config.join("composer"));
    }
    dirs.push(home.join(".composer"));
    dirs.iter().find(|d| d.is_dir()).cloned().unwrap_or_else(|| dirs[0].clone())
}

/// Where Composer puts global package commands.
pub fn bin_dir() -> PathBuf {
    global_dir().join("vendor").join("bin")
}

/// The launcher Composer writes for a tool's command (`<bin>.bat` on Windows).
pub fn tool_exe(def: &ToolDef) -> PathBuf {
    bin_dir().join(if cfg!(windows) { format!("{}.bat", def.bin) } else { def.bin.to_string() })
}

/// readInstalledGlobalPackages: name (lowercase) → version, Composer 2 `{packages}` or 1's array.
/// Composer's Windows proxy for a package's shell-script bin runs `sh "%BIN_TARGET%"`, so the
/// command fails on a PC without Git Bash's `sh` on PATH ("'sh' is not recognized"): WP-CLI's
/// `vendor/bin/wp.bat`, for one. When the package ships its own
/// `.bat` next to the script (wp-cli's `bin/wp.bat` runs `php …/boot-fs.php`), the proxy is
/// rewritten to call that instead. Composer writes the proxies again on every global
/// require/update, so this runs after each one. Returns the proxies it rewrote.
pub fn fix_sh_proxies(bin: &Path) -> Vec<PathBuf> {
    let mut fixed = vec![];
    let Ok(rd) = std::fs::read_dir(bin) else { return fixed };
    for e in rd.flatten() {
        let proxy = e.path();
        if proxy.extension().and_then(|x| x.to_str()).is_none_or(|x| !x.eq_ignore_ascii_case("bat")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&proxy) else { continue };
        if !text.lines().any(|l| l.trim().starts_with("sh \"%BIN_TARGET%\"")) {
            continue;
        }
        // `SET "BIN_TARGET=%~dp0/…"` (Composer 2.9) or `SET BIN_TARGET=%~dp0/…` (older 2.x).
        let Some(target) = text.lines().find_map(|l| {
            let set = l.trim().strip_prefix("SET ")?.trim();
            let set = set.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(set);
            set.strip_prefix("BIN_TARGET=%~dp0").map(str::to_string)
        }) else {
            continue;
        };
        let own_bat = format!("{target}.bat");
        let rel = own_bat.trim_start_matches(['/', '\\']);
        if !bin.join(rel).is_file() {
            continue;
        }
        let body = format!("@ECHO OFF\r\nREM EnvKit: the package's own .bat (Composer's proxy needs sh)\r\nsetlocal DISABLEDELAYEDEXPANSION\r\nSET \"COMPOSER_RUNTIME_BIN_DIR=%~dp0\"\r\ncall \"%~dp0{own_bat}\" %*\r\n");
        if std::fs::write(&proxy, body).is_ok() {
            fixed.push(proxy);
        }
    }
    fixed
}

pub fn installed_packages(global: &Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(global.join("vendor").join("composer").join("installed.json")) else { return HashMap::new() };
    let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return HashMap::new() };
    let list = v.as_array().cloned().or_else(|| v["packages"].as_array().cloned()).unwrap_or_default();
    list.iter().filter_map(|e| Some((e["name"].as_str()?.to_lowercase(), e["version"].as_str()?.to_string()))).collect()
}

/// `v5.11.2` → `5.11.2`.
pub fn clean_version(v: &str) -> String {
    let t = v.trim();
    match t.strip_prefix(['v', 'V']) {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest.to_string(),
        _ => t.to_string(),
    }
}

/// getComposerGlobalToolStatus.
pub fn tool_status(def: &ToolDef, pkgs: Option<&HashMap<String, String>>) -> Value {
    let exe = tool_exe(def);
    let installed = exe.exists();
    let read;
    let pkgs = if installed {
        match pkgs {
            Some(p) => Some(p),
            None => {
                read = installed_packages(&global_dir());
                Some(&read)
            }
        }
    } else {
        None
    };
    let version = pkgs.and_then(|p| def.version_pkg.and_then(|vp| p.get(vp)).or_else(|| p.get(def.pkg))).map(|v| clean_version(v));
    json!({ "id": def.id, "package": def.pkg, "command": def.bin, "installed": installed, "version": version, "dir": bin_dir(), "exePath": exe })
}

/// listComposerGlobalTools.
pub fn list() -> Value {
    let pkgs = installed_packages(&global_dir());
    json!(TOOLS.iter().map(|d| tool_status(d, Some(&pkgs))).collect::<Vec<_>>())
}

/// composerGlobalArgs: install and update are the same `require … -W` (#172 notes in Electron).
pub fn args(action: &str, pkg: &str) -> Vec<String> {
    let v: &[&str] = match action {
        "remove" => &["remove", pkg, "--no-interaction"],
        _ => &["require", pkg, "--update-with-all-dependencies", "--no-interaction"],
    };
    v.iter().map(|s| s.to_string()).collect()
}

fn parse_normalized(v: &str) -> Option<[u64; 4]> {
    let c = clean_version(v);
    let parts: Vec<&str> = c.split('.').collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut out = [0u64; 4];
    for (i, p) in parts.iter().enumerate() {
        out[i] = p.parse().ok()?;
    }
    Some(out)
}

/// compareVersions: unparseable sorts lowest.
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_normalized(a), parse_normalized(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// isUpdateAvailable: both plain releases and `latest` newer.
pub fn update_available(installed: Option<&str>, latest: Option<&str>) -> bool {
    match (installed, latest) {
        (Some(i), Some(l)) => parse_normalized(i).is_some() && parse_normalized(l).is_some() && compare(l, i).is_gt(),
        _ => false,
    }
}

/// latestStableFromP2: the highest plain release listed for `pkg`.
pub fn latest_stable_from_p2(doc: &Value, pkg: &str) -> Option<String> {
    let mut best: Option<&str> = None;
    for e in doc["packages"][pkg].as_array()? {
        let Some(v) = e["version"].as_str() else { continue };
        if parse_normalized(v).is_none() {
            continue;
        }
        if best.is_none_or(|b| compare(v, b).is_gt()) {
            best = Some(v);
        }
    }
    best.map(clean_version)
}

const LATEST_TTL: Duration = Duration::from_secs(30 * 60);
type LatestCache = HashMap<String, (Instant, Option<String>)>;
static LATEST: Mutex<Option<LatestCache>> = Mutex::new(None);

/// fetchLatestVersion: Packagist p2, cached 30 minutes unless `force`; errors are returned.
pub fn fetch_latest(pkg: &str, force: bool) -> Result<Option<String>, String> {
    let lock = || LATEST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !force {
        if let Some((at, v)) = lock().as_ref().and_then(|m| m.get(pkg)) {
            if at.elapsed() < LATEST_TTL {
                return Ok(v.clone());
            }
        }
    }
    let base = std::env::var("ENVKIT_PACKAGIST_URL").unwrap_or_else(|_| "https://repo.packagist.org".into());
    let url = format!("{}/p2/{pkg}.json", base.trim_end_matches('/'));
    let agent = crate::base::http_client::builder(&url).timeout(Duration::from_secs(15)).build();
    let doc: Value = match agent.get(&url).call() {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(code, _)) => return Err(format!("Packagist returned HTTP {code} for {pkg}")),
        Err(e) => return Err(e.to_string()),
    };
    let v = latest_stable_from_p2(&doc, pkg);
    lock().get_or_insert_with(HashMap::new).insert(pkg.to_string(), (Instant::now(), v.clone()));
    Ok(v)
}

/// checkComposerGlobalToolLatest: one failing lookup doesn't fail the rest.
pub fn latest(force: bool) -> Value {
    let pkgs = installed_packages(&global_dir());
    let rows = std::thread::scope(|s| {
        let handles: Vec<_> = TOOLS
            .iter()
            .map(|d| {
                let st = tool_status(d, Some(&pkgs));
                s.spawn(move || match fetch_latest(d.version_pkg.unwrap_or(d.pkg), force) {
                    Ok(latest) => {
                        let up = st["installed"] == true && update_available(st["version"].as_str(), latest.as_deref());
                        json!({ "id": d.id, "latest": latest, "updateAvailable": up })
                    }
                    Err(e) => json!({ "id": d.id, "latest": null, "updateAvailable": false, "error": e }),
                })
            })
            .collect();
        handles.into_iter().zip(TOOLS.iter()).map(|(h, d)| h.join().unwrap_or_else(|_| json!({ "id": d.id, "latest": null, "updateAvailable": false, "error": "lookup failed" }))).collect::<Vec<_>>()
    });
    json!(rows)
}

/// How long a `composer global` run may print nothing before it counts as stuck (5 minutes;
/// `ENVKIT_COMPOSER_IDLE_SECS` for tests).
fn idle_limit() -> Duration {
    let secs = std::env::var("ENVKIT_COMPOSER_IDLE_SECS").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|s| *s > 0).unwrap_or(300);
    Duration::from_secs(secs)
}

pub(crate) fn stuck_message(label: &str, idle: Duration) -> String {
    let secs = idle.as_secs();
    let span = if secs >= 60 && secs.is_multiple_of(60) { format!("{} minute{}", secs / 60, if secs == 60 { "" } else { "s" }) } else { format!("{secs} second{}", if secs == 1 { "" } else { "s" }) };
    format!("Composer printed nothing for {span} and was stopped — check your internet connection or network proxy, then retry the {label}.")
}

impl Engine {
    /// runComposerGlobalTool: install / update / remove one tool with Composer, then sync PATH so
    /// the global vendor bin is on it (or off it after the last one). Each output line is a
    /// progress line.
    pub async fn composer_global_run(self: &std::sync::Arc<Self>, id: &str, action: &str) -> Result<Value, String> {
        let def = def(id)?;
        if !matches!(action, "install" | "update" | "remove") {
            return Err(format!("Unknown action \"{action}\" — use install, update or remove."));
        }
        let missing = (
            format!("PHP is not installed yet — install a PHP version from the Services page, then retry the {}.", def.label),
            format!("Composer is not installed yet — install it from Tools → Composer (it needs PHP), then retry the {}.", def.label),
        );
        self.composer_global_action(def, action, missing).await
    }

    /// laravel.status (Electron's getLaravelInstallerStatus): only whether the `laravel`
    /// launcher exists, where it is and the folder for PATH.
    pub fn laravel_installer_status() -> Value {
        let exe = tool_exe(&TOOLS[0]);
        json!({ "installed": exe.exists(), "dir": bin_dir(), "exePath": exe })
    }

    /// laravel.install (Electron's installLaravelInstaller): `composer global require
    /// laravel/installer` with its own "PHP / Composer not installed" wording, then a PATH sync;
    /// returns laravel.status plus the progress lines.
    pub async fn laravel_install(self: &std::sync::Arc<Self>) -> Result<Value, String> {
        let missing = (
            "PHP is not installed yet — install a PHP version from the Services page, then install the Laravel installer.".to_string(),
            "Composer is not installed yet — install it from the Tools page (it needs PHP), then install the Laravel installer.".to_string(),
        );
        let st = self.composer_global_action(&TOOLS[0], "install", missing).await?;
        Ok(json!({ "installed": st["installed"], "dir": st["dir"], "exePath": st["exePath"], "progress": st["progress"] }))
    }

    async fn composer_global_action(self: &std::sync::Arc<Self>, def: &'static ToolDef, action: &str, missing: (String, String)) -> Result<Value, String> {
        if self.php_versions_all().is_empty() {
            return Err(missing.0);
        }
        self.composer_refresh_stale().await;
        let composer = crate::services::composer::status(&self.data);
        if composer["installed"] != true {
            return Err(missing.1);
        }
        let launcher = PathBuf::from(composer["launcher"].as_str().unwrap_or_default());
        if !launcher.is_file() {
            return Err("Composer is not installed yet — install it from Tools → Composer first.".into());
        }
        let progress = crate::base::progress::Recorder::default();
        let a = args(action, def.pkg);
        progress.say(&format!("Running composer global {}…", a[..2].join(" ")), None);

        // composerEnvPathDirs: Composer, the PHP launchers, the PHP CLI's folder, then the ticked
        // Environment Path folders.
        let (php, ini) = self.php_cli(None).map(|(p, i)| (Some(p), i)).unwrap_or((None, None));
        let mut dirs: Vec<PathBuf> = vec![];
        let mut push = |d: PathBuf| {
            if !d.as_os_str().is_empty() && !dirs.contains(&d) {
                dirs.push(d);
            }
        };
        push(PathBuf::from(composer["dir"].as_str().unwrap_or_default()));
        let shims = self.data.root().join("bin");
        if shims.exists() {
            push(shims);
        }
        if let Some(d) = php.as_ref().and_then(|p| p.parent()) {
            push(d.to_path_buf());
        }
        let me = self.clone();
        let env_paths = tokio::task::spawn_blocking(move || crate::os::env_path::collect(&me.config.get().general, &me.env_candidates())).await.map_err(|e| e.to_string())?;
        for p in env_paths {
            push(PathBuf::from(p));
        }
        dirs.extend(crate::base::user_path::dirs());

        let line = std::iter::once(crate::base::process::shell_word(&launcher)).chain(std::iter::once("global".to_string())).chain(a.iter().cloned()).collect::<Vec<_>>().join(" ");
        let mut cmd = crate::base::process::shell(&line);
        if let Ok(joined) = std::env::join_paths(&dirs) {
            cmd.env("PATH", joined);
        }
        if let Some(dir) = ini.as_ref().and_then(|i| i.parent()) {
            cmd.env("PHPRC", dir).env("PHP_INI_SCAN_DIR", "");
        }
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let pid = child.id().unwrap_or(0);
        let tail = std::sync::Arc::new(Mutex::new(std::collections::VecDeque::<String>::new()));
        let last_output = std::sync::Arc::new(Mutex::new(Instant::now()));
        let pump = |r: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>| {
            let (rec, tail, last) = (progress.clone(), tail.clone(), last_output.clone());
            async move {
                let Some(r) = r else { return };
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    *last.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
                    let t = l.trim();
                    if t.is_empty() {
                        continue;
                    }
                    rec.say(t, None);
                    let mut q = tail.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    q.push_back(t.to_string());
                    if q.len() > 5 {
                        q.pop_front();
                    }
                }
            }
        };
        let out = child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
        let err = child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
        // A Composer that prints nothing for IDLE_LIMIT is stuck (a stalled download, a proxy
        // that never answers): its whole process tree is stopped and the run fails, instead of
        // the row spinning forever. Electron has no limit; a run that prints is never cut short.
        let idle = idle_limit();
        let pumps = async { tokio::join!(pump(out), pump(err)) };
        tokio::pin!(pumps);
        let stuck = loop {
            tokio::select! {
                _ = &mut pumps => break false,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    if last_output.lock().unwrap_or_else(std::sync::PoisonError::into_inner).elapsed() >= idle {
                        break true;
                    }
                }
            }
        };
        if stuck {
            crate::ai::aiops::runner::stop_tree(pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(stuck_message(def.label, idle));
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        if !status.success() {
            let tail = tail.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().cloned().collect::<Vec<_>>();
            let detail = if tail.is_empty() { String::new() } else { format!(": {}", tail.join(" — ")) };
            let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
            return Err(format!("composer exited with code {code}{detail}"));
        }
        if cfg!(windows) && action != "remove" {
            fix_sh_proxies(&bin_dir());
        }
        let st = tool_status(def, None);
        if action == "remove" {
            if st["installed"] == true {
                return Err(format!("Composer finished, but {} is still there — remove it by hand or retry.", st["exePath"].as_str().unwrap_or_default()));
            }
            progress.say(&format!("{} removed.", def.label), None);
        } else {
            if st["installed"] != true {
                return Err(format!("The {} did not install correctly — make sure PHP and Composer work, then retry.", def.label));
            }
            progress.say(&format!("{} {}.", def.label, if action == "install" { "installed" } else { "updated" }), None);
        }
        let _ = self.env_sync().await;
        let mut st = st;
        st["progress"] = json!(progress.lines());
        Ok(st)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_follow_electron() {
        assert_eq!(clean_version(" v5.11.2 "), "5.11.2");
        assert_eq!(clean_version("dev-main"), "dev-main");
        assert!(compare("5.12", "5.11.9").is_gt());
        assert!(compare("dev-main", "1.0").is_lt());
        assert!(update_available(Some("5.11.2"), Some("5.12.0")));
        assert!(!update_available(Some("2.12.x-dev"), Some("2.13.0")));
        assert!(!update_available(Some("5.11.2"), None));
        let doc = json!({ "packages": { "a/b": [{ "version": "v1.2.0" }, { "version": "2.0.0-RC1" }, { "version": "1.10.0" }, { "version": "dev-main" }] } });
        assert_eq!(latest_stable_from_p2(&doc, "a/b").as_deref(), Some("1.10.0"));
        assert_eq!(latest_stable_from_p2(&doc, "x/y"), None);
        assert_eq!(args("install", "a/b"), vec!["require", "a/b", "--update-with-all-dependencies", "--no-interaction"]);
        assert_eq!(args("remove", "a/b"), vec!["remove", "a/b", "--no-interaction"]);
        assert_eq!(def("x").unwrap_err(), "Unknown Composer global tool \"x\" — use laravel, statamic, wp.");
    }

    #[test]
    fn stuck_message_names_the_wait() {
        assert_eq!(stuck_message("Laravel installer", Duration::from_secs(300)), "Composer printed nothing for 5 minutes and was stopped — check your internet connection or network proxy, then retry the Laravel installer.");
        assert!(stuck_message("WP-CLI", Duration::from_secs(3)).starts_with("Composer printed nothing for 3 seconds "));
        assert!(stuck_message("WP-CLI", Duration::from_secs(60)).contains(" 1 minute and"));
    }

    #[test]
    fn a_composer_sh_proxy_calls_the_packages_own_bat() {
        // Composer 2.9's proxy for wp-cli/wp-cli's bin/wp, byte for byte, and wp-cli's own bat.
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("vendor").join("bin");
        let pkg = d.path().join("vendor").join("wp-cli").join("wp-cli").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("wp"), "#!/usr/bin/env sh\n").unwrap();
        std::fs::write(pkg.join("wp.bat"), "@ECHO OFF\r\nphp %WP_CLI_PHP_ARGS% \"%~dp0../php/boot-fs.php\" %*\r\n").unwrap();
        let sh_proxy = "@ECHO OFF\r\nsetlocal DISABLEDELAYEDEXPANSION\r\nSET \"BIN_TARGET=%~dp0/../wp-cli/wp-cli/bin/wp\"\r\nSET \"COMPOSER_RUNTIME_BIN_DIR=%~dp0\"\r\nsh \"%BIN_TARGET%\" %*\r\n";
        std::fs::write(bin.join("wp.bat"), sh_proxy).unwrap();
        // A php proxy (laravel's) and a sh proxy with no own .bat stay as they are.
        let php_proxy = "@ECHO OFF\r\nsetlocal DISABLEDELAYEDEXPANSION\r\nSET \"BIN_TARGET=%~dp0/laravel\"\r\nphp \"%BIN_TARGET%\" %*\r\n";
        std::fs::write(bin.join("laravel.bat"), php_proxy).unwrap();
        std::fs::write(bin.join("other.bat"), sh_proxy.replace("wp-cli/wp-cli/bin/wp", "x/y/bin/other")).unwrap();

        assert_eq!(fix_sh_proxies(&bin), vec![bin.join("wp.bat")]);
        let wp = std::fs::read_to_string(bin.join("wp.bat")).unwrap();
        assert!(wp.contains("call \"%~dp0/../wp-cli/wp-cli/bin/wp.bat\" %*") && !wp.contains("sh \""), "{wp}");
        assert_eq!(std::fs::read_to_string(bin.join("laravel.bat")).unwrap(), php_proxy);
        assert!(std::fs::read_to_string(bin.join("other.bat")).unwrap().contains("sh \"%BIN_TARGET%\""));
        assert!(fix_sh_proxies(&bin).is_empty(), "a second run changes nothing");
        // The older form, with no quotes (the Composer EnvKit installs).
        std::fs::write(bin.join("wp.bat"), "@ECHO OFF\r\nsetlocal DISABLEDELAYEDEXPANSION\r\nSET BIN_TARGET=%~dp0/../wp-cli/wp-cli/bin/wp\r\nSET COMPOSER_RUNTIME_BIN_DIR=%~dp0\r\nsh \"%BIN_TARGET%\" %*\r\n").unwrap();
        assert_eq!(fix_sh_proxies(&bin), vec![bin.join("wp.bat")]);
        assert!(std::fs::read_to_string(bin.join("wp.bat")).unwrap().contains("call \"%~dp0/../wp-cli/wp-cli/bin/wp.bat\" %*"));
    }

    #[test]
    fn installed_json_both_layouts() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("vendor").join("composer");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("installed.json"), r#"{"packages":[{"name":"Laravel/Installer","version":"v5.1.0"}]}"#).unwrap();
        assert_eq!(installed_packages(d.path()).get("laravel/installer").map(String::as_str), Some("v5.1.0"));
        std::fs::write(f.join("installed.json"), r#"[{"name":"a/b","version":"1.0.0"}]"#).unwrap();
        assert_eq!(installed_packages(d.path()).len(), 1);
        std::fs::write(f.join("installed.json"), "{").unwrap();
        assert!(installed_packages(d.path()).is_empty());
    }
}
