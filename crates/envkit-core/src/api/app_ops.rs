//! The Settings and Tools pages' remaining ops: editors, locales, the app log, local DNS,
//! the data folder, feedback, updates, the CLI panel, PIE, sharing names / stop / your own
//! domain, and the Windows-only ones (elevation, Cmder, the Git Bash context menu) with
//! Electron's answer elsewhere. Kept out of ops.rs's big `dispatch` (one boxed call from there),
//! so its async state machine doesn't grow.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub static OPS: &[OpDef] = &[
    op("editors.detect", "Code editors for the Open in editor picker: [{id, name, available}], `system` (the OS default) first", false, &[]),
    op("browsers.list", "Settings → Startup → Browser: the installed browsers EnvKit can open links in: [{id, name}]; the system default is not one of them", false, &[]),
    op("terminal.macApps", "macOS: the terminal apps Site -> Terminal can open that are installed: [{id, name}], Terminal.app first", false, &[]),
    op("locales.setup", "Publish <data>/locales (_README.md and _template.json with the given English strings) and read every <code>.json there: [{code, label, dir, translation}]", false, &["en:json?"]),
    op("locales.openFolder", "Open <data>/locales (community language files) in the file manager, creating it first", true, &[]),
    op("diagnostics.logPath", "The app log file (the daemon's log in <data>/logs)", false, &[]),
    op("diagnostics.openLog", "Open the app log itself in the editor (created empty when missing)", true, &[]),
    op("dns.status", "Settings → Local DNS: {platform, tld, resolverDir, conflicts, resolver}; conflicts are other tools' /etc/resolver files claiming the TLD (macOS)", false, &[]),
    op("dns.cleanLeftover", "Settings → Local DNS → Remove (Windows): the NRPT rule EnvKit or the classic app left while the wildcard resolver is off, in one UAC prompt; only on the user's click. Returns the resolver state", true, &[]),
    op("dns.flush", "Flush the OS DNS cache (Windows ipconfig, macOS dscacheutil + mDNSResponder with an admin prompt when needed; nothing on Linux): {flushed}", true, &[]),
    op("settings.relocateDataDir", "Move the data folder to an empty one: services stop, the folder is renamed or copied (logs/cache stay), and the pointer file is set; the app restarts to use it: {ok, message, path}", true, &["dir"]),
    op("settings.useExistingDataDir", "Point EnvKit at a data folder from a previous install (nothing is moved): {ok, message, path}", true, &["dir"]),
    op("migration.detect", "Taking over the EnvKit (Electron) install, read-only: {found, dataDir, source (pointer | datadir.txt | default), current, adopted, running, contents (which data files exist), caThumbprint, launcher (electron | this | other | none), cli, loginItem {electron, name, macos}}", false, &[]),
    op("migration.adopt", "Use the EnvKit (Electron) install's data folder in place (nothing copied): refused while that app runs on it; services stop, <data>/bin/envkit is rewritten to run this build's CLI, the Electron login item is removed (this build registers its own from launch_on_login), and the data-dir pointer is set; the app restarts to use it: {ok, message, path, changed, launcher, electronLoginItemRemoved}", true, &[]),
    op("migration.unadopt", "Switch back, the engine's half: services stop, then every adoption step is reversed from <data>/switch-state.json (Electron's launcher text and login items back, a pointer this build wrote removed, update-channel.txt cleared); the data stays in place: {ok, changed, message, launcherRestored, loginItemsRestored, pointerRemoved}", true, &[]),
    op("migration.noticeShown", "The one-time \"You're on the new EnvKit\" notice was shown", true, &[]),
    op("switch.check", "The classic (Electron) EnvKit a switch back would install: {supported, version, tag, file, size}; the newest release carrying latest.yml (Windows) / latest-mac.yml (macOS); none on Linux", false, &[]),
    op("switch.prepare", "Download the newest classic EnvKit installer into <data>/cache/switch-back and verify it (size, sha512 from the manifest, EnvKit's code signature): {version, tag, file, kind (nsis | zip), app?}", true, &[]),
    op("feedback.state", "Rate EnvKit: {given, prompted, lastSentMs, firstSeenMs, activeDays, hadSuccess, snoozeUntilMs, snoozeCount, starPrompt: null|shown|dismissed|clicked|starred, telemetry: on|off|env|build}", false, &[]),
    op("feedback.markPrompted", "Never show the rating prompt on its own again", true, &[]),
    op("feedback.touch", "The window loaded (active false) or is in use (active true): records the first-seen time and the active days; the state plus freshVersion (first session on this app version)", true, &["active:boolean?"]),
    op("feedback.markSuccess", "The user had a real success (a site or a running service), for the rating prompt", true, &[]),
    op("feedback.snooze", "Rating prompt Later: ask again no sooner than `days` (default 14) from now", true, &["days:integer?"]),
    op("feedback.send", "Send a 1–5 rating and an optional message to the analytics backend: {ok, error?}", true, &["rating:integer", "message?"]),
    op("feedback.requestFeature", "Send a feature request: {ok, error?}", true, &["title", "details?"]),
    op("feedback.markStarPrompt", "The one-time Star EnvKit on GitHub card: record how it ended (shown | dismissed | clicked | starred); any value means never show it again", true, &["outcome"]),
    op("github.star", "On the user's click only: star Env-Kit/envkit-releases through the GitHub CLI when it is installed and signed in: {starred: true} or {starred: false, reason: no-gh | not-logged-in | failed}", true, &[]),
    op("update.current", "{version, status, supported}: this build's version, the last update status, whether it can update", false, &[]),
    op("update.check", "Check the release feed (this platform's newest release, required or not): the update status (available / not-available / error); every status also goes to every client as an update.status event", true, &[]),
    op("update.download", "Download the update a check found and check its signature against the trusted keys; each downloading status goes out as an update.status event (and a progress line with opId): the status", true, &["opId?"]),
    op("update.installFailed", "The window could not install the downloaded update: its error status becomes the update status for every client", true, &["status:object"]),
    op("update.prepareInstall", "For the window's installer: the downloaded update ({version, file, target, manifest, pubkey, required}), verified again; pins the data directory and records the attempt", true, &[]),
    op("cli.panelStatus", "Tools → Git & CLI: {git, gh, ghInfo (gh.status), laravel, gitContextMenu}", false, &[]),
    op("pie.status", "PIE (PHP extension installer): {installed, dir, pharPath}", false, &[]),
    op("pie.install", "Install PIE (the checked mirror phar) into <data>/tools/pie with its launcher, then sync PATH: pie.status", true, &[]),
    op("share.listNames", "Subdomains this install reserved on the share broker: {names, max}", false, &[]),
    op("share.releaseName", "Give a reserved subdomain back", true, &["subdomain"]),
    op("share.ownDomain.status", "Your own Cloudflare domain: {connected, canStore, pending}", false, &[]),
    op("share.ownDomain.disconnect", "Forget the Cloudflare token after one last cleanup (refused while a share runs)", true, &[]),
    op("share.ownDomain.retry", "Clean up what earlier own-domain shares left: what is still pending", true, &[]),
    op("elevation.status", "Windows run-as-administrator state: {supported, elevated, envOptOut, runAsUser, accountMismatch, launchedBy, runningAs}", false, &[]),
    op("elevation.setRunAsUser", "Windows: run as the current user (no UAC prompt) from the next launch: {runAsUser, dataDirAccess?}", true, &["on:boolean"]),
    op("cmder.status", "Cmder (Windows terminal with Clink): {installed, dir, initBat, exePath, linked, ownDir, ownLaunch}", false, &[]),
    op("cmder.install", "Windows: install Cmder mini into <data>/tools/cmder (progress lines with opId)", true, &["opId?"]),
    op("cmder.open", "Windows: open Cmder in the projects folder", true, &[]),
    op("cmder.relink", "Windows: point cmd's AutoRun at EnvKit's Clink again: {ok, linked}", true, &[]),
    op("cmder.link", "Windows: use an existing Cmder folder (Cmder.exe + vendor/init.bat, outside the data folder) instead of EnvKit's copy; never written to on its own: the status", true, &["path"]),
    op("cmder.unlink", "Windows: go back to EnvKit's own Cmder copy; the linked folder is left as it is: the status", true, &[]),
    op("cmder.setOwnLaunch", "Windows: with a linked Cmder, add (on) or remove (off) EnvKit's PATH files in its config/profile.d so a Cmder opened outside EnvKit gets EnvKit's tools; only EnvKit's own files are touched: the status", true, &["on"]),
    op("cmder.wtStatus", "Windows Terminal: {installed, settingsPaths}", false, &[]),
    op("cmder.addToWindowsTerminal", "Windows: add a Cmder profile to Windows Terminal: {ok, updated, message?}", true, &[]),
    op("cmder.listAliases", "Cmder aliases (user_aliases.cmd), the projects alias marked managed", false, &[]),
    op("cmder.saveAlias", "Add or change a Cmder alias: the list", true, &["name", "command"]),
    op("cmder.removeAlias", "Remove a Cmder alias: the list", true, &["name"]),
    op("git.contextMenuStatus", "Windows: whether Git Bash Here is in Explorer's context menu (read-only; false elsewhere)", false, &[]),
    op("gh.status", "GitHub CLI: {installed, dir, ghExe, source: bundled | system | null, version, bundledVersion, updateAvailable} (EnvKit's copy in <data>/tools/gh, else the one on PATH on Windows)", false, &[]),
    op("gh.install", "Windows: install the GitHub CLI into <data>/tools/gh, or update the copy there (mirror first; progress lines with opId): gh.status", true, &["opId?"]),
    op("runtime.installAioRuntimes", "Windows: download the All-in-One Runtimes installer and launch it elevated (not waited on): true once launched; false elsewhere", true, &[]),
    op("runtime.installVcRedist", "Windows: make sure this PC has the Microsoft Visual C++ runtime `min` (\"14.50\"; default 14.40) or newer, installing Microsoft's redistributable (signature checked, one permission prompt) when it hasn't: {outcome: installed | restart | alreadyCurrent | declined | failed, note}", true, &["min?"]),
    op("git.setContextMenu", "Windows: add or remove Git Bash in Explorer's context menu: whether it is there now", true, &["enable:boolean"]),
];

pub fn handles(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

fn failed(m: String) -> OpError {
    OpError::new("FAILED", m)
}

fn s<'a>(params: &'a Value, k: &str) -> Result<&'a str, OpError> {
    params.get(k).and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {k:?}")))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, OpError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| failed(e.to_string()))
}

fn log_file(engine: &Engine) -> PathBuf {
    engine.data.log_for("envkitd")
}

/// One of the ops above. Boxed by the caller (ops.rs).
pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let data = engine.data.root().to_path_buf();
    match name {
        "editors.detect" => Ok(blocking(|| {
            let mut list = vec![json!({ "id": "system", "name": "System default", "available": true })];
            list.extend(crate::os::editor::EDITORS.iter().map(|(id, name, _, _)| json!({ "id": id, "name": name, "available": crate::os::editor::resolve(id).is_some() })));
            json!(list)
        })
        .await?),
        "browsers.list" => Ok(blocking(|| json!(crate::os::browser::installed().iter().map(|b| json!({ "id": b.id, "name": b.name })).collect::<Vec<_>>())).await?),
        "terminal.macApps" => Ok(blocking(|| {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            json!(crate::os::terminal::mac_terminals_installed(home.as_deref(), |p| p.exists()).iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>())
        })
        .await?),
        "locales.setup" => {
            let en = params.get("en").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
            Ok(blocking(move || crate::app::user_locales::setup(&data.join("locales"), &en)).await?)
        }
        "locales.openFolder" => {
            let dir = data.join("locales");
            let _ = std::fs::create_dir_all(&dir);
            crate::os::editor::open_in_file_manager(&dir).map(|_| Value::Null).map_err(failed)
        }
        "diagnostics.logPath" => Ok(json!(log_file(engine))),
        "diagnostics.openLog" => {
            let file = log_file(engine);
            if !file.exists() {
                let _ = file.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(&file, "");
            }
            if file.is_file() { crate::os::editor::open_file(&file) } else { crate::os::editor::reveal(&file) }.map(|_| Value::Null).map_err(failed)
        }
        "dns.status" => {
            let cfg = engine.config.get();
            let (tld, mode, port) = (cfg.tld.clone(), cfg.general.get("dns_resolver").and_then(Value::as_str).map(str::to_string), cfg.general.get("dns_resolver_port").and_then(Value::as_u64));
            let live = engine.dns_resolver_state();
            blocking(move || crate::os::dns_status::status(&tld, mode.as_deref(), port, live)).await
        }
        "dns.cleanLeftover" => engine.dns_clean_leftover().await.map_err(failed),
        "dns.flush" => Ok(json!({ "flushed": blocking(crate::os::dns_status::flush).await? })),
        "settings.relocateDataDir" => relocate(engine, s(&params, "dir")?).await.map_err(failed),
        "settings.useExistingDataDir" => use_existing(engine, s(&params, "dir")?).await.map_err(failed),
        "migration.detect" => {
            let current = engine.data.root().to_path_buf();
            blocking(move || crate::app::migration::detect(&current)).await
        }
        "migration.adopt" => adopt_electron(engine).await.map_err(failed),
        "migration.unadopt" => {
            let _ = Box::pin(engine.stop_all()).await;
            let current = engine.data.root().to_path_buf();
            blocking(move || crate::app::migration::unadopt(&current)).await?.map_err(failed)
        }
        "migration.noticeShown" => {
            let current = engine.data.root().to_path_buf();
            blocking(move || crate::app::migration::mark_notice_shown(&current)).await?.map_err(failed).map(|_| Value::Null)
        }
        "switch.check" => blocking(crate::app::switch_back::check).await?.map_err(failed),
        "switch.prepare" => blocking(move || crate::app::switch_back::prepare(&data)).await?.map_err(failed),
        "feedback.state" => Ok(crate::app::feedback::with_telemetry(crate::app::feedback::state(&data))),
        "feedback.markPrompted" => {
            crate::app::feedback::mark_prompted(&data);
            Ok(Value::Null)
        }
        "feedback.touch" => {
            let active = params.get("active").and_then(Value::as_bool).unwrap_or(false);
            Ok(crate::app::feedback::with_telemetry(crate::app::feedback::touch(&data, active, &crate::base::broker_protocol::app_version(), crate::app::feedback::now_ms())))
        }
        "feedback.markSuccess" => {
            crate::app::feedback::mark_success(&data);
            Ok(Value::Null)
        }
        "feedback.snooze" => {
            let days = params.get("days").and_then(Value::as_u64).unwrap_or(14);
            crate::app::feedback::snooze(&data, days, crate::app::feedback::now_ms());
            Ok(Value::Null)
        }
        "feedback.send" => blocking(move || crate::app::feedback::send(&data, &params)).await,
        "feedback.requestFeature" => blocking(move || crate::app::feedback::request_feature(&data, &params)).await,
        "feedback.markStarPrompt" => {
            let outcome = params.get("outcome").and_then(Value::as_str).unwrap_or_default();
            if crate::app::feedback::mark_star_prompt(&data, outcome) { Ok(Value::Null) } else { Err(failed(format!("Unknown outcome: {outcome}"))) }
        }
        "github.star" => {
            let d = engine.data.clone();
            blocking(move || crate::app::github_star::star(&d)).await
        }
        "update.current" => {
            let mut cur = crate::app::updates::current();
            cur["channel"] = json!(crate::app::migration::channel(&data));
            cur["switchBack"] = json!(crate::app::switch_back::supported());
            Ok(cur)
        }
        "update.check" | "update.download" if crate::base::seams::dev_sandbox() => Err(OpError::new("FAILED", crate::base::seams::SANDBOX_REFUSAL)),
        "update.check" => {
            let e = engine.clone();
            blocking(move || crate::app::updates::check(&|st: &Value| e.emit(crate::services::supervisor::Event::UpdateStatus(st.clone())))).await
        }
        "update.download" => {
            let sink = crate::base::progress::current();
            let e = engine.clone();
            blocking(move || {
                crate::app::updates::download(&data, &|st: &Value| {
                    e.emit(crate::services::supervisor::Event::UpdateStatus(st.clone()));
                    if let (Some(s), Some("downloading")) = (&sink, st["state"].as_str()) {
                        s.send(&st.to_string(), st.get("percent").and_then(Value::as_f64));
                    }
                })
            })
            .await
        }
        "update.installFailed" => {
            let e = engine.clone();
            let st = params.get("status").cloned().unwrap_or_else(|| json!({ "message": "The update could not be installed." }));
            Ok(crate::app::updates::install_failed(&data, &st, &|v: &Value| e.emit(crate::services::supervisor::Event::UpdateStatus(v.clone()))))
        }
        "update.prepareInstall" => blocking(move || crate::app::updates::prepare_install(&data)).await?.map_err(failed),
        "cli.panelStatus" => {
            let git = engine.git_tool_status();
            let d = engine.data.clone();
            let (gh, laravel) = blocking(move || {
                let gh = crate::services::gh_tool::status(&d);
                let laravel = crate::services::composer_global::def("laravel").map(|t| crate::services::composer_global::tool_exe(t).exists()).unwrap_or(false);
                (gh, laravel)
            })
            .await?;
            let ctx = if cfg!(windows) && git["installed"] == json!(true) { json!(crate::os::windows_tools::git_context_menu_installed()) } else { Value::Null };
            Ok(json!({
                "git": { "installed": git["installed"], "version": git["version"], "bundledVersion": git["bundledVersion"], "updateAvailable": git["updateAvailable"], "source": git["source"] },
                "gh": gh["installed"], "ghInfo": gh, "laravel": laravel, "gitContextMenu": ctx,
            }))
        }
        "pie.status" => Ok(crate::services::pie::status(&engine.data)),
        "pie.install" => {
            let d = engine.data.clone();
            let st = blocking(move || crate::services::pie::install(&d, &crate::services::installer::HttpFetch)).await?.map_err(failed)?;
            let _ = engine.env_sync().await;
            Ok(st)
        }
        "share.listNames" => blocking(move || crate::sharing::share::list_names(&data)).await?.map_err(failed),
        "share.releaseName" => {
            let sub = s(&params, "subdomain")?.to_string();
            crate::sharing::share_local::release_name(engine, &sub).await.map(|_| Value::Null).map_err(failed)
        }
        "share.ownDomain.status" => Ok(crate::sharing::share::own_domain_status(&data)),
        "share.ownDomain.disconnect" => blocking(move || crate::sharing::share::own_domain_disconnect(&data)).await?.map(|_| Value::Null).map_err(failed),
        "share.ownDomain.retry" => blocking(move || crate::sharing::share::own_domain_retry(&data)).await,
        "elevation.status" => Ok(crate::os::windows_tools::elevation_status()),
        "elevation.setRunAsUser" => {
            let on = params.get("on").and_then(Value::as_bool).unwrap_or(false);
            crate::os::windows_tools::set_run_as_user(&engine.data, on).map_err(failed)
        }
        "git.contextMenuStatus" => Ok(json!(blocking(crate::os::windows_tools::git_context_menu_installed).await?)),
        "gh.status" => {
            let d = engine.data.clone();
            blocking(move || crate::services::gh_tool::status(&d)).await
        }
        "gh.install" => {
            let d = engine.data.clone();
            let rec = crate::base::progress::Recorder::default();
            blocking(move || crate::services::gh_tool::install(&d, &crate::services::installer::HttpFetch, &|m| rec.say(m, None))).await?.map_err(failed)
        }
        "runtime.installAioRuntimes" => blocking(crate::os::vcredist::install_aio_runtimes).await?.map(|v| json!(v)).map_err(failed),
        "runtime.installVcRedist" => {
            let min = crate::os::vcredist::requested_min(params.get("min").and_then(Value::as_str));
            let progress = engine.runtime_progress(None);
            let r = blocking(move || crate::os::vcredist::ensure_runtime_on_request(min, &progress)).await?;
            Ok(crate::os::vcredist::install_json(&r))
        }
        "git.setContextMenu" => {
            let enable = params.get("enable").and_then(Value::as_bool).unwrap_or(false);
            let d = engine.data.clone();
            blocking(move || crate::os::windows_tools::set_git_context_menu(&d, enable)).await?.map(|v| json!(v)).map_err(failed)
        }
        cmder if cmder.starts_with("cmder.") => crate::os::windows_tools::cmder_op(engine, cmder, &params).await.map_err(failed),
        _ => Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler"))),
    }
}

static MOVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the data folder went once a move took it away from the folder this daemon runs on
/// (a move that went through, or one that could not be undone). The daemon keeps running on
/// the old root until it restarts, so a later move is refused with that reason instead of
/// copying a folder that is gone.
static MOVED_AWAY: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// relocateDataDir's clean-up, also when the op is dropped part way: the next move is allowed
/// again, and auto-park / live reload come back when the data is still where it was. When it
/// isn't, the daemon needs a restart (MOVED_AWAY) and the watchers stay off.
struct MoveGuard {
    engine: Arc<Engine>,
    current: std::path::PathBuf,
    target: std::path::PathBuf,
    done: bool,
}

impl Drop for MoveGuard {
    fn drop(&mut self) {
        if self.done || !self.current.is_dir() {
            *MOVED_AWAY.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.target.clone());
        } else {
            self.engine.resume_after_failed_data_move();
        }
        MOVING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// data_dir::move_blockers on the live state: the units, and every process image under the
/// (real) `<data>/services`.
async fn move_blockers(engine: &Arc<Engine>) -> Vec<String> {
    let units = engine.supervisor.all();
    let services = engine.data.root().join("services");
    let platform = engine.platform.clone();
    tokio::task::spawn_blocking(move || {
        // Process images are real paths (macOS: /private/var/…; Windows: no `\\?\` prefix).
        let real = std::fs::canonicalize(&services).unwrap_or(services);
        let real = real.to_string_lossy();
        let real = real.strip_prefix(r"\\?\").unwrap_or(&real).to_string();
        let images: Vec<(u32, String)> = crate::services::kill_competing::list_processes(platform.as_ref()).into_iter().map(|p| (p.pid, p.path)).collect();
        crate::app::data_dir::move_blockers(&units, &images, &real, std::process::id(), cfg!(windows))
    })
    .await
    .unwrap_or_else(|e| vec![format!("the process list could not be read ({e})")])
}

/// relocateDataDir. What ran before a move that did not happen runs again.
async fn relocate(engine: &Arc<Engine>, dir: &str) -> Result<Value, String> {
    let ran = engine.running_units();
    let moved = relocate_stopped(engine, dir).await;
    let Err(mut why) = moved else { return moved };
    let still_here = MOVED_AWAY.lock().unwrap_or_else(|e| e.into_inner()).is_none() && !MOVING.load(std::sync::atomic::Ordering::SeqCst) && engine.data.root().join("services").is_dir();
    if still_here && engine.running_units() != ran {
        let down = Box::pin(engine.bring_back(&ran)).await;
        why.push_str(&if down.is_empty() { " The services that ran are running again.".to_string() } else { format!(" These services did not start again: {}.", down.join(", ")) });
    }
    Err(why)
}

async fn relocate_stopped(engine: &Arc<Engine>, dir: &str) -> Result<Value, String> {
    let target = crate::app::data_dir::resolve(dir);
    let current = crate::app::data_dir::resolve(&engine.data.root().to_string_lossy());
    tracing::warn!("relocateDataDir: requested → {}", target.display());
    // First: after a move this daemon still runs on the old folder, so every other check
    // (even "already there" for a move back) would answer about the wrong folder.
    if let Some(to) = MOVED_AWAY.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Err(format!("The data directory was moved to {}. Restart EnvKit to use it, then try again.", to.display()));
    }
    if let Some(message) = crate::app::data_dir::check_relocate(&current, &target)? {
        return Ok(json!({ "ok": true, "message": message, "path": target }));
    }
    // One move at a time: a second one (CLI, MCP) during the delete would copy the half-deleted
    // folder.
    if MOVING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("The data directory is already being moved. Wait for it to finish.".into());
    }
    // Auto-park and live-reload watchers off first: every project folder the move deletes
    // would otherwise remove its site, writing under the old folder while it is deleted (#199).
    // The guard turns them back on (and allows another move) unless the move went through,
    // also when this op is dropped part way.
    engine.pause_for_data_move();
    let guard = MoveGuard { engine: engine.clone(), current: current.clone(), target: target.clone(), done: false };
    tracing::warn!("relocateDataDir: stopping services…");
    let stopped = Box::pin(engine.stop_all()).await;
    // Never move under a running server (a copy of live database files, then the old folder
    // deleted under it): every unit must be stopped and no image under <data>/services alive.
    // The guard (dropped here) turns the watchers back on.
    let blockers = move_blockers(engine).await;
    if stopped.is_err() || !blockers.is_empty() {
        let message = crate::app::data_dir::move_blocked_message(&blockers, stopped.as_ref().err().map(String::as_str));
        tracing::warn!("relocateDataDir: refused: {message}");
        return Err(message);
    }
    tracing::warn!("relocateDataDir: services stopped");
    let t = target.clone();
    let c = current.clone();
    // The guard goes with the blocking move, so a dropped op can't re-arm the watchers on a
    // folder that is still being moved.
    let (left, stayed) = tokio::task::spawn_blocking(move || {
        let mut guard = guard; // the whole guard, not just the field (closures capture fields)
        let stayed = if crate::app::data_dir::is_drive_root(&c) { crate::app::data_dir::drive_root(&c).unsure } else { vec![] };
        let r = crate::app::data_dir::move_data(&c, &t, &|m| tracing::warn!("relocateDataDir: {m}"));
        guard.done = r.is_ok();
        r.map(|left| (left, stayed))
    })
    .await
    .map_err(|e| e.to_string())??;
    // The daemon still runs on the old folder: the window relaunches EnvKit on an ok; a CLI or
    // MCP caller is told to (later moves are refused until then, MOVED_AWAY).
    Ok(moved_answer(&current, &target, left, &stayed))
}

/// The answer of a move that went through. With `stayed` the window waits for the user to read it.
fn moved_answer(current: &std::path::Path, target: &std::path::Path, left: usize, stayed: &[String]) -> Value {
    let message = if let Some(note) = crate::app::data_dir::stayed_note(current, target, stayed) {
        format!("Data directory moved. {note} Restart EnvKit to use the new location.")
    } else if left > 0 {
        let left = if left >= crate::app::data_dir::MAX_DELETE_FAILURES { format!("{left}+") } else { left.to_string() };
        format!(
            "Data directory moved. {left} file(s) at {} were in use and stayed there; EnvKit no longer uses them, so you can delete that folder after the restart. Restarting EnvKit…",
            current.display()
        )
    } else {
        "Data directory moved — restarting EnvKit to use the new location…".to_string()
    };
    let mut answer = json!({ "ok": true, "message": message, "path": target, "restartRequired": true });
    if !stayed.is_empty() {
        answer["stayed"] = json!(stayed.iter().map(|n| current.join(n)).collect::<Vec<_>>());
    }
    answer
}

/// migration.adopt: as useExistingDataDir (services stop first), on the Electron app's folder.
async fn adopt_electron(engine: &Arc<Engine>) -> Result<Value, String> {
    let current = crate::app::data_dir::resolve(&engine.data.root().to_string_lossy());
    let c = current.clone();
    let already = tokio::task::spawn_blocking(move || {
        let f = crate::app::migration::find().ok_or("No EnvKit (Electron) install was found on this computer.")?;
        if crate::app::migration::electron_running(&f.dir, std::time::Duration::from_millis(1500)) {
            return Err("EnvKit (the current app) is running on that data directory. Quit it from its tray menu, then try again.".to_string());
        }
        crate::app::data_dir::check_existing(&c, &f.dir).map(|m| m.is_some())
    })
    .await
    .map_err(|e| e.to_string())??;
    if !already {
        let _ = Box::pin(engine.stop_all()).await;
    }
    tokio::task::spawn_blocking(move || crate::app::migration::adopt(&current)).await.map_err(|e| e.to_string())?
}

/// useExistingDataDir.
async fn use_existing(engine: &Arc<Engine>, dir: &str) -> Result<Value, String> {
    let target = crate::app::data_dir::resolve(dir);
    let current = crate::app::data_dir::resolve(&engine.data.root().to_string_lossy());
    if let Some(message) = crate::app::data_dir::check_existing(&current, &target)? {
        return Ok(json!({ "ok": true, "message": message, "path": target }));
    }
    let _ = Box::pin(engine.stop_all()).await;
    crate::app::data_dir::write_pointer(Some(&target))?;
    Ok(json!({ "ok": true, "message": "Now using the existing data directory — restarting EnvKit to load it…", "path": target }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_a_move_names_the_folders_that_stayed() {
        let (cur, to) = (std::path::Path::new("drive"), std::path::Path::new("new"));
        let r = moved_answer(cur, to, 0, &["backups".into(), "bin".into()]);
        let (a, b) = (cur.join("backups"), cur.join("bin"));
        assert_eq!(
            r["message"],
            format!(
                "Data directory moved. These folders stayed where they are, because not everything in them is EnvKit's: {}, {}. If EnvKit misses something from them, copy it into new. Restart EnvKit to use the new location.",
                a.display(),
                b.display()
            )
        );
        assert_eq!(r["stayed"], json!([a, b]));
        let r = moved_answer(cur, to, 0, &[]);
        assert!(r.get("stayed").is_none() && !r["message"].as_str().unwrap_or_default().contains("stayed"), "{r}");
    }
}
