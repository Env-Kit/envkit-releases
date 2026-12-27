//! Language runtimes EnvKit downloads but never starts: Python, Go, Bun, Deno, Rust and Java
//! (Electron's runtime-category services; Node.js is node_runtime.rs). An install lands in
//! `services/<id>/<version>` like any service; the active version's binary is
//! recorded in `services.<id>.binary` + `installed_version` as Electron's sync-config does, so
//! the Environment Path candidates (`<id>:bin`) and the runtime pages read it as they always have.
//! What Electron's installer does after extracting is done here too: Rust's standalone tarball
//! is merged into one prefix (rust-configure.ts), and an embeddable Python is made usable
//! (python-configure.ts: `import site`, the script-folder hook, pip). Java is Eclipse Temurin's
//! JDK; the macOS tarball keeps it under `Contents/Home`, which is moved to the version folder's
//! top so `bin/java` sits where it does on Windows and Linux.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::engine::{Engine, InstallReport};
use crate::services::installer::{Artifact, Fetch, Format};

/// (id, label), in the order the Services page lists them after Node.js.
pub const IDS: [(&str, &str); 6] = [("python", "Python"), ("go", "Go"), ("bun", "Bun"), ("deno", "Deno"), ("rust", "Rust"), ("java", "Java")];

pub fn is_runtime(id: &str) -> bool {
    IDS.iter().any(|(i, _)| *i == id)
}

pub fn label(id: &str) -> &'static str {
    IDS.iter().find(|(i, _)| *i == id).map_or("Runtime", |(_, l)| l)
}

/// serviceBinaryName: rustc is the sysroot anchor (`<bin>/../lib/rustlib`); Python is
/// `python.exe` on Windows and `python3` elsewhere.
fn binary_base(id: &str) -> &str {
    match id {
        "rust" => "rustc",
        "python" if cfg!(windows) => "python",
        "python" => "python3",
        other => other,
    }
}

/// The runtime's binary in an install folder: the folder itself, then bin/ and sbin/ (Go's
/// zip has `bin/go.exe`, Bun's and Deno's the binary at the top).
pub fn find_binary(id: &str, dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { format!("{}.exe", binary_base(id)) } else { binary_base(id).to_string() };
    ["", "bin", "sbin"].iter().map(|s| if s.is_empty() { dir.join(&name) } else { dir.join(s).join(&name) }).find(|p| p.is_file())
}

/// Components of the upstream standalone tarball a local toolchain doesn't need: the offline
/// docs are most of its files.
fn skipped_component(name: &str) -> bool {
    matches!(name, "rust-docs" | "rust-docs-json" | "rust-docs-preview" | "rust-docs-json-preview")
}

/// Move `src` into `dest`, merging folders that exist on both sides.
fn merge_into(src: &Path, dest: &Path) -> std::io::Result<()> {
    if !dest.exists() {
        return std::fs::rename(src, dest);
    }
    if src.is_dir() && dest.is_dir() {
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            merge_into(&entry.path(), &dest.join(entry.file_name()))?;
        }
        return std::fs::remove_dir(src);
    }
    if dest.is_dir() {
        std::fs::remove_dir_all(dest)?;
    } else {
        std::fs::remove_file(dest)?;
    }
    std::fs::rename(src, dest)
}

/// configureRustInstall: lay a Rust install out as one prefix (`bin/rustc`, `bin/cargo`,
/// `lib/rustlib/<target>/…`), what the standalone `install.sh --prefix` does. The mirror
/// archives are already merged (no `components` file: nothing to do). Upstream's tarball has a
/// `components` list and a folder per component; left that way, rustc can't find std and the
/// toolchain builds nothing. Returns the components merged.
pub fn configure_rust(dir: &Path) -> Result<Vec<String>, String> {
    let list = dir.join("components");
    let Ok(text) = std::fs::read_to_string(&list) else { return Ok(vec![]) };
    let mut merged = vec![];
    for component in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // A name from the archive: one plain folder name, never a path.
        if component.contains(['/', '\\']) || component == "." || component == ".." {
            continue;
        }
        let src = dir.join(component);
        if !src.is_dir() {
            continue;
        }
        if skipped_component(component) {
            std::fs::remove_dir_all(&src).map_err(|e| format!("{}: {e}", src.display()))?;
            continue;
        }
        let _ = std::fs::remove_file(src.join("manifest.in"));
        for entry in std::fs::read_dir(&src).map_err(|e| format!("{}: {e}", src.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            merge_into(&entry.path(), &dir.join(entry.file_name())).map_err(|e| format!("{}: {e}", entry.path().display()))?;
        }
        std::fs::remove_dir(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        merged.push(component.to_string());
    }
    for leftover in ["components", "install.sh", "rust-installer-version"] {
        let _ = std::fs::remove_file(dir.join(leftover));
    }
    Ok(merged)
}

/// configureJavaInstall: Temurin's macOS tarball is a bundle (`Contents/Home/bin/java`, plus
/// `Contents/Info.plist` and `Contents/MacOS/libjli.dylib`). Its `Home` becomes the version
/// folder so `bin/java` and JAVA_HOME are the version folder on every OS. A folder already laid
/// out (Windows, Linux, the mirror) is left alone. Returns whether it moved anything.
pub fn configure_java(dir: &Path) -> Result<bool, String> {
    let home = dir.join("Contents").join("Home");
    if dir.join("bin").is_dir() || !home.join("bin").is_dir() {
        return Ok(false);
    }
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    // Home's entries move up beside Contents; then the rest of the bundle goes (only a launcher
    // stub and the plist, nothing the JDK reads from Home).
    let staged = dir.join(".envkit-java-home");
    std::fs::rename(&home, &staged).map_err(|e| io(&home, e))?;
    std::fs::remove_dir_all(dir.join("Contents")).map_err(|e| io(&dir.join("Contents"), e))?;
    for entry in std::fs::read_dir(&staged).map_err(|e| io(&staged, e))? {
        let entry = entry.map_err(|e| e.to_string())?;
        merge_into(&entry.path(), &dir.join(entry.file_name())).map_err(|e| io(&entry.path(), e))?;
    }
    std::fs::remove_dir(&staged).map_err(|e| io(&staged, e))?;
    Ok(true)
}

/// JAVA_HOME for a java binary (`<home>/bin/java`).
pub fn java_home(binary: &Path) -> Option<PathBuf> {
    binary.parent().and_then(Path::parent).map(Path::to_path_buf)
}

/// The `._pth` next to python.exe (`python312._pth`).
pub fn find_pth(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        name.starts_with("python") && name.ends_with("._pth") && name["python".len()..name.len() - "._pth".len()].bytes().all(|b| b.is_ascii_digit()) && name.len() > "python._pth".len()
    })
}

fn is_import_site(line: &str) -> bool {
    line.trim_matches([' ', '\t']) == "import site"
}

fn is_commented_import_site(line: &str) -> bool {
    line.trim_matches([' ', '\t']).strip_prefix('#').is_some_and(|rest| rest.trim_matches([' ', '\t']) == "import site")
}

/// enableSiteImports: `import site` in the `._pth`, so site-packages is importable (without it
/// pip "succeeds" and nothing imports). Uncomments the line, or appends one keeping the EOL.
pub fn enable_site_imports(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if lines.iter().any(|l| is_import_site(l)) {
        return None;
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if lines.iter().any(|l| is_commented_import_site(l)) {
        let mut done = false;
        let out: Vec<String> = text
            .split_inclusive('\n')
            .map(|raw| {
                let body = raw.trim_end_matches(['\r', '\n']);
                if !done && is_commented_import_site(body) {
                    done = true;
                    format!("import site{}", &raw[body.len()..])
                } else {
                    raw.to_string()
                }
            })
            .collect();
        return Some(out.concat());
    }
    Some(format!("{}{eol}import site{eol}", text.trim_end()))
}

/// SCRIPT_DIR_PTH: a `._pth` puts Python in safe-path mode, so `python main.py` no longer finds
/// the modules next to main.py (envkit-releases #177). With `import site` on, this one-line
/// `.pth` in site-packages puts the script's folder back, as CPython does without a `._pth`.
pub const SCRIPT_DIR_PTH_FILE: &str = "envkit-script-dir.pth";
pub const SCRIPT_DIR_PTH_CONTENT: &str = "import sys, os; a = getattr(sys, 'argv', None) or ['']; getattr(sys.flags, 'safe_path', True) and sys.path.insert(0, '' if a[0] in ('', '-c') else os.getcwd() if a[0] == '-m' else (lambda p: p if os.path.isdir(p) or p.lower().endswith(('.pyz', '.zip')) else os.path.dirname(p))(os.path.abspath(a[0])))\n";

pub const PIP_VERSION: &str = "25.2";
const PIP_SHA256: &str = "6d67a2b4e7f14d8b31b8b52648866fa717f45a1eb70e83002f4331d07e953717";

fn pip_wheel_name() -> String {
    format!("pip-{PIP_VERSION}-py3-none-any.whl")
}

fn pip_artifact() -> Artifact {
    let file = pip_wheel_name();
    Artifact {
        id: "pip".into(),
        version: PIP_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: Format::Raw,
        sha256: PIP_SHA256.into(),
        mirror: format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{file}"),
        urls: vec![format!("https://files.pythonhosted.org/packages/py3/p/pip/{file}")],
    }
}

/// configurePythonInstall for an embeddable Python (a folder with a `._pth`): `import site`,
/// the script-folder hook, and pip. A Python without a `._pth` (a full install) is left as it is.
/// pip failing to download is an error on purpose (#65: a "successful" install where nothing
/// could be installed); registering it (Scripts/pip.exe) is best effort, `python -m pip` works.
pub fn configure_python(dir: &Path, fetch: &dyn Fetch) -> Result<(), String> {
    configure_python_with(dir, fetch, &pip_artifact())
}

/// How long registering pip may take (Electron's execFileSync timeout).
const PIP_REGISTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs `cmd` to its end, or kills it after `limit` (or once `fetch` says the install was
/// cancelled). Its outcome doesn't matter to the caller: the step is best effort.
fn run_bounded(mut cmd: std::process::Command, limit: std::time::Duration, fetch: &dyn Fetch) {
    let Ok(mut child) = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else { return };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if start.elapsed() >= limit || fetch.cancelled().is_some() => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

/// [`configure_python`] with the pip wheel to fetch (tests pass one of their own: the real
/// wheel's checksum may already sit in a gate's download cache).
fn configure_python_with(dir: &Path, fetch: &dyn Fetch, pip: &Artifact) -> Result<(), String> {
    let Some(pth) = find_pth(dir) else { return Ok(()) };
    let text = std::fs::read_to_string(&pth).map_err(|e| format!("{}: {e}", pth.display()))?;
    if let Some(new) = enable_site_imports(&text) {
        std::fs::write(&pth, new).map_err(|e| format!("{}: {e}", pth.display()))?;
    }
    let site = dir.join("Lib").join("site-packages");
    std::fs::create_dir_all(&site).map_err(|e| format!("{}: {e}", site.display()))?;
    let hook = site.join(SCRIPT_DIR_PTH_FILE);
    if std::fs::read_to_string(&hook).ok().as_deref() != Some(SCRIPT_DIR_PTH_CONTENT) {
        std::fs::write(&hook, SCRIPT_DIR_PTH_CONTENT).map_err(|e| format!("{}: {e}", hook.display()))?;
    }
    if site.join("pip").is_dir() {
        return Ok(());
    }
    let wheel = dir.join(pip_wheel_name());
    crate::services::installer::download_verified(pip, fetch, &wheel)
        .map_err(|e| format!("pip could not be set up for Python: {e}. Check your connection and install Python again."))?;
    // A wheel is a zip: extracted into site-packages, `python -m pip` runs.
    let as_zip = Artifact { format: Format::Zip, ..pip.clone() };
    let unpacked = crate::services::installer::extract(&as_zip, &wheel, &site);
    if let Err(e) = unpacked {
        let _ = std::fs::remove_file(&wheel);
        return Err(format!("pip could not be set up for Python: {e}"));
    }
    if !site.join("pip").is_dir() {
        let _ = std::fs::remove_file(&wheel);
        return Err(format!("{} did not contain a pip package", pip_wheel_name()));
    }
    // Registers pip (dist-info + Scripts/pip.exe), offline from the wheel just downloaded.
    // Bounded: a hung python.exe (an AV scan, a locked file) must not hang the install.
    if let Some(python) = find_binary("python", dir) {
        let mut cmd = crate::base::process::std_command(&python);
        cmd.args(["-m", "pip", "install", "--no-index", "--no-warn-script-location", "--force-reinstall"]).arg(&wheel);
        run_bounded(cmd, PIP_REGISTER_TIMEOUT, fetch);
    }
    // --force-reinstall uninstalls before it installs: stopped in between (the time limit,
    // Stop install), site-packages has no pip left. Unpack the wheel again so `python -m pip`
    // works, or fail the install rather than report a Python without pip (#65).
    if !site.join("pip").is_dir() {
        let again = crate::services::installer::extract(&as_zip, &wheel, &site);
        if again.is_err() || !site.join("pip").is_dir() {
            let _ = std::fs::remove_file(&wheel);
            return Err("pip could not be set up for Python: registering it was interrupted. Install Python again.".into());
        }
    }
    let _ = std::fs::remove_file(&wheel);
    Ok(())
}

/// Download + extract (installer::install_with), then `setup`.
/// A failed setup is undone, as Electron only records an install once its configure step
/// passed (#65): a version folder this call created is removed and the version that was active
/// before is active again, so the card doesn't read installed and Install can be clicked again.
pub(crate) fn install_files(data: &crate::base::paths::DataDir, art: &Artifact, fetch: &dyn Fetch, report: crate::services::installer::Report, setup: &dyn Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
    // install_with's own lock ends when the folder is in place, before `setup`: a second
    // install of the same version then saw "Already installed" and ran the setup on the same
    // folder at once. Two Rust setups moving the same component folders: "Rust was not
    // installed: ~/.local/share/envkit/services/rust/1.99.1/cargo/bin: No such file or directory
    // (os error 2)". One install and setup per version.
    let _setup = crate::services::installer::one_at_a_time(&crate::services::installer::install_dir(data, &art.id, &format!(".setup-{}", art.version)));
    let before = crate::services::installer::active_version(data, &art.id);
    let existed = crate::services::installer::install_dir(data, &art.id, &art.version).is_dir();
    let dir = crate::services::installer::install_with(data, art, fetch, report)?;
    if let Err(e) = setup(&dir) {
        if !existed {
            if let Err(u) = crate::services::installer::uninstall(data, &art.id, Some(&art.version)) {
                tracing::warn!("{} {}: could not remove the half-set-up install: {u}", art.id, art.version);
            }
        }
        match before.as_deref() {
            Some(v) if v != art.version && crate::services::installer::install_dir(data, &art.id, v).is_dir() => {
                let _ = crate::services::installer::set_active(data, &art.id, v);
            }
            _ => {}
        }
        return Err(e);
    }
    Ok(dir)
}

impl Engine {
    /// The Services page's entry for a runtime: installed (EnvKit's own copy, or one Electron
    /// recorded), its version, and what this build can download for this machine.
    pub(crate) fn runtime_status(&self, id: &str) -> Value {
        let binary = self.runtime_binary(id);
        let version = self
            .config
            .raw_value(&["services", id, "installed_version"])
            .and_then(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string))
            .or_else(|| crate::services::installer::active_version(&self.data, id));
        json!({
            "id": id, "label": label(id), "kind": "language",
            "installed": binary.is_some(),
            "installable": crate::services::installer::find(id).map(|a| a.version),
            "installableVersions": crate::services::installer::offered_versions(id),
            "typedVersions": crate::services::installer::accepts_typed_version(id),
            "binary": binary,
            "version": if binary.is_some() { version } else { None },
            "activeVersion": crate::services::installer::active_version(&self.data, id),
            "patchUpdate": self.runtime_line_update(id),
            "state": "stopped", "pid": null, "ports": [],
            "reason": null, "restarts": 0, "since": null,
        })
    }

    /// The newer build of the active version's own line (Node.js, Python, Java).
    fn runtime_line_update(&self, id: &str) -> Option<String> {
        crate::services::installer::line_update(id, &crate::services::installer::active_version(&self.data, id)?, &crate::services::installer::offered_versions(id))
    }

    /// Node.js's Services card (node_runtime.rs installs it; nvm and a system Node are the page's
    /// own badges, as in Electron).
    pub(crate) fn node_card_status(&self) -> Value {
        let active = crate::services::installer::active_version(&self.data, "nodejs");
        json!({
            "id": "nodejs", "label": "Node.js", "kind": "language",
            "installed": active.is_some(),
            "installable": crate::services::installer::find("nodejs").map(|a| a.version),
            "installableVersions": crate::services::installer::offered_versions("nodejs"),
            "binary": crate::services::node_runtime::envkit_bin_dir(&self.data),
            "version": active, "activeVersion": active,
            "patchUpdate": self.runtime_line_update("nodejs"),
            "state": "stopped", "pid": null, "ports": [],
            "reason": null, "restarts": 0, "since": null,
        })
    }

    /// JAVA_HOME of EnvKit's active Java (None when it is not installed or turned off in
    /// Settings → Services).
    pub(crate) fn java_home(&self) -> Option<PathBuf> {
        if !self.service_enabled("java") {
            return None;
        }
        self.runtime_binary("java").and_then(|b| java_home(&b))
    }

    /// Every runtime card, Node.js first.
    pub(crate) fn runtime_statuses(&self) -> Vec<Value> {
        std::iter::once(self.node_card_status()).chain(IDS.iter().map(|(id, _)| self.runtime_status(id))).collect()
    }

    /// `services.<id>.binary` when that file is there, else the active version's binary.
    pub(crate) fn runtime_binary(&self, id: &str) -> Option<PathBuf> {
        let stored = self.raw_binary(id);
        if !stored.is_empty() && Path::new(&stored).is_file() {
            return Some(PathBuf::from(stored));
        }
        crate::services::installer::active_dir(&self.data, id).and_then(|d| find_binary(id, &d))
    }

    /// Records the active version's binary in `services.<id>`, or clears it when none is left
    /// (the section and its other keys stay, as Mercure's does).
    pub(crate) fn record_runtime(&self, id: &str) -> Result<Option<PathBuf>, String> {
        let keys: &[&str] = &["services", id];
        let active = crate::services::installer::active_version(&self.data, id);
        let binary = crate::services::installer::active_dir(&self.data, id).and_then(|d| find_binary(id, &d));
        let mut section = self.config.raw_section(keys).unwrap_or_default();
        match (&active, &binary) {
            (Some(v), Some(b)) => {
                section.insert("binary".into(), json!(b));
                section.insert("installed_version".into(), json!(v));
            }
            _ => {
                if section.is_empty() {
                    return Ok(None);
                }
                // Only clear what EnvKit itself put there: a binary outside services/ is the user's.
                // (Windows compares case-insensitively: a drive letter's case may differ.)
                let services = crate::services::installer::services_dir(&self.data).to_string_lossy().into_owned();
                let ours = section.get("binary").and_then(Value::as_str).is_none_or(|b| b.is_empty() || crate::base::winpath::PathApi::native().is_inside(b, &services));
                if !ours {
                    return Ok(None);
                }
                section.insert("binary".into(), json!(""));
                section.remove("installed_version");
            }
        }
        // Nothing but the cleared binary left (the last version is gone): the section goes too,
        // instead of an empty `[services.java]` in config.toml (1.0.12-test.1).
        let section = (!crate::engine::only_cleared_keys(&section)).then_some(section);
        self.config.set_raw_section(keys, section.as_ref()).map_err(|e| e.to_string())?;
        // Its folder in Environment Path moved: ops::dispatch resyncs PATH after the op.
        self.runtime_path_stale.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(binary)
    }

    /// Install a runtime: download (checksum checked), the post-extract setup, then record its
    /// binary. The PATH follows when `<id>:bin` is already ticked (Environment Path).
    pub(crate) async fn install_runtime(&self, id: &str, version: Option<&str>, report: InstallReport) -> Result<Value, String> {
        let art = crate::services::installer::resolve_requested(label(id), id, version).await?;
        let (data, rec, fetch) = (self.data.clone(), report.clone(), self.install_fetch(id));
        let (before, version) = (crate::services::installer::active_version(&self.data, id), art.version.clone());
        let owned = id.to_string();
        let dir = tokio::task::spawn_blocking(move || {
            let setup = |dir: &Path| -> Result<(), String> {
                rec("Configuring…", Some(90.0));
                match owned.as_str() {
                    "rust" => {
                        configure_rust(dir)?;
                    }
                    "python" => configure_python(dir, &fetch)?,
                    "java" => {
                        configure_java(dir)?;
                    }
                    _ => {}
                }
                let b = find_binary(&owned, dir).ok_or_else(|| format!("its {} is missing from the download", binary_base(&owned)))?;
                // Zips carry no file modes (Electron's installer marks the binary too).
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", b.display()))?;
                }
                let _ = b;
                Ok(())
            };
            install_files(&data, &art, &fetch, &*rec, &setup)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{} was not installed: {e}", label(id)))?;
        // Installed beside the default: the recorded binary (and PATH) stays the default's.
        let binary = if crate::services::installer::active_version(&self.data, id).as_deref() == Some(version.as_str()) { self.record_runtime(id)? } else { find_binary(id, &dir) };
        let binary = binary.ok_or_else(|| format!("{}'s {} is missing from its download", label(id), binary_base(id)))?;
        // (ops.rs resyncs the PATH afterwards: env_sync needs the Arc.)
        let out = json!({ "ok": true, "dir": dir, "binary": binary, "service": self.runtime_status(id) });
        Ok(self.runtime_installed(id, label(id), &version, before, out, &report))
    }

    /// The end of a runtime's install: its last step, and in the answer the `note` when another
    /// version stays the default.
    pub(crate) fn runtime_installed(&self, id: &str, label: &str, version: &str, before: Option<String>, mut out: Value, report: &InstallReport) -> Value {
        let now = crate::services::installer::active_version(&self.data, id);
        match before.filter(|b| now.as_deref() == Some(b.as_str()) && b != version) {
            Some(active) => {
                report(&crate::engine::beside_step(&active), Some(100.0));
                out["note"] = json!(crate::engine::beside_note(id, label, version, &active));
            }
            None => report("Installed successfully", Some(100.0)),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_imports_are_enabled_once() {
        assert_eq!(enable_site_imports("python312.zip\r\n.\r\n\r\n# Uncomment to run site.main() automatically\r\n#import site\r\n").as_deref(), Some("python312.zip\r\n.\r\n\r\n# Uncomment to run site.main() automatically\r\nimport site\r\n"));
        assert_eq!(enable_site_imports("python312.zip\n.\n# import site\n").as_deref(), Some("python312.zip\n.\nimport site\n"));
        assert_eq!(enable_site_imports("python312.zip\n.\nimport site\n"), None, "already on");
        assert_eq!(enable_site_imports("python312.zip\r\n.\r\n").as_deref(), Some("python312.zip\r\n.\r\nimport site\r\n"));
        // A comment that only mentions it is not the directive.
        assert_eq!(enable_site_imports("# Uncomment to import site\n").as_deref(), Some("# Uncomment to import site\nimport site\n"));
    }

    #[test]
    fn finds_the_pth_and_the_binary() {
        let d = tempfile::tempdir().unwrap();
        assert!(find_pth(d.path()).is_none());
        std::fs::write(d.path().join("python._pth"), "").unwrap();
        assert!(find_pth(d.path()).is_none(), "no version digits");
        std::fs::write(d.path().join("python314._pth"), "").unwrap();
        assert_eq!(find_pth(d.path()).unwrap().file_name().unwrap(), "python314._pth");
        let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::write(d.path().join("bin").join(exe("go")), "").unwrap();
        assert_eq!(find_binary("go", d.path()), Some(d.path().join("bin").join(exe("go"))));
        std::fs::write(d.path().join("bin").join(exe("rustc")), "").unwrap();
        assert_eq!(find_binary("rust", d.path()), Some(d.path().join("bin").join(exe("rustc"))));
        assert_eq!(find_binary("deno", d.path()), None);
        assert!(is_runtime("bun") && !is_runtime("nodejs") && !is_runtime("nginx"));
    }

    #[test]
    fn upstream_rust_components_merge_into_one_prefix() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let put = |p: &str, body: &str| {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        };
        put("components", "rustc\ncargo\nrust-std-x86_64-unknown-linux-gnu\nrust-docs\n");
        put("install.sh", "#!/bin/sh");
        put("rust-installer-version", "3");
        put("rustc/bin/rustc", "rustc");
        put("rustc/lib/librustc_driver.so", "x");
        put("rustc/manifest.in", "file:bin/rustc");
        put("cargo/bin/cargo", "cargo");
        put("rust-std-x86_64-unknown-linux-gnu/lib/rustlib/x86_64-unknown-linux-gnu/lib/libstd.rlib", "std");
        put("rust-docs/share/doc/rust/html/index.html", "docs");
        let merged = configure_rust(root).unwrap();
        assert_eq!(merged, vec!["rustc", "cargo", "rust-std-x86_64-unknown-linux-gnu"]);
        for f in ["bin/rustc", "bin/cargo", "lib/librustc_driver.so", "lib/rustlib/x86_64-unknown-linux-gnu/lib/libstd.rlib"] {
            assert!(root.join(f).is_file(), "{f}");
        }
        for gone in ["components", "install.sh", "rust-installer-version", "rustc", "cargo", "rust-docs", "manifest.in"] {
            assert!(!root.join(gone).exists(), "{gone}");
        }
        // A merged (mirror) install has no components list: nothing changes.
        assert!(configure_rust(root).unwrap().is_empty());
        assert!(root.join("bin/rustc").is_file());
    }

    #[test]
    fn a_macos_jdk_bundle_is_flattened_to_its_home() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let put = |p: &str| {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, p).unwrap();
        };
        put("Contents/Info.plist");
        put("Contents/MacOS/libjli.dylib");
        put("Contents/Home/bin/java");
        put("Contents/Home/lib/modules");
        put("Contents/Home/release");
        assert!(configure_java(root).unwrap());
        for f in ["bin/java", "lib/modules", "release"] {
            assert!(root.join(f).is_file(), "{f}");
        }
        assert!(!root.join("Contents").exists() && !root.join(".envkit-java-home").exists());
        assert_eq!(java_home(&root.join("bin").join("java")).as_deref(), Some(root));
        // Already flat (Windows/Linux zip, or a second run): nothing moves.
        assert!(!configure_java(root).unwrap());
        assert!(root.join("bin/java").is_file());
        let exe = if cfg!(windows) { "java.exe" } else { "java" };
        put(&format!("bin/{exe}"));
        assert_eq!(find_binary("java", root), Some(root.join("bin").join(exe)));
        assert!(is_runtime("java"));
    }

    #[test]
    fn a_component_name_never_leaves_the_install_folder() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        std::fs::create_dir_all(outside.join("bin")).unwrap();
        let root = d.path().join("rust");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("components"), "../outside\n..\n").unwrap();
        assert!(configure_rust(&root).unwrap().is_empty());
        assert!(outside.join("bin").is_dir(), "left alone");
    }

    /// The real catalog entries for this machine, downloaded (mirror first, checksum checked),
    /// set up and run in a temp data folder: no daemon, no PATH change. Opt-in, it downloads
    /// ~500 MB: `ENVKIT_LIVE_RUNTIMES=1 cargo test -p envkit-core --lib live_runtimes -- --ignored`
    /// (a comma list in the variable limits the ids, e.g. `python,deno`).
    #[test]
    #[ignore]
    fn live_runtimes_install_and_run() {
        let want = std::env::var("ENVKIT_LIVE_RUNTIMES").unwrap_or_default();
        let picked: Vec<&str> = IDS.iter().map(|(i, _)| *i).filter(|i| want == "1" || want.split(',').any(|w| w.trim() == *i)).collect();
        let d = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(d.path().join("data"));
        for id in picked {
            let Some(art) = crate::services::installer::find(id) else {
                eprintln!("{id}: no download for this machine (skipped)");
                continue;
            };
            let dir = crate::services::installer::install(&data, &art, &crate::services::installer::HttpFetch).unwrap_or_else(|e| panic!("{id}: {e}"));
            match id {
                "rust" => {
                    configure_rust(&dir).unwrap();
                }
                "python" => configure_python(&dir, &crate::services::installer::HttpFetch).unwrap(),
                _ => {}
            }
            let bin = find_binary(id, &dir).unwrap_or_else(|| panic!("{id}: no binary in {}", dir.display()));
            let line = crate::services::runtime_tools::probe(id, &bin.to_string_lossy()).unwrap_or_else(|e| panic!("{id}: {e}"));
            eprintln!("{id} {}: {line}", art.version);
            assert!(line.contains(&art.version), "{id}: {line}");
            if id == "python" {
                // pip imports, and a module next to a script is found (the #177 hook).
                let out = crate::base::process::std_command(&bin).args(["-m", "pip", "--version"]).output().unwrap();
                assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains(PIP_VERSION), "{}", String::from_utf8_lossy(&out.stderr));
                let proj = d.path().join("proj");
                std::fs::create_dir_all(&proj).unwrap();
                std::fs::write(proj.join("helper.py"), "X = 42\n").unwrap();
                std::fs::write(proj.join("main.py"), "import helper\nprint(helper.X)\n").unwrap();
                let out = crate::base::process::std_command(&bin).arg(proj.join("main.py")).output().unwrap();
                assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42", "{}", String::from_utf8_lossy(&out.stderr));
            }
        }
    }

    struct Files(std::collections::HashMap<String, Vec<u8>>);
    impl Fetch for Files {
        fn fetch(&self, url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
            let b = self.0.get(url).ok_or_else(|| format!("404 {url}"))?;
            out.write_all(b).map_err(|e| e.to_string())?;
            Ok(b.len() as u64)
        }
    }

    #[test]
    fn embeddable_python_gets_site_imports_the_hook_and_never_a_fake_pip() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::write(root.join("python314._pth"), "python314.zip\r\n.\r\n#import site\r\n").unwrap();
        // A wheel whose bytes don't match its sha256 is refused, and the error says pip is
        // missing. The test's own artifact: a gate's download cache may hold the real wheel by
        // its checksum, and a cache hit would never ask this fetch.
        let pip = Artifact { sha256: "0".repeat(63) + "1", mirror: "test://pip.whl".into(), urls: vec![], ..pip_artifact() };
        let bad = Files([(pip.mirror.clone(), b"not a wheel".to_vec())].into_iter().collect());
        let err = configure_python_with(root, &bad, &pip).unwrap_err();
        assert!(err.contains("pip could not be set up"), "{err}");
        assert_eq!(std::fs::read_to_string(root.join("python314._pth")).unwrap(), "python314.zip\r\n.\r\nimport site\r\n");
        assert_eq!(std::fs::read_to_string(root.join("Lib/site-packages").join(SCRIPT_DIR_PTH_FILE)).unwrap(), SCRIPT_DIR_PTH_CONTENT);
        assert!(!root.join(pip_wheel_name()).exists(), "no half-downloaded wheel left behind");
        // pip already there: nothing is downloaded.
        std::fs::create_dir_all(root.join("Lib/site-packages/pip")).unwrap();
        configure_python_with(root, &Files(Default::default()), &pip).unwrap();
        // A full Python (no ._pth) is not touched.
        let full = tempfile::tempdir().unwrap();
        configure_python_with(full.path(), &Files(Default::default()), &pip).unwrap();
        assert!(!full.path().join("Lib").exists());
    }

    fn zip_with(name: &str) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut w, b"bin").unwrap();
        w.finish().unwrap().into_inner()
    }

    fn sha(bytes: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn a_failed_setup_is_undone_and_the_previous_version_stays_active() {
        let d = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(d.path().join("data"));
        let exe = if cfg!(windows) { "deno.exe" } else { "deno" };
        let (one, two) = (zip_with(exe), zip_with(&format!("x/{exe}")));
        let art = |v: &str, bytes: &[u8]| Artifact { id: "deno".into(), version: v.into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into(), format: Format::Zip, sha256: sha(bytes), mirror: format!("test://deno-{v}.zip"), urls: vec![] };
        let fetch = Files([("test://deno-1.0.0.zip".to_string(), one.clone()), ("test://deno-2.0.0.zip".to_string(), two.clone())].into_iter().collect());
        let quiet = |_: &str, _: Option<f64>| {};
        install_files(&data, &art("1.0.0", &one), &fetch, &quiet, &|_| Ok(())).unwrap();
        assert_eq!(crate::services::installer::active_version(&data, "deno").as_deref(), Some("1.0.0"));
        let err = install_files(&data, &art("2.0.0", &two), &fetch, &quiet, &|_| Err("pip could not be set up".into())).unwrap_err();
        assert_eq!(err, "pip could not be set up");
        assert!(!crate::services::installer::install_dir(&data, "deno", "2.0.0").exists(), "the half-set-up folder is gone");
        assert_eq!(crate::services::installer::active_version(&data, "deno").as_deref(), Some("1.0.0"), "the old version is active again");
        assert!(crate::services::installer::install_dir(&data, "deno", "1.0.0").join(exe).is_file());
        // A first install that fails leaves nothing recorded.
        let fresh = crate::base::paths::DataDir::new(d.path().join("fresh"));
        install_files(&fresh, &art("2.0.0", &two), &fetch, &quiet, &|_| Err("no".into())).unwrap_err();
        assert_eq!(crate::services::installer::active_version(&fresh, "deno"), None);
        assert!(!crate::services::installer::install_dir(&fresh, "deno", "2.0.0").exists());
    }

    /// "Rust was not installed:
    /// ~/.local/share/envkit/services/rust/1.99.1/cargo/bin: No such file or directory (os error 2)".
    /// Two installs of the same version: the second one's setup ran on the folder the first one
    /// was still merging. Setups of one version now run one after the other.
    #[test]
    fn two_installs_of_one_version_never_set_it_up_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let d = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(d.path().join("data"));
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in [("rust-1.99.1/components", "rustc\ncargo\n"), ("rust-1.99.1/rustc/bin/rustc", "rustc"), ("rust-1.99.1/cargo/bin/cargo", "cargo")] {
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, body.as_bytes()).unwrap();
        }
        let bytes = w.finish().unwrap().into_inner();
        let art = Artifact { id: "rust".into(), version: "1.99.1".into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into(), format: Format::Zip, sha256: sha(&bytes), mirror: "test://rust-1.99.1.zip".into(), urls: vec![] };
        let fetch = Files([("test://rust-1.99.1.zip".to_string(), bytes)].into_iter().collect());
        let (running, overlapped) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let setup = |dir: &Path| -> Result<(), String> {
            if running.fetch_add(1, Ordering::SeqCst) > 0 {
                overlapped.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            let r = configure_rust(dir).map(|_| ());
            running.fetch_sub(1, Ordering::SeqCst);
            r
        };
        let quiet = |_: &str, _: Option<f64>| {};
        let results: Vec<_> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..2).map(|_| s.spawn(|| install_files(&data, &art, &fetch, &quiet, &setup))).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for r in &results {
            assert!(r.is_ok(), "{r:?}");
        }
        assert_eq!(overlapped.load(Ordering::SeqCst), 0, "the two setups ran at once");
        let dir = crate::services::installer::install_dir(&data, "rust", "1.99.1");
        for f in ["bin/rustc", "bin/cargo"] {
            assert!(dir.join(f).is_file(), "{f}");
        }
        assert!(!dir.join("cargo").exists() && !dir.join("components").exists());
    }

    #[test]
    fn pip_registration_is_bounded() {
        let start = std::time::Instant::now();
        let mut cmd = crate::base::process::std_command(if cfg!(windows) { "powershell.exe" } else { "sleep" });
        if cfg!(windows) {
            cmd.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]);
        } else {
            cmd.arg("30");
        }
        run_bounded(cmd, std::time::Duration::from_millis(500), &Files(Default::default()));
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "killed at the limit: {:?}", start.elapsed());
    }
}
