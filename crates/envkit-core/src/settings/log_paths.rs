//! Per-site custom log sources (#143; Electron's shared/log-paths.ts and
//! logs/custom-sources.ts): file names or glob patterns, relative to the site root, listed
//! next to the logs EnvKit finds on its own (`var/log/*.log`, `storage/logs/imports/*.log`).
//! Stored on the site (`log_paths`) and/or declared by the project's envkit.json (`logs`).
//!
//! A pattern never reaches outside the project (no absolute path, `~` or `..`), the file name
//! must look like a log (so one click can't truncate `.env`), and every match's real path must
//! stay inside the site root. Expansion is bounded: it runs on every Logs refresh against
//! folders EnvKit doesn't control. Also the daily-rotated channels of Laravel's storage/logs
//! (logs/channels.ts).

use std::path::{Path, PathBuf};

use serde_json::Value;

pub const MAX_LOG_PATHS: usize = 20;
const MAX_PATTERN_LENGTH: usize = 200;

pub(crate) fn message(problem: &str) -> String {
    match problem {
        "required" => "Enter a file name or pattern.".into(),
        "tooLong" => format!("A log path can be at most {MAX_PATTERN_LENGTH} characters."),
        "absolute" => "Use a path inside the project folder, relative to the site root (e.g. var/log/*.log).".into(),
        "parent" => "A log path cannot use \".\" or \"..\" segments or \"//\" — it must stay inside the project folder.".into(),
        "chars" => "A log path cannot contain quotes, < > |, control characters or a drive letter.".into(),
        "globSegment" => "\"**\" must be a whole path segment (e.g. logs/**/*.log) and cannot be the file name.".into(),
        "extension" => "The file name must end in .log, .txt, .out, .err, .jsonl or .ndjson (or a rotation like .log.1).".into(),
        "duplicate" => "Each log path can only be listed once.".into(),
        _ => format!("A site can have at most {MAX_LOG_PATHS} custom log paths."),
    }
}

/// The text of Electron's LogPathError.
fn error(problem: &str, index: Option<usize>, pattern: Option<&str>) -> String {
    let where_ = match (index, pattern.filter(|p| !p.is_empty())) {
        (Some(i), Some(p)) => format!("Log path {} ({p}): ", i + 1),
        (Some(i), None) => format!("Log path {}: ", i + 1),
        (None, _) => "Log paths: ".into(),
    };
    where_ + &message(problem)
}

/// Trim, `\` → `/`, drop a leading `./`: ` .\var\log\*.log ` → `var/log/*.log`.
pub fn normalize(raw: &str) -> String {
    let mut p = raw.trim().replace('\\', "/");
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.to_string();
    }
    p
}

fn lower_ends_with_any(s: &str, exts: &[&str]) -> bool {
    let l = s.to_ascii_lowercase();
    exts.iter().any(|e| l.ends_with(e))
}

const LOG_EXTS: &[&str] = &[".log", ".txt", ".out", ".err", ".jsonl", ".ndjson"];

/// `.log.<digits>` (a numbered rotation), or with `star` also `.log.*`.
fn rotation(name: &str, star: bool) -> bool {
    let l = name.to_ascii_lowercase();
    let Some(i) = l.rfind(".log.") else { return false };
    let tail = &l[i + 5..];
    (!tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())) || (star && tail == "*")
}

/// A real file name that counts as a log (checked on every match).
pub fn is_log_like(name: &str) -> bool {
    lower_ends_with_any(name, LOG_EXTS) || rotation(name, false)
}

/// Why one pattern is invalid (after normalization), or None.
pub fn problem(raw: &str) -> Option<&'static str> {
    let p = normalize(raw);
    if p.is_empty() {
        return Some("required");
    }
    if p.chars().count() > MAX_PATTERN_LENGTH {
        return Some("tooLong");
    }
    let b = p.as_bytes();
    if p.starts_with('/') || p.starts_with('~') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return Some("absolute");
    }
    if p.chars().any(|c| matches!(c, '"' | '<' | '>' | '|' | ':') || (c as u32) < 0x20 || c as u32 == 0x7f) {
        return Some("chars");
    }
    let segs: Vec<&str> = p.split('/').collect();
    if segs.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return Some("parent");
    }
    if segs.iter().any(|s| s.contains("**") && *s != "**") {
        return Some("globSegment");
    }
    let last = segs[segs.len() - 1];
    if last == "**" {
        return Some("globSegment");
    }
    if !(lower_ends_with_any(last, LOG_EXTS) || rotation(last, true)) {
        return Some("extension");
    }
    None
}

pub fn is_glob(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

/// Validate and normalize a list (the user's order is kept); the error names the first bad row.
pub fn normalize_list(input: &Value) -> Result<Vec<String>, String> {
    let rows = match input {
        Value::Null => return Ok(vec![]),
        Value::Array(rows) => rows,
        _ => return Err(error("required", None, None)),
    };
    if rows.len() > MAX_LOG_PATHS {
        return Err(error("tooMany", None, None));
    }
    let mut out: Vec<String> = vec![];
    for (i, row) in rows.iter().enumerate() {
        let raw = row.as_str().unwrap_or("");
        if let Some(p) = problem(raw) {
            return Err(error(p, Some(i), Some(raw.trim())));
        }
        let p = normalize(raw);
        if out.contains(&p) {
            return Err(error("duplicate", Some(i), Some(&p)));
        }
        out.push(p);
    }
    Ok(out)
}

/// The valid, de-duplicated subset (hand-edited or older data must not throw).
pub fn valid_list(input: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(rows)) = input else { return vec![] };
    let mut out: Vec<String> = vec![];
    for row in rows {
        let Some(raw) = row.as_str().filter(|r| problem(r).is_none()) else { continue };
        let p = normalize(raw);
        if !out.contains(&p) {
            out.push(p);
        }
        if out.len() >= MAX_LOG_PATHS {
            break;
        }
    }
    out
}

/// One path segment of a pattern against a name: `*` any run, `?` one character, within the
/// segment. Case-insensitive where the file system usually is (Windows, macOS).
pub fn segment_matches(segment: &str, name: &str, case_insensitive: bool) -> bool {
    let fold = |s: &str| -> Vec<char> { if case_insensitive { s.to_lowercase().chars().collect() } else { s.chars().collect() } };
    let (p, n) = (fold(segment), fold(name));
    // Iterative wildcard match with backtracking to the last `*`.
    let (mut i, mut j, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

const CASE_INSENSITIVE_FS: bool = cfg!(any(windows, target_os = "macos"));

pub struct Limits {
    pub max_files: usize,
    pub max_dirs: usize,
    pub max_dir_entries: usize,
    pub max_depth: usize,
}

pub const DEFAULT_LIMITS: Limits = Limits { max_files: 200, max_dirs: 2000, max_dir_entries: 5000, max_depth: 8 };

/// Folders `**` and wildcard segments never descend into.
const SKIP_DIRS: &[&str] = &["node_modules", "vendor", "bower_components", "__pycache__"];

#[derive(Debug, Default, PartialEq)]
pub struct Expanded {
    /// Absolute paths, newest first (mtime, then name).
    pub files: Vec<PathBuf>,
    /// A limit cut the expansion short.
    pub truncated: bool,
}

fn within(child: &Path, root: &Path) -> bool {
    if CASE_INSENSITIVE_FS {
        let (c, r) = (child.to_string_lossy().to_lowercase(), root.to_string_lossy().to_lowercase());
        Path::new(&c).starts_with(Path::new(&r))
    } else {
        child.starts_with(root)
    }
}

fn mtime(p: &Path) -> std::time::SystemTime {
    std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH)
}

/// Up to `max` entries of a folder, and whether it had more.
fn read_dir_bounded(dir: &Path, max: usize) -> (Vec<std::fs::DirEntry>, bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (vec![], false) };
    let mut out = vec![];
    for e in rd.flatten() {
        if out.len() >= max {
            return (out, true);
        }
        out.push(e);
    }
    (out, false)
}

struct Walk<'a> {
    segs: Vec<String>,
    real_root: PathBuf,
    limits: &'a Limits,
    found: Vec<PathBuf>,
    dirs: usize,
    truncated: bool,
    stopped: bool,
}

impl Walk<'_> {
    fn full(&self) -> bool {
        self.found.len() >= self.limits.max_files
    }

    fn add(&mut self, abs: PathBuf) {
        if self.full() {
            self.truncated = true;
            return;
        }
        if !abs.file_name().is_some_and(|n| is_log_like(&n.to_string_lossy())) {
            return;
        }
        let Ok(real) = std::fs::canonicalize(&abs) else { return };
        if within(&real, &self.real_root) && !self.found.contains(&abs) {
            self.found.push(abs);
        }
    }

    fn budget(&mut self) -> bool {
        self.dirs += 1;
        if self.dirs > self.limits.max_dirs {
            self.truncated = true;
            self.stopped = true;
            return false;
        }
        true
    }

    fn walk(&mut self, dir: &Path, i: usize, depth: usize) {
        if self.full() || self.stopped {
            return;
        }
        let seg = self.segs[i].clone();
        let last = i == self.segs.len() - 1;
        if seg == "**" {
            self.walk(dir, i + 1, depth);
            if depth >= self.limits.max_depth || !self.budget() {
                return;
            }
            let (entries, more) = read_dir_bounded(dir, self.limits.max_dir_entries);
            self.truncated |= more;
            for e in entries {
                if self.full() {
                    return;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                // A symlinked folder is never followed by a wildcard (no loops).
                if !e.file_type().is_ok_and(|t| t.is_dir()) || name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                self.walk(&e.path(), i, depth + 1);
            }
            return;
        }
        if !is_glob(&seg) {
            let next = dir.join(&seg);
            // A literal segment may be a symlink; the real-path check bounds it.
            let Ok(m) = std::fs::metadata(&next) else { return };
            if last {
                if m.is_file() {
                    self.add(next);
                }
            } else if m.is_dir() {
                self.walk(&next, i + 1, depth);
            }
            return;
        }
        if !self.budget() {
            return;
        }
        let (entries, more) = read_dir_bounded(dir, self.limits.max_dir_entries);
        self.truncated |= more;
        for e in entries {
            if self.full() {
                self.truncated = true;
                return;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !segment_matches(&seg, &name, CASE_INSENSITIVE_FS) {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            if last {
                if t.is_file() || (t.is_symlink() && std::fs::metadata(e.path()).is_ok_and(|m| m.is_file())) {
                    self.add(e.path());
                }
            } else if t.is_dir() && !SKIP_DIRS.contains(&name.as_str()) {
                self.walk(&e.path(), i + 1, depth);
            }
        }
    }
}

/// Expand one (already validated) pattern under `root`. Never fails.
pub fn expand(root: &Path, pattern: &str, limits: &Limits) -> Expanded {
    let Ok(real_root) = std::fs::canonicalize(root) else { return Expanded::default() };
    let segs: Vec<String> = normalize(pattern).split('/').map(str::to_string).collect();
    let mut w = Walk { segs, real_root, limits, found: vec![], dirs: 0, truncated: false, stopped: false };
    w.walk(root, 0, 0);
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = w.found.into_iter().map(|p| { let m = mtime(&p); (p, m) }).collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    Expanded { files: files.into_iter().map(|(p, _)| p).collect(), truncated: w.truncated }
}

/// The `logs` array of envkit.json / envkit.local.json, leniently: invalid entries skipped,
/// any other problem in the file ignored here.
pub fn project_patterns(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for file in ["envkit.json", "envkit.local.json"] {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(text.strip_prefix('\u{feff}').unwrap_or(&text)) else { continue };
        for p in valid_list(v.get("logs")) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Whether `abs` (which may not exist yet) stays inside `root` once symlinks are resolved:
/// the real path of its nearest existing ancestor plus the rest.
pub fn inside_root(root: &Path, abs: &Path) -> bool {
    let Ok(real_root) = std::fs::canonicalize(root) else { return false };
    let mut rest: Vec<std::ffi::OsString> = vec![];
    let mut dir = abs.to_path_buf();
    loop {
        if let Ok(real) = std::fs::canonicalize(&dir) {
            let mut p = real;
            for r in rest.iter().rev() {
                p.push(r);
            }
            return within(&p, &real_root);
        }
        let Some(name) = dir.file_name().map(|n| n.to_os_string()) else { return false };
        rest.push(name);
        if !dir.pop() {
            return false;
        }
    }
}

// ---- Laravel storage/logs channels (logs/channels.ts) ----

/// `laravel-2026-10-12.log` → ("laravel", Some(date)); `worker.log` → ("worker", None).
pub fn channel(file_name: &str) -> (String, Option<String>) {
    if file_name.len() > 15 && file_name.to_ascii_lowercase().ends_with(".log") {
        let stem = &file_name[..file_name.len() - 4];
        if stem.len() > 11 {
            let (head, date) = stem.split_at(stem.len() - 11);
            let d = date.as_bytes();
            let is_date = d[0] == b'-'
                && d[1..5].iter().all(u8::is_ascii_digit)
                && d[5] == b'-'
                && d[6..8].iter().all(u8::is_ascii_digit)
                && d[8] == b'-'
                && d[9..11].iter().all(u8::is_ascii_digit);
            if is_date && !head.is_empty() {
                return (head.to_string(), Some(date[1..].to_string()));
            }
        }
    }
    let name = if file_name.to_ascii_lowercase().ends_with(".log") { &file_name[..file_name.len() - 4] } else { file_name };
    (name.to_string(), None)
}

/// Every `*.log` directly inside `dir`; [] when unreadable.
pub fn list_log_files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".log"))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// The most recently modified file, ties broken by the name sorting last.
pub fn pick_active(paths: &[PathBuf]) -> Option<PathBuf> {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    paths.iter().max_by(|a, b| mtime(a).cmp(&mtime(b)).then_with(|| name(a).cmp(&name(b)))).cloned()
}

/// The active file of one channel in `dir`.
pub fn active_channel_file(dir: &Path, ch: &str) -> Option<PathBuf> {
    let own: Vec<PathBuf> = list_log_files(dir).into_iter().filter(|p| p.file_name().is_some_and(|n| channel(&n.to_string_lossy()).0 == ch)).collect();
    pick_active(&own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validation() {
        assert_eq!(normalize(" .\\var\\log\\*.log "), "var/log/*.log");
        for (raw, p) in [
            ("", "required"),
            ("/var/log/x.log", "absolute"),
            ("~/x.log", "absolute"),
            ("C:/x.log", "absolute"),
            ("a\"b.log", "chars"),
            ("a/../b.log", "parent"),
            ("a//b.log", "parent"),
            ("a**/b.log", "globSegment"),
            ("logs/**", "globSegment"),
            (".env", "extension"),
            ("composer.json", "extension"),
        ] {
            assert_eq!(problem(raw), Some(p), "{raw}");
        }
        for ok in ["var/log/*.log", "logs/**/*.log", "app.log.1", "logs/app.log.*", "out/run.ndjson", "x.TXT"] {
            assert_eq!(problem(ok), None, "{ok}");
        }
        assert_eq!(problem(&"a".repeat(201)), Some("tooLong"));
        assert_eq!(normalize_list(&json!([" ./a.log", "b/*.log"])).unwrap(), ["a.log", "b/*.log"]);
        assert_eq!(normalize_list(&json!(["a.log", "a.log"])).unwrap_err(), "Log path 2 (a.log): Each log path can only be listed once.");
        assert_eq!(normalize_list(&json!(["../x.log"])).unwrap_err(), "Log path 1 (../x.log): A log path cannot use \".\" or \"..\" segments or \"//\" — it must stay inside the project folder.");
        assert!(normalize_list(&json!((0..21).map(|i| format!("{i}.log")).collect::<Vec<_>>())).unwrap_err().contains("at most 20"));
        assert_eq!(valid_list(Some(&json!(["a.log", ".env", "a.log", 3]))), ["a.log"]);
        assert!(is_log_like("app.log.3") && !is_log_like("app.log.x") && !is_log_like(".env"));
        assert!(segment_matches("app-*.log", "app-2026.log", false) && !segment_matches("app-*.log", "web-1.log", false));
        assert!(segment_matches("a?c.LOG", "abc.log", true) && !segment_matches("a?c.LOG", "abc.log", false));
        assert!(segment_matches("*", "anything", false) && segment_matches("*.log", ".log", false));
    }

    #[test]
    fn expansion_stays_inside_and_is_bounded() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        for f in ["var/log/a.log", "var/log/b.log", "var/log/notes.md", "deep/x/y/z.log", "node_modules/p/n.log", ".hidden/h.log"] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        let a = root.join("var/log/a.log");
        let t = std::fs::File::options().write(true).open(&a).unwrap();
        t.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        let e = expand(&root, "var/log/*.log", &DEFAULT_LIMITS);
        assert_eq!(e.files, [a.clone(), root.join("var/log/b.log")], "newest first, .md skipped");
        assert_eq!(expand(&root, "**/*.log", &DEFAULT_LIMITS).files.len(), 3, "node_modules and dot-folders skipped");
        assert_eq!(expand(&root, "deep/x/y/z.log", &DEFAULT_LIMITS).files, [root.join("deep/x/y/z.log")]);
        let tight = Limits { max_files: 1, ..DEFAULT_LIMITS };
        let cut = expand(&root, "var/log/*.log", &tight);
        assert!(cut.files.len() == 1 && cut.truncated);
        #[cfg(unix)]
        {
            let outside = d.path().join("secret.log");
            std::fs::write(&outside, "s").unwrap();
            std::os::unix::fs::symlink(&outside, root.join("var/log/link.log")).unwrap();
            assert!(!expand(&root, "var/log/*.log", &DEFAULT_LIMITS).files.iter().any(|f| f.ends_with("link.log")), "a link out of the project");
            assert!(!inside_root(&root, &root.join("var/log/link.log")));
        }
        assert!(inside_root(&root, &root.join("not/yet/there.log")));
        std::fs::write(root.join("envkit.json"), r#"{"logs":["var/log/*.log","/etc/passwd.log"]}"#).unwrap();
        assert_eq!(project_patterns(&root), ["var/log/*.log"]);
    }

    #[test]
    fn channels() {
        assert_eq!(channel("laravel-2026-10-12.log"), ("laravel".into(), Some("2026-10-12".into())));
        assert_eq!(channel("payments-2026-10-12.log"), ("payments".into(), Some("2026-10-12".into())));
        assert_eq!(channel("laravel.log"), ("laravel".into(), None));
        assert_eq!(channel("worker-1.log"), ("worker-1".into(), None));
        let d = tempfile::tempdir().unwrap();
        for f in ["laravel.log", "laravel-2026-10-11.log", "laravel-2026-10-12.log", "worker.log"] {
            std::fs::write(d.path().join(f), "x").unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(d.path().join("laravel.log")).unwrap().set_modified(old).unwrap();
        assert_eq!(active_channel_file(d.path(), "laravel"), Some(d.path().join("laravel-2026-10-12.log")), "a stale laravel.log doesn't hide today's file");
        assert_eq!(active_channel_file(d.path(), "worker"), Some(d.path().join("worker.log")));
        assert_eq!(active_channel_file(d.path(), "nope"), None);
    }
}
