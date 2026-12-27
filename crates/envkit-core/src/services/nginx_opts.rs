//! nginx's Settings tab (a port of bundled/nginx-configure.ts + engine/nginx-ini.ts): the
//! http-level options kept in config.toml `[services.nginx.options]`, normalized the way
//! the Electron app does (a value nginx would refuse falls back to the default, and a save
//! with one is refused), rendered into `envkit-http.conf`, which nginx.conf includes.

use std::collections::BTreeMap;

use serde_json::{json, Value};

pub const KEYS: &[&str] = &[
    "client_max_body_size",
    "keepalive_timeout",
    "gzip",
    "sendfile",
    "server_names_hash_bucket_size",
    "fastcgi_connect_timeout",
    "fastcgi_send_timeout",
    "fastcgi_read_timeout",
];

pub fn defaults() -> Value {
    json!({
        "client_max_body_size": "1024m",
        "keepalive_timeout": 65,
        "gzip": true,
        "sendfile": true,
        "server_names_hash_bucket_size": 128,
        "fastcgi_connect_timeout": "60s",
        "fastcgi_send_timeout": "300s",
        "fastcgi_read_timeout": "300s",
    })
}

/// Arabic-Indic and Persian digits → ASCII.
fn ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c as u32 {
            0x660..=0x669 => char::from(b'0' + (c as u32 - 0x660) as u8),
            0x6f0..=0x6f9 => char::from(b'0' + (c as u32 - 0x6f0) as u8),
            _ => c,
        })
        .collect()
}

/// nginx time syntax: number+unit groups (`300s`, `5m`, `1h30m`, `500ms`), the last unit optional.
fn is_nginx_time(v: &str) -> bool {
    let b = v.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
        if i == b.len() {
            return true;
        }
        if b[i..].starts_with(b"ms") {
            i += 2;
        } else if b"smhdwMy".contains(&b[i]) {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

/// Electron's normalizeNginxTime: spelled-out units, spaces, an uppercase S/H/D/W and other
/// digits are folded; a bare number means seconds. None = nginx would refuse it.
pub fn normalize_time(raw: &Value) -> Option<String> {
    if let Some(n) = raw.as_u64() {
        return Some(format!("{n}s"));
    }
    let s = raw.as_str()?;
    let v: String = ascii_digits(s).chars().filter(|c| !c.is_whitespace()).collect();
    // Unit words after a digit, longest first, only when followed by a digit or the end.
    let words: &[(&str, &str)] = &[
        ("milliseconds", "ms"), ("millisecond", "ms"), ("msecs", "ms"), ("msec", "ms"),
        ("seconds", "s"), ("second", "s"), ("secs", "s"), ("sec", "s"),
        ("minutes", "m"), ("minute", "m"), ("mins", "m"), ("min", "m"),
        ("hours", "h"), ("hour", "h"), ("hrs", "h"), ("hr", "h"),
        ("days", "d"), ("day", "d"),
    ];
    let mut out = String::new();
    let mut rest = v.as_str();
    'outer: while let Some(c) = rest.chars().next() {
        if out.chars().last().is_some_and(|p| p.is_ascii_digit()) {
            for (w, unit) in words {
                if rest.len() >= w.len() && rest[..w.len()].eq_ignore_ascii_case(w) {
                    let after = &rest[w.len()..];
                    if after.is_empty() || after.starts_with(|c: char| c.is_ascii_digit()) {
                        out.push_str(unit);
                        rest = after;
                        continue 'outer;
                    }
                }
            }
            let after = &rest[c.len_utf8()..];
            let ends = after.is_empty() || after.starts_with(|c: char| c.is_ascii_digit());
            if rest.starts_with("MS") && (rest.len() == 2 || rest[2..].starts_with(|c: char| c.is_ascii_digit())) {
                out.push_str("ms");
                rest = &rest[2..];
                continue;
            }
            if ends && matches!(c, 'S' | 'H' | 'D' | 'W') {
                out.push(c.to_ascii_lowercase());
                rest = after;
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !out.is_empty() && out.bytes().all(|b| b.is_ascii_digit()) {
        out.push('s');
    }
    is_nginx_time(&out).then_some(out)
}

/// Electron's normalizeNginxSize: `1024m`, `512k`, `1g`, `0`; `MB`/`GB`/`KB` folded.
pub fn normalize_size(raw: &Value) -> Option<String> {
    if let Some(n) = raw.as_u64() {
        return Some(n.to_string());
    }
    let v: String = ascii_digits(raw.as_str()?).chars().filter(|c| !c.is_whitespace()).collect();
    let digits: String = v.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let unit = &v[digits.len()..];
    match unit.len() {
        0 => Some(digits),
        1 if "kmgKMG".contains(unit) => Some(format!("{digits}{unit}")),
        2 if "kmgKMG".contains(&unit[..1]) && unit[1..].eq_ignore_ascii_case("b") => Some(format!("{digits}{}", unit[..1].to_lowercase())),
        _ => None,
    }
}

/// A non-negative whole number (keepalive seconds, hash bucket size).
pub fn normalize_whole(raw: &Value) -> Option<u64> {
    if let Some(n) = raw.as_u64() {
        return Some(n);
    }
    let t = ascii_digits(raw.as_str()?);
    let t = t.trim();
    let t = t.strip_suffix(['s', 'S']).unwrap_or(t);
    (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse().ok()).flatten()
}

fn normalize(key: &str, raw: &Value) -> Option<Value> {
    match key {
        "client_max_body_size" => normalize_size(raw).map(Value::from),
        "keepalive_timeout" | "server_names_hash_bucket_size" => normalize_whole(raw).map(Value::from),
        "fastcgi_connect_timeout" | "fastcgi_send_timeout" | "fastcgi_read_timeout" => normalize_time(raw).map(Value::from),
        // Not normalized in the Electron app either: rendered from JS truthiness.
        "gzip" | "sendfile" => Some(Value::from(truthy(raw))),
        _ => None,
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Null => false,
        _ => true,
    }
}

/// Keys of `patch` nginx would refuse.
pub fn invalid(patch: &Value) -> Vec<String> {
    KEYS.iter()
        .filter(|k| !matches!(**k, "gzip" | "sendfile"))
        .filter(|k| patch.get(**k).is_some_and(|v| !v.is_null() && normalize(k, v).is_none()))
        .map(|k| k.to_string())
        .collect()
}

/// Defaults + the stored options, every value normalized (a bad one falls back to the default).
pub fn merge(stored: &BTreeMap<String, Value>) -> Value {
    let mut out = defaults();
    for k in KEYS {
        if let Some(v) = stored.get(*k).filter(|v| !v.is_null()).and_then(|v| normalize(k, v)) {
            out[*k] = v;
        }
    }
    out
}

/// envkit-http.conf's http-level Cache-Control. A server block with an `add_header` of its own
/// (a share host's X-Robots-Tag) no longer inherits it, so that block repeats it.
pub const HTTP_CACHE_CONTROL: &str = "add_header Cache-Control \"no-store, no-cache, must-revalidate, max-age=0\" always;";

/// envkit-http.conf, line for line as the Electron app writes it.
pub fn render_http_conf(o: &Value) -> String {
    let on = |k: &str| if o[k] == true { "on" } else { "off" };
    let bucket = o["server_names_hash_bucket_size"].as_u64().unwrap_or(0).max(128);
    [
        "# Generated by EnvKit — http-level tuning".to_string(),
        format!("client_max_body_size {};", o["client_max_body_size"].as_str().unwrap_or("1024m")),
        format!("keepalive_timeout {};", o["keepalive_timeout"].as_u64().unwrap_or(65)),
        format!("gzip {};", on("gzip")),
        format!("sendfile {};", on("sendfile")),
        format!("server_names_hash_bucket_size {bucket};"),
        "fastcgi_buffer_size 128k;".into(),
        "fastcgi_buffers 8 128k;".into(),
        "fastcgi_busy_buffers_size 256k;".into(),
        String::new(),
        "# Dev environment: never cache. Disabling ETag + forcing no-store means edited".into(),
        "# assets/code always reload fresh — no stale CSS/JS/images behind a hard refresh.".into(),
        "etag off;".into(),
        HTTP_CACHE_CONTROL.into(),
        "if_modified_since off;".into(),
        String::new(),
    ]
    .join("\n")
}

/// Electron's readEnvKitHttpConf: the values a hand-edited envkit-http.conf holds.
pub fn read_http_conf(text: &str) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        let Some((key, rest)) = l.split_once(char::is_whitespace) else { continue };
        let value = rest.trim().trim_end_matches(';').trim();
        match key.to_lowercase().as_str() {
            "client_max_body_size" => {
                out.insert("client_max_body_size".into(), json!(value));
            }
            k @ ("keepalive_timeout" | "server_names_hash_bucket_size") => {
                let n: String = value.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(n) = n.parse::<u64>() {
                    out.insert(k.into(), json!(n));
                }
            }
            k @ ("gzip" | "sendfile") if value.eq_ignore_ascii_case("on") || value.eq_ignore_ascii_case("off") => {
                out.insert(k.into(), json!(value.eq_ignore_ascii_case("on")));
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cases from src/bundled/__tests__/nginx-options-sanitize.test.ts.
    #[test]
    fn times_nginx_accepts_are_kept_and_repairable_ones_folded() {
        for v in ["300s", "5m", "1h30m", "500ms", "0s", "2d"] {
            assert_eq!(normalize_time(&json!(v)).as_deref(), Some(v));
        }
        for (v, want) in [(json!("300"), "300s"), (json!(300), "300s"), (json!("300S"), "300s"), (json!("300sec"), "300s"), (json!("5 min"), "5m"), (json!("1 hour"), "1h"), (json!(" 600 seconds "), "600s"), (json!("٣٠٠s"), "300s"), (json!("۶۰"), "60s")] {
            assert_eq!(normalize_time(&v).as_deref(), Some(want), "{v}");
        }
        for v in [json!(""), json!("abc"), json!("5.5m"), json!("-1"), json!("300x"), json!("undefined"), json!("NaN"), Value::Null, json!(-5), json!(1.5), json!(true), json!("5 minutes please")] {
            assert_eq!(normalize_time(&v), None, "{v}");
        }
    }

    #[test]
    fn sizes_and_whole_numbers() {
        for (v, want) in [("1024m", Some("1024m")), ("0", Some("0")), ("1024MB", Some("1024m")), ("2 GB", Some("2g")), ("512K", Some("512K")), ("1.5g", None), ("lots", None)] {
            assert_eq!(normalize_size(&json!(v)).as_deref(), want, "{v}");
        }
        assert_eq!(normalize_whole(&json!("75s")), Some(75));
        assert_eq!(normalize_whole(&json!("-1")), None);
        assert_eq!(normalize_whole(&json!(1.5)), None);
    }

    #[test]
    fn merge_falls_back_per_field_and_save_names_the_bad_ones() {
        let stored: BTreeMap<String, Value> = [
            ("fastcgi_read_timeout", json!("5 minutes please")),
            ("fastcgi_connect_timeout", json!("")),
            ("client_max_body_size", json!("big")),
            ("keepalive_timeout", json!("abc")),
            ("fastcgi_send_timeout", json!("5min")),
            ("gzip", json!(false)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let m = merge(&stored);
        assert_eq!(m["fastcgi_read_timeout"], "300s");
        assert_eq!(m["fastcgi_connect_timeout"], "60s");
        assert_eq!(m["fastcgi_send_timeout"], "5m");
        assert_eq!(m["client_max_body_size"], "1024m");
        assert_eq!((m["keepalive_timeout"].as_u64(), m["gzip"].as_bool()), (Some(65), Some(false)));
        assert_eq!(invalid(&json!({ "fastcgi_read_timeout": "300sec", "client_max_body_size": "lots", "keepalive_timeout": 9, "gzip": true })), ["client_max_body_size"]);
        assert_eq!(invalid(&json!({ "fastcgi_read_timeout": "forever", "keepalive_timeout": "x" })), ["keepalive_timeout", "fastcgi_read_timeout"]);
    }

    #[test]
    fn http_conf_renders_like_electron_and_reads_back() {
        let conf = render_http_conf(&merge(&[("server_names_hash_bucket_size".to_string(), json!(64))].into()));
        assert!(conf.starts_with("# Generated by EnvKit — http-level tuning\nclient_max_body_size 1024m;\nkeepalive_timeout 65;\ngzip on;\nsendfile on;\nserver_names_hash_bucket_size 128;\n"), "{conf}");
        assert!(conf.contains("etag off;") && conf.contains("if_modified_since off;") && conf.ends_with("\n"));
        let back = read_http_conf(&conf.replace("client_max_body_size 1024m;", "client_max_body_size 2g;").replace("gzip on;", "gzip off;"));
        assert_eq!((back["client_max_body_size"].as_str(), back["gzip"].as_bool(), back["keepalive_timeout"].as_u64()), (Some("2g"), Some(false), Some(65)));
    }
}
