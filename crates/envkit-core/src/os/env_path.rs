//! Tools → Environment Path (Electron's collect-env-paths.ts and windows-env.ts): which
//! folders EnvKit can put on the user's PATH, which of them are ticked, and writing them.
//!
//! Where PATH lives: on Windows the user (or machine) `Path` variable, read and written through
//! PowerShell's `[Environment]` like Electron; on macOS/Linux a managed block in the shell
//! profiles (`~/.zprofile`, `~/.zshrc`, `~/.profile`, fish's `conf.d/envkit.fish`).
//!
//! Test seam: `ENVKIT_PATH_TARGET` names a folder that stands in for both. On Windows the two
//! scopes are then the files `user.path` / `machine.path` in it (the registry is never read or
//! written, nothing is broadcast and no terminal opens); elsewhere it is the home folder the
//! profiles are written under (and `XDG_CONFIG_HOME` is ignored).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::engine::Engine;
use crate::base::identity::{IDENTITY, OFFICIAL};
use crate::base::paths::DataDir;
pub use crate::base::user_path::redirect;
use crate::base::user_path::scope_file;
use crate::base::winpath::PathApi;

const BRAND: &str = "envkit";
const LEGACY_BRAND: &str = "stacklet";
const BRAND_NAME: &str = "EnvKit";
pub const BLOCK_BEGIN: &str = IDENTITY.path_begin;
pub const BLOCK_END: &str = IDENTITY.path_end;
const MANIFEST: &str = "env-paths.json";
const SHELL_LAUNCHER: &str = "shell.cmd";
const BROADCAST_SCRIPT: &str = "broadcast-env.ps1";
const BROADCAST_PS1: &str = "$sig = @'\n[DllImport(\"user32.dll\", CharSet = CharSet.Auto)]\npublic static extern IntPtr SendMessageTimeout(\n  IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam,\n  uint fuFlags, uint uTimeout, out IntPtr lpdwResult);\n'@\nAdd-Type -MemberDefinition $sig -Name SendMessageTimeoutNative -Namespace EnvKitWin32\n[void][EnvKitWin32.SendMessageTimeoutNative]::SendMessageTimeout(\n  [IntPtr]0xffff, 0x1A, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$null)\n";

/// Competing local stacks whose folders on PATH shadow EnvKit's `php`/`mysql`.
const FOREIGN_STACK_MARKERS: [&str; 11] = ["laragon", "xampp", "wamp", "wamp64", "mamp", "appserv", "easyphp", "winnmp", "usbwebserver", "herd", "devkinsta"];

/// PATH entries that follow their parent once they are candidates (PATH_COMPANION_IDS).
pub const COMPANIONS: [(&str, &str); 2] = [("php:bin", "php:shims"), ("python:bin", "python:scripts")];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub label: String,
    pub path: String,
    pub service: String,
}

/// `path.normalize` of the host.
pub fn norm(p: &str) -> String {
    PathApi::native().normalize(p)
}

/// addCandidate: skipped without a folder or when an earlier entry has the same folder.
pub fn add(list: &mut Vec<Candidate>, id: &str, label: &str, service: &str, dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    let path = norm(&dir.to_string_lossy());
    if list.iter().any(|c| c.path == path) {
        return;
    }
    list.push(Candidate { id: id.into(), label: label.into(), path, service: service.into() });
}

/// resolveSelectedPathIds. Electron's defaults store `path_env_selected = []`, so a config
/// without the key has nothing ticked; only a stored value that isn't a list falls back to the
/// legacy `path_in_env` (all, unless it is false).
pub fn selected_ids(general: &BTreeMap<String, Value>, candidates: &[Candidate]) -> Vec<String> {
    let valid: HashSet<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
    match general.get("path_env_selected") {
        None | Some(Value::Array(_)) => {
            let stored = general.get("path_env_selected").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut selected: Vec<String> = stored.iter().filter_map(Value::as_str).filter(|id| valid.contains(id)).map(str::to_string).collect();
            for (parent, companion) in COMPANIONS {
                if selected.iter().any(|s| s == parent) && valid.contains(companion) && !selected.iter().any(|s| s == companion) {
                    selected.push(companion.to_string());
                }
            }
            selected
        }
        Some(_) if general.get("path_in_env") == Some(&Value::Bool(false)) => vec![],
        Some(_) => candidates.iter().map(|c| c.id.clone()).collect(),
    }
}

/// collectEnvPaths: the ticked candidates' folders, in candidate order.
pub fn collect(general: &BTreeMap<String, Value>, candidates: &[Candidate]) -> Vec<String> {
    let selected = selected_ids(general, candidates);
    candidates.iter().filter(|c| selected.contains(&c.id)).map(|c| c.path.clone()).collect()
}

/// pathSelectionWithTools: the stored selection once `requested` are ticked, which of them now
/// reach a terminal, and whether anything changed. Only folders that exist inside EnvKit's data
/// folder qualify (Node's is exempt: it can be nvm's).
pub fn selection_with_tools(general: &BTreeMap<String, Value>, candidates: &[Candidate], requested: &[String], managed_root: &Path, exists: &dyn Fn(&str) -> bool) -> (Vec<String>, Vec<String>, bool) {
    let current: Vec<String> = match general.get("path_env_selected") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        None => vec![],
        Some(_) => selected_ids(general, candidates),
    };
    let api = PathApi::native();
    let root = managed_root.to_string_lossy();
    let inside = |dir: &str| api.is_inside(dir, &root) && !api.is_inside(&root, dir);
    let eligible: Vec<String> = requested
        .iter()
        .filter(|id| candidates.iter().find(|c| &c.id == *id).is_some_and(|c| exists(&c.path) && (id.as_str() == "nodejs:bin" || inside(&c.path))))
        .cloned()
        .collect();
    // `[...new Set([...current, ...eligible])]`, compared by length with `current`.
    let selected = dedup(current.iter().chain(eligible.iter()).cloned());
    let changed = selected.len() != current.len();
    (selected, dedup(eligible.into_iter()), changed)
}

fn dedup(v: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for s in v {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// isForeignStackPath: a Laragon / XAMPP / WAMP / MAMP / … folder (a whole path segment).
pub fn is_foreign_stack_path(segment: &str) -> bool {
    norm(segment).to_lowercase().split(['\\', '/']).any(|p| FOREIGN_STACK_MARKERS.contains(&p))
}

fn under_data_dir(segment: &str, data_dir: &Path) -> bool {
    let n = norm(segment).to_lowercase();
    let d = norm(&data_dir.to_string_lossy()).to_lowercase();
    let sep = PathApi::native().sep();
    n == d || n.starts_with(&format!("{d}{sep}"))
}

/// isEnvkitOwnedPath: under the current data folder, or a path with an `envkit`/`stacklet`
/// folder together with a `services` or `tools` one (an old install, a moved data folder). To EnvKit
/// Dev (not `official`: identity.rs) those are the installed EnvKit's, which it must leave alone.
fn is_envkit_owned(segment: &str, data_dir: &Path, official: bool) -> bool {
    let n = norm(segment).to_lowercase();
    if n.is_empty() {
        return false;
    }
    if under_data_dir(segment, data_dir) {
        return true;
    }
    let parts: Vec<&str> = n.split(PathApi::native().sep()).collect();
    official && (parts.contains(&BRAND) || parts.contains(&LEGACY_BRAND)) && (parts.contains(&"services") || parts.contains(&"tools"))
}

/// isStaleEnvkitPath: owned and under another EnvKit root, or under this one but gone. A folder
/// under the data dir that exists was added by hand and stays (#178).
fn is_stale(segment: &str, data_dir: &Path, exists: &dyn Fn(&str) -> bool, official: bool) -> bool {
    if !is_envkit_owned(segment, data_dir, official) {
        return false;
    }
    if !under_data_dir(segment, data_dir) {
        return true;
    }
    !exists(segment)
}

/// keptPathEntries: what survives of an existing PATH scope. Only the last managed batch is
/// pruned, plus stale EnvKit folders and competing stacks.
pub fn kept_entries(existing: &[String], desired: &HashSet<String>, previous: &HashSet<String>, data_dir: &Path, exists: &dyn Fn(&str) -> bool, official: bool) -> Vec<String> {
    existing.iter().filter(|p| !(desired.contains(*p) || previous.contains(*p) || is_stale(p, data_dir, exists, official) || is_foreign_stack_path(p))).cloned().collect()
}

fn split_path(value: &str) -> Vec<String> {
    value.split(';').map(str::trim).filter(|p| !p.is_empty()).map(norm).collect()
}

fn manifest_path(data: &DataDir) -> PathBuf {
    data.root().join(MANIFEST)
}

/// loadManagedPaths: the folders EnvKit put on PATH last time (`<data>/env-paths.json`).
pub fn load_managed(data: &DataDir) -> Vec<String> {
    let text = std::fs::read_to_string(manifest_path(data)).unwrap_or_default();
    serde_json::from_str::<Value>(&text).ok().and_then(|v| v["paths"].as_array().cloned()).map(|a| a.iter().filter_map(Value::as_str).map(norm).collect()).unwrap_or_default()
}

/// saveManagedPaths: `JSON.stringify({ paths }, null, 2)`, as Electron rebuilds it (other keys dropped).
pub fn save_managed(data: &DataDir, paths: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(data.root()).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&json!({ "paths": paths })).map_err(|e| e.to_string())?;
    std::fs::write(manifest_path(data), text).map_err(|e| format!("{}: {e}", manifest_path(data).display()))
}

// --- shell profiles (macOS / Linux)

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileTarget {
    pub file: PathBuf,
    pub fish: bool,
    /// Fish only: written only when fish's own config folder exists (#165).
    pub only_if_dir_exists: Option<PathBuf>,
}

/// unixProfileTargets.
pub fn profile_targets(home: &Path, xdg_config_home: Option<&str>) -> Vec<ProfileTarget> {
    let config = xdg_config_home.filter(|x| x.starts_with('/')).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let fish_dir = config.join("fish");
    vec![
        ProfileTarget { file: home.join(".zprofile"), fish: false, only_if_dir_exists: None },
        ProfileTarget { file: home.join(".zshrc"), fish: false, only_if_dir_exists: None },
        ProfileTarget { file: home.join(".profile"), fish: false, only_if_dir_exists: None },
        ProfileTarget { file: fish_dir.join("conf.d").join(IDENTITY.fish_file), fish: true, only_if_dir_exists: Some(fish_dir) },
    ]
}

/// renderUnixPathLine.
pub fn render_line(paths: &[String], fish: bool) -> String {
    if fish {
        format!("set -gx PATH {} $PATH", paths.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(" "))
    } else {
        format!("export PATH=\"{}:$PATH\"", paths.join(":"))
    }
}

/// stripManagedBlock.
pub fn strip_block(body: &str) -> String {
    let Some(begin) = body.find(BLOCK_BEGIN) else { return body.to_string() };
    let Some(end_rel) = body[begin..].find(BLOCK_END) else {
        let head = body[..begin].trim_end_matches('\n');
        return if head.len() < body[..begin].len() { format!("{head}\n") } else { head.to_string() };
    };
    let end = begin + end_rel;
    let tail = match body[end..].find('\n') {
        Some(i) => &body[end + i + 1..],
        None => "",
    };
    let joined = format!("{}{tail}", &body[..begin]);
    collapse_newlines(&joined)
}

/// `.replace(/\n{3,}/g, '\n\n')`.
fn collapse_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = 0;
    for c in s.chars() {
        if c == '\n' {
            run += 1;
            if run <= 2 {
                out.push(c);
            }
        } else {
            run = 0;
            out.push(c);
        }
    }
    out
}

/// writeUnixProfileBlock: replace (or remove) EnvKit's block in one profile file.
pub fn write_profile_block(target: &ProfileTarget, paths: &[String]) -> std::io::Result<()> {
    let body = crate::base::atomic::read_to_edit_or_new(&target.file)?.unwrap_or_default();
    let stripped = strip_block(&body);
    let mut next = stripped.clone();
    if !paths.is_empty() {
        let block = format!("{BLOCK_BEGIN}\n{}\n{BLOCK_END}\n", render_line(paths, target.fish));
        next = if !stripped.is_empty() && !stripped.ends_with('\n') { format!("{stripped}\n{block}") } else { format!("{stripped}{block}") };
    }
    if next == body {
        return Ok(());
    }
    if next.trim().is_empty() {
        let _ = std::fs::remove_file(&target.file);
        return Ok(());
    }
    if target.only_if_dir_exists.as_ref().is_some_and(|d| !d.exists()) {
        return Ok(());
    }
    if let Some(dir) = target.file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&target.file, crate::base::atomic::edited_bytes(&next))
}

fn unix_targets() -> Vec<ProfileTarget> {
    match redirect() {
        Some(home) => profile_targets(&home, None),
        None => profile_targets(&crate::base::paths::home_dir(), std::env::var("XDG_CONFIG_HOME").ok().as_deref()),
    }
}

fn sync_unix(paths: &[String], data: &DataDir) -> Result<Value, String> {
    sync_profiles(paths, data, &unix_targets())
}

fn sync_profiles(paths: &[String], data: &DataDir, targets: &[ProfileTarget]) -> Result<Value, String> {
    let next: Vec<String> = paths.iter().map(|p| norm(p)).collect();
    let mut failed = vec![];
    for t in targets {
        if let Err(e) = write_profile_block(t, &next) {
            tracing::warn!("PATH block in {}: {e}", t.file.display());
            failed.push(format!("{} ({e})", t.file.display()));
        }
    }
    save_managed(data, &next)?;
    let enabled = !next.is_empty();
    let mut message = if enabled { format!("Added {} path(s) to your shell profile. Open a new terminal to use them.", next.len()) } else { format!("Removed {} paths from your shell profile.", IDENTITY.name) };
    if !failed.is_empty() {
        message.push_str(&format!(" Not changed: {}.", failed.join(", ")));
    }
    Ok(json!({ "ok": true, "enabled": enabled, "paths": next, "message": message }))
}

// --- Windows PATH scopes

fn scope_target(scope: &str) -> &'static str {
    if scope == "machine" { "Machine" } else { "User" }
}


fn run_powershell(script: &str, extra: &[(&str, &str)]) -> Result<String, String> {
    let mut cmd = crate::base::process::std_command("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script]).stdin(std::process::Stdio::null());
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| {
        let code = match e.kind() {
            std::io::ErrorKind::PermissionDenied => Some("EPERM"),
            std::io::ErrorKind::NotFound => Some("ENOENT"),
            _ => None,
        };
        match code {
            Some(code) => format!("PowerShell could not be launched ({code}) — security software or a policy is blocking powershell.exe, so {BRAND_NAME} can't read or update the PATH variable."),
            None => e.to_string(),
        }
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("powershell.exe exited with {}", out.status) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn read_scope(scope: &str) -> Result<Vec<String>, String> {
    if let Some(dir) = redirect() {
        return Ok(split_path(&std::fs::read_to_string(scope_file(&dir, scope)).unwrap_or_default()));
    }
    run_powershell(&format!("[Environment]::GetEnvironmentVariable(\"Path\",\"{}\")", scope_target(scope)), &[]).map(|raw| split_path(&raw))
}

/// writePathScope: never writes an empty PATH (Windows would delete the variable).
fn write_scope(scope: &str, segments: &[String]) -> Result<(), String> {
    let value = segments.join(";");
    if value.is_empty() {
        return Ok(());
    }
    if let Some(dir) = redirect() {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        return std::fs::write(scope_file(&dir, scope), value).map_err(|e| e.to_string());
    }
    run_powershell(&format!("[Environment]::SetEnvironmentVariable('Path', $env:ENVKIT_NEW_PATH, '{}')", scope_target(scope)), &[("ENVKIT_NEW_PATH", &value)]).map(|_| ())
}

/// The `shell.cmd` a fresh terminal runs: EnvKit's folders first on PATH.
fn write_shell_launcher(data: &DataDir, paths: &[String]) -> Result<PathBuf, String> {
    let launcher = data.root().join(SHELL_LAUNCHER);
    let prepend = crate::base::process::batch_text(&paths.iter().map(|p| norm(p)).collect::<Vec<_>>().join(";"));
    let lines = [
        "@echo off".to_string(),
        "title envkit environment".into(),
        format!("set \"PATH={prepend};%PATH%\""),
        "echo envkit PATH active for this terminal.".into(),
        "echo.".into(),
        paths.iter().map(|p| crate::os::terminal::echo_command(&format!("  {p}"), true)).collect::<Vec<_>>().join("\r\n"),
        "echo.".into(),
        "cmd /k".into(),
    ];
    std::fs::create_dir_all(data.root()).map_err(|e| e.to_string())?;
    std::fs::write(&launcher, crate::base::process::batch_file(lines.join("\r\n"))).map_err(|e| e.to_string())?;
    Ok(launcher)
}

fn sync_windows(paths: &[String], scope: &str, data: &DataDir) -> Result<Value, String> {
    let next: Vec<String> = paths.iter().map(|p| norm(p)).collect();
    let desired: HashSet<String> = next.iter().cloned().collect();
    // Which entries are EnvKit's own: a list that can't be read now would leave them behind.
    let _: serde_json::Map<String, Value> = crate::base::atomic::read_json_to_change(&manifest_path(data))?;
    let previous: HashSet<String> = load_managed(data).into_iter().collect();
    let exists = |p: &str| Path::new(p).exists();
    let existing = read_scope(scope)?;
    let kept = kept_entries(&existing, &desired, &previous, data.root(), &exists, OFFICIAL);
    let mut pruned = existing.iter().filter(|p| !desired.contains(*p)).count().saturating_sub(kept.len());
    let mut merged: Vec<String> = vec![];
    for p in next.iter().chain(kept.iter()) {
        if !merged.contains(p) {
            merged.push(p.clone());
        }
    }
    if let Err(e) = write_scope(scope, &merged) {
        if scope == "machine" {
            tracing::warn!("machine PATH write failed (needs elevation) — falling back to the user PATH: {e}");
            let mut fallback = sync_windows(paths, "user", data)?;
            let msg = format!("{} System PATH needs administrator rights — wrote your user PATH instead. Switch the PATH scope to \"user\" in Settings.", fallback["message"].as_str().unwrap_or_default());
            fallback["message"] = json!(msg);
            return Ok(fallback);
        }
        return Err(e);
    }
    save_managed(data, &next)?;
    // The other scope: drop our own and competing-stack entries (best-effort).
    let other = if scope == "machine" { "user" } else { "machine" };
    if let Ok(other_existing) = read_scope(other) {
        let other_kept = kept_entries(&other_existing, &desired, &previous, data.root(), &exists, OFFICIAL);
        if other_kept.len() != other_existing.len() {
            pruned += other_existing.len() - other_kept.len();
            let _ = write_scope(other, &other_kept);
        }
    }
    if let Err(e) = write_shell_launcher(data, &next) {
        tracing::warn!("could not write the shell launcher: {e}");
    }
    let enabled = !next.is_empty();
    let place = if scope == "machine" { "system" } else { "user" };
    let note = if pruned > 0 { format!(" Removed {pruned} stale/conflicting entr{}.", if pruned == 1 { "y" } else { "ies" }) } else { String::new() };
    let head = if enabled { format!("Added {} path(s) to your {place} PATH.", next.len()) } else { format!("Removed envkit paths from your {place} PATH.") };
    Ok(json!({ "ok": true, "enabled": enabled, "paths": next, "message": format!("{head}{note}") }))
}

/// syncWindowsUserPath (both platforms): write `paths` as EnvKit's PATH entries.
pub fn sync(paths: &[String], scope: &str, data: &DataDir) -> Result<Value, String> {
    if cfg!(windows) {
        sync_windows(paths, scope, data)
    } else {
        sync_unix(paths, data)
    }
}

/// broadcastEnvironmentChange: WM_SETTINGCHANGE "Environment" on Windows; a no-op elsewhere.
/// With the test redirect nothing is sent and the answer is false.
pub fn broadcast(data: &DataDir) -> Result<bool, String> {
    if !cfg!(windows) {
        return Ok(true);
    }
    if redirect().is_some() {
        return Ok(false);
    }
    let script = data.root().join(BROADCAST_SCRIPT);
    if std::fs::read_to_string(&script).ok().as_deref() != Some(BROADCAST_PS1) {
        std::fs::write(&script, BROADCAST_PS1).map_err(|e| e.to_string())?;
    }
    let mut cmd = crate::base::process::std_command("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).stdin(std::process::Stdio::null());
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(true) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// openFreshTerminal: a new terminal window running `shell.cmd`, the way Site → Terminal opens one.
/// Windows only, and never with the test redirect.
pub fn open_fresh_terminal(data: &DataDir, paths: &[String]) -> bool {
    if !cfg!(windows) || redirect().is_some() {
        return false;
    }
    let Ok(launcher) = write_shell_launcher(data, paths) else { return false };
    #[cfg(windows)]
    {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|h| h.is_dir());
        match crate::os::terminal::open_launcher(&launcher, home.as_deref().unwrap_or(data.root())) {
            Ok(_) => return true,
            Err(e) => tracing::warn!("open a new terminal: {e}"),
        }
    }
    let _ = launcher;
    false
}

// --- the classic app's folders in the SYSTEM Path (envkit_helper::machine_path)

/// The folders whose EnvKit subfolders in the system Path are EnvKit's: this data folder, the
/// classic app's (its pointer, `datadir.txt`, the default), the default data folders, and the
/// install folders. Filtered by the same rule the elevated helper applies, so the app never
/// offers to remove an entry the helper would refuse. EnvKit Dev (identity.rs) owns its data folder
/// only: the rest belongs to the installed EnvKit.
pub fn classic_owner_dirs(data: &DataDir) -> (Vec<PathBuf>, Vec<PathBuf>) {
    use envkit_helper::machine_path::{accept_data_root, accept_install_dir};
    let read = |p: PathBuf| std::fs::read_to_string(p).ok().and_then(|s| crate::app::data_dir::sanitize(&s));
    let base = crate::app::migration::electron_base();
    let installs = if OFFICIAL { crate::app::migration::install_dirs() } else { vec![] };
    let mut roots: Vec<PathBuf> = vec![data.root().to_path_buf()];
    if OFFICIAL {
        roots.extend(crate::app::migration::find().map(|f| f.dir));
        roots.extend(read(base.join("envkit.datadir")));
        roots.extend(installs.iter().filter_map(|d| read(d.join("datadir.txt"))));
        roots.push(base.join("envkit"));
        if let Some(pd) = std::env::var_os("ProgramData").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(pd).join("envkit"));
        }
    }
    let system_root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut out_roots: Vec<PathBuf> = vec![];
    for r in roots {
        if accept_data_root(&r, system_root.as_deref()) && !out_roots.contains(&r) {
            out_roots.push(r);
        }
    }
    let mut out_installs: Vec<PathBuf> = vec![];
    for d in installs {
        if accept_install_dir(&d, system_root.as_deref()) && !out_installs.contains(&d) {
            out_installs.push(d);
        }
    }
    (out_roots, out_installs)
}

fn machine_owners(roots: &[PathBuf], installs: &[PathBuf]) -> envkit_helper::machine_path::Owners {
    let r: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
    let i: Vec<&Path> = installs.iter().map(PathBuf::as_path).collect();
    envkit_helper::machine_path::Owners::new(&r, &i)
}

fn env_lookup(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The system Path as stored (`%VAR%` not expanded). The test redirect's `machine.path` stands in
/// for it; None where there is no system Path (macOS/Linux) or it can't be read.
fn read_machine_raw() -> Option<String> {
    if let Some(dir) = redirect() {
        return Some(std::fs::read_to_string(scope_file(&dir, "machine")).unwrap_or_default());
    }
    #[cfg(windows)]
    {
        match envkit_helper::machine_path::read_path(&envkit_helper::machine_path::RegTarget::machine_path()) {
            Ok(v) => Some(v.map(|(raw, _)| raw).unwrap_or_default()),
            Err(e) => {
                tracing::warn!("could not read the system Path: {e}");
                None
            }
        }
    }
    #[cfg(not(windows))]
    None
}

/// The classic EnvKit's folders still in the system Path, as written there. `keep`: folders this
/// build itself wants in the system Path (scope `machine`), never offered for removal.
pub fn machine_leftovers(data: &DataDir, keep: &[String]) -> Vec<String> {
    let Some(raw) = read_machine_raw() else { return vec![] };
    let (roots, installs) = classic_owner_dirs(data);
    let owners = machine_owners(&roots, &installs);
    let canon = |p: &str| envkit_helper::machine_path::canon(p, &env_lookup);
    let kept: HashSet<String> = keep.iter().filter_map(|p| canon(p)).collect();
    envkit_helper::machine_path::owned_entries(&raw, &owners, &env_lookup).into_iter().filter(|e| canon(e).is_none_or(|c| !kept.contains(&c))).collect()
}

/// `{supported, entries: [{entry, path, exists}], message}` for the app and the doctor.
pub fn machine_leftovers_report(data: &DataDir, keep: &[String]) -> Value {
    let supported = cfg!(windows);
    let entries: Vec<Value> = machine_leftovers(data, keep)
        .into_iter()
        .map(|e| {
            let path = envkit_helper::machine_path::expand_vars(&e, &env_lookup);
            let exists = Path::new(&path).is_dir();
            json!({ "entry": e, "path": path, "exists": exists })
        })
        .collect();
    json!({ "supported": supported, "entries": entries })
}

/// Removes `entries` (each one of [`machine_leftovers`], as written) from the system Path through
/// the elevated helper: one administrator prompt, and the helper re-checks every entry as
/// EnvKit's before it writes. With the test redirect the `machine.path` file is edited instead.
/// An entry of EnvKit's that is no longer there (removed in another window or by hand since the
/// list was read) is left out: what was asked is already so. Returns what this call removed.
pub fn clean_machine_leftovers(data: &DataDir, entries: &[String], keep: &[String]) -> Result<Vec<String>, String> {
    if entries.is_empty() {
        return Err("Nothing to remove.".into());
    }
    let Some(raw) = read_machine_raw() else {
        return Err(if cfg!(windows) { "The system Path could not be read; nothing was changed." } else { "The system Path is a Windows setting." }.into());
    };
    let current = machine_leftovers(data, keep);
    let (roots, installs) = classic_owner_dirs(data);
    let owners = machine_owners(&roots, &installs);
    let gone = |e: &str| !raw.split(';').any(|s| s.trim() == e) && owners.owns(e, &env_lookup);
    let mut wanted: Vec<String> = vec![];
    for e in entries.iter().map(|e| e.trim()) {
        if current.iter().any(|c| c == e) {
            wanted.push(e.to_string());
        } else if !gone(e) {
            return Err(format!("{e} is not one of EnvKit's old entries in the system Path; nothing was changed."));
        }
    }
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    if let Some(dir) = redirect() {
        let file = scope_file(&dir, "machine");
        return match envkit_helper::machine_path::plan_removal(&raw, &wanted, &owners, &env_lookup).map_err(|e| e.to_string())? {
            None => Ok(vec![]),
            Some((next, removed)) => {
                std::fs::write(&file, next).map_err(|e| e.to_string())?;
                Ok(removed)
            }
        };
    }
    #[cfg(windows)]
    {
        let mut args: Vec<String> = vec!["machine-path-remove".into()];
        for r in &roots {
            args.push("--root".into());
            args.push(r.to_string_lossy().into_owned());
        }
        for d in &installs {
            args.push("--install-dir".into());
            args.push(d.to_string_lossy().into_owned());
        }
        for e in &wanted {
            args.push("--entry".into());
            args.push(e.clone());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        crate::os::system_windows::elevate(&refs)?;
        let left = machine_leftovers(data, keep);
        Ok(wanted.into_iter().filter(|e| !left.contains(e)).collect())
    }
    #[cfg(not(windows))]
    {
        let _ = (roots, installs, wanted);
        Err("The system Path is a Windows setting.".into())
    }
}

/// Whether `general` (a settings patch) touches what the PATH sync reads.
pub fn touches_path(general: &Value) -> bool {
    ["path_env_selected", "path_in_env", "path_scope"].iter().any(|k| general.get(k).is_some())
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// nvmActiveNodeDir: the NVM_SYMLINK junction when it holds node.exe, else the newest version
/// under NVM_HOME.
fn nvm_active_node_dir() -> Option<PathBuf> {
    if let Some(link) = std::env::var_os("NVM_SYMLINK").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if link.join("node.exe").exists() {
            return Some(PathBuf::from(norm(&link.to_string_lossy())));
        }
    }
    let home = std::env::var_os("NVM_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)?;
    let key = |v: &str| v.trim_start_matches('v').split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let mut versions: Vec<String> = std::fs::read_dir(&home)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let v = n.trim_start_matches('v');
            v.split('.').count() == 3 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && home.join(n).join("node.exe").exists()
        })
        .collect();
    versions.sort_by_key(|v| std::cmp::Reverse(key(v)));
    versions.first().map(|v| PathBuf::from(norm(&home.join(v).to_string_lossy())))
}

impl Engine {
    /// A setting Electron keeps under `[services.<id>]` that this build only reads.
    fn raw_service(&self, id: &str, key: &str) -> Option<Value> {
        self.config.raw_value(&["services", id, key])
    }

    /// `services.<id>.enabled` (default true), Settings → Services' switch for every service.
    pub(crate) fn service_enabled(&self, id: &str) -> bool {
        let key = crate::settings::config::service_key(id);
        if crate::settings::config::SERVICE_KEYS.iter().any(|(k, _)| *k == key) {
            return !self.config.get().services_off.contains(key);
        }
        self.raw_service(id, "enabled") != Some(Value::Bool(false))
    }

    /// `services.<id>.binary` as stored ("" when unset).
    pub(crate) fn raw_binary(&self, id: &str) -> String {
        self.raw_service(id, "binary").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    }

    /// The bin folder of a service EnvKit installed (its active version), by catalog id and the
    /// manifest that runs it.
    fn installed_bin_dir(&self, catalog_id: &str, manifest_ids: &[&str]) -> Option<PathBuf> {
        let root = crate::services::installer::active_dir(&self.data, catalog_id)?;
        let from_manifest = manifest_ids.iter().find_map(|m| self.manifests.iter().find(|x| x.id == *m)?.resolve_binary(&self.data));
        // A service run without a manifest (MinIO): its executable in the install folder.
        let bin = from_manifest.or_else(|| [root.join(exe(catalog_id)), root.join("bin").join(exe(catalog_id))].into_iter().find(|p| p.is_file()));
        bin.and_then(|b| b.parent().map(Path::to_path_buf))
    }

    /// listEnvPathCandidates, in Electron's order (it is the PATH prepend order). Services this
    /// build can't install (Meilisearch, PIE, Cmder) never have a folder, so they never appear.
    pub fn env_candidates(&self) -> Vec<Candidate> {
        let mut c: Vec<Candidate> = vec![];
        let on = |id: &str| self.service_enabled(id);
        if on("nginx") {
            add(&mut c, "nginx:bin", "Nginx", "nginx", self.installed_bin_dir("nginx", &["nginx"]).as_deref());
        }
        if on("php") {
            let all = self.php_versions_all();
            let ver = all.last().map(|(v, _)| v.clone()).unwrap_or_else(|| "PHP".into());
            let shims = self.data.root().join("bin");
            if shims.exists() {
                add(&mut c, "php:shims", "PHP version + ini launchers (php, php82, php83…)", "php", Some(&shims));
            }
            let cli = self.php_cli(None).ok().and_then(|(b, _)| b.parent().map(Path::to_path_buf));
            add(&mut c, "php:bin", &format!("PHP {ver}"), "php", cli.as_deref());
            let fpm = all.last().and_then(|(_, b)| b.parent().map(Path::to_path_buf));
            add(&mut c, "php:fpm", &format!("PHP-FPM {ver}"), "php", fpm.as_deref());
        }
        if on("mysql") {
            add(&mut c, "mysql:bin", "MySQL", "mysql", self.installed_bin_dir("mysql", &["mariadb", "mysql"]).as_deref());
        }
        if on("postgres") {
            add(&mut c, "postgres:bin", "PostgreSQL", "postgres", self.installed_bin_dir("postgres", &["postgres"]).as_deref());
        }
        if on("redis") {
            add(&mut c, "redis:bin", "Redis", "redis", self.installed_bin_dir("redis", &["redis"]).as_deref());
        }
        if on("memcached") {
            add(&mut c, "memcached:bin", "Memcached", "memcached", self.installed_bin_dir("memcached", &["memcached"]).as_deref());
        }
        if on("nodejs") {
            let nvm = nvm_active_node_dir();
            let label = if nvm.is_some() { "Node.js (nvm)" } else { "Node.js" };
            let dir = nvm.or_else(|| crate::services::node_runtime::envkit_bin_dir(&self.data));
            add(&mut c, "nodejs:bin", label, "nodejs", dir.as_deref());
        }
        let binary_dir = |id: &str| -> Option<PathBuf> {
            let b = self.raw_binary(id);
            (!b.is_empty()).then(|| PathBuf::from(PathApi::native().dirname(&b)))
        };
        if on("go") {
            add(&mut c, "go:bin", "Go", "go", binary_dir("go").as_deref());
        }
        if on("frankenphp") {
            add(&mut c, "frankenphp:bin", "FrankenPHP", "frankenphp", self.installed_bin_dir("frankenphp", &["frankenphp"]).as_deref());
        }
        for (id, label) in [("bun", "Bun"), ("deno", "Deno")] {
            if on(id) {
                add(&mut c, &format!("{id}:bin"), label, id, binary_dir(id).as_deref());
            }
        }
        if on("rust") {
            add(&mut c, "rust:bin", "Rust", "rust", binary_dir("rust").as_deref());
        }
        if on("java") {
            add(&mut c, "java:bin", "Java (JDK)", "java", binary_dir("java").as_deref());
        }
        // Laravel for Rust: EnvKit's build tools (MinGW-w64, Windows: gcc, dlltool for cargo with
        // EnvKit's Rust), and the Laravel CLI, ahead of Composer's older `laravel` installer below.
        if let Some(bin) = crate::services::build_tools::mingw_bin(&self.data) {
            add(&mut c, "mingw:bin", "Build tools (MinGW-w64 GCC, for Rust)", "rust", Some(&bin));
        }
        // On Windows the wrapper folder stands in for the CLI's (laravel_rust.rs: CLI 0.3.0 can't
        // run app commands there); the CLI itself is not put on PATH beside it.
        let cli_dir = self.data.root().join("tools").join("laravel-cli");
        let shim = crate::engine::laravel_rust_shim_dir(&self.data);
        let dir = if cfg!(windows) && shim.join("laravel.cmd").is_file() { Some(shim) } else { Some(cli_dir.clone()).filter(|d| d.join(exe("laravel")).is_file()) };
        if let Some(dir) = dir {
            add(&mut c, "laravel-rust:cli", "Laravel CLI (laravel new, laravel dev)", "laravel-rust", Some(&dir));
        }
        if on("python") {
            // EnvKit's own Python (services.python.binary, the embeddable one on Windows), else the
            // system interpreter, as Electron falls back to.
            let own = binary_dir("python").filter(|d| d.is_dir());
            let (dir, bin_label, scripts_label) = match own {
                Some(d) => (Some(d), "Python", "Python scripts (pip)"),
                None => {
                    let py = crate::services::python::status();
                    (py["exe"].as_str().and_then(|e| Path::new(e).parent().map(Path::to_path_buf)), "Python (system)", "Python scripts (system)")
                }
            };
            add(&mut c, "python:bin", bin_label, "python", dir.as_deref());
            let scripts = dir.map(|d| d.join("Scripts")).filter(|d| d.exists());
            add(&mut c, "python:scripts", scripts_label, "python", scripts.as_deref());
        }
        if on("mongodb") {
            add(&mut c, "mongodb:bin", "MongoDB", "mongodb", self.installed_bin_dir("mongodb", &["mongodb"]).as_deref());
        }
        if on("mailpit") {
            add(&mut c, "mailpit:bin", "Mailpit", "mailpit", self.installed_bin_dir("mailpit", &["mailpit"]).as_deref());
        }
        if on("minio") {
            add(&mut c, "minio:bin", "MinIO", "minio", self.installed_bin_dir("minio", &["minio"]).as_deref());
        }
        // valkey-cli ships next to valkey-server; Typesense is a single server binary.
        for (id, label) in [("valkey", "Valkey"), ("typesense", "Typesense")] {
            if on(id) {
                add(&mut c, &format!("{id}:bin"), label, id, binary_dir(id).as_deref());
            }
        }
        let composer = crate::services::composer::status(&self.data);
        if composer["installed"] == true {
            add(&mut c, "composer:bin", "Composer", "composer", composer["dir"].as_str().map(Path::new));
        }
        let tools: Vec<&crate::services::composer_global::ToolDef> = crate::services::composer_global::TOOLS.iter().filter(|t| crate::services::composer_global::tool_exe(t).exists()).collect();
        if let Some(first) = tools.first() {
            let label = tools.iter().map(|t| t.label).collect::<Vec<_>>().join(", ");
            add(&mut c, "laravel:bin", &label, first.id, Some(&crate::services::composer_global::bin_dir()));
        }
        let git = crate::sites::git::status(&self.data);
        let shadows = cfg!(windows) && git["source"] == "bundled" && !git["systemGitExe"].is_null();
        if git["installed"] == true && !shadows {
            let d = crate::sites::git::dir(&self.data).join(if cfg!(windows) { "cmd" } else { "bin" });
            add(&mut c, "git:bin", "Git", "git", Some(&d));
        }
        // EnvKit's own copy only: a gh the user installed is on PATH by its own installer.
        let gh = crate::os::windows_tools::gh_exe(&self.data);
        // One that can't be read just now stays listed, or a sync would drop its ticked entry.
        if crate::os::windows_tools::probe_exe(&gh).unwrap_or(true) {
            add(&mut c, "gh:bin", "GitHub CLI", "gh", gh.parent());
        }
        c
    }

    /// The ticked folders, for a program started from here: this process keeps the PATH it was
    /// started with, whatever was ticked since.
    pub(crate) fn env_path_dirs(&self) -> Vec<PathBuf> {
        collect(&self.config.get().general, &self.env_candidates()).into_iter().map(PathBuf::from).collect()
    }

    fn path_scope(&self) -> String {
        if self.config.get().general.get("path_scope").and_then(Value::as_str) == Some("machine") { "machine".into() } else { "user".into() }
    }

    /// getEnvironmentInfo: `{candidates, selected, paths, scope}`.
    pub async fn env_info(self: &std::sync::Arc<Self>) -> Value {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let general = me.config.get().general;
            let candidates = me.env_candidates();
            let selected = selected_ids(&general, &candidates);
            let paths = collect(&general, &candidates);
            json!({ "candidates": candidates, "selected": selected, "paths": paths, "scope": me.path_scope() })
        })
        .await
        .unwrap_or(Value::Null)
    }

    /// The sync with `general` in place of the stored settings.
    async fn env_sync_general(self: &std::sync::Arc<Self>, general: BTreeMap<String, Value>) -> Result<Value, String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let paths = collect(&general, &me.env_candidates());
            // A linked Cmder the user opens on its own follows the same PATH (when opted in).
            crate::services::cmder::sync_own_launch(&general, &paths);
            sync(&paths, &me.path_scope(), &me.data)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// syncEnvironmentPath: never fails; a blocked PowerShell is `ok: false` with the reason.
    pub async fn env_sync(self: &std::sync::Arc<Self>) -> Value {
        match self.env_sync_general(self.config.get().general).await {
            Ok(r) => {
                if r["paths"].as_array().is_some_and(|p| !p.is_empty()) {
                    if let Err(e) = broadcast(&self.data) {
                        tracing::warn!("PATH broadcast skipped: {e}");
                    }
                }
                r
            }
            Err(e) => {
                tracing::warn!("PATH sync skipped: {e}");
                json!({ "ok": false, "enabled": true, "paths": [], "message": format!("PATH sync skipped: {e}") })
            }
        }
    }

    /// Writes PATH with `selected` ticked, then stores the tick (a stored tick without the PATH
    /// entry would report a tool as reachable when no terminal finds it).
    pub(crate) async fn env_tick(self: &std::sync::Arc<Self>, selected: Vec<String>) -> Result<(), String> {
        let mut general = self.config.get().general;
        general.insert("path_env_selected".into(), json!(selected));
        general.insert("path_in_env".into(), json!(true));
        let r = self.env_sync_general(general).await.unwrap_or_else(|e| json!({ "ok": false, "message": format!("PATH sync skipped: {e}") }));
        if r["ok"] != true {
            return Err(r["message"].as_str().filter(|m| !m.is_empty()).unwrap_or("Could not update the PATH.").to_string());
        }
        if r["paths"].as_array().is_some_and(|p| !p.is_empty()) {
            if let Err(e) = broadcast(&self.data) {
                tracing::warn!("PATH broadcast skipped: {e}");
            }
        }
        self.config
            .update(|c| {
                c.general.insert("path_env_selected".into(), json!(selected));
                c.general.insert("path_in_env".into(), json!(true));
                Ok(())
            })
            .map_err(|e| e.to_string())
    }

    /// addToolsToPath: tick the requested tools that exist inside the data folder (Node may be
    /// nvm's) and resync; `{onPath}` = the requested ids now on PATH. Never unticks anything.
    pub async fn env_add_to_path(self: &std::sync::Arc<Self>, ids: &[String]) -> Result<Value, String> {
        let me = self.clone();
        let ids = ids.to_vec();
        let (selected, on_path, changed) = tokio::task::spawn_blocking(move || {
            let general = me.config.get().general;
            selection_with_tools(&general, &me.env_candidates(), &ids, me.data.root(), &|p| Path::new(p).exists())
        })
        .await
        .map_err(|e| e.to_string())?;
        if changed {
            self.env_tick(selected).await?;
        }
        Ok(json!({ "onPath": on_path }))
    }

    /// What this build wants in the system Path itself: its ticked folders when the scope is
    /// `machine` (an elevated app writes them there), else nothing.
    fn machine_keep(&self) -> Vec<String> {
        if self.path_scope() == "machine" {
            collect(&self.config.get().general, &self.env_candidates())
        } else {
            vec![]
        }
    }

    /// `env.machinePath`: the classic EnvKit's folders still in the system Path, which Windows
    /// reads before the user Path (so an old PHP there wins over the default picked here).
    pub async fn env_machine_path(self: &std::sync::Arc<Self>) -> Value {
        let me = self.clone();
        tokio::task::spawn_blocking(move || machine_leftovers_report(&me.data, &me.machine_keep())).await.unwrap_or(Value::Null)
    }

    /// `env.cleanMachinePath`: removes exactly `entries` (each one listed by `env.machinePath`)
    /// through the elevated helper; `{removed, ...env.machinePath}`.
    pub async fn env_clean_machine_path(self: &std::sync::Arc<Self>, entries: Vec<String>) -> Result<Value, String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let keep = me.machine_keep();
            let removed = clean_machine_leftovers(&me.data, &entries, &keep)?;
            tracing::info!("system Path: removed {} classic EnvKit entr{}", removed.len(), if removed.len() == 1 { "y" } else { "ies" });
            let mut report = machine_leftovers_report(&me.data, &keep);
            report["removed"] = json!(removed);
            Ok(report)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// restartWindowsEnvironment: sync, broadcast, and (Windows) a fresh terminal with the new PATH.
    pub async fn env_restart(self: &std::sync::Arc<Self>, open_terminal: bool) -> Result<Value, String> {
        let mut r = self.env_sync_general(self.config.get().general).await?;
        let broadcast = match broadcast(&self.data) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("PATH broadcast skipped: {e}");
                false
            }
        };
        let paths: Vec<String> = r["paths"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        let opened = open_terminal && !paths.is_empty() && open_fresh_terminal(&self.data, &paths);
        let extra = if opened { " Opened a new terminal with the updated PATH." } else { " Close and reopen existing terminals to pick up PATH changes." };
        let message = format!("{}{extra}", r["message"].as_str().unwrap_or_default());
        r["broadcast"] = json!(broadcast);
        r["openedNewTerminal"] = json!(opened);
        r["message"] = json!(message);
        Ok(r)
    }
}

/// `exe` is used by the sibling modules for the same rule.
pub(crate) fn exe_name(name: &str) -> String {
    exe(name)
}

#[cfg(test)]
mod tests {
    /// One profile that can't be written doesn't stop the others, and the answer names it.
    #[test]
    fn unreadable_profile_is_named_in_the_answer() {
        let t = tempfile::tempdir().unwrap();
        let (home, data) = (t.path().join("home"), DataDir::new(t.path().join("data")));
        // A folder stands for "can't be read".
        std::fs::create_dir_all(home.join(".zshrc")).unwrap();
        let said = sync_profiles(&["/opt/php".to_string()], &data, &profile_targets(&home, None)).unwrap();
        let message = said["message"].as_str().unwrap();
        assert!(message.contains("1 path(s)") && message.contains(&home.join(".zshrc").display().to_string()), "{message}");
        assert!(!message.contains(".zprofile") && std::fs::read_to_string(home.join(".zprofile")).unwrap().contains(&norm("/opt/php")));
        std::fs::remove_dir(home.join(".zshrc")).unwrap();
        let said = sync_profiles(&["/opt/php".to_string()], &data, &profile_targets(&home, None)).unwrap();
        assert!(!said["message"].as_str().unwrap().contains(".zshrc"));
    }

    #[test]
    fn dev_sandbox_redirects_path_writes_into_the_data_folder() {
        let data = || PathBuf::from("D:/scratch");
        assert_eq!(redirect_for(None, false, data), None, "a normal run writes the real PATH");
        assert_eq!(redirect_for(None, true, data), Some(PathBuf::from("D:/scratch").join("dev-sandbox-path")));
        assert_eq!(redirect_for(Some(PathBuf::from("T:/t")), true, data), Some(PathBuf::from("T:/t")), "ENVKIT_PATH_TARGET wins");
    }

    use super::*;
    use crate::base::user_path::redirect_for;

    /// The fresh terminal's own launcher, with a program from the first folder on its PATH run in it.
    #[cfg(windows)]
    #[test]
    fn a_fresh_terminal_has_its_path_from_any_folder() {
        use std::os::windows::process::CommandExt;
        let tmp = tempfile::tempdir().unwrap();
        for name in crate::base::process::HARD_NAMES {
            let data = DataDir::new(tmp.path().join(name));
            let bin = data.root().join(name);
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("ektool.cmd"), "@echo ok>\"%~dp0made.txt\"\r\n").unwrap();
            let launcher = write_shell_launcher(&data, &[bin.to_string_lossy().into_owned()]).unwrap();
            let l = &crate::os::terminal::windows_launches(&launcher, None, Path::new("cmd.exe"), None)[0];
            let mut cmd = crate::base::process::std_command("cmd.exe");
            cmd.raw_arg(l.command_line.split_once(' ').unwrap().1).current_dir(l.dir.as_deref().unwrap());
            let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"ektool\r\nexit\r\nexit\r\n").unwrap();
            let out = child.wait_with_output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            let wrong = String::from_utf8_lossy(&out.stderr);
            assert!(said.contains("envkit PATH active") && wrong.is_empty(), "{name}: {wrong}{said}");
            assert!(bin.join("made.txt").is_file(), "{name}: {said}");
        }
    }

    fn cand(id: &str, path: &str) -> Candidate {
        Candidate { id: id.into(), label: id.into(), path: path.into(), service: id.into() }
    }

    #[test]
    fn selection_follows_electron() {
        let c = vec![cand("php:shims", "/d/bin"), cand("php:bin", "/d/php"), cand("python:bin", "/usr/bin"), cand("git:bin", "/d/git")];
        let mut g = BTreeMap::new();
        assert!(selected_ids(&g, &c).is_empty(), "no key = Electron's default []");
        g.insert("path_env_selected".into(), json!(["php:bin", "gone:bin"]));
        assert_eq!(selected_ids(&g, &c), vec!["php:bin", "php:shims"], "companion follows, unknown dropped");
        assert_eq!(collect(&g, &c), vec!["/d/bin", "/d/php"], "candidate order");
        g.insert("path_env_selected".into(), json!("legacy"));
        assert_eq!(selected_ids(&g, &c).len(), 4);
        g.insert("path_in_env".into(), json!(false));
        assert!(selected_ids(&g, &c).is_empty());
    }

    #[test]
    fn tools_tick_only_inside_the_data_folder() {
        let c = vec![cand("git:bin", "/data/tools/git/bin"), cand("python:bin", "/usr/bin"), cand("nodejs:bin", "/home/u/nvm"), cand("pie:bin", "/data/tools/pie")];
        let g = BTreeMap::from([("path_env_selected".to_string(), json!(["composer:bin"]))]);
        let exists = |p: &str| p != "/data/tools/pie";
        let req: Vec<String> = ["git:bin", "python:bin", "nodejs:bin", "pie:bin"].iter().map(|s| s.to_string()).collect();
        let (sel, on, changed) = selection_with_tools(&g, &c, &req, Path::new("/data"), &exists);
        if cfg!(windows) {
            return; // the posix paths above are not absolute there
        }
        assert_eq!(sel, vec!["composer:bin", "git:bin", "nodejs:bin"]);
        assert_eq!(on, vec!["git:bin", "nodejs:bin"]);
        assert!(changed);
        let (_, _, again) = selection_with_tools(&BTreeMap::from([("path_env_selected".to_string(), json!(sel))]), &c, &req, Path::new("/data"), &exists);
        assert!(!again);
    }

    #[test]
    fn kept_entries_prune_only_the_last_batch() {
        if !cfg!(windows) {
            let data = Path::new("/data/envkit-next");
            let existing: Vec<String> = ["/data/envkit-next/services/php/8.4/bin", "/usr/bin", "/old/envkit/services/x", "/c/laragon/bin/php", "/data/envkit-next/services/mysql/bin", "/data/envkit-next/gone"].iter().map(|s| s.to_string()).collect();
            let desired: HashSet<String> = HashSet::from(["/data/envkit-next/services/php/8.4/bin".to_string()]);
            let previous: HashSet<String> = HashSet::from(["/usr/local/old-batch".to_string()]);
            let exists = |p: &str| p != "/data/envkit-next/gone";
            assert_eq!(kept_entries(&existing, &desired, &previous, data, &exists, true), vec!["/usr/bin", "/data/envkit-next/services/mysql/bin"]);
            // EnvKit Dev leaves the installed EnvKit's folders on PATH.
            assert_eq!(kept_entries(&existing, &desired, &previous, data, &exists, false), vec!["/usr/bin", "/old/envkit/services/x", "/data/envkit-next/services/mysql/bin"]);
        }
        if cfg!(windows) {
            let (data, installed) = (Path::new(r"C:\u\envkit-dev"), r"C:\ProgramData\envkit\services\php\8.4".to_string());
            let kept = |official| kept_entries(std::slice::from_ref(&installed), &HashSet::new(), &HashSet::new(), data, &|_| true, official);
            assert!(kept(true).is_empty(), "the official build cleans up older folders");
            assert_eq!(kept(false), vec![installed.clone()], "EnvKit Dev leaves the installed EnvKit's");
        }
        assert!(is_foreign_stack_path(r"C:\laragon\bin\php"));
        assert!(!is_foreign_stack_path("/usr/local/bin"));
    }

    /// The official build writes its paths in the place of the classic app's block; EnvKit Dev adds its
    /// own and leaves the installed EnvKit's.
    #[test]
    fn only_the_official_build_takes_the_classic_path_block_over() {
        let classic = "# >>> envkit PATH >>>\nexport PATH=\"/old/envkit/bin:$PATH\"\n# <<< envkit PATH <<<\n";
        let d = tempfile::tempdir().unwrap();
        let t = &profile_targets(d.path(), None)[0];
        std::fs::write(&t.file, format!("export A=1\n{classic}")).unwrap();
        write_profile_block(t, &["/new/bin".into()]).unwrap();
        let ours = format!("{BLOCK_BEGIN}\nexport PATH=\"/new/bin:$PATH\"\n{BLOCK_END}\n");
        let kept = if OFFICIAL { "" } else { classic };
        assert_eq!(std::fs::read_to_string(&t.file).unwrap(), format!("export A=1\n{kept}{ours}"));
    }

    /// Whose folders in the system Path this build offers to clean up.
    #[test]
    fn only_the_official_build_owns_the_classic_folders() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("envkit"));
        let (roots, installs) = classic_owner_dirs(&data);
        assert_eq!(roots[0], data.root());
        assert_eq!(roots.contains(&crate::app::migration::electron_base().join("envkit")), OFFICIAL, "{roots:?}");
        assert!(OFFICIAL || (roots.len() == 1 && installs.is_empty()), "{roots:?} {installs:?}");
    }

    #[test]
    fn profile_block_round_trip() {
        let body = &format!("export A=1\n\n\n{BLOCK_BEGIN}\nexport PATH=\"/x:$PATH\"\n{BLOCK_END}\n\n\nalias b=c\n");
        assert_eq!(strip_block(body), "export A=1\n\nalias b=c\n");
        assert_eq!(strip_block(&format!("a\n{BLOCK_BEGIN}\nbroken")), "a\n");
        assert_eq!(render_line(&["/a".into(), "/b".into()], false), "export PATH=\"/a:/b:$PATH\"");
        assert_eq!(render_line(&["/a".into()], true), "set -gx PATH \"/a\" $PATH");
        let d = tempfile::tempdir().unwrap();
        let t = profile_targets(d.path(), None);
        write_profile_block(&t[0], &["/a".into()]).unwrap();
        assert_eq!(std::fs::read_to_string(&t[0].file).unwrap(), format!("{BLOCK_BEGIN}\nexport PATH=\"/a:$PATH\"\n{BLOCK_END}\n"));
        write_profile_block(&t[3], &["/a".into()]).unwrap();
        assert!(!t[3].file.exists(), "no fish folder, no fish snippet");
        write_profile_block(&t[0], &[]).unwrap();
        assert!(!t[0].file.exists(), "an emptied profile is removed");
    }

    #[test]
    fn unreadable_as_utf8_shell_profile_keeps_its_bytes() {
        let d = tempfile::tempdir().unwrap();
        let t = &profile_targets(d.path(), None)[0];
        let mine: &[u8] = b"# caf\xe9\nalias ll='ls -l'\n";
        std::fs::write(&t.file, mine).unwrap();
        write_profile_block(t, &["/a".into()]).unwrap();
        let after = std::fs::read(&t.file).unwrap();
        assert!(after.starts_with(mine) && after.len() > mine.len(), "{:?}", String::from_utf8_lossy(&after));
        write_profile_block(t, &[]).unwrap();
        assert_eq!(std::fs::read(&t.file).unwrap(), mine, "EnvKit's block goes, the rest stays");
    }

    #[test]
    fn unreadable_shell_profile_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let t = &profile_targets(d.path(), None)[0];
        std::fs::create_dir_all(&t.file).unwrap();
        assert!(write_profile_block(t, &[]).is_err(), "nothing was changed, and it says so");
        assert!(t.file.is_dir());
    }
}
