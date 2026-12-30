//! The window's half of the switch from the classic (Electron) EnvKit and back
//! (the engine's half is envkit-core migration.rs and switch_back.rs).
//!
//! - UI state hand-off: before the opt-in update installs this app, the classic app writes
//!   `<dataDir>/ui-state.json` (`{ "v": 1, "from": "electron", "localStorage": { … } }`). The first
//!   main window imports it from its initialization script, so the keys are there BEFORE the page
//!   reads localStorage (no onboarding or theme flash): a key is set only when this webview has no
//!   value for it. Once that page has loaded, the file is renamed `ui-state.imported.json`.
//! - First start on a classic install: `migration.adopt` runs once, from the first connection to
//!   the daemon (the launcher and the login item move over; the data is already in place). Only in
//!   a release build outside the click-through runner: a developer or test run never takes a real
//!   install over (`ENVKIT_AUTO_ADOPT=1` forces it for a test on a fixture).
//! - `switch_back` (Settings → Updates → "Switch back to classic EnvKit"): the engine downloads
//!   and verifies the newest classic installer (`switch.prepare`), hands the launcher and the
//!   login item back (`migration.unadopt`), then the installer runs the way electron-updater runs
//!   it and this app exits. The data folder is never touched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::{report_line, trace, under_runner, Shared};
use envkit_core::base::sync::Lock;

const UI_STATE: &str = "ui-state.json";
const UI_STATE_DONE: &str = "ui-state.imported.json";
/// The renderer's keys all start with `envkit-` or `envkit.` (ui). Never imported: the
/// stale-chunk reload guard (it belongs to one build's chunk names).
const SKIPPED_KEYS: &[&str] = &["envkit.staleChunkReloaded"];
const MAX_VALUE: usize = 256 * 1024;
const MAX_TOTAL: usize = 2 * 1024 * 1024;

/// The localStorage entries of a `ui-state.json` that may be imported.
pub(crate) fn ui_state_entries(text: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return vec![] };
    if v["v"] != json!(1) {
        return vec![];
    }
    let mut total = 0usize;
    v["localStorage"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| (k.starts_with("envkit-") || k.starts_with("envkit.")) && k.len() <= 200 && !SKIPPED_KEYS.contains(&k.as_str()))
                .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_string())))
                .filter(|(k, s)| {
                    total += k.len() + s.len();
                    s.len() <= MAX_VALUE && total <= MAX_TOTAL
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The initialization script that imports the entries (JSON is a JavaScript literal once `<` and
/// the two line separators JSON allows raw are escaped).
pub(crate) fn ui_state_js(entries: &[(String, String)]) -> String {
    let map: serde_json::Map<String, Value> = entries.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let lit = Value::Object(map).to_string().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029");
    format!("(()=>{{try{{const s={lit};let n=0;for(const k of Object.keys(s)){{if(localStorage.getItem(k)===null){{localStorage.setItem(k,s[k]);n++;}}}}window.__envkitUiStateImported=n;}}catch(_){{}}}})();\n")
}

/// The import script for this start, when the classic app left a `ui-state.json`.
pub(crate) fn ui_state_script(data: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data.join(UI_STATE)).ok()?;
    Some(ui_state_js(&ui_state_entries(&text)))
}

/// The page that carried the import has loaded: the file is done (once).
pub(crate) fn ui_state_imported(data: &Path) {
    let from = data.join(UI_STATE);
    if from.is_file() {
        let to = data.join(UI_STATE_DONE);
        let _ = std::fs::remove_file(&to);
        match std::fs::rename(&from, &to) {
            Ok(()) => trace("ui-state.json imported"),
            Err(e) => trace(&format!("ui-state.json could not be renamed: {e}")),
        }
    }
}

fn auto_adopt_allowed() -> bool {
    auto_adopt(envkit_core::base::identity::OFFICIAL, std::env::var("ENVKIT_AUTO_ADOPT").ok().as_deref(), under_runner())
}

/// Only the installed EnvKit takes a classic install over by itself; `ENVKIT_AUTO_ADOPT` decides
/// for tests.
fn auto_adopt(official: bool, asked: Option<&str>, under_runner: bool) -> bool {
    match asked {
        Some("1") => true,
        Some("0") => false,
        _ => official && !under_runner,
    }
}

/// First connection: take a classic install over, once (see the module comment).
pub(crate) async fn first_start(c: &envkitd::client::Client) {
    if !auto_adopt_allowed() {
        return;
    }
    let Ok(d) = c.call("migration.detect", Value::Null).await else { return };
    if d["needsAdoption"] != json!(true) {
        return;
    }
    match c.call("migration.adopt", Value::Null).await {
        Ok(r) => trace(&format!("switch: took the classic install over (launcher {}, login item removed {})", r["launcher"], r["electronLoginItemRemoved"])),
        // Not fatal: the app works on the data as it is; the next start tries again.
        Err(e) => trace(&format!("switch: the classic install was not taken over: {}", e.message)),
    }
}

/// Where this app is installed, when an installer put it there: the folder holding the Tauri
/// uninstaller (Windows), or the .app bundle (macOS).
fn installed_at(exe: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        let dir = exe.parent()?;
        dir.join("uninstall.exe").is_file().then(|| dir.to_path_buf())
    } else if cfg!(target_os = "macos") {
        let macos = exe.parent()?;
        let contents = macos.parent()?;
        let app = contents.parent()?;
        (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
    } else {
        None
    }
}

/// PowerShell that starts `script` (a .cmd) elevated and hidden; exit code 1 when the UAC prompt
/// is declined (Start-Process throws), so a "no" changes nothing.
pub(crate) fn elevated_cmd_command(script: &str) -> String {
    // `/s` and the second pair of quotes: with one pair cmd drops it for a path with `&` in it.
    let q = envkit_core::base::process::cmd_word(&script.replace('"', "")).replace('\'', "''");
    format!("try {{ Start-Process -FilePath $env:ComSpec -ArgumentList '/d','/s','/c','\"{q}\"' -Verb RunAs -WindowStyle Hidden -ErrorAction Stop }} catch {{ exit 1 }}")
}

fn start_handover(install: &Path, prepared: &Value, dir: &Path) -> Result<(), String> {
    let pid = std::process::id();
    if cfg!(windows) {
        let setup = prepared["file"].as_str().ok_or("The classic installer is missing.")?;
        let script = dir.join("switch-back.cmd");
        std::fs::write(&script, envkit_core::app::switch_back::windows_script(install, Path::new(setup), pid)).map_err(|e| format!("{}: {e}", script.display()))?;
        let mut cmd = envkit_core::base::process::std_command("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &elevated_cmd_command(&script.to_string_lossy())]);
        let st = cmd.status().map_err(|e| format!("powershell.exe: {e}"))?;
        if !st.success() {
            return Err("Switching back needs administrator rights to replace the app; the prompt was declined, nothing was changed.".into());
        }
        Ok(())
    } else {
        let app = prepared["app"].as_str().ok_or("The classic EnvKit app is missing.")?;
        let script = dir.join("switch-back.sh");
        std::fs::write(&script, envkit_core::app::switch_back::macos_script(install, Path::new(app), pid)).map_err(|e| format!("{}: {e}", script.display()))?;
        envkit_core::base::process::outliving_command("/bin/sh")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("could not start the switch: {e}"))
    }
}

/// Settings → Updates → "Switch back to classic EnvKit".
#[tauri::command]
pub(crate) async fn switch_back(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    let shared: Arc<Shared> = state.inner().clone();
    let c = shared.client.guard().clone().ok_or("EnvKit's engine is not running.")?;
    // 1. Download and verify first: a failure here has changed nothing.
    let prepared = c.call("switch.prepare", Value::Null).await.map_err(|e| e.message)?;
    let version = prepared["version"].as_str().unwrap_or("?").to_string();
    if under_runner() && std::env::var_os("ENVKIT_SWITCH_BACK_REAL").is_none() {
        // Under the click-through runner everything up to the hand-over runs; the binary under
        // test stays.
        let _ = report_line(&format!("switch-back {version}"));
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let install = installed_at(&exe).ok_or("This EnvKit was not put here by its installer, so it can't replace itself. Install classic EnvKit from the release page instead.")?;
    if cfg!(target_os = "macos") {
        // The swap renames the bundle in its folder: check that folder takes a new entry now,
        // while nothing has changed yet.
        let probe = install.parent().unwrap_or(Path::new("/")).join(format!(".envkit-switch-{}", std::process::id()));
        if std::fs::create_dir(&probe).is_err() {
            return Err("EnvKit can't replace itself in that folder. Install classic EnvKit from the release page instead.".into());
        }
        let _ = std::fs::remove_dir(&probe);
    }
    let dir = prepared["file"].as_str().and_then(|f| Path::new(f).parent().map(Path::to_path_buf)).ok_or("The classic installer is missing.")?;
    // 2. Hand the launcher and the login item back (the engine stops the services first: what
    //    runs now is written down, and comes back if the switch does not happen).
    crate::snapshot_running(&c).await;
    if let Err(e) = c.call("migration.unadopt", Value::Null).await {
        crate::restore_running(&c).await;
        return Err(e.message);
    }
    // 3. Start the hand-over; when it can't start, take the install over again and say why.
    if let Err(e) = start_handover(&install, &prepared, &dir) {
        if let Err(again) = c.call("migration.adopt", Value::Null).await {
            trace(&format!("switch: could not take the install over again: {}", again.message));
        }
        // `migration.unadopt` stopped every service: the ones that ran come back.
        crate::restore_running(&c).await;
        return Err(e);
    }
    trace(&format!("switch: handing over to classic EnvKit {version}"));
    // This app's own login item goes (the classic app registers its own from launch_on_login).
    {
        use tauri_plugin_autostart::ManagerExt;
        let _ = app.autolaunch().disable();
    }
    // The services are stopped already (unadopt), so the daemon ends quickly; waited for less
    // than the hand-over script waits for this window (30 s) before it runs the uninstaller.
    crate::stop_daemon_for_handover(&shared, &c, Duration::from_secs(20), false).await;
    shared.window.flush();
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_envkit_takes_a_classic_install_over_by_itself() {
        assert!(auto_adopt(true, None, false));
        assert!(!auto_adopt(false, None, false), "EnvKit Dev");
        assert!(!auto_adopt(true, None, true), "a dev runner");
        for official in [true, false] {
            assert!(auto_adopt(official, Some("1"), true), "asked for by a test");
            assert!(!auto_adopt(official, Some("0"), false));
        }
    }

    #[test]
    fn only_the_renderers_own_keys_are_imported() {
        let text = r#"{ "v": 1, "from": "electron", "localStorage": {
            "envkit-onboarded": "1", "envkit-theme": "dark", "envkit.seen.feat-x": "1", "envkit.sites.order": "[\"a\",\"b\"]",
            "envkit.staleChunkReloaded": "1", "other": "x", "envkit-number": 3 } }"#;
        let e = ui_state_entries(text);
        let keys: Vec<&str> = e.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["envkit-onboarded", "envkit-theme", "envkit.seen.feat-x", "envkit.sites.order"]);
        assert!(ui_state_entries(r#"{ "v": 2, "localStorage": { "envkit-theme": "dark" } }"#).is_empty());
        assert!(ui_state_entries("not json").is_empty());
    }

    #[test]
    fn the_script_sets_only_missing_keys_and_cannot_break_out() {
        let js = ui_state_js(&[("envkit-theme".into(), "</script><b>\u{2028}".into())]);
        assert!(js.contains("localStorage.getItem(k)===null") && js.contains("localStorage.setItem(k,s[k])"), "{js}");
        assert!(!js.contains("</script>") && !js.contains('\u{2028}') && js.contains("\\u003c/script>"), "{js}");
        assert!(js.starts_with("(()=>{try{const s={\"envkit-theme\":"), "{js}");
    }

    #[test]
    fn imported_once() {
        let d = std::env::temp_dir().join(format!("envkit-ui-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(ui_state_script(&d).is_none());
        std::fs::write(d.join(UI_STATE), r#"{"v":1,"from":"electron","localStorage":{"envkit-onboarded":"1"}}"#).unwrap();
        assert!(ui_state_script(&d).unwrap().contains("\"envkit-onboarded\":\"1\""));
        ui_state_imported(&d);
        assert!(!d.join(UI_STATE).exists() && d.join(UI_STATE_DONE).is_file());
        assert!(ui_state_script(&d).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_elevated_start_quotes_the_script() {
        let c = elevated_cmd_command(r"C:\ProgramData\envkit\cache\switch-back\switch-back.cmd");
        assert!(c.contains(r#"'/d','/s','/c','""C:\ProgramData\envkit\cache\switch-back\switch-back.cmd""'"#) && c.contains("-Verb RunAs") && c.ends_with("catch { exit 1 }"), "{c}");
        assert!(elevated_cmd_command(r"C:\O'Brien\s.cmd").contains("O''Brien"));
    }

    /// The same line without the UAC prompt, which no test can answer.
    #[cfg(windows)]
    #[test]
    fn the_elevated_start_finds_the_script_in_any_folder() {
        let tmp = std::env::temp_dir().join(format!("envkit-elevated-{}", std::process::id()));
        for name in ["R&D", "a b&c", "100%PATH%", "a^b", "wow!", "a (b)", "it's, y=z", "مشروع & x"] {
            let dir = tmp.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("switch-back.cmd");
            std::fs::write(&script, "@echo ok>\"%~dp0ran.txt\"\r\n").unwrap();
            let line = elevated_cmd_command(&script.to_string_lossy());
            let plain = line.replace("-Verb RunAs -WindowStyle Hidden", "-NoNewWindow -Wait");
            assert_ne!(line, plain);
            let out = envkit_core::base::process::std_command("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &plain]).output().unwrap();
            assert!(dir.join("ran.txt").is_file(), "{name}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
