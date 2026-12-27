//! Node's `path.win32` (and `path.posix`) string semantics, on every OS.
//!
//! The XAMPP and WampServer importers (`src/engine/xampp.ts`, `wamp.ts`) parse
//! Apache configs written with Windows paths, and their Electron tests pass
//! `path.win32` explicitly so they run on any machine. `std::path` follows the
//! HOST's rules (on macOS `C:\xampp` is one relative file name), so this module
//! reimplements the parts of Node's path module the importers use, on plain
//! strings: [`normalize`], [`resolve`], [`join`], [`dirname`], [`basename`],
//! [`is_absolute`] and a case-insensitive [`same_path`].
//!
//! [`PathApi`] picks the flavour at run time: `Win32` for config parsing that
//! must behave the same everywhere, `Posix` for Node's `path.posix`, and
//! [`PathApi::native`] for the host (what Electron's plain `path` is). Results
//! are strings so they match the JSON the Electron app sends to the UI.
//!
//! Faithful to Node in the details the importers rely on: the drive letter's
//! case is kept (`c:\wamp64` stays lower-case), a rooted path without a drive
//! (`\xampp\htdocs`) takes the drive of the path it is resolved against,
//! `resolve` drops trailing separators while `normalize` keeps one, and an
//! unresolvable relative path falls back to the process's working directory.

use std::path::{Path, PathBuf};

/// `p` without the `\\?\` that `canonicalize` puts before a Windows path: many programs don't
/// take it, and such a path never equals the usual one. Volume and device paths stay.
pub fn plain(p: &Path) -> PathBuf {
    let Some(s) = p.to_str() else { return p.to_path_buf() };
    if let Some(share) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(is_drive_letter) && rest[1..].starts_with(':') => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// `canonicalize` with a [`plain`] result: links, short names and case resolved. Of a path that
/// isn't there yet, the part that is.
pub fn real(p: &Path) -> PathBuf {
    let abs = crate::settings::project_roots::absolute(p);
    abs.ancestors()
        .find_map(|a| Some(plain(&std::fs::canonicalize(a).ok()?).join(abs.strip_prefix(a).ok()?)))
        .map(|p| p.components().collect())
        .unwrap_or(abs)
}

/// Node's `path.win32.sep`.
pub const SEP: char = '\\';

/// `\` or `/`: both separate on Windows.
pub fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

fn is_drive_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
}

/// `(device, root_end, is_absolute)` of a win32 path: `C:` / `\\server\share`
/// / ``, where the root ends (byte index), and whether it has a root.
fn parse_root(p: &str) -> (String, usize, bool) {
    let chars: Vec<char> = p.chars().collect();
    if chars.is_empty() {
        return (String::new(), 0, false);
    }
    if chars.len() == 1 {
        return if is_sep(chars[0]) { (String::new(), 1, true) } else { (String::new(), 0, false) };
    }
    if is_sep(chars[0]) {
        if is_sep(chars[1]) {
            // UNC: \\server\share[\...]
            let mut j = 2;
            let server_start = j;
            while j < chars.len() && !is_sep(chars[j]) {
                j += 1;
            }
            if j < chars.len() && j != server_start {
                let server: String = chars[server_start..j].iter().collect();
                while j < chars.len() && is_sep(chars[j]) {
                    j += 1;
                }
                let share_start = j;
                while j < chars.len() && !is_sep(chars[j]) {
                    j += 1;
                }
                if j != share_start {
                    let share: String = chars[share_start..j].iter().collect();
                    let device = format!("\\\\{server}\\{share}");
                    // root_end in bytes: everything up to j (ASCII separators).
                    let consumed: String = chars[..j].iter().collect();
                    let mut end = consumed.len();
                    if j < chars.len() {
                        end += 1; // the separator after the share
                    }
                    return (device, end, true);
                }
            }
        }
        return (String::new(), 1, true);
    }
    if is_drive_letter(chars[0]) && chars[1] == ':' {
        let device: String = chars[..2].iter().collect();
        if chars.len() > 2 && is_sep(chars[2]) {
            return (device, 3, true);
        }
        return (device, 2, false);
    }
    (String::new(), 0, false)
}

/// Node's `normalizeString`: collapse `.`/`..`/empty segments of a tail.
fn normalize_segments(tail: &str, allow_above_root: bool, sep: char, is_separator: fn(char) -> bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in tail.split(is_separator) {
        match seg {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if allow_above_root {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    out.join(&sep.to_string())
}

/// `path.win32.normalize`.
pub fn normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let (device, root_end, absolute) = parse_root(p);
    let rest = &p[root_end..];
    let mut tail = normalize_segments(rest, !absolute, SEP, is_sep);
    if tail.is_empty() && !absolute {
        tail = ".".into();
    }
    if !tail.is_empty() && p.ends_with(is_sep) {
        tail.push(SEP);
    }
    if absolute {
        format!("{device}{SEP}{tail}")
    } else {
        format!("{device}{tail}")
    }
}

/// `path.win32.isAbsolute`.
pub fn is_absolute(p: &str) -> bool {
    parse_root(p).2
}

/// `path.win32.join`: the non-empty parts joined with `\`, normalized.
pub fn join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if kept.is_empty() {
        return ".".into();
    }
    normalize(&kept.join("\\"))
}

fn cwd_string() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `path.win32.resolve`: right to left until the result has a drive and a
/// root; a different drive's paths are skipped, the working directory fills in
/// what is still missing. No trailing separator (except on a bare root).
pub fn resolve(parts: &[&str]) -> String {
    let mut resolved_device = String::new();
    let mut resolved_tail = String::new();
    let mut resolved_absolute = false;
    let cwd = cwd_string();
    let mut i = parts.len() as isize - 1;
    while i >= -1 {
        let path: String = if i >= 0 {
            parts[i as usize].to_string()
        } else if resolved_device.is_empty() {
            cwd.clone()
        } else {
            // Node: the per-drive cwd, else the drive's root.
            let (cwd_device, _, _) = parse_root(&cwd);
            if cwd_device.to_lowercase() == resolved_device.to_lowercase() {
                cwd.clone()
            } else {
                format!("{resolved_device}\\")
            }
        };
        i -= 1;
        if path.is_empty() {
            continue;
        }
        let (device, root_end, absolute) = parse_root(&path);
        if !device.is_empty() {
            if !resolved_device.is_empty() {
                if device.to_lowercase() != resolved_device.to_lowercase() {
                    continue;
                }
            } else {
                resolved_device = device;
            }
        }
        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            resolved_tail = format!("{}\\{}", &path[root_end..], resolved_tail);
            resolved_absolute = absolute;
            if absolute && !resolved_device.is_empty() {
                break;
            }
        }
    }
    let tail = normalize_segments(&resolved_tail, !resolved_absolute, SEP, is_sep);
    if resolved_absolute {
        format!("{resolved_device}\\{tail}")
    } else {
        let out = format!("{resolved_device}{tail}");
        if out.is_empty() {
            ".".into()
        } else {
            out
        }
    }
}

/// `path.win32.dirname`: `C:\xampp\apache` → `C:\xampp`, `C:\xampp` → `C:\`.
pub fn dirname(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let (_, root_end, _) = parse_root(p);
    let mut end = p.len();
    while end > root_end && p[..end].ends_with(is_sep) {
        end -= 1;
    }
    let body = &p[..end];
    match body[root_end..].rfind(is_sep) {
        Some(idx) => {
            let mut cut = root_end + idx;
            // `C:\a\\b` → `C:\a`: drop the whole separator run.
            while cut > root_end && body[..cut].ends_with(is_sep) {
                cut -= 1;
            }
            body[..cut.max(root_end)].to_string()
        }
        None if root_end == 0 => ".".into(),
        None => p[..root_end].to_string(),
    }
}

/// `path.win32.basename`: the last segment, trailing separators ignored.
pub fn basename(p: &str) -> String {
    let (_, root_end, _) = parse_root(p);
    let rest = p[root_end..].trim_end_matches(is_sep);
    match rest.rfind(is_sep) {
        Some(idx) => rest[idx + 1..].to_string(),
        None => rest.to_string(),
    }
}

/// Windows paths ignore case: `C:\XAMPP\htdocs\` and `c:/xampp/htdocs` are one.
pub fn same_path(a: &str, b: &str) -> bool {
    resolve(&[a]).to_lowercase() == resolve(&[b]).to_lowercase()
}

/// Case-insensitive equality for two already-normalized strings.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Node's `path.posix`, for [`PathApi::Posix`].
pub mod posix {
    fn is_sep(c: char) -> bool {
        c == '/'
    }

    pub fn is_absolute(p: &str) -> bool {
        p.starts_with('/')
    }

    pub fn normalize(p: &str) -> String {
        if p.is_empty() {
            return ".".into();
        }
        let absolute = is_absolute(p);
        let mut tail = super::normalize_segments(p, !absolute, '/', is_sep);
        if tail.is_empty() && !absolute {
            tail = ".".into();
        }
        if !tail.is_empty() && p.ends_with('/') {
            tail.push('/');
        }
        if absolute {
            format!("/{tail}")
        } else {
            tail
        }
    }

    pub fn join(parts: &[&str]) -> String {
        let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
        if kept.is_empty() {
            return ".".into();
        }
        normalize(&kept.join("/"))
    }

    pub fn resolve(parts: &[&str]) -> String {
        let mut resolved = String::new();
        let mut absolute = false;
        let cwd = super::cwd_string();
        let mut i = parts.len() as isize - 1;
        while i >= -1 && !absolute {
            let path = if i >= 0 { parts[i as usize] } else { cwd.as_str() };
            i -= 1;
            if path.is_empty() {
                continue;
            }
            resolved = format!("{path}/{resolved}");
            absolute = is_absolute(path);
        }
        let tail = super::normalize_segments(&resolved, !absolute, '/', is_sep);
        if absolute {
            format!("/{tail}")
        } else if tail.is_empty() {
            ".".into()
        } else {
            tail
        }
    }

    pub fn dirname(p: &str) -> String {
        if p.is_empty() {
            return ".".into();
        }
        let root_end = usize::from(is_absolute(p));
        let body = p.trim_end_matches('/');
        if body.is_empty() {
            return "/".into();
        }
        match body.rfind('/') {
            Some(idx) => {
                let cut = body[..idx].trim_end_matches('/').len();
                if cut < root_end {
                    "/".into()
                } else {
                    body[..cut].to_string()
                }
            }
            None => ".".into(),
        }
    }

    pub fn basename(p: &str) -> String {
        let rest = p.trim_end_matches('/');
        match rest.rfind('/') {
            Some(idx) => rest[idx + 1..].to_string(),
            None => rest.to_string(),
        }
    }
}

/// Which of Node's path flavours a function follows (`pathApi` in the TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathApi {
    Win32,
    Posix,
}

impl PathApi {
    /// The host's flavour: what Electron's plain `path` module is.
    pub fn native() -> Self {
        if cfg!(windows) {
            PathApi::Win32
        } else {
            PathApi::Posix
        }
    }

    pub fn sep(self) -> char {
        match self {
            PathApi::Win32 => SEP,
            PathApi::Posix => '/',
        }
    }

    pub fn is_win32(self) -> bool {
        self == PathApi::Win32
    }

    pub fn join(self, parts: &[&str]) -> String {
        match self {
            PathApi::Win32 => join(parts),
            PathApi::Posix => posix::join(parts),
        }
    }

    pub fn resolve(self, parts: &[&str]) -> String {
        match self {
            PathApi::Win32 => resolve(parts),
            PathApi::Posix => posix::resolve(parts),
        }
    }

    pub fn normalize(self, p: &str) -> String {
        match self {
            PathApi::Win32 => normalize(p),
            PathApi::Posix => posix::normalize(p),
        }
    }

    pub fn dirname(self, p: &str) -> String {
        match self {
            PathApi::Win32 => dirname(p),
            PathApi::Posix => posix::dirname(p),
        }
    }

    pub fn basename(self, p: &str) -> String {
        match self {
            PathApi::Win32 => basename(p),
            PathApi::Posix => posix::basename(p),
        }
    }

    pub fn is_absolute(self, p: &str) -> bool {
        match self {
            PathApi::Win32 => is_absolute(p),
            PathApi::Posix => posix::is_absolute(p),
        }
    }

    /// Every `\` and `/` swapped for this flavour's separator.
    pub fn to_sep(self, p: &str) -> String {
        let sep = self.sep();
        p.chars().map(|c| if is_sep(c) { sep } else { c }).collect()
    }

    /// Node's `rel === '' || (!rel.startsWith('..') && !isAbsolute(rel))` with
    /// `rel = path.relative(parent, child)`: `child` is `parent` or inside it.
    /// Windows compares case-insensitively, as `path.win32.relative` does.
    pub fn is_inside(self, child: &str, parent: &str) -> bool {
        let (c, p) = (self.resolve(&[child]), self.resolve(&[parent]));
        let (c, p) = if self.is_win32() { (c.to_lowercase(), p.to_lowercase()) } else { (c, p) };
        let split = |s: &str| -> Vec<String> {
            s.split(is_sep_for(self)).filter(|seg| !seg.is_empty()).map(str::to_string).collect()
        };
        let (cs, ps) = (split(&c), split(&p));
        if self.is_win32() {
            // Different drives: relative() returns the absolute target.
            let (cd, _, _) = parse_root(&c);
            let (pd, _, _) = parse_root(&p);
            if cd != pd {
                return false;
            }
        }
        if cs.len() < ps.len() || cs[..ps.len()] != ps[..] {
            return false;
        }
        match cs.get(ps.len()) {
            None => true,
            Some(first) => !first.starts_with(".."),
        }
    }
}

fn is_sep_for(api: PathApi) -> fn(char) -> bool {
    match api {
        PathApi::Win32 => is_sep,
        PathApi::Posix => |c| c == '/',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_keeps_drive_case_and_drops_trailing_separator() {
        assert_eq!(resolve(&["C:\\xampp\\apache", "C:\\xampp\\htdocs\\shop"]), "C:\\xampp\\htdocs\\shop");
        assert_eq!(resolve(&["C:\\xampp\\apache", "C:/xampp/htdocs/"]), "C:\\xampp\\htdocs");
        assert_eq!(resolve(&["C:\\wamp64\\bin", "c:/wamp64/www/blog"]), "c:\\wamp64\\www\\blog");
        assert_eq!(resolve(&["C:\\"]), "C:\\");
    }

    #[test]
    fn resolve_relative_and_rooted_against_base() {
        assert_eq!(resolve(&["C:\\xampp\\apache", "htdocs\\app"]), "C:\\xampp\\apache\\htdocs\\app");
        // A drive-less rooted path takes the base's drive.
        assert_eq!(resolve(&["C:\\xampp\\apache", "\\xampp\\htdocs\\legacy"]), "C:\\xampp\\htdocs\\legacy");
        assert_eq!(resolve(&["D:\\a", "..\\b\\.\\c"]), "D:\\b\\c");
        assert_eq!(resolve(&["D:\\a", "E:\\x", "y"]), "E:\\x\\y");
    }

    #[test]
    fn resolve_unc() {
        assert_eq!(resolve(&["\\\\srv\\share\\dir\\..\\x"]), "\\\\srv\\share\\x");
    }

    #[test]
    fn normalize_and_join() {
        assert_eq!(normalize("C:/a//b/./c/../d/"), "C:\\a\\b\\d\\");
        assert_eq!(normalize("a/../.."), "..");
        assert_eq!(normalize(""), ".");
        assert_eq!(join(&["C:\\xampp", "htdocs", "shop"]), "C:\\xampp\\htdocs\\shop");
        assert_eq!(join(&["C:\\xampp\\", "", "/htdocs"]), "C:\\xampp\\htdocs");
        assert_eq!(join(&[]), ".");
    }

    #[test]
    fn dirname_and_basename() {
        assert_eq!(dirname("C:\\xampp\\apache"), "C:\\xampp");
        assert_eq!(dirname("C:\\xampp"), "C:\\");
        assert_eq!(dirname("C:\\"), "C:\\");
        assert_eq!(dirname("C:\\xampp\\apache\\"), "C:\\xampp");
        assert_eq!(dirname("a\\b"), "a");
        assert_eq!(dirname("a"), ".");
        assert_eq!(basename("C:\\xampp\\htdocs\\public\\"), "public");
        assert_eq!(basename("C:\\"), "");
        assert_eq!(basename("c:/wamp64/www"), "www");
    }

    #[test]
    fn absolute_and_case_insensitive_compare() {
        assert!(is_absolute("C:\\x"));
        assert!(is_absolute("\\x"));
        assert!(!is_absolute("C:x"));
        assert!(!is_absolute("x\\y"));
        assert!(same_path("C:\\XAMPP\\htdocs\\", "c:/xampp/htdocs"));
        assert!(!same_path("C:\\xampp\\htdocs", "D:\\xampp\\htdocs"));
        assert!(eq_ignore_case("Shop", "sHOP"));
    }

    #[test]
    fn plain_drops_only_the_prefix_of_a_usual_path() {
        for (from, to) in [
            (r"\\?\C:\laragon\www\shop", r"C:\laragon\www\shop"),
            (r"\\?\UNC\nas\sites\shop", r"\\nas\sites\shop"),
            (r"\\?\Volume{0a1b}\shop", r"\\?\Volume{0a1b}\shop"),
            (r"C:\shop", r"C:\shop"),
            ("/srv/shop", "/srv/shop"),
        ] {
            assert_eq!(plain(Path::new(from)), PathBuf::from(to));
        }
        let t = tempfile::tempdir().unwrap();
        let there = real(t.path());
        assert!(there.is_dir() && !there.to_string_lossy().starts_with(r"\\?\"), "{}", there.display());
        assert_eq!(real(&t.path().join("not").join("yet")), there.join("not").join("yet"));
    }

    #[test]
    fn posix_flavour() {
        let p = PathApi::Posix;
        assert_eq!(p.resolve(&["/srv/apache", "../htdocs/"]), "/srv/htdocs");
        assert_eq!(p.join(&["/r", "www", "x"]), "/r/www/x");
        assert_eq!(p.dirname("/a/b/"), "/a");
        assert_eq!(p.dirname("/a"), "/");
        assert_eq!(p.basename("/a/b/"), "b");
        assert_eq!(p.normalize("/a//b/../c/"), "/a/c/");
        assert_eq!(p.to_sep("C:\\a/b"), "C:/a/b");
    }

    #[test]
    fn is_inside_follows_node_relative() {
        let w = PathApi::Win32;
        assert!(w.is_inside("C:\\X\\htdocs\\shop", "c:\\x\\htdocs"));
        assert!(w.is_inside("C:\\x", "C:\\x\\"));
        assert!(!w.is_inside("C:\\x2", "C:\\x"));
        assert!(!w.is_inside("D:\\x\\y", "C:\\x"));
        let p = PathApi::Posix;
        assert!(p.is_inside("/a/b/c", "/a/b"));
        assert!(!p.is_inside("/a/bc", "/a/b"));
        // Node's quirk: a `..name` child reads as "outside".
        assert!(!p.is_inside("/a/b/..x", "/a/b"));
        assert!(!p.is_inside("/a", "/a/b"));
    }
}
