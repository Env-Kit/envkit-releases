//! Site terminals (Electron's site-terminal.ts): a launcher script per site action under
//! `<data>/launchers` that cds into the project, puts the site's Node / PHP / Composer first on
//! PATH, pins the site PHP's ini, runs a command and stays open at an interactive shell; then the
//! OS terminal opens it. `ENVKIT_TERMINAL_OPENER` names another program to hand the launcher to.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::base::paths::DataDir;
use crate::base::process::{batch_file, batch_text};

/// Launcher keys written per site: `<prefix>-<site name>`.
const SITE_PREFIXES: &[&str] = &["dev", "term", "tinker", "script"];

pub fn sanitize(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).take(60).collect();
    if s.is_empty() {
        "site".into()
    } else {
        s
    }
}

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("launchers")
}

/// The PHP a site terminal pins: its bin folder, the binary and its ini folder (PHPRC).
pub struct PhpPin {
    pub bin_dir: PathBuf,
    pub exe: PathBuf,
    pub phprc: Option<PathBuf>,
}

/// sitePhpPathDirs: Node first, then the site PHP (ahead of the default `php`), Composer (its
/// launcher runs `php` from PATH, so it follows the site version), then EnvKit's shims.
pub fn path_dirs(node: Option<PathBuf>, php: Option<&PhpPin>, composer: Option<PathBuf>, shims: Option<PathBuf>) -> Vec<PathBuf> {
    node.into_iter().chain(php.map(|p| p.bin_dir.clone())).chain(composer).chain(shims).collect()
}

/// siteTerminalExports: ENVKIT_SITE_PATH, and the PHP pin only when its bin folder is on the
/// PATH dirs (another `php` never loads this version's ini).
pub fn exports(path_dirs: &[PathBuf], php: Option<&PhpPin>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if !path_dirs.is_empty() {
        if let Ok(joined) = std::env::join_paths(path_dirs) {
            env.insert("ENVKIT_SITE_PATH".into(), joined.to_string_lossy().into_owned());
        }
    }
    if let Some(p) = php.filter(|p| path_dirs.contains(&p.bin_dir)) {
        let rc = p.phprc.as_ref().map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
        env.insert("ENVKIT_SITE_PHP".into(), p.exe.to_string_lossy().into_owned());
        env.insert("ENVKIT_SITE_PHPRC".into(), rc.clone());
        env.insert("PHPRC".into(), rc);
        env.insert("PHP_INI_SCAN_DIR".into(), String::new());
    }
    env
}

/// siteTerminalBanner: `EnvKit: x.test - PHP 8.4.1, Node 22.1.0`; an unmet `.nvmrc` pin says so.
pub fn banner(hostname: &str, php: Option<&str>, node: Option<&str>, unmet_pin: Option<&str>) -> String {
    banner_with(hostname, php.map(|p| format!("PHP {p}")).as_deref(), node, unmet_pin)
}

/// [`banner`] with the site's language already named (`PHP 8.4.1`, `Rust 1.99.1`).
pub fn banner_with(hostname: &str, runtime: Option<&str>, node: Option<&str>, unmet_pin: Option<&str>) -> String {
    let node = node.map(|n| n.trim_start_matches(['v', 'V']).to_string());
    let node_part = match (unmet_pin.map(str::trim).filter(|p| !p.is_empty()), node) {
        (Some(want), Some(n)) => format!("Node {n} (the project asks for {want}, which is not installed)"),
        (Some(want), None) => format!("Node {want} from the project is not installed"),
        (None, Some(n)) => format!("Node {n}"),
        (None, None) => String::new(),
    };
    let parts: Vec<String> = [runtime.unwrap_or_default().to_string(), node_part].into_iter().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        format!("EnvKit: {hostname}")
    } else {
        format!("EnvKit: {hostname} - {}", parts.join(", "))
    }
}

/// POSIX single quotes: `$`, backticks, `"` and spaces stay literal.
pub fn sh_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

/// echoCommand: one literal line in the launcher's shell (cmd: `^`-escaped, `%` doubled).
pub fn echo_command(text: &str, win: bool) -> String {
    if !win {
        return format!("echo {}", sh_quote(text));
    }
    format!("echo {}", cmd_literal(text))
}

/// `text` as cmd shows it outside quotes, in a batch file.
fn cmd_literal(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '^' | '&' | '|' | '<' | '>' | '(' | ')' => {
                out.push('^');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out
}

/// `value` inside `set "NAME=…"` in a batch file. A `"` in it ends the quotes for cmd, so what
/// follows is escaped with `^` until the next one: `&`, `|` or `>` there would run as a command.
fn batch_value(value: &str) -> String {
    let mut quoted = true;
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '"' => quoted = !quoted,
            '^' | '&' | '|' | '<' | '>' | '(' | ')' if !quoted => out.push('^'),
            '%' => out.push('%'),
            _ => {}
        }
        out.push(c);
    }
    out
}

/// renderSiteShellRc: source the user's rc, then put the site PATH and PHP first again; never
/// pair the site ini with another php.
pub fn shell_rc(user_rc: &str) -> String {
    [
        format!("[ -f \"{user_rc}\" ] && . \"{user_rc}\""),
        "if [ -n \"${ENVKIT_SITE_PATH:-}\" ]; then export PATH=\"$ENVKIT_SITE_PATH:$PATH\"; fi".into(),
        "if [ -n \"${ENVKIT_SITE_PHPRC:-}\" ]; then export PHPRC=\"$ENVKIT_SITE_PHPRC\"; export PHP_INI_SCAN_DIR=\"\"; fi".into(),
        "if [ -n \"${ENVKIT_SITE_PHP:-}\" ] && [ \"$(command -v php)\" != \"$ENVKIT_SITE_PHP\" ]; then".into(),
        "  unset PHPRC PHP_INI_SCAN_DIR".into(),
        "  echo \"EnvKit: php is $(command -v php), not the site PHP $ENVKIT_SITE_PHP - PHPRC cleared.\"".into(),
        "fi".into(),
        String::new(),
    ]
    .join("\n")
}

/// buildUnixCommandLauncherScript: exports, PATH, cd, the command, then an interactive shell
/// whose rc keeps the site pin.
pub fn unix_script(cwd: &Path, path_dirs: &[PathBuf], command: &str, env: &BTreeMap<String, String>, zdot: Option<&Path>) -> String {
    let prepend = path_dirs.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(":");
    let mut lines = vec!["#!/bin/sh".to_string()];
    lines.extend(env.iter().map(|(k, v)| format!("export {k}={}", sh_quote(v))));
    if !prepend.is_empty() {
        lines.push(format!("export PATH={}:\"$PATH\"", sh_quote(&prepend)));
    }
    lines.push(format!("cd {}", sh_quote(&cwd.to_string_lossy())));
    lines.push(command.to_string());
    lines.push("echo".into());
    match zdot {
        Some(z) => {
            let z = z.to_string_lossy().replace('\\', "/");
            lines.extend([
                "_shell=\"${SHELL:-/bin/zsh}\"".to_string(),
                "case \"$(basename \"$_shell\")\" in".into(),
                format!("  bash) exec \"$_shell\" --rcfile {} -i ;;", sh_quote(&format!("{z}/.bashrc"))),
                format!("  *) export ZDOTDIR={}; exec \"$_shell\" -i ;;", sh_quote(&z)),
                "esac".into(),
            ]);
        }
        None => lines.push("exec \"${SHELL:-/bin/zsh}\" -i".into()),
    }
    lines.join("\n") + "\n"
}

/// The cmd lines that check the first php.exe on PATH is the site's; on a mismatch PHPRC goes.
fn windows_php_check(expected: &str, n: u8) -> Vec<String> {
    let expected = batch_text(expected);
    let label = format!("envkit_php_ok_{n}");
    vec![
        "set \"ENVKIT_PHP_FOUND=\"".into(),
        "for %%I in (php.exe) do set \"ENVKIT_PHP_FOUND=%%~$PATH:I\"".into(),
        format!("if /i \"%ENVKIT_PHP_FOUND%\"==\"{expected}\" goto {label}"),
        "set \"PHPRC=\"".into(),
        "set \"ENVKIT_SITE_PHPRC=\"".into(),
        "echo EnvKit: php is \"%ENVKIT_PHP_FOUND%\", not the site PHP - PHPRC cleared.".into(),
        format!(":{label}"),
    ]
}

/// buildCommandLauncherScript: the `.bat` the terminal opens with `cmd /k` (which keeps it open,
/// so the script never starts another cmd). PATH dirs are deduplicated case-insensitively; an
/// over-long PATH makes cmd's next child fail. Cmder's init is `call`ed in, then the pin re-set.
pub fn windows_script(cwd: &Path, path_dirs: &[PathBuf], command: &str, title: &str, cmder_init: Option<&Path>, env: &BTreeMap<String, String>) -> String {
    let prepend = batch_text(&launcher_prepend(path_dirs));
    let php = env.get("ENVKIT_SITE_PHP");
    let pin = |n: u8| {
        let mut l = vec![format!("cd /d \"{}\"", batch_text(&cwd.to_string_lossy()))];
        if !prepend.is_empty() {
            l.push(format!("set \"PATH={prepend};%PATH%\""));
        }
        l.extend(env.iter().map(|(k, v)| format!("set \"{k}={}\"", batch_value(v))));
        if let Some(exe) = php {
            l.extend(windows_php_check(exe, n));
        }
        l
    };
    let mut lines = vec!["@echo off".to_string(), format!("title {}", cmd_literal(&title.replace(['\u{2013}', '\u{2014}'], "-")))];
    lines.extend(pin(1));
    lines.push(command.to_string());
    lines.push("echo.".into());
    if let Some(init) = cmder_init.filter(|i| i.exists()) {
        lines.push(format!("call \"{}\"", batch_text(&init.to_string_lossy())));
        lines.extend(pin(2));
    }
    batch_file(lines.join("\r\n"))
}

/// Electron's cmderInitForTerminal: only an explicit `enhanced_terminal = false` in config.toml's
/// `[general]` turns Cmder/Clink off for EnvKit's terminals (unset, or an unreadable file: on).
pub fn enhanced_terminal_off(config_toml: &str) -> bool {
    toml::from_str::<toml::Value>(config_toml).ok().and_then(|v| v.get("general")?.get("enhanced_terminal")?.as_bool()) == Some(false)
}

/// A launcher is for this user only from its first byte: the site's own variables in it can be secrets.
fn write_private(file: &Path, script: &str) -> std::io::Result<()> {
    crate::base::atomic::write_atomic_secret(file, script.as_bytes(), 0o700)
}

/// Writes the launcher for `key` and returns its path (`.bat` on Windows, `.command` with its
/// `.zdot` rc folder elsewhere).
/// On Windows, Cmder's `vendor/init.bat` (Clink) is loaded when Cmder (EnvKit's, or the one linked on Tools → Terminal) is installed and
/// Tools → Terminal's switch (`general.enhanced_terminal`) is not off.
pub fn write_launcher(data: &DataDir, key: &str, cwd: &Path, path_dirs: &[PathBuf], command: &str, title: &str, env: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let cmder_init = crate::services::cmder::init_bat(data);
    let dir = dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let slug = sanitize(key);
    if cfg!(windows) {
        let file = dir.join(format!("{slug}.bat"));
        let enhanced = !enhanced_terminal_off(&std::fs::read_to_string(data.config_file()).unwrap_or_default());
        write_private(&file, &windows_script(cwd, path_dirs, command, title, enhanced.then_some(cmder_init.as_path()), env)).map_err(|e| format!("{}: {e}", file.display()))?;
        return Ok(file);
    }
    let zdot = dir.join(format!("{slug}.zdot"));
    std::fs::create_dir_all(&zdot).map_err(|e| format!("{}: {e}", zdot.display()))?;
    std::fs::write(zdot.join(".zshrc"), shell_rc("$HOME/.zshrc")).map_err(|e| e.to_string())?;
    std::fs::write(zdot.join(".bashrc"), shell_rc("$HOME/.bashrc")).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{slug}.command"));
    write_private(&file, &unix_script(cwd, path_dirs, command, env, Some(&zdot))).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(file)
}

/// The folder of the `php` a site's scheduled jobs run (macOS and Linux, cron::php_first).
pub fn cron_dir(data: &DataDir, site: &str) -> PathBuf {
    dir(data).join(sanitize(&format!("cron-{site}")))
}

/// A folder with nothing but this build's `envkit`, for the front of a job's PATH (written when it
/// isn't right). The program's own folder can't be there: in an install `envkit` is the window in
/// it (EnvKit.exe; the disk answers to both names), and an `envkit` further on may be an older app's.
pub fn cli_dir(data: &DataDir) -> Option<PathBuf> {
    use crate::app::migration as m;
    let (cli, dir) = (m::this_cli()?, dir(data).join("envkit-cli"));
    let (file, text) = if cfg!(windows) { ("envkit.cmd", m::render_windows_launcher(&cli)) } else { ("envkit", m::render_unix_launcher(&cli)) };
    if std::fs::read_to_string(dir.join("bin").join(file)).ok().as_deref() != Some(&text) {
        if let Err(e) = m::write_launcher(&dir, &cli) {
            tracing::warn!("the `envkit` command for scheduled jobs: {e}");
            return None;
        }
    }
    Some(dir.join("bin"))
}

/// removeSiteLaunchers: the launchers a site's terminal actions and jobs wrote (#170). Best effort.
pub fn remove_site_launchers(data: &DataDir, site: &str) {
    let _ = std::fs::remove_dir_all(cron_dir(data, site));
    let dir = dir(data);
    for prefix in SITE_PREFIXES {
        let slug = sanitize(&format!("{prefix}-{site}"));
        for entry in [format!("{slug}.bat"), format!("{slug}.command"), format!("{slug}.zdot")] {
            let p = dir.join(entry);
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
}

/// composer.json's `dev` script as the commands Composer would run, for Run dev on Windows:
/// `Composer\Config::disableProcessTimeout` (only matters inside Composer) is dropped, `@php` /
/// `@composer` become `php` / `composer`, `@putenv K=V` becomes `set "K=V"`, a shell command stays
/// as it is. None when anything else is in it (another PHP callback, an `@script` reference) or a
/// command has `%`, `!` or a line break, which a batch file reads differently from Composer's
/// `cmd /V:ON /C`: Run dev then keeps `composer run dev`.
///
/// Why: on some Windows PCs (seen with Laravel 11) `composer run dev` stops at
/// once with Symfony's "Unable to launch a new process" (PHP's proc_open failed to start the
/// script's command) while the same `npm run dev` from EnvKit works. Running the script's own
/// commands in the terminal takes PHP out of the start.
pub fn composer_dev_commands(composer_json: &serde_json::Value) -> Option<Vec<String>> {
    let script = composer_json.get("scripts")?.get("dev")?;
    let entries: Vec<&str> = match script {
        serde_json::Value::String(s) => vec![s.as_str()],
        serde_json::Value::Array(a) => a.iter().map(serde_json::Value::as_str).collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let mut out = Vec::new();
    for e in entries.iter().map(|e| e.trim()) {
        if e.is_empty() || e.trim_start_matches('\\').eq_ignore_ascii_case("Composer\\Config::disableProcessTimeout") {
            continue;
        }
        if e.contains(['%', '!', '\n', '\r']) {
            return None;
        }
        if let Some(rest) = e.strip_prefix("@putenv ") {
            let (k, v) = rest.trim().split_once('=')?;
            if k.is_empty() || k.contains(['"', ' ']) || v.contains('"') {
                return None;
            }
            out.push(format!("set \"{k}={v}\""));
        } else if let Some(rest) = e.strip_prefix("@php ") {
            out.push(format!("php {rest}"));
        } else if let Some(rest) = e.strip_prefix("@composer ") {
            out.push(format!("composer {rest}"));
        } else if e.starts_with('@') || is_php_callable(e) {
            return None;
        } else {
            out.push(e.to_string());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `Vendor\Class::method` (or a plain class name): a Composer PHP callback, not a shell command.
fn is_php_callable(e: &str) -> bool {
    !e.contains(char::is_whitespace) && (e.contains("::") || e.contains('\\')) && e.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '\\' | ':' | '_'))
}

/// The batch lines for [`composer_dev_commands`]: each command shown the way Composer shows it
/// (`> cmd`) and run with `call` (npx, npm and composer are .cmd/.bat files, and a batch file that
/// runs another without `call` never comes back to the next line); a failing one stops the
/// rest, as in Composer.
pub fn windows_dev_lines(commands: &[String]) -> String {
    let mut lines = Vec::new();
    for c in commands {
        if c.starts_with("set \"") {
            lines.push(c.clone());
        } else {
            lines.push(echo_command(&format!("> {c}"), true));
            lines.push(format!("call {c}"));
        }
        lines.push("if errorlevel 1 goto envkit_dev_end".into());
    }
    lines.push(":envkit_dev_end".into());
    lines.join("\r\n")
}

/// Composer's bin folder for a project (`config.bin-dir`, default `vendor/bin`), which Composer
/// puts first on PATH while it runs a script.
pub fn composer_bin_dir(root: &Path, composer_json: &serde_json::Value) -> PathBuf {
    let rel = composer_json.get("config").and_then(|c| c.get("bin-dir")).and_then(serde_json::Value::as_str).unwrap_or("vendor/bin");
    let p = Path::new(rel);
    if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

/// defaultDevScript: the site's own script (a pasted `npm run dev` gives its name), else
/// package.json's dev, else start, else dev.
pub fn dev_script(configured: Option<&str>, root: &Path) -> String {
    if let Some(c) = configured.map(str::trim).filter(|c| !c.is_empty()) {
        if !c.contains(char::is_whitespace) {
            return c.to_string();
        }
        let words: Vec<&str> = c.split_whitespace().collect();
        if matches!(words[0].to_ascii_lowercase().as_str(), "npm" | "npx" | "yarn" | "pnpm") {
            let name = if words.get(1) == Some(&"run") { words.get(2) } else { words.get(1) };
            if let Some(n) = name.filter(|n| !n.is_empty() && n.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '.' | '_' | '-'))) {
                return n.to_string();
            }
        }
    }
    let read = crate::sites::site_scripts::read_package_scripts(root);
    if read.scripts.iter().any(|(n, _)| n == "dev") {
        "dev".into()
    } else if read.scripts.iter().any(|(n, _)| n == "start") {
        "start".into()
    } else {
        "dev".into()
    }
}

fn on_path(program: &str) -> bool {
    crate::base::user_path::dirs().iter().any(|d| d.join(program).is_file() || d.join(format!("{program}.exe")).is_file())
}

/// The command that opens `launcher` in a terminal window: `ENVKIT_TERMINAL_OPENER <launcher>`;
/// macOS `open` (Terminal.app or the user's default for .command); Linux the first terminal
/// emulator found. Not for Windows, where [`open`] tries each of [`windows_launches`].
pub fn opener(launcher: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let l = launcher.to_string_lossy().into_owned();
    if let Some(custom) = std::env::var_os("ENVKIT_TERMINAL_OPENER").filter(|v| !v.is_empty()) {
        return Ok((PathBuf::from(custom), vec![l]));
    }
    if cfg!(target_os = "macos") {
        return Ok(("open".into(), vec![l]));
    }
    let candidates: &[(&str, &[&str])] = &[
        ("x-terminal-emulator", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("konsole", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("kitty", &[]),
        ("alacritty", &["-e"]),
        ("foot", &[]),
        ("xterm", &["-e"]),
    ];
    for (prog, pre) in candidates {
        if on_path(prog) {
            let mut args: Vec<String> = pre.iter().map(|s| s.to_string()).collect();
            args.push(l);
            return Ok((PathBuf::from(prog), args));
        }
    }
    Err("No terminal app was found. Install one (GNOME Terminal, Konsole, xterm…) or set ENVKIT_TERMINAL_OPENER.".into())
}

/// A macOS terminal app Site -> Terminal can open: id (`general.terminal_app`), the name `open -a`
/// takes and the app bundle's folder name.
pub const MAC_TERMINALS: &[(&str, &str)] = &[
    ("terminal", "Terminal"),
    ("iterm2", "iTerm"),
        ("ghostty", "Ghostty"),
    ("wezterm", "WezTerm"),
    ("alacritty", "Alacritty"),
    ("kitty", "kitty"),
];

/// `general.terminal_app` from config.toml text (macOS: the terminal app, None = Terminal.app;
/// Windows: [`WIN_CMDER`] or None = Windows Terminal).
pub fn terminal_app_setting(config_toml: &str) -> Option<String> {
    toml::from_str::<toml::Value>(config_toml).ok()?.get("general")?.get("terminal_app")?.as_str().map(str::to_string).filter(|v| !v.is_empty())
}

/// The installed ones of [`MAC_TERMINALS`] as (id, name); Terminal.app is always there.
/// `exists` answers for a path, so tests need no Mac.
pub fn mac_terminals_installed(home: Option<&Path>, exists: impl Fn(&Path) -> bool) -> Vec<(&'static str, &'static str)> {
    MAC_TERMINALS
        .iter()
        .filter(|(id, name)| {
            *id == "terminal"
                || exists(&PathBuf::from(format!("/Applications/{name}.app")))
                || home.is_some_and(|h| exists(&PathBuf::from(format!("{}/Applications/{name}.app", h.to_string_lossy().trim_end_matches('/')))))
        })
        .copied()
        .collect()
}

/// The `open` argv that runs `launcher` in the chosen app, with the site folder as its cwd
/// (the launcher cds and sets PATH/env itself, so the app's own shell never matters). An
/// unknown id, and Terminal.app use `open [-a] launcher`.
pub fn mac_open_args(id: &str, launcher: &Path, cwd: &Path) -> Vec<String> {
    let (l, c) = (launcher.to_string_lossy().into_owned(), cwd.to_string_lossy().into_owned());
    let name = MAC_TERMINALS.iter().find(|(i, _)| *i == id).map(|(_, n)| n.to_string());
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match (id, name) {
        ("iterm2", Some(n)) | ("terminal", Some(n)) => vec!["-a".into(), n, l],
        ("ghostty", Some(n)) => [s(&["-na"]), vec![n], s(&["--args"]), vec![format!("--working-directory={c}"), "-e".into(), l]].concat(),
        ("wezterm", Some(n)) => [s(&["-na"]), vec![n], s(&["--args", "start", "--cwd"]), vec![c, "--".into(), l]].concat(),
        ("alacritty", Some(n)) => [s(&["-na"]), vec![n], s(&["--args", "--working-directory"]), vec![c, "-e".into(), l]].concat(),
        ("kitty", Some(n)) => [s(&["-na"]), vec![n], s(&["--args", "--directory"]), vec![c, l]].concat(),
        _ => vec![l],
    }
}

/// The macOS opener: the chosen app when installed, else (never set, or the app vanished) plain
/// `open launcher`, which is Terminal.app or the user's default for .command.
pub fn mac_opener(chosen: Option<&str>, launcher: &Path, cwd: &Path, installed: &[(&str, &str)]) -> (PathBuf, Vec<String>) {
    let id = chosen.filter(|c| installed.iter().any(|(i, _)| i == c)).unwrap_or("");
    ("open".into(), mac_open_args(id, launcher, cwd))
}

#[cfg(windows)]
fn comspec() -> PathBuf {
    std::env::var_os("ComSpec")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("cmd.exe")))
        .unwrap_or_else(|| "cmd.exe".into())
}

/// Windows Terminal's `wt.exe`: an App Execution Alias (a zero-byte reparse point in
/// `%LOCALAPPDATA%\Microsoft\WindowsApps`), so it is looked for with `symlink_metadata` (`is_file`
/// follows the reparse point and can fail on it).
#[cfg(windows)]
fn find_wt() -> Option<PathBuf> {
    let mut dirs = crate::base::user_path::dirs();
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(local).join("Microsoft").join("WindowsApps"));
    }
    dirs.into_iter().map(|d| d.join("wt.exe")).find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()))
}

/// Windows PowerShell from System32, else PowerShell 7 (`pwsh`) on PATH.
#[cfg(windows)]
fn find_powershell() -> Option<PathBuf> {
    let builtin = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"));
    builtin.filter(|p| p.is_file()).or_else(|| crate::base::user_path::which("pwsh"))
}

/// One argument on a Windows command line, quoted the way CommandLineToArgvW reads it back.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// Windows Terminal splits its command line into sub-commands at every `;`, quoted or not;
/// `\;` is a literal one.
pub fn wt_escape(arg: &str) -> String {
    arg.replace(';', "\\;")
}

/// One way to open the launcher on Windows: a whole command line, and whether it gets a new
/// console window (cmd, PowerShell) or none (Windows Terminal draws its own). `dir`: the folder it
/// starts in when that is not the project's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinLaunch {
    pub name: &'static str,
    pub command_line: String,
    pub dir: Option<PathBuf>,
    pub new_console: bool,
}

/// A launcher is written for a cmd without delayed expansion. With it (a registry setting can turn it
/// on for every cmd) a `!` in a site's variable, or in a folder's name, would be read as `!name!`.
/// Not a `setlocal` in the launcher: that ends with it, and takes the PATH and the variables along.
const PLAIN_CMD: &str = "/V:OFF";

/// The ways to open `launcher` on Windows, in order: Windows Terminal (a new window), the classic
/// console, both running the launcher with `cmd /k` (it keeps the launcher's PATH and Cmder), then
/// PowerShell running the launcher (for a PC where cmd is
/// blocked; afterwards its own prompt puts `ENVKIT_SITE_PATH` first on PATH, since the
/// launcher's cmd can't change PowerShell's).
///
/// The first two start in the launcher's own folder and name only the file, which has a plain
/// name: Windows Terminal takes a command line apart, puts it together again and expands `%…%` in
/// it, so no quoting brings a data folder named `R&D` through. The launcher itself changes to the
/// project folder. PowerShell goes there and back, because it ends up in the project folder itself.
pub fn windows_launches(launcher: &Path, wt: Option<&Path>, comspec: &Path, powershell: Option<&Path>) -> Vec<WinLaunch> {
    let cmd = comspec.to_string_lossy().into_owned();
    let dir = launcher.parent().map(Path::to_path_buf);
    let file = format!(".\\{}", launcher.file_name().unwrap_or_default().to_string_lossy());
    let mut out = Vec::new();
    if let Some(wt) = wt {
        let args = [wt.to_string_lossy().into_owned(), "-w".into(), "new".into(), "-d".into(), ".".into(), cmd.clone(), PLAIN_CMD.into(), "/k".into(), file.clone()];
        let line = args.iter().map(|a| quote_arg(&wt_escape(a))).collect::<Vec<_>>().join(" ");
        out.push(WinLaunch { name: "Windows Terminal", command_line: line, dir: dir.clone(), new_console: false });
    }
    out.push(WinLaunch { name: "Command Prompt", command_line: format!("{} {PLAIN_CMD} /s /k \"{}\"", quote_arg(&cmd), crate::base::process::cmd_word(&file)), dir, new_console: true });
    if let Some(ps) = powershell {
        let q = |t: &str| t.replace('\'', "''");
        let folder = q(&launcher.parent().unwrap_or(launcher).to_string_lossy());
        let script = format!("Push-Location -LiteralPath '{folder}'; & '{}' {PLAIN_CMD} /d /c {file}; Pop-Location; if ($env:ENVKIT_SITE_PATH) {{ $env:Path = $env:ENVKIT_SITE_PATH + ';' + $env:Path }}", q(&cmd));
        let args = [ps.to_string_lossy().into_owned(), "-NoLogo".into(), "-NoExit".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-Command".into(), script];
        let line = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
        out.push(WinLaunch { name: "PowerShell", command_line: line, dir: None, new_console: true });
    }
    out
}

/// `general.terminal_app = "cmder"` on Windows: Site → Terminal opens in Cmder's own window
/// instead of Windows Terminal running Cmder's Clink.
pub const WIN_CMDER: &str = "cmder";

/// The ConEmu that Cmder.exe starts (`vendor\conemu-maximus5\ConEmu64.exe`, else `ConEmu.exe`)
/// and the settings file Cmder.exe gives it (`config\user-ConEmu.xml`, else the vendor
/// `ConEmu.xml`). None for a Cmder without ConEmu (Cmder mini).
pub fn cmder_conemu(cmder_dir: &Path, exists: impl Fn(&Path) -> bool) -> Option<(PathBuf, Option<PathBuf>)> {
    let vendor = cmder_dir.join("vendor").join("conemu-maximus5");
    let exe = [vendor.join("ConEmu64.exe"), vendor.join("ConEmu.exe")].into_iter().find(|p| exists(p))?;
    let cfg = [cmder_dir.join("config").join("user-ConEmu.xml"), vendor.join("ConEmu.xml")].into_iter().find(|p| exists(p));
    Some((exe, cfg))
}

/// Cmder's window running the launcher: ConEmu started the way Cmder.exe starts it (its
/// settings file, so the user's Cmder tasks, theme and single-window choice apply), in the
/// project folder, with `cmd /k` running the launcher like the Command Prompt way does (the
/// launcher sets the site PATH and loads Cmder's init.bat). Cmder.exe itself is not used: it
/// can only start a named task, not a command, so the site PATH would be lost.
pub fn cmder_launch(conemu: &Path, cfg: Option<&Path>, launcher: &Path, cwd: &Path, comspec: &Path) -> WinLaunch {
    let mut args = vec![conemu.to_string_lossy().into_owned()];
    if let Some(cfg) = cfg {
        args.extend(["-LoadCfgFile".into(), cfg.to_string_lossy().into_owned()]);
    }
    args.extend(["-Dir".into(), cwd.to_string_lossy().into_owned()]);
    let head = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    // `-run` takes the rest of the line as the console's command, so it comes last.
    let line = format!("{head} -run {} {PLAIN_CMD} /s /k \"\"{}\"\"", quote_arg(&comspec.to_string_lossy()), launcher.to_string_lossy());
    WinLaunch { name: "Cmder", command_line: line, dir: None, new_console: false }
}

/// The Windows ways to try: Cmder's window first when it was chosen and its ConEmu is there,
/// then [`windows_launches`] (so a Cmder that fails to start still opens a terminal).
pub fn windows_launches_with(chosen: Option<&str>, cmder: Option<WinLaunch>, rest: Vec<WinLaunch>) -> Vec<WinLaunch> {
    match (chosen, cmder) {
        (Some(WIN_CMDER), Some(c)) => std::iter::once(c).chain(rest).collect(),
        _ => rest,
    }
}

/// What became of one start: still running after the wait, exited with a code, or never started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    Running,
    Exited(u32),
    Failed(String),
}

/// Tries each way in turn until one is running or exited cleanly (Windows Terminal's `wt.exe`
/// hands the window over and exits 0). A start error or a non-zero exit moves on; when all fail
/// the error names each attempt.
pub fn launch_first(launches: &[WinLaunch], mut start: impl FnMut(&WinLaunch) -> LaunchOutcome) -> Result<&'static str, String> {
    let mut failures = Vec::new();
    for l in launches {
        match start(l) {
            LaunchOutcome::Running | LaunchOutcome::Exited(0) => return Ok(l.name),
            LaunchOutcome::Exited(code) if code >= 0x8000_0000 => failures.push(format!("{} closed at once (0x{code:08X})", l.name)),
            LaunchOutcome::Exited(code) => failures.push(format!("{} closed at once (exit code {code})", l.name)),
            LaunchOutcome::Failed(e) => failures.push(format!("{} could not start ({e})", l.name)),
        }
    }
    Err(format!("Couldn't open a terminal window. {}.", failures.join("; ")))
}

/// The site PATH folders once each (case-insensitively, `/` as `\`), `;`-joined: what the
/// Windows launcher puts in front of `%PATH%`.
pub fn launcher_prepend(path_dirs: &[PathBuf]) -> String {
    let mut seen = std::collections::HashSet::new();
    path_dirs
        .iter()
        .map(|p| p.to_string_lossy().replace('/', "\\"))
        .filter(|p| !p.is_empty() && seen.insert(p.to_lowercase()))
        .collect::<Vec<_>>()
        .join(";")
}

/// The environment a Windows terminal starts with: `base` (the daemon's) with the site's exports
/// set, sorted the way Windows sorts an environment block. PATH is left as it is: the launcher's
/// `set "PATH=<dirs>;%PATH%"` is the one place that puts the site folders first. When this
/// environment had them first already, the terminal's PATH carried every one
/// twice, and a long user PATH then went over cmd's line limit: the launcher stopped and the dev
/// command never ran.
pub fn env_vars(mut base: Vec<(String, String)>, env: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let set: Vec<(String, String)> = env.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("PATH")).map(|(k, v)| (k.clone(), v.clone())).collect();
    base.retain(|(k, _)| !set.iter().any(|(s, _)| s.eq_ignore_ascii_case(k)));
    base.extend(set);
    base.sort_by_key(|(k, _)| k.to_uppercase());
    base
}

/// The real start on Windows: CreateProcessW with a fresh console (or none for Windows
/// Terminal), no inherited handles (the daemon's stdout is its log file, and std's Command
/// always hands over std handles, so a console child would read and write those, not its new
/// window), the project folder as the working folder, then up to `wait` to see it exit.
#[cfg(windows)]
mod win_spawn {
    use super::{LaunchOutcome, WinLaunch};
    use std::collections::BTreeMap;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    /// The process environment with the site's exports set ([`super::env_vars`]), as a
    /// CREATE_UNICODE_ENVIRONMENT block; None when there is nothing to change.
    pub fn env_block(env: &BTreeMap<String, String>) -> Option<Vec<u16>> {
        if env.is_empty() {
            return None;
        }
        let base = std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
        let vars = super::env_vars(base, env);
        let mut block: Vec<u16> = Vec::new();
        for (k, v) in vars.iter().filter(|(k, v)| !k.is_empty() && !k.contains('\0') && !v.contains('\0')) {
            block.extend(format!("{k}={v}").encode_utf16());
            block.push(0);
        }
        block.push(0);
        Some(block)
    }

    pub fn spawn(l: &WinLaunch, cwd: &Path, env_block: Option<&[u16]>, wait: Duration) -> LaunchOutcome {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{CreateProcessW, GetExitCodeProcess, WaitForSingleObject, CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, DETACHED_PROCESS, PROCESS_INFORMATION, STARTUPINFOW};
        let mut line: Vec<u16> = l.command_line.encode_utf16().chain(Some(0)).collect();
        let dir: Vec<u16> = l.dir.as_deref().unwrap_or(cwd).as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: plain-data Win32 structs; all-zero is their documented empty value.
        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        // SAFETY: as above.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let flags = (if l.new_console { CREATE_NEW_CONSOLE } else { DETACHED_PROCESS }) | if env_block.is_some() { CREATE_UNICODE_ENVIRONMENT } else { 0 };
        let env_ptr = env_block.map_or(std::ptr::null(), |b| b.as_ptr().cast());
        // SAFETY: every pointer is a NUL-terminated UTF-16 buffer (or the environment block) that
        // outlives the call; `line` is mutable as CreateProcessW requires.
        let ok = unsafe { CreateProcessW(std::ptr::null(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, flags, env_ptr, dir.as_ptr(), &si, &mut pi) };
        if ok == 0 {
            return LaunchOutcome::Failed(std::io::Error::last_os_error().to_string());
        }
        let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: both handles came from CreateProcessW above and are closed once each.
        unsafe {
            CloseHandle(pi.hThread);
            let outcome = if WaitForSingleObject(pi.hProcess, millis) == WAIT_TIMEOUT {
                LaunchOutcome::Running
            } else {
                let mut code = 0u32;
                if GetExitCodeProcess(pi.hProcess, &mut code) != 0 {
                    LaunchOutcome::Exited(code)
                } else {
                    LaunchOutcome::Running
                }
            };
            CloseHandle(pi.hProcess);
            outcome
        }
    }
}

/// Opens `launcher` in a terminal window of its own, starting in `cwd`; the name of the terminal.
#[cfg(windows)]
pub fn open_launcher(launcher: &Path, cwd: &Path) -> Result<&'static str, String> {
    let launches = windows_launches(launcher, find_wt().as_deref(), &comspec(), find_powershell().as_deref());
    launch_first(&launches, |l| win_spawn::spawn(l, cwd, None, std::time::Duration::from_millis(1000)))
}

/// openTerminalCommand: write the launcher and hand it to the terminal. On Windows each way in
/// [`windows_launches`] is tried until one is seen to start (#230: the old `cmd /c start wt.exe`
/// reported success whatever became of Windows Terminal, so a failing one opened nothing and
/// said nothing). Elsewhere the opener is detached and nothing waits on it.
pub fn open(data: &DataDir, key: &str, cwd: &Path, path_dirs: &[PathBuf], command: &str, title: &str, env: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    if !cwd.exists() {
        return Err(format!("Project folder not found: {}", cwd.display()));
    }
    let launcher = write_launcher(data, key, cwd, path_dirs, command, title, env)?;
    #[cfg(windows)]
    if std::env::var_os("ENVKIT_TERMINAL_OPENER").filter(|v| !v.is_empty()).is_none() {
        let chosen = terminal_app_setting(&std::fs::read_to_string(data.config_file()).unwrap_or_default());
        let cmder = (chosen.as_deref() == Some(WIN_CMDER))
            .then(|| cmder_conemu(&crate::services::cmder::dir(data), |p| p.is_file()))
            .flatten()
            .map(|(exe, cfg)| cmder_launch(&exe, cfg.as_deref(), &launcher, cwd, &comspec()));
        let launches = windows_launches_with(chosen.as_deref(), cmder, windows_launches(&launcher, find_wt().as_deref(), &comspec(), find_powershell().as_deref()));
        let block = win_spawn::env_block(env);
        let opened = launch_first(&launches, |l| win_spawn::spawn(l, cwd, block.as_deref(), std::time::Duration::from_millis(1000)))?;
        tracing::info!(terminal = opened, launcher = %launcher.display(), "site terminal opened");
        return Ok(launcher);
    }
    let (program, args) = if cfg!(target_os = "macos") && std::env::var_os("ENVKIT_TERMINAL_OPENER").filter(|v| !v.is_empty()).is_none() {
        let chosen = terminal_app_setting(&std::fs::read_to_string(data.config_file()).unwrap_or_default());
        let installed = mac_terminals_installed(std::env::var_os("HOME").map(PathBuf::from).as_deref(), |p| p.exists());
        let picked = mac_opener(chosen.as_deref(), &launcher, cwd, &installed);
        // A chosen app (`open -a X ...`) can fail after it was found (a stale bundle, the app
        // refusing the arguments): `open` exits non-zero at once, so wait for it and fall back.
        if picked.1.len() > 1 {
            let status = crate::base::process::std_command(&picked.0)
                .args(&picked.1)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let why = match status {
                Ok(st) if st.success() => return Ok(launcher),
                Ok(st) => format!("open exited with {st}"),
                Err(e) => format!("open could not run: {e}"),
            };
            tracing::warn!(terminal = chosen.as_deref().unwrap_or(""), reason = %why, "chosen terminal app failed; falling back to Terminal.app");
            (PathBuf::from("open"), mac_open_args("", &launcher, cwd))
        } else {
            picked
        }
    } else {
        opener(&launcher)?
    };
    let mut cmd = crate::base::process::std_command(&program);
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 | 0x0000_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't open a terminal ({}): {e}", program.display()))?;
    // Reap it in the background so no zombie stays behind.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(launcher)
}

#[cfg(test)]
mod tests {
    // Tools → Terminal's switch saved `enhanced_terminal` and nothing read it.
    #[test]
    fn mac_terminal_argv_and_fallback() {
        use std::path::Path;
        let (l, c) = (Path::new("/d/launchers/term-x.command"), Path::new("/p/x"));
        assert_eq!(super::mac_open_args("terminal", l, c), ["-a", "Terminal", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("iterm2", l, c), ["-a", "iTerm", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("ghostty", l, c), ["-na", "Ghostty", "--args", "--working-directory=/p/x", "-e", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("wezterm", l, c), ["-na", "WezTerm", "--args", "start", "--cwd", "/p/x", "--", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("alacritty", l, c), ["-na", "Alacritty", "--args", "--working-directory", "/p/x", "-e", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("kitty", l, c), ["-na", "kitty", "--args", "--directory", "/p/x", "/d/launchers/term-x.command"]);
        assert_eq!(super::mac_open_args("", l, c), ["/d/launchers/term-x.command"]);
        assert!(!super::MAC_TERMINALS.iter().any(|(i, _)| *i == "warp"));
        assert_eq!(super::mac_open_args("warp", l, c), ["/d/launchers/term-x.command"]);
        let only_term = [("terminal", "Terminal")];
        assert_eq!(super::mac_opener(Some("ghostty"), l, c, &only_term).1, ["/d/launchers/term-x.command"]);
        let with = [("terminal", "Terminal"), ("ghostty", "Ghostty")];
        assert_eq!(super::mac_opener(Some("ghostty"), l, c, &with).1[1], "Ghostty");
    }

    #[test]
    fn mac_terminals_listed_only_when_installed() {
        let got = super::mac_terminals_installed(Some(std::path::Path::new("/Users/u")), |p| {
            matches!(p.to_str(), Some("/Applications/iTerm.app") | Some("/Users/u/Applications/kitty.app"))
        });
        assert_eq!(got.iter().map(|(i, _)| *i).collect::<Vec<_>>(), ["terminal", "iterm2", "kitty"]);
        assert_eq!(super::terminal_app_setting("[general]\nterminal_app = \"ghostty\"\n").as_deref(), Some("ghostty"));
        assert_eq!(super::terminal_app_setting("[general]\nterminal_app = \"\"\n"), None);
        assert_eq!(super::terminal_app_setting("nope ["), None);
    }

    // "Open Terminal" can open the real Cmder window instead of Windows Terminal with Cmder's Clink.
    // Cmder is a Windows program: its paths and command line are Windows'.
    #[cfg(windows)]
    #[test]
    fn open_terminal_can_open_the_actual_cmder_window() {
        use std::path::{Path, PathBuf};
        assert_eq!(super::terminal_app_setting("[general]\nterminal_app = \"cmder\"\n").as_deref(), Some(super::WIN_CMDER));
        let root = Path::new(r"C:\cmder");
        let vendor = root.join("vendor").join("conemu-maximus5");
        let all = [vendor.join("ConEmu64.exe"), vendor.join("ConEmu.exe"), root.join("config").join("user-ConEmu.xml"), vendor.join("ConEmu.xml")];
        let has = |set: &[PathBuf]| {
            let set = set.to_vec();
            move |p: &Path| set.iter().any(|x| x == p)
        };
        assert_eq!(super::cmder_conemu(root, has(&all)), Some((all[0].clone(), Some(all[2].clone()))));
        assert_eq!(super::cmder_conemu(root, has(&all[1..2])), Some((all[1].clone(), None)));
        assert_eq!(super::cmder_conemu(root, has(&[all[1].clone(), all[3].clone()])), Some((all[1].clone(), Some(all[3].clone()))));
        assert_eq!(super::cmder_conemu(root, has(&all[2..])), None, "Cmder mini has no ConEmu");

        let l = super::cmder_launch(&all[0], Some(&all[2]), Path::new(r"C:\d\launchers\term-a b.cmd"), Path::new(r"C:\www\my site"), Path::new(r"C:\Windows\System32\cmd.exe"));
        assert_eq!(l.name, "Cmder");
        assert!(!l.new_console);
        assert_eq!(
            l.command_line,
            r#"C:\cmder\vendor\conemu-maximus5\ConEmu64.exe -LoadCfgFile C:\cmder\config\user-ConEmu.xml -Dir "C:\www\my site" -run C:\Windows\System32\cmd.exe /V:OFF /s /k ""C:\d\launchers\term-a b.cmd"""#
        );

        let rest = super::windows_launches(Path::new(r"C:\d\l.cmd"), None, Path::new("cmd.exe"), None);
        let names = |v: Vec<super::WinLaunch>| v.iter().map(|w| w.name).collect::<Vec<_>>();
        assert_eq!(names(super::windows_launches_with(Some("cmder"), Some(l.clone()), rest.clone())), ["Cmder", "Command Prompt"]);
        assert_eq!(names(super::windows_launches_with(Some("cmder"), None, rest.clone())), ["Command Prompt"], "no ConEmu: the usual ways");
        assert_eq!(names(super::windows_launches_with(None, Some(l.clone()), rest.clone())), ["Command Prompt"]);
        assert_eq!(names(super::windows_launches_with(Some("ghostty"), Some(l), rest)), ["Command Prompt"]);
    }

    #[test]
    fn enhanced_terminal_is_off_only_when_set_to_false() {
        assert!(super::enhanced_terminal_off("[general]\nenhanced_terminal = false\n"));
        assert!(!super::enhanced_terminal_off("[general]\nenhanced_terminal = true\n"));
        assert!(!super::enhanced_terminal_off("[general]\ntld = \"test\"\n"));
        assert!(!super::enhanced_terminal_off(""));
        assert!(!super::enhanced_terminal_off("not toml ["));
        assert!(!super::enhanced_terminal_off("[other]\nenhanced_terminal = false\n"));
    }

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn banner_and_echo() {
        assert_eq!(banner("x.test", Some("8.4.1"), Some("v22.1.0"), None), "EnvKit: x.test - PHP 8.4.1, Node 22.1.0");
        assert_eq!(banner("x.test", None, Some("18.0.0"), Some("20")), "EnvKit: x.test - Node 18.0.0 (the project asks for 20, which is not installed)");
        assert_eq!(banner("x.test", Some("8.3.0"), None, Some("20")), "EnvKit: x.test - PHP 8.3.0, Node 20 from the project is not installed");
        assert_eq!(banner("x.test", None, None, None), "EnvKit: x.test");
        assert_eq!(banner_with("r.test", Some("Rust 1.99.1"), Some("26.12.0"), None), "EnvKit: r.test - Rust 1.99.1, Node 26.12.0");
        assert_eq!(echo_command("it's $HOME", false), "echo 'it'\\''s $HOME'");
        assert_eq!(echo_command("a & b (100%)", true), "echo a ^& b ^(100%%^)");
        assert_eq!(sanitize("term-my site/ü"), "term-my_site__");
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!((dev_script(Some("npm run serve"), tmp.path()), dev_script(Some("watch"), tmp.path()), dev_script(Some("node x.js"), tmp.path())), ("serve".into(), "watch".into(), "dev".into()));
        std::fs::write(tmp.path().join("package.json"), r#"{"scripts":{"start":"node ."}}"#).unwrap();
        assert_eq!(dev_script(None, tmp.path()), "start");
    }

    #[test]
    fn exports_pin_php_only_with_its_binary() {
        let pin = PhpPin { bin_dir: "/d/php/bin".into(), exe: "/d/php/bin/php".into(), phprc: Some("/d/php/etc".into()) };
        let dirs = path_dirs(Some("/n/bin".into()), Some(&pin), None, None);
        let e = exports(&dirs, Some(&pin));
        assert_eq!(e["PHPRC"], "/d/php/etc");
        assert_eq!(e["ENVKIT_SITE_PHP"], "/d/php/bin/php");
        assert_eq!(e["PHP_INI_SCAN_DIR"], "");
        let e = exports(&[PathBuf::from("/n/bin")], Some(&pin));
        assert!(!e.contains_key("PHPRC") && e.contains_key("ENVKIT_SITE_PATH"));
    }

    #[test]
    fn scripts_have_electrons_shape() {
        let e = env(&[("PHPRC", "/p etc"), ("ENVKIT_SITE_PHP", "C:\\php\\php.exe")]);
        let u = unix_script(Path::new("/s/it's"), &[PathBuf::from("/a"), PathBuf::from("/b")], "php artisan tinker", &e, Some(Path::new("/l/term-x.zdot")));
        assert!(u.starts_with("#!/bin/sh\nexport ENVKIT_SITE_PHP='C:\\php\\php.exe'\nexport PHPRC='/p etc'\nexport PATH='/a:/b':\"$PATH\"\ncd '/s/it'\\''s'\nphp artisan tinker\necho\n"), "{u}");
        assert!(u.contains("  *) export ZDOTDIR='/l/term-x.zdot'; exec \"$_shell\" -i ;;"), "{u}");
        let w = windows_script(Path::new("C:\\s"), &[PathBuf::from("C:\\a"), PathBuf::from("c:\\A"), PathBuf::from("C:/b")], "npm run dev", "Dev \u{2014} x", None, &e);
        assert!(w.starts_with("@echo off\r\ntitle Dev - x\r\ncd /d \"C:\\s\"\r\nset \"PATH=C:\\a;C:\\b;%PATH%\"\r\nset \"ENVKIT_SITE_PHP=C:\\php\\php.exe\"\r\n"), "{w}");
        assert!(w.contains("if /i \"%ENVKIT_PHP_FOUND%\"==\"C:\\php\\php.exe\" goto envkit_php_ok_1") && w.ends_with("npm run dev\r\necho."), "{w}");
        assert!(shell_rc("$HOME/.zshrc").starts_with("[ -f \"$HOME/.zshrc\" ] && . \"$HOME/.zshrc\"\n"));
    }

    // Run dev runs composer.json's dev commands itself on Windows.
    #[test]
    fn composer_dev_script_as_commands() {
        let laravel11 = serde_json::json!({"scripts": {"dev": [
            "Composer\\Config::disableProcessTimeout",
            "npx concurrently -c \"#93c5fd,#c4b5fd,#fb7185,#fdba74\" \"php artisan serve\" \"php artisan queue:listen --tries=1\" \"php artisan pail --timeout=0\" \"npm run dev\" --names=server,queue,logs,vite"
        ]}});
        let cmds = composer_dev_commands(&laravel11).unwrap();
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].starts_with("npx concurrently -c \"#93c5fd"));
        let bat = windows_dev_lines(&cmds);
        assert!(bat.starts_with("echo ^> npx concurrently -c \"#93c5fd"), "{bat}");
        assert!(bat.contains("\r\ncall npx concurrently -c \"#93c5fd") && bat.ends_with("if errorlevel 1 goto envkit_dev_end\r\n:envkit_dev_end"), "{bat}");

        let s = |v: serde_json::Value| composer_dev_commands(&serde_json::json!({"scripts": {"dev": v}}));
        assert_eq!(s(serde_json::json!("npm run dev")), Some(vec!["npm run dev".to_string()]));
        assert_eq!(s(serde_json::json!(["@putenv APP_ENV=local", "@php artisan migrate", "@composer dump"])), Some(vec!["set \"APP_ENV=local\"".to_string(), "php artisan migrate".into(), "composer dump".into()]));
        assert_eq!(windows_dev_lines(&["set \"A=1\"".into()]), "set \"A=1\"\r\nif errorlevel 1 goto envkit_dev_end\r\n:envkit_dev_end");
        // Anything a batch file would read differently, or that only Composer can run: keep Composer.
        assert_eq!(s(serde_json::json!(["App\\Dev::start"])), None);
        assert_eq!(s(serde_json::json!(["@other-script"])), None);
        assert_eq!(s(serde_json::json!(["echo %PATH%"])), None);
        assert_eq!(s(serde_json::json!(["echo hi!"])), None);
        assert_eq!(s(serde_json::json!(["Composer\\Config::disableProcessTimeout"])), None);
        assert_eq!(s(serde_json::json!({"x": 1})), None);
        assert_eq!(composer_dev_commands(&serde_json::json!({"scripts": {}})), None);

        let root = Path::new("C:\\s");
        assert_eq!(composer_bin_dir(root, &serde_json::json!({})), root.join("vendor/bin"));
        assert_eq!(composer_bin_dir(root, &serde_json::json!({"config": {"bin-dir": "bin"}})), root.join("bin"));
    }

    // #230: the Windows ways to open a site terminal, and their command lines.
    #[test]
    fn windows_launch_command_lines() {
        assert_eq!(quote_arg("C:\\a"), "C:\\a");
        assert_eq!(quote_arg("D:\\"), "D:\\");
        assert_eq!(quote_arg("D:\\My Sites\\"), "\"D:\\My Sites\\\\\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a\\\"b c"), "\"a\\\\\\\"b c\"");
        assert_eq!(wt_escape("C:\\a;b\\c;"), "C:\\a\\;b\\c\\;");
    }

    // Windows only: elsewhere `Path` doesn't split at `\`, so the launcher has no folder.
    #[cfg(windows)]
    #[test]
    fn windows_terminals_run_the_launcher_from_its_folder() {
        let wt = Path::new("C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\wt.exe");
        let ps = Path::new("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        let cmd = Path::new("C:\\Windows\\system32\\cmd.exe");
        let launcher = Path::new("C:\\Users\\Jo Ann\\envkit\\launchers\\term-x.bat");
        let all = windows_launches(launcher, Some(wt), cmd, Some(ps));
        assert_eq!(all.iter().map(|l| (l.name, l.new_console)).collect::<Vec<_>>(), [("Windows Terminal", false), ("Command Prompt", true), ("PowerShell", true)]);
        assert_eq!(all[0].command_line, "C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\wt.exe -w new -d . C:\\Windows\\system32\\cmd.exe /V:OFF /k .\\term-x.bat");
        assert_eq!(all[1].command_line, "C:\\Windows\\system32\\cmd.exe /V:OFF /s /k \"\".\\term-x.bat\"\"");
        assert!(all[..2].iter().all(|l| l.dir.as_deref() == launcher.parent()) && all[2].dir.is_none());
        assert_eq!(all[2].command_line, "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe -NoLogo -NoExit -ExecutionPolicy Bypass -Command \"Push-Location -LiteralPath 'C:\\Users\\Jo Ann\\envkit\\launchers'; & 'C:\\Windows\\system32\\cmd.exe' /V:OFF /d /c .\\term-x.bat; Pop-Location; if ($env:ENVKIT_SITE_PATH) { $env:Path = $env:ENVKIT_SITE_PATH + ';' + $env:Path }\"");

        // Unicode and a quote in the launcher path.
        let l = Path::new("C:\\Données\\O'Neil & Co\\term-ü.bat");
        let r = windows_launches(l, None, cmd, Some(ps));
        assert!(r[1].command_line.contains("-Command \"Push-Location -LiteralPath 'C:\\Données\\O''Neil & Co'; & 'C:\\Windows\\system32\\cmd.exe' /V:OFF /d /c .\\term-ü.bat; Pop-Location; "), "{}", r[1].command_line);

        // No Windows Terminal, no PowerShell: the console only. A ComSpec with a space is quoted.
        let only = windows_launches(launcher, None, Path::new("C:\\Program Files\\cmd.exe"), None);
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].command_line, "\"C:\\Program Files\\cmd.exe\" /V:OFF /s /k \"\".\\term-x.bat\"\"");
    }

    #[test]
    fn windows_launch_falls_back_until_one_starts() {
        let all = windows_launches(Path::new("C:\\l.bat"), Some(Path::new("C:\\wt.exe")), Path::new("C:\\cmd.exe"), Some(Path::new("C:\\ps.exe")));
        let run = |outcomes: Vec<LaunchOutcome>| {
            let mut tried = Vec::new();
            let mut it = outcomes.into_iter();
            let r = launch_first(&all, |l| {
                tried.push(l.name);
                it.next().unwrap_or(LaunchOutcome::Failed("none".into()))
            });
            (r, tried)
        };
        // wt hands its window over and exits 0: done.
        assert_eq!(run(vec![LaunchOutcome::Exited(0)]), (Ok("Windows Terminal"), vec!["Windows Terminal"]));
        // A start error goes on to the console, which stays open.
        assert_eq!(run(vec![LaunchOutcome::Failed("The file cannot be accessed by the system. (os error 1920)".into()), LaunchOutcome::Running]), (Ok("Command Prompt"), vec!["Windows Terminal", "Command Prompt"]));
        // A quick non-zero exit counts as a failure too.
        assert_eq!(run(vec![LaunchOutcome::Exited(1), LaunchOutcome::Exited(0xC000_0142), LaunchOutcome::Running]).0, Ok("PowerShell"));
        // All fail: one error naming each attempt, for the toast.
        let (r, tried) = run(vec![LaunchOutcome::Exited(1), LaunchOutcome::Failed("Access is denied. (os error 5)".into()), LaunchOutcome::Exited(0xC000_0142)]);
        assert_eq!(tried.len(), 3);
        assert_eq!(
            r.unwrap_err(),
            "Couldn't open a terminal window. Windows Terminal closed at once (exit code 1); Command Prompt could not start (Access is denied. (os error 5)); PowerShell closed at once (0xC0000142)."
        );
    }

    /// The real start on this machine: the fallback reaches the console when Windows Terminal is
    /// missing (a non-existent wt.exe stands in for it). Opens a window, so it is opt-in.
    #[cfg(windows)]
    #[test]
    #[ignore = "opens a console window; run by hand with --ignored"]
    fn windows_real_fallback_reaches_the_console() {
        let tmp = tempfile::tempdir().unwrap();
        let bat = tmp.path().join("t e;st.bat");
        std::fs::write(&bat, "@echo off\r\necho %CD% > \"%~dp0cwd.txt\"\r\nexit\r\n").unwrap();
        let all = windows_launches(&bat, Some(&tmp.path().join("missing\\wt.exe")), &comspec(), find_powershell().as_deref());
        let block = win_spawn::env_block(&BTreeMap::from([("ENVKIT_PROBE".to_string(), "1".to_string())]));
        let mut seen = Vec::new();
        let r = launch_first(&all, |l| {
            let o = win_spawn::spawn(l, tmp.path(), block.as_deref(), std::time::Duration::from_millis(3000));
            seen.push((l.name, o.clone()));
            o
        });
        assert_eq!(r, Ok("Command Prompt"), "{seen:?}");
        assert!(matches!(seen[0].1, LaunchOutcome::Failed(_)), "{seen:?}");
        let cwd = std::fs::read_to_string(tmp.path().join("cwd.txt")).unwrap();
        assert_eq!(cwd.trim().to_lowercase(), tmp.path().to_string_lossy().to_lowercase(), "{cwd}");
        // Without `exit` the console stays open at its prompt (its stdin is the new window, not
        // the daemon's): still running after the wait. The caller kills `envkit-230-probe`.
        let stay = tmp.path().join("envkit-230-probe.bat");
        std::fs::write(&stay, "@echo off\r\necho hi\r\n").unwrap();
        let console = &windows_launches(&stay, None, &comspec(), None)[0];
        assert_eq!(win_spawn::spawn(console, tmp.path(), None, std::time::Duration::from_millis(2000)), LaunchOutcome::Running);
    }

    /// The console's and PowerShell's own lines, run without a window: the data folder, the project
    /// and the site's PHP each in a folder with one of cmd's letters in its name.
    #[cfg(windows)]
    #[test]
    fn a_site_terminal_opens_in_folders_with_cmd_s_own_letters() {
        use std::os::windows::process::CommandExt;
        let tmp = tempfile::tempdir().unwrap();
        for name in crate::base::process::HARD_NAMES {
            let (data, site, php) = (DataDir::new(tmp.path().join("data").join(name)), tmp.path().join("www").join(name), tmp.path().join("php").join(name));
            for d in [&site, &php] {
                std::fs::create_dir_all(d).unwrap();
            }
            std::fs::write(php.join("php.exe"), "").unwrap();
            let env = env(&[("ENVKIT_SITE_PHP", &php.join("php.exe").to_string_lossy()), ("PHPRC", &php.to_string_lossy())]);
            // PHPRC stays only when the first php.exe on PATH is the site's.
            let check = "if exist \"%PHPRC%\\php.exe\" echo ok>>made.txt\r\nexit";
            let launcher = write_launcher(&data, "term-shop", &site, std::slice::from_ref(&php), check, &format!("Terminal - {name}"), &env).unwrap();
            let ways = windows_launches(&launcher, None, &comspec(), find_powershell().as_deref());
            assert_eq!(ways.len(), 2);
            for l in &ways {
                let (program, rest) = l.command_line.split_once(' ').unwrap();
                let mut cmd = crate::base::process::std_command(program);
                cmd.raw_arg(rest.replace("-NoExit ", "")).current_dir(l.dir.as_deref().unwrap_or(&site)).stdin(std::process::Stdio::null());
                let out = cmd.output().unwrap();
                let made = std::fs::read_to_string(site.join("made.txt")).unwrap_or_default();
                assert_eq!(made.trim(), "ok", "{name}, {}: {}{}", l.name, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                std::fs::remove_file(site.join("made.txt")).unwrap();
            }
        }
    }

    #[test]
    fn launchers_are_written_and_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let f = write_launcher(&data, "term-shop", tmp.path(), &[], "echo hi", "Terminal - shop", &BTreeMap::new()).unwrap();
        assert!(f.is_file());
        remove_site_launchers(&data, "shop");
        assert!(!f.exists() && !dir(&data).join("term-shop.zdot").exists());
        assert_eq!(open(&data, "term-x", &tmp.path().join("gone"), &[], "", "", &BTreeMap::new()).unwrap_err(), format!("Project folder not found: {}", tmp.path().join("gone").display()));
    }

    /// A launcher an older version left open to others is not written into: whoever has it open
    /// reads the old text, and the new file is closed to them.
    #[test]
    fn a_launcher_with_secrets_is_private_from_the_start() {
        use std::io::Read;
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let write = |v: &str| write_launcher(&data, "term-shop", tmp.path(), &[], "echo hi", "Terminal - shop", &[("TOKEN".to_string(), v.to_string())].into()).unwrap();
        let file = write("first");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut open = std::fs::File::open(&file).unwrap();
        // Windows replaces a file only once nobody has it open.
        #[cfg(windows)]
        let mut open = { let mut old = vec![]; open.read_to_end(&mut old).unwrap(); drop(open); std::io::Cursor::new(old) };
        assert_eq!(write("s3cret"), file);
        let mut seen = String::new();
        open.read_to_string(&mut seen).unwrap();
        assert!(seen.contains("first") && !seen.contains("s3cret"), "{seen}");
        assert!(std::fs::read_to_string(&file).unwrap().contains("s3cret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o700);
        }
        #[cfg(windows)]
        {
            use envkit_platform::acl;
            let s = acl::read_security(&file).unwrap();
            assert!(s.protected && acl::others_with_access(&s, &acl::current_user_sid().unwrap()).is_empty(), "{s:?}");
        }
    }

    fn path_of(vars: &[(String, String)]) -> String {
        let paths: Vec<&(String, String)> = vars.iter().filter(|(k, _)| k.eq_ignore_ascii_case("PATH")).collect();
        assert_eq!(paths.len(), 1, "one PATH key: {paths:?}");
        paths[0].1.clone()
    }

    fn count(path: &str, dir: &str) -> usize {
        path.split(';').filter(|d| d.trim_end_matches('\\').eq_ignore_ascii_case(dir.trim_end_matches('\\'))).count()
    }

    // Run dev → `composer run dev`: the environment a launch starts
    // with can already have the site folders first on PATH; the launcher putting them in
    // front again would carry each one twice (Composer's three times).
    #[test]
    fn site_dirs_reach_the_terminal_path_once() {
        let node = r"C:\Users\me\AppData\Local\envkit\services\nodejs\22.1.0";
        let php = r"C:\Users\me\AppData\Local\envkit\services\php\8.4.1";
        let composer = r"C:\Users\me\AppData\Local\envkit\tools\composer";
        let dirs: Vec<PathBuf> = [node, php, composer, composer].iter().map(PathBuf::from).collect();
        let env = exports(&dirs, None);
        let base = vec![("ComSpec".to_string(), r"C:\Windows\system32\cmd.exe".to_string()), ("Path".into(), r"C:\Windows\system32;C:\Windows".to_string())];
        let start = path_of(&env_vars(base, &env));
        assert_eq!(start, r"C:\Windows\system32;C:\Windows");
        // What `set "PATH=<dirs>;%PATH%"` in the launcher leaves in the terminal's cmd.
        let terminal = format!("{};{start}", launcher_prepend(&dirs));
        for d in [node, php, composer, r"C:\Windows\system32"] {
            assert_eq!(count(&terminal, d), 1, "{d} in {terminal}");
        }
        assert_eq!(launcher_prepend(&dirs), format!("{node};{php};{composer}"));
        assert!(windows_script(Path::new(r"C:\code\shop"), &dirs, "composer run dev", "Dev - shop", None, &env).contains(&format!("set \"PATH={node};{php};{composer};%PATH%\"")));
    }

    /// A site's own variables reach the terminal as they were typed, and nothing in a value runs.
    #[cfg(windows)]
    #[test]
    fn values_reach_the_launchers_command_as_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let ran = tmp.path().join("ran.txt");
        let bad = format!("a\" & echo x> \"{}", ran.display());
        let values = [("EK_A", ".env.local"), ("EK_B", "50% off %PATH% ^ & | <x> (y) !z!"), ("EK_C", "say \"a & b\" & c > d | (e) ^ f"), ("EK_D", "one \" quote & more"), ("EK_E", bad.as_str())];
        let env = env(&values);
        let launcher = write_launcher(&data, "term-values", tmp.path(), &[], "set EK_", "Terminal - values", &env).unwrap();
        // Started without them, so that what is read back is what the launcher itself set.
        let run = |switch: &str| String::from_utf8_lossy(&std::process::Command::new(comspec()).args([switch, "/d", "/c"]).arg(&launcher).current_dir(tmp.path()).output().unwrap().stdout).into_owned();
        let text = run(PLAIN_CMD);
        for (k, v) in values {
            assert!(text.lines().any(|l| l == format!("{k}={v}")), "{k}={v} in {text}");
        }
        // What the switch is for.
        assert!(!run("/V:ON").contains("(y) !z!"));
        assert!(!ran.exists(), "a part of a value ran as a command");
    }

    #[test]
    fn env_vars_sets_exports_and_keeps_path() {
        let base = vec![("Path".to_string(), r"C:\a;C:\b".to_string()), ("PHPRC".into(), "old".into()), ("windir".into(), r"C:\Windows".into())];
        let env = env(&[("PHPRC", "new"), ("PHP_INI_SCAN_DIR", ""), ("ENVKIT_SITE_PATH", r"C:\s")]);
        let vars = env_vars(base, &env);
        assert_eq!(path_of(&vars), r"C:\a;C:\b");
        assert!(vars.contains(&("PHPRC".into(), "new".into())) && vars.contains(&("PHP_INI_SCAN_DIR".into(), String::new())));
        assert_eq!(vars.iter().filter(|(k, _)| k == "PHPRC").count(), 1);
        let keys: Vec<String> = vars.iter().map(|(k, _)| k.to_uppercase()).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    // The same through a real cmd: with a long user PATH (6,900 characters here), the doubled
    // site folders pushed the launcher past cmd's line limit ("The input line is too long."), so
    // cmd stopped reading the launcher and the dev command never ran.
    #[cfg(windows)]
    #[test]
    fn launcher_runs_its_command_under_a_long_user_path() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let dirs: Vec<PathBuf> = (0..7).map(|i| tmp.path().join(format!("{i}-{}", "d".repeat(90)))).collect();
        let ran = tmp.path().join("ran.txt");
        let env = exports(&dirs, None);
        let launcher = write_launcher(&data, "dev-long", tmp.path(), &dirs, &format!("echo ok> \"{}\"", ran.display()), "Dev - long", &env).unwrap();
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let mut user_path = format!(r"{system}\system32;{system}");
        let mut i = 0;
        while user_path.len() < 6900 {
            user_path.push_str(&format!(r";C:\nonexistent\tool{i}\bin"));
            i += 1;
        }
        let mut base: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !k.eq_ignore_ascii_case("PATH")).collect();
        base.push(("PATH".into(), user_path));
        let vars = env_vars(base, &env);
        let out = std::process::Command::new(comspec()).arg("/d").arg("/c").arg(&launcher).env_clear().envs(vars).current_dir(tmp.path()).output().unwrap();
        assert!(ran.is_file(), "the launcher's command did not run: {}", String::from_utf8_lossy(&out.stderr));
    }
}
