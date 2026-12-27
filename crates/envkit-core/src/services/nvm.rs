//! nvm-windows, read from disk (Electron's detectNvmOnDisk): installed when
//! nvm.exe is there (NVM_HOME, else the first PATH folder holding it); versions are the
//! `v<x.y.z>` folders with a node.exe under settings.txt `root:` (else NVM_HOME); the active
//! one is the NVM_SYMLINK junction's target (else settings.txt `path:`). nvm.exe itself is
//! never run: 1.1.12+ started without a console shows a modal "Terminal Only" dialog.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::NETWORK_HINT;

fn version_of(name: &str) -> Option<String> {
    let v = name.strip_prefix('v').unwrap_or(name);
    let parts: Vec<&str> = v.split('.').collect();
    (parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then(|| v.to_string())
}

fn numeric(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// listNvmWindowsVersions: the folders holding a node.exe, newest first.
pub fn list_versions(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else { return vec![] };
    let mut out: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let v = version_of(&e.file_name().to_string_lossy())?;
            e.path().join("node.exe").exists().then_some(v)
        })
        .collect();
    out.sort_by_key(|v| std::cmp::Reverse(numeric(v)));
    out.dedup();
    out
}

/// readNvmSettings: `root:` and `path:` from settings.txt, `%VAR%` expanded from `env`.
pub fn read_settings(home: &Path, env: &dyn Fn(&str) -> Option<String>) -> (Option<PathBuf>, Option<PathBuf>) {
    let Ok(text) = std::fs::read_to_string(home.join("settings.txt")) else { return (None, None) };
    let value = |key: &str| -> Option<PathBuf> {
        let line = text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(key).then(|| v.trim().to_string())
        })?;
        let out = expand_vars(&line, env);
        (!out.is_empty()).then(|| PathBuf::from(out))
    };
    (value("root"), value("path"))
}

/// `%VAR%` expanded from `env`; an unknown variable stays as written.
fn expand_vars(text: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let Some(len) = rest[start + 1..].find('%') else { break };
        let name = &rest[start + 1..start + 1 + len];
        out.push_str(&rest[..start]);
        match env(name) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

fn active_from_symlink(link: Option<&Path>) -> Option<String> {
    let target = std::fs::canonicalize(link?).ok()?;
    let name = target.file_name()?.to_string_lossy().into_owned();
    version_of(&name)
}

/// detectNvmOnDisk.
pub fn detect(home: Option<PathBuf>, symlink: Option<PathBuf>, path_env: Option<&std::ffi::OsStr>, env: &dyn Fn(&str) -> Option<String>) -> Value {
    let nvm_home = home.clone().filter(|h| h.join("nvm.exe").exists()).or_else(|| {
        std::env::split_paths(path_env.unwrap_or_default()).find(|d| !d.as_os_str().is_empty() && d.join("nvm.exe").exists())
    });
    let Some(nvm_home) = nvm_home else {
        return json!({ "installed": false, "version": null, "home": home, "symlink": symlink, "current": null, "installedVersions": [] });
    };
    let (root, path) = read_settings(&nvm_home, env);
    let root = root.filter(|r| r.exists()).unwrap_or_else(|| nvm_home.clone());
    let link = symlink.or(path);
    json!({
        "installed": true,
        "version": null,
        "home": nvm_home,
        "symlink": link,
        "root": root,
        "current": active_from_symlink(link.as_deref()),
        "installedVersions": list_versions(&root),
    })
}

fn env_var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

/// The value `name` in `reg query <key> /v <name>` output (`    NAME    REG_SZ    value`).
pub fn parse_reg_value(stdout: &str, name: &str) -> Option<String> {
    stdout.lines().filter(|l| l.starts_with(char::is_whitespace)).find_map(|l| {
        let mut cols = l.trim().splitn(3, "    ");
        let (n, kind) = (cols.next()?, cols.next()?.trim());
        (n.eq_ignore_ascii_case(name) && kind.starts_with("REG_")).then(|| cols.next().unwrap_or("").trim().to_string())
    })
}

/// The persisted User, then Machine, value of an environment variable (Windows), `%VAR%`
/// expanded. A program that installs nvm-windows writes NVM_HOME there, and this process's
/// own environment only gets it after a restart.
fn persisted_env_var(name: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    [r"HKCU\Environment", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment"].into_iter().find_map(|key| {
        let out = crate::base::process::std_command("reg.exe").args(["query", key, "/v", name]).output().ok().filter(|o| o.status.success())?;
        let v = expand_vars(&parse_reg_value(&String::from_utf8_lossy(&out.stdout), name)?, &env_var);
        (!v.is_empty()).then_some(v)
    })
}

type NvmEnv = (Option<PathBuf>, Option<PathBuf>);

/// The persisted NVM_HOME / NVM_SYMLINK, read once per process (Electron's nvmEnvCache);
/// `reset_persisted_env` forgets them after a self-install.
static PERSISTED_NVM_ENV: std::sync::Mutex<Option<NvmEnv>> = std::sync::Mutex::new(None);

fn persisted_nvm_env() -> NvmEnv {
    let mut cache = PERSISTED_NVM_ENV.lock().unwrap_or_else(|e| e.into_inner());
    cache.get_or_insert_with(|| (persisted_env_var("NVM_HOME").map(PathBuf::from), persisted_env_var("NVM_SYMLINK").map(PathBuf::from))).clone()
}

fn reset_persisted_env() {
    *PERSISTED_NVM_ENV.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// resolveNvmEnv: NVM_HOME / NVM_SYMLINK from the environment, else as persisted in the
/// registry (Windows); without NVM_HOME, the usual install folders that hold nvm.exe
/// (%LOCALAPPDATA%\nvm, where winget's 1.2.2 puts it, %APPDATA%\nvm, C:\nvm, %ProgramData%\nvm).
fn nvm_env() -> NvmEnv {
    let has_nvm = |p: &Path| p.join("nvm.exe").exists();
    let process_home = env_var("NVM_HOME").map(PathBuf::from);
    let process_ok = process_home.as_deref().is_some_and(has_nvm);
    let persisted = if process_ok { (None, None) } else { persisted_nvm_env() };
    let fallbacks = [
        env_var("LOCALAPPDATA").map(|a| PathBuf::from(a).join("nvm")),
        env_var("APPDATA").map(|a| PathBuf::from(a).join("nvm")),
        cfg!(windows).then(|| PathBuf::from(r"C:\nvm")),
        env_var("ProgramData").map(|p| PathBuf::from(p).join("nvm")),
    ];
    let home = select_home(process_home, persisted.0, fallbacks.into_iter().flatten(), has_nvm);
    let process_link = env_var("NVM_SYMLINK").map(PathBuf::from);
    // A stale process NVM_HOME comes with a stale NVM_SYMLINK: the saved one is the install's.
    (home, if process_ok { process_link.or(persisted.1) } else { persisted.1.or(process_link) })
}

/// Which NVM_HOME to use: the first of this process's own, the persisted (registry) one and the
/// fallback folders that holds nvm.exe; with none, this process's own as it is (shown as the
/// home that has no nvm.exe). A value without nvm.exe must not hide the others: a registry one
/// that is stale or that reg.exe's output mangled (a non-ASCII user folder), and this process's
/// own, which it got at start and keeps after nvm-windows is removed or reinstalled elsewhere
/// (1.1.x lived in %APPDATA%\nvm, 1.2.x in %LOCALAPPDATA%\nvm). Otherwise a fresh install reads
/// as missing: winget said "Successfully installed" and EnvKit answered
/// NVM_MISSING_AFTER_INSTALL.
fn select_home(process_home: Option<PathBuf>, persisted_home: Option<PathBuf>, fallbacks: impl IntoIterator<Item = PathBuf>, has_nvm: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    process_home
        .clone()
        .filter(|h| has_nvm(h))
        .or_else(|| persisted_home.filter(|h| has_nvm(h)))
        .or_else(|| fallbacks.into_iter().find(|c| has_nvm(c)))
        .or(process_home)
}

/// detectNvm.
pub fn status() -> Value {
    let (home, symlink) = nvm_env();
    detect(home, symlink, std::env::var_os("PATH").as_deref(), &env_var)
}

const NOT_FOUND: &str = "nvm is not installed or not on PATH.";

/// nvmRunContext: nvm.exe from NVM_HOME (else `nvm` on PATH) with NVM_HOME / NVM_SYMLINK set
/// and both first on PATH, so it works when this process's environment is stale.
fn command(args: &[&str]) -> tokio::process::Command {
    let (home, symlink) = nvm_env();
    let exe = home.as_ref().map(|h| h.join("nvm.exe")).filter(|e| e.exists()).unwrap_or_else(|| PathBuf::from("nvm"));
    let mut cmd = crate::base::process::command(exe);
    cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let mut extra: Vec<PathBuf> = vec![];
    if let Some(h) = &home {
        cmd.env("NVM_HOME", h);
        extra.push(h.clone());
    }
    if let Some(s) = &symlink {
        cmd.env("NVM_SYMLINK", s);
        extra.push(s.clone());
    }
    if !extra.is_empty() {
        extra.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        if let Ok(path) = std::env::join_paths(extra) {
            cmd.env("PATH", path);
        }
    }
    cmd
}

fn is_not_found(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}

/// runNvm: trimmed stdout, None when nvm can't be found. A failed run that printed anything
/// returns that output (nvm-windows exits non-zero on harmless quirks).
async fn run(args: &[&str], timeout_secs: u64) -> Result<Option<String>, String> {
    let child = match command(args).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) if is_not_found(&e) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), child.wait_with_output()).await {
        Err(_) => Err(format!("nvm {} timed out after {timeout_secs} s.", args.join(" "))),
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() || !stdout.is_empty() {
                Ok(Some(stdout))
            } else {
                Err(format!("nvm {} exited with code {}: {}", args.join(" "), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim()))
            }
        }
    }
}

fn bare(version: &str) -> String {
    let v = version.trim();
    v.strip_prefix(['v', 'V']).unwrap_or(v).to_string()
}

fn valid_install_spec(v: &str) -> bool {
    let numeric = !v.is_empty() && v.split('.').count() <= 3 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    numeric || v.eq_ignore_ascii_case("latest") || v.eq_ignore_ascii_case("lts")
}

/// nvmListAvailable: `nvm list available`'s table (`| CURRENT | LTS | OLD STABLE | OLD UNSTABLE |`);
/// a version in the LTS column is `lts: true`. Node 0.x (OLD STABLE / OLD UNSTABLE) is left out:
/// it ships without npm and nvm-windows fails on the separate npm download.
pub fn parse_available(out: &str) -> Value {
    let mut seen = std::collections::HashSet::new();
    let mut versions = vec![];
    for line in out.lines().filter(|l| l.contains('|')) {
        for (idx, cell) in line.split('|').map(str::trim).enumerate() {
            if version_of(cell).is_some_and(|v| v == cell) && !cell.starts_with("0.") && seen.insert(cell.to_string()) {
                versions.push(json!({ "version": cell, "lts": idx == 2 }));
            }
        }
    }
    Value::Array(versions)
}

pub async fn available() -> Result<Value, String> {
    Ok(run(&["list", "available"], 30).await?.map(|o| parse_available(&o)).unwrap_or_else(|| json!([])))
}

/// nvmInstall. With `on_line` (the app's progress), stdout and stderr stream line by line and
/// the combined output comes back; without it (the MCP tool), stdout after up to 300 s.
pub async fn install(version: &str, on_line: Option<&mut (dyn FnMut(String) + Send)>) -> Result<String, String> {
    let v = bare(version);
    if !valid_install_spec(&v) {
        return Err(format!("Invalid Node version: {version}"));
    }
    let Some(on_line) = on_line else {
        return run(&["install", &v], 300).await?.ok_or_else(|| NOT_FOUND.to_string());
    };
    use tokio::io::AsyncBufReadExt;
    on_line(format!("Installing Node {v}…"));
    let mut child = match command(&["install", &v]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) if is_not_found(&e) => return Err(NOT_FOUND.into()),
        Err(e) => return Err(e.to_string()),
    };
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else { return Err("nvm install: no output pipes".into()) };
    let (mut out, mut err) = (tokio::io::BufReader::new(stdout).lines(), tokio::io::BufReader::new(stderr).lines());
    let (mut buf, mut out_done, mut err_done) = (String::new(), false, false);
    while !(out_done && err_done) {
        let line = tokio::select! {
            l = out.next_line(), if !out_done => l.unwrap_or(None).or_else(|| { out_done = true; None }),
            l = err.next_line(), if !err_done => l.unwrap_or(None).or_else(|| { err_done = true; None }),
        };
        if let Some(line) = line {
            buf.push_str(&line);
            buf.push('\n');
            let t = line.trim();
            if !t.is_empty() {
                on_line(t.to_string());
            }
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let text = buf.trim().to_string();
    match status.code() {
        Some(0) => Ok(text),
        code if text.is_empty() => Err(format!("nvm install exited with code {}.", code.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into()))),
        _ => Err(explain_install_failure(&v, text)),
    }
}

/// nvm-windows' failure for Node 0.x, with a pointer to a version that installs (Electron's
/// explainNvmInstallFailure).
pub fn explain_install_failure(version: &str, output: String) -> String {
    if version.starts_with("0.") && output.to_ascii_lowercase().contains("error installing 0.") {
        return format!("{output}\n\nNode {version} is too old for nvm-windows: it ships without npm and nvm-windows fails to download npm for it. Install Node 4 or newer.");
    }
    output
}

/// nvmUse. nvm-windows rewrites the NVM_SYMLINK junction, which needs admin: when the switch
/// didn't take, it runs once more elevated (UAC) and returns the first run's output either way.
pub async fn use_version(version: &str) -> Result<String, String> {
    let v = bare(version);
    let out = run(&["use", &v], 60).await?.ok_or_else(|| NOT_FOUND.to_string())?;
    let (home, symlink) = nvm_env();
    if active_from_symlink(symlink.as_deref()).as_deref() != Some(v.as_str()) {
        let _ = run_elevated(&["use", &v], home.as_deref(), symlink.as_deref()).await;
    }
    Ok(out)
}

/// runNvmElevated: `Start-Process -Verb RunAs -Wait` (Windows only).
async fn run_elevated(args: &[&str], home: Option<&Path>, symlink: Option<&Path>) -> Result<(), String> {
    if !cfg!(windows) {
        return Ok(());
    }
    let q = |s: &str| s.replace('\'', "''");
    let exe = home.map(|h| h.join("nvm.exe")).filter(|e| e.exists()).unwrap_or_else(|| PathBuf::from("nvm"));
    let arg_list = args.iter().map(|a| format!("'{}'", q(a))).collect::<Vec<_>>().join(",");
    let prefix = home.map(|h| format!("$env:NVM_HOME='{}';", q(&h.to_string_lossy()))).unwrap_or_default()
        + &symlink.map(|s| format!("$env:NVM_SYMLINK='{}';", q(&s.to_string_lossy()))).unwrap_or_default();
    let script = format!("{prefix}Start-Process -FilePath '{}' -ArgumentList {arg_list} -Verb RunAs -Wait -WindowStyle Hidden", q(&exe.to_string_lossy()));
    let mut cmd = crate::base::process::command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output()).await {
        Ok(Ok(o)) if o.status.success() => Ok(()),
        Ok(Ok(o)) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("elevated nvm timed out".into()),
    }
}

/// nvmUninstall. Refuses the active version (nvm-windows would delete the folder the junction
/// points at), and reads the list again after: nvm-windows can exit 0 without removing it.
/// `holders` lists the processes (pid, image) running from a version folder; it is asked only
/// when the folder survived, to say what keeps it (`uninstall_failed_message`).
pub async fn uninstall<F, Fut>(version: &str, holders: F) -> Result<String, String>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = Vec<(u32, String)>>,
{
    let v = bare(version);
    if version_of(&v).as_deref() != Some(v.as_str()) || v.starts_with('v') {
        return Err(format!("Invalid Node version: {version}"));
    }
    let installed = |s: &Value| s["installedVersions"].as_array().is_some_and(|a| a.iter().any(|x| x == v.as_str()));
    let before = status();
    if before["installed"] != true {
        return Err(NOT_FOUND.into());
    }
    if !installed(&before) {
        return Err(format!("Node {v} is not installed."));
    }
    if before["current"] == v.as_str() {
        return Err(format!("Node {v} is the version in use. Switch to another version first, then uninstall it."));
    }
    let out = run(&["uninstall", &v], 120).await?.unwrap_or_default();
    let after = status();
    if installed(&after) {
        let root = after["root"].as_str().map(PathBuf::from);
        let dir = root.and_then(|r| [r.join(format!("v{v}")), r.join(&v)].into_iter().find(|d| d.is_dir()));
        let running = match dir {
            Some(d) => holders(d).await,
            None => vec![],
        };
        return Err(uninstall_failed_message(&v, &out, &running));
    }
    Ok(out)
}

/// The error for a version nvm-windows left on disk. nvm prints "Error removing node v… Manually
/// remove <folder>." when a file in it can't be deleted, which on Windows is almost always a
/// program still running from it (a dev server, an editor's terminal or language server):
/// Windows won't delete a running program's image. nvm's own output stays first.
pub fn uninstall_failed_message(v: &str, out: &str, running: &[(u32, String)]) -> String {
    let base = if out.trim().is_empty() { format!("nvm could not remove Node {v}.") } else { out.trim().to_string() };
    if running.is_empty() {
        return format!("{base}\nIf a terminal, editor or dev server is still running Node {v}, close it, then try again.");
    }
    let name = |p: &str| Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string());
    let shown: Vec<String> = running.iter().take(5).map(|(pid, path)| format!("{} (PID {pid})", name(path))).collect();
    let more = if running.len() > shown.len() { format!(" and {} more", running.len() - shown.len()) } else { String::new() };
    format!("{base}\nNode {v} is still running: {}{more}. Close what started it (a dev server, an editor or a terminal), then try again.", shown.join(", "))
}

/// installNvmWindows' first try: `winget <these>` (bundled on Windows 10 1809+/11; it handles the
/// UAC prompt and sets NVM_HOME / NVM_SYMLINK + PATH).
pub const WINGET_ARGS: [&str; 7] = ["install", "--id", "CoreyButler.NVMforWindows", "--exact", "--silent", "--accept-source-agreements", "--accept-package-agreements"];

/// The project's GitHub mirror of nvm-windows 1.2.2's `nvm-setup.exe` (the self-host policy:
/// the mirror is the primary source, upstream only the fallback).
pub const NVM_SETUP_MIRROR_URL: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services/nvm-setup-1.2.2.exe";

/// The official nvm-windows installer (Electron's installNvmFromGithub), the fallback.
/// Pinned to 1.2.2, the last release whose installer is `nvm-setup.exe`: from 2.0 the asset is
/// `nvm-<ver>-<arch>-setup.exe`, so `releases/latest/download/nvm-setup.exe` is a 404
/// (the error was GitHub's whole 404 page).
pub const NVM_SETUP_URL: &str = "https://github.com/coreybutler/nvm-windows/releases/download/1.2.2/nvm-setup.exe";

/// sha256 of nvm-windows 1.2.2's `nvm-setup.exe` (5612296 bytes, Authenticode-signed by
/// Author Software Inc.), the same file at both URLs.
pub const NVM_SETUP_SHA256: &str = "2d5ad523aa6182205da77c0eb8210638aaa8792f4e6a4bc12e1ac854c5455a68";

/// The mirror first, then upstream.
pub const NVM_SETUP_URLS: [&str; 2] = [NVM_SETUP_MIRROR_URL, NVM_SETUP_URL];

/// installNvmFromGithub's PowerShell: download nvm-setup.exe to `dest`, then run it elevated
/// (`-Verb RunAs`, the UAC prompt) and silent (Inno Setup's /SILENT), waiting for it to finish.
pub fn github_installer_script(dest: &Path) -> String {
    installer_script(&NVM_SETUP_URLS, NVM_SETUP_SHA256, dest)
}

/// The download tries each URL in turn (TLS 1.2, 120 s each) and keeps the first file whose
/// sha256 is `sha256`. When none works it prints one line (the last URL and its reason) and
/// exits 1, instead of Invoke-WebRequest's error record, which carries the whole response body.
/// Its text is UTF-8: .NET's reasons are in Windows' language, and in the console's own code page
/// `install_self` read them as garbage. When every URL failed on the connection itself (.NET's
/// status, not the translated text) the line ends with [`NETWORK_HINT`].
/// A file left by an earlier try is deleted first; when another program holds it (that try's setup
/// still open, an antivirus scan) for more than about 3 s, the script says so and stops.
fn installer_script(urls: &[&str], sha256: &str, dest: &Path) -> String {
    let d = dest.to_string_lossy().replace('\'', "''");
    let hint = NETWORK_HINT.replace('\'', "''");
    let list = urls.iter().map(|u| format!("'{}'", u.replace('\'', "''"))).collect::<Vec<_>>().join(",");
    [
        "$ErrorActionPreference='Stop';".to_string(),
        UTF8_OUTPUT.to_string(),
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12;".to_string(),
        format!("for ($i = 0; [IO.File]::Exists('{d}'); $i++) {{ try {{ [IO.File]::Delete('{d}') }} catch {{ if ($i -ge 6) {{ [Console]::Error.WriteLine('{SETUP_FILE_IN_USE}'); exit 1 }}; Start-Sleep -Milliseconds 500 }} }};"),
        "$ok = $false; $net = $true; $last = ''; $why = '';".to_string(),
        format!("foreach ($u in @({list})) {{ try {{ Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 -Uri $u -OutFile '{d}';"),
        // .NET, not Get-FileHash: that is a module function that doesn't autoload everywhere.
        format!("if ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes('{d}'))).Replace('-','') -ine '{sha256}') {{ throw 'the file is not the expected nvm-setup.exe (sha256 mismatch).' }}; $ok = $true; break }}"),
        format!("catch {{ $last = $u; $why = $_.Exception.Message; if (-not ({CONNECTION_FAILED})) {{ $net = $false }} }} }};"),
        format!("if (-not $ok) {{ try {{ [IO.File]::Delete('{d}') }} catch {{ }}; $hint = ''; if ($net) {{ $why = $why.TrimEnd('.', [char]0x3002); $hint = '{hint}' }}; [Console]::Error.WriteLine('Could not download the nvm-windows installer from ' + $last + ': ' + $why + $hint); exit 1 }};"),
        // A refused start prints one line, not PowerShell's error record (whose message line the
        // toast's tail cut off): UAC declined (ERROR_CANCELLED, 1223; Start-Process
        // keeps only its text, in the system's language) as UAC_DECLINED_MARK, anything else as its message.
        format!("try {{ $p = Start-Process -FilePath '{d}' -ArgumentList '/SILENT','/NORESTART','/SP-' -Verb RunAs -PassThru -Wait -ErrorAction Stop }} catch {{ $x = $_.Exception; $c = 0; for ($e = $x; $e; $e = $e.InnerException) {{ if ($e -is [ComponentModel.Win32Exception]) {{ $c = $e.NativeErrorCode }} }}; if ($c -eq 1223 -or $x.Message.Contains((New-Object ComponentModel.Win32Exception 1223).Message)) {{ [Console]::Error.WriteLine('{UAC_DECLINED_MARK}') }} else {{ [Console]::Error.WriteLine('The nvm-windows installer did not start: ' + $x.Message) }}; exit 1 }};"),
        INSTALLER_EXIT_CHECK.to_string(),
    ]
    .join(" ")
}

/// Without a console of its own PowerShell can refuse this; the text is then as it was.
const UTF8_OUTPUT: &str = "try { [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false } catch { };";

/// Whether the caught error is the connection's, not something the server answered (a 404 is
/// ProtocolError) or this computer's disk. A download cut in the middle is a plain IOException with
/// .NET's general code (0x80131620); one about the file has Windows' own (0x8007....).
const CONNECTION_FAILED: &str = "($_.Exception -is [Net.WebException] -and @('NameResolutionFailure','ProxyNameResolutionFailure','ConnectFailure','ConnectionClosed','KeepAliveFailure','ReceiveFailure','SendFailure','SecureChannelFailure','Timeout') -contains [string]$_.Exception.Status) -or ($_.Exception -is [IO.IOException] -and $_.Exception.HResult -eq -2146232800)";

/// What the script prints when the setup file from an earlier try can't be deleted. Printed inside
/// a single-quoted PowerShell string, so no apostrophes.
const SETUP_FILE_IN_USE: &str = "The nvm-windows setup file from an earlier try is still in use. Its setup window is probably still open: look for it on the taskbar or behind other windows and finish or close it, then click Install again. If there is no such window, restart Windows and try again.";

/// After nvm-setup.exe (Inno Setup) ends: a non-zero exit code is a setup that did not install,
/// so it is said as such instead of "setup finished, but EnvKit still can't find nvm.exe"
/// (no winget, the GitHub installer's exit code was never read).
/// Inno Setup: 2 = cancelled before installing, 5 = cancelled or aborted while installing.
const INSTALLER_EXIT_CHECK: &str = "if ($p -and $null -ne $p.ExitCode -and $p.ExitCode -ne 0) { $c = $p.ExitCode; if ($c -eq 2 -or $c -eq 5) { [Console]::Error.WriteLine('The nvm-windows installer was cancelled before it finished (exit code ' + $c + '). Click Install again and let the setup finish.') } else { [Console]::Error.WriteLine('The nvm-windows installer failed (exit code ' + $c + ').') }; exit 1 };";

/// What the installer script prints when Windows' administrator prompt was declined.
const UAC_DECLINED_MARK: &str = "ENVKIT_UAC_DECLINED";

/// The answer when the administrator prompt for nvm-windows' setup was declined (winget's run
/// and the installer's both ask). Only the user can say yes.
pub const NVM_UAC_DECLINED: &str = "nvm-windows needs administrator rights to install, and Windows' permission prompt was declined. Click Install again and choose Yes when Windows asks.";

/// The answer when nvm-setup.exe is still running after 10 minutes
/// (it was "The nvm-windows installer timed out."). /SILENT hides setup's pages, not its
/// questions: with a Node.js on PATH, nvm-windows 1.2.2 asks "Node v… is already installed. Do you
/// want NVM to control this version?" and waits. /SUPPRESSMSGBOXES would answer Yes, which moves
/// the user's Node.js folder into nvm's, so the user has to answer. Setup itself isn't stopped by
/// the timeout (it is elevated), and while it is open a second install can't replace its file.
fn installer_still_open(has_node: bool) -> String {
    let question = if has_node {
        "Node.js is already on this computer, so setup asks whether nvm should control it, and it waits for your answer."
    } else {
        "It may be waiting for an answer, or for Windows' permission prompt."
    };
    format!("The nvm-windows installer did not finish within 10 minutes. {question} Look for its window on the taskbar or behind other windows and finish it, then restart EnvKit. If you can't find it, restart Windows before you click Install again.")
}

/// installNvmWindows: winget first (it handles UAC and sets NVM_HOME / NVM_SYMLINK), else the
/// official installer from GitHub run elevated and silent. Windows only.
pub async fn install_self() -> Result<String, String> {
    let winget = || async {
        let mut cmd = crate::base::process::command("winget");
        cmd.args(WINGET_ARGS).stdin(std::process::Stdio::null()).kill_on_drop(true);
        match tokio::time::timeout(std::time::Duration::from_secs(600), cmd.output()).await {
            Ok(Ok(o)) => WingetRun::Exited { ok: o.status.success(), output: format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)) },
            Ok(Err(e)) if is_not_found(&e) => WingetRun::Missing,
            Ok(Err(e)) => WingetRun::Failed(e.to_string()),
            Err(_) => WingetRun::Failed("winget timed out after 600 s.".into()),
        }
    };
    let github = || async {
        let script = github_installer_script(&std::env::temp_dir().join("envkit-nvm-setup.exe"));
        let mut ps = crate::base::process::command("powershell");
        ps.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).stdin(std::process::Stdio::null()).kill_on_drop(true);
        match tokio::time::timeout(std::time::Duration::from_secs(600), ps.output()).await {
            Ok(Ok(o)) if o.status.success() => Ok(()),
            Ok(Ok(o)) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                Err(if err.is_empty() { format!("the installer exited with code {}.", o.status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into())) } else { err })
            }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err(installer_still_open(crate::base::user_path::which("node").is_some())),
        }
    };
    // A fresh read each time: the installer writes NVM_HOME to the registry, not to this process.
    let installed = || {
        reset_persisted_env();
        status()["installed"] == true
    };
    install_with(cfg!(windows), installed, winget, github).await.map_err(|e| match e.strip_prefix(NVM_MISSING_AFTER_INSTALL) {
        Some(rest) => format!("{NVM_MISSING_AFTER_INSTALL}\n{}{rest}", where_looked(env_var("NVM_HOME"), persisted_env_var("NVM_HOME"), &|p| p.join("nvm.exe").exists(), &|p| p.exists())),
        None => e,
    })
}

/// The NVM_HOME values EnvKit read and what each holds, for NVM_MISSING_AFTER_INSTALL. Setup can
/// end "successfully" with nvm.exe where this user can't see it: elevated with another
/// account's password, `{localappdata}` is that account's, and so is the saved NVM_HOME.
fn where_looked(process: Option<String>, saved: Option<String>, has_nvm: &dyn Fn(&Path) -> bool, exists: &dyn Fn(&Path) -> bool) -> String {
    let show = |v: Option<String>| match v {
        None => "not set".to_string(),
        Some(v) => {
            let p = Path::new(&v);
            let state = if has_nvm(p) { "has nvm.exe" } else if exists(p) { "no nvm.exe in it" } else { "folder not found" };
            format!("{v} ({state})")
        }
    };
    format!("NVM_HOME of EnvKit: {}. NVM_HOME saved for new programs: {}.", show(process), show(saved))
}

/// What one `winget install` run gave.
#[derive(Debug, Clone, PartialEq)]
pub enum WingetRun {
    /// No winget on this machine.
    Missing,
    /// winget ran: whether it exited 0, and its stdout + stderr.
    Exited { ok: bool, output: String },
    /// It could not be started or timed out.
    Failed(String),
}

/// The last `lines` lines of a tool's output, without winget's progress-bar and spinner rows,
/// so an error stays readable in a toast (Electron's outputTail).
pub fn output_tail(text: &str, lines: usize) -> String {
    let rows: Vec<&str> = text
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.chars().all(|c| matches!(c, ' ' | '-' | '\\' | '|' | '/' | '█' | '▒' | '░')))
        .collect();
    rows[rows.len().saturating_sub(lines)..].join("\n")
}

pub const NVM_MISSING_AFTER_INSTALL: &str = "nvm-windows setup finished, but EnvKit still can't find nvm.exe (not in NVM_HOME, %LOCALAPPDATA%\\nvm or %APPDATA%\\nvm). Restart EnvKit. If Node.js still says nvm-windows is missing, install it by hand from https://github.com/coreybutler/nvm-windows/releases/tag/1.2.2 (nvm-setup.exe) and reopen EnvKit.";

fn with_winget_said(first: String, said: &str) -> String {
    if said.is_empty() { first } else { format!("{first}\n\nwinget said:\n{said}") }
}

/// installNvmWindows (classic): winget first; when winget is missing OR fails, the
/// GitHub installer. Success only when nvm.exe is found afterwards (`installed`, a fresh look):
/// a failed winget run used to be returned as the result, so the button said done while the
/// page still said nvm-windows is missing, and the GitHub fallback never ran.
pub async fn install_with<W, WF, G, GF>(windows: bool, installed: impl Fn() -> bool, winget: W, github: G) -> Result<String, String>
where
    W: FnOnce() -> WF,
    WF: std::future::Future<Output = WingetRun>,
    G: FnOnce() -> GF,
    GF: std::future::Future<Output = Result<(), String>>,
{
    if !windows {
        return Err("Automatic nvm install is only supported on Windows.".into());
    }
    // Already there? Don't start a redundant (elevated) install.
    if installed() {
        return Ok("nvm-windows is already installed.".into());
    }
    let (winget_ok, said) = match winget().await {
        WingetRun::Exited { ok: true, output } => (true, output_tail(&output, 8)),
        run => {
            let said = match run {
                WingetRun::Exited { output, .. } => output_tail(&output, 8),
                WingetRun::Failed(e) => output_tail(&e, 8),
                WingetRun::Missing => String::new(),
            };
            if let Err(e) = github().await {
                if e.contains(UAC_DECLINED_MARK) {
                    return Err(NVM_UAC_DECLINED.to_string());
                }
                let reason = output_tail(&e, 4);
                let reason = if reason.is_empty() { "the installer failed without a message.".to_string() } else { reason };
                return Err(with_winget_said(format!("Couldn't install nvm-windows: {reason}"), &said));
            }
            (false, said)
        }
    };
    // Trust the disk, not the installer's exit code.
    if installed() {
        return Ok(if winget_ok && !said.is_empty() { said } else { "nvm-windows installed.".into() });
    }
    Err(with_winget_said(NVM_MISSING_AFTER_INSTALL.to_string(), &said))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Node 0.12.10 was offered from the OLD STABLE column and failed.
    const NODE_0_12_FAILURE: &str = "Downloading node.js version 0.12.10 (64-bit)... \nComplete\nDownloading npm...\nCreating ~\\AppData\\Local\\Temp\\nvm-install-2979949118\\temp\n\nDownloading npm version 2.14.9... Complete\nInstalling npm v2.14.9...\nerror installing 0.12.10: open ~\\AppData\\Local\\Temp\\nvm-npm-314191839\\npm-v2.14.9.zip: The system cannot find the file specified.";

    #[test]
    fn available_drops_node_0x() {
        let table = "|   CURRENT    |     LTS      |  OLD STABLE  | OLD UNSTABLE |\r\n|--------------|--------------|--------------|--------------|\r\n|    25.2.1    |   24.11.1    |   0.12.18    |   0.11.16    |\r\n|    25.2.0    |   22.21.1    |   0.12.10    |   0.11.15    |";
        assert_eq!(
            parse_available(table),
            json!([
                { "version": "25.2.1", "lts": false },
                { "version": "24.11.1", "lts": true },
                { "version": "25.2.0", "lts": false },
                { "version": "22.21.1", "lts": true },
            ])
        );
    }

    #[test]
    fn install_failure_on_node_0x_gets_a_hint() {
        let msg = explain_install_failure("0.12.10", NODE_0_12_FAILURE.to_string());
        assert!(msg.starts_with(NODE_0_12_FAILURE));
        assert!(msg.ends_with("Install Node 4 or newer."));
        assert_eq!(explain_install_failure("20.10.0", "error installing 20.10.0: network".into()), "error installing 20.10.0: network");
    }

    /// The commands the self-install would run, as Electron's nvm.ts builds them (never run here:
    /// the nvm-windows installer once deleted C:\Program Files\nodejs on a test machine).
    #[test]
    fn self_install_commands_match_electron() {
        // installNvmWindows' execFileAsync('winget', [...]).
        assert_eq!(WINGET_ARGS.join(" "), "install --id CoreyButler.NVMforWindows --exact --silent --accept-source-agreements --accept-package-agreements");
        // installNvmFromGithub's script, joined with spaces as Electron's [...].join(' ').
        let dest = Path::new(r"C:\Users\O'Neil\AppData\Local\Temp\envkit-nvm-setup.exe");
        assert_eq!(
            github_installer_script(dest),
            [
                "$ErrorActionPreference='Stop';",
                UTF8_OUTPUT,
                "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12;",
                &format!(r"for ($i = 0; [IO.File]::Exists('C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe'); $i++) {{ try {{ [IO.File]::Delete('C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe') }} catch {{ if ($i -ge 6) {{ [Console]::Error.WriteLine('{SETUP_FILE_IN_USE}'); exit 1 }}; Start-Sleep -Milliseconds 500 }} }};"),
                "$ok = $false; $net = $true; $last = ''; $why = '';",
                r"foreach ($u in @('https://github.com/Env-Kit/envkit-releases/releases/download/services/nvm-setup-1.2.2.exe','https://github.com/coreybutler/nvm-windows/releases/download/1.2.2/nvm-setup.exe')) { try { Invoke-WebRequest -UseBasicParsing -TimeoutSec 120 -Uri $u -OutFile 'C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe';",
                r"if ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes('C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe'))).Replace('-','') -ine '2d5ad523aa6182205da77c0eb8210638aaa8792f4e6a4bc12e1ac854c5455a68') { throw 'the file is not the expected nvm-setup.exe (sha256 mismatch).' }; $ok = $true; break }",
                &format!("catch {{ $last = $u; $why = $_.Exception.Message; if (-not ({CONNECTION_FAILED})) {{ $net = $false }} }} }};"),
                &format!(r"if (-not $ok) {{ try {{ [IO.File]::Delete('C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe') }} catch {{ }}; $hint = ''; if ($net) {{ $why = $why.TrimEnd('.', [char]0x3002); $hint = '{NETWORK_HINT}' }}; [Console]::Error.WriteLine('Could not download the nvm-windows installer from ' + $last + ': ' + $why + $hint); exit 1 }};"),
                r"try { $p = Start-Process -FilePath 'C:\Users\O''Neil\AppData\Local\Temp\envkit-nvm-setup.exe' -ArgumentList '/SILENT','/NORESTART','/SP-' -Verb RunAs -PassThru -Wait -ErrorAction Stop } catch { $x = $_.Exception; $c = 0; for ($e = $x; $e; $e = $e.InnerException) { if ($e -is [ComponentModel.Win32Exception]) { $c = $e.NativeErrorCode } }; if ($c -eq 1223 -or $x.Message.Contains((New-Object ComponentModel.Win32Exception 1223).Message)) { [Console]::Error.WriteLine('ENVKIT_UAC_DECLINED') } else { [Console]::Error.WriteLine('The nvm-windows installer did not start: ' + $x.Message) }; exit 1 };",
                INSTALLER_EXIT_CHECK,
            ]
            .join(" ")
        );
    }

    /// Self-host policy: the project's GitHub mirror first, upstream only as the fallback.
    #[test]
    fn the_mirror_is_tried_before_upstream() {
        assert_eq!(NVM_SETUP_URLS, [NVM_SETUP_MIRROR_URL, NVM_SETUP_URL]);
        assert!(NVM_SETUP_MIRROR_URL.starts_with("https://github.com/Env-Kit/envkit-releases/releases/download/services/"), "{NVM_SETUP_MIRROR_URL}");
        assert_eq!(NVM_SETUP_SHA256.len(), 64);
    }

    /// Runs the download part of the script with `urls` (the installer never runs: every case
    /// here fails before Start-Process). Returns the exit code and stderr.
    #[cfg(windows)]
    fn run_failing_download(urls: &[&str], dest: &Path) -> (Option<i32>, String) {
        let script = installer_script(urls, NVM_SETUP_SHA256, dest);
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// "Error occurred in handler for
    /// 'envkit:node:nvmInstallSelf': Error: Invoke-WebRequest : ... <GitHub's 404 page> ...".
    /// nvm-windows 2.0 renamed its installer asset, so the `latest` alias no longer has an
    /// `nvm-setup.exe`. The URL names a release that does.
    #[test]
    fn the_installer_url_names_a_release_that_has_nvm_setup_exe() {
        assert!(!NVM_SETUP_URL.contains("/releases/latest/"), "{NVM_SETUP_URL}");
        assert!(NVM_SETUP_URL.starts_with("https://github.com/coreybutler/nvm-windows/releases/download/1."), "{NVM_SETUP_URL}");
        assert!(NVM_SETUP_URL.ends_with("/nvm-setup.exe"), "{NVM_SETUP_URL}");
    }

    /// A failed download ("The request was aborted: The connection was closed
    /// unexpectedly.") tries the next URL; when all fail it prints one line with the last URL and
    /// exits before the installer runs.
    #[cfg(windows)]
    #[test]
    fn a_failed_download_prints_one_line_and_stops() {
        let dest = std::env::temp_dir().join("envkit-nvm-setup-test-never-written.exe");
        // Addresses nothing listens on: each download fails at once.
        let (code, err) = run_failing_download(&["http://127.0.0.1:9/mirror/nvm-setup.exe", "http://127.0.0.1:9/upstream/nvm-setup.exe"], &dest);
        assert_eq!(code, Some(1), "{err}");
        let lines: Vec<&str> = err.trim().lines().collect();
        assert_eq!(lines.len(), 1, "{err}");
        assert!(lines[0].starts_with("Could not download the nvm-windows installer from http://127.0.0.1:9/upstream/nvm-setup.exe: "), "{err}");
        assert!(!err.contains("FullyQualifiedErrorId"), "{err}");
        assert!(lines[0].ends_with(NETWORK_HINT) && !lines[0].contains(".."), "{err}");
        assert!(!dest.exists());
    }

    /// Answers one request with `reply`, then closes the connection. `reset`: with the request left
    /// unread, which makes Windows reset the connection instead of ending it.
    #[cfg(windows)]
    fn serve(reply: &'static [u8], reset: bool) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf[..if reset { 1 } else { 4096 }]);
            let _ = s.write_all(reply);
            if reset {
                // The answer's first bytes arrive before the reset does.
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        (port, server)
    }

    /// The network advice is for a connection that failed at every URL: a download cut in the
    /// middle counts, a 404 or a wrong file at one of them doesn't.
    #[cfg(windows)]
    #[test]
    fn only_a_connection_that_failed_everywhere_gets_the_network_advice() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("envkit-nvm-setup.exe");
        let dead = "http://127.0.0.1:9/nvm-setup.exe";
        let ask = |reply: &'static [u8], reset: bool| {
            let (port, server) = serve(reply, reset);
            let (code, err) = run_failing_download(&[&format!("http://127.0.0.1:{port}/nvm-setup.exe"), dead], &dest);
            server.join().unwrap();
            assert_eq!(code, Some(1), "{err}");
            err
        };
        let cut = ask(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 5612296\r\nConnection: close\r\n\r\nMZ", true);
        assert!(cut.trim_end().ends_with(NETWORK_HINT), "{cut}");
        let gone = ask(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", false);
        assert!(!gone.contains(NETWORK_HINT), "{gone}");
        let wrong = ask(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello", false);
        assert!(!wrong.contains(NETWORK_HINT), "{wrong}");
    }

    /// .NET's reasons come in Windows' language; the script's stderr was in the console's code page
    /// and showed as replacement characters.
    #[cfg(windows)]
    #[test]
    fn the_scripts_errors_are_utf8() {
        let script = format!("[Console]::OutputEncoding = [Text.Encoding]::GetEncoding(936); {UTF8_OUTPUT} [Console]::Error.WriteLine([string][char]0x65E0 + [char]0x6CD5)");
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).output().unwrap();
        assert_eq!(String::from_utf8(out.stderr).unwrap().trim(), "无法");
    }

    /// No connection to GitHub at all, with winget's failure under it: the user's network, so it is
    /// shown and not reported. The same line without the advice (a 404, a wrong file) still is.
    #[tokio::test]
    async fn no_connection_to_any_source_is_not_reported() {
        let line = "Could not download the nvm-windows installer from https://github.com/coreybutler/nvm-windows/releases/download/1.2.2/nvm-setup.exe: 无法连接到远程服务器";
        let winget = WingetRun::Exited { ok: false, output: "Downloading https://github.com/coreybutler/nvm-windows/releases/download/1.2.2/nvm-setup.exe\nAn unexpected error occurred while executing the command:\nInternetOpenUrl() failed.\n0x80072efd : unknown error".into() };
        let shown = |e: String| format!("Error occurred in handler for 'envkit:node:nvmInstallSelf': Error: {e}");
        let (r, _) = run_install(winget.clone(), Err(format!("{line}{NETWORK_HINT}\r\n")), false).await;
        let e = r.unwrap_err();
        assert!(e.contains(NETWORK_HINT) && e.ends_with("0x80072efd : unknown error"), "{e}");
        assert!(crate::app::error_report::is_benign(&shown(e)));
        for other in [line.to_string(), format!("Could not download the nvm-windows installer from {NVM_SETUP_URL}: the file is not the expected nvm-setup.exe (sha256 mismatch).")] {
            let (r, _) = run_install(winget.clone(), Err(other), false).await;
            assert!(!crate::app::error_report::is_benign(&shown(r.unwrap_err())));
        }
    }

    /// The setup file was held by another program, and the
    /// error was PowerShell's record for the delete that failed, which names neither the file's
    /// state nor what to do. (Windows gives this IOException when a handle is open on the file.)
    #[cfg(windows)]
    #[test]
    fn a_setup_file_in_use_says_so_instead_of_an_error_record() {
        use std::os::windows::fs::OpenOptionsExt;
        const REPORTED: &str = "Error occurred in handler for 'envkit:node:nvmInstallSelf': Error: Couldn't install nvm-windows: + ... up.exe')) { [IO.File]::Delete('~\\AppData\\Local\\Temp\\envki ...\n+                 ~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~\n+ CategoryInfo          : NotSpecified: (:) [], ParentContainsErrorRecordException\n+ FullyQualifiedErrorId : IOException";
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("envkit-nvm-setup.exe");
        std::fs::write(&dest, b"an earlier try").unwrap();
        // FILE_SHARE_READ only: no one else may write or delete it.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&dest).unwrap();
        let (code, err) = run_failing_download(&["http://127.0.0.1:9/nvm-setup.exe"], &dest);
        assert_eq!(code, Some(1), "{err}");
        assert_eq!(err.trim(), SETUP_FILE_IN_USE);
        for noise in ["CategoryInfo", "FullyQualifiedErrorId"] {
            assert!(REPORTED.contains(noise) && !err.contains(noise), "{err}");
        }
        // Released: the old file goes and the download is tried.
        drop(held);
        let (code, err) = run_failing_download(&["http://127.0.0.1:9/nvm-setup.exe"], &dest);
        assert_eq!(code, Some(1), "{err}");
        assert!(err.starts_with("Could not download the nvm-windows installer from "), "{err}");
        assert!(!dest.exists());
        assert!(!SETUP_FILE_IN_USE.contains('\''));
    }

    /// The real mirror, download part only (the Start-Process step is cut off, the installer
    /// never runs). Network: run by hand with `--ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn downloads_the_real_mirror_and_checks_its_sha256() {
        let run = |sha: &str, dest: &Path| {
            let script = installer_script(&[NVM_SETUP_MIRROR_URL], sha, dest);
            let script = &script[..script.find("Start-Process").unwrap()];
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).output().unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
        };
        let dest = std::env::temp_dir().join("envkit-nvm-setup-test-real-mirror.exe");
        let (code, err) = run(NVM_SETUP_SHA256, &dest);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 5_612_296);
        let (code, err) = run(&"0".repeat(64), &dest);
        assert_eq!(code, Some(1), "{err}");
        assert_eq!(err.trim(), format!("Could not download the nvm-windows installer from {NVM_SETUP_MIRROR_URL}: the file is not the expected nvm-setup.exe (sha256 mismatch)."));
        assert!(!dest.exists());
    }

    /// A file that isn't nvm-setup.exe 1.2.2 (a proxy's error page, a swapped asset) is never run:
    /// it is deleted and the error says why.
    #[cfg(windows)]
    #[test]
    fn a_download_with_the_wrong_sha256_is_not_run() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
            }
        });
        let dest = std::env::temp_dir().join(format!("envkit-nvm-setup-test-wrong-hash-{port}.exe"));
        let (a, b) = (format!("http://127.0.0.1:{port}/a/nvm-setup.exe"), format!("http://127.0.0.1:{port}/b/nvm-setup.exe"));
        let (code, err) = run_failing_download(&[&a, &b], &dest);
        server.join().unwrap();
        assert_eq!(code, Some(1), "{err}");
        assert_eq!(err.trim(), format!("Could not download the nvm-windows installer from {b}: the file is not the expected nvm-setup.exe (sha256 mismatch)."));
        assert!(!dest.exists());
    }

    /// Runs INSTALLER_EXIT_CHECK after a process that exits with `code` (cmd.exe, not the
    /// installer). Returns the exit code and stderr.
    #[cfg(windows)]
    fn run_exit_check(code: i32) -> (Option<i32>, String) {
        let script = format!("$ErrorActionPreference='Stop'; $p = Start-Process -FilePath 'cmd.exe' -ArgumentList '/c','exit {code}' -WindowStyle Hidden -PassThru -Wait; {INSTALLER_EXIT_CHECK}");
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).trim().to_string())
    }

    /// A real message (no winget): "Error occurred in handler for
    /// 'envkit:node:nvmInstallSelf': Error: nvm-windows setup finished, but EnvKit still can't find
    /// nvm.exe (not in NVM_HOME, %LOCALAPPDATA%\nvm or %APPDATA%\nvm). Restart EnvKit. If Node.js
    /// still says nvm-windows is missing, install it by hand from
    /// https://github.com/coreybutler/nvm-windows/releases/tag/1.2.2 (nvm-setup.exe) and reopen
    /// EnvKit.\nNVM_HOME of EnvKit: ~\AppData\Local\nvm (folder not found). NVM_HOME saved for new
    /// programs: ~\AppData\Local\nvm (folder not found)." The installer's exit code was never read,
    /// so a setup that stopped was reported as finished. Now it says how setup ended.
    #[cfg(windows)]
    #[test]
    fn an_installer_that_exits_non_zero_is_not_reported_as_finished() {
        let (code, err) = run_exit_check(5);
        assert_eq!(code, Some(1), "{err}");
        assert_eq!(err, "The nvm-windows installer was cancelled before it finished (exit code 5). Click Install again and let the setup finish.");
        let (code, err) = run_exit_check(2);
        assert_eq!(code, Some(1), "{err}");
        assert!(err.starts_with("The nvm-windows installer was cancelled before it finished (exit code 2)."), "{err}");
        let (code, err) = run_exit_check(4);
        assert_eq!(code, Some(1), "{err}");
        assert_eq!(err, "The nvm-windows installer failed (exit code 4).");
        let (code, err) = run_exit_check(0);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(err, "");
    }

    /// The same report through install_with: winget missing, the GitHub installer's failure is the
    /// answer, not NVM_MISSING_AFTER_INSTALL.
    #[tokio::test]
    async fn a_failed_github_installer_is_the_answer_not_missing_after_install() {
        let r = install_with(
            true,
            || false,
            || async { WingetRun::Missing },
            || async { Err("The nvm-windows installer was cancelled before it finished (exit code 5). Click Install again and let the setup finish.".to_string()) },
        )
        .await;
        assert_eq!(r, Err("Couldn't install nvm-windows: The nvm-windows installer was cancelled before it finished (exit code 5). Click Install again and let the setup finish.".into()));
    }

    /// nvm-windows could not delete the folder.
    #[test]
    fn a_version_nvm_could_not_remove_names_what_still_runs_from_it() {
        let out = "Uninstalling node v22.22.0...Error removing node v22.22.0\nManually remove ~\\AppData\\Local\\nvm\\v22.22.0.";
        // The process's image, with the separators of the OS the test runs on.
        let node = ["nvm", "v22.22.0", "node.exe"].iter().collect::<PathBuf>().to_string_lossy().into_owned();
        assert_eq!(
            uninstall_failed_message("22.22.0", out, &[(4242, node)]),
            format!("{out}\nNode 22.22.0 is still running: node.exe (PID 4242). Close what started it (a dev server, an editor or a terminal), then try again.")
        );
        assert_eq!(
            uninstall_failed_message("22.22.0", out, &[]),
            format!("{out}\nIf a terminal, editor or dev server is still running Node 22.22.0, close it, then try again.")
        );
        let many: Vec<(u32, String)> = (1..=7).map(|p| (p, format!("/nvm/v22.22.0/node{p}"))).collect();
        assert_eq!(
            uninstall_failed_message("22.22.0", " ", &many),
            "nvm could not remove Node 22.22.0.\nNode 22.22.0 is still running: node1 (PID 1), node2 (PID 2), node3 (PID 3), node4 (PID 4), node5 (PID 5) and 2 more. Close what started it (a dev server, an editor or a terminal), then try again."
        );
    }

    #[test]
    fn reads_versions_root_and_the_active_link_from_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let none = |_: &str| None;
        let (home, store) = (tmp.path().join("nvm"), tmp.path().join("store"));
        assert_eq!(detect(Some(home.clone()), None, None, &none)["installed"], false);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("nvm.exe"), "").unwrap();
        for (dir, node) in [("v20.11.0", true), ("18.20.4", true), ("v22.1.0", false), ("v9.10.0", true), ("notes", true)] {
            std::fs::create_dir_all(store.join(dir)).unwrap();
            if node {
                std::fs::write(store.join(dir).join("node.exe"), "").unwrap();
            }
        }
        // Without settings.txt the versions live in NVM_HOME (none there).
        let s = detect(Some(home.clone()), None, None, &none);
        assert_eq!((s["installed"].clone(), s["installedVersions"].clone(), s["current"].clone()), (json!(true), json!([]), Value::Null), "{s}");
        std::fs::write(home.join("settings.txt"), "root: %STORE%\r\narch: 64\r\npath: C:\\nvm4w\\nodejs\r\n").unwrap();
        let env = |k: &str| (k == "STORE").then(|| store.to_string_lossy().into_owned());
        let s = detect(Some(home.clone()), None, None, &env);
        assert_eq!(s["installedVersions"], json!(["20.11.0", "18.20.4", "9.10.0"]), "{s}");
        assert_eq!((s["root"].clone(), s["symlink"].clone()), (json!(store), json!(r"C:\nvm4w\nodejs")), "{s}");
        // NVM_HOME without nvm.exe: the PATH folder that has it.
        let path = std::env::join_paths([tmp.path().join("nope"), home.clone()]).unwrap();
        assert_eq!(detect(Some(store.clone()), None, Some(&path), &env)["home"], json!(home));
        #[cfg(unix)]
        {
            let link = tmp.path().join("nodejs");
            std::os::unix::fs::symlink(store.join("v20.11.0"), &link).unwrap();
            assert_eq!(detect(Some(home.clone()), Some(link), None, &env)["current"], "20.11.0");
        }
    }

    /// The self-install with fake steps: `installed` turns true only once a step "installed" it.
    /// Returns the result and the steps that ran, in order.
    async fn run_install(winget: WingetRun, github: Result<(), String>, leaves_nvm: bool) -> (Result<String, String>, Vec<&'static str>) {
        let calls = std::sync::Mutex::new(vec![]);
        let done = std::sync::atomic::AtomicBool::new(false);
        let winget_ok = matches!(winget, WingetRun::Exited { ok: true, .. });
        let github_ok = github.is_ok();
        let r = install_with(
            true,
            || {
                calls.lock().unwrap().push("detect");
                done.load(std::sync::atomic::Ordering::SeqCst)
            },
            || async {
                calls.lock().unwrap().push("winget");
                if winget_ok && leaves_nvm {
                    done.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                winget
            },
            || async {
                calls.lock().unwrap().push("github");
                if github_ok && leaves_nvm {
                    done.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                github
            },
        )
        .await;
        let calls = calls.into_inner().unwrap();
        (r, calls)
    }

    // "Cant
    // install Node.js". Install nvm-windows spun ~40 s, then the page still said nvm-windows was
    // missing, with no error: a failed winget run was returned as the install's result. The new
    // app's install_self did the same.
    #[tokio::test]
    async fn a_failed_winget_run_is_not_a_success_it_falls_back_to_github() {
        let failed = WingetRun::Exited { ok: false, output: "No package found matching input criteria.\r\n".into() };
        let (r, calls) = run_install(failed, Ok(()), true).await;
        assert_eq!(r, Ok("nvm-windows installed.".into()));
        assert_eq!(calls, ["detect", "winget", "github", "detect"]);
    }

    #[tokio::test]
    async fn success_only_when_nvm_exe_is_found_after_winget() {
        let ok = WingetRun::Exited { ok: true, output: "Found NVM for Windows [CoreyButler.NVMforWindows]\r\n  -\r\n  \\\r\n  |\r  /\r  ██████████████▒▒▒▒  \r\nSuccessfully installed\r\n".into() };
        let (r, calls) = run_install(ok.clone(), Ok(()), true).await;
        assert_eq!(r, Ok("Found NVM for Windows [CoreyButler.NVMforWindows]\nSuccessfully installed".into()));
        assert_eq!(calls, ["detect", "winget", "detect"]);
        // winget exits 0 without leaving nvm.exe: an error that says so, with winget's words.
        let (r, _) = run_install(ok, Ok(()), false).await;
        let err = r.unwrap_err();
        assert!(err.starts_with(NVM_MISSING_AFTER_INSTALL), "{err}");
        assert!(err.ends_with("winget said:\nFound NVM for Windows [CoreyButler.NVMforWindows]\nSuccessfully installed"), "{err}");
    }

    #[tokio::test]
    async fn winget_missing_or_unstartable_goes_to_github() {
        let (r, calls) = run_install(WingetRun::Missing, Ok(()), true).await;
        assert_eq!((r, calls), (Ok("nvm-windows installed.".into()), vec!["detect", "winget", "github", "detect"]));
        let (r, calls) = run_install(WingetRun::Failed("winget timed out after 600 s.".into()), Ok(()), true).await;
        assert_eq!((r, calls), (Ok("nvm-windows installed.".into()), vec!["detect", "winget", "github", "detect"]));
    }

    #[tokio::test]
    async fn both_installers_failing_give_both_reasons() {
        let failed = WingetRun::Exited { ok: false, output: "No package found matching input criteria.".into() };
        let (r, _) = run_install(failed, Err("Could not download the nvm-windows installer from x: The remote name could not be resolved: 'github.com'".into()), true).await;
        assert_eq!(
            r,
            Err("Couldn't install nvm-windows: Could not download the nvm-windows installer from x: The remote name could not be resolved: 'github.com'\n\nwinget said:\nNo package found matching input criteria.".into())
        );
        let (r, _) = run_install(WingetRun::Missing, Err(String::new()), true).await;
        assert_eq!(r, Err("Couldn't install nvm-windows: the installer failed without a message.".into()));
    }

    /// Winget's run and the installer's were both declined at the
    /// administrator prompt, and the toast showed PowerShell's error record cut to its last
    /// lines. Now it says what happened, and the report filter knows the answer.
    #[tokio::test]
    async fn a_declined_administrator_prompt_says_so() {
        let winget = WingetRun::Exited { ok: false, output: "El instalador solicitará que se ejecute como administrador. Espere una indicación.\nHa cancelado la instalación.\nError del instalador con el código de salida: 2".into() };
        let (r, _) = run_install(winget, Err(format!("{UAC_DECLINED_MARK}\r\n")), false).await;
        assert_eq!(r, Err(NVM_UAC_DECLINED.to_string()));
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:node:nvmInstallSelf': Error: {NVM_UAC_DECLINED}")));
        // Another refusal keeps its one readable line, and stays reported.
        let (r, _) = run_install(WingetRun::Missing, Err("The nvm-windows installer did not start: Access is denied".into()), false).await;
        assert_eq!(r, Err("Couldn't install nvm-windows: The nvm-windows installer did not start: Access is denied".into()));
        assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:node:nvmInstallSelf': Error: {}", r.unwrap_err())));
    }

    /// It was "Error occurred in handler for
    /// 'envkit:node:nvmInstallSelf': Error: Couldn't install nvm-windows: The nvm-windows installer
    /// timed out." It names what setup waits for, and stays reported.
    #[tokio::test]
    async fn an_installer_left_open_says_what_it_waits_for() {
        const REPORTED: &str = "Couldn't install nvm-windows: The nvm-windows installer timed out.";
        for has_node in [true, false] {
            let (r, _) = run_install(WingetRun::Missing, Err(installer_still_open(has_node)), false).await;
            let e = r.unwrap_err();
            assert_ne!(e, REPORTED);
            assert!(e.starts_with("Couldn't install nvm-windows: The nvm-windows installer did not finish within 10 minutes."), "{e}");
            assert!(e.contains("Look for its window"), "{e}");
            assert_eq!(e.contains("whether nvm should control it"), has_node, "{e}");
            assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:node:nvmInstallSelf': Error: {e}")));
        }
        // The question is the user's to answer: never suppressed.
        assert!(!github_installer_script(Path::new("nvm-setup.exe")).contains("SUPPRESSMSGBOXES"));
    }

    #[tokio::test]
    async fn already_installed_and_off_windows_run_nothing() {
        let r = install_with(true, || true, || async { unreachable!("winget") }, || async { unreachable!("github") }).await;
        assert_eq!(r, Ok("nvm-windows is already installed.".into()));
        let r = install_with(false, || false, || async { unreachable!("winget") }, || async { unreachable!("github") }).await;
        assert_eq!(r, Err("Automatic nvm install is only supported on Windows.".into()));
    }

    /// `reg query HKCU\Environment /v NVM_HOME` as winget's nvm-windows 1.2.2 leaves it.
    #[test]
    fn reads_nvm_home_from_reg_query() {
        let out = ["", r"HKEY_CURRENT_USER\Environment", r"    NVM_HOME    REG_SZ    C:\Users\u\AppData\Local\nvm", "", ""].join("\r\n");
        let out = out.as_str();
        assert_eq!(parse_reg_value(out, "NVM_HOME").as_deref(), Some(r"C:\Users\u\AppData\Local\nvm"));
        assert_eq!(parse_reg_value(out, "NVM_SYMLINK"), None);
        let out = ["", r"HKEY_CURRENT_USER\Environment", r"    nvm_symlink    REG_EXPAND_SZ    %SystemDrive%\nvm4w\nodejs", ""].join("\r\n");
        let v = parse_reg_value(&out, "NVM_SYMLINK").unwrap();
        assert_eq!(expand_vars(&v, &|k| (k == "SystemDrive").then(|| "C:".to_string())), r"C:\nvm4w\nodejs");
        assert_eq!(parse_reg_value("ERROR: The system was unable to find the specified registry key or value.\r\n", "NVM_HOME"), None);
    }

    /// Review of #175: a registry NVM_HOME that reg.exe's output mangled (a non-ASCII user folder,
    /// C:\Users\Тест\...) or one that points to a deleted folder must not hide the fallbacks, or
    /// a good install in %LOCALAPPDATA%\nvm is reported as NVM_MISSING_AFTER_INSTALL.
    #[test]
    fn a_registry_nvm_home_without_nvm_exe_falls_through_to_the_fallbacks() {
        let local = PathBuf::from(r"C:\Users\Тест\AppData\Local\nvm");
        let has = |p: &Path| p == local.as_path();
        let mangled = Some(PathBuf::from(r"C:\Users\���\AppData\Local\nvm"));
        let fallbacks = || vec![local.clone(), PathBuf::from(r"C:\nvm")];
        assert_eq!(select_home(None, mangled, fallbacks(), has), Some(local.clone()));
        assert_eq!(select_home(None, Some(PathBuf::from(r"D:\deleted\nvm")), fallbacks(), has), Some(local.clone()));
        // A registry home that holds nvm.exe wins over the fallbacks.
        let reg = PathBuf::from(r"D:\tools\nvm");
        assert_eq!(select_home(None, Some(reg.clone()), fallbacks(), |p: &Path| p == reg.as_path() || p == local.as_path()), Some(reg.clone()));
        // This process's own NVM_HOME wins when it holds nvm.exe.
        let own = PathBuf::from(r"E:\nvm");
        assert_eq!(select_home(Some(own.clone()), Some(reg.clone()), fallbacks(), |p: &Path| p == own.as_path() || p == reg.as_path()), Some(own.clone()));
        // One without nvm.exe (got at start, nvm-windows reinstalled elsewhere since) does not
        // hide the registry's or the fallbacks'.
        let stale = Some(PathBuf::from(r"C:\Users\u\AppData\Roaming\nvm"));
        assert_eq!(select_home(stale.clone(), Some(reg.clone()), fallbacks(), |p: &Path| p == reg.as_path()), Some(reg));
        assert_eq!(select_home(stale.clone(), None, fallbacks(), has), Some(local.clone()));
        // Nowhere else either: this process's own, as it is.
        assert_eq!(select_home(stale.clone(), None, fallbacks(), |_: &Path| false), stale);
        // Nothing anywhere: none.
        assert_eq!(select_home(None, None, fallbacks(), |_: &Path| false), None);
    }

    /// NVM_MISSING_AFTER_INSTALL says which NVM_HOME values EnvKit read and what is there, so the
    /// next report shows whether setup put nvm.exe somewhere this user can't see.
    #[test]
    fn a_missing_nvm_after_setup_names_where_envkit_looked() {
        let admin = r"C:\Users\admin\AppData\Local\nvm".to_string();
        let old = r"C:\Users\u\AppData\Roaming\nvm".to_string();
        let s = where_looked(Some(old.clone()), Some(admin.clone()), &|_| false, &|p| p == Path::new(&old));
        assert_eq!(s, format!("NVM_HOME of EnvKit: {old} (no nvm.exe in it). NVM_HOME saved for new programs: {admin} (folder not found)."));
        assert_eq!(where_looked(None, None, &|_| false, &|_| false), "NVM_HOME of EnvKit: not set. NVM_HOME saved for new programs: not set.");
    }
}
