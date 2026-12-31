//! Reading the daemon's log folder. Only plain `*.log` files directly inside it (and the older part
//! of a rotated one, `*.log.1`) can be named, plus the fixed service logs kept elsewhere (`extra`: MariaDB writes
//! `<datadir>/mysql-error.log`, as in the Electron app), so a request can never read or
//! truncate anything else.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// A service log outside the folder, listed under a fixed name.
pub type Extra = (String, PathBuf);

/// `x.log`, or the older part of a rotated one.
fn is_log(name: &str) -> bool {
    name.strip_suffix(".1").unwrap_or(name).ends_with(".log")
}

pub fn resolve(dir: &Path, extra: &[Extra], name: &str) -> Result<PathBuf, String> {
    if let Some((_, p)) = extra.iter().find(|(n, _)| n == name) {
        return match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_file() => Ok(p.clone()),
            _ => Err(format!("no log named {name}")),
        };
    }
    let ok = is_log(name) && !name.starts_with('.') && !name.contains(['/', '\\', '\0']);
    if !ok {
        return Err(format!("{name:?} is not a log name. {}", names_hint(extra, name)));
    }
    let p = dir.join(name);
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.file_type().is_file() => Ok(p),
        Ok(_) => Err(format!("{name} is not a regular file")),
        Err(_) => Err(format!("no log named {name}")),
    }
}

/// What to use instead of a name that is no log: the logs of the site it names, the same kind
/// first (an AI agent built `queue:<site>:<queue>` from a worker's label),
/// else where the names come from.
fn names_hint(extra: &[Extra], name: &str) -> String {
    const MAX: usize = 20;
    let parts: Vec<&str> = name.split([':', '/']).collect();
    let mut near: Vec<&str> = extra.iter().map(|(n, _)| n.as_str()).filter(|n| n.split(':').nth(1).is_some_and(|site| !site.is_empty() && parts.contains(&site))).collect();
    if near.is_empty() {
        return "Use a `name` from the log list (list_logs).".into();
    }
    near.sort_by_key(|n| n.split(':').next() != parts.first().copied());
    let more = if near.len() > MAX { ", … (all of them: list_logs)" } else { "" };
    near.truncate(MAX);
    format!("This site's logs: {}{more}.", near.join(", "))
}

fn entry(name: String, m: std::fs::Metadata) -> Option<Value> {
    let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(json!({ "name": name, "size": m.len(), "modified": modified }))
}

/// A service log's kind and its label as Electron's Logs page shows it ("<Service> <file>", the
/// file without the service's own prefix where Electron keeps it in a folder: `nginx-access.log`
/// is Nginx's `access.log`). Kinds follow sources.ts SERVICE_LOG_KINDS.
pub fn service_log_meta(name: &str) -> (&'static str, String) {
    const SERVICES: [(&str, &str, &str); 24] = [
        ("ftp", "ftp", "FTP"),
        ("nginx", "nginx", "Nginx"),
        ("caddy", "caddy", "Caddy"),
        ("frankenphp", "frankenphp", "FrankenPHP"),
        ("apache", "apache", "Apache"),
        ("mariadb", "mysql", "MariaDB"),
        ("mysql", "mysql", "MySQL"),
        ("postgres", "postgres", "PostgreSQL"),
        ("redis", "redis", "Redis"),
        ("memcached", "memcached", "Memcached"),
        ("meilisearch", "meilisearch", "Meilisearch"),
        ("minio", "minio", "MinIO"),
        ("mercure", "mercure", "Mercure"),
        ("valkey", "valkey", "Valkey"),
        ("typesense", "typesense", "Typesense"),
        ("rustfs", "rustfs", "RustFS"),
        ("opensearch", "opensearch", "OpenSearch"),
        ("rabbitmq", "rabbitmq", "RabbitMQ"),
        ("tomcat", "tomcat", "Tomcat"),
        ("silo", "silo", "SILO"),
        ("mongodb", "mongodb", "MongoDB"),
        ("mailpit", "mailpit", "Mailpit"),
        ("php", "php", "PHP"),
        ("xdebug", "php", "PHP"),
    ];
    if let Some(rest) = name.strip_prefix("site-") {
        let (site, older) = rest.strip_suffix(".1").map_or((rest, ""), |r| (r, " (older)"));
        return ("dev", format!("{} dev server{older}", site.trim_end_matches(".log")));
    }
    for (prefix, kind, label) in SERVICES {
        if name.strip_suffix(".1").unwrap_or(name) == format!("{prefix}.log") || name.starts_with(&format!("{prefix}-")) {
            let file = match prefix {
                "nginx" | "apache" | "caddy" => name.strip_prefix(&format!("{prefix}-")).unwrap_or(name),
                _ => name,
            };
            return (kind, format!("{label} {file}"));
        }
    }
    ("app", format!("EnvKit {name}"))
}

/// The output of what EnvKit runs for a site, under Electron's ids (buildLogSources):
/// `octane:<site>`, `queue:<site>:<worker>`, `scheduler:<site>`, `process:<site>:<id>`, and
/// `reverb:<site>` (new here). The paths are the ones the units are started with
/// (`<logs>/sites/<site>/…`), so "View log" on those cards and the Logs page reach them (they
/// were "not a log name", and never listed).
pub(crate) fn unit_log_sources(s: &crate::settings::config::Site, host: &str, site_dir: &Path) -> Vec<Value> {
    // An id becomes part of a file name: one that could leave the site's log folder is not listed.
    let plain = |id: &&str| !id.is_empty() && !id.contains(['/', '\\', '\0']) && !id.contains("..");
    let label = |v: &Value, id: &str| v["label"].as_str().map(str::trim).filter(|l| !l.is_empty()).unwrap_or(id).to_string();
    let on = |v: &Option<Value>| v.as_ref().is_some_and(|v| v["enabled"] == true);
    let mut out = vec![];
    if on(&s.octane) {
        out.push(json!({ "id": format!("octane:{}", s.name), "label": format!("{host} octane"), "path": site_dir.join("octane.log"), "kind": "dev" }));
    }
    if on(&s.reverb) {
        out.push(json!({ "id": format!("reverb:{}", s.name), "label": format!("{host} reverb"), "path": site_dir.join("reverb.log"), "kind": "dev" }));
    }
    for w in &s.queue_workers {
        let Some(id) = w["id"].as_str().filter(plain) else { continue };
        out.push(json!({ "id": format!("queue:{}:{id}", s.name), "label": format!("{host} queue: {}", label(w, id)), "path": site_dir.join(format!("queue-{id}.log")), "kind": "laravel" }));
    }
    if s.scheduler.is_some() {
        out.push(json!({ "id": format!("scheduler:{}", s.name), "label": format!("{host} scheduler"), "path": site_dir.join("scheduler.log"), "kind": "laravel" }));
    }
    for p in &s.processes {
        let Some(id) = p["id"].as_str().filter(plain) else { continue };
        out.push(json!({ "id": format!("process:{}:{id}", s.name), "label": format!("{host} process: {}", label(p, id)), "path": site_dir.join(format!("process-{id}.log")), "kind": "site" }));
    }
    out
}

pub fn list(dir: &Path, extra: &[Extra]) -> Result<Value, String> {
    let mut out: Vec<Value> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let m = e.metadata().ok().filter(|m| m.is_file() && is_log(&name))?;
            if extra.iter().any(|(n, _)| *n == name) {
                return None;
            }
            entry(name, m)
        })
        .collect();
    out.extend(extra.iter().filter_map(|(n, p)| {
        let m = std::fs::symlink_metadata(p).ok().filter(|m| m.file_type().is_file())?;
        entry(n.clone(), m)
    }));
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!(out))
}

/// The last `lines` lines, read from the end so a large log costs little.
/// A listed source outside the folder that has no file yet (a site's error.log before the first
/// error) is empty; a missing `*.log` name in the
/// folder stays an error.
pub fn tail(dir: &Path, extra: &[Extra], name: &str, lines: usize) -> Result<Value, String> {
    let p = match resolve(dir, extra, name) {
        Ok(p) => p,
        Err(e) if e.starts_with("no log named") && extra.iter().any(|(n, _)| n == name) && not_created_yet(dir, extra, name) => {
            return Ok(json!({ "name": name, "size": 0, "lines": [] }))
        }
        Err(e) => return Err(e),
    };
    let lines = lines.clamp(1, 5000);
    let mut f = std::fs::File::open(&p).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut start = len;
    let mut buf: Vec<u8> = vec![];
    while start > 0 && buf.iter().filter(|b| **b == b'\n').count() <= lines {
        let step = (64 * 1024u64).min(start);
        start -= step;
        f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        let mut chunk = vec![0u8; step as usize];
        f.read_exact(&mut chunk).map_err(|e| e.to_string())?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
    }
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.lines().collect();
    let from = all.len().saturating_sub(lines);
    Ok(json!({ "name": name, "size": len, "lines": all[from..] }))
}

pub fn search(dir: &Path, extra: &[Extra], name: &str, query: &str, limit: usize) -> Result<Value, String> {
    let p = resolve(dir, extra, name)?;
    if query.is_empty() {
        return Err("empty search".into());
    }
    let q = query.to_lowercase();
    let text = String::from_utf8_lossy(&std::fs::read(&p).map_err(|e| e.to_string())?).to_string();
    let hits: Vec<Value> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.to_lowercase().contains(&q))
        .map(|(i, l)| json!({ "line": i + 1, "text": l }))
        .collect();
    let total = hits.len();
    // Newest matches are the interesting ones.
    let shown: Vec<Value> = hits.into_iter().rev().take(limit.clamp(1, 5000)).collect();
    Ok(json!({ "name": name, "total": total, "matches": shown }))
}

/// Empties the file in place (set_len on an open handle, not O_TRUNC, which Windows refuses
/// while a service holds the log): a service holding it open keeps appending to it.
/// A log the Logs page lists before it has a file (a site's access.log, a project's
/// php_error.log) is already empty: success.
pub fn clear(dir: &Path, extra: &[Extra], name: &str) -> Result<Value, String> {
    let p = match resolve(dir, extra, name) {
        Ok(p) => p,
        Err(e) if e.starts_with("no log named") && not_created_yet(dir, extra, name) => return Ok(json!({ "ok": true })),
        Err(e) => return Err(e),
    };
    let f = open_checked(&p, true)?;
    f.set_len(0).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true }))
}

/// A known log name whose file does not exist (not a symlink or folder in its place).
fn not_created_yet(dir: &Path, extra: &[Extra], name: &str) -> bool {
    let p = match extra.iter().find(|(n, _)| n == name) {
        Some((_, p)) => p.clone(),
        None => dir.join(name),
    };
    matches!(std::fs::symlink_metadata(&p), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Clear every listed log; one a running service locks is skipped, not fatal. `emptied` is told
/// the file of each one that was cleared.
pub fn clear_all(dir: &Path, extra: &[Extra], emptied: &dyn Fn(&Path)) -> Result<Value, String> {
    let (mut cleared, mut skipped) = (0, 0);
    for l in list(dir, extra)?.as_array().into_iter().flatten() {
        let Some(name) = l["name"].as_str() else {
            skipped += 1;
            continue;
        };
        match clear(dir, extra, name) {
            Ok(_) => {
                cleared += 1;
                if let Ok(p) = resolve(dir, extra, name) {
                    emptied(&p);
                }
            }
            Err(_) => skipped += 1,
        }
    }
    Ok(json!({ "cleared": cleared, "skipped": skipped }))
}

/// Delete the file; its service or site makes a new one on its next write.
pub fn delete(dir: &Path, extra: &[Extra], name: &str) -> Result<Value, String> {
    let p = match resolve(dir, extra, name) {
        Ok(p) => p,
        // Already gone: nothing to delete (Electron returns quietly for a stale request).
        Err(e) if e.starts_with("no log named") => return Ok(json!({ "ok": true })),
        Err(e) => return Err(e),
    };
    std::fs::remove_file(&p).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy => {
            "Can't delete this log while its service is running — stop the service first, then delete.".to_string()
        }
        _ => e.to_string(),
    })?;
    Ok(json!({ "ok": true }))
}

/// Save a copy of a log to a file the user picked (Logs → Save as). The copy is never the
/// log itself and never a folder.
pub fn save_copy(dir: &Path, extra: &[Extra], name: &str, dest: &Path) -> Result<Value, String> {
    let p = resolve(dir, extra, name)?;
    if !dest.is_absolute() {
        return Err("Pick a full path to save the copy to.".into());
    }
    if dest.is_dir() || std::fs::canonicalize(dest).ok() == std::fs::canonicalize(&p).ok() {
        return Err(format!("{} can't be the copy's destination", dest.display()));
    }
    let mut from = open_checked(&p, false)?;
    let mut to = std::fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let bytes = std::io::copy(&mut from, &mut to).map_err(|e| e.to_string())?;
    Ok(json!({ "path": dest.to_string_lossy(), "bytes": bytes }))
}

/// Open a resolved log and check the handle is the same single-link regular file the path
/// names, so a symlink or hard link swapped in after `resolve` is not read or truncated.
fn open_checked(p: &Path, write: bool) -> Result<std::fs::File, String> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(nix::libc::O_NOFOLLOW);
    }
    let f = o.open(p).map_err(|e| e.to_string())?;
    let opened = f.metadata().map_err(|e| e.to_string())?;
    let leaf = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let same = {
        use std::os::unix::fs::MetadataExt;
        opened.nlink() <= 1 && opened.dev() == leaf.dev() && opened.ino() == leaf.ino()
    };
    #[cfg(not(unix))]
    let same = true;
    let regular = same && opened.is_file() && leaf.file_type().is_file();
    if !regular {
        return Err("refusing a log path that is not a regular file".into());
    }
    Ok(f)
}

/// Largest window one `read_range` returns (the MCP tool caps lower).
pub const MAX_RANGE_BYTES: u64 = 256 * 1024;

/// Whole lines around a byte offset: up to `before` bytes before it and `after` after
/// (≤ MAX_RANGE_BYTES in all), cut to whole lines (Electron's LogService.readRange).
pub fn read_range(dir: &Path, extra: &[Extra], name: &str, offset: u64, before: u64, after: u64) -> Result<Value, String> {
    let p = resolve(dir, extra, name)?;
    let file = name.to_string();
    let Ok(mut f) = open_checked(&p, false) else { return Ok(json!({ "file": file, "size": 0, "start": 0, "end": 0, "lines": [] })) };
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let at = offset.min(size);
    let total = MAX_RANGE_BYTES.min(before.saturating_add(after));
    let back = before.min(total).min(at);
    let mut start = at - back;
    let end = size.min(at + (total - back));
    // One byte before the window, so a line that starts exactly at it is kept whole.
    let read_from = start.saturating_sub(1);
    let mut data = vec![0u8; (end - read_from) as usize];
    f.seek(SeekFrom::Start(read_from)).map_err(|e| e.to_string())?;
    let n = read_full(&mut f, &mut data)?;
    data.truncate(n);
    let mut end = read_from + n as u64;
    let mut from = 0usize;
    if start > 0 {
        let Some(nl) = data.iter().position(|b| *b == b'\n') else {
            return Ok(json!({ "file": file, "size": size, "start": at, "end": at, "lines": [] }));
        };
        start = read_from + nl as u64 + 1;
        from = nl + 1;
    }
    let mut to = data.len();
    if end < size {
        to = data[from..].iter().rposition(|b| *b == b'\n').map(|i| from + i + 1).unwrap_or(from);
        end = start + (to - from) as u64;
    }
    let body = &data[from..to];
    let mut lines = vec![];
    let mut i = 0usize;
    while i < body.len() {
        let nl = body[i..].iter().position(|b| *b == b'\n').map(|k| i + k).unwrap_or(body.len());
        let mut line = &body[i..nl];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        lines.push(json!({ "offset": start + i as u64, "text": String::from_utf8_lossy(line) }));
        i = nl + 1;
    }
    Ok(json!({ "file": file, "size": size, "start": start, "end": end, "lines": lines }))
}

fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]).map_err(|e| e.to_string())? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// First window the Logs viewer reads, and the most "Load older" grows it to (log-service.ts).
pub const DEFAULT_ENTRIES_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_ENTRIES_BYTES: u64 = 16 * 1024 * 1024;

/// Electron's LogService.readEntries: a window of the log parsed into entries (log_parse). The
/// window is the last `max_bytes` (2 MB by default, 64 KB to 16 MB), or, with `anchor` (a link
/// or a search hit) older than that, `max_bytes` from a quarter before it. It starts on a whole
/// line and, when cut, on an entry's head. `kind` hints the format (the source's log kind).
/// `{file, size, mtime, start, end, format, entries, parseMs}`; an unknown log is empty.
pub fn read_entries(dir: &Path, extra: &[Extra], name: &str, kind: Option<&str>, max_bytes: Option<u64>, anchor: Option<f64>) -> Result<Value, String> {
    let empty = |file: &str| json!({ "file": file, "size": 0, "mtime": null, "start": 0, "end": 0, "format": "generic", "entries": [], "parseMs": 0 });
    let Ok(p) = resolve(dir, extra, name) else { return Ok(empty("")) };
    let file = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(mut f) = open_checked(&p, false) else { return Ok(empty(&file)) };
    let meta = f.metadata().map_err(|e| e.to_string())?;
    let size = meta.len();
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
    let max = max_bytes.filter(|m| *m > 0).unwrap_or(DEFAULT_ENTRIES_BYTES).clamp(64 * 1024, MAX_ENTRIES_BYTES);
    let (mut start, mut end) = match anchor.filter(|a| a.is_finite() && *a >= 0.0 && (*a as u64) < size && (*a as u64) < size.saturating_sub(max)) {
        Some(a) => {
            let s = (a.floor() as u64).saturating_sub(max / 4);
            (s, size.min(s + max))
        }
        None => (size.saturating_sub(max), size),
    };
    let read_from = start.saturating_sub(1);
    let mut buf = vec![0u8; (end - read_from) as usize];
    f.seek(SeekFrom::Start(read_from)).map_err(|e| e.to_string())?;
    let got = read_full(&mut f, &mut buf)?;
    buf.truncate(got);
    end = read_from + got as u64;
    let mut data: &[u8] = &buf;
    if start > 0 {
        // Drop through the first newline so the window starts on a whole line.
        data = match data.iter().position(|b| *b == b'\n') {
            Some(nl) => &data[nl + 1..],
            None => &data[data.len()..],
        };
        start = end - data.len() as u64;
    }
    if end < size {
        data = match data.iter().rposition(|b| *b == b'\n') {
            Some(nl) => &data[..nl + 1],
            None => &data[..0],
        };
        end = start + data.len() as u64;
    }
    let sample_len = data.len().min(64 * 1024);
    let format = crate::sites::log_parse::detect_format(&String::from_utf8_lossy(&data[..sample_len]), kind, &file);
    let t0 = std::time::Instant::now();
    let mut entries = crate::sites::log_parse::parse_entries(data, format, start);
    // A window that starts mid-entry begins with its headless tail: drop it.
    if start > 0 && entries.first().is_some_and(|e| !e.headed) {
        if let Some(first_head) = entries.iter().position(|e| e.headed).filter(|i| *i > 0) {
            entries.drain(..first_head);
            start = entries[0].offset;
        }
    }
    let parse_ms = (t0.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
    let entries: Vec<Value> = entries.iter().map(crate::sites::log_parse::Entry::to_json).collect();
    Ok(json!({ "file": file, "size": size, "mtime": mtime, "start": start, "end": end, "format": format.as_str(), "entries": entries, "parseMs": parse_ms }))
}

// ---- whole-file search (Electron's search-task.ts) ----

/// A line matching this starts an entry (shared/log-entry.ts LOG_TIMESTAMP_RE, ASCII digits).
const LOG_TIMESTAMP: &str = r"^[ \t]{0,4}(\[?[0-9]{4}[-/][0-9]{2}[-/][0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:[.,][0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2}| [A-Z]{2,5})?\]?|\[[0-9]{2}-[A-Za-z]{3}-[0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?: [A-Za-z/_]+)?\]|[0-9]+:[A-Z] [0-9]{2} [A-Za-z]{3} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?)";
/// Lines one entry may hold before the next line starts a new one.
const MAX_ENTRY_LINES: usize = 500;
pub const DEFAULT_SEARCH_RESULTS: usize = 200;
pub const MAX_SEARCH_RESULTS: usize = 1000;
const MAX_QUERY_LENGTH: usize = 500;
/// Most log ids one search reads.
const MAX_SEARCH_FILES: usize = 50;

#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub query: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub max_results: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct SearchLimits {
    pub chunk_bytes: usize,
    pub max_line_bytes: usize,
    pub max_hit_chars: usize,
    pub deadline: Option<std::time::Instant>,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self { chunk_bytes: 1024 * 1024, max_line_bytes: 64 * 1024, max_hit_chars: 8000, deadline: None }
    }
}

/// Validate a request: the user-facing messages of Electron's normalizeSearchRequest.
pub fn normalize_request(query: &str, regex: bool, case_sensitive: bool, max_results: Option<usize>, cap: usize, default: usize) -> Result<SearchRequest, String> {
    if query.trim().is_empty() {
        return Err("Enter something to search for.".into());
    }
    if query.chars().count() > MAX_QUERY_LENGTH {
        return Err(format!("A search can be at most {MAX_QUERY_LENGTH} characters."));
    }
    if regex {
        if let Err(e) = regex::RegexBuilder::new(query).case_insensitive(!case_sensitive).build() {
            return Err(format!("That is not a valid regular expression: {e}"));
        }
    }
    let max_results = max_results.filter(|n| *n > 0).map(|n| n.min(cap)).unwrap_or(default);
    Ok(SearchRequest { query: query.to_string(), regex, case_sensitive, max_results })
}

struct Entry {
    offset: u64,
    line: u64,
    end: u64,
    lines: Vec<String>,
    chars: usize,
    matched: bool,
    headed: bool,
    clipped: bool,
}

/// The names to search, resolved; unknown names and duplicates of one file are dropped.
pub fn search_targets(dir: &Path, extra: &[Extra], names: &[String]) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    for n in names.iter().take(MAX_SEARCH_FILES) {
        if let Ok(p) = resolve(dir, extra, n) {
            if !out.iter().any(|(_, q)| *q == p) {
                out.push((n.clone(), p));
            }
        }
    }
    out
}

/// Stream every file in chunks and return the matching ENTRIES (a timestamped line plus its
/// following lines) with byte offsets. Memory is bounded by one line and one entry.
pub fn search_files(files: &[(String, PathBuf)], req: &SearchRequest, limits: SearchLimits, cancel: &std::sync::atomic::AtomicBool) -> Value {
    search_files_with(files, req, limits, cancel, &mut |_, _, _| {})
}

/// Bytes between two progress reports of a search (search-task.ts progressEveryBytes).
pub const SEARCH_PROGRESS_EVERY: u64 = 8 * 1024 * 1024;

/// `search_files`, telling `progress(scannedBytes, totalBytes, hits)` about every
/// SEARCH_PROGRESS_EVERY bytes read and once at the end (the onSearchProgress payload).
pub fn search_files_with(files: &[(String, PathBuf)], req: &SearchRequest, limits: SearchLimits, cancel: &std::sync::atomic::AtomicBool, progress: &mut dyn FnMut(u64, u64, usize)) -> Value {
    use std::sync::atomic::Ordering;
    let mut last_progress = 0u64;
    let ts = regex::Regex::new(LOG_TIMESTAMP).ok();
    let re = if req.regex { regex::RegexBuilder::new(&req.query).case_insensitive(!req.case_sensitive).build().ok() } else { None };
    let needle = if req.case_sensitive { req.query.clone() } else { req.query.to_lowercase() };
    let matches = |line: &str| -> bool {
        match &re {
            Some(re) => re.is_match(line),
            None if req.case_sensitive => line.contains(&needle),
            None => line.to_lowercase().contains(&needle),
        }
    };
    let headed = |line: &str| ts.as_ref().is_some_and(|t| t.is_match(line));

    let sizes: Vec<u64> = files
        .iter()
        .map(|(_, p)| std::fs::symlink_metadata(p).ok().filter(|m| m.file_type().is_file()).map(|m| m.len()).unwrap_or(0))
        .collect();
    let total: u64 = sizes.iter().sum();
    let mut hits: Vec<Value> = vec![];
    let mut summaries: Vec<Value> = vec![];
    let (mut truncated, mut cancelled, mut scanned_all) = (false, false, 0u64);

    for ((id, path), size) in files.iter().zip(&sizes) {
        let mut summary = json!({ "id": id, "size": size, "scanned": 0 });
        if truncated || cancelled {
            summaries.push(summary);
            continue;
        }
        let mut f = match open_checked(path, false) {
            Ok(f) => f,
            Err(e) => {
                summary["error"] = json!(e);
                summaries.push(summary);
                continue;
            }
        };
        let mut entry: Option<Entry> = None;
        let flush = |entry: &mut Option<Entry>, hits: &mut Vec<Value>, truncated: &mut bool| {
            let Some(e) = entry.take() else { return };
            if e.matched && !*truncated {
                let mut text = e.lines.join("\n");
                let mut clipped = e.clipped;
                if text.chars().count() > limits.max_hit_chars {
                    text = text.chars().take(limits.max_hit_chars).collect();
                    clipped = true;
                }
                let mut hit = json!({ "id": id, "offset": e.offset, "length": e.end - e.offset, "line": e.line, "text": text });
                if clipped {
                    hit["clipped"] = json!(true);
                }
                hits.push(hit);
                if hits.len() >= req.max_results {
                    *truncated = true;
                }
            }
        };
        let on_line = |text: String, start: u64, end: u64, line_no: u64, long: bool, entry: &mut Option<Entry>, hits: &mut Vec<Value>, truncated: &mut bool| {
            let h = headed(&text);
            if let Some(cur) = entry.as_mut() {
                if !h && cur.headed && cur.lines.len() < MAX_ENTRY_LINES {
                    if cur.chars < limits.max_hit_chars {
                        cur.chars += text.chars().count() + 1;
                        if !cur.matched && matches(&text) {
                            cur.matched = true;
                        }
                        cur.lines.push(text);
                    } else {
                        cur.clipped = true;
                        if !cur.matched && matches(&text) {
                            cur.matched = true;
                        }
                    }
                    cur.clipped |= long;
                    cur.end = end;
                    return;
                }
            }
            flush(entry, hits, truncated);
            let m = matches(&text);
            *entry = Some(Entry { offset: start, line: line_no, end, chars: text.chars().count(), lines: vec![text], matched: m, headed: h, clipped: long });
        };

        let mut buf = vec![0u8; limits.chunk_bytes.max(1)];
        let mut line: Vec<u8> = vec![];
        let (mut line_start, mut line_long, mut line_no, mut pos) = (0u64, false, 0u64, 0u64);
        let finish = |line: &mut Vec<u8>, line_long: &mut bool, line_start: &mut u64, end_excl: u64, line_no: &mut u64, entry: &mut Option<Entry>, hits: &mut Vec<Value>, truncated: &mut bool| {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            *line_no += 1;
            // A line cut at max_line_bytes may end in half a UTF-8 character; lossy replaces it.
            let text = String::from_utf8_lossy(line).into_owned();
            on_line(text, *line_start, end_excl, *line_no, *line_long, entry, hits, truncated);
            line.clear();
            *line_long = false;
            *line_start = end_excl;
        };
        let take = |line: &mut Vec<u8>, line_long: &mut bool, slice: &[u8]| {
            if *line_long || slice.is_empty() {
                return;
            }
            let room = limits.max_line_bytes.saturating_sub(line.len());
            if slice.len() > room {
                line.extend_from_slice(&slice[..room]);
                *line_long = true;
            } else {
                line.extend_from_slice(slice);
            }
        };
        let mut read_error = None;
        while pos < *size && !truncated {
            if cancel.load(Ordering::Relaxed) || limits.deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                cancelled = true;
                break;
            }
            let want = (limits.chunk_bytes as u64).min(size - pos) as usize;
            let n = match f.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    read_error = Some(e.to_string());
                    break;
                }
            };
            let chunk = &buf[..n];
            let mut from = 0usize;
            while !truncated {
                let Some(k) = chunk[from..].iter().position(|b| *b == b'\n') else { break };
                take(&mut line, &mut line_long, &chunk[from..from + k]);
                finish(&mut line, &mut line_long, &mut line_start, pos + (from + k) as u64 + 1, &mut line_no, &mut entry, &mut hits, &mut truncated);
                from += k + 1;
            }
            if !truncated {
                take(&mut line, &mut line_long, &chunk[from..]);
            }
            pos += n as u64;
            scanned_all += n as u64;
            summary["scanned"] = json!(pos);
            if scanned_all - last_progress >= SEARCH_PROGRESS_EVERY {
                last_progress = scanned_all;
                progress(scanned_all, total, hits.len());
            }
        }
        // The last line has no newline.
        if !truncated && !cancelled && (!line.is_empty() || line_long) {
            finish(&mut line, &mut line_long, &mut line_start, pos, &mut line_no, &mut entry, &mut hits, &mut truncated);
        }
        if !cancelled {
            flush(&mut entry, &mut hits, &mut truncated);
        }
        if let Some(e) = read_error {
            summary["error"] = json!(e);
        }
        summaries.push(summary);
    }
    progress(scanned_all, total, hits.len());
    json!({ "hits": hits, "files": summaries, "truncated": truncated, "cancelled": cancelled, "scannedBytes": scanned_all, "totalBytes": total })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Right after a cut everything from before is in `.log.1`.
    #[test]
    fn log_rotation_leaves_the_older_part_in_the_list() {
        let d = tempfile::tempdir().unwrap();
        for name in ["mailpit.log", "mailpit.log.1", "nginx-access.log.1", "site-shop.log.1", "nginx.pid.1", "mailpit.log.2"] {
            std::fs::write(d.path().join(name), "before\n").unwrap();
        }
        let list = list(d.path(), &[]).unwrap();
        let names: Vec<&str> = list.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["mailpit.log", "mailpit.log.1", "nginx-access.log.1", "site-shop.log.1"]);
        assert_eq!(tail(d.path(), &[], "mailpit.log.1", 10).unwrap()["lines"][0], "before");
        assert!(resolve(d.path(), &[], "nginx.pid.1").is_err() && resolve(d.path(), &[], "../mailpit.log.1").is_err());
        assert_eq!(service_log_meta("mailpit.log.1"), ("mailpit", "Mailpit mailpit.log.1".into()));
        assert_eq!(service_log_meta("nginx-access.log.1"), ("nginx", "Nginx access.log.1".into()));
        assert_eq!(service_log_meta("site-shop.log.1"), ("dev", "shop dev server (older)".into()));
    }

    // The logs of a site's processes, queue workers, scheduler, Octane and Reverb
    // are named by Electron's ids and can be listed, read and cleared.
    #[test]
    fn unit_logs_are_sources_under_electron_ids() {
        use crate::settings::config::Site;
        let d = tempfile::tempdir().unwrap();
        let site_dir = d.path().join("sites").join("shop");
        std::fs::create_dir_all(&site_dir).unwrap();
        let site = Site {
            name: "shop".into(),
            octane: Some(json!({ "enabled": true, "port": 8000 })),
            reverb: Some(json!({ "enabled": true, "port": 8080 })),
            scheduler: Some(json!({ "enabled": false })),
            queue_workers: vec![json!({ "id": "w1", "label": "Default", "enabled": true }), json!({ "id": "../x" }), json!({ "label": "no id" })],
            processes: vec![json!({ "id": "p1", "label": "Vite", "command": "npm run dev" }), json!({ "id": "a/b" })],
            ..Default::default()
        };
        let sources = unit_log_sources(&site, "shop.test", &site_dir);
        let row = |id: &str| sources.iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("{id} in {sources:?}")).clone();
        let ids: Vec<&str> = sources.iter().filter_map(|s| s["id"].as_str()).collect();
        assert_eq!(ids, ["octane:shop", "reverb:shop", "queue:shop:w1", "scheduler:shop", "process:shop:p1"]);
        for (id, file, kind, label) in [
            ("octane:shop", "octane.log", "dev", "shop.test octane"),
            ("reverb:shop", "reverb.log", "dev", "shop.test reverb"),
            ("queue:shop:w1", "queue-w1.log", "laravel", "shop.test queue: Default"),
            ("scheduler:shop", "scheduler.log", "laravel", "shop.test scheduler"),
            ("process:shop:p1", "process-p1.log", "site", "shop.test process: Vite"),
        ] {
            let r = row(id);
            assert_eq!(PathBuf::from(r["path"].as_str().unwrap()), site_dir.join(file), "{id}");
            assert_eq!((r["kind"].as_str(), r["label"].as_str()), (Some(kind), Some(label)), "{id}");
        }
        // Off, or never configured: no source.
        let plain = Site { name: "shop".into(), octane: Some(json!({ "enabled": false })), ..Default::default() };
        assert!(unit_log_sources(&plain, "shop.test", &site_dir).is_empty());

        // As extras they resolve, tail, list and clear like any other log; before the first
        // write they are "no log named" (not "not a log name") and clearing succeeds.
        let extra: Vec<Extra> = sources.iter().map(|s| (s["id"].as_str().unwrap().to_string(), PathBuf::from(s["path"].as_str().unwrap()))).collect();
        assert_eq!(resolve(d.path(), &extra, "process:shop:p1").unwrap_err(), "no log named process:shop:p1");
        assert!(clear(d.path(), &extra, "process:shop:p1").is_ok());
        std::fs::write(site_dir.join("process-p1.log"), "ready\n").unwrap();
        std::fs::write(site_dir.join("queue-w1.log"), "job done\n").unwrap();
        assert_eq!(tail(d.path(), &extra, "process:shop:p1", 5).unwrap()["lines"], json!(["ready"]));
        assert_eq!(tail(d.path(), &extra, "queue:shop:w1", 5).unwrap()["lines"], json!(["job done"]));
        let listed = list(d.path(), &extra).unwrap();
        let names: Vec<&str> = listed.as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
        assert_eq!(names, ["process:shop:p1", "queue:shop:w1"]);
        clear(d.path(), &extra, "queue:shop:w1").unwrap();
        assert_eq!(std::fs::read(site_dir.join("queue-w1.log")).unwrap(), b"");
        // A name that is not a source is still refused.
        assert!(resolve(d.path(), &extra, "process:shop:nope").unwrap_err().contains("is not a log name"));
        // It names the site's logs, the kind asked for first.
        assert_eq!(
            tail(d.path(), &extra, "queue:shop:mail,default", 5).unwrap_err(),
            "\"queue:shop:mail,default\" is not a log name. This site's logs: queue:shop:w1, octane:shop, reverb:shop, scheduler:shop, process:shop:p1."
        );
        assert!(tail(d.path(), &extra, "shop/queue-w1", 5).unwrap_err().contains("queue:shop:w1"));
        assert_eq!(tail(d.path(), &extra, "queue:other:w1", 5).unwrap_err(), "\"queue:other:w1\" is not a log name. Use a `name` from the log list (list_logs).");
    }

    #[test]
    fn only_log_files_in_the_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("nginx-error.log"), "a\n").unwrap();
        std::fs::write(d.path().join("secret.txt"), "x").unwrap();
        for bad in ["../x.log", "secret.txt", ".hidden.log", "a/b.log", "missing.log"] {
            assert!(tail(d.path(), &[], bad, 5).is_err(), "{bad}");
            // A missing log is already empty: clearing it succeeds (and creates nothing).
            assert_eq!(clear(d.path(), &[], bad).is_err(), bad != "missing.log", "{bad}");
        }
        assert!(!d.path().join("missing.log").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", d.path().join("link.log")).unwrap();
            assert!(tail(d.path(), &[], "link.log", 5).is_err(), "a symlink is not followed");
        }
        let l = list(d.path(), &[]).unwrap();
        assert_eq!(l.as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_service_log_elsewhere_is_listed_under_its_name_only() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let other = d.path().join("data").join("mysql-error.log");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "a\nready for connections\n").unwrap();
        std::fs::write(d.path().join("data").join("secret.log"), "x").unwrap();
        let extra = vec![("mariadb.log".to_string(), other.clone())];
        assert_eq!(list(&logs, &extra).unwrap()[0]["name"], "mariadb.log");
        assert_eq!(tail(&logs, &extra, "mariadb.log", 1).unwrap()["lines"], json!(["ready for connections"]));
        assert_eq!(search(&logs, &extra, "mariadb.log", "READY", 5).unwrap()["total"], 1);
        assert!(tail(&logs, &extra, "secret.log", 1).is_err(), "only the named file");
        assert!(tail(&logs, &extra, "../data/secret.log", 1).is_err());
        clear(&logs, &extra, "mariadb.log").unwrap();
        assert_eq!(std::fs::metadata(&other).unwrap().len(), 0);
        std::fs::remove_file(&other).unwrap();
        assert!(list(&logs, &extra).unwrap().as_array().unwrap().is_empty(), "a missing file is not listed");
    }

    #[test]
    fn tail_search_clear() {
        let d = tempfile::tempdir().unwrap();
        let body: String = (1..=200_000).map(|i| format!("line {i}{}\n", if i % 1000 == 0 { " ERROR" } else { "" })).collect();
        std::fs::write(d.path().join("php.log"), &body).unwrap();
        let t = tail(d.path(), &[], "php.log", 3).unwrap();
        assert_eq!(t["lines"], json!(["line 199998", "line 199999", "line 200000 ERROR"]));
        let s = search(d.path(), &[], "php.log", "error", 2).unwrap();
        assert_eq!(s["total"], 200);
        assert_eq!(s["matches"][0]["line"], 200_000);
        assert_eq!(s["matches"].as_array().unwrap().len(), 2);
        clear(d.path(), &[], "php.log").unwrap();
        assert_eq!(std::fs::metadata(d.path().join("php.log")).unwrap().len(), 0);
        assert_eq!(tail(d.path(), &[], "php.log", 3).unwrap()["lines"], json!([]));
    }

    fn req(q: &str, regex: bool, cs: bool, max: usize) -> SearchRequest {
        normalize_request(q, regex, cs, Some(max), MAX_SEARCH_RESULTS, DEFAULT_SEARCH_RESULTS).unwrap()
    }

    const LOG: &str = "[2026-11-07 10:00:00] local.INFO: started\r\n[2026-11-07 10:00:01] local.ERROR: Boom\n#0 /app/Foo.php(12): bar()\n#1 {main}\nplain line one\nplain Needle two\n[2026-11-07 10:00:02] local.INFO: needle at the end";

    #[test]
    fn whole_file_search_returns_entries_with_offsets() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("laravel.log"), LOG).unwrap();
        let files = search_targets(d.path(), &[], &["laravel.log".into(), "laravel.log".into(), "nope.log".into(), "../x.log".into()]);
        assert_eq!(files.len(), 1, "duplicates and unknown names dropped");
        let off = |needle: &str| LOG.find(needle).unwrap() as u64;
        let stop = std::sync::atomic::AtomicBool::new(false);
        // A match in a stack frame returns the whole entry from its timestamped line; the
        // tiny chunk size puts every line across a chunk boundary.
        for chunk in [7, 1024 * 1024] {
            let r = search_files(&files, &req("foo.php", false, false, 10), SearchLimits { chunk_bytes: chunk, ..Default::default() }, &stop);
            assert_eq!(r["hits"].as_array().unwrap().len(), 1, "{r}");
            let h = &r["hits"][0];
            assert_eq!(h["offset"], off("[2026-11-07 10:00:01]"));
            assert_eq!(h["line"], 2);
            assert_eq!(h["text"], "[2026-11-07 10:00:01] local.ERROR: Boom\n#0 /app/Foo.php(12): bar()\n#1 {main}\nplain line one\nplain Needle two");
            assert_eq!(h["length"], off("[2026-11-07 10:00:02]") - off("[2026-11-07 10:00:01]"));
            assert_eq!((r["truncated"].clone(), r["cancelled"].clone(), r["scannedBytes"].clone(), r["totalBytes"].clone()), (json!(false), json!(false), json!(LOG.len()), json!(LOG.len())));
        }
        // CRLF is cut; case-insensitive by default; the last line has no newline.
        let r = search_files(&files, &req("NEEDLE", false, false, 10), SearchLimits::default(), &stop);
        assert_eq!(r["hits"].as_array().unwrap().len(), 2);
        assert_eq!(r["hits"][1]["text"], "[2026-11-07 10:00:02] local.INFO: needle at the end");
        assert_eq!(search_files(&files, &req("NEEDLE", false, true, 10), SearchLimits::default(), &stop)["hits"], json!([]));
        assert_eq!(search_files(&files, &req("started", false, false, 10), SearchLimits::default(), &stop)["hits"][0]["text"], "[2026-11-07 10:00:00] local.INFO: started");
        // Regex, anchored per line; max_results truncates.
        let r = search_files(&files, &req(r"^#\d ", true, false, 10), SearchLimits::default(), &stop);
        assert_eq!(r["hits"].as_array().unwrap().len(), 1);
        let r = search_files(&files, &req("local", false, false, 2), SearchLimits::default(), &stop);
        assert_eq!((r["hits"].as_array().unwrap().len(), r["truncated"].clone()), (2, json!(true)));
        // Cancelled before reading: nothing scanned, partial (empty) result.
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let r = search_files(&files, &req("local", false, false, 10), SearchLimits::default(), &stop);
        assert_eq!((r["cancelled"].clone(), r["scannedBytes"].clone()), (json!(true), json!(0)));
    }

    #[test]
    fn long_lines_and_entries_are_clipped() {
        let d = tempfile::tempdir().unwrap();
        let long = format!("{}needle{}\nnext\n", "x".repeat(100), "y".repeat(100));
        std::fs::write(d.path().join("a.log"), &long).unwrap();
        let files = search_targets(d.path(), &[], &["a.log".into()]);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let r = search_files(&files, &req("needle", false, false, 10), SearchLimits { max_line_bytes: 50, ..Default::default() }, &stop);
        assert_eq!(r["hits"], json!([]), "the part past max_line_bytes is not searched");
        let r = search_files(&files, &req("xxx", false, false, 10), SearchLimits { max_line_bytes: 50, max_hit_chars: 20, ..Default::default() }, &stop);
        let h = &r["hits"][0];
        assert_eq!((h["text"].as_str().unwrap().len(), h["clipped"].clone(), h["length"].clone()), (20, json!(true), json!(207)));
        assert_eq!(r["hits"].as_array().unwrap().len(), 1, "an unheaded line is its own entry");
    }

    #[test]
    fn search_requests_are_validated() {
        let n = |q: &str, re: bool| normalize_request(q, re, false, None, MAX_SEARCH_RESULTS, DEFAULT_SEARCH_RESULTS);
        assert_eq!(n("  ", false).unwrap_err(), "Enter something to search for.");
        assert_eq!(n(&"a".repeat(501), false).unwrap_err(), "A search can be at most 500 characters.");
        assert!(n("(", true).unwrap_err().starts_with("That is not a valid regular expression: "));
        assert_eq!(n("(", false).unwrap().max_results, DEFAULT_SEARCH_RESULTS);
        assert_eq!(normalize_request("a", false, false, Some(5000), MAX_SEARCH_RESULTS, 1).unwrap().max_results, MAX_SEARCH_RESULTS);
    }

    #[test]
    fn read_range_returns_whole_lines() {
        let d = tempfile::tempdir().unwrap();
        let body = "alpha\r\nbravo\ncharlie\ndelta\n";
        std::fs::write(d.path().join("r.log"), body).unwrap();
        let at = body.find("charlie").unwrap() as u64;
        let r = read_range(d.path(), &[], "r.log", at, 3, 4).unwrap();
        // 3 bytes back lands inside "bravo" (cut to the next line); 4 after ends inside "charlie" (cut back).
        assert_eq!(r["lines"], json!([]), "{r}");
        let r = read_range(d.path(), &[], "r.log", at, 9, 9).unwrap();
        assert_eq!(r["lines"], json!([{ "offset": 7, "text": "bravo" }, { "offset": at, "text": "charlie" }]), "{r}");
        assert_eq!((r["start"].clone(), r["end"].clone(), r["size"].clone()), (json!(7), json!(at + 8), json!(body.len())));
        let r = read_range(d.path(), &[], "r.log", 0, 0, 1 << 30).unwrap();
        assert_eq!(r["lines"].as_array().unwrap().len(), 4);
        assert_eq!(r["lines"][0]["text"], "alpha", "CR cut");
        assert_eq!(read_range(d.path(), &[], "r.log", 1 << 40, 6, 0).unwrap()["lines"], json!([{ "offset": 21, "text": "delta" }]));
        assert!(read_range(d.path(), &[], "../r.log", 0, 1, 1).is_err());
    }

    #[test]
    fn clearing_a_log_without_a_file_yet_succeeds() {
        // Clear on "site:myweb:access" / "php-project:myweb" before
        // the site wrote either file said "no log named …".
        let d = tempfile::tempdir().unwrap();
        let extra: Vec<Extra> = vec![
            ("site:myweb:access".into(), d.path().join("sites/myweb/access.log")),
            ("php-project:myweb".into(), d.path().join("myweb/php_error.log")),
        ];
        for n in ["site:myweb:access", "php-project:myweb", "gone.log"] {
            assert_eq!(clear(d.path(), &extra, n).unwrap(), json!({ "ok": true }), "{n}");
        }
        assert!(!d.path().join("sites/myweb/access.log").exists(), "nothing created");
        assert!(clear(d.path(), &extra, "php-project:other").is_err(), "an unknown non-log name stays refused");
        assert!(clear(d.path(), &extra, "../x.log").is_err());
        std::fs::create_dir(d.path().join("dir.log")).unwrap();
        assert!(clear(d.path(), &extra, "dir.log").is_err(), "a folder in its place is not a missing log");
        std::fs::create_dir_all(d.path().join("sites/myweb")).unwrap();
        std::fs::write(d.path().join("sites/myweb/access.log"), "GET /\n").unwrap();
        clear(d.path(), &extra, "site:myweb:access").unwrap();
        assert_eq!(std::fs::metadata(d.path().join("sites/myweb/access.log")).unwrap().len(), 0);
    }

    #[test]
    fn tailing_a_log_without_a_file_yet_is_empty() {
        // "Error occurred in handler for 'envkit:tail_log': Error: no log named site:shopv1:error"
        // (the site had not written its error.log yet).
        let d = tempfile::tempdir().unwrap();
        let extra: Vec<Extra> = vec![("site:shopv1:error".into(), d.path().join("sites/shopv1/error.log"))];
        assert_eq!(tail(d.path(), &extra, "site:shopv1:error", 100).unwrap(), json!({ "name": "site:shopv1:error", "size": 0, "lines": [] }));
        assert!(!d.path().join("sites/shopv1/error.log").exists(), "nothing created");
        assert!(tail(d.path(), &extra, "site:other:error", 100).is_err(), "an unknown non-log name stays refused");
        assert!(tail(d.path(), &extra, "../x.log", 100).is_err());
        assert!(tail(d.path(), &extra, "missing.log", 100).is_err(), "a missing log in the folder stays an error");
        std::fs::create_dir_all(d.path().join("sites/shopv1/error.log")).unwrap();
        assert!(tail(d.path(), &extra, "site:shopv1:error", 100).is_err(), "a folder in its place is not a missing log");
        std::fs::remove_dir(d.path().join("sites/shopv1/error.log")).unwrap();
        std::fs::create_dir_all(d.path().join("sites/shopv1")).unwrap();
        std::fs::write(d.path().join("sites/shopv1/error.log"), "boom
").unwrap();
        assert_eq!(tail(d.path(), &extra, "site:shopv1:error", 100).unwrap()["lines"], json!(["boom"]));
    }

    #[test]
    fn delete_and_clear_all() {
        let d = tempfile::tempdir().unwrap();
        for n in ["a.log", "b.log"] {
            std::fs::write(d.path().join(n), "x\n").unwrap();
        }
        let told = std::cell::Cell::new(0);
        let emptied = |p: &Path| {
            assert_eq!(std::fs::metadata(p).unwrap().len(), 0);
            told.set(told.get() + 1);
        };
        assert_eq!(clear_all(d.path(), &[], &emptied).unwrap(), json!({ "cleared": 2, "skipped": 0 }));
        assert_eq!(told.get(), 2, "each emptied file is told");
        assert_eq!(std::fs::metadata(d.path().join("b.log")).unwrap().len(), 0);
        delete(d.path(), &[], "a.log").unwrap();
        assert!(!d.path().join("a.log").exists());
        delete(d.path(), &[], "a.log").unwrap();
        assert!(delete(d.path(), &[], "../b.log").is_err());
        std::fs::write(d.path().join("b.log"), "copy me\n").unwrap();
        let out = d.path().join("out").join("saved.txt");
        assert!(save_copy(d.path(), &[], "b.log", &out).is_err(), "a missing folder is an error");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        assert_eq!(save_copy(d.path(), &[], "b.log", &out).unwrap()["bytes"], 8);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "copy me\n");
        assert!(save_copy(d.path(), &[], "b.log", &d.path().join("b.log")).is_err(), "not onto itself");
        assert!(save_copy(d.path(), &[], "b.log", Path::new("rel.txt")).is_err());
        #[cfg(unix)]
        {
            std::fs::hard_link(d.path().join("b.log"), d.path().join("c.log")).unwrap();
            assert!(clear(d.path(), &[], "c.log").is_err(), "a hard link is refused");
        }
    }
}
