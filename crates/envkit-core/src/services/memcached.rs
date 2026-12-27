//! Memcached's ServiceDetail panel (Electron's engine/memcached-stats.ts): a `stats` snapshot
//! and `flush_all` over memcached's text protocol on 127.0.0.1. No client library: the protocol
//! is line-based and only two commands are needed.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const DEFAULT_PORT: u16 = 11211;
pub const DEFAULT_MEMORY_MB: i64 = 64;
pub const DEFAULT_MAX_CONNECTIONS: i64 = 1024;
const TIMEOUT: Duration = Duration::from_millis(3_000);

/// Parse `STAT <key> <value>` lines into Electron's MemcachedStats (camelCase, numbers;
/// `hitRatio` null until a get was served).
pub fn parse_stats(text: &str) -> Value {
    let mut raw = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("STAT").filter(|r| r.starts_with(char::is_whitespace)) {
            let rest = rest.trim_start();
            if let Some((k, v)) = rest.split_once(char::is_whitespace) {
                raw.insert(k.to_string(), v.trim_start().to_string());
            } else if !rest.is_empty() {
                raw.insert(rest.to_string(), String::new());
            }
        }
    }
    let num = |k: &str| -> f64 { raw.get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite()).unwrap_or(0.0) };
    let n = |k: &str| -> Value {
        let v = num(k);
        if v.fract() == 0.0 && v.abs() < 9e15 {
            json!(v as i64)
        } else {
            json!(v)
        }
    };
    let (hits, misses) = (num("get_hits"), num("get_misses"));
    json!({
        "uptimeSeconds": n("uptime"),
        "version": raw.get("version").cloned().unwrap_or_default(),
        "currItems": n("curr_items"),
        "totalItems": n("total_items"),
        "bytes": n("bytes"),
        "limitBytes": n("limit_maxbytes"),
        "currConnections": n("curr_connections"),
        "totalConnections": n("total_connections"),
        "getHits": n("get_hits"),
        "getMisses": n("get_misses"),
        "hitRatio": if hits + misses > 0.0 { json!(hits / (hits + misses)) } else { Value::Null },
        "evictions": n("evictions"),
    })
}

/// Sends one command and reads until `done(reply)` says the answer is complete.
fn command(port: u16, cmd: &str, timeout: Duration, done: impl Fn(&str) -> bool) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let late = || format!("memcached did not answer within {} ms", timeout.as_millis());
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| match e.kind() {
        std::io::ErrorKind::ConnectionRefused => format!("connect ECONNREFUSED 127.0.0.1:{port}"),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => late(),
        _ => e.to_string(),
    })?;
    s.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    s.write_all(format!("{cmd}\r\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(late());
        }
        s.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
        match s.read(&mut chunk) {
            Ok(0) if buf.is_empty() => return Err("connection closed".into()),
            Ok(0) => return Ok(String::from_utf8_lossy(&buf).into_owned()),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf);
                if done(&text) {
                    return Ok(text.into_owned());
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => return Err(late()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// A line equal to `word` (alone on its line, CRLF or LF).
fn has_line(text: &str, word: &str) -> bool {
    text.split('\n').any(|l| l.strip_suffix('\r').unwrap_or(l) == word) && (text.ends_with('\n'))
}

pub fn stats(port: u16) -> Result<Value, String> {
    stats_within(port, TIMEOUT)
}

pub fn stats_within(port: u16, timeout: Duration) -> Result<Value, String> {
    command(port, "stats", timeout, |t| has_line(t, "END")).map(|t| parse_stats(&t))
}

/// `flush_all`: invalidates every item; Ok when memcached answers OK.
pub fn flush(port: u16) -> Result<(), String> {
    let text = command(port, "flush_all", TIMEOUT, |t| has_line(t, "OK") || has_line(t, "ERROR"))?;
    if has_line(&text, "OK") {
        Ok(())
    } else {
        let t = text.trim();
        Err(format!("flush_all failed: {}", if t.is_empty() { "no reply" } else { t }))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A text-protocol server answering each command line with `reply(line)`.
    fn fake(reply: fn(&str) -> &'static str) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut w = s.try_clone().unwrap();
                let mut line = String::new();
                if BufReader::new(s).read_line(&mut line).is_ok() {
                    let _ = w.write_all(reply(line.trim_end()).as_bytes());
                }
            }
        });
        port
    }

    #[test]
    fn parses_stats_like_electron() {
        let s = parse_stats("STAT pid 12\r\nSTAT uptime 42\r\nSTAT version 1.6.45\r\nSTAT curr_items 3\r\nSTAT bytes 210\r\nSTAT limit_maxbytes 67108864\r\nSTAT get_hits 3\r\nSTAT get_misses 1\r\nSTAT evictions x\r\nEND\r\n");
        assert_eq!(s["uptimeSeconds"], 42);
        assert_eq!(s["version"], "1.6.45");
        assert_eq!(s["limitBytes"], 67108864);
        assert_eq!(s["hitRatio"], 0.75);
        assert_eq!(s["evictions"], 0, "not a number reads as 0");
        assert_eq!(s["totalConnections"], 0);
        assert_eq!(parse_stats("END\r\n")["hitRatio"], Value::Null);
    }

    #[test]
    fn stats_and_flush_over_the_text_protocol() {
        let port = fake(|cmd| match cmd {
            "stats" => "STAT uptime 7\r\nSTAT version 1.6.8\r\nSTAT get_hits 0\r\nEND\r\n",
            "flush_all" => "OK\r\n",
            _ => "ERROR\r\n",
        });
        let s = stats(port).unwrap();
        assert_eq!((s["uptimeSeconds"].clone(), s["version"].clone()), (json!(7), json!("1.6.8")));
        flush(port).unwrap();
        let bad = fake(|_| "ERROR\r\n");
        assert_eq!(flush(bad).unwrap_err(), "flush_all failed: ERROR");
    }

    #[test]
    fn a_stopped_or_silent_server_is_an_error() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(stats(port).unwrap_err(), format!("connect ECONNREFUSED 127.0.0.1:{port}"));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let e = stats_within(l.local_addr().unwrap().port(), Duration::from_millis(200)).unwrap_err();
        assert_eq!(e, "memcached did not answer within 200 ms");
    }
}
