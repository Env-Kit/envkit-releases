//! Opening a config file in the user's editor (a port of engine/open-in-editor.ts): best-effort
//! and fire-and-forget, never an error when no editor can start.
//!  - `ENVKIT_<KIND>_EDITOR` (or the legacy `STACKLET_…`), then `ENVKIT_PHP_EDITOR`, wins
//!  - Windows: Notepad++ when installed, else Notepad
//!  - macOS: `open <file>` (the app bound to the type), else `open -t` (the text editor)
//!  - Linux: `xdg-open` (the Electron build has no real Linux support here: `open -e`)

use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The editor an env var names: `ENVKIT_<kind>_EDITOR`, `STACKLET_<kind>_EDITOR`, then PHP's.
pub fn env_editor(kind: &str) -> Option<String> {
    let read = |k: &str| std::env::var(format!("ENVKIT_{k}_EDITOR")).or_else(|_| std::env::var(format!("STACKLET_{k}_EDITOR"))).ok().filter(|v| !v.is_empty());
    read(kind).or_else(|| read("PHP"))
}

/// The code editors of Electron's editors.ts, in its order: (id, name, CLI launchers on PATH,
/// macOS application). `system` (the OS file manager) is the fallback, never listed here.
pub const EDITORS: &[(&str, &str, &[&str], &str)] = &[
    ("vscode", "VS Code", &["code"], "Visual Studio Code"),
    ("vscodium", "VSCodium", &["codium"], "VSCodium"),
    ("cursor", "Cursor", &["cursor"], "Cursor"),
    ("windsurf", "Windsurf", &["windsurf"], "Windsurf"),
    ("antigravity", "Antigravity", &["antigravity"], "Antigravity"),
    ("phpstorm", "PhpStorm", &["phpstorm"], "PhpStorm"),
    ("webstorm", "WebStorm", &["webstorm"], "WebStorm"),
    ("intellij", "IntelliJ IDEA", &["idea"], "IntelliJ IDEA"),
    ("sublime", "Sublime Text", &["subl", "sublime_text"], "Sublime Text"),
    ("zed", "Zed", &["zed"], "Zed"),
    ("notepadpp", "Notepad++", &[], ""),
];

/// How an editor starts: a launcher on disk, or a macOS application for `open -a`.
#[derive(Debug, Clone, PartialEq)]
pub enum Launcher {
    Bin(PathBuf),
    MacApp(String),
}

/// A command on PATH (Windows: its `.cmd`, `.exe` or `.bat`, never an extensionless shim).
fn on_path(cmd: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if cfg!(windows) {
            if let Some(p) = ["cmd", "exe", "bat"].iter().map(|ext| dir.join(format!("{cmd}.{ext}"))).find(|p| p.is_file()) {
                return Some(p);
            }
        } else if dir.join(cmd).is_file() {
            return Some(dir.join(cmd));
        }
    }
    None
}

/// resolveLauncher: the editor's CLI on PATH, Notepad++ in Program Files (Windows), else its
/// macOS application in /Applications or ~/Applications.
pub fn resolve(id: &str) -> Option<Launcher> {
    let (_, _, clis, app) = EDITORS.iter().find(|e| e.0 == id)?;
    if let Some(bin) = clis.iter().find_map(|c| on_path(c)) {
        return Some(Launcher::Bin(bin));
    }
    if id == "notepadpp" && cfg!(windows) {
        let pf = |k: &str| std::env::var_os(k).map(PathBuf::from);
        return [pf("ProgramFiles"), pf("ProgramFiles(x86)")].into_iter().flatten().map(|p| p.join("Notepad++").join("notepad++.exe")).find(|p| p.is_file()).map(Launcher::Bin);
    }
    if cfg!(target_os = "macos") && !app.is_empty() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let found = [Some(PathBuf::from("/Applications")), home.map(|h| h.join("Applications"))].into_iter().flatten().any(|d| d.join(format!("{app}.app")).is_dir());
        if found {
            return Some(Launcher::MacApp(app.to_string()));
        }
    }
    None
}

/// The editor name for an id ("system" → "System default").
pub fn name_of(id: &str) -> &'static str {
    EDITORS.iter().find(|e| e.0 == id).map(|e| e.1).unwrap_or("System default")
}

/// resolveEditorForSite's pick: the per-framework override, then the preferred editor, then
/// the first one installed; each must be installed. None = the OS file manager.
pub fn pick(override_id: Option<&str>, preferred: Option<&str>) -> Option<(&'static str, Launcher)> {
    let try_id = |id: Option<&str>| id.filter(|i| *i != "system").and_then(|i| EDITORS.iter().find(|e| e.0 == i)).and_then(|e| resolve(e.0).map(|l| (e.0, l)));
    try_id(override_id).or_else(|| try_id(preferred)).or_else(|| EDITORS.iter().find_map(|e| resolve(e.0).map(|l| (e.0, l))))
}

/// `current` (a PATH value) with `dirs` first, each folder once. None when there is nothing to
/// add or a folder can't be part of a PATH: the program then keeps the PATH it would inherit.
fn path_with(dirs: &[PathBuf], current: Option<&std::ffi::OsStr>) -> Option<std::ffi::OsString> {
    if dirs.is_empty() {
        return None;
    }
    let key = |p: &Path| {
        let s = p.to_string_lossy();
        if cfg!(windows) { s.replace('/', "\\").trim_end_matches('\\').to_lowercase() } else { s.trim_end_matches('/').to_string() }
    };
    let ours: std::collections::HashSet<String> = dirs.iter().map(|d| key(d)).collect();
    let rest = current.map(|c| std::env::split_paths(c).filter(|p| !ours.contains(&key(p))).collect::<Vec<_>>()).unwrap_or_default();
    std::env::join_paths(dirs.iter().chain(rest.iter())).ok()
}

/// Starts `program` and lets it run; false when it can't start. A `.cmd` or `.bat` launcher (VS
/// Code, Cursor, JetBrains) is started by its own path, never through a `cmd /c` built here: the
/// standard library then quotes each argument for cmd, so a folder named `R&D` stays one argument
/// and runs nothing. An argument it can't quote safely is an error, never a second try.
pub(crate) fn spawn_detached(program: &Path, args: &[std::ffi::OsString]) -> bool {
    spawn_detached_with(program, args, &[])
}

/// [`spawn_detached`] with `path_dirs` first on the program's PATH.
fn spawn_detached_with(program: &Path, args: &[std::ffi::OsString], path_dirs: &[PathBuf]) -> bool {
    let mut cmd = crate::base::process::std_command(program);
    cmd.args(args);
    if let Some(path) = path_with(path_dirs, std::env::var_os("PATH").as_deref()) {
        cmd.env("PATH", path);
    }
    detach(cmd)
}

fn detach(mut cmd: std::process::Command) -> bool {
    match cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Opens `dir` in the editor `pick` chose, else in the OS file manager (Electron's
/// open_site_in_editor). `ENVKIT_EDITOR_OPENER` names a program that gets `<editor id> <dir>`
/// instead of any real launch (tests). Returns the editor's name, "system" for the file manager.
/// `path_dirs` (the folders ticked in Tools → Environment (PATH)) go first on the editor's PATH:
/// it would otherwise start with the PATH this daemon started with, so PHP ticked since then was
/// missing from the editor's own terminal.
pub fn open_folder(dir: &Path, override_id: Option<&str>, preferred: Option<&str>, path_dirs: &[PathBuf]) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!("Project folder not found: {}", dir.display()));
    }
    let chosen = pick(override_id, preferred);
    let label = chosen.as_ref().map(|(id, _)| name_of(id).to_string()).unwrap_or_else(|| "system".into());
    if let Some(custom) = std::env::var_os("ENVKIT_EDITOR_OPENER").filter(|v| !v.is_empty()) {
        let id = chosen.as_ref().map(|(id, _)| *id).unwrap_or("system");
        return if spawn_detached_with(Path::new(&custom), &[id.into(), dir.into()], path_dirs) { Ok(label) } else { Err(format!("{} could not be started", Path::new(&custom).display())) };
    }
    let launched = match &chosen {
        Some((_, Launcher::Bin(bin))) => spawn_detached_with(bin, &[dir.into()], path_dirs),
        Some((_, Launcher::MacApp(app))) => spawn_detached(Path::new("open"), &["-a".into(), app.into(), dir.into()]),
        None => false,
    };
    if launched {
        return Ok(label);
    }
    file_manager(dir).map(|_| label)
}

/// Opens `dir` in the OS file manager (Electron's shell.openPath on a folder: Explorer,
/// Finder, xdg-open). `ENVKIT_EDITOR_OPENER` gets `system <dir>` instead (tests).
pub fn open_in_file_manager(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("Project folder not found: {}", dir.display()));
    }
    if let Some(custom) = std::env::var_os("ENVKIT_EDITOR_OPENER").filter(|v| !v.is_empty()) {
        return if spawn_detached(Path::new(&custom), &["system".into(), dir.into()]) { Ok(()) } else { Err(format!("{} could not be started", Path::new(&custom).display())) };
    }
    file_manager(dir)
}

/// Explorer reads its own command line and splits it at a comma, so a path stands in quotes there;
/// the standard library quotes only one with a space in it.
fn explorer(before: &str, path: &Path) -> bool {
    let mut cmd = crate::base::process::std_command("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(explorer_args(before, path));
    }
    #[cfg(not(windows))]
    cmd.arg(explorer_args(before, path));
    detach(cmd)
}

fn explorer_args(before: &str, path: &Path) -> std::ffi::OsString {
    let mut line = std::ffi::OsString::from(format!("{before}\""));
    line.push(path);
    line.push("\"");
    line
}

fn file_manager(dir: &Path) -> Result<(), String> {
    let fm = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let ok = if cfg!(windows) { explorer("", dir) } else { spawn_detached(Path::new(fm), &[dir.into()]) };
    if ok { Ok(()) } else { Err(format!("{fm} could not open {}", dir.display())) }
}

/// Starts the editor on `file`; the child is reaped in the background.
pub fn open(file: &Path, kind: &str) -> Result<(), String> {
    open_with(file, env_editor(kind))
}

/// Electron's openFileInEditor(file, readEnv('EDITOR')): Settings → Open on a file.
pub fn open_file(file: &Path) -> Result<(), String> {
    if let Some(custom) = std::env::var_os("ENVKIT_EDITOR_OPENER").filter(|v| !v.is_empty()) {
        return if spawn_detached(Path::new(&custom), &["file".into(), file.into()]) { Ok(()) } else { Err(format!("{} could not be started", Path::new(&custom).display())) };
    }
    let editor = std::env::var("ENVKIT_EDITOR").or_else(|_| std::env::var("STACKLET_EDITOR")).ok().filter(|v| !v.is_empty());
    open_with(file, editor)
}

/// shell.showItemInFolder: the file selected in Explorer/Finder; on Linux its folder opens
/// (xdg-open can't select). `ENVKIT_EDITOR_OPENER` gets `reveal <file>` instead (tests).
pub fn reveal(file: &Path) -> Result<(), String> {
    if let Some(custom) = std::env::var_os("ENVKIT_EDITOR_OPENER").filter(|v| !v.is_empty()) {
        return if spawn_detached(Path::new(&custom), &["reveal".into(), file.into()]) { Ok(()) } else { Err(format!("{} could not be started", Path::new(&custom).display())) };
    }
    let ok = if cfg!(windows) {
        explorer("/select,", file)
    } else if cfg!(target_os = "macos") {
        spawn_detached(Path::new("open"), &["-R".into(), file.into()])
    } else {
        return file_manager(file.parent().unwrap_or(file));
    };
    if ok { Ok(()) } else { Err(format!("could not show {}", file.display())) }
}

fn open_with(file: &Path, editor: Option<String>) -> Result<(), String> {
    if !file.exists() {
        return Err(format!("{} does not exist yet", file.display()));
    }
    let (cmd, args, fallback): (PathBuf, Vec<String>, Option<Vec<String>>) = match editor {
        Some(e) => (PathBuf::from(e), vec![], None),
        None if cfg!(windows) => {
            let pf = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
            let npp = [
                PathBuf::from(pf("ProgramFiles", r"C:\Program Files")).join(r"Notepad++\notepad++.exe"),
                PathBuf::from(pf("ProgramFiles(x86)", r"C:\Program Files (x86)")).join(r"Notepad++\notepad++.exe"),
                PathBuf::from(pf("LOCALAPPDATA", "")).join(r"Programs\Notepad++\notepad++.exe"),
            ];
            let cmd = npp.into_iter().find(|p| p.exists()).unwrap_or_else(|| PathBuf::from(pf("WINDIR", r"C:\Windows")).join("notepad.exe"));
            (cmd, vec![], None)
        }
        None if cfg!(target_os = "macos") => (PathBuf::from("open"), vec![], Some(vec!["-t".to_string()])),
        None => (PathBuf::from("xdg-open"), vec![], None),
    };
    let file = file.to_path_buf();
    std::thread::spawn(move || {
        let run = |extra: &[String]| crate::base::process::std_command(&cmd).args(&args).args(extra).arg(&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().and_then(|mut c| c.wait());
        let ok = run(&[]).map(|s| s.success()).unwrap_or(false);
        if let (false, Some(f)) = (ok, fallback) {
            let _ = run(&f);
        }
    });
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// What the shim wrote, once it ends with the line break `echo` puts last.
    fn wait_for(out: &Path, until: Instant) -> Option<String> {
        loop {
            if let Some(text) = std::fs::read(out).ok().map(|b| String::from_utf8_lossy(&b).into_owned()).filter(|t| t.ends_with('\n')) {
                return Some(text);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// VS Code, Cursor and the JetBrains launchers are `.cmd` files. A project folder named `R&D`
    /// reached them as `R`, and cmd ran `D` as a command of its own.
    #[test]
    fn an_editor_shim_gets_the_folder_as_one_argument() {
        let tmp = tempfile::tempdir().unwrap();
        let mut runs = vec![];
        for (n, bin) in ["bin", "my bin"].into_iter().enumerate() {
            let dir = tmp.path().join(bin);
            std::fs::create_dir(&dir).unwrap();
            for (i, name) in ["R&D", "a b&c", "100%PATH%", "a^b", "مشروع & x", "wow!", "a|b", "R&D (2)"].into_iter().enumerate() {
                // Every other one on a network drive.
                let folder = format!(r"{}\{name}", if i % 2 == 0 { r"C:\Sites" } else { r"\\nas\web" });
                let out = tmp.path().join(format!("out-{n}-{i}.txt"));
                let shim = dir.join(format!("code{i}.cmd"));
                std::fs::write(&shim, format!("@echo off\r\nchcp 65001 >nul\r\necho %*> \"{}\"\r\n", out.display())).unwrap();
                let started = spawn_detached(&shim, &[folder.clone().into()]);
                runs.push((bin, folder, out, started));
            }
        }
        // One deadline for all of them: a full machine takes seconds to start a single cmd.
        let until = Instant::now() + Duration::from_secs(60);
        let mut wrong = vec![];
        for (bin, folder, out, started) in runs {
            let got = wait_for(&out, until).unwrap_or_default();
            let got = got.trim();
            let got = got.strip_prefix('"').and_then(|g| g.strip_suffix('"')).unwrap_or(got);
            if !started || got != folder {
                wrong.push(format!("{bin}: {folder} arrived as {got:?} (started: {started})"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// `explorer.exe C:\Sites\a,b` opens Documents.
    #[test]
    fn explorer_gets_the_path_in_quotes() {
        assert_eq!(explorer_args("", Path::new(r"C:\Sites\a,b")), r#""C:\Sites\a,b""#);
        assert_eq!(explorer_args("/select,", Path::new(r"C:\Sites\R&D, x\a.sql")), r#"/select,"C:\Sites\R&D, x\a.sql""#);
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn ticked_folders_go_first_on_the_path_once() {
        let dirs: Vec<PathBuf> = ["/data/bin", "/data/php"].iter().map(PathBuf::from).collect();
        let now = std::env::join_paths(["/usr/bin", "/data/php/", "/opt"]).unwrap();
        let got: Vec<PathBuf> = std::env::split_paths(&path_with(&dirs, Some(&now)).unwrap()).collect();
        assert_eq!(got, ["/data/bin", "/data/php", "/usr/bin", "/opt"].map(PathBuf::from));
        assert_eq!(path_with(&dirs, None).unwrap(), std::env::join_paths(&dirs).unwrap());
        // Nothing ticked: the inherited PATH is left alone.
        assert_eq!(path_with(&[], Some(&now)), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_folders_compare_without_case_or_slash() {
        let got = path_with(&[PathBuf::from(r"C:\data\bin")], Some(std::ffi::OsStr::new(r"C:\Windows;c:/Data/Bin/"))).unwrap();
        assert_eq!(got, std::ffi::OsString::from(r"C:\data\bin;C:\Windows"));
    }
}
