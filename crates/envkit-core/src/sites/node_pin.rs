//! A site's Node version (Electron's site-node-pin.ts and resolveSiteNodeBin in nvm.ts): the
//! `.nvmrc` / `.node-version` pin, which `.nvmrc` EnvKit may delete, and which Node a site runs.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::base::paths::DataDir;

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

fn has_node(dir: &Path) -> bool {
    dir.join(exe("node")).is_file()
}

/// `^\d+(\.\d+){0,2}$` or a full version with a prerelease tag.
fn pin_ok(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let digits = parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    match pre {
        None => digits && (1..=3).contains(&parts.len()),
        Some(p) => digits && parts.len() == 3 && !p.is_empty() && p.split('.').all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) && p.as_bytes()[0] != b'-',
    }
}

fn strip_v(v: &str) -> &str {
    v.strip_prefix('v').or_else(|| v.strip_prefix('V')).unwrap_or(v)
}

/// normalizeNodePin: None for empty, an error for anything that is not a version.
pub fn normalize(raw: Option<&str>) -> Result<Option<String>, String> {
    let v = strip_v(raw.unwrap_or("").trim());
    if v.is_empty() {
        return Ok(None);
    }
    if !pin_ok(v) {
        return Err(format!("Invalid Node version: {}", raw.unwrap_or("")));
    }
    Ok(Some(v.to_string()))
}

/// nodePinFile: the first of `.nvmrc`, `.node-version` with content.
pub fn pin_file(root: &Path) -> Option<&'static str> {
    [".nvmrc", ".node-version"].into_iter().find(|f| std::fs::read_to_string(root.join(f)).is_ok_and(|t| !t.trim().is_empty()))
}

/// readNvmrc: the pinned version, `v` dropped.
pub fn read_pin(root: &Path) -> Option<String> {
    [".nvmrc", ".node-version"].into_iter().find_map(|f| {
        let raw = std::fs::read_to_string(root.join(f)).ok()?;
        let t = raw.trim();
        (!t.is_empty()).then(|| strip_v(t).to_string())
    })
}

fn inside_git_work_tree(dir: &Path) -> bool {
    dir.ancestors().any(|d| d.join(".git").exists())
}

/// isTrackedByGit: inside a work tree with no git to ask counts as tracked (never delete).
pub fn tracked_by_git(root: &Path, file: &str) -> bool {
    if !inside_git_work_tree(root) {
        return false;
    }
    match crate::base::process::std_command("git").args(["-C"]).arg(root).args(["ls-files", "--error-unmatch", "--", file]).env("GIT_TERMINAL_PROMPT", "0").output() {
        Ok(out) => out.status.code() != Some(1),
        Err(_) => true,
    }
}

/// nodePinLock: why the pin can't be removed (`node-version`, `tracked`, `not-ours`), None
/// when there is no pin or it is EnvKit's own unchanged `.nvmrc`.
pub fn pin_lock(root: &Path, written: Option<&str>, tracked: bool) -> Option<&'static str> {
    match pin_file(root)? {
        ".node-version" => Some("node-version"),
        _ if tracked => Some("tracked"),
        _ => {
            let content = std::fs::read_to_string(root.join(".nvmrc")).ok();
            match written {
                Some(w) if content.as_deref() == Some(format!("{w}\n").as_str()) => None,
                _ => Some("not-ours"),
            }
        }
    }
}

/// writeSiteNodePin: writes `.nvmrc`, or with None removes only EnvKit's own unchanged one.
pub fn write_pin(root: &Path, version: Option<&str>, written: Option<&str>, tracked: bool) -> Result<Option<String>, String> {
    if !root.is_dir() {
        return Err(format!("Project folder not found: {}", root.display()));
    }
    let file = root.join(".nvmrc");
    if let Some(v) = normalize(version)? {
        std::fs::write(&file, format!("{v}\n")).map_err(|e| format!("{}: {e}", file.display()))?;
        return Ok(Some(v));
    }
    match pin_lock(root, written, tracked) {
        Some("node-version") => Err("The Node version comes from .node-version, which EnvKit leaves alone. Edit or delete it in the project to use the default Node.".into()),
        Some("tracked") => Err("The Node version comes from the project's own .nvmrc, which is committed to its Git repository, so EnvKit won't delete it. Edit it in the project, or pick a version.".into()),
        Some(_) => {
            let first = std::fs::read_to_string(&file).unwrap_or_default().trim().lines().next().unwrap_or("").to_string();
            Err(format!("Left .nvmrc alone: it holds \"{first}\", which EnvKit did not write (or it changed since), so EnvKit won't delete it. Edit or delete it in the project to change the Node version."))
        }
        None => {
            if pin_file(root) == Some(".nvmrc") {
                let _ = std::fs::remove_file(&file);
            }
            Ok(None)
        }
    }
}

fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

/// bestInstalledMatch: the exact version, else the newest one starting with `spec.`.
pub fn best_match(spec: &str, installed: &[String]) -> Option<String> {
    let want = strip_v(spec.trim());
    if want.is_empty() {
        return None;
    }
    if installed.iter().any(|v| v == want) {
        return Some(want.to_string());
    }
    let prefix = if want.ends_with('.') { want.to_string() } else { format!("{want}.") };
    installed.iter().filter(|v| v.starts_with(&prefix)).max_by_key(|v| version_key(v)).cloned()
}

/// nvm's versions and where each one's `node` lives: nvm-sh's `~/.nvm/versions/node` on
/// macOS/Linux, nvm-windows' NVM_HOME on Windows (registry lookup not ported: the process env).
pub fn nvm_versions() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    if cfg!(windows) {
        let Some(home) = std::env::var_os("NVM_HOME").map(PathBuf::from) else { return out };
        for e in std::fs::read_dir(&home).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = strip_v(&name).to_string();
            if v.split('.').count() == 3 && has_node(&e.path()) {
                out.push((v, e.path()));
            }
        }
    } else {
        let dirs = [std::env::var_os("NVM_DIR").map(PathBuf::from), Some(crate::base::paths::home_dir().join(".nvm"))];
        let Some(nvm) = dirs.into_iter().flatten().find(|d| d.join("versions").join("node").is_dir()) else { return out };
        for e in std::fs::read_dir(nvm.join("versions").join("node")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = strip_v(&name).to_string();
            let bin = e.path().join("bin");
            if name.starts_with('v') && v.split('.').count() == 3 && has_node(&bin) {
                out.push((v, bin));
            }
        }
    }
    out.sort_by_key(|(v, _)| std::cmp::Reverse(version_key(v)));
    out
}

/// EnvKit's installed Node versions and their `node` folders.
pub fn envkit_versions(data: &DataDir) -> Vec<(String, PathBuf)> {
    crate::services::installer::installed_versions(data, "nodejs")
        .into_iter()
        .filter_map(|v| {
            let root = crate::services::installer::install_dir(data, "nodejs", &v);
            let dir = if cfg!(windows) { root } else { root.join("bin") };
            has_node(&dir).then_some((v, dir))
        })
        .collect()
}

/// resolveSiteNodeBin: the pin via nvm, then via EnvKit's versions; EnvKit's active Node; any
/// nvm version; the first `node` on PATH. `{dir, version, source, from, pin}`.
pub fn resolve(data: &DataDir, root: &Path, ignore_pin: bool) -> Value {
    let nvm = nvm_versions();
    let envkit = envkit_versions(data);
    let pin = if ignore_pin { None } else { read_pin(root) };
    let out = |dir: Option<&Path>, version: Option<&str>, source: Option<&str>, from: Option<&str>| json!({ "dir": dir, "version": version, "source": source, "from": from, "pin": pin });
    if let Some(p) = &pin {
        let names: Vec<String> = nvm.iter().map(|(v, _)| v.clone()).collect();
        if let Some((v, d)) = best_match(p, &names).and_then(|m| nvm.iter().find(|(v, _)| *v == m)) {
            return out(Some(d), Some(v), Some("nvmrc"), Some("nvm"));
        }
        let names: Vec<String> = envkit.iter().map(|(v, _)| v.clone()).collect();
        if let Some((v, d)) = best_match(p, &names).and_then(|m| envkit.iter().find(|(v, _)| *v == m)) {
            return out(Some(d), Some(v), Some("nvmrc"), Some("envkit"));
        }
    }
    if let Some(d) = crate::services::node_runtime::envkit_bin_dir(data) {
        let v = envkit.iter().find(|(_, x)| *x == d).map(|(v, _)| v.clone());
        return out(Some(&d), v.as_deref(), Some("bundled"), Some("envkit"));
    }
    if let Some((v, d)) = nvm.first() {
        return out(Some(d), Some(v), Some("global"), Some("nvm"));
    }
    if let Some(d) = crate::base::user_path::dirs().into_iter().find(|d| d.is_absolute() && has_node(d)) {
        return out(Some(&d), None, Some("global"), Some("path"));
    }
    out(None, None, None, None)
}

/// The folder of the Node a site runs on.
pub fn site_dir(data: &DataDir, root: &Path) -> Option<PathBuf> {
    resolve(data, root, false)["dir"].as_str().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_follow_electron() {
        assert_eq!(normalize(Some(" v22 ")).unwrap().as_deref(), Some("22"));
        assert_eq!(normalize(Some("26.2.0-rc.1")).unwrap().as_deref(), Some("26.2.0-rc.1"));
        assert_eq!(normalize(Some("")).unwrap(), None);
        assert_eq!(normalize(Some("lts/*")).unwrap_err(), "Invalid Node version: lts/*");
        let installed = vec!["22.1.0".to_string(), "22.11.0".into(), "26.2.0".into()];
        assert_eq!(best_match("22", &installed).as_deref(), Some("22.11.0"));
        assert_eq!(best_match("v26.2.0", &installed).as_deref(), Some("26.2.0"));
        assert_eq!(best_match("2", &installed), None);

        let d = std::env::temp_dir().join(format!("ek-pin-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(write_pin(&d, Some("22"), None, false).unwrap().as_deref(), Some("22"));
        assert_eq!((pin_file(&d), read_pin(&d).as_deref()), (Some(".nvmrc"), Some("22")));
        assert!(write_pin(&d, None, None, false).unwrap_err().starts_with("Left .nvmrc alone: it holds \"22\""), "not recorded as EnvKit's");
        assert!(write_pin(&d, None, Some("22"), true).unwrap_err().contains("committed to its Git repository"));
        assert_eq!(write_pin(&d, None, Some("22"), false).unwrap(), None);
        assert_eq!(pin_file(&d), None);
        std::fs::write(d.join(".node-version"), "20\n").unwrap();
        assert!(write_pin(&d, None, None, false).unwrap_err().contains(".node-version"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
