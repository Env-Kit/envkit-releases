//! Where projects live (Electron's project-roots.ts and install-folder.ts): the primary
//! projects folder plus extra parked roots, normalized so no root repeats or nests in another.

use std::path::{Path, PathBuf};

/// path.resolve: absolute, `.` and `..` folded, no symlinks read.
pub fn absolute(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).map(|p| crate::base::winpath::plain(&p)).unwrap_or_else(|_| p.to_path_buf());
    // path.resolve also drops `.` and `..`.
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The comparison key: resolved, without a trailing separator, case-folded on Windows.
pub fn key(p: &Path) -> String {
    let s = absolute(p).to_string_lossy().trim_end_matches(['/', '\\']).to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// `child` is `parent` or inside it.
pub fn same_or_nested(child: &Path, parent: &Path) -> bool {
    let (c, p) = (key(child), key(parent));
    let sep = std::path::MAIN_SEPARATOR;
    c == p || c.starts_with(&format!("{p}{sep}"))
}

/// Primary + extra roots: extras resolved, deduped, dropped when equal to or inside the
/// primary or inside another extra (the outermost wins).
pub fn resolve(primary: &Path, extra: &[PathBuf]) -> (PathBuf, Vec<PathBuf>) {
    let primary = absolute(primary);
    let mut seen = vec![];
    let mut candidates = vec![];
    for raw in extra.iter().filter(|p| !p.as_os_str().is_empty()) {
        let resolved = absolute(raw);
        if seen.contains(&key(&resolved)) {
            continue;
        }
        seen.push(key(&resolved));
        candidates.push(resolved);
    }
    let kept = candidates.iter().filter(|c| !same_or_nested(c, &primary) && !candidates.iter().any(|o| key(o) != key(c) && same_or_nested(c, o))).cloned().collect();
    (primary, kept)
}

/// The folder an uninstall or update erases: the one holding the running executable.
pub fn install_folder() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(absolute))
}

/// Refuses a projects folder that is the install folder or inside it (#141).
pub fn assert_outside_install(target: &Path, install: Option<&Path>) -> Result<(), String> {
    match install {
        Some(dir) if same_or_nested(target, dir) => Err(format!(
            "{} is inside EnvKit's install folder ({}). Everything there is erased when EnvKit updates or is uninstalled — pick a folder outside it.",
            target.display(),
            dir.display()
        )),
        _ => Ok(()),
    }
}

/// An existing folder (validateProjectRoot).
pub fn validate(dir: &str) -> Result<PathBuf, String> {
    let resolved = absolute(Path::new(dir.trim()));
    match std::fs::metadata(&resolved) {
        Err(_) => Err(format!("Path not found: {}", resolved.display())),
        Ok(m) if !m.is_dir() => Err(format!("Not a folder: {}", resolved.display())),
        Ok(_) => Ok(resolved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_are_deduped_and_never_nest() {
        let d = tempfile::tempdir().unwrap();
        let p = |s: &str| d.path().join(s);
        let (primary, extra) = resolve(&p("main"), &[p("a"), p("a/"), p("a/inner"), p("main/sub"), p("b"), p("x/../b"), PathBuf::new()]);
        assert_eq!(primary, absolute(&p("main")));
        assert_eq!(extra, vec![absolute(&p("a")), absolute(&p("b"))]);
        assert!(same_or_nested(&p("a/inner"), &p("a")) && !same_or_nested(&p("ab"), &p("a")));
    }

    #[test]
    fn install_folder_and_validation() {
        let d = tempfile::tempdir().unwrap();
        assert!(assert_outside_install(&d.path().join("app/www"), Some(&d.path().join("app"))).unwrap_err().contains("is inside EnvKit's install folder"));
        assert!(assert_outside_install(&d.path().join("www"), Some(&d.path().join("app"))).is_ok());
        assert!(validate(&d.path().join("nope").to_string_lossy()).unwrap_err().starts_with("Path not found: "));
        std::fs::write(d.path().join("f"), "").unwrap();
        assert!(validate(&d.path().join("f").to_string_lossy()).unwrap_err().starts_with("Not a folder: "));
        assert_eq!(validate(&d.path().to_string_lossy()).unwrap(), absolute(d.path()));
    }
}
