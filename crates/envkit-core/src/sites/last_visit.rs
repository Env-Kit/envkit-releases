//! Electron's site-last-visit.ts: when a site was last opened in a browser, from its web
//! server's access log. nginx and Caddy write `logs/sites/<site>/access.log` (nginx `combined`,
//! Caddy JSON lines with `ts` in unix seconds); Apache writes `apache-access.log` (`common`).
//! Both files count (the web server may have been switched), each with the part a rotation put
//! aside (`<log>.1` from log_rotation, Caddy's own `access-<time>.log`); the newest page request
//! wins. Only the last 64 KB of each is read.
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const TAIL_BYTES: u64 = 64 * 1024;
const LOG_FILES: &[&str] = &["access.log", "apache-access.log"];
/// An asleep site's sleep page answers 503 into the same log; those views aren't visits.
const SLEEP_PAGE_STATUS: u16 = 503;
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// EnvKit's own loopback requests (the WordPress installer) send `EnvKit/<version>`; older
/// builds sent a bare `EnvKit`. They are not a person opening the site.
fn is_self_user_agent(ua: &str) -> bool {
    ua == "EnvKit" || ua.starts_with("EnvKit/")
}

/// A page view: not an asset, Vite/HMR or EnvKit's own paths.
fn is_page_request(uri: &str) -> bool {
    let p = uri.split(['?', '#']).next().unwrap_or("");
    if !p.starts_with('/') || p.starts_with("/build/") || p.starts_with("/@vite/") || p.starts_with("/__envkit") {
        return false;
    }
    let lower = p.to_ascii_lowercase();
    const ASSETS: &[&str] = &["css", "js", "map", "png", "jpg", "jpeg", "gif", "svg", "ico", "woff", "woff2", "ttf"];
    !ASSETS.iter().any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn num(s: &str, len: usize) -> Option<i64> {
    (s.len() == len && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// `[10/Oct/2026:15:04:05 +0300] "GET /path HTTP/1.1" 200 …` (combined or common) → (unix ms,
/// uri). ` HTTP/` must follow the URI, so a half-written last line can't match.
fn parse_clf(line: &str) -> Option<(i64, String)> {
    let open = line.find('[')?;
    let close = open + line[open..].find(']')?;
    let stamp = &line[open + 1..close];
    let (date, zone) = stamp.split_once(' ')?;
    let segs: Vec<&str> = date.split(['/', ':']).collect();
    let [d, mon, y, hh, mm, ss] = segs.as_slice() else { return None };
    let day = (1..=2).contains(&d.len()).then(|| d.parse::<i64>().ok()).flatten()?;
    let month = MONTHS.iter().position(|m| m == mon)? as i64 + 1;
    let (y, hh, mm, ss) = (num(y, 4)?, num(hh, 2)?, num(mm, 2)?, num(ss, 2)?);
    let (sign, off) = zone.split_at_checked(1)?;
    let (oh, om) = (num(off.get(..2)?, 2)?, num(off.get(2..)?, 2)?);
    let offset_min = (oh * 60 + om) * if sign == "-" { -1 } else if sign == "+" { 1 } else { return None };
    let after = &line[close + 1..];
    let req = after.strip_prefix(" \"")?;
    let (method, rest) = req.split_once(' ')?;
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let (uri, rest) = rest.split_once(' ')?;
    if uri.is_empty() || !rest.starts_with("HTTP/") {
        return None;
    }
    // The status after the quoted request line (escaped quotes allowed inside it).
    let bytes = req.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => break,
            _ => i += 1,
        }
    }
    let tail = req.get(i + 1..).unwrap_or("").trim_start();
    if tail.split(' ').next().and_then(|s| num(s, 3)) == Some(SLEEP_PAGE_STATUS as i64) {
        return None;
    }
    // combined: the last quoted field is the User-Agent.
    if let Some(ua) = last_quoted(tail) {
        if is_self_user_agent(&ua) {
            return None;
        }
    }
    let secs = days_from_civil(y, month, day) * 86_400 + hh * 3600 + mm * 60 + ss - offset_min * 60;
    Some((secs * 1000, uri.to_string()))
}

/// The last `"…"` field of a line (the combined format's User-Agent), unescaped quotes allowed.
fn last_quoted(s: &str) -> Option<String> {
    let t = s.trim_end();
    let body = t.strip_suffix('"')?;
    let bytes = body.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i] == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            return Some(body[i + 1..].to_string());
        }
    }
    None
}

fn parse_caddy(line: &str) -> Option<(i64, String)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ts = v.get("ts")?.as_f64().filter(|t| t.is_finite())?;
    if v.get("status").and_then(Value::as_u64) == Some(SLEEP_PAGE_STATUS as u64) {
        return None;
    }
    let req = v.get("request")?;
    if let Some(uas) = req.get("headers").and_then(|h| h.get("User-Agent")).and_then(Value::as_array) {
        if uas.iter().any(|u| u.as_str().is_some_and(is_self_user_agent)) {
            return None;
        }
    }
    let uri = req.get("uri")?.as_str()?;
    Some(((ts * 1000.0).round() as i64, uri.to_string()))
}

/// parseLastVisit: the newest page request (unix ms) in a chunk of access-log text.
pub fn parse(tail: &str) -> Option<i64> {
    tail.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| if l.starts_with('{') { parse_caddy(l) } else { parse_clf(l) })
        .filter(|(_, uri)| is_page_request(uri))
        .map(|(t, _)| t)
        .max()
}

/// What one access log says.
pub(crate) struct LogLook {
    /// Unix ms of its newest page request, in the part that is read.
    pub visit: Option<i64>,
    /// When it was last written to.
    pub changed_ms: i64,
}

/// Reads the last 64 KB of a log, its first partial line dropped.
fn look_at(file: &Path) -> std::io::Result<LogLook> {
    let mut f = std::fs::File::open(file)?;
    let meta = f.metadata()?;
    let changed_ms = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let len = meta.len().min(TAIL_BYTES);
    let start = meta.len() - len;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let whole = if start > 0 { text.find('\n').map_or("", |nl| &text[nl + 1..]) } else { &*text };
    Ok(LogLook { visit: parse(whole), changed_ms })
}

/// The site's access logs that are there; an `Err` is one that could not be read.
pub(crate) fn look(logs_dir: &Path, site: &str) -> Vec<std::io::Result<LogLook>> {
    let dir = logs_dir.join("sites").join(site);
    let kept = LOG_FILES.iter().map(|n| crate::services::log_rotation::beside(&dir.join(n), ".1"));
    let files = LOG_FILES.iter().map(|n| dir.join(n)).chain(kept).chain(rolled_by_caddy(&dir));
    files.map(|f| look_at(&f)).filter(|l| !matches!(l, Err(e) if e.kind() == std::io::ErrorKind::NotFound)).collect()
}

/// lastVisit: unix ms of the site's newest page request, or None. Never fails.
pub fn last_visit(logs_dir: &Path, site: &str) -> Option<i64> {
    look(logs_dir, site).into_iter().flatten().filter_map(|l| l.visit).max()
}

/// The newest of the logs Caddy or FrankenPHP put aside; the time in their name sorts them.
fn rolled_by_caddy(dir: &Path) -> Option<std::path::PathBuf> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| name(p).starts_with("access-") && name(p).ends_with(".log")).max()
}

/// Unix ms as Electron's `Date.toISOString()` (`2026-10-10T12:04:05.000Z`).
pub fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Right after a rotation the log is empty: the visit is in what was kept of it.
    #[test]
    fn log_rotation_keeps_the_last_visit() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("sites").join("shop");
        std::fs::create_dir_all(&dir).unwrap();
        let line = |day: u32, uri: &str| format!("127.0.0.1 - - [{day:02}/Oct/2026:12:00:00 +0000] \"GET {uri} HTTP/1.1\" 200 5 \"-\" \"Mozilla/5.0\"\n");
        let caddy = |ts: u64| format!("{{\"ts\":{ts},\"status\":200,\"request\":{{\"uri\":\"/\"}}}}\n");
        for log in LOG_FILES {
            std::fs::write(dir.join(log), "").unwrap();
            std::fs::write(dir.join(format!("{log}.1")), line(10, "/")).unwrap();
            assert_eq!(last_visit(t.path(), "shop").map(iso).as_deref(), Some("2026-10-10T12:00:00.000Z"), "{log}");
            // Only assets since the cut.
            std::fs::write(dir.join(log), line(11, "/app.css")).unwrap();
            assert_eq!(last_visit(t.path(), "shop").map(iso).as_deref(), Some("2026-10-10T12:00:00.000Z"), "{log}");
            std::fs::write(dir.join(log), line(12, "/")).unwrap();
            assert_eq!(last_visit(t.path(), "shop").map(iso).as_deref(), Some("2026-10-12T12:00:00.000Z"), "{log}");
            for f in [log.to_string(), format!("{log}.1")] {
                std::fs::remove_file(dir.join(f)).unwrap();
            }
        }
        // Caddy and FrankenPHP name theirs by the time of the cut; the newest one counts.
        std::fs::write(dir.join("access-2026-10-01T00-00-00.000-size.log"), caddy(1_790_000_000)).unwrap();
        std::fs::write(dir.join("access-2026-11-01T00-00-00.000-size.log"), caddy(1_794_150_000)).unwrap();
        std::fs::write(dir.join("access.log"), "").unwrap();
        assert_eq!(last_visit(t.path(), "shop"), Some(1_794_150_000_000));
    }

    #[test]
    fn newest_page_view_across_formats_like_electron() {
        let combined = concat!(
            "127.0.0.1 - - [10/Oct/2026:15:04:05 +0300] \"GET / HTTP/1.1\" 200 512 \"-\" \"Mozilla/5.0\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:05:00 +0300] \"GET /app.css HTTP/1.1\" 200 10 \"-\" \"Mozilla/5.0\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:06:00 +0300] \"GET /wp-admin/install.php HTTP/1.1\" 200 10 \"-\" \"EnvKit/0.33.0\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:07:00 +0300] \"GET / HTTP/1.1\" 503 10 \"-\" \"Mozilla/5.0\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:08:00 +0300] \"GET /build/app.js HTTP/1.1\" 200 1 \"-\" \"x\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:09:00 +0300] \"GET /@vite/client HTTP/1.1\" 200 1 \"-\" \"x\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:10:00 +0300] \"GET /__envkit/live HTTP/1.1\" 200 1 \"-\" \"x\"\n",
            "127.0.0.1 - - [10/Oct/2026:15:11:00 +0300] \"GET /cut-off",
        );
        let t = parse(combined).unwrap();
        assert_eq!(iso(t), "2026-10-10T12:04:05.000Z", "only the first line is a page view, +0300 → UTC");
        let common = "::1 - - [01/Jan/2027:00:00:30 -0130] \"POST /login?x=1 HTTP/2.0\" 302 0\n";
        assert_eq!(iso(parse(common).unwrap()), "2027-01-01T01:30:30.000Z", "common has no UA: counts");
        let caddy = concat!(
            "{\"ts\":1794150000.25,\"status\":200,\"request\":{\"uri\":\"/dashboard\",\"headers\":{\"User-Agent\":[\"Mozilla\"]}}}\n",
            "{\"ts\":1794150100,\"status\":503,\"request\":{\"uri\":\"/\"}}\n",
            "{\"ts\":1794150200,\"status\":200,\"request\":{\"uri\":\"/\",\"headers\":{\"User-Agent\":[\"EnvKit/1\"]}}}\n",
            "{\"ts\":1794150300,\"status\":200,\"request\":{\"uri\":\"/logo.png\"}}\n",
        );
        assert_eq!(parse(caddy), Some(1_794_150_000_250));
        assert_eq!(parse("garbage\n\n"), None);
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");

        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("sites").join("shop");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(last_visit(t.path(), "shop"), None);
        std::fs::write(dir.join("access.log"), combined).unwrap();
        std::fs::write(dir.join("apache-access.log"), common).unwrap();
        assert_eq!(last_visit(t.path(), "shop").map(iso).as_deref(), Some("2027-01-01T01:30:30.000Z"), "the newer of the two logs");
        std::fs::write(dir.join("access.log"), "").unwrap();
        std::fs::remove_file(dir.join("apache-access.log")).unwrap();
        assert_eq!(last_visit(t.path(), "shop"), None);
        std::fs::write(dir.join("access.log.1"), combined).unwrap();
        assert_eq!(last_visit(t.path(), "shop").map(iso).as_deref(), Some("2026-10-10T12:04:05.000Z"), "the log was just rotated");
        std::fs::remove_file(dir.join("access.log.1")).unwrap();
        // Only the last 64 KB is read; its first partial line is dropped.
        let mut big = "x".repeat(70 * 1024);
        big.push('\n');
        big.push_str(common);
        std::fs::write(dir.join("access.log"), &big).unwrap();
        assert!(last_visit(t.path(), "shop").is_some());
    }
}
