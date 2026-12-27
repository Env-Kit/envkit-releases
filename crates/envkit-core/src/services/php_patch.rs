//! Electron's php-patch-update.ts (#153): "Update to PHP <newer patch>" moves an installed PHP
//! to a newer release of the same branch without losing its php.ini or the extension files the
//! user added. Here php.ini lives in `conf/php[-<ver>]`, not in the version folder, so the carry
//! re-roots paths that point into the old version folder and copies missing ext files.
use std::path::Path;

fn parts(v: &str, installed: bool) -> Option<(u32, u32, u32)> {
    let v = v.trim();
    // The installed side may carry a windows.php.net rebuild suffix (`8.4.27-1`).
    let v = if installed { v.split_once('-').filter(|(_, r)| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())).map(|(a, _)| a).unwrap_or(v) } else { v };
    let mut it = v.split('.');
    let num = |s: Option<&str>| s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok());
    let r = (num(it.next())?, num(it.next())?, num(it.next())?);
    it.next().is_none().then_some(r)
}

/// planPhpPatchUpdate: the branch (`8.4`) of an update from one installed PHP to a newer patch.
pub fn plan(from: &str, to: &str) -> Result<String, String> {
    let (a, b) = (parts(from, true), parts(to, false));
    let (Some(a), Some(b)) = (a, b) else {
        return Err(format!("Not a PHP release version: {}", if a.is_none() { from } else { to }));
    };
    if (a.0, a.1) != (b.0, b.1) {
        return Err(format!("PHP {to} is not on the {}.{} branch of PHP {from}", a.0, a.1));
    }
    if b.2 <= a.2 {
        return Err(format!("PHP {to} is not newer than PHP {from}"));
    }
    Ok(format!("{}.{}", a.0, a.1))
}

/// Every spelling of `root` a php.ini may hold: native, forward slashes, backslashes.
fn spellings(root: &str) -> Vec<String> {
    let mut v = vec![root.to_string(), root.replace('\\', "/"), root.replace('/', "\\")];
    v.dedup();
    v.sort();
    v.dedup();
    v
}

/// php.ini text with every path into `old_root` pointed at `new_root` (a forward-slash
/// spelling stays forward-slash).
pub fn reroot(content: &str, old_root: &Path, new_root: &Path) -> String {
    let target = new_root.to_string_lossy();
    let mut out = content.to_string();
    for s in spellings(&old_root.to_string_lossy()) {
        let replacement = if s.contains('/') && !s.contains('\\') { target.replace('\\', "/") } else { target.to_string() };
        out = out.replace(&s, &replacement);
    }
    out
}

/// The extension files (.dll/.so) in `old_ext` that `new_ext` lacks, copied over. Same branch
/// = same extension ABI, so a user-added one still loads.
pub fn carry_extensions(old_ext: &Path, new_ext: &Path) -> Result<Vec<String>, String> {
    let mut carried = vec![];
    let (Ok(rd), true) = (std::fs::read_dir(old_ext), new_ext.is_dir()) else { return Ok(carried) };
    let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect();
    names.sort();
    for name in names {
        let lower = name.to_lowercase();
        if !(lower.ends_with(".dll") || lower.ends_with(".so")) || new_ext.join(&name).exists() {
            continue;
        }
        std::fs::copy(old_ext.join(&name), new_ext.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        carried.push(name);
    }
    Ok(carried)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_reroots_and_carries_like_electron() {
        assert_eq!(plan("8.4.20", "8.4.27"), Ok("8.4".into()));
        assert_eq!(plan("8.4.27-1", "8.4.28"), Ok("8.4".into()));
        assert_eq!(plan("8.4.x", "8.4.27"), Err("Not a PHP release version: 8.4.x".into()));
        assert_eq!(plan("8.4.20", "8.4.27-1"), Err("Not a PHP release version: 8.4.27-1".into()));
        assert_eq!(plan("8.3.36", "8.4.27"), Err("PHP 8.4.27 is not on the 8.3 branch of PHP 8.3.36".into()));
        assert_eq!(plan("8.4.27", "8.4.27"), Err("PHP 8.4.27 is not newer than PHP 8.4.27".into()));

        let ini = "zend_extension=\"C:/d/services/php/8.4.20/ext/php_xdebug.dll\"\nx=C:\\d\\services\\php\\8.4.20\\ext\nkeep=C:/d/services/php/8.4.2/\n";
        let out = reroot(ini, Path::new("C:\\d\\services\\php\\8.4.20"), Path::new("C:\\d\\services\\php\\8.4.27"));
        assert_eq!(out, "zend_extension=\"C:/d/services/php/8.4.27/ext/php_xdebug.dll\"\nx=C:\\d\\services\\php\\8.4.27\\ext\nkeep=C:/d/services/php/8.4.2/\n");
        let unix = reroot("a=/d/php/8.4.20/ext/x.so\n", Path::new("/d/php/8.4.20"), Path::new("/d/php/8.4.27"));
        assert_eq!(unix, "a=/d/php/8.4.27/ext/x.so\n");

        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("old"), t.path().join("new"));
        std::fs::create_dir_all(&old).unwrap();
        for f in ["a.so", "b.dll", "c.txt", "d.so"] {
            std::fs::write(old.join(f), f).unwrap();
        }
        assert_eq!(carry_extensions(&old, &new).unwrap(), Vec::<String>::new(), "no new ext folder, nothing copied");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("d.so"), "theirs").unwrap();
        assert_eq!(carry_extensions(&old, &new).unwrap(), vec!["a.so", "b.dll"]);
        assert_eq!(std::fs::read_to_string(new.join("d.so")).unwrap(), "theirs");
    }
}
