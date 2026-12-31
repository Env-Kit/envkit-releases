//! The user's own PHP commands: a name (`php-legacy`) that always runs one installed version, in
//! every folder, next to the `php84` launchers in `<data>/bin`.
//!
//! `[services.php.commands]` in config.toml has them as name = "version". The version is the full
//! one the user picked: an update to a newer patch moves the command along with the sites
//! (`Engine::move_php_sites`), and without its version a command says so and fails instead of
//! running another PHP.
//!
//! A launcher of ours has [`MARK`] in its second line. Only such a file is ever replaced or
//! deleted here: a name alone proves nothing, the folder is on the user's PATH and may hold their
//! own scripts.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::services::php_shims::{bat_run, bat_say, sh_env, sh_quote, write_launcher, Target};
use crate::settings::config::ConfigStore;

pub const SECTION: [&str; 3] = ["services", "php", "commands"];
const MARK: &str = "EnvKit PHP command: change it under Services > PHP, not here";
const MAX_LEN: usize = 32;

/// Windows opens these as devices, whatever follows the first dot.
const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
/// Programs that come with PHP, that EnvKit installs or runs, and commands a shell or a script
/// counts on. The launcher folder is early on the PATH, so one of these names would replace them.
const TAKEN: &[&str] = &[
    "php", "php-cgi", "php-fpm", "php-win", "php-config", "phpize", "phpdbg", "phpunit", "phar", "phar.phar", "pear", "peardev", "pecl", "pie",
    "envkit", "envkitd", "envkit-mcp", "envkit-helper", "envkit-shell", "composer", "laravel", "artisan", "valet", "herd", "wp", "symfony",
    "node", "npm", "npx", "nvm", "corepack", "pnpm", "pnpx", "yarn", "bun", "bunx", "deno", "go", "gofmt", "cargo", "rustc", "rustup",
    "python", "python3", "pythonw", "py", "pip", "pip3", "uv", "ruby", "gem", "java", "javac", "dotnet", "git", "gh", "ssh", "scp", "curl", "wget",
    "nginx", "httpd", "apachectl", "caddy", "frankenphp", "mysql", "mysqld", "mysqldump", "mysqladmin", "mariadb", "mariadbd", "psql", "postgres", "pg_dump", "pg_restore",
    "mongod", "mongosh", "redis-server", "redis-cli", "valkey-server", "valkey-cli", "memcached", "mailpit", "minio", "mkcert", "cloudflared", "openssl", "docker", "code",
    "assoc", "break", "call", "cd", "chcp", "chdir", "cls", "cmd", "color", "copy", "date", "del", "dir", "echo", "endlocal", "erase", "exit", "find", "findstr", "for", "ftype", "goto", "if",
    "md", "mkdir", "mklink", "more", "move", "path", "pause", "popd", "powershell", "prompt", "pushd", "pwsh", "rd", "rem", "ren", "rename", "rmdir", "set", "setlocal", "shift", "sort", "start",
    "taskkill", "time", "timeout", "title", "type", "ver", "verify", "vol", "where",
    "alias", "awk", "basename", "bash", "bg", "case", "cat", "chmod", "chown", "command", "cp", "cut", "dash", "dirname", "do", "done", "elif", "else", "env", "esac", "eval", "exec", "export", "expr",
    "false", "fg", "fi", "function", "grep", "head", "hash", "id", "in", "jobs", "kill", "ln", "local", "ls", "make", "mv", "printf", "ps", "pwd", "read", "readonly", "return", "rm", "sed", "sh",
    "sleep", "source", "sudo", "tail", "tar", "tee", "test", "then", "times", "touch", "tr", "trap", "true", "umask", "unalias", "uname", "unset", "until", "vi", "vim", "wait", "which", "while", "xargs", "zsh",
];
/// What a terminal runs by name, or a double click opens: `php-old.exe` would hide behind it.
const PROGRAM_ENDINGS: [&str; 13] = [".bat", ".cmd", ".com", ".exe", ".ps1", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".wsh", ".msc", ".lnk"];

/// Why `name` can't be a PHP command, by its letters alone. Checked again on every read of
/// config.toml: the name becomes a file name.
pub fn check_name(name: &str) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    let end = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric());
    if name.is_empty() {
        return Err("Enter a name for the command, for example php-legacy.".into());
    }
    if name.len() > MAX_LEN || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) || !end(name.bytes().next()) || !end(name.bytes().last()) || name.contains("..") {
        return Err(format!("A command name has up to {MAX_LEN} English letters, digits, dashes, underscores or dots, and starts and ends with a letter or digit, for example php-legacy."));
    }
    let stem = lower.split('.').next().unwrap_or_default();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()));
    if DEVICES.contains(&stem) || port("com") || port("lpt") {
        return Err(format!("Windows keeps the name {name} for itself. Choose another one, for example php-legacy."));
    }
    if let Some(ending) = PROGRAM_ENDINGS.iter().find(|e| lower.ends_with(**e)) {
        return Err(format!("Leave out {ending}: EnvKit adds what each terminal needs."));
    }
    if lower.strip_prefix("php").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())) {
        return Err(format!("EnvKit makes the names php and php84, php85, … itself, one for each installed version. Choose another one, for example {}-old.", lower));
    }
    if TAKEN.contains(&lower.as_str()) || lower.starts_with("php-fpm") || lower.starts_with("php-cgi") {
        return Err(format!("The name {name} belongs to another program or command, and this one would run in its place. Choose another one, for example php-legacy."));
    }
    Ok(())
}

/// The saved commands (name, version), by name. One config.toml has with a name that isn't
/// allowed is left out.
pub fn saved(config: &ConfigStore) -> Vec<(String, String)> {
    let section = config.raw_section(&SECTION).unwrap_or_default();
    let mut all: Vec<(String, String)> = vec![];
    for (name, version) in &section {
        let Some(version) = version.as_str().filter(|_| check_name(name).is_ok()) else { continue };
        if !all.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            all.push((name.clone(), version.to_string()));
        }
    }
    all.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    all
}

fn missing_note(name: &str, version: &str) -> String {
    format!("{name} runs PHP {version}, which is not installed. Install it from Services → PHP, or give {name} another version there.")
}

/// The launchers of the saved commands: `(file name, body)`. `target`: an installed version's PHP.
pub fn files(commands: &[(String, String)], target: &dyn Fn(&str) -> Option<Target>, windows: bool) -> Vec<(String, String)> {
    let mut out = vec![];
    for (name, version) in commands {
        let found = target(version);
        let path: fn(&Path) -> String = if windows { |p| p.to_string_lossy().replace('\\', "/") } else { |p| p.to_string_lossy().into_owned() };
        let sh = match &found {
            Some(t) => format!("{}exec {} \"$@\"", sh_env(t, &path), sh_quote(&path(&t.exe))),
            None => format!("printf '%s\\n' {} >&2\nexit 1", sh_quote(&missing_note(name, version))),
        };
        if windows {
            let mut bat = vec!["@echo off".to_string(), format!("rem {MARK}")];
            match &found {
                Some(t) => bat.extend(bat_run(t)),
                None => bat.extend([bat_say(&missing_note(name, version)), "exit /b 1".into()]),
            }
            out.push((format!("{name}.bat"), bat.join("\r\n") + "\r\n"));
        }
        out.push((name.clone(), format!("#!/bin/sh\n# {MARK}\n{sh}\n")));
    }
    out
}

/// Whether EnvKit wrote this launcher.
pub fn is_ours(path: &Path) -> bool {
    ours(path) == Some(true)
}

/// Whether there is a launcher EnvKit wrote: a plain file with the mark in its second line. None:
/// something is there and can't be read, so nobody knows.
pub fn ours(path: &Path) -> Option<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Some(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    }
    let mut start = vec![];
    std::fs::File::open(path).and_then(|f| f.take(256).read_to_end(&mut start)).ok()?;
    let start = String::from_utf8_lossy(&start);
    let second = start.lines().nth(1).unwrap_or_default();
    Some(second.strip_prefix("rem ").or_else(|| second.strip_prefix("# ")) == Some(MARK))
}

/// Makes the folder hold these commands: a launcher of a removed one goes, a changed one is
/// written again. A file EnvKit didn't write stays as it is, also under a command's name (the
/// page says so: [`foreign_file`]). Returns whether anything changed.
pub fn sync(dir: &Path, files: &[(String, String)], windows: bool) -> bool {
    let mut changed = false;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let wanted = files.iter().any(|(n, _)| if windows { n.eq_ignore_ascii_case(&name) } else { *n == name });
        if !wanted && is_ours(&e.path()) {
            match std::fs::remove_file(e.path()) {
                Ok(()) => changed = true,
                Err(err) => tracing::warn!("php command {}: couldn't remove it: {err}", e.path().display()),
            }
        }
    }
    if files.is_empty() {
        return changed;
    }
    if let Err(err) = std::fs::create_dir_all(dir) {
        tracing::warn!("php commands: couldn't create {}: {err}", dir.display());
        return changed;
    }
    for (name, body) in files {
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_err() || is_ours(&path) {
            changed |= write_launcher(&path, body);
        }
    }
    changed
}

/// A file in the launcher folder that isn't ours and that a terminal would run for `name`. Only
/// Windows also runs `name.exe` for it.
pub fn foreign_file(dir: &Path, name: &str, windows: bool) -> Option<PathBuf> {
    let same = |file: &str| {
        let file = file.to_ascii_lowercase();
        let name = name.to_ascii_lowercase();
        file == name || windows && PROGRAM_ENDINGS.iter().any(|e| file.strip_suffix(e) == Some(name.as_str()))
    };
    std::fs::read_dir(dir).into_iter().flatten().flatten().find(|e| same(&e.file_name().to_string_lossy()) && !is_ours(&e.path())).map(|e| e.path())
}

/// A program called `name` in one of the PATH's `dirs`, the launcher folder left out. On Windows
/// also one without an ending, which Git Bash runs.
pub fn on_path(dirs: &[PathBuf], own: &Path, name: &str) -> Option<PathBuf> {
    let files: Vec<String> = if cfg!(windows) { ["", ".com", ".exe", ".bat", ".cmd", ".ps1"].iter().map(|e| format!("{name}{e}")).collect() } else { vec![name.to_string()] };
    dirs.iter().filter(|d| d.as_path() != own).flat_map(|d| files.iter().map(move |f| d.join(f))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn php(v: &str) -> Option<Target> {
        ["8.2.1", "8.5.6"].contains(&v).then(|| Target { exe: format!("/d/php/{v}/php").into(), ini: Some(format!("/d/php/{v}/php.ini").into()) })
    }

    fn cmds(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()
    }

    #[test]
    fn names_that_can_be_a_command() {
        for ok in ["php-legacy", "php8.4", "legacy", "PHP_old", "p", "8", "php-8.4-x"] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        let long = "a".repeat(33);
        for bad in [
            "", " ", "php", "PHP", "php84", "Php8", "php-cgi", "php-fpm", "php-fpm8.4", "phpize", "php-config", "phpdbg", "composer", "Node", "npm", "laravel", "envkit", "git", "cd", "ls",
            "con", "NUL", "com1", "lpt9.x", "aux.php", "php-old.bat", "x.EXE", "x.cmd", "-x", "x-", ".x", "x.", "a..b", "a b", "a/b", "a\\b", "../x", "a%b", "a&b", "a!b", "a\"b", "é", "a:b", "a\nb", &long,
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_launcher_runs_its_version_or_says_it_is_missing() {
        let f = files(&cmds(&[("old", "8.2.1"), ("gone", "8.1.0&calc")]), &php, true);
        assert_eq!(f.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["old.bat", "old", "gone.bat", "gone"]);
        assert!(f[0].1.ends_with("\r\n\"/d/php/8.2.1/php\" %*\r\n"), "{}", f[0].1);
        assert!(f[1].1.ends_with("exec '/d/php/8.2.1/php' \"$@\"\n"), "{}", f[1].1);
        assert!(f[2].1.contains("\r\n>&2 echo gone runs PHP 8.1.0^&calc, which is not installed.") && f[2].1.ends_with("\r\nexit /b 1\r\n"), "{}", f[2].1);
        assert!(f[3].1.contains("PHP 8.1.0&calc, which") && f[3].1.ends_with(" >&2\nexit 1\n"), "{}", f[3].1);
        assert_eq!(files(&cmds(&[("old", "8.2.1")]), &php, false).len(), 1);
    }

    #[test]
    fn only_envkits_own_files_are_replaced_or_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("bin");
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
        assert!(!sync(&dir, &[], true) && !dir.exists());
        let two = files(&cmds(&[("old", "8.2.1"), ("mine", "8.5.6")]), &php, true);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, b) in [("mine.bat", "@echo off\r\nrem my own\r\n"), ("envkit", "keep"), ("php-tool", "#!/bin/sh\n# for EnvKit PHP command\n"), ("php84.bat", "x")] {
            std::fs::write(dir.join(n), b).unwrap();
        }
        assert!(sync(&dir, &two, true));
        assert!(!sync(&dir, &two, true), "nothing to do the second time");
        assert_eq!(read("mine.bat"), "@echo off\r\nrem my own\r\n");
        assert_eq!(foreign_file(&dir, "MINE", true), Some(dir.join("mine.bat")));
        assert_eq!(foreign_file(&dir, "mine", false), None, "sh doesn't run mine.bat for mine");
        assert_eq!(foreign_file(&dir, "old", true), None);
        assert!(is_ours(&dir.join("old.bat")) && is_ours(&dir.join("old")));
        // The version changes: written again. The command goes: only its own files do.
        let newer = files(&cmds(&[("old", "8.5.6")]), &php, true);
        assert!(sync(&dir, &newer, true) && read("old.bat").contains("8.5.6"));
        assert!(!dir.join("mine").exists());
        assert!(sync(&dir, &[], true));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["envkit", "mine.bat", "php-tool", "php84.bat"]);
    }

    /// The `php84` launchers' own clean-up leaves the user's commands alone, and the other way round.
    #[test]
    fn the_two_kinds_of_launcher_leave_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let own = files(&cmds(&[("php-legacy", "8.2.1")]), &php, true);
        let fixed = [("php84.bat".to_string(), "@echo off\r\n".to_string())];
        assert!(crate::services::php_shims::sync_dir(tmp.path(), &fixed, true) && sync(tmp.path(), &own, true));
        assert!(!crate::services::php_shims::sync_dir(tmp.path(), &fixed, true) && !sync(tmp.path(), &own, true));
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 3);
    }

    #[test]
    fn a_name_from_config_toml_is_checked_again() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "[services.php.commands]\nphp-legacy = \"8.2.1\"\nPHP-LEGACY = \"8.5.6\"\n\"../up\" = \"8.2.1\"\nphp84 = \"8.2.1\"\nnumber = 8\n").unwrap();
        let found = saved(&ConfigStore::open(&path).unwrap());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.eq_ignore_ascii_case("php-legacy"));
    }

    #[test]
    fn a_program_on_the_path_keeps_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(if cfg!(windows) { "tool.cmd" } else { "tool" });
        std::fs::write(&file, "").unwrap();
        let dirs = [tmp.path().to_path_buf()];
        assert_eq!(on_path(&dirs, Path::new("/own"), "tool"), Some(file));
        assert_eq!(on_path(&dirs, tmp.path(), "tool"), None);
        assert_eq!(on_path(&dirs, Path::new("/own"), "other"), None);
        std::fs::write(tmp.path().join("script"), "#!/bin/sh").unwrap();
        assert_eq!(on_path(&dirs, Path::new("/own"), "script"), Some(tmp.path().join("script")));
    }
}
