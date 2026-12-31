//! The PHP launchers in `<data>/bin` (Electron's src/engine/php-shims.ts generatePhpVersionShims):
//! `php` for the default PHP and `php82`, `php83`, … for each installed version, each one setting
//! that version's php.ini through PHPRC and running its binary. On Windows a `.bat` serves cmd and
//! PowerShell and an extensionless `sh` twin serves Git Bash / MSYS2 / Cygwin (#133).
//!
//! The folder is the Environment Path's `php:shims` entry, ahead of `php:bin`, so the launcher is
//! what a terminal's `php` runs. Electron wrote them; this build adopted the same data folder but
//! never rewrote them, so after "Make default" a terminal's `php` kept running the version the
//! classic app had last written (8.5 made the default, `php` still 8.4).
//! [`sync_dir`] now keeps them following the installed versions, the default and the sites'
//! own versions, after every op that changes something and at launch.
//!
//! A site set to a PHP that is not installed: the launcher runs the default PHP and says so on
//! stderr (the rule in `site_php.rs`). It does not refuse: all it knows is the folder it was
//! called in. An editor asking for `php -v`, Composer's `@php` scripts, `php -l` in a git hook
//! and `php artisan` all come through here, and a refusal would break every one of them until
//! that PHP is installed. The commands EnvKit runs itself on the project's data do refuse.
//!
//! In a folder of no site the bare `php` follows the nearest `.php-version` (`php_version_file.rs`).
//! The user's own names (`php-legacy`) are in `php_commands.rs`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::base::process::batch_text;
use crate::services::php_version_file::{bat_find, bat_follow, sh_follow, Follow};
use crate::services::site_php::{choose, missing_note, Choice};

/// One PHP the launchers run: its CLI binary and php.ini (None: the binary's own lookup).
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub exe: PathBuf,
    pub ini: Option<PathBuf>,
}

/// A site set to another PHP than the default: the bare `php` runs that one when the working
/// folder is the site's root or inside it (Electron's PhpSiteRoute). `note` is said first, on
/// stderr: scripts read stdout.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub root: PathBuf,
    pub target: Target,
    pub note: Option<String>,
}

/// `8.2.31` → `php82` (None for a version that doesn't start with major.minor).
pub fn alias(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    let (major, minor) = (parts.next()?, parts.next()?);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // "8.5.0RC1": the minor is the leading digits.
    let minor: String = minor.chars().take_while(char::is_ascii_digit).collect();
    (digits(major) && digits(&minor)).then(|| format!("php{major}{minor}"))
}

/// Whether a file in the launcher folder is one of these launchers (so it is EnvKit's to remove
/// or rewrite): `php`, `phpNN`, and on Windows their `.bat`/`.cmd`. `envkit`, `envkit.cmd` and
/// anything else in the folder are never touched.
pub fn is_shim_name(name: &str, windows: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = if windows { lower.strip_suffix(".bat").or_else(|| lower.strip_suffix(".cmd")).unwrap_or(&lower) } else { name };
    let Some(rest) = stem.strip_prefix("php") else { return false };
    rest.bytes().all(|b| b.is_ascii_digit())
}

/// Single-quote one word for POSIX sh.
pub(super) fn sh_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

/// `C:\Users\x\php.exe` → `C:/Users/x/php.exe` (what `cygpath -m` prints).
fn mixed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// A Windows site root as the `.bat` compares it, with a trailing `\`. A root cmd can't compare
/// safely (`%`, `"`, a line break, non-ASCII) keeps the default PHP.
fn win_route_root(root: &Path) -> Option<String> {
    let s = root.to_string_lossy();
    let trimmed = s.trim_end_matches(['\\', '/']).replace('/', "\\");
    if trimmed.is_empty() || trimmed.contains(['%', '"', '\r', '\n']) || !trimmed.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return None;
    }
    Some(format!("{trimmed}\\"))
}

/// The `.bat` lines that run one PHP with its ini.
pub(super) fn bat_run(t: &Target) -> Vec<String> {
    let mut lines = vec![];
    if let Some(ini) = &t.ini {
        lines.push(format!("set \"PHPRC={}\"", batch_text(&ini.to_string_lossy())));
    }
    lines.push("set \"PHP_INI_SCAN_DIR=\"".into());
    lines.push(format!("\"{}\" %*", batch_text(&t.exe.to_string_lossy())));
    lines
}

/// The `.bat` line that says `note` on stderr. cmd reads the file in the console's code page, so
/// what isn't ASCII would come out as other letters.
pub(super) fn bat_say(note: &str) -> String {
    let mut text = String::new();
    for c in note.replace('→', ">").chars() {
        match c {
            '%' => text.push_str("%%"),
            '^' | '&' | '|' | '<' | '>' | '(' | ')' | '"' => text.extend(['^', c]),
            ' '..='~' => text.push(c),
            _ => text.push('?'),
        }
    }
    format!(">&2 echo {text}")
}

/// renderWindowsPhpCliLauncher: the `.bat` for cmd and PowerShell.
pub fn render_bat(t: &Target, routes: &[Route], follow: Option<&Follow>) -> String {
    let usable: Vec<(String, &Route)> = routes.iter().filter_map(|r| win_route_root(&r.root).map(|p| (p, r))).collect();
    if usable.is_empty() && follow.is_none() {
        let mut lines = vec!["@echo off".to_string()];
        lines.extend(bat_run(t));
        return lines.join("\r\n") + "\r\n";
    }
    let mut lines = vec!["@echo off".to_string(), "set \"_ENVKIT_CWD=%CD%\\\"".into()];
    for (i, (prefix, _)) in usable.iter().enumerate() {
        lines.push(format!("if /i \"%_ENVKIT_CWD:~0,{}%\"==\"{prefix}\" goto envkit_site_{}", prefix.len(), i + 1));
    }
    // `exit /b` alone returns 0 whatever PHP returned: pass PHP's exit code on.
    let exit = "exit /b %ERRORLEVEL%".to_string();
    // The launcher's own variables don't stay in the user's console.
    let clean = if follow.is_some() { "for %%V in (CWD DIR A P V) do set \"_ENVKIT_%%V=\"" } else { "set \"_ENVKIT_CWD=\"" };
    if follow.is_some() {
        lines.push(bat_find());
        lines.push(":envkit_default".into());
    }
    lines.push(clean.into());
    lines.extend(bat_run(t));
    lines.push(exit.clone());
    for (i, (_, r)) in usable.iter().enumerate() {
        lines.push(format!(":envkit_site_{}", i + 1));
        lines.push("set \"_ENVKIT_CWD=\"".into());
        lines.extend(r.note.as_deref().map(bat_say));
        lines.extend(bat_run(&r.target));
        lines.push(exit.clone());
    }
    if let Some(f) = follow {
        let other: Vec<&Path> = f.sites.iter().map(PathBuf::as_path).filter(|s| !usable.iter().any(|(_, r)| r.root == *s)).collect();
        lines.extend(bat_follow(f, &other, clean, &exit));
    }
    lines.join("\r\n") + "\r\n"
}

/// The `sh` words that export one PHP's ini and exec it.
pub(super) fn sh_env(t: &Target, path: &dyn Fn(&Path) -> String) -> String {
    match &t.ini {
        Some(ini) => format!("export PHPRC={} PHP_INI_SCAN_DIR=''; ", sh_quote(&path(ini))),
        None => "export PHP_INI_SCAN_DIR=''; ".into(),
    }
}

/// The `sh` words that say a route's note on stderr.
fn sh_say(r: &Route) -> String {
    r.note.as_ref().map(|n| format!("printf '%s\\n' {} >&2; ", sh_quote(n))).unwrap_or_default()
}

/// renderWindowsPhpShLauncher: the extensionless twin of the `.bat` for Git Bash / MSYS2 /
/// Cygwin (bash ignores PATHEXT). LF line endings: a `#!/bin/sh\r` shebang doesn't run.
pub fn render_win_sh(t: &Target, routes: &[Route], follow: Option<&Follow>) -> String {
    let mut lines = vec!["#!/bin/sh".to_string(), "# Generated by EnvKit for Git Bash / MSYS2 / Cygwin; the .bat/.cmd beside it serves cmd and PowerShell.".into()];
    // $PWD is /c/… in MSYS; `pwd -W` (MSYS) or cygpath (Cygwin) gives C:/…, compared lowercase.
    let cwd = ["_envkit_cwd=\"$( { pwd -W || cygpath -m \"$PWD\"; } 2>/dev/null )/\"", "_envkit_cwd=\"$(printf '%s' \"$_envkit_cwd\" | tr 'A-Z' 'a-z')\""].map(String::from);
    let prefix = |root: &Path| format!("{}/", mixed(root).trim_end_matches('/')).to_ascii_lowercase();
    if !routes.is_empty() {
        lines.extend(cwd.clone());
        lines.push("case \"$_envkit_cwd\" in".into());
        for r in routes {
            lines.push(format!("  {}*) {}{}exec {} \"$@\" ;;", sh_quote(&prefix(&r.root)), sh_say(r), sh_env(&r.target, &mixed), sh_quote(&mixed(&r.target.exe))));
        }
        lines.push("esac".into());
    }
    if let Some(f) = follow {
        let mut inside = sh_inside(f, routes, "$_envkit_cwd", &prefix);
        if routes.is_empty() && !inside.is_empty() {
            inside.splice(0..0, cwd);
        }
        lines.extend(sh_follow(f, inside, true, &mixed));
    }
    if let Some(ini) = &t.ini {
        lines.push(format!("export PHPRC={}", sh_quote(&mixed(ini))));
    }
    lines.push("export PHP_INI_SCAN_DIR=''".into());
    lines.push(format!("exec {} \"$@\"", sh_quote(&mixed(&t.exe))));
    lines.join("\n") + "\n"
}

/// The `sh` lines that forget the found `.php-version` in a site no `case` before them took.
fn sh_inside(f: &Follow, routes: &[Route], cwd: &str, prefix: &dyn Fn(&Path) -> String) -> Vec<String> {
    let mut lines: Vec<String> = f.sites.iter().filter(|s| !routes.iter().any(|r| r.root == **s)).map(|s| format!("    {}*) _envkit_f= ;;", sh_quote(&prefix(s)))).collect();
    if !lines.is_empty() {
        lines.insert(0, format!("  case \"{cwd}\" in"));
        lines.push("  esac".into());
    }
    lines
}

/// renderUnixPhpCliLauncher: the macOS/Linux launcher.
pub fn render_unix(t: &Target, routes: &[Route], follow: Option<&Follow>) -> String {
    let plain = |p: &Path| p.to_string_lossy().into_owned();
    let prefix = |root: &Path| format!("{}/", plain(root).trim_end_matches('/'));
    let mut lines = vec!["#!/bin/sh".to_string()];
    if !routes.is_empty() {
        lines.push("case \"$PWD/\" in".into());
        for r in routes {
            lines.push(format!("  {}*) {}{}exec {} \"$@\" ;;", sh_quote(&prefix(&r.root)), sh_say(r), sh_env(&r.target, &plain), sh_quote(&plain(&r.target.exe))));
        }
        lines.push("esac".into());
    }
    if let Some(f) = follow {
        lines.extend(sh_follow(f, sh_inside(f, routes, "$PWD/", &prefix), false, &plain));
    }
    lines.push(format!("{}exec {} \"$@\"", sh_env(t, &plain), sh_quote(&plain(&t.exe))));
    lines.join("\n") + "\n"
}

/// phpSiteRoutes: the sites (name, root, stored version) that don't run on the default PHP, or
/// only because theirs is missing, deepest root first so a nested site wins; one route per root.
/// A site on the default PHP needs one only inside the folder of a site that has one: without it
/// the outer site's PHP ran there. `installed` has the default last.
pub fn site_routes<'a>(sites: impl IntoIterator<Item = (&'a str, &'a Path, Option<&'a str>)>, installed: &[String], target: &dyn Fn(&str) -> Option<Target>) -> Vec<Route> {
    let mut routes: Vec<Route> = vec![];
    let Some(default) = installed.last() else { return routes };
    let mut on_default: Vec<&Path> = vec![];
    for (name, root, php) in sites {
        let (version, note) = match choose(installed, php) {
            Choice::Default => {
                on_default.push(root);
                continue;
            }
            Choice::Installed(v) if v == *default => {
                on_default.push(root);
                continue;
            }
            Choice::Installed(v) => (v, None),
            Choice::Missing(pin) => (default.clone(), Some(missing_note(name, &pin, default))),
        };
        if root.as_os_str().is_empty() || routes.iter().any(|r| r.root.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy())) {
            continue;
        }
        if let Some(t) = target(&version) {
            routes.push(Route { root: root.to_path_buf(), target: t, note });
        }
    }
    // In any letter case on Windows, as the launchers there compare.
    use crate::settings::project_roots::{key, same_or_nested};
    for root in on_default {
        if routes.iter().any(|r| same_or_nested(root, &r.root) && key(root) != key(&r.root)) {
            routes.extend(target(default).map(|t| Route { root: root.to_path_buf(), target: t, note: None }));
        }
    }
    routes.sort_by_key(|r| std::cmp::Reverse(r.root.as_os_str().len()));
    routes
}

/// The launcher files to have in the folder: `(file name, body)`. `versions` are the installed
/// PHPs with their targets; `default` the one the bare `php` runs. Only the bare `php` follows a
/// site or a `.php-version`; `php82`, `php83`, … stay fixed so a specific version is always one command away.
pub fn files(versions: &[(String, Target)], default: Option<&str>, routes: &[Route], follow: Option<&Follow>, windows: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut push = |name: &str, t: &Target, routes: &[Route], follow: Option<&Follow>| {
        if out.iter().any(|(n, _)| n.eq_ignore_ascii_case(name) || n.eq_ignore_ascii_case(&format!("{name}.bat"))) {
            return;
        }
        if windows {
            out.push((format!("{name}.bat"), render_bat(t, routes, follow)));
            out.push((name.to_string(), render_win_sh(t, routes, follow)));
        } else {
            out.push((name.to_string(), render_unix(t, routes, follow)));
        }
    };
    if let Some((_, t)) = default.and_then(|d| versions.iter().find(|(v, _)| v == d)) {
        push("php", t, routes, follow);
    }
    // Newest first: two installs of one minor (8.4.10 and 8.4.22) give `php84` to the newer.
    let mut sorted: Vec<&(String, Target)> = versions.iter().collect();
    sorted.sort_by_key(|(v, _)| std::cmp::Reverse(v.split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0)).collect::<Vec<_>>()));
    // …except the default, whose minor alias is always the default itself.
    if let Some(d) = default.and_then(|d| sorted.iter().position(|(v, _)| v == d)) {
        let item = sorted.remove(d);
        sorted.insert(0, item);
    }
    for (v, t) in sorted {
        if let Some(a) = alias(v) {
            push(&a, t, &[], None);
        }
    }
    out
}

/// Held from reading what the launchers must be until they are written: a refresh that read the
/// commands before one was added would delete its launcher again.
static LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
thread_local! {
    /// Told by a refresh on this thread that it is about to take [`LOCK`].
    pub(crate) static BEFORE_LOCK: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
pub(crate) fn lock_for_test() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Makes the launcher folder hold exactly `files` among its PHP launchers: a launcher left from
/// another version or an older default is removed, a changed one rewritten, an identical one
/// left alone. Nothing else in the folder is touched; the folder is created only when there is
/// something to write. Best-effort per file (an antivirus lock on one launcher doesn't cost the
/// others). Returns whether anything changed.
pub fn sync_dir(dir: &Path, files: &[(String, String)], windows: bool) -> bool {
    let mut changed = false;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let wanted = files.iter().any(|(n, _)| if windows { n.eq_ignore_ascii_case(&name) } else { *n == name });
            if !wanted && is_shim_name(&name, windows) && !e.path().is_dir() {
                match std::fs::remove_file(e.path()) {
                    Ok(()) => changed = true,
                    Err(err) => tracing::warn!("php launcher {}: couldn't remove it: {err}", e.path().display()),
                }
            }
        }
    }
    if files.is_empty() {
        return changed;
    }
    if let Err(err) = std::fs::create_dir_all(dir) {
        tracing::warn!("php launchers: couldn't create {}: {err}", dir.display());
        return changed;
    }
    for (name, body) in files {
        changed |= write_launcher(&dir.join(name), body);
    }
    changed
}

/// Writes one launcher unless it is there as it should be. Returns whether it was written.
pub(super) fn write_launcher(path: &Path, body: &str) -> bool {
    if std::fs::read_to_string(path).ok().as_deref() == Some(body) {
        return false;
    }
    // In one step, as a task can start `php` at any moment (a symlink from an older layout is
    // replaced, not followed). Windows doesn't rename over a read-only copy.
    if cfg!(windows) && std::fs::symlink_metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        let _ = std::fs::remove_file(path);
    }
    match crate::base::atomic::write_atomic_mode(path, body.as_bytes(), Some(0o755)) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!("php launcher {}: {err}", path.display());
            false
        }
    }
}

impl crate::engine::Engine {
    /// Rewrites `<data>/bin`'s PHP launchers for the installed PHPs, the current default and the
    /// sites' own versions (no-op when they already match). Not on Linux with the distribution's
    /// PHP: there no launchers were ever written and `php` is the distribution's.
    /// Returns whether anything changed.
    pub fn refresh_php_shims(&self) -> bool {
        if !crate::engine::php_fpm_versions().is_empty() {
            return false;
        }
        #[cfg(test)]
        if let Some(tell) = BEFORE_LOCK.take() {
            let _ = tell.send(());
        }
        let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (files, commands) = self.php_launchers();
        let dir = self.data.root().join("bin");
        let existed = dir.is_dir();
        let mut changed = sync_dir(&dir, &files, cfg!(windows));
        changed |= crate::services::php_commands::sync(&dir, &commands, cfg!(windows));
        if !existed && dir.is_dir() {
            // A new `php:shims` candidate (it follows a ticked `php:bin`): PATH is written again.
            self.runtime_path_stale.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        changed
    }

    /// The launchers to have now, `(file name, body)`: EnvKit's own, and the user's commands.
    #[allow(clippy::type_complexity)]
    pub(crate) fn php_launchers(&self) -> (Vec<(String, String)>, Vec<(String, String)>) {
        let all = self.php_versions_all();
        let default = all.last().map(|(v, _)| v.clone());
        let target = |v: &str| -> Option<Target> {
            if !all.iter().any(|(x, _)| x == v) {
                return None;
            }
            // An idle version's own php.ini doesn't exist until it first runs: seeded as its pool
            // would seed it (as its Settings tab does), so `php84` loads its extensions too.
            if let Some((_, ini)) = self.php_ini_path(Some(v)) {
                if let Err(e) = self.ensure_php_ini(v, &ini) {
                    tracing::warn!("php launcher for {v}: couldn't seed its php.ini: {e}");
                }
            }
            // Else the php.ini in its install folder (classic's PHPRC), if there is one.
            self.php_cli(Some(v)).ok().map(|(exe, ini)| {
                let beside = || exe.parent().map(|d| [d.join("php.ini"), d.parent().unwrap_or(d).join("php.ini")]).into_iter().flatten().find(|p| p.is_file());
                let ini = ini.or_else(beside);
                Target { exe, ini }
            })
        };
        let versions: Vec<(String, Target)> = all.iter().filter_map(|(v, _)| target(v).map(|t| (v.clone(), t))).collect();
        let cfg = self.config.get();
        let installed: Vec<String> = all.iter().map(|(v, _)| v.clone()).collect();
        let known = |v: &str| versions.iter().find(|(x, _)| x == v).map(|(_, t)| t.clone());
        let routes = site_routes(cfg.sites.iter().map(|s| (s.name.as_str(), s.root.as_path(), s.php.as_deref())), &installed, &known);
        let sites = cfg.sites.iter().map(|s| s.root.clone()).filter(|r| !r.as_os_str().is_empty()).collect();
        let follow = Follow::new(sites, &installed, &known);
        let files = files(&versions, default.as_deref(), &routes, follow.as_ref(), cfg!(windows));
        let commands = crate::services::php_commands::files(&crate::services::php_commands::saved(&self.config), &known, cfg!(windows));
        (files, commands)
    }

    /// Whether a runtime's PATH entry changed since the last PATH sync (and clears it).
    pub fn take_runtime_path_stale(&self) -> bool {
        self.runtime_path_stale.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// [`Self::refresh_php_shims`] off the async workers.
    pub async fn refresh_php_shims_async(self: &std::sync::Arc<Self>) -> bool {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.refresh_php_shims()).await.unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(exe: &str, ini: &str) -> Target {
        Target { exe: PathBuf::from(exe), ini: Some(PathBuf::from(ini)) }
    }

    #[test]
    fn aliases_and_names() {
        assert_eq!(alias("8.2.31").as_deref(), Some("php82"));
        assert_eq!(alias("8.5.0RC1").as_deref(), Some("php85"));
        assert_eq!(alias("8"), None);
        for n in ["php", "php.bat", "PHP84.BAT", "php85", "php85.cmd"] {
            assert!(is_shim_name(n, true), "{n}");
        }
        for n in ["envkit", "envkit.cmd", "phpunit", "php-cs-fixer", "php84.exe", "composer"] {
            assert!(!is_shim_name(n, true), "{n}");
        }
        assert!(is_shim_name("php84", false) && !is_shim_name("php84.bat", false));
    }

    #[test]
    fn bat_matches_electron() {
        let a = t(r"C:\d\services\php\8.5.6\php.exe", r"C:\d\services\php\8.5.6\php.ini");
        assert_eq!(render_bat(&a, &[], None), "@echo off\r\nset \"PHPRC=C:\\d\\services\\php\\8.5.6\\php.ini\"\r\nset \"PHP_INI_SCAN_DIR=\"\r\n\"C:\\d\\services\\php\\8.5.6\\php.exe\" %*\r\n");
        let site = Route { root: PathBuf::from(r"C:\www\old"), target: t(r"C:\d\php\8.2.1\php.exe", r"C:\d\php\8.2.1\php.ini"), note: None };
        let bat = render_bat(&a, std::slice::from_ref(&site), None);
        assert!(bat.contains("if /i \"%_ENVKIT_CWD:~0,11%\"==\"C:\\www\\old\\\" goto envkit_site_1"), "{bat}");
        assert!(bat.contains(":envkit_site_1\r\nset \"_ENVKIT_CWD=\"\r\nset \"PHPRC=C:\\d\\php\\8.2.1\\php.ini\""), "{bat}");
        assert_eq!(bat.matches("exit /b %ERRORLEVEL%").count(), 2);
        // A root cmd can't compare: no route, the default PHP.
        let odd = Route { root: PathBuf::from(r"C:\www\100%"), ..site };
        assert_eq!(render_bat(&a, &[odd], None), render_bat(&a, &[], None));
    }

    #[test]
    fn sh_launchers_quote_and_route() {
        let a = t(r"C:\Users\o'k\php\php.exe", r"C:\Users\o'k\php\php.ini");
        let sh = render_win_sh(&a, &[], None);
        assert!(sh.starts_with("#!/bin/sh\n") && !sh.contains('\r'));
        assert!(sh.ends_with("export PHPRC='C:/Users/o'\\''k/php/php.ini'\nexport PHP_INI_SCAN_DIR=''\nexec 'C:/Users/o'\\''k/php/php.exe' \"$@\"\n"), "{sh}");
        let site = Route { root: PathBuf::from(r"C:\WWW\Old\"), target: t(r"C:\p82\php.exe", r"C:\p82\php.ini"), note: None };
        let sh = render_win_sh(&a, &[site], None);
        assert!(sh.contains("  'c:/www/old/'*) export PHPRC='C:/p82/php.ini' PHP_INI_SCAN_DIR=''; exec 'C:/p82/php.exe' \"$@\" ;;"), "{sh}");

        let u = t("/d/services/php/8.5.6/bin/php", "/d/services/php/8.5.6/php.ini");
        assert_eq!(render_unix(&u, &[], None), "#!/bin/sh\nexport PHPRC='/d/services/php/8.5.6/php.ini' PHP_INI_SCAN_DIR=''; exec '/d/services/php/8.5.6/bin/php' \"$@\"\n");
        let no_ini = Target { exe: PathBuf::from("/x/php"), ini: None };
        assert_eq!(render_unix(&no_ini, &[], None), "#!/bin/sh\nexport PHP_INI_SCAN_DIR=''; exec '/x/php' \"$@\"\n");
    }

    #[test]
    fn a_missing_version_gets_the_default_and_a_note_deepest_first() {
        let target = |v: &str| Some(t(&format!("/p/{v}/php"), &format!("/p/{v}/php.ini")));
        let installed = ["8.2.1", "8.3.2", "8.5.6"].map(String::from);
        let sites = [
            ("a", Path::new("/www/a"), Some("8.2.1")),
            ("nested", Path::new("/www/a/nested"), Some("8.3")),
            ("b", Path::new("/www/b"), Some("8.5")),
            ("c", Path::new("/www/cc"), Some("7.4.0")),
            ("d", Path::new("/www/d"), None),
        ];
        let r = site_routes(sites, &installed, &target);
        assert_eq!(
            r.iter().map(|r| (r.root.to_string_lossy().into_owned(), r.target.exe.to_string_lossy().into_owned(), r.note.is_some())).collect::<Vec<_>>(),
            [("/www/a/nested", "/p/8.3.2/php", false), ("/www/cc", "/p/8.5.6/php", true), ("/www/a", "/p/8.2.1/php", false)].map(|(a, b, c)| (a.to_string(), b.to_string(), c))
        );
        assert!(site_routes(sites, &[], &target).is_empty());
        // A site on the default inside another one; on Windows also in other letters.
        let inner = |root| site_routes([("a", Path::new("/Www/A"), Some("8.2.1")), ("in", Path::new(root), None)], &installed, &target).len();
        assert_eq!((inner("/Www/A/in"), inner("/www/a/in"), inner("/Www/Ab")), (2, if cfg!(windows) { 2 } else { 1 }, 1));
    }

    /// The stored version is free text: it must stay text in both launchers.
    #[test]
    fn a_note_can_not_run_anything() {
        assert_eq!(bat_say("PHP 8&calc|x>%PATH% (Services → \"ملف\")"), ">&2 echo PHP 8^&calc^|x^>%%PATH%% ^(Services ^> ^\"???^\"^)");
        let r = Route { root: PathBuf::from("/www/a"), target: t("/p/php", "/p/php.ini"), note: Some("it's $(x) %s".into()) };
        assert!(render_unix(&t("/d/php", "/d/php.ini"), &[r], None).contains("  '/www/a/'*) printf '%s\\n' 'it'\\''s $(x) %s' >&2; export PHPRC="));
    }

    fn versions() -> Vec<(String, Target)> {
        vec![
            ("8.4.22".to_string(), t(r"C:\d\php\8.4.22\php.exe", r"C:\d\php\8.4.22\php.ini")),
            ("8.5.6".to_string(), t(r"C:\d\php\8.5.6\php.exe", r"C:\d\php\8.5.6\php.ini")),
        ]
    }

    #[test]
    fn files_follow_the_default() {
        let names = |f: &[(String, String)]| f.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let f = files(&versions(), Some("8.5.6"), &[], None, true);
        assert_eq!(names(&f), vec!["php.bat", "php", "php85.bat", "php85", "php84.bat", "php84"]);
        assert!(f[0].1.contains(r"8.5.6\php.exe") && !f[0].1.contains("8.4.22"));
        let f = files(&versions(), Some("8.4.22"), &[], None, true);
        assert!(f[0].1.contains(r"8.4.22\php.exe"), "{}", f[0].1);
        assert_eq!(names(&files(&versions(), Some("8.5.6"), &[], None, false)), vec!["php", "php85", "php84"]);
        assert!(files(&[], None, &[], None, true).is_empty());
    }

    /// Classic EnvKit's `php.bat` (8.4) sits in `<data>/bin`; after 8.5 is
    /// made the default the folder's `php` must run 8.5, and a launcher for a version that's
    /// gone must go, while `envkit.cmd` stays.
    #[test]
    fn sync_rewrites_a_stale_default_and_keeps_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let stale = "@echo off\r\nset \"PHPRC=C:\\d\\php\\8.4.22\\php.ini\"\r\nset \"PHP_INI_SCAN_DIR=\"\r\n\"C:\\d\\php\\8.4.22\\php.exe\" %*\r\n";
        for (n, b) in [("php.bat", stale), ("php", "#!/bin/sh\nexec 'C:/d/php/8.4.22/php.exe' \"$@\"\n"), ("php83.bat", "old"), ("php83", "old"), ("envkit.cmd", "keep"), ("envkit", "keep")] {
            std::fs::write(dir.join(n), b).unwrap();
        }
        let f = files(&versions(), Some("8.5.6"), &[], None, true);
        assert!(sync_dir(&dir, &f, true));
        let php = std::fs::read_to_string(dir.join("php.bat")).unwrap();
        assert!(php.contains(r"8.5.6\php.exe") && !php.contains("8.4.22"), "{php}");
        assert!(std::fs::read_to_string(dir.join("php")).unwrap().contains("8.5.6/php.exe"));
        assert!(!dir.join("php83.bat").exists() && !dir.join("php83").exists());
        assert_eq!(std::fs::read_to_string(dir.join("envkit.cmd")).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(dir.join("envkit")).unwrap(), "keep");
        assert!(dir.join("php84.bat").exists() && dir.join("php85.bat").exists());
        // Nothing to do the second time.
        assert!(!sync_dir(&dir, &f, true));
        // No PHP left: every launcher goes, the folder's other files stay.
        assert!(sync_dir(&dir, &[], true));
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }

    /// A cron job that starts while the launcher changes finds the old one or the new one.
    #[test]
    fn a_launcher_is_never_missing_while_it_changes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let (dir, done) = (tmp.path().to_path_buf(), std::sync::Arc::new(AtomicBool::new(false)));
        let body = |n: usize| "#!/bin/sh\n".repeat(n + 1);
        assert!(sync_dir(&dir, &[("php".into(), body(0))], false));
        let look = std::thread::spawn({
            let (php, done) = (dir.join("php"), done.clone());
            move || {
                let mut bad = 0;
                while !done.load(Ordering::SeqCst) {
                    match std::fs::metadata(&php) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bad += 1,
                        Ok(m) if m.len() == 0 => bad += 1,
                        #[cfg(unix)]
                        Ok(m) if std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777 != 0o755 => bad += 1,
                        _ => {}
                    }
                }
                bad
            }
        });
        for i in 0..200 {
            assert!(sync_dir(&dir, &[("php".into(), body(i % 2 + 1))], false));
        }
        done.store(true, Ordering::SeqCst);
        assert_eq!(look.join().unwrap(), 0);
    }

    #[test]
    fn sync_creates_the_folder_only_with_something_to_write() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bin");
        assert!(!sync_dir(&dir, &[], false));
        assert!(!dir.exists());
        assert!(sync_dir(&dir, &files(&versions(), Some("8.5.6"), &[], None, false), false));
        assert!(dir.join("php").is_file());
    }
}
