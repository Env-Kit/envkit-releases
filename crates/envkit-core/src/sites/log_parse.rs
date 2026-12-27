//! Structured log entries (Logs viewer v2), ported from Electron's `shared/log-parse.ts`
//! and the timestamp rules of `shared/log-entry.ts`: the text of a log window becomes
//! ENTRIES (a head line plus the lines that belong to it: a stack trace, a Postgres DETAIL, a
//! PHP "Stack trace"), each with a level, timestamp, channel, byte offset and, for access logs,
//! the request fields. The renderer parses live appends with the TypeScript original, so the
//! rules here must stay the same (formats, heads, grouping, detection).
//!
//! JS regexes are ASCII for `\d`/`\w`; the patterns below spell those classes out so the
//! Unicode-aware `regex` crate matches the same lines.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

/// Longest `message` kept on an entry (the full text is in `text`).
pub const MAX_MESSAGE_CHARS: usize = 500;
/// Lines one entry may hold before the next line starts a new one.
pub const MAX_ENTRY_LINES: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Laravel,
    Php,
    NginxError,
    ApacheError,
    Access,
    Mysql,
    Postgres,
    Redis,
    Caddy,
    Generic,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Laravel => "laravel",
            Format::Php => "php",
            Format::NginxError => "nginx-error",
            Format::ApacheError => "apache-error",
            Format::Access => "access",
            Format::Mysql => "mysql",
            Format::Postgres => "postgres",
            Format::Redis => "redis",
            Format::Caddy => "caddy",
            Format::Generic => "generic",
        }
    }
    /// Formats where lines without a head of their own continue the entry above. Caddy writes one
    /// line per entry; a plain line between them (why it didn't start) stands alone.
    fn groups(self) -> bool {
        !matches!(self, Format::Access | Format::Caddy)
    }
}

const DETECT_ORDER: [Format; 9] = [Format::Laravel, Format::Access, Format::NginxError, Format::ApacheError, Format::Php, Format::Mysql, Format::Postgres, Format::Redis, Format::Caddy];

#[derive(Clone, Debug, PartialEq)]
pub struct Access {
    pub ip: String,
    pub method: String,
    pub path: String,
    pub protocol: Option<String>,
    pub status: u32,
    pub bytes: Option<u64>,
    pub referer: Option<String>,
    pub agent: Option<String>,
    pub duration_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Head {
    ts: Option<String>,
    time: Option<i64>,
    level: &'static str,
    channel: Option<String>,
    message: String,
    access: Option<Access>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub offset: u64,
    pub length: u64,
    pub level: &'static str,
    pub ts: Option<String>,
    pub time: Option<i64>,
    pub channel: Option<String>,
    pub message: String,
    pub text: String,
    pub lines: usize,
    pub headed: bool,
    pub access: Option<Access>,
}

impl Entry {
    /// The renderer's ParsedEntry.
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("offset".into(), json!(self.offset));
        o.insert("length".into(), json!(self.length));
        o.insert("level".into(), json!(self.level));
        o.insert("ts".into(), json!(self.ts));
        o.insert("time".into(), json!(self.time));
        o.insert("channel".into(), json!(self.channel));
        o.insert("message".into(), json!(self.message));
        o.insert("text".into(), json!(self.text));
        o.insert("lines".into(), json!(self.lines));
        o.insert("headed".into(), json!(self.headed));
        if let Some(a) = &self.access {
            o.insert(
                "access".into(),
                json!({ "ip": a.ip, "method": a.method, "path": a.path, "protocol": a.protocol, "status": a.status, "bytes": a.bytes,
                        "referer": a.referer, "agent": a.agent, "durationMs": a.duration_ms }),
            );
        }
        Value::Object(o)
    }
}

fn re(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

macro_rules! regex {
    ($name:ident, $pat:expr) => {
        fn $name() -> Option<&'static Regex> {
            static CELL: OnceLock<Option<Regex>> = OnceLock::new();
            re(&CELL, $pat)
        }
    };
}

// ---------------------------------------------------------------- levels

/// A level word as written in a log (`ERROR`, `warn`, `Note`, `DEBUG2`) → its level.
pub fn level_from_word(word: Option<&str>) -> &'static str {
    let Some(w) = word else { return "none" };
    let w = w.trim().to_lowercase();
    if w.len() == 6 && w.starts_with("debug") && w.as_bytes()[5].is_ascii_digit() {
        return "debug";
    }
    match w.as_str() {
        "emergency" | "emerg" | "panic" => "emergency",
        "alert" => "alert",
        "critical" | "crit" | "fatal" | "fatal error" | "parse error" => "critical",
        "catchable fatal error" | "recoverable fatal error" | "error" | "err" => "error",
        "warning" | "warn" => "warning",
        "notice" | "note" | "deprecated" | "strict standards" => "notice",
        "info" | "information" | "log" | "system" | "verbose" => "info",
        "debug" | "trace" => "debug",
        _ => "none",
    }
}

regex!(error_re, r"(?i)\b(?:fatal|emerg(?:ency)?|alert|crit(?:ical)?|error|err|panic|exception|failed|failure|denied|refused)\b|\[(?:error|crit|alert|emerg)\]|\bE[0-9]{4}\b|PHP (?:Fatal|Parse) error");
regex!(warn_re, r"(?i)\b(?:warn(?:ing)?|deprecated)\b|\[warn\]");
regex!(debug_re, r"(?i)\b(?:debug|trace|verbose)\b");
regex!(info_re, r"(?i)\b(?:info|log|note|notice|starting|started|ready|listening)\b");

fn is(r: Option<&Regex>, s: &str) -> bool {
    r.is_some_and(|r| r.is_match(s))
}

/// Heuristic severity of a free-form line (guessLineLevel), as an entry level.
fn guess_level(line: &str) -> &'static str {
    if line.trim().is_empty() {
        return "none";
    }
    if is(error_re(), line) {
        "error"
    } else if is(warn_re(), line) {
        "warning"
    } else if is(debug_re(), line) {
        "debug"
    } else if is(info_re(), line) {
        "info"
    } else {
        "none"
    }
}

regex!(level_token_re, r"(?is)^(INFO|WARN|WARNING|ERROR|DEBUG|TRACE)[ \t]+(.*)$");
regex!(tracing_target_re, r"(?s)^((?:[^\s:]|::)+):\s+(.*)$");

fn level_prefix(text: &str) -> Option<(&'static str, Option<String>, String)> {
    let c = level_token_re()?.captures(text.trim_start())?;
    let level = level_from_word(c.get(1).map(|m| m.as_str()));
    if level == "none" {
        return None;
    }
    let body = c.get(2).map_or("", |m| m.as_str());
    if let Some(t) = tracing_target_re().and_then(|r| r.captures(body)) {
        return Some((level, Some(t[1].to_string()), t[2].to_string()));
    }
    Some((level, None, body.to_string()))
}

regex!(log_timestamp_re, r"^[ \t]{0,4}(\[?[0-9]{4}[-/][0-9]{2}[-/][0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:[.,][0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2}| [A-Z]{2,5})?\]?|\[[0-9]{2}-[A-Za-z]{3}-[0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?: [A-Za-z/_]+)?\]|[0-9]+:[A-Z] [0-9]{2} [A-Za-z]{3} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?)");
regex!(generic_rest_re, r"^[\s:\]-]+");

struct Generic {
    ts: Option<String>,
    time: Option<i64>,
    level: &'static str,
    channel: Option<String>,
    message: String,
}

/// A generic line's timestamp (when it has one) plus a leading level token (genericBody).
fn generic_body(line: &str) -> Option<Generic> {
    let m = log_timestamp_re().and_then(|r| r.captures(line));
    let rest = match &m {
        Some(c) => {
            let after = &line[c.get(0).map_or(0, |g| g.end())..];
            generic_rest_re().map_or(after.to_string(), |r| r.replace(after, "").into_owned())
        }
        None => line.to_string(),
    };
    let leveled = level_prefix(if m.is_some() { &rest } else { line });
    if m.is_none() && leveled.is_none() {
        return None;
    }
    let ts_raw = m.as_ref().and_then(|c| c.get(1)).map(|g| g.as_str().to_string());
    let (level, channel, message) = match leveled {
        Some((l, c, msg)) => (l, c, msg),
        None => (guess_level(line), None, rest),
    };
    Some(Generic {
        ts: ts_raw.as_ref().map(|t| t.trim_start_matches('[').trim_end_matches(']').to_string()),
        time: ts_raw.as_deref().and_then(timestamp_ms),
        level,
        channel,
        message,
    })
}

// ---------------------------------------------------------------- time

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month(name: &str) -> Option<i64> {
    let n = name.to_lowercase();
    MONTHS.iter().position(|m| *m == n).map(|i| i as i64)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1-12), any day count.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Epoch ms of a wall-clock time read as UTC (Date.UTC, month 0-11; overflowing days roll on).
fn utc_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, ms: i64) -> i64 {
    let y = y + mo.div_euclid(12);
    let mo = mo.rem_euclid(12);
    (days_from_civil(y, mo + 1, 1) + d - 1) * 86_400_000 + h * 3_600_000 + mi * 60_000 + s * 1000 + ms
}

/// The local zone's offset (ms) at an instant, from the C library's / Windows' zone rules.
fn local_offset_ms(epoch_ms: i64) -> i64 {
    let secs = epoch_ms.div_euclid(1000);
    let t = crate::sites::cron::local_tm(secs);
    let wall = utc_ms(t.year as i64, t.month as i64 - 1, t.dom as i64, t.hour as i64, t.minute as i64, t.second as i64, 0) / 1000;
    (wall - secs) * 1000
}

/// `new Date(y, mo, d, h, mi, s, ms).getTime()`: the wall time read in the local zone.
fn local_ms(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, ms: i64) -> i64 {
    let as_utc = utc_ms(y, mo, d, h, mi, s, ms);
    let mut guess = as_utc - local_offset_ms(as_utc);
    guess = as_utc - local_offset_ms(guess);
    guess
}

#[allow(clippy::too_many_arguments)]
fn build(utc: bool, y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, ms: i64) -> Option<i64> {
    if !(0..=11).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(if utc { utc_ms(y, mo, d, h, mi, s, ms) } else { local_ms(y, mo, d, h, mi, s, ms) })
}

fn frac_ms(frac: Option<&str>) -> i64 {
    frac.map_or(0, |f| (format!("0.{f}").parse::<f64>().unwrap_or(0.0) * 1000.0).trunc() as i64)
}

fn is_utc_name(zone: Option<&str>) -> bool {
    matches!(zone.map(|z| z.trim().to_uppercase()).as_deref(), Some("UTC" | "GMT" | "Z"))
}

regex!(iso_re, r"^\[?([0-9]{4})[-/]([0-9]{2})[-/]([0-9]{2})[ T]([0-9]{2}):([0-9]{2}):([0-9]{2})(?:[.,]([0-9]+))?(Z|[+-][0-9]{2}:?[0-9]{2}| [A-Z]{2,5})?\]?$");
regex!(php_ts_re, r"^\[([0-9]{2})-([A-Za-z]{3})-([0-9]{4}) ([0-9]{2}):([0-9]{2}):([0-9]{2})(?: ([A-Za-z/_]+))?\]$");
regex!(redis_ts_re, r"^[0-9]+:[A-Z] ([0-9]{2}) ([A-Za-z]{3}) ([0-9]{4}) ([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]+))?$");

fn n(c: &regex::Captures, i: usize) -> i64 {
    c.get(i).and_then(|m| m.as_str().parse().ok()).unwrap_or(0)
}

/// Epoch ms of a timestamp (log-entry.ts timestampMs): an explicit zone is honoured, anything
/// else is local time; unparseable is None.
pub fn timestamp_ms(ts: &str) -> Option<i64> {
    if let Some(c) = iso_re().and_then(|r| r.captures(ts)) {
        let zone = c.get(8).map(|m| m.as_str());
        let (y, mo) = (n(&c, 1), n(&c, 2) - 1);
        let (d, h, mi, s, ms) = (n(&c, 3), n(&c, 4), n(&c, 5), n(&c, 6), frac_ms(c.get(7).map(|m| m.as_str())));
        if let Some(z) = zone.filter(|z| z.starts_with(['+', '-'])) {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits = z[1..].replace(':', "");
            let hh: i64 = digits.get(0..2).and_then(|v| v.parse().ok()).unwrap_or(0);
            let mm: i64 = digits.get(2..4).and_then(|v| v.parse().ok()).unwrap_or(0);
            return build(true, y, mo, d, h, mi, s, ms).map(|t| t - sign * (hh * 60 + mm) * 60_000);
        }
        return build(zone == Some("Z") || is_utc_name(zone), y, mo, d, h, mi, s, ms);
    }
    if let Some(c) = php_ts_re().and_then(|r| r.captures(ts)) {
        let mo = month(&c[2])?;
        return build(is_utc_name(c.get(7).map(|m| m.as_str())), n(&c, 3), mo, n(&c, 1), n(&c, 4), n(&c, 5), n(&c, 6), 0);
    }
    if let Some(c) = redis_ts_re().and_then(|r| r.captures(ts)) {
        let mo = month(&c[2])?;
        return build(false, n(&c, 3), mo, n(&c, 1), n(&c, 4), n(&c, 5), n(&c, 6), frac_ms(c.get(7).map(|m| m.as_str())));
    }
    None
}

regex!(access_time_re, r"^([0-9]{2})/([A-Za-z]{3})/([0-9]{4}):([0-9]{2}):([0-9]{2}):([0-9]{2}) ([+-])([0-9]{2})([0-9]{2})$");
fn access_time_ms(ts: &str) -> Option<i64> {
    let c = access_time_re()?.captures(ts)?;
    let mo = month(&c[2])?;
    let off = if &c[7] == "-" { -1 } else { 1 } * (n(&c, 8) * 60 + n(&c, 9));
    Some(utc_ms(n(&c, 3), mo, n(&c, 1), n(&c, 4), n(&c, 5), n(&c, 6), 0) - off * 60_000)
}

regex!(apache_time_re, r"^[A-Za-z]{3} ([A-Za-z]{3}) ([0-9]{2}) ([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]+))? ([0-9]{4})$");
fn apache_time_ms(ts: &str) -> Option<i64> {
    let c = apache_time_re()?.captures(ts)?;
    let mo = month(&c[1])?;
    Some(local_ms(n(&c, 7), mo, n(&c, 2), n(&c, 3), n(&c, 4), n(&c, 5), frac_ms(c.get(6).map(|m| m.as_str()))))
}

regex!(mysql5_time_re, r"^([0-9]{2})([0-9]{2})([0-9]{2}) {1,2}([0-9]{1,2}):([0-9]{2}):([0-9]{2})$");
regex!(two_space_digit, r" {2}([0-9]):");
regex!(one_space_digit, r" ([0-9]):");
fn mysql_time_ms(ts: &str) -> Option<i64> {
    if let Some(c) = mysql5_time_re().and_then(|r| r.captures(ts)) {
        return Some(local_ms(2000 + n(&c, 1), n(&c, 2) - 1, n(&c, 3), n(&c, 4), n(&c, 5), n(&c, 6), 0));
    }
    let a = two_space_digit().map_or(ts.to_string(), |r| r.replacen(ts, 1, " 0$1:").into_owned());
    let b = one_space_digit().map_or(a.clone(), |r| r.replacen(&a, 1, " 0$1:").into_owned());
    timestamp_ms(&b)
}

regex!(redis_time_re, r"^([0-9]{2}) ([A-Za-z]{3}) ([0-9]{4}) ([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]+))?$");
fn redis_time(ts: &str) -> Option<i64> {
    let c = redis_time_re()?.captures(ts)?;
    let mo = month(&c[2])?;
    Some(local_ms(n(&c, 3), mo, n(&c, 1), n(&c, 4), n(&c, 5), n(&c, 6), frac_ms(c.get(7).map(|m| m.as_str()))))
}

// ---------------------------------------------------------------- head lines

regex!(laravel_re, r"^\[([0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:?[0-9]{2})?)\] ([A-Za-z0-9_-]+)\.([A-Za-z]+): ?(.*)$");
regex!(php_re, r"^(\[[0-9]{2}-[A-Za-z]{3}-[0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?: [A-Za-z/_+-]+)?\]) (?:(PHP) )?(?:(Fatal error|Parse error|Catchable fatal error|Recoverable fatal error|Warning|Notice|Deprecated|Strict Standards|Stack trace|NOTICE|WARNING|ERROR|ALERT|DEBUG)(?::|\b))?\s*(.*)$");
regex!(nginx_error_re, r"^([0-9]{4}/[0-9]{2}/[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}) \[([A-Za-z0-9_]+)\] ([0-9]+)#[0-9]+: (?:\*[0-9]+ )?(.*)$");
regex!(apache_error_re, r"^\[((?:[A-Z][a-z]{2} ){2}[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)? [0-9]{4})\] \[(?:([A-Za-z0-9_-]+):)?([A-Za-z0-9_]+)\](?: \[pid [0-9]+(?::tid [0-9]+)?\])?(?: \[client [^\]]+\])? ?(.*)$");
regex!(access_re, r#"^(\S+) \S+ \S+ \[([0-9]{2}/[A-Za-z]{3}/[0-9]{4}:[0-9]{2}:[0-9]{2}:[0-9]{2} [+-][0-9]{4})\] "([A-Z]+|-) ?([^" ]*)(?: (HTTP/[0-9.]+))?" ([0-9]{3}) ([0-9]+|-)(?: "((?:[^"\\]|\\.)*)" "((?:[^"\\]|\\.)*)")?(?: ([0-9]+(?:\.[0-9]+)?))?"#);
regex!(mysql_re, r"^([0-9]{4}-[0-9]{2}-[0-9]{2}[T ]\s?[0-9]{1,2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})?|[0-9]{6} {1,2}[0-9]{1,2}:[0-9]{2}:[0-9]{2}) +(?:([0-9]+) )?\[([A-Za-z0-9_]+)\](?: \[(MY-[0-9]+)\])?(?: \[([A-Za-z0-9_]+)\])? ?(.*)$");
regex!(mysql_sub_re, r"^([A-Za-z][A-Za-z0-9_-]{1,24}): ");
regex!(postgres_re, r"^([0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)? ?(?:[A-Z]{2,5}|[+-][0-9]{2}(?::?[0-9]{2})?)?) \[([0-9]+)\] (?:(\S+?)@(\S+) )?(DEBUG[0-9]|INFO|NOTICE|WARNING|ERROR|LOG|FATAL|PANIC|DETAIL|HINT|STATEMENT|CONTEXT|QUERY|LOCATION):\s+(.*)$");
regex!(pg_zone_h, r" ([+-][0-9]{2})$");
regex!(pg_zone_hm, r" ([+-][0-9]{2}:[0-9]{2})$");
regex!(redis_re, r"^([0-9]+):([XCSM]) ([0-9]{2} [A-Za-z]{3} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?) ([.\-*#]) (.*)$");
regex!(artisan_task_re, r"^[ \t]{1,4}([0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2})[ \t]+(\S.*?[ \t](RUNNING|DONE|FAIL))[ \t]*$");
regex!(artisan_old_re, r"^\[([0-9]{4}-[0-9]{2}-[0-9]{2}[ T][0-9]{2}:[0-9]{2}:[0-9]{2}(?:Z|[+-][0-9]{2}:?[0-9]{2})?)\](?:\[([^\]]*)\])? ?(Processing|Processed|Failed|Running scheduled command):[ \t]*(.*)$");
regex!(php_frame_re, r"^[0-9]+\.\s");

/// `cap`: at most MAX_MESSAGE_CHARS characters, then an ellipsis.
fn cap(s: &str) -> String {
    match s.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn head(ts: &str, time: Option<i64>, level: &'static str, channel: Option<String>, message: String) -> Head {
    Head { ts: Some(ts.to_string()), time, level, channel, message, access: None }
}

fn artisan_head(line: &str) -> Option<Head> {
    if let Some(c) = artisan_task_re().and_then(|r| r.captures(line)) {
        let level = if &c[3] == "FAIL" { "error" } else { "info" };
        return Some(head(&c[1], timestamp_ms(&c[1]), level, None, c[2].to_string()));
    }
    if line.starts_with("{\"") && line.contains("\"timestamp\":\"") {
        return artisan_json_head(line);
    }
    let c = artisan_old_re()?.captures(line)?;
    let level = if &c[3] == "Failed" { "error" } else { "info" };
    let channel = c.get(2).map(|m| m.as_str().to_string()).filter(|s| !s.is_empty());
    Some(head(&c[1], timestamp_ms(&c[1]), level, channel, format!("{}: {}", &c[3], c[4].trim())))
}

fn artisan_json_head(line: &str) -> Option<Head> {
    let o: Value = serde_json::from_str(line).ok()?;
    let ts = o.get("timestamp")?.as_str()?;
    o.get("job")?.as_str()?;
    let time = timestamp_ms(ts)?;
    let level = level_from_word(o.get("level").and_then(Value::as_str));
    let parts: Vec<&str> = ["job", "status", "message"].iter().filter_map(|k| o.get(*k).and_then(Value::as_str)).filter(|s| !s.is_empty()).collect();
    Some(Head {
        ts: Some(ts.to_string()),
        time: Some(time),
        level: if level == "none" { "info" } else { level },
        channel: o.get("queue").and_then(Value::as_str).map(str::to_string),
        message: parts.join(" "),
        access: None,
    })
}

/// A line of Caddy's JSON log (also FrankenPHP's and a site's access log under them):
/// `{"level":"info","ts":1766650000.12,"logger":"tls","msg":"…",…}`.
fn caddy_object(line: &str) -> Option<Value> {
    if !line.starts_with("{\"") || !line.contains("\"ts\":") {
        return None;
    }
    let o: Value = serde_json::from_str(line).ok()?;
    (o["level"].is_string() && (o["ts"].is_number() || o["ts"].is_string())).then_some(o)
}

/// A Caddy line as an entry head. A request line reads `GET shop.test/cart 502: dial tcp …`; the
/// fields the message leaves out are shown when the entry is opened (entryDetails).
fn caddy_head(line: &str) -> Option<Head> {
    let o = caddy_object(line)?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let (ts, time) = match o["ts"].as_str() {
        Some(s) => (s.to_string(), timestamp_ms(s)),
        // As written: serde_json reads a float to within its last digit.
        None => (line.split_once("\"ts\":").map_or("", |(_, r)| r.split([',', '}']).next().unwrap_or_default()).trim().to_string(), o["ts"].as_f64().map(|t| (t * 1000.0).round() as i64)),
    };
    let mut message = text(&o["msg"]);
    let r = &o["request"];
    if !text(&r["uri"]).is_empty() {
        let status = if o["status"].is_number() { o["status"].to_string() } else { String::new() };
        let request = [text(&r["method"]), text(&r["host"]) + &text(&r["uri"]), status].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        message = if message.is_empty() || message == "handled request" { request } else { format!("{request}: {message}") };
    }
    // An error's reason is a field of its own (`"msg":"…","error":"…"`).
    let error = text(&o["error"]);
    if !error.is_empty() {
        message = if message.is_empty() { error } else { format!("{message}: {error}") };
    }
    let channel = Some(text(&o["logger"])).filter(|s| !s.is_empty());
    Some(head(&ts, time, level_from_word(o["level"].as_str()), channel, message))
}

fn access_level(status: u32) -> &'static str {
    match status {
        500.. => "error",
        400..=499 => "warning",
        300..=399 => "notice",
        _ => "info",
    }
}

fn unescape_quoted(s: Option<&str>) -> Option<String> {
    let s = s?;
    if s.is_empty() || s == "-" {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(ch) = it.next() {
        if ch == '\\' {
            match it.next() {
                Some(next) => out.push(next),
                None => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// End index (exclusive, bytes) of the balanced JSON object/array starting at `s[start]`.
fn json_end(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    if !matches!(b.get(start), Some(b'{' | b'[')) {
        return None;
    }
    let (mut depth, mut in_str, mut i) = (0i32, false, start);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
        } else if c == b'{' || c == b'[' {
            depth += 1;
        } else if c == b'}' || c == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

fn loose_json_ok(s: &str) -> bool {
    serde_json::from_str::<Value>(&s.replace("\r\n", "\\n").replace('\n', "\\n").replace('\t', "\\t")).is_ok()
}

/// splitMonolog: the message part of `message {context} [extra]`, when the rest is JSON.
fn split_monolog(body: &str) -> Option<&str> {
    let mut tries = 0;
    for (i, _) in body.match_indices(' ') {
        if tries >= 24 {
            break;
        }
        let c = body.as_bytes().get(i + 1);
        if !matches!(c, Some(b'{' | b'[')) {
            continue;
        }
        tries += 1;
        let Some(end1) = json_end(body, i + 1) else { continue };
        if !loose_json_ok(&body[i + 1..end1]) {
            continue;
        }
        let rest = body[end1..].trim();
        if rest.is_empty() {
            return Some(&body[..i]);
        }
        if rest.starts_with(['{', '[']) && json_end(rest, 0) == Some(rest.len()) && loose_json_ok(rest) {
            return Some(&body[..i]);
        }
    }
    None
}

/// A Monolog head line's message without its `{context} [extra]` (monologListMessage).
fn monolog_list_message(body: &str) -> String {
    let mut m = body.to_string();
    for _ in 0..2 {
        let t = m.trim_end();
        let stripped = t.strip_suffix(" []").or_else(|| t.strip_suffix(" {}"));
        match stripped {
            Some(s) => m = s.to_string(),
            None => break,
        }
    }
    if m.ends_with('}') || m.ends_with(']') {
        if let Some(msg) = split_monolog(&m) {
            return msg.to_string();
        }
    }
    match m.find(" {\"") {
        Some(open) if open > 0 => m[..open].to_string(),
        _ => m,
    }
}

/// The head of an entry in `format`, or None when the line continues the entry above.
fn parse_head(format: Format, line: &str) -> Option<Head> {
    match format {
        Format::Laravel => {
            let Some(c) = laravel_re().and_then(|r| r.captures(line)) else {
                return artisan_head(line).map(|a| Head { message: cap(&a.message), ..a });
            };
            Some(head(&c[1], timestamp_ms(&c[1]), level_from_word(Some(&c[3])), Some(c[2].to_string()), cap(&monolog_list_message(&c[4]))))
        }
        Format::Php => {
            let c = php_re()?.captures(line)?;
            let word = c.get(3).map(|m| m.as_str());
            let rest = c.get(4).map_or("", |m| m.as_str());
            if word == Some("Stack trace") || (c.get(2).is_some() && word.is_none() && is(php_frame_re(), rest)) {
                return None;
            }
            let ts = &c[1][1..c[1].len() - 1];
            let level = match word {
                Some(w) => level_from_word(Some(w)),
                None => guess_level(rest),
            };
            Some(head(ts, timestamp_ms(&c[1]), level, None, cap(rest)))
        }
        Format::NginxError => {
            let c = nginx_error_re()?.captures(line)?;
            Some(head(&c[1], timestamp_ms(&c[1]), level_from_word(Some(&c[2])), None, cap(&c[4])))
        }
        Format::ApacheError => {
            let c = apache_error_re()?.captures(line)?;
            let channel = c.get(2).map(|m| m.as_str().to_string());
            Some(head(&c[1], apache_time_ms(&c[1]), level_from_word(Some(&c[3])), channel, cap(&c[4])))
        }
        Format::Access => {
            let c = access_re()?.captures(line)?;
            let status: u32 = c[6].parse().unwrap_or(0);
            let access = Access {
                ip: c[1].to_string(),
                method: c[3].to_string(),
                path: c[4].to_string(),
                protocol: c.get(5).map(|m| m.as_str().to_string()),
                status,
                bytes: if &c[7] == "-" { None } else { c[7].parse().ok() },
                referer: unescape_quoted(c.get(8).map(|m| m.as_str())),
                agent: unescape_quoted(c.get(9).map(|m| m.as_str())),
                duration_ms: c.get(10).and_then(|m| m.as_str().parse::<f64>().ok()).map(|s| (s * 1000.0 * 10.0).round() / 10.0),
            };
            let mut h = head(&c[2], access_time_ms(&c[2]), access_level(status), None, cap(&format!("{} {}", &c[3], &c[4])));
            h.access = Some(access);
            Some(h)
        }
        Format::Mysql => {
            let c = mysql_re()?.captures(line)?;
            let mut message = c[6].to_string();
            let mut channel = c.get(5).map(|m| m.as_str().to_string());
            if channel.is_none() {
                if let Some(sub) = mysql_sub_re().and_then(|r| r.captures(&message)) {
                    let (name, len) = (sub[1].to_string(), sub[0].len());
                    channel = Some(name);
                    message = message[len..].to_string();
                }
            }
            Some(head(&c[1], mysql_time_ms(&c[1]), level_from_word(Some(&c[3])), channel, cap(&message)))
        }
        Format::Postgres => {
            let c = postgres_re()?.captures(line)?;
            if matches!(&c[5], "DETAIL" | "HINT" | "STATEMENT" | "CONTEXT" | "QUERY" | "LOCATION") {
                return None;
            }
            let a = pg_zone_h().map_or(c[1].to_string(), |r| r.replace(&c[1], " $1:00").into_owned());
            let b = pg_zone_hm().map_or(a.clone(), |r| r.replace(&a, "$1").into_owned());
            let channel = c.get(4).map(|db| format!("{}@{}", c.get(3).map_or("", |u| u.as_str()), db.as_str()));
            Some(head(&c[1], timestamp_ms(&b), level_from_word(Some(&c[5])), channel, cap(&c[6])))
        }
        Format::Redis => {
            let c = redis_re()?.captures(line)?;
            let level = match &c[4] {
                "." => "debug",
                "-" => "info",
                "*" => "notice",
                "#" => "warning",
                _ => "none",
            };
            let channel = match &c[2] {
                "M" => Some("master"),
                "S" => Some("replica"),
                "C" => Some("child"),
                "X" => Some("sentinel"),
                _ => None,
            };
            let time = timestamp_ms(&format!("1:M {}", &c[3])).or_else(|| redis_time(&c[3]));
            Some(head(&c[3], time, level, channel.map(str::to_string), cap(&c[5])))
        }
        Format::Caddy => match caddy_head(line) {
            Some(c) => Some(Head { message: cap(&c.message), ..c }),
            None => parse_head(Format::Generic, line),
        },
        Format::Generic => {
            if let Some(a) = artisan_head(line) {
                return Some(Head { message: cap(&a.message), ..a });
            }
            let g = generic_body(line)?;
            g.ts.as_ref()?;
            Some(Head { ts: g.ts, time: g.time, level: g.level, channel: g.channel, message: cap(&g.message), access: None })
        }
    }
}

// ---------------------------------------------------------------- ANSI, detection

regex!(ansi_re, r"\x1b\][^\x07\x1b\r\n]*(?:\x07|\x1b\\)?|\x1b\[[0-?]*[ -/]*[@-~]|\x1b[@-Z\\-_]");

/// Drop ANSI/VT escapes.
pub fn strip_ansi(text: &str) -> String {
    if !text.contains('\u{1b}') {
        return text.to_string();
    }
    ansi_re().map_or(text.to_string(), |r| r.replace_all(text, "").into_owned())
}

fn hinted(kind: Option<&str>, file: &str) -> Option<Format> {
    let file = file.to_lowercase();
    if file.contains("access") {
        return Some(Format::Access);
    }
    match kind {
        Some("laravel") => Some(Format::Laravel),
        Some("php") => Some(Format::Php),
        Some("nginx" | "site") => file.contains("error").then_some(Format::NginxError),
        Some("apache") => Some(Format::ApacheError),
        Some("mysql") => Some(Format::Mysql),
        Some("postgres") => Some(Format::Postgres),
        Some("redis" | "valkey") => Some(Format::Redis),
        _ => file.contains("laravel").then_some(Format::Laravel),
    }
}

/// Which format a log is written in (detectLogFormat): each parser is scored on the first 80
/// non-empty lines of `sample`; the hint (source kind, file name) only breaks ties.
pub fn detect_format(sample: &str, kind: Option<&str>, file: &str) -> Format {
    let lines: Vec<String> = sample.split('\n').map(|l| strip_ansi(l.strip_suffix('\r').unwrap_or(l))).filter(|l| !l.trim().is_empty()).take(80).collect();
    let preferred = hinted(kind, file);
    let order: Vec<Format> = match preferred {
        Some(p) => std::iter::once(p).chain(DETECT_ORDER.iter().copied().filter(|f| *f != p)).collect(),
        None => DETECT_ORDER.to_vec(),
    };
    let (mut best, mut best_score) = (Format::Generic, 0usize);
    for f in order {
        let score = lines
            .iter()
            .filter(|l| if f == Format::Caddy { caddy_object(l).is_some() } else { parse_head(f, l).is_some() || (f == Format::Postgres && is(postgres_re(), l)) })
            .count();
        if score > best_score {
            best = f;
            best_score = score;
        }
    }
    best
}

// ---------------------------------------------------------------- entries

struct Cur {
    head: Option<Head>,
    offset: u64,
    parts: Vec<String>,
    end: u64,
}

fn flush(format: Format, cur: Cur, out: &mut Vec<Entry>) {
    let first = &cur.parts[0];
    let text = cur.parts.join("\n");
    let lines = cur.parts.len();
    let length = cur.end - cur.offset;
    match cur.head {
        Some(h) => out.push(Entry { offset: cur.offset, length, level: h.level, ts: h.ts, time: h.time, channel: h.channel, message: h.message, text, lines, headed: true, access: h.access }),
        None => {
            let g = if matches!(format, Format::Generic | Format::Caddy) { generic_body(first) } else { None };
            let (level, channel, message) = match g {
                Some(g) => (g.level, g.channel, cap(&g.message)),
                None => (guess_level(first), None, cap(first)),
            };
            out.push(Entry { offset: cur.offset, length, level, ts: None, time: None, channel, message, text, lines, headed: false, access: None });
        }
    }
}

/// parseLogEntries for a window read from the file (no previous entry): `bytes` is the raw
/// window, `base` its offset in the file. Offsets are file bytes.
pub fn parse_entries(bytes: &[u8], format: Format, base: u64) -> Vec<Entry> {
    let groups = format.groups();
    let mut out: Vec<Entry> = vec![];
    let mut cur: Option<Cur> = None;
    let mut pos = base;
    let mut from = 0usize;
    while from < bytes.len() {
        let (nl, has_nl) = match bytes[from..].iter().position(|b| *b == b'\n') {
            Some(i) => (from + i, true),
            None => (bytes.len(), false),
        };
        let mut line_end = nl;
        if line_end > from && bytes[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        let line = strip_ansi(&String::from_utf8_lossy(&bytes[from..line_end]));
        let line_offset = pos;
        pos += (nl - from + usize::from(has_nl)) as u64;
        from = nl + 1;

        let head = parse_head(format, &line);
        if head.is_none() && groups {
            if let Some(c) = cur.as_mut().filter(|c| c.head.is_some() && c.parts.len() < MAX_ENTRY_LINES) {
                c.parts.push(line);
                c.end = pos;
                continue;
            }
        }
        if let Some(c) = cur.take() {
            flush(format, c, &mut out);
        }
        if line.is_empty() && head.is_none() {
            continue;
        }
        cur = Some(Cur { head, offset: line_offset, parts: vec![line], end: pos });
    }
    if let Some(c) = cur.take() {
        flush(format, c, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_caps() {
        assert_eq!(level_from_word(Some("ERROR")), "error");
        assert_eq!(level_from_word(Some("DEBUG2")), "debug");
        assert_eq!(level_from_word(Some("Fatal error")), "critical");
        assert_eq!(level_from_word(Some("nope")), "none");
        assert_eq!(cap(&"é".repeat(501)).chars().count(), 501);
        assert_eq!(guess_level("connection refused"), "error");
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp_ms("2026-10-14T18:20:01Z"), Some(1_792_002_001_000));
        assert_eq!(timestamp_ms("2026-10-14 18:20:01+02:00"), Some(1_792_002_001_000 - 7_200_000));
        assert_eq!(timestamp_ms("[14-Oct-2026 18:20:01 UTC]"), Some(1_792_002_001_000));
        assert_eq!(timestamp_ms("2026-10-14T18:20:01.250Z"), Some(1_792_002_001_250));
        assert_eq!(access_time_ms("14/Oct/2026:18:20:01 +0200"), Some(1_792_002_001_000 - 7_200_000));
        assert_eq!(timestamp_ms("garbage"), None);
        // No zone: local time, so it round-trips through the local offset.
        let local = timestamp_ms("2026-10-14 18:20:01");
        assert!(local.is_some_and(|t| (t - 1_792_002_001_000).abs() <= 14 * 3_600_000));
    }

    #[test]
    fn laravel_entries_group_stacks() {
        let text = "[2026-10-14 18:20:01] local.ERROR: Boom {\"exception\":\"[object] (RuntimeException(code: 0): Boom at /app/x.php:3)\n[stacktrace]\n#0 /app/vendor/laravel/framework/src/A.php(10): f()\n#1 {main}\n\"} \n[2026-10-14 18:20:02] local.INFO: next []\n";
        assert_eq!(detect_format(text, Some("laravel"), "laravel.log"), Format::Laravel);
        let e = parse_entries(text.as_bytes(), Format::Laravel, 100);
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].level, e[0].channel.as_deref(), e[0].message.as_str(), e[0].lines, e[0].offset), ("error", Some("local"), "Boom", 5, 100));
        assert!(e[0].text.contains("#0 /app/vendor/laravel"));
        assert_eq!(e[1].offset, 100 + e[0].length);
        assert_eq!((e[1].level, e[1].message.as_str()), ("info", "next"));
    }

    #[test]
    fn access_entries() {
        let text = "127.0.0.1 - - [14/Oct/2026:18:20:01 +0200] \"GET /a?b=1 HTTP/1.1\" 404 153 \"-\" \"curl/8.7.1\" 0.012\nnot a line\n";
        assert_eq!(detect_format(text, Some("nginx"), "access.log"), Format::Access);
        let e = parse_entries(text.as_bytes(), Format::Access, 0);
        assert_eq!(e.len(), 2, "access lines never group");
        let a = e[0].access.clone().unwrap_or_else(|| panic!("access"));
        assert_eq!((a.method.as_str(), a.path.as_str(), a.status, a.bytes, a.agent.as_deref(), a.duration_ms), ("GET", "/a?b=1", 404, Some(153), Some("curl/8.7.1"), Some(12.0)));
        assert_eq!((e[0].level, e[0].message.as_str()), ("warning", "GET /a?b=1"));
        assert!(!e[1].headed);
    }

    #[test]
    fn nginx_php_generic() {
        let ng = "2026/10/14 18:20:01 [error] 12#0: *3 open() failed\n";
        assert_eq!(detect_format(ng, Some("nginx"), "error.log"), Format::NginxError);
        let e = parse_entries(ng.as_bytes(), Format::NginxError, 0);
        assert_eq!((e[0].level, e[0].message.as_str()), ("error", "open() failed"));
        let php = "[14-Oct-2026 18:20:01 UTC] PHP Fatal error:  Uncaught Exception: boom in /x.php:3\nStack trace:\n#0 {main}\n  thrown in /x.php on line 3\n";
        assert_eq!(detect_format(php, Some("php"), "php_error.log"), Format::Php);
        let e = parse_entries(php.as_bytes(), Format::Php, 0);
        assert_eq!((e.len(), e[0].level, e[0].lines, e[0].ts.as_deref()), (1, "critical", 4, Some("14-Oct-2026 18:20:01 UTC")));
        let g = "time=\"x\" level=info msg=a\n2026-10-14 18:20:01 INFO started\n  more\n";
        let e = parse_entries(g.as_bytes(), Format::Generic, 0);
        assert_eq!(e.len(), 2);
        assert!(!e[0].headed);
        assert_eq!((e[1].level, e[1].lines, e[1].message.as_str()), ("info", 2, "started"));
    }

    /// Lines Caddy 2.11 wrote (shortened); shared/__tests__/log-parse.test.ts reads the same.
    #[test]
    fn caddy_json_lines() {
        let text = r#"{"level":"info","ts":1798232641.9986835,"msg":"using config from file","file":"Caddyfile"}
{"level":"warn","ts":1798232641.9997504,"logger":"admin","msg":"admin endpoint disabled"}
{"level":"error","ts":1798232644.8016903,"logger":"http.log.error.log0","msg":"dial tcp 127.0.0.1:18479: connectex: refused","request":{"remote_ip":"127.0.0.1","proto":"HTTP/1.1","method":"GET","host":"shop.test","uri":"/cart?x=1","headers":{"Accept":["*/*"]}},"duration":0.0032031,"status":502,"err_id":"z9hdv3d15"}
{"level":"info","ts":1798232644.8540618,"logger":"http.log.access","msg":"handled request","request":{"method":"GET","host":"ok.test","uri":"/"},"duration":0.0270847,"size":3,"status":200}
{"level":"error","ts":1798232645,"logger":"tls","msg":"job failed","error":"no such host"}
Error: adapting config using caddyfile: Caddyfile:14: unrecognized directive: reverse_prxy
"#;
        for (kind, file) in [(Some("caddy"), "caddy.log"), (Some("frankenphp"), "frankenphp.log"), (Some("site"), "access.log")] {
            assert_eq!(detect_format(text, kind, file), Format::Caddy, "{file}");
        }
        let e = parse_entries(text.as_bytes(), Format::Caddy, 0);
        let got: Vec<_> = e.iter().map(|e| (e.time, e.level, e.channel.as_deref(), e.message.as_str())).collect();
        assert_eq!(
            got,
            [
                (Some(1_798_232_641_999), "info", None, "using config from file"),
                (Some(1_798_232_642_000), "warning", Some("admin"), "admin endpoint disabled"),
                (Some(1_798_232_644_802), "error", Some("http.log.error.log0"), "GET shop.test/cart?x=1 502: dial tcp 127.0.0.1:18479: connectex: refused"),
                (Some(1_798_232_644_854), "info", Some("http.log.access"), "GET ok.test/ 200"),
                (Some(1_798_232_645_000), "error", Some("tls"), "job failed: no such host"),
                (None, "error", None, "Error: adapting config using caddyfile: Caddyfile:14: unrecognized directive: reverse_prxy"),
            ]
        );
        assert_eq!(e[0].ts.as_deref(), Some("1798232641.9986835"));
        assert!(e[2].text.starts_with('{') && e[2].text.contains("err_id"), "the line itself is kept");
        // Other JSON lines and a timestamped plain log are not Caddy's.
        assert_ne!(detect_format("{\"a\":1}\n2026-10-14 18:20:01 INFO started\n", None, "x.log"), Format::Caddy);
    }

    #[test]
    fn crlf_ansi_and_offsets() {
        let text = "\x1b[31m2026/10/14 18:20:01 [warn] 1#1: x\x1b[0m\r\nü\r\n";
        let e = parse_entries(text.as_bytes(), Format::NginxError, 7);
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].level, e[0].length, e[0].lines), ("warning", text.len() as u64, 2));
        assert_eq!(e[0].offset, 7);
    }
}
