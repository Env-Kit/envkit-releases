//! Remote (POSIX) paths as the SFTP panel uses them. They travel as SFTP protocol fields, never
//! through a shell; `shell_quote` is only for the one place a path is typed into the terminal
//! ("Open terminal here").

/// `/a/b/../c/./d` → `/a/c/d`; repeated and trailing slashes dropped; `..` above `/` stays at
/// `/`. A relative path is kept relative (`a/../b` → `b`).
pub fn normalize(path: &str) -> String {
    let abs = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let body = parts.join("/");
    match (abs, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// `name` inside `dir` (an absolute `name` stands for itself).
pub fn join(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return normalize(name);
    }
    normalize(&format!("{}/{name}", dir.trim_end_matches('/')))
}

/// The folder above `path`; None for `/`.
pub fn parent(path: &str) -> Option<String> {
    let n = normalize(path);
    if n == "/" || n == "." {
        return None;
    }
    match n.rfind('/') {
        Some(0) => Some("/".into()),
        Some(i) => Some(n[..i].to_string()),
        None => Some(".".into()),
    }
}

/// The last segment of `path`.
pub fn base_name(path: &str) -> String {
    let n = normalize(path);
    n.rsplit('/').next().unwrap_or_default().to_string()
}

/// A file or folder name the panel may create or rename to: not empty, not `.`/`..`, no `/` or
/// NUL, at most 255 bytes.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && name.len() <= 255 && !name.contains(['/', '\0'])
}

/// Folders a recursive delete never starts on without the path typed back: `/`, the usual
/// system roots, and the account's home.
pub fn is_protected(path: &str, home: Option<&str>) -> bool {
    let n = normalize(path);
    const ROOTS: &[&str] = &["/", "/home", "/etc", "/var", "/usr", "/root", "/bin", "/sbin", "/lib", "/boot", "/opt", "/srv", "/proc", "/sys", "/dev"];
    ROOTS.contains(&n.as_str()) || home.is_some_and(|h| normalize(h) == n)
}

/// A POSIX shell single-quoted word.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A local file name for a downloaded remote file: the remote base name with the characters
/// Windows refuses replaced (the panel still asks for the place in a Save dialog).
pub fn local_file_name(remote: &str) -> String {
    let base = base_name(remote);
    let clean: String = base.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim_end_matches(['.', ' ']).to_string();
    if clean.is_empty() {
        "download".into()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_cases() {
        assert_eq!(normalize("/a/b/../c/./d/"), "/a/c/d");
        assert_eq!(normalize("//srv//envkit"), "/srv/envkit");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize("a/../b"), "b");
        assert_eq!(normalize("../x"), "../x");
        assert_eq!(normalize(""), ".");
    }

    #[test]
    fn join_parent_base() {
        assert_eq!(join("/srv/envkit/", "shop"), "/srv/envkit/shop");
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/srv", "/etc"), "/etc");
        assert_eq!(join("/srv/a", ".."), "/srv");
        assert_eq!(parent("/srv/envkit"), Some("/srv".into()));
        assert_eq!(parent("/srv"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert_eq!(base_name("/srv/envkit/shop/"), "shop");
        assert_eq!(base_name("/"), "");
    }

    #[test]
    fn names() {
        assert!(valid_name("storage-backup.tar.gz"));
        assert!(valid_name(".env"));
        assert!(valid_name("a b"));
        for bad in ["", ".", "..", "a/b", "a\0b"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(!valid_name(&"x".repeat(256)));
    }

    #[test]
    fn protected_paths() {
        assert!(is_protected("/", None));
        assert!(is_protected("/etc/", None));
        assert!(is_protected("/home/../usr", None));
        assert!(is_protected("/home/deploy", Some("/home/deploy/")));
        assert!(!is_protected("/srv/envkit/shop", Some("/root")));
        assert!(!is_protected("/etc/nginx", None));
    }

    #[test]
    fn quoting_and_local_names() {
        assert_eq!(shell_quote("/srv/it's here"), r"'/srv/it'\''s here'");
        assert_eq!(local_file_name("/var/log/a:b?.log"), "a_b_.log");
        assert_eq!(local_file_name("/x/..."), "download");
    }
}
