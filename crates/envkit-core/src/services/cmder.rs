//! Cmder (Windows): Electron's engine/cmder.ts (install from the mirror, Clink in cmd's AutoRun,
//! EnvKit's PATH in profile.d), engine/cmder-aliases.ts (user_aliases.cmd and the projects alias)
//! and engine/windows-terminal.ts (a "Cmder (EnvKit)" profile in Windows Terminal's settings).
//! The file logic is plain and tested on every OS; the ops refuse off Windows as Electron does.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::services::installer::Fetch;
use crate::base::paths::DataDir;

/// Self-hosted on the envkit-releases `services` release; cmderdev upstream stays the fallback.
pub const MIRROR_URL: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services/cmder_mini-1.3.25.zip";
pub const UPSTREAM_URL: &str = "https://github.com/cmderdev/cmder/releases/download/v1.3.25/cmder_mini.zip";
pub const VERSION: &str = "1.3.25";
/// sha256 of cmder_mini.zip 1.3.25 (the mirror's copy and upstream's are the same file).
pub const SHA256: &str = "c0611777a5bee9952cfb0439bd903efe49248de99823a3127563c55e7fa1a5d8";
pub const DEFAULT_ALIAS: &str = "ekit-projects";
const PROFILE_CMD: &str = "envkit-path.cmd";
const PROFILE_PS1: &str = "envkit-path.ps1";
const WT_PROFILE_GUID: &str = "{2b8e3d1a-7c4f-4a9b-9d6e-0a1b2c3d4e5f}";
const WT_PROFILE_NAME: &str = "Cmder (EnvKit)";

/// EnvKit's own copy, `<data>/tools/cmder`: the only folder EnvKit installs Cmder into.
pub fn own_dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("cmder")
}

/// `general.cmder_dir` in config.toml: an existing Cmder the user linked on Tools → Terminal.
/// Blank or unreadable: none.
pub fn linked_dir_from(config_toml: &str) -> Option<PathBuf> {
    let v = toml::from_str::<toml::Value>(config_toml).ok()?;
    let raw = v.get("general")?.get("cmder_dir")?.as_str()?.trim().to_string();
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

/// `general.cmder_own_launch` in config.toml (see `OWN_LAUNCH_KEY`).
pub fn own_launch_from(config_toml: &str) -> bool {
    toml::from_str::<toml::Value>(config_toml).ok().and_then(|v| v.get("general")?.get(OWN_LAUNCH_KEY)?.as_bool()) == Some(true)
}

/// The linked Cmder folder, if the user picked one.
pub fn linked_dir(data: &DataDir) -> Option<PathBuf> {
    linked_dir_from(&std::fs::read_to_string(data.config_file()).unwrap_or_default())
}

/// The Cmder EnvKit uses: the linked folder, else its own copy.
pub fn dir(data: &DataDir) -> PathBuf {
    linked_dir(data).unwrap_or_else(|| own_dir(data))
}

/// Folder names compared the Windows way: separators unified, no trailing one, case ignored.
fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    s.trim_end_matches('\\').to_string()
}

/// The same folder, compared as `norm` does.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    norm(a) == norm(b)
}

/// Checks a folder the user wants to link: absolute, outside EnvKit's data folder (EnvKit may
/// clean that up), with Cmder.exe and vendor\init.bat in it. Returns the path to store.
pub fn validate_existing(input: &str, data_root: &Path) -> Result<PathBuf, String> {
    let raw = input.trim().trim_matches('"').trim();
    if raw.is_empty() {
        return Err("Pick the folder Cmder is in (the one with Cmder.exe).".into());
    }
    let mut s = raw.to_string();
    while s.len() > 3 && (s.ends_with('\\') || s.ends_with('/')) {
        s.pop();
    }
    let p = PathBuf::from(&s);
    if !p.is_absolute() {
        return Err(format!("{s} is not a full path — pick the folder Cmder is in."));
    }
    let (inside, root) = (norm(&p), norm(data_root));
    if inside == root || inside.starts_with(&format!("{root}\\")) {
        return Err(format!("{s} is inside EnvKit's data folder. Pick a Cmder folder of your own, or use Install Cmder for EnvKit's copy."));
    }
    if !p.is_dir() {
        return Err(format!("{s} does not exist."));
    }
    if !p.join("Cmder.exe").is_file() {
        return Err(format!("{s} has no Cmder.exe — pick the folder Cmder is in."));
    }
    if !p.join("vendor").join("init.bat").is_file() {
        return Err(format!("{s} has no vendor\\init.bat, so it is not a full Cmder folder."));
    }
    Ok(p)
}

pub fn init_bat(data: &DataDir) -> PathBuf {
    dir(data).join("vendor").join("init.bat")
}
pub fn clink_bat(data: &DataDir) -> PathBuf {
    dir(data).join("vendor").join("clink").join("clink.bat")
}
pub fn exe(data: &DataDir) -> PathBuf {
    dir(data).join("Cmder.exe")
}
pub fn installed(data: &DataDir) -> bool {
    init_bat(data).is_file()
}

/// getCmderStatus.
/// getCmderStatus, plus `linked` (the user's own Cmder) and `ownDir` (EnvKit's copy).
pub fn status(data: &DataDir) -> Value {
    let exe = exe(data);
    json!({ "installed": installed(data), "dir": dir(data), "initBat": init_bat(data), "exePath": if exe.is_file() { json!(exe) } else { Value::Null }, "linked": linked_dir(data).is_some(), "ownDir": own_dir(data), "ownLaunch": own_launch_from(&std::fs::read_to_string(data.config_file()).unwrap_or_default()) })
}

// ── aliases (cmder-aliases.ts) ───────────────────────────────────────────────────────────

/// `name=command` (Electron's ALIAS_LINE), never a `;` comment line.
fn alias_of(line: &str) -> Option<(String, String)> {
    let t = line.trim_start();
    if t.starts_with(';') {
        return None;
    }
    let (name, command) = t.split_once('=')?;
    let name = name.trim_end();
    if name.is_empty() {
        return None;
    }
    Some((name.to_string(), command.trim().to_string()))
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn lines(content: &str) -> Vec<String> {
    content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect()
}

/// isValidCmderAliasName: no whitespace and no `=`, not empty.
pub fn is_valid_alias_name(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c == '=')
}

/// listAliases: every alias line, the projects alias marked `managed`.
pub fn list_aliases(content: &str, managed: &str) -> Vec<Value> {
    lines(content).iter().filter_map(|l| alias_of(l)).map(|(name, command)| {
            let managed = same_name(&name, managed);
            json!({ "name": name, "command": command, "managed": managed })
        }).collect()
}

/// upsertAliasLine: rewrites the alias in place (keeping the file's spelling of its name) or
/// appends it after the last non-blank line; CRLF, one trailing newline.
pub fn upsert_alias_line(content: &str, name: &str, command: &str) -> String {
    let mut ls = lines(content);
    match ls.iter().position(|l| alias_of(l).is_some_and(|(n, _)| same_name(&n, name))) {
        Some(at) => {
            let kept = alias_of(&ls[at]).map(|(n, _)| n).unwrap_or_else(|| name.to_string());
            ls[at] = format!("{kept}={command}");
        }
        None => {
            while ls.last().is_some_and(|l| l.trim().is_empty()) {
                ls.pop();
            }
            ls.push(format!("{name}={command}"));
        }
    }
    ls.join("\r\n") + "\r\n"
}

/// removeAliasLine: the file unchanged when no line had that name.
pub fn remove_alias_line(content: &str, name: &str) -> String {
    let ls = lines(content);
    let kept: Vec<&String> = ls.iter().filter(|l| !alias_of(l).is_some_and(|(n, _)| same_name(&n, name))).collect();
    if kept.len() == ls.len() {
        return content.to_string();
    }
    kept.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\r\n")
}

/// envValue: a case-insensitive variable, trimmed, surrounding quotes dropped; blank = unset.
fn env_value(env: &[(String, String)], key: &str) -> Option<String> {
    let raw = env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.trim())?;
    let v = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(raw).trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// effectiveAliasFile: `%user_aliases%`, else `%CMDER_USER_CONFIG%\user_aliases.cmd`, else
/// `<cmder>\config\user_aliases.cmd` (the file Cmder's init.bat loads).
pub fn effective_alias_file(cmder_dir: &Path, env: &[(String, String)]) -> PathBuf {
    if let Some(explicit) = env_value(env, "user_aliases") {
        return PathBuf::from(explicit);
    }
    if let Some(user) = env_value(env, "CMDER_USER_CONFIG") {
        return PathBuf::from(user).join("user_aliases.cmd");
    }
    cmder_dir.join("config").join("user_aliases.cmd")
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Create {
    Always,
    IfDir,
    Never,
}

/// projectAliasTargets: EnvKit's own file (always), the effective one (when its folder exists)
/// and a `%CMDER_ROOT%` install's (only when the file exists); the same file once.
fn project_alias_targets(cmder_dir: &Path, env: &[(String, String)]) -> Vec<(PathBuf, Create)> {
    let mut targets = vec![(cmder_dir.join("config").join("user_aliases.cmd"), Create::Always), (effective_alias_file(cmder_dir, env), Create::IfDir)];
    if let Some(root) = env_value(env, "CMDER_ROOT") {
        targets.push((PathBuf::from(root).join("config").join("user_aliases.cmd"), Create::Never));
    }
    let mut seen = std::collections::HashSet::new();
    targets.retain(|(f, _)| seen.insert(f.to_string_lossy().replace('/', "\\").to_lowercase()));
    targets
}

/// projectAliasCommand: `cd /d "<projects dir>"` without a trailing separator.
pub fn project_alias_command(projects_dir: &str) -> String {
    let mut dir = projects_dir.trim().to_string();
    while dir.len() > 1 && (dir.ends_with('\\') || dir.ends_with('/')) && !(dir.len() == 3 && dir.as_bytes()[1] == b':') {
        dir.pop();
    }
    format!("cd /d \"{dir}\"")
}

/// Cmder's own header for user_aliases.cmd (init.bat replaces a header-less file).
pub const ALIASES_FILE_HEADER: &str = ";= @echo off\r\n;= rem Call DOSKEY and use this file as the macrofile\r\n;= %SystemRoot%\\system32\\doskey /listsize=1000 /macrofile=%0%\r\n;= rem In batch mode, jump to the end of the file\r\n;= goto:eof\r\n;= Add aliases below here\r\n";

/// withProjectAlias: the projects alias set once (in place, or appended), earlier names of it
/// dropped, an empty file seeded first.
pub fn with_project_alias(content: &str, name: &str, command: &str, previous: &[String], seed: &str) -> String {
    let base = if content.trim().is_empty() { seed } else { content };
    let drop: Vec<&String> = previous.iter().filter(|n| !n.is_empty() && !same_name(n, name)).collect();
    let mut out: Vec<String> = vec![];
    let mut placed = false;
    for line in lines(base) {
        match alias_of(&line) {
            Some((n, _)) if same_name(&n, name) => {
                if !placed {
                    out.push(format!("{name}={command}"));
                }
                placed = true;
            }
            Some((n, _)) if drop.iter().any(|d| same_name(d, &n)) => {}
            _ => out.push(line),
        }
    }
    if !placed {
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        out.push(format!("{name}={command}"));
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\r\n") + "\r\n"
}

fn seed_for(cmder_dir: &Path) -> String {
    std::fs::read_to_string(cmder_dir.join("vendor").join("user_aliases.cmd.default")).unwrap_or_else(|_| ALIASES_FILE_HEADER.to_string())
}

/// writeProjectAlias: every target that applies; one that can't be read, or is UTF-16 (cmd.exe
/// can't load it), is left alone with a warning. Returns the files written.
pub fn write_project_alias(cmder_dir: &Path, projects_dir: &str, name: &str, previous: &[String], env: &[(String, String)]) -> Vec<PathBuf> {
    let command = project_alias_command(projects_dir);
    let seed = seed_for(cmder_dir);
    let mut written = vec![];
    for (file, create) in project_alias_targets(cmder_dir, env) {
        let exists = file.is_file();
        if !exists && create == Create::Never {
            continue;
        }
        if !exists && create == Create::IfDir && !file.parent().is_some_and(Path::is_dir) {
            continue;
        }
        let before = match crate::base::atomic::read_to_edit_or_new(&file) {
            Ok(text) => text.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("Cmder alias: {}: {e}; not rewriting it", file.display());
                continue;
            }
        };
        let after = with_project_alias(&before, name, &command, previous, &seed);
        if after != before {
            let ok = file.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(&file, crate::base::atomic::edited_bytes(&after)).is_ok();
            if !ok {
                tracing::warn!("Cmder alias: could not update {}", file.display());
                continue;
            }
        }
        written.push(file);
    }
    written
}

fn process_env() -> Vec<(String, String)> {
    std::env::vars().collect()
}

/// The projects alias's name: `general.cmder_alias`, else ekit-projects (projectsAliasName).
pub fn alias_name(general: &std::collections::BTreeMap<String, Value>) -> String {
    let configured = general.get("cmder_alias").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if configured.is_empty() {
        DEFAULT_ALIAS.to_string()
    } else {
        configured
    }
}

/// ensureCmderProjectAlias: Windows, Cmder installed; an invalid configured name falls back.
/// A linked Cmder is the user's: EnvKit adds nothing to it on its own.
pub fn ensure_project_alias(data: &DataDir, projects_dir: &Path, configured: &str) {
    if !cfg!(windows) || !installed(data) || linked_dir(data).is_some() {
        return;
    }
    let dir = projects_dir.to_string_lossy().trim().to_string();
    if dir.is_empty() {
        return;
    }
    let name = if is_valid_alias_name(configured.trim()) { configured.trim() } else { DEFAULT_ALIAS };
    write_project_alias(&self::dir(data), &dir, name, &[], &process_env());
}

fn require_cmder(data: &DataDir) -> Result<(), String> {
    if installed(data) {
        Ok(())
    } else {
        Err("Install Cmder first — aliases live in its config folder.".into())
    }
}

fn read_alias_file(file: &Path) -> Result<String, String> {
    crate::base::atomic::read_to_edit_or_new(file).map(Option::unwrap_or_default).map_err(|e| format!("{}: {e}", file.display()))
}

fn write_alias_file(file: &Path, text: &str) -> Result<(), String> {
    std::fs::write(file, crate::base::atomic::edited_bytes(text)).map_err(|e| format!("{}: {e}", file.display()))
}

/// readCmderAliases.
pub fn read_aliases(data: &DataDir, managed: &str) -> Result<Vec<Value>, String> {
    require_cmder(data)?;
    Ok(list_aliases(&read_alias_file(&effective_alias_file(&dir(data), &process_env())).unwrap_or_default(), managed))
}

/// saveCmderAlias.
pub fn save_alias(data: &DataDir, name: &str, command: &str, managed: &str) -> Result<(), String> {
    require_cmder(data)?;
    let (name, command) = (name.trim(), command.trim());
    if !is_valid_alias_name(name) {
        return Err("Alias names cannot be empty or contain spaces or \"=\".".into());
    }
    if command.is_empty() || command.contains(['\r', '\n']) {
        return Err("The command cannot be empty or span several lines.".into());
    }
    if same_name(name, managed) {
        return Err("That name is EnvKit\u{2019}s projects alias — change it in Settings.".into());
    }
    let file = effective_alias_file(&dir(data), &process_env());
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let current = read_alias_file(&file)?;
    let base = if current.trim().is_empty() { seed_for(&dir(data)) } else { current };
    write_alias_file(&file, &upsert_alias_line(&base, name, command))
}

/// removeCmderAlias.
pub fn remove_alias(data: &DataDir, name: &str, managed: &str) -> Result<(), String> {
    require_cmder(data)?;
    if same_name(name.trim(), managed) {
        return Err("EnvKit\u{2019}s projects alias is managed from Settings.".into());
    }
    let file = effective_alias_file(&dir(data), &process_env());
    if !file.is_file() {
        return Ok(());
    }
    write_alias_file(&file, &remove_alias_line(&read_alias_file(&file)?, name.trim()))
}

// ── PATH in every Cmder tab (syncCmderEnvProfiles) ───────────────────────────────────────

/// Writes (or, for no paths, removes) config/profile.d/envkit-path.cmd and .ps1. Windows, Cmder
/// installed; best-effort. Always EnvKit's own copy: a linked Cmder is never written to.
pub fn sync_env_profiles(data: &DataDir, paths: &[String]) {
    if !cfg!(windows) || !own_dir(data).join("vendor").join("init.bat").is_file() {
        return;
    }
    let d = own_dir(data).join("config").join("profile.d");
    let (cmd, ps1) = (d.join(PROFILE_CMD), d.join(PROFILE_PS1));
    let dirs: Vec<&str> = paths.iter().map(String::as_str).filter(|p| !p.is_empty()).collect();
    if dirs.is_empty() {
        let _ = std::fs::remove_file(&cmd);
        let _ = std::fs::remove_file(&ps1);
        return;
    }
    let joined = dirs.join(";");
    let _ = std::fs::create_dir_all(&d);
    let _ = std::fs::write(&cmd, render_profile_cmd(&joined));
    let _ = std::fs::write(&ps1, render_profile_ps1(&joined));
}

pub fn render_profile_cmd(joined: &str) -> String {
    let joined = crate::base::process::batch_text(joined);
    format!("@echo off\r\n:: EnvKit managed PATH - auto-generated, do not edit (EnvKit rewrites it).\r\nset \"PATH={joined};%PATH%\"\r\n")
}
pub fn render_profile_ps1(joined: &str) -> String {
    format!("# EnvKit managed PATH - auto-generated, do not edit (EnvKit rewrites it).\r\n$env:Path = '{};' + $env:Path\r\n", joined.replace('\'', "''"))
}

// ── the linked Cmder, opened outside EnvKit (opt-in) ─────────────────────────────────────

/// `general.cmder_own_launch`: Tools → Terminal → "Also use EnvKit's tools when I open Cmder
/// myself". Off unless the user turns it on.
pub const OWN_LAUNCH_KEY: &str = "cmder_own_launch";
/// The line every file EnvKit writes into profile.d carries: only a file with it is EnvKit's.
const MANAGED_MARK: &str = "EnvKit managed PATH";

pub fn own_launch_on(general: &std::collections::BTreeMap<String, Value>) -> bool {
    general.get(OWN_LAUNCH_KEY) == Some(&Value::Bool(true))
}

/// The two files EnvKit may add to a linked Cmder: `config/profile.d/envkit-path.cmd` and `.ps1`.
/// Cmder's init runs every script in config/profile.d at startup, so a new file there is the
/// non-destructive hook: the user's own files (user_profile.cmd, other profile.d scripts) are
/// never opened.
pub fn own_launch_files(cmder_dir: &Path) -> [PathBuf; 2] {
    let d = cmder_dir.join("config").join("profile.d");
    [d.join(PROFILE_CMD), d.join(PROFILE_PS1)]
}

fn is_ours(file: &Path) -> bool {
    std::fs::read(file).is_ok_and(|b| String::from_utf8_lossy(&b).contains(MANAGED_MARK))
}

/// Writes EnvKit's PATH files into a linked Cmder's profile.d (no paths: removes them). Refused,
/// with nothing written, when the folder is no longer a Cmder or a file of the same name is the
/// user's own. Rewrites only when the content changed.
pub fn write_own_launch(cmder_dir: &Path, paths: &[String]) -> Result<(), String> {
    if !cmder_dir.join("vendor").join("init.bat").is_file() {
        return Err(format!("{} is not a Cmder folder anymore (no vendor\\init.bat).", cmder_dir.display()));
    }
    let [cmd, ps1] = own_launch_files(cmder_dir);
    for f in [&cmd, &ps1] {
        if f.exists() && !is_ours(f) {
            return Err(format!("{} already exists and is not EnvKit's. Rename it to let EnvKit add its PATH file.", f.display()));
        }
    }
    let dirs: Vec<&str> = paths.iter().map(String::as_str).filter(|p| !p.is_empty()).collect();
    if dirs.is_empty() {
        remove_own_launch(cmder_dir);
        return Ok(());
    }
    let joined = dirs.join(";");
    let d = cmd.parent().unwrap_or(cmder_dir);
    std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    for (f, body) in [(&cmd, render_profile_cmd(&joined)), (&ps1, render_profile_ps1(&joined))] {
        if std::fs::read(f).ok().as_deref() != Some(body.as_bytes()) {
            std::fs::write(f, body).map_err(|e| format!("{}: {e}", f.display()))?;
        }
    }
    Ok(())
}

/// Takes EnvKit's files out of a Cmder's profile.d: only files carrying EnvKit's mark; the
/// folder itself and everything else stay. A folder that is gone is fine.
pub fn remove_own_launch(cmder_dir: &Path) {
    for f in own_launch_files(cmder_dir) {
        if is_ours(&f) {
            let _ = std::fs::remove_file(&f);
        }
    }
}

/// Keeps the linked Cmder's files current with `paths` when the switch is on (Windows;
/// best-effort, called wherever EnvKit writes its PATH).
pub fn sync_own_launch(general: &std::collections::BTreeMap<String, Value>, paths: &[String]) {
    if !cfg!(windows) || !own_launch_on(general) {
        return;
    }
    let Some(dir) = general.get("cmder_dir").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { return };
    if let Err(e) = write_own_launch(Path::new(dir), paths) {
        tracing::warn!("Cmder PATH file not updated: {e}");
    }
}

// ── install ──────────────────────────────────────────────────────────────────────────────

/// The zip with the pinned checksum (mirror, then upstream). Test seam: ENVKIT_CMDER_URL
/// replaces both, checked against ENVKIT_CMDER_SHA256.
fn download(data: &DataDir, fetch: &dyn Fetch) -> Result<Vec<u8>, String> {
    let art = crate::services::installer::pinned_or_seam("Cmder", VERSION, SHA256, &[MIRROR_URL.into(), UPSTREAM_URL.into()], "ENVKIT_CMDER_URL", "ENVKIT_CMDER_SHA256")?;
    let cache = data.root().join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let zip = cache.join(format!("cmder_mini-{VERSION}.zip"));
    crate::services::installer::download_verified(&art, fetch, &zip).map_err(|e| format!("Cmder download failed: {e}"))?;
    let body = std::fs::read(&zip).map_err(|e| format!("{}: {e}", zip.display()));
    let _ = std::fs::remove_file(&zip);
    body
}

fn extract(body: Vec<u8>, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).map_err(|e| format!("zip: {e}"))?;
    zip.extract(dir).map_err(|e| format!("zip: {e}"))
}

/// installCmder: download (mirror, then upstream), extract into <data>/tools/cmder, retry once
/// with a fresh download when init.bat is missing, then Clink in cmd's AutoRun unless turned
/// off. Electron first adds a Defender exclusion for <data>/tools; this build has no such step
/// (no elevated helper for it yet, as the GitHub CLI install).
pub fn install(data: &DataDir, fetch: &dyn Fetch, register_autorun: bool, say: &dyn Fn(&str)) -> Result<Value, String> {
    if !cfg!(windows) {
        return Err("Cmder is only available on Windows.".into());
    }
    if let Some(linked) = linked_dir(data) {
        return Err(format!("EnvKit uses your Cmder in {}. Choose “Use EnvKit's copy” first to install its own.", linked.display()));
    }
    let d = own_dir(data);
    say("Downloading Cmder (with Clink)…");
    let body = download(data, fetch)?;
    say("Extracting Cmder…");
    extract(body, &d)?;
    if !installed(data) {
        say("Extraction incomplete — retrying with a fresh download…");
        extract(download(data, fetch)?, &d)?;
    }
    if !installed(data) {
        return Err(format!(
            "Cmder init script not found after extraction. Your antivirus may have quarantined files while extracting — allow the folder {} (or add an exclusion), then install Cmder again.",
            d.display()
        ));
    }
    if register_autorun {
        say("Enabling Clink in all cmd terminals…");
        let _ = register_clink_autorun(data);
    }
    say("Cmder installed.");
    Ok(status(data))
}

// ── Clink in cmd's AutoRun ───────────────────────────────────────────────────────────────

/// The AutoRun command `clink autorun install -- --quiet` leaves for this Clink.
fn clink_autorun_command(data: &DataDir) -> String {
    format!("\"{}\" inject --autorun --quiet", clink_bat(data).display())
}

/// Runs `"<clink.bat>" autorun <verb> [extra]` through cmd.exe (a .bat only runs there).
#[cfg(windows)]
fn run_clink(data: &DataDir, verb: &str, extra: &str) -> (bool, String) {
    use std::os::windows::process::CommandExt;
    let line = format!("\"{} autorun {verb}{}\"", crate::base::process::cmd_word(&clink_bat(data).to_string_lossy()), if extra.is_empty() { String::new() } else { format!(" {extra}") });
    let out = crate::base::process::std_command(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into())).args(["/s", "/c"]).raw_arg(line).stdin(std::process::Stdio::null()).output();
    match out {
        // clink's autorun verbs can exit non-zero on success: spawning without error is success.
        Ok(o) => (true, format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
        Err(_) => (false, String::new()),
    }
}
#[cfg(not(windows))]
fn run_clink(_data: &DataDir, _verb: &str, _extra: &str) -> (bool, String) {
    (false, String::new())
}

/// The registry stand-in for tests (ENVKIT_AUTORUN_FAKE), so a test never writes HKCU.
fn fake_autorun() -> Option<crate::os::cmd_autorun::FakeDeps> {
    std::env::var_os("ENVKIT_AUTORUN_FAKE").filter(|f| !f.is_empty()).map(|f| crate::os::cmd_autorun::FakeDeps(PathBuf::from(f)))
}

/// registerClinkAutorun: Windows, Clink present.
pub fn register_clink_autorun(data: &DataDir) -> bool {
    if !cfg!(windows) || !clink_bat(data).is_file() {
        return false;
    }
    if let Some(fake) = fake_autorun() {
        use crate::os::cmd_autorun::Deps;
        let ours = clink_autorun_command(data);
        let others: Vec<String> = fake.read("HKCU").map(|v| v.value).unwrap_or_default().split('&').map(str::trim).filter(|s| !s.is_empty() && !s.to_lowercase().contains("clink")).map(str::to_string).collect();
        let value = others.into_iter().chain(std::iter::once(ours)).collect::<Vec<_>>().join(" & ");
        return fake.write("HKCU", "REG_SZ", Some(&value));
    }
    run_clink(data, "install", "-- --quiet").0
}

/// isClinkAutorunLinked: cmd's AutoRun points at this Cmder's Clink.
pub fn clink_autorun_linked(data: &DataDir) -> bool {
    if !cfg!(windows) || !clink_bat(data).is_file() {
        return false;
    }
    let ours = dir(data).to_string_lossy().to_lowercase();
    if let Some(fake) = fake_autorun() {
        use crate::os::cmd_autorun::Deps;
        return fake.read("HKCU").is_some_and(|v| v.value.to_lowercase().contains(&ours));
    }
    run_clink(data, "show", "").1.to_lowercase().contains(&ours)
}

// ── Windows Terminal (windows-terminal.ts) ───────────────────────────────────────────────

/// Windows Terminal's settings.json files under `local` (%LOCALAPPDATA%): each packaged
/// install's LocalState, then the unpackaged one.
pub fn wt_settings_paths(local: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(local.join("Packages")) {
        let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in names {
            let lower = n.to_lowercase();
            if lower.starts_with("microsoft.windowsterminal_") || lower.starts_with("microsoft.windowsterminalpreview_") {
                let p = local.join("Packages").join(&n).join("LocalState").join("settings.json");
                if p.is_file() {
                    out.push(p);
                }
            }
        }
    }
    let unpackaged = local.join("Microsoft").join("Windows Terminal").join("settings.json");
    if unpackaged.is_file() && !out.contains(&unpackaged) {
        out.push(unpackaged);
    }
    out
}

/// %LOCALAPPDATA%; `ENVKIT_LOCALAPPDATA` (tests and UI runs) stands in for it here only, so the
/// window's own WebView2 data stays where it is.
fn local_app_data() -> Option<PathBuf> {
    ["ENVKIT_LOCALAPPDATA", "LOCALAPPDATA"].iter().find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty())).map(PathBuf::from)
}

/// getWindowsTerminalStatus.
pub fn wt_status() -> Value {
    let paths = if cfg!(windows) { local_app_data().map(|l| wt_settings_paths(&l)).unwrap_or_default() } else { vec![] };
    json!({ "installed": !paths.is_empty(), "settingsPaths": paths })
}

/// stripJsonc: comments out (strings kept), trailing commas dropped.
pub fn strip_jsonc(input: &str) -> String {
    let c: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let (mut i, n, mut in_str) = (0usize, c.len(), false);
    while i < n {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if in_str {
            out.push(ch);
            if ch == '\\' {
                if let Some(nx) = next {
                    out.push(nx);
                }
                i += 2;
                continue;
            }
            if ch == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && next == Some('/') {
            while i < n && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            i += 2;
            while i < n && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    // Trailing commas: `,` then only whitespace before `}` or `]`.
    let c: Vec<char> = out.chars().collect();
    let mut res = String::with_capacity(out.len());
    for (k, ch) in c.iter().enumerate() {
        if *ch == ',' {
            let rest = c[k + 1..].iter().find(|x| !x.is_whitespace());
            if matches!(rest, Some('}') | Some(']')) {
                continue;
            }
        }
        res.push(*ch);
    }
    res
}

fn cmder_profile(data: &DataDir) -> Map<String, Value> {
    let mut p = Map::new();
    p.insert("guid".into(), json!(WT_PROFILE_GUID));
    p.insert("name".into(), json!(WT_PROFILE_NAME));
    p.insert("commandline".into(), json!(format!("cmd.exe /s /k \"\"{}\"\"", init_bat(data).display())));
    p.insert("startingDirectory".into(), json!("%USERPROFILE%"));
    p.insert("hidden".into(), json!(false));
    let icon = dir(data).join("icons").join("cmder.ico");
    if icon.is_file() {
        p.insert("icon".into(), json!(icon));
    }
    p
}

/// upsertProfile: `profiles` as an array or `{ list }`; our GUID updated in place, else appended.
pub fn upsert_profile(settings: &mut Value, data: &DataDir) {
    let profile = cmder_profile(data);
    let Some(obj) = settings.as_object_mut() else { return };
    let list = match obj.get_mut("profiles") {
        Some(Value::Array(_)) => obj.get_mut("profiles").and_then(Value::as_array_mut),
        Some(Value::Object(o)) => {
            if !o.get("list").is_some_and(Value::is_array) {
                o.insert("list".into(), json!([]));
            }
            o.get_mut("list").and_then(Value::as_array_mut)
        }
        _ => {
            obj.insert("profiles".into(), json!({ "list": [] }));
            obj.get_mut("profiles").and_then(|p| p.get_mut("list")).and_then(Value::as_array_mut)
        }
    };
    let Some(list) = list else { return };
    match list.iter_mut().find(|p| p["guid"] == WT_PROFILE_GUID) {
        Some(Value::Object(existing)) => {
            for (k, v) in profile {
                existing.insert(k, v);
            }
        }
        _ => list.push(Value::Object(profile)),
    }
}

/// addCmderProfileToWindowsTerminal: {ok, updated, message?}; each settings.json backed up to
/// `.envkit-bak` and replaced atomically.
pub fn add_to_windows_terminal(data: &DataDir) -> Value {
    if !cfg!(windows) {
        return json!({ "ok": false, "updated": 0, "message": "Windows Terminal is Windows-only." });
    }
    if !installed(data) {
        return json!({ "ok": false, "updated": 0, "message": "Cmder is not installed yet — install it first." });
    }
    let paths = local_app_data().map(|l| wt_settings_paths(&l)).unwrap_or_default();
    if paths.is_empty() {
        return json!({ "ok": false, "updated": 0, "message": "Windows Terminal is not installed." });
    }
    let mut updated = 0;
    for p in paths {
        let done = (|| -> Option<()> {
            let raw = std::fs::read_to_string(&p).ok()?;
            let mut settings: Value = serde_json::from_str(&strip_jsonc(raw.trim_start_matches('\u{feff}'))).ok()?;
            upsert_profile(&mut settings, data);
            std::fs::copy(&p, PathBuf::from(format!("{}.envkit-bak", p.display()))).ok()?;
            let tmp = PathBuf::from(format!("{}.envkit-tmp", p.display()));
            std::fs::write(&tmp, serde_json::to_string_pretty(&settings).ok()?).ok()?;
            std::fs::rename(&tmp, &p).ok()
        })();
        if done.is_some() {
            updated += 1;
        }
    }
    if updated == 0 {
        return json!({ "ok": false, "updated": 0, "message": "Could not update Windows Terminal settings (could not parse settings.json)." });
    }
    json!({ "ok": true, "updated": updated })
}

/// openCmder: Cmder.exe, detached (`ENVKIT_CMDER_OPENER` stands in for it in tests).
pub fn open(data: &DataDir) -> Result<(), String> {
    let exe = exe(data);
    if !exe.is_file() {
        return Err("Cmder is not installed yet — install it first.".into());
    }
    let started = match std::env::var_os("ENVKIT_CMDER_OPENER").filter(|v| !v.is_empty()) {
        Some(custom) => crate::os::editor::spawn_detached(Path::new(&custom), &["cmder".into(), exe.clone().into()]),
        None => crate::base::process::std_command(&exe)
            .current_dir(dir(data))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut c| std::thread::spawn(move || c.wait()))
            .is_ok(),
    };
    if started {
        Ok(())
    } else {
        Err("Couldn't start Cmder — it may be blocked; try again in a moment.".into())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn aliases_parse_upsert_and_remove_as_electron() {
        let file = ";= @echo off\r\nls=ls --color $*\r\n ; commented=no\r\nART = php artisan $*\r\n\r\n";
        let l = list_aliases(file, "art");
        assert_eq!(l, vec![json!({ "name": "ls", "command": "ls --color $*", "managed": false }), json!({ "name": "ART", "command": "php artisan $*", "managed": true })]);
        // In place, keeping the file's spelling; a new one after the last non-blank line.
        assert_eq!(upsert_alias_line(file, "art", "php artisan"), ";= @echo off\r\nls=ls --color $*\r\n ; commented=no\r\nART=php artisan\r\n\r\n\r\n");
        assert_eq!(upsert_alias_line(file, "gs", "git status"), ";= @echo off\r\nls=ls --color $*\r\n ; commented=no\r\nART = php artisan $*\r\ngs=git status\r\n");
        assert_eq!(remove_alias_line(file, "LS"), ";= @echo off\r\n ; commented=no\r\nART = php artisan $*\r\n\r\n");
        assert_eq!(remove_alias_line(file, "nope"), file);
        assert!(is_valid_alias_name("ekit-projects") && !is_valid_alias_name("a b") && !is_valid_alias_name("a=b") && !is_valid_alias_name(""));
    }

    #[test]
    fn project_alias_is_seeded_placed_once_and_renamed() {
        assert_eq!(project_alias_command("C:\\Sites\\"), "cd /d \"C:\\Sites\"");
        assert_eq!(project_alias_command("C:\\"), "cd /d \"C:\\\"");
        let fresh = with_project_alias("", "ekit-projects", "cd /d \"C:\\S\"", &[], ALIASES_FILE_HEADER);
        assert_eq!(fresh, format!("{ALIASES_FILE_HEADER}ekit-projects=cd /d \"C:\\S\"\r\n"));
        let renamed = with_project_alias(&fresh, "p", "cd /d \"D:\\x\"", &["ekit-projects".into()], ALIASES_FILE_HEADER);
        assert!(renamed.ends_with(";= Add aliases below here\r\np=cd /d \"D:\\x\"\r\n") && !renamed.contains("ekit-projects"), "{renamed}");
        let twice = with_project_alias("p=a\r\nq=b\r\np=c\r\n", "p", "new", &[], ALIASES_FILE_HEADER);
        assert_eq!(twice, "p=new\r\nq=b\r\n");
    }

    #[test]
    fn alias_file_follows_cmder_env() {
        let d = Path::new("/c/cmder");
        let env = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert_eq!(effective_alias_file(d, &env(&[])), d.join("config").join("user_aliases.cmd"));
        assert_eq!(effective_alias_file(d, &env(&[("CMDER_USER_CONFIG", " \"/u/cfg\" ")])), Path::new("/u/cfg").join("user_aliases.cmd"));
        assert_eq!(effective_alias_file(d, &env(&[("USER_ALIASES", "/x/a.cmd"), ("CMDER_USER_CONFIG", "/u")])), Path::new("/x/a.cmd"));
        let t = project_alias_targets(d, &env(&[("cmder_root", "/c/cmder")]));
        assert_eq!(t.len(), 1, "the same file once: {t:?}");
    }

    #[test]
    fn project_alias_writes_targets_and_skips_utf16() {
        let tmp = tempfile::tempdir().unwrap();
        let cmder = tmp.path().join("cmder");
        let user = tmp.path().join("usercfg");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(cmder.join("vendor")).unwrap();
        std::fs::write(cmder.join("vendor").join("user_aliases.cmd.default"), ";= header\r\nls=ls\r\n").unwrap();
        let env = vec![("CMDER_USER_CONFIG".to_string(), user.to_string_lossy().into_owned())];
        let w = write_project_alias(&cmder, "C:\\P", "ekit-projects", &[], &env);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(std::fs::read_to_string(cmder.join("config").join("user_aliases.cmd")).unwrap(), ";= header\r\nls=ls\r\nekit-projects=cd /d \"C:\\P\"\r\n");
        std::fs::write(user.join("user_aliases.cmd"), [0xff, 0xfe, b'a', 0]).unwrap();
        assert_eq!(write_project_alias(&cmder, "C:\\P", "ekit-projects", &[], &env).len(), 1, "a UTF-16 file is left alone");
    }

    #[test]
    fn windows_terminal_profile_upsert_and_jsonc() {
        let raw = "// settings\n{\n  \"profiles\": { \"list\": [ { \"guid\": \"{x}\", \"name\": \"cmd // not a comment\" }, ], },\n  /* block */ \"theme\": \"dark\",\n}\n";
        let mut v: Value = serde_json::from_str(&strip_jsonc(raw)).unwrap();
        assert_eq!(v["profiles"]["list"][0]["name"], "cmd // not a comment");
        let data = DataDir::new(Path::new("/d"));
        upsert_profile(&mut v, &data);
        upsert_profile(&mut v, &data);
        let list = v["profiles"]["list"].as_array().unwrap();
        assert_eq!(list.len(), 2, "{v}");
        assert_eq!((list[1]["guid"].as_str(), list[1]["name"].as_str(), list[1]["startingDirectory"].as_str()), (Some(WT_PROFILE_GUID), Some(WT_PROFILE_NAME), Some("%USERPROFILE%")));
        let mut arr = json!({ "profiles": [] });
        upsert_profile(&mut arr, &data);
        assert_eq!(arr["profiles"].as_array().unwrap().len(), 1);
        let mut none = json!({});
        upsert_profile(&mut none, &data);
        assert_eq!(none["profiles"]["list"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn windows_terminal_settings_are_found_under_local_app_data() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("Packages").join("Microsoft.WindowsTerminal_8wekyb3d8bbwe").join("LocalState");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("settings.json"), "{}").unwrap();
        std::fs::create_dir_all(tmp.path().join("Packages").join("Other_1").join("LocalState")).unwrap();
        assert_eq!(wt_settings_paths(tmp.path()), vec![pkg.join("settings.json")]);
    }

    #[test]
    fn env_profiles_render_as_electron() {
        assert_eq!(render_profile_cmd("C:\\a;C:\\b"), "@echo off\r\n:: EnvKit managed PATH - auto-generated, do not edit (EnvKit rewrites it).\r\nset \"PATH=C:\\a;C:\\b;%PATH%\"\r\n");
        assert_eq!(render_profile_ps1("C:\\a"), "# EnvKit managed PATH - auto-generated, do not edit (EnvKit rewrites it).\r\n$env:Path = 'C:\\a;' + $env:Path\r\n");
    }

    fn fake_cmder(at: &Path) {
        std::fs::create_dir_all(at.join("vendor")).unwrap();
        std::fs::write(at.join("Cmder.exe"), b"").unwrap();
        std::fs::write(at.join("vendor").join("init.bat"), b"@echo off").unwrap();
    }

    fn link_in_config(data: &DataDir, to: &Path) {
        let v = toml::Value::String(to.to_string_lossy().into_owned());
        std::fs::create_dir_all(data.root()).unwrap();
        std::fs::write(data.config_file(), format!("[general]\ncmder_dir = {v}\n")).unwrap();
    }

    #[test]
    fn linked_dir_is_read_from_general_cmder_dir() {
        assert_eq!(linked_dir_from("[general]\ncmder_dir = 'C:\\cmder'\n"), Some(PathBuf::from("C:\\cmder")));
        assert_eq!(linked_dir_from("[general]\ncmder_dir = '  '\n"), None);
        assert_eq!(linked_dir_from("[general]\ncmder_alias = 'x'\n"), None);
        assert_eq!(linked_dir_from("not toml ["), None);
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        assert_eq!(dir(&data), own_dir(&data), "nothing linked: EnvKit's copy");
        let mine = tmp.path().join("cmder");
        link_in_config(&data, &mine);
        assert_eq!(dir(&data), mine);
        assert_eq!(init_bat(&data), mine.join("vendor").join("init.bat"));
        assert_eq!(exe(&data), mine.join("Cmder.exe"));
        let st = status(&data);
        assert_eq!(st["linked"], json!(true));
        assert_eq!(st["installed"], json!(false), "a linked folder that is gone is not installed");
        fake_cmder(&mine);
        assert_eq!(status(&data)["installed"], json!(true));
        assert_eq!(status(&data)["ownDir"], json!(own_dir(&data)));
    }

    #[test]
    fn an_existing_cmder_folder_is_validated() {
        let tmp = tempfile::tempdir().unwrap();
        let data_root = tmp.path().join("data");
        let mine = tmp.path().join("cmder");
        fake_cmder(&mine);
        assert_eq!(validate_existing(&mine.to_string_lossy(), &data_root).unwrap(), mine);
        // Quotes and a trailing separator from a pasted path are dropped.
        let pasted = format!("  \"{}{}\" ", mine.display(), std::path::MAIN_SEPARATOR);
        assert_eq!(validate_existing(&pasted, &data_root).unwrap(), mine);
        assert!(validate_existing("", &data_root).unwrap_err().contains("Pick the folder"));
        assert!(validate_existing("cmder", &data_root).unwrap_err().contains("not a full path"));
        assert!(validate_existing(&tmp.path().join("nope").to_string_lossy(), &data_root).unwrap_err().contains("does not exist"));
        let no_exe = tmp.path().join("half");
        fake_cmder(&no_exe);
        std::fs::remove_file(no_exe.join("Cmder.exe")).unwrap();
        assert!(validate_existing(&no_exe.to_string_lossy(), &data_root).unwrap_err().contains("no Cmder.exe"));
        let no_init = tmp.path().join("noinit");
        fake_cmder(&no_init);
        std::fs::remove_file(no_init.join("vendor").join("init.bat")).unwrap();
        assert!(validate_existing(&no_init.to_string_lossy(), &data_root).unwrap_err().contains("init.bat"));
        // EnvKit's own copy, or anything else under the data folder, is refused.
        let own = data_root.join("tools").join("cmder");
        fake_cmder(&own);
        assert!(validate_existing(&own.to_string_lossy(), &data_root).unwrap_err().contains("inside EnvKit's data folder"));
        assert!(validate_existing(&data_root.to_string_lossy(), &data_root).is_err());
        // A sibling whose name only starts like the data folder is fine.
        let sibling = tmp.path().join("data-cmder");
        fake_cmder(&sibling);
        assert!(validate_existing(&sibling.to_string_lossy(), &data_root).is_ok());
    }

    #[test]
    fn a_linked_cmder_is_never_written_to_or_installed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let mine = tmp.path().join("cmder");
        fake_cmder(&mine);
        link_in_config(&data, &mine);
        let snapshot = walk(&mine);
        sync_env_profiles(&data, &["C:\\envkit\\bin".into()]);
        ensure_project_alias(&data, &tmp.path().join("projects"), DEFAULT_ALIAS);
        assert_eq!(walk(&mine), snapshot, "no profile.d or alias file in the user's folder");
        if cfg!(windows) {
            let err = install(&data, &crate::services::installer::HttpFetch, false, &|_| {}).unwrap_err();
            assert!(err.contains("uses your Cmder"), "{err}");
            assert!(!own_dir(&data).exists(), "nothing downloaded or extracted");
        }
    }

    #[test]
    fn own_launch_setting_is_off_unless_set() {
        assert!(!own_launch_from(""));
        assert!(!own_launch_from("[general]\ncmder_dir = 'C:\\cmder'\n"));
        assert!(!own_launch_from("[general]\ncmder_own_launch = false\n"));
        assert!(own_launch_from("[general]\ncmder_own_launch = true\n"));
        let mut g = std::collections::BTreeMap::new();
        assert!(!own_launch_on(&g));
        g.insert(OWN_LAUNCH_KEY.to_string(), json!(true));
        assert!(own_launch_on(&g));
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        assert_eq!(status(&data)["ownLaunch"], json!(false));
    }

    #[test]
    fn own_launch_adds_only_envkits_files_and_removes_only_them() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join("cmder");
        fake_cmder(&mine);
        let pd = mine.join("config").join("profile.d");
        std::fs::create_dir_all(&pd).unwrap();
        std::fs::write(pd.join("mine.cmd"), b"@set FOO=1").unwrap();
        std::fs::write(mine.join("config").join("user_profile.cmd"), b"@rem mine").unwrap();
        let before = walk(&mine);

        write_own_launch(&mine, &["C:\\envkit\\php".into(), String::new(), "C:\\envkit\\node".into()]).unwrap();
        let [cmd, ps1] = own_launch_files(&mine);
        assert_eq!(std::fs::read_to_string(&cmd).unwrap(), render_profile_cmd("C:\\envkit\\php;C:\\envkit\\node"));
        assert_eq!(std::fs::read_to_string(&ps1).unwrap(), render_profile_ps1("C:\\envkit\\php;C:\\envkit\\node"));
        assert_eq!(std::fs::read(pd.join("mine.cmd")).unwrap(), b"@set FOO=1");
        assert_eq!(std::fs::read(mine.join("config").join("user_profile.cmd")).unwrap(), b"@rem mine");

        // Idempotent: the same paths again change nothing; new paths rewrite EnvKit's files.
        let snap = walk(&mine);
        write_own_launch(&mine, &["C:\\envkit\\php".into(), "C:\\envkit\\node".into()]).unwrap();
        assert_eq!(walk(&mine), snap);
        assert_eq!(std::fs::read_to_string(&cmd).unwrap(), render_profile_cmd("C:\\envkit\\php;C:\\envkit\\node"));
        write_own_launch(&mine, &["C:\\envkit\\php84".into()]).unwrap();
        assert!(std::fs::read_to_string(&cmd).unwrap().contains("C:\\envkit\\php84;%PATH%"));

        // Off: back to exactly the user's files; twice is fine.
        remove_own_launch(&mine);
        remove_own_launch(&mine);
        assert_eq!(walk(&mine), before);
        // No paths: nothing is left either.
        write_own_launch(&mine, &["C:\\x".into()]).unwrap();
        write_own_launch(&mine, &[]).unwrap();
        assert_eq!(walk(&mine), before);
    }

    #[test]
    fn own_launch_never_touches_a_users_file_of_the_same_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join("cmder");
        fake_cmder(&mine);
        let [cmd, ps1] = own_launch_files(&mine);
        std::fs::create_dir_all(cmd.parent().unwrap()).unwrap();
        std::fs::write(&cmd, b"@set PATH=C:\\tools;%PATH%").unwrap();
        let err = write_own_launch(&mine, &["C:\\envkit\\php".into()]).unwrap_err();
        assert!(err.contains("not EnvKit's"), "{err}");
        assert!(!ps1.exists(), "nothing written when one file is the user's");
        remove_own_launch(&mine);
        assert_eq!(std::fs::read(&cmd).unwrap(), b"@set PATH=C:\\tools;%PATH%");
    }

    #[test]
    fn own_launch_refuses_a_cmder_that_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("cmder");
        let err = write_own_launch(&gone, &["C:\\x".into()]).unwrap_err();
        assert!(err.contains("not a Cmder folder anymore"), "{err}");
        assert!(!gone.exists(), "no folder created");
        remove_own_launch(&gone);
        // Relinked: the old folder loses EnvKit's files, the new one gets them.
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        fake_cmder(&a);
        fake_cmder(&b);
        write_own_launch(&a, &["C:\\x".into()]).unwrap();
        remove_own_launch(&a);
        write_own_launch(&b, &["C:\\x".into()]).unwrap();
        assert!(!own_launch_files(&a)[0].exists() && own_launch_files(&b)[0].exists());
        assert!(same_folder(&a, Path::new(&format!("{}\\", a.display()))));
    }

    fn walk(p: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                out.push(e.path());
                out.extend(walk(&e.path()));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn unreadable_as_utf8_alias_file_keeps_its_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let cmder = tmp.path().join("cmder");
        std::fs::create_dir_all(cmder.join("config")).unwrap();
        std::fs::create_dir_all(cmder.join("vendor")).unwrap();
        let file = cmder.join("config").join("user_aliases.cmd");
        let mine: &[u8] = b";= header\r\ndocs=cd /d \"C:\\Donn\xe9es\"\r\n";
        std::fs::write(&file, mine).unwrap();
        assert_eq!(write_project_alias(&cmder, "C:\\P", "ekit-projects", &[], &[]), vec![file.clone()]);
        let after = std::fs::read(&file).unwrap();
        assert!(after.starts_with(mine), "{:?}", String::from_utf8_lossy(&after));
        assert!(String::from_utf8_lossy(&after).contains("ekit-projects=cd /d \"C:\\P\""));
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_for_a_moment_alias_file_is_waited_for() {
        let tmp = tempfile::tempdir().unwrap();
        let cmder = tmp.path().join("cmder");
        std::fs::create_dir_all(cmder.join("config")).unwrap();
        let file = cmder.join("config").join("user_aliases.cmd");
        std::fs::write(&file, "mine=dir\r\n").unwrap();
        let held = crate::base::atomic::test_files::hold_for_a_moment(&file);
        let written = write_project_alias(&cmder, "C:\\P", "ekit-projects", &[], &[]);
        held.join().unwrap();
        assert_eq!(written.len(), 1, "the alias is written once the file is free");
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("mine=dir\r\n"));
    }
}
