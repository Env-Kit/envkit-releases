//! A site's env files (`.env`, `.env.example`, `.env.<name>`), as the Electron app's Site → Env
//! editor reads and writes them (src/engine/site-commands.ts). Only names matching
//! `^\.env(\.[A-Za-z][\w-]*)?$`, only directly in the site root. Before a write the old file
//! is copied to `<data>/env-backups/<site>/<file>.bkp.<ms>`, outside the project, so secrets
//! never land in the repo; a real git repo also gets `.env.bkp*` in its .gitignore, for the
//! backups older builds left in the working tree.

use std::path::{Path, PathBuf};

fn valid_name(file: &str) -> bool {
    let Some(rest) = file.strip_prefix(".env") else { return false };
    if rest.is_empty() {
        return true;
    }
    let Some(suffix) = rest.strip_prefix('.') else { return false };
    let mut chars = suffix.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The env files to offer: `.env` and `.env.example` always, plus any others present.
pub fn list(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = vec![".env".into(), ".env.example".into()];
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) && valid_name(&name) && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn resolve(root: &Path, file: &str) -> Result<PathBuf, String> {
    if !valid_name(file) {
        return Err("Invalid env file name".into());
    }
    // A valid name has no separators, so it can only sit directly in the root.
    Ok(root.join(file))
}

/// The file's text, or "" when it doesn't exist yet.
pub fn read(root: &Path, file: &str) -> Result<String, String> {
    let p = resolve(root, file)?;
    match std::fs::read_to_string(&p) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}{}", p.display(), mac_privacy_note(&e, cfg!(target_os = "macos")))),
    }
}

/// What to do when macOS privacy protection keeps EnvKit out of a folder: reading a file in
/// Documents, Desktop, Downloads, iCloud Drive or another volume fails with EPERM ("Operation
/// not permitted (os error 1)") until the user allows it. Empty elsewhere and for any other error.
pub(crate) fn mac_privacy_note(e: &std::io::Error, macos: bool) -> &'static str {
    if macos && e.raw_os_error() == Some(1) {
        MAC_PRIVACY_NOTE
    } else {
        ""
    }
}

pub(crate) const MAC_PRIVACY_NOTE: &str = ". macOS keeps EnvKit out of this folder until you allow it: System Settings → Privacy & Security → Files and Folders (or Full Disk Access) → EnvKit, then try again.";

/// Writes the file; returns its path and the backup made of the previous contents (if any).
pub fn write(root: &Path, data_root: &Path, site: &str, file: &str, content: &str) -> Result<(PathBuf, Option<PathBuf>), String> {
    let p = resolve(root, file)?;
    let mut backup = None;
    if p.exists() {
        let slug: String = site.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
        let dir = data_root.join("env-backups").join(if slug.is_empty() { "site".into() } else { slug });
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let b = dir.join(format!("{file}.bkp.{ms}"));
        std::fs::copy(&p, &b).map_err(|e| format!("{}: {e}", b.display()))?;
        backup = Some(b);
    }
    ignore_backups(root);
    std::fs::write(&p, content).map_err(|e| format!("{}: {e}{}", p.display(), mac_privacy_note(&e, cfg!(target_os = "macos"))))?;
    Ok((p, backup))
}

/// `.git` as a folder, or a `gitdir:` file (worktrees, submodules).
pub(crate) fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    let meta = std::fs::metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:"))?;
    Some(root.join(line.trim()))
}

/// A git ignore file's text as it may be appended to: "" when it does not exist, read lossily
/// otherwise. None (skip, noted once per file) when it can't be read, or isn't plain 8-bit
/// text (a UTF-16 BOM or NULs: appending UTF-8 there would corrupt it for git).
pub(crate) fn ignore_file_text(path: &Path) -> Option<String> {
    static NOTED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = std::sync::OnceLock::new();
    let note = |why: String| {
        if NOTED.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf()) {
            tracing::warn!("{}: {why}; EnvKit leaves it alone", path.display());
        }
    };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(String::new()),
        Err(e) => {
            note(format!("can't be read ({e})"));
            return None;
        }
    };
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) || bytes.contains(&0) {
        note("not plain UTF-8 text (UTF-16 or NUL bytes)".into());
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Best effort, as Electron's ensurePatternIgnored: never while a clone or checkout is
/// in progress (no index yet, or index.lock held), never twice.
fn ignore_backups(root: &Path) {
    let Some(git) = git_dir(root) else { return };
    if !git.join("index").exists() || git.join("index.lock").exists() {
        return;
    }
    let gi = root.join(".gitignore");
    let Some(existing) = ignore_file_text(&gi) else { return };
    if existing.lines().any(|l| matches!(l.trim(), ".env.bkp" | ".env.bkp*")) {
        return;
    }
    let prefix = if !existing.is_empty() && !existing.ends_with('\n') { "\n" } else { "" };
    let block = format!("{prefix}\n# EnvKit — never commit .env backups (they contain secrets)\n.env.bkp*\n");
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&gi) {
        let _ = f.write_all(block.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "~/Documents/my new project/.env: Operation not
    /// permitted (os error 1)" on Site → Env. Now it says where macOS lets EnvKit in.
    #[test]
    fn a_folder_macos_keeps_envkit_out_of_says_where_to_allow_it() {
        let eperm = std::io::Error::from_raw_os_error(1);
        let shown = format!("Error occurred in handler for 'envkit:sites:envRead': Error: /Users/u/Documents/x/.env: Operation not permitted (os error 1){}", mac_privacy_note(&eperm, true));
        assert!(shown.contains("Privacy & Security → Files and Folders"), "{shown}");
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert_eq!(mac_privacy_note(&eperm, false), "", "not on Windows or Linux");
        assert_eq!(mac_privacy_note(&std::io::Error::from_raw_os_error(13), true), "", "EACCES is a permission, not privacy protection");
    }

    #[test]
    fn names_follow_electrons_pattern() {
        for ok in [".env", ".env.example", ".env.testing", ".env.local-dev", ".env.a_b"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["env", ".env.", ".env.1x", ".envx", "../.env", ".env/../x", ".env.a/b", ".env.a.b", "/etc/.env", ".env.bkp.123"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn lists_reads_and_writes_with_a_backup_outside_the_project() {
        let d = tempfile::tempdir().unwrap();
        let (root, data) = (d.path().join("shop"), d.path().join("data"));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/index"), "").unwrap();
        std::fs::write(root.join(".env.testing"), "A=1").unwrap();
        std::fs::write(root.join(".env.bkp.1"), "old").unwrap();
        std::fs::create_dir(root.join(".env.dir")).unwrap();
        assert_eq!(list(&root), [".env", ".env.example", ".env.testing"]);
        assert_eq!(read(&root, ".env").unwrap(), "");
        assert!(read(&root, "../secret").is_err());

        let (p, backup) = write(&root, &data, "shop", ".env", "APP_KEY=x\n").unwrap();
        assert_eq!((p, backup), (root.join(".env"), None));
        let (_, backup) = write(&root, &data, "shop", ".env", "APP_KEY=y\n").unwrap();
        let backup = backup.unwrap();
        assert!(backup.starts_with(data.join("env-backups/shop")), "{}", backup.display());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "APP_KEY=x\n");
        assert_eq!(read(&root, ".env").unwrap(), "APP_KEY=y\n");
        // The .gitignore rule is added once.
        let gi = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert_eq!(gi.matches(".env.bkp*").count(), 1, "{gi}");
        assert!(write(&root, &data, "shop", ".env/../../x", "").is_err());
    }

    #[test]
    fn a_repo_mid_clone_is_not_touched() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("cloning");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        write(&root, d.path(), "cloning", ".env", "X=1").unwrap();
        assert!(!root.join(".gitignore").exists());
    }

    #[test]
    fn a_utf16_or_unreadable_gitignore_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("repo");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/index"), "").unwrap();
        let utf16 = [0xFFu8, 0xFE, b'v', 0, b'\n', 0];
        std::fs::write(root.join(".gitignore"), utf16).unwrap();
        ignore_backups(&root);
        assert_eq!(std::fs::read(root.join(".gitignore")).unwrap(), utf16, "never appended to");
        // A folder where the file should be: can't be read, so skipped (not treated as empty).
        std::fs::remove_file(root.join(".gitignore")).unwrap();
        std::fs::create_dir_all(root.join(".gitignore")).unwrap();
        assert_eq!(ignore_file_text(&root.join(".gitignore")), None);
        ignore_backups(&root);
        assert!(root.join(".gitignore").is_dir());
        // Missing is empty; a stray invalid byte is read lossily.
        assert_eq!(ignore_file_text(&root.join("none")), Some(String::new()));
        std::fs::write(root.join("x"), [b'a', 0x92, b'\n']).unwrap();
        assert_eq!(ignore_file_text(&root.join("x")).unwrap(), "a\u{FFFD}\n");
    }
}
