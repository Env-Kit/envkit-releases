//! The Windows-only parts of Settings and Tools: elevation (main/index.ts, elevation-policy.ts),
//! Cmder (engine/cmder.ts, cmder-aliases.ts, windows-terminal.ts) and the Git Bash context
//! menu (engine/git.ts). Off Windows each answers as Electron does there.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::base::paths::DataDir;

/// `domain\user` case-folded (accountId), or the user name off Windows.
fn current_account() -> String {
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    match std::env::var("USERDOMAIN") {
        Ok(d) if cfg!(windows) && !d.is_empty() => format!("{d}\\{user}").to_lowercase(),
        _ => user.to_lowercase(),
    }
}

#[cfg(unix)]
pub(crate) fn is_elevated() -> bool {
    nix::unistd::geteuid().is_root()
}

#[cfg(windows)]
pub(crate) fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: a token handle of this process, read into a correctly sized struct and closed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, (&mut elev as *mut TOKEN_ELEVATION).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

/// The run-as-user preference file (elevation-policy.ts: `%LOCALAPPDATA%\envkit.run-as-user`;
/// this build's own name, in the folder that holds its data-dir pointer: `%LOCALAPPDATA%`, or the
/// run's folder under the ENVKIT_DATADIR_POINTER test seam).
fn run_as_user_pref() -> Option<std::path::PathBuf> {
    crate::app::data_dir::pointer_path().parent().map(|d| d.join("envkit.run-as-user"))
}

/// envkit:elevation:status. The account-mismatch detection (an elevated session under another
/// account) reads launcher arguments this build never passes, so it is always false here.
pub fn elevation_status() -> Value {
    json!({
        "supported": cfg!(windows),
        "elevated": is_elevated(),
        "envOptOut": std::env::var("ENVKIT_NO_ADMIN").as_deref() == Ok("1"),
        "runAsUser": run_as_user_pref().is_some_and(|p| p.exists()),
        "accountMismatch": false,
        "launchedBy": Value::Null,
        "runningAs": current_account(),
    })
}

/// envkit:elevation:setRunAsUser. The data folder ACL grant Electron makes for an elevated
/// session is not ported: `dataDirAccess` is `unchanged`.
pub fn set_run_as_user(_data: &DataDir, on: bool) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("Only applies on Windows.".into());
    }
    let file = run_as_user_pref().ok_or("Could not determine your Windows profile folder.")?;
    if !on {
        let _ = std::fs::remove_file(&file);
        return Ok(json!({ "runAsUser": false }));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, "1").map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(json!({ "runAsUser": true, "dataDirAccess": "unchanged" }))
}

/// EnvKit's own GitHub CLI (services/gh_tool.rs installs it).
pub fn gh_dir(data: &DataDir) -> std::path::PathBuf {
    data.root().join("tools").join("gh")
}

pub fn gh_exe(data: &DataDir) -> std::path::PathBuf {
    gh_dir(data).join("bin").join("gh.exe")
}

/// Whether `file` starts with "MZ", as a Windows executable does. A missing or cut-off file is
/// `Ok(false)`; an error means it could not be read just now (held by an antivirus scan).
pub fn probe_exe(file: &std::path::Path) -> std::io::Result<bool> {
    use std::io::{ErrorKind, Read};
    let mut head = [0u8; 2];
    match std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) => Ok(head == *b"MZ"),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::UnexpectedEof) => Ok(false),
        Err(e) => Err(e),
    }
}

/// isRunnableExe: a truncated download or an antivirus stub made every `gh` spawn fail while
/// EnvKit counted gh as installed.
pub fn is_runnable_exe(file: &std::path::Path) -> bool {
    probe_exe(file).unwrap_or(false)
}

/// `where.exe gh` found a gh.exe (getGhStatus's system half; Windows only).
pub fn system_gh() -> bool {
    system_gh_path().is_some()
}

/// findSystemGhSync: the first `where.exe gh` line ending in gh.exe that exists.
pub fn system_gh_path() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let out = crate::base::process::std_command("where.exe").arg("gh").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().map(str::trim).find(|l| l.to_lowercase().ends_with("gh.exe")).map(std::path::PathBuf::from).filter(|p| p.exists())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The Explorer keys "Git Bash Here" lives under (engine/git.ts CTX_MENU_KEYS): a folder
/// (Directory\shell, the clicked folder is %1) and a folder's background (%V). HKCU, so no
/// elevation; an EnvKit-owned key name, so removing it never touches the user's own entries.
const CTX_MENU_KEYS: [&str; 2] = [
    "HKCU\\Software\\Classes\\Directory\\shell\\EnvKitGitBash",
    "HKCU\\Software\\Classes\\Directory\\Background\\shell\\EnvKitGitBash",
];
#[cfg(windows)]
const CTX_MENU_KEY: &str = CTX_MENU_KEYS[0];

/// isGitBashContextMenuInstalled: `reg.exe query` of the first key succeeds (read-only).
pub fn git_context_menu_installed() -> bool {
    #[cfg(windows)]
    {
        crate::base::process::std_command("reg.exe")
            .args(["query", CTX_MENU_KEY])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The `reg.exe` argument lists that add (`Some(bash)`) or remove (`None`) the entry, in order
/// (setGitBashContextMenu).
fn context_menu_reg_args(bash: Option<&str>) -> Vec<Vec<String>> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut out = Vec::new();
    for base in CTX_MENU_KEYS {
        match bash {
            Some(bash) => {
                let target = if base.contains("Background") { "%V" } else { "%1" };
                let command = format!("\"{bash}\" \"--cd={target}\"");
                let sub = format!("{base}\\command");
                out.push(s(&["add", base, "/ve", "/d", "Git Bash Here", "/f"]));
                out.push(s(&["add", base, "/v", "Icon", "/d", bash, "/f"]));
                out.push(s(&["add", &sub, "/ve", "/d", &command, "/f"]));
            }
            None => out.push(s(&["delete", base, "/f"])),
        }
    }
    out
}

/// Add/remove with `run` doing one `reg.exe` call: an add stops at the first failure, a remove
/// ignores one (the key is already gone). `bash` is the resolved Git Bash (bundled or system).
fn apply_context_menu(enable: bool, bash: Option<&std::path::Path>, run: &mut dyn FnMut(&[String]) -> Result<(), String>) -> Result<(), String> {
    if !enable {
        for args in context_menu_reg_args(None) {
            let _ = run(&args);
        }
        return Ok(());
    }
    let bash = bash.filter(|b| b.is_file()).ok_or("Git Bash is not installed yet — install Git first.")?;
    for args in context_menu_reg_args(Some(&bash.to_string_lossy())) {
        run(&args)?;
    }
    Ok(())
}

/// setGitBashContextMenu: the resulting installed state.
pub fn set_git_context_menu(data: &DataDir, enable: bool) -> Result<bool, String> {
    if !cfg!(windows) {
        return Err("The Git Bash context menu is Windows-only.".into());
    }
    let status = crate::sites::git::status(data);
    let installed = status["installed"].as_bool().unwrap_or(false);
    let bash = status["bashExe"].as_str().filter(|_| installed).map(std::path::PathBuf::from);
    apply_context_menu(enable, bash.as_deref(), &mut |args| {
        let ok = crate::base::process::std_command("reg.exe")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            Ok(())
        } else {
            Err(format!("Couldn't write the Explorer menu entry (reg.exe {}).", args.first().map(String::as_str).unwrap_or("")))
        }
    })?;
    Ok(git_context_menu_installed())
}

/// The cmder.* ops (engine/cmder.ts, cmder-aliases.ts, windows-terminal.ts; orchestrator's
/// getCmderStatus … removeCmderAlias). Off Windows: Cmder is never installed (its status reads
/// the data folder), the alias list is empty and Windows Terminal is absent; the actions are
/// refused with Electron's words.
pub async fn cmder_op(engine: &Arc<Engine>, name: &str, params: &Value) -> Result<Value, String> {
    use crate::services::cmder;
    let data = engine.data.clone();
    let cfg = engine.config.get();
    let managed = cmder::alias_name(&cfg.general);
    // Cmder's PATH profile and the projects alias, refreshed as Electron does around each action.
    let refresh = || {
        let paths = crate::os::env_path::collect(&cfg.general, &engine.env_candidates());
        cmder::sync_env_profiles(&data, &paths);
        cmder::sync_own_launch(&cfg.general, &paths);
        cmder::ensure_project_alias(&data, &crate::engine::projects_dir_of(&cfg, &data), &managed);
    };
    match name {
        "cmder.status" => Ok(cmder::status(&data)),
        "cmder.wtStatus" => Ok(cmder::wt_status()),
        "cmder.listAliases" if !cfg!(windows) => Ok(json!([])),
        _ if !cfg!(windows) => Err("Cmder is only available on Windows.".into()),
        "cmder.install" => {
            let register = cfg.general.get("clink_autorun") != Some(&Value::Bool(false));
            let rec = crate::base::progress::Recorder::default();
            let (d2, r2) = (data.clone(), rec.clone());
            let mut st = tokio::task::spawn_blocking(move || cmder::install(&d2, &crate::services::installer::HttpFetch, register, &|m| r2.say(m, None))).await.map_err(|e| e.to_string())??;
            refresh();
            st["progress"] = json!(rec.lines());
            Ok(st)
        }
        "cmder.open" => {
            if cmder::exe(&data).is_file() {
                refresh();
            }
            cmder::open(&data)?;
            Ok(Value::Null)
        }
        "cmder.relink" => {
            if !cmder::installed(&data) {
                return Err("Install Cmder first, then re-link Clink.".into());
            }
            let d2 = data.clone();
            let ok = tokio::task::spawn_blocking(move || cmder::register_clink_autorun(&d2)).await.map_err(|e| e.to_string())?;
            refresh();
            let d3 = data.clone();
            let linked = tokio::task::spawn_blocking(move || cmder::clink_autorun_linked(&d3)).await.map_err(|e| e.to_string())?;
            Ok(json!({ "ok": ok, "linked": linked }))
        }
        "cmder.link" => {
            let input = params.get("path").and_then(Value::as_str).unwrap_or_default();
            let picked = cmder::validate_existing(input, data.root())?;
            let stored = picked.to_string_lossy().into_owned();
            let before = cmder::linked_dir(&data);
            engine
                .config
                .update(|c| {
                    c.general.insert("cmder_dir".into(), Value::String(stored));
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            // Another folder: EnvKit's PATH files leave the old one, and follow to the new one
            // when "Also use EnvKit's tools when I open Cmder myself" is on.
            if let Some(old) = before.filter(|o| !cmder::same_folder(o, &picked)) {
                cmder::remove_own_launch(&old);
            }
            let cfg = engine.config.get();
            cmder::sync_own_launch(&cfg.general, &crate::os::env_path::collect(&cfg.general, &engine.env_candidates()));
            Ok(cmder::status(&data))
        }
        "cmder.unlink" => {
            // Only the setting goes, and EnvKit's own PATH files if the user had let it add them;
            // everything else in the user's folder is left exactly as it is.
            if let Some(old) = cmder::linked_dir(&data) {
                cmder::remove_own_launch(&old);
            }
            engine
                .config
                .update(|c| {
                    c.general.remove("cmder_dir");
                    c.general.remove(cmder::OWN_LAUNCH_KEY);
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            Ok(cmder::status(&data))
        }
        "cmder.setOwnLaunch" => {
            let on = params.get("on").and_then(Value::as_bool).unwrap_or(false);
            let linked = cmder::linked_dir(&data);
            if on {
                let Some(dir) = linked else { return Err("Link your own Cmder first (Use an existing Cmder…).".into()) };
                let paths = crate::os::env_path::collect(&cfg.general, &engine.env_candidates());
                let d2 = dir.clone();
                tokio::task::spawn_blocking(move || cmder::write_own_launch(&d2, &paths)).await.map_err(|e| e.to_string())??;
            } else if let Some(dir) = linked {
                cmder::remove_own_launch(&dir);
            }
            engine
                .config
                .update(|c| {
                    if on {
                        c.general.insert(cmder::OWN_LAUNCH_KEY.into(), Value::Bool(true));
                    } else {
                        c.general.remove(cmder::OWN_LAUNCH_KEY);
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            Ok(cmder::status(&data))
        }
        "cmder.addToWindowsTerminal" => Ok(cmder::add_to_windows_terminal(&data)),
        "cmder.listAliases" => {
            cmder::ensure_project_alias(&data, &crate::engine::projects_dir_of(&cfg, &data), &managed);
            Ok(json!(cmder::read_aliases(&data, &managed)?))
        }
        "cmder.saveAlias" => {
            let s = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            cmder::save_alias(&data, &s("name"), &s("command"), &managed)?;
            cmder::ensure_project_alias(&data, &crate::engine::projects_dir_of(&cfg, &data), &managed);
            Ok(json!(cmder::read_aliases(&data, &managed)?))
        }
        "cmder.removeAlias" => {
            let n = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            cmder::remove_alias(&data, &n, &managed)?;
            cmder::ensure_project_alias(&data, &crate::engine::projects_dir_of(&cfg, &data), &managed);
            Ok(json!(cmder::read_aliases(&data, &managed)?))
        }
        _ => Err(format!("{name} is not available in this build of EnvKit yet.")),
    }
}

#[cfg(test)]
mod context_menu_tests {
    use super::*;

    // The Settings toggle always failed with this.
    const REPORTED: &str = "Error occurred in handler for 'envkit:git:setContextMenu': Error: The Git Bash context menu is not available in this build of EnvKit yet.";

    fn fake_bash() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let bash = dir.path().join("bash.exe");
        std::fs::write(&bash, b"").unwrap();
        (dir, bash)
    }

    #[test]
    fn enabling_writes_both_keys_like_classic() {
        let (_d, bash) = fake_bash();
        let mut calls: Vec<Vec<String>> = Vec::new();
        apply_context_menu(true, Some(&bash), &mut |a| {
            calls.push(a.to_vec());
            Ok(())
        })
        .unwrap();
        let b = bash.to_string_lossy().to_string();
        let folder = format!("{}\\command", CTX_MENU_KEYS[0]);
        let folder_cmd = format!("\"{b}\" \"--cd=%1\"");
        let bg = format!("{}\\command", CTX_MENU_KEYS[1]);
        let bg_cmd = format!("\"{b}\" \"--cd=%V\"");
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0], ["add", CTX_MENU_KEYS[0], "/ve", "/d", "Git Bash Here", "/f"]);
        assert_eq!(calls[1], ["add", CTX_MENU_KEYS[0], "/v", "Icon", "/d", b.as_str(), "/f"]);
        assert_eq!(calls[2], ["add", folder.as_str(), "/ve", "/d", folder_cmd.as_str(), "/f"]);
        assert_eq!(calls[3], ["add", CTX_MENU_KEYS[1], "/ve", "/d", "Git Bash Here", "/f"]);
        assert_eq!(calls[5], ["add", bg.as_str(), "/ve", "/d", bg_cmd.as_str(), "/f"]);
    }

    #[test]
    fn enabling_without_git_says_install_git_first() {
        let mut calls = 0;
        let err = apply_context_menu(true, None, &mut |_| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err, "Git Bash is not installed yet — install Git first.");
        assert!(!REPORTED.contains(&err));
        assert_eq!(calls, 0);
    }

    #[test]
    fn a_failed_add_is_reported_and_stops() {
        let (_d, bash) = fake_bash();
        let mut calls = 0;
        let err = apply_context_menu(true, Some(&bash), &mut |_| {
            calls += 1;
            Err("denied".into())
        })
        .unwrap_err();
        assert_eq!(err, "denied");
        assert_eq!(calls, 1);
    }

    #[test]
    fn removing_deletes_both_keys_and_ignores_missing_ones() {
        let mut calls: Vec<Vec<String>> = Vec::new();
        apply_context_menu(false, None, &mut |a| {
            calls.push(a.to_vec());
            Err("absent".into())
        })
        .unwrap();
        assert_eq!(calls, [["delete", CTX_MENU_KEYS[0], "/f"], ["delete", CTX_MENU_KEYS[1], "/f"]]);
    }
}

#[cfg(all(test, windows))]
mod probe_exe_tests {
    use super::probe_exe;
    use std::os::windows::fs::OpenOptionsExt;

    /// A gh.exe that is there but held by another program is "unknown", not "not installed": the
    /// PATH list keeps a ticked entry then.
    #[test]
    fn an_exe_held_by_another_program_is_not_called_missing() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("gh.exe");
        assert!(!probe_exe(&exe).unwrap(), "missing");
        std::fs::write(&exe, b"M").unwrap();
        assert!(!probe_exe(&exe).unwrap(), "cut off");
        std::fs::write(&exe, b"MZ\x90\x00").unwrap();
        assert!(probe_exe(&exe).unwrap());
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&exe).unwrap();
        assert!(probe_exe(&exe).is_err(), "held");
    }
}
