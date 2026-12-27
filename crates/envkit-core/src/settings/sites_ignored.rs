//! Removed-site tombstones, `sites-ignored.json` next to `sites.json` (Electron's
//! engine/sites-registry.ts loadIgnoredRoots / addIgnoredRoot / removeIgnoredRoot). Removing a
//! site keeps its folder, so the Electron app's auto-park scan of the projects folder would
//! register it again; the removed root is remembered here and auto-park skips it. A deliberate
//! add (link, create, import) clears it. This build's auto-park (auto_park.rs) skips these roots
//! too, and the file is the Electron app's own, so going back to it never brings a removed site back.
//!
//! Format: `JSON.stringify(roots, null, 2)`, a list of `path.resolve`d folders. Entries that are
//! not strings are dropped when the list is rewritten, as Electron does; nothing is written
//! unless the list changes.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// `<dir of sites.json>/sites-ignored.json`.
pub fn file_for(sites_json: &Path) -> PathBuf {
    sites_json.with_file_name("sites-ignored.json")
}

/// loadIgnoredRoots: the string entries, or none when the file is missing or not a list.
pub fn load(file: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(list)) => list.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => vec![],
    }
}

/// [`load`] for a change: a file that is there and isn't a list is not written over.
fn load_to_change(file: &Path) -> Result<Vec<String>, String> {
    let list: Vec<Value> = crate::base::atomic::read_json_to_change(file)?;
    Ok(list.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
}

fn save(file: &Path, roots: &[String]) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(roots).map_err(|e| e.to_string())?;
    std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
}

/// path.resolve as a string (the form Electron stores).
fn resolved(root: &Path) -> String {
    crate::settings::project_roots::absolute(root).to_string_lossy().into_owned()
}

/// normalizeRootKey: `path.resolve(root).toLowerCase()` (on every OS, as Electron compares).
fn key(root: &str) -> String {
    resolved(Path::new(root)).to_lowercase()
}

/// addIgnoredRoot: appends the resolved folder unless it is already listed.
pub fn add(file: &Path, root: &Path) -> Result<(), String> {
    let r = resolved(root);
    let mut roots = load_to_change(file)?;
    if roots.iter().any(|x| key(x) == key(&r)) {
        return Ok(());
    }
    roots.push(r);
    save(file, &roots)
}

/// removeIgnoredRoot: drops every entry for the folder; writes only when one was there.
pub fn remove(file: &Path, root: &Path) -> Result<(), String> {
    let k = key(&root.to_string_lossy());
    let roots = load_to_change(file)?;
    let kept: Vec<String> = roots.iter().filter(|x| key(x) != k).cloned().collect();
    if kept.len() == roots.len() {
        return Ok(());
    }
    save(file, &kept)
}

/// isIgnoredRoot.
pub fn contains(file: &Path, root: &Path) -> bool {
    let k = key(&root.to_string_lossy());
    load(file).iter().any(|x| key(x) == k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_remove_and_case() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("sites-ignored.json");
        let a = d.path().join("Shop");
        add(&f, &a).unwrap();
        add(&f, &d.path().join("shop")).unwrap();
        assert_eq!(load(&f), vec![a.to_string_lossy().into_owned()]);
        assert!(contains(&f, &d.path().join("SHOP")));
        // A no-op remove writes nothing.
        let before = std::fs::metadata(&f).unwrap().modified().unwrap();
        remove(&f, &d.path().join("other")).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().modified().unwrap(), before);
        remove(&f, &a).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[]");
    }

    #[test]
    fn odd_files_read_as_electron_does() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("sites-ignored.json");
        assert!(load(&f).is_empty());
        std::fs::write(&f, "{\"a\":1}").unwrap();
        assert!(load(&f).is_empty());
        std::fs::write(&f, "[\"/x\", 3, null]").unwrap();
        assert_eq!(load(&f), vec!["/x".to_string()]);
        std::fs::write(&f, "[nope").unwrap();
        assert!(load(&f).is_empty());
    }

    #[test]
    fn unreadable_ignored_sites_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("sites-ignored.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        add(&file, &d.path().join("shop")).unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }
}
