//! What Redis's Settings tab may save: values Redis reads. A wrong one stopped Redis.

use serde_json::Value;

const POLICIES: [&str; 8] = ["noeviction", "allkeys-lru", "allkeys-lfu", "allkeys-random", "volatile-lru", "volatile-lfu", "volatile-random", "volatile-ttl"];

pub fn port(v: &Value) -> Result<u16, String> {
    let typed = match v {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    };
    typed.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| {
        let shown = if typed.is_empty() { String::new() } else { format!(" {typed}") };
        format!("Invalid Redis port{shown} — use a whole number from 1 to 65535.")
    })
}

/// Bytes, or a number with a unit redis.conf knows; empty is no limit.
pub fn maxmemory(v: &str) -> Result<String, String> {
    let v = v.trim();
    let unit = v.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = &v[..v.len() - unit.len()];
    let known = ["", "b", "k", "kb", "m", "mb", "g", "gb"].contains(&unit.to_ascii_lowercase().as_str());
    if v.is_empty() || (known && digits.parse::<u64>().is_ok()) {
        return Ok(v.to_string());
    }
    Err(format!("Invalid Redis value for max memory: {v} — use a whole number with a unit (256mb, 1gb), or leave it empty for no limit."))
}

/// `stored`: a policy of a newer Redis that was set by hand stays.
pub fn policy(v: &str, stored: &str) -> Result<String, String> {
    let v = v.trim();
    if v.is_empty() || v == stored.trim() || POLICIES.contains(&v) {
        return Ok(v.to_string());
    }
    Err(format!("Invalid Redis value for the eviction policy: {v} — use one of {}.", POLICIES.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_redis_reads_are_kept() {
        for v in ["", "0", "1048576", "256mb", "256MB", "1g", "64k", " 2gb "] {
            assert_eq!(maxmemory(v).unwrap(), v.trim());
        }
        for v in ["lots", "mb", "1.5gb", "10 mb", "-1", "50%", "1tb", "99999999999999999999999"] {
            assert!(maxmemory(v).is_err(), "{v}");
        }
        assert_eq!((port(&json!(6379)).unwrap(), port(&json!("6380")).unwrap()), (6379, 6380));
        for v in [json!(0), json!(65536), json!(-1), json!(63.5), json!(""), json!(null), json!(true)] {
            assert!(port(&v).is_err(), "{v}");
        }
        assert_eq!(policy("allkeys-lru", "").unwrap(), "allkeys-lru");
        assert_eq!(policy("allkeys-lrm", "allkeys-lrm").unwrap(), "allkeys-lrm");
        assert!(policy("allkeys-lrm", "").is_err());
    }
}
