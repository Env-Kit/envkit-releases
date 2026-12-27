//! The Databases page's Redis browser (Electron's engine/redis/browser.ts + client.ts):
//! a small RESP client on 127.0.0.1 and the bounded operations the page needs. SCAN (never
//! KEYS) with a page cap, collections read up to 200 members, strings up to 512 KB, so a big
//! key or keyspace can't stall the daemon. Expected conditions come back as an envelope
//! `{ok:false, code, message}` (stopped, auth, timeout, gone, exists, invalid, server).

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::{json, Value};

pub const SCAN_COUNT: u32 = 500;
pub const PAGE_MAX: usize = 1_000;
/// SCAN calls per page: a sparse match in a big keyspace returns what it has.
const SCAN_ROUNDS_MAX: usize = 20;
pub const MEMBERS_MAX: usize = 200;
pub const STREAM_MAX: usize = 100;
pub const STRING_MAX: usize = 512 * 1024;
const KEY_MAX_BYTES: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(5);

/// A browser failure with the envelope code the page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserError {
    pub code: &'static str,
    pub message: String,
}

fn err(code: &'static str, message: impl Into<String>) -> BrowserError {
    BrowserError { code, message: message.into() }
}

fn gone() -> BrowserError {
    err("gone", "This key no longer exists")
}

/// `{ok:true, value}` or `{ok:false, code, message}`.
pub fn envelope(r: Result<Value, BrowserError>) -> Value {
    match r {
        Ok(value) => json!({ "ok": true, "value": value }),
        Err(e) => json!({ "ok": false, "code": e.code, "message": e.message }),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resp {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Option<String>),
    Array(Option<Vec<Resp>>),
}

impl Resp {
    fn text(&self) -> Option<&str> {
        match self {
            Resp::Simple(s) | Resp::Bulk(Some(s)) => Some(s),
            _ => None,
        }
    }
    fn int(&self) -> i64 {
        match self {
            Resp::Int(n) => *n,
            other => other.text().and_then(|s| s.parse().ok()).unwrap_or(0),
        }
    }
    fn items(&self) -> &[Resp] {
        match self {
            Resp::Array(Some(v)) => v,
            _ => &[],
        }
    }
    fn strings(&self) -> Vec<String> {
        self.items().iter().filter_map(|r| r.text().map(str::to_string)).collect()
    }
    fn pairs(&self) -> Vec<(String, String)> {
        let s = self.items().iter().map(|r| r.text().unwrap_or_default().to_string()).collect::<Vec<_>>();
        let mut it = s.into_iter();
        std::iter::from_fn(|| Some((it.next()?, it.next()?))).collect()
    }
}

/// The page's search box → SCAN MATCH (shared/redis-pattern.ts): plain text becomes
/// `*text*` with glob characters escaped; text containing `*` is used as-is.
pub fn scan_pattern(query: &str) -> String {
    let q = query.trim();
    if q.is_empty() {
        return "*".into();
    }
    if q.contains('*') {
        return q.into();
    }
    let mut out = String::from("*");
    for c in q.chars() {
        if matches!(c, '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('*');
    out
}

/// The three header numbers and the databases holding keys, from INFO text.
pub fn parse_info(text: &str) -> Value {
    let (mut keys, mut dbs, mut fields) = (0u64, vec![], std::collections::HashMap::new());
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        if let Some(n) = name.strip_prefix("db").and_then(|d| d.parse::<u32>().ok()) {
            let k = value.split(',').find_map(|kv| kv.strip_prefix("keys=")).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            if k > 0 {
                keys += k;
                dbs.push(n);
            }
            continue;
        }
        fields.insert(name.to_string(), value.to_string());
    }
    let num = |k: &str| fields.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    let (hits, misses) = (num("keyspace_hits"), num("keyspace_misses"));
    dbs.sort_unstable();
    json!({
        "keys": keys,
        "usedMemoryBytes": num("used_memory") as u64,
        "hitRatio": if hits + misses > 0.0 { json!(hits / (hits + misses)) } else { Value::Null },
        "dbsWithKeys": dbs,
    })
}

fn check_db(db: i64) -> Result<u32, BrowserError> {
    if (0..=15).contains(&db) {
        Ok(db as u32)
    } else {
        Err(err("invalid", format!("Invalid Redis database \"{db}\" (0–15).")))
    }
}

fn check_key(key: &str) -> Result<(), BrowserError> {
    if key.is_empty() || key.len() > KEY_MAX_BYTES {
        return Err(err("invalid", "Invalid key name."));
    }
    Ok(())
}

fn map_resp_error(m: &str) -> BrowserError {
    if m.starts_with("NOAUTH") || m.starts_with("WRONGPASS") || m.to_lowercase().contains("invalid password") {
        err("auth", m)
    } else {
        err("server", m)
    }
}

fn map_io(e: std::io::Error) -> BrowserError {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused | ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => err("stopped", "Redis is not running"),
        TimedOut | WouldBlock => err("timeout", format!("Redis did not answer within {} s", TIMEOUT.as_secs())),
        _ => err("server", e.to_string()),
    }
}

/// One connection to EnvKit's Redis, authenticated and on one database.
pub struct Conn {
    r: BufReader<TcpStream>,
    w: TcpStream,
    /// A value read on this connection was not text: shown, it has replacement characters in it.
    binary: bool,
}

impl Conn {
    pub fn open(port: u16, password: &str, db: u32) -> Result<Self, BrowserError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let s = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| match e.kind() {
            std::io::ErrorKind::TimedOut => err("timeout", format!("Could not connect to Redis within {} s", TIMEOUT.as_secs())),
            _ => map_io(e),
        })?;
        s.set_read_timeout(Some(TIMEOUT)).map_err(map_io)?;
        s.set_write_timeout(Some(TIMEOUT)).map_err(map_io)?;
        let mut c = Conn { r: BufReader::new(s.try_clone().map_err(map_io)?), w: s, binary: false };
        let mut setup: Vec<Vec<String>> = vec![];
        if !password.is_empty() {
            setup.push(vec!["AUTH".into(), password.into()]);
        }
        if db != 0 {
            setup.push(vec!["SELECT".into(), db.to_string()]);
        }
        for r in c.pipeline(&setup)? {
            if let Resp::Error(m) = r {
                return Err(map_resp_error(&m));
            }
        }
        Ok(c)
    }

    /// Send every command, then read one reply each. An error reply is returned as a value
    /// (a MULTI's EXEC carries its own), except an auth error, which fails the call.
    pub fn pipeline(&mut self, cmds: &[Vec<String>]) -> Result<Vec<Resp>, BrowserError> {
        let mut out = Vec::new();
        for c in cmds {
            out.extend_from_slice(format!("*{}\r\n", c.len()).as_bytes());
            for a in c {
                out.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
                out.extend_from_slice(a.as_bytes());
                out.extend_from_slice(b"\r\n");
            }
        }
        self.w.write_all(&out).map_err(map_io)?;
        let replies = cmds.iter().map(|_| self.read()).collect::<Result<Vec<_>, _>>()?;
        if let Some(Resp::Error(m)) = replies.iter().find(|r| matches!(r, Resp::Error(m) if map_resp_error(m).code == "auth")) {
            return Err(map_resp_error(m));
        }
        Ok(replies)
    }

    /// One command; an error reply fails it.
    pub fn command(&mut self, args: &[&str]) -> Result<Resp, BrowserError> {
        match self.pipeline(&[args.iter().map(|s| s.to_string()).collect()])?.pop() {
            Some(Resp::Error(m)) => Err(map_resp_error(&m)),
            Some(r) => Ok(r),
            None => Err(err("server", "no reply")),
        }
    }

    fn line(&mut self) -> Result<String, BrowserError> {
        let mut buf = Vec::new();
        if self.r.read_until(b'\n', &mut buf).map_err(map_io)? == 0 {
            return Err(err("stopped", "Redis closed the connection"));
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn read(&mut self) -> Result<Resp, BrowserError> {
        let line = self.line()?;
        let (kind, rest) = line.split_at(line.len().min(1));
        let n = || rest.parse::<i64>().map_err(|_| err("server", format!("bad reply from Redis: {line}")));
        Ok(match kind {
            "+" => Resp::Simple(rest.into()),
            "-" => Resp::Error(rest.into()),
            ":" => Resp::Int(n()?),
            "$" => match n()? {
                len if len < 0 => Resp::Bulk(None),
                len => {
                    let mut buf = vec![0u8; len as usize + 2];
                    std::io::Read::read_exact(&mut self.r, &mut buf).map_err(map_io)?;
                    buf.truncate(len as usize);
                    // A long string is read up to STRING_MAX, which may fall inside a character.
                    let cut = |e: &std::str::Utf8Error| e.error_len().is_none() && buf.len() == STRING_MAX;
                    self.binary |= std::str::from_utf8(&buf).is_err_and(|e| !cut(&e));
                    Resp::Bulk(Some(String::from_utf8_lossy(&buf).into_owned()))
                }
            },
            "*" => match n()? {
                len if len < 0 => Resp::Array(None),
                len => Resp::Array(Some((0..len).map(|_| self.read()).collect::<Result<_, _>>()?)),
            },
            _ => return Err(err("server", format!("bad reply from Redis: {line}"))),
        })
    }
}

fn cmd(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

pub struct Browser {
    pub port: u16,
    pub password: String,
}

impl Browser {
    fn conn(&self, db: u32) -> Result<Conn, BrowserError> {
        Conn::open(self.port, &self.password, db)
    }

    pub fn info(&self) -> Result<Value, BrowserError> {
        let r = self.conn(0)?.command(&["INFO"])?;
        Ok(parse_info(r.text().unwrap_or_default()))
    }

    pub fn scan(&self, db: i64, query: &str, cursor: &str) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        if cursor.is_empty() || !cursor.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err("invalid", "Invalid search."));
        }
        let pattern = scan_pattern(query);
        let mut c = self.conn(db)?;
        let mut seen: Vec<String> = vec![];
        let mut next = cursor.to_string();
        let count = SCAN_COUNT.to_string();
        for _ in 0..SCAN_ROUNDS_MAX {
            let r = c.command(&["SCAN", &next, "MATCH", &pattern, "COUNT", &count])?;
            let items = r.items();
            next = items.first().and_then(Resp::text).unwrap_or("0").to_string();
            for k in items.get(1).map(Resp::strings).unwrap_or_default() {
                if !seen.contains(&k) {
                    seen.push(k);
                }
            }
            if next == "0" || seen.len() >= PAGE_MAX {
                break;
            }
        }
        seen.truncate(PAGE_MAX);
        Ok(json!({ "keys": seen, "cursor": next }))
    }

    pub fn get(&self, db: i64, key: &str) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        check_key(key)?;
        let mut c = self.conn(db)?;
        let r = c.pipeline(&[cmd(&["TYPE", key]), cmd(&["TTL", key])])?;
        let kind = r[0].text().unwrap_or("none").to_string();
        let ttl = match r[1] {
            Resp::Int(n) if n >= 0 => json!(n),
            _ => Value::Null,
        };
        let mut v = match read_value(&mut c, key, &kind) {
            // The key changed type between TYPE and the read.
            Err(e) if e.code == "server" && e.message.starts_with("WRONGTYPE") => return Err(gone()),
            other => other?,
        };
        v["ttlSeconds"] = ttl;
        v["binary"] = json!(c.binary);
        Ok(v)
    }

    /// Write the whole value of a key in one MULTI. `create` refuses an existing key;
    /// `replace` needs one and keeps its expiry.
    pub fn set(&self, db: i64, key: &str, input: &Value, mode: &str) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        check_key(key)?;
        if mode != "create" && mode != "replace" {
            return Err(err("invalid", "Invalid write mode."));
        }
        let write = write_command(key, input)?;
        let mut c = self.conn(db)?;
        let r = c.pipeline(&[cmd(&["EXISTS", key]), cmd(&["PTTL", key])])?;
        let (exists, pttl) = (r[0].int(), r[1].int());
        if mode == "create" && exists == 1 {
            return Err(err("exists", "A key with this name already exists."));
        }
        if mode == "replace" && exists == 0 {
            return Err(gone());
        }
        let mut cmds = vec![cmd(&["MULTI"]), cmd(&["DEL", key]), write];
        if mode == "replace" && pttl > 0 {
            cmds.push(vec!["PEXPIRE".into(), key.into(), pttl.to_string()]);
        }
        cmds.push(cmd(&["EXEC"]));
        let replies = c.pipeline(&cmds)?;
        if let Some(Resp::Error(m)) = replies.iter().find(|r| matches!(r, Resp::Error(_))) {
            return Err(err("server", m.clone()));
        }
        if let Some(Resp::Error(m)) = replies.last().map(|r| r.items()).unwrap_or_default().iter().find(|r| matches!(r, Resp::Error(_))) {
            return Err(err("server", m.clone()));
        }
        Ok(Value::Null)
    }

    pub fn delete(&self, db: i64, key: &str) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        check_key(key)?;
        self.conn(db)?.command(&["DEL", key])?;
        Ok(Value::Null)
    }

    /// `seconds = None` removes the expiry.
    pub fn expire(&self, db: i64, key: &str, seconds: Option<&Value>) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        check_key(key)?;
        let set = match seconds {
            None | Some(Value::Null) => cmd(&["PERSIST", key]),
            Some(v) => match v.as_i64() {
                Some(n) if n >= 1 => vec!["EXPIRE".into(), key.into(), n.to_string()],
                _ => return Err(err("invalid", "Expiry must be a whole number of seconds.")),
            },
        };
        let r = self.conn(db)?.pipeline(&[cmd(&["EXISTS", key]), set])?;
        if r[0].int() == 0 {
            return Err(gone());
        }
        Ok(Value::Null)
    }

    pub fn flush_db(&self, db: i64) -> Result<Value, BrowserError> {
        let db = check_db(db)?;
        self.conn(db)?.command(&["FLUSHDB"])?;
        Ok(Value::Null)
    }
}

fn read_value(c: &mut Conn, key: &str, kind: &str) -> Result<Value, BrowserError> {
    let max = (MEMBERS_MAX - 1).to_string();
    let out = |value: Value, length: i64, shown: usize| json!({ "type": kind, "value": value, "length": length, "truncated": (shown as i64) < length });
    match kind {
        "none" => Err(gone()),
        "string" => {
            let r = c.pipeline(&[cmd(&["EXISTS", key]), cmd(&["STRLEN", key]), vec!["GETRANGE".into(), key.into(), "0".into(), (STRING_MAX - 1).to_string()]])?;
            if r[0].int() == 0 {
                return Err(gone());
            }
            let length = r[1].int();
            Ok(json!({ "type": "string", "value": r[2].text().unwrap_or_default(), "length": length, "truncated": length > STRING_MAX as i64 }))
        }
        "hash" | "set" => {
            let length = c.command(&[if kind == "hash" { "HLEN" } else { "SCARD" }, key])?.int();
            if length == 0 {
                return Err(gone());
            }
            let (scan, pairs) = if kind == "hash" { ("HSCAN", true) } else { ("SSCAN", false) };
            let mut items: Vec<Value> = vec![];
            let mut cursor = "0".to_string();
            let count = MEMBERS_MAX.to_string();
            for _ in 0..SCAN_ROUNDS_MAX {
                let r = c.command(&[scan, key, &cursor, "COUNT", &count])?;
                cursor = r.items().first().and_then(Resp::text).unwrap_or("0").to_string();
                let page = r.items().get(1).cloned().unwrap_or(Resp::Array(None));
                if pairs {
                    items.extend(page.pairs().into_iter().map(|(k, v)| json!([k, v])));
                } else {
                    items.extend(page.strings().into_iter().map(Value::from));
                }
                if cursor == "0" || items.len() >= MEMBERS_MAX {
                    break;
                }
            }
            items.truncate(MEMBERS_MAX);
            if !pairs {
                items.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            }
            let n = items.len();
            Ok(out(json!(items), length, n))
        }
        "list" => {
            let r = c.pipeline(&[cmd(&["LLEN", key]), cmd(&["LRANGE", key, "0", &max])])?;
            let length = r[0].int();
            if length == 0 {
                return Err(gone());
            }
            let v = r[1].strings();
            let n = v.len();
            Ok(out(json!(v), length, n))
        }
        "zset" => {
            let r = c.pipeline(&[cmd(&["ZCARD", key]), cmd(&["ZRANGE", key, "0", &max, "WITHSCORES"])])?;
            let length = r[0].int();
            if length == 0 {
                return Err(gone());
            }
            let v: Vec<Value> = r[1].pairs().into_iter().map(|(m, s)| json!([m, s])).collect();
            let n = v.len();
            Ok(out(json!(v), length, n))
        }
        "stream" => {
            let r = c.pipeline(&[cmd(&["XLEN", key]), cmd(&["XRANGE", key, "-", "+", "COUNT", &STREAM_MAX.to_string()])])?;
            let length = r[0].int();
            let v: Vec<Value> = r[1]
                .items()
                .iter()
                .map(|e| {
                    let id = e.items().first().and_then(Resp::text).unwrap_or_default().to_string();
                    let fields: Vec<Value> = e.items().get(1).map(Resp::pairs).unwrap_or_default().into_iter().map(|(k, v)| json!([k, v])).collect();
                    json!({ "id": id, "fields": fields })
                })
                .collect();
            let n = v.len();
            Ok(out(json!(v), length, n))
        }
        other => Err(err("invalid", format!("Keys of type \"{other}\" can't be shown."))),
    }
}

/// The single command that writes `input` to `key` (after a DEL).
pub fn write_command(key: &str, input: &Value) -> Result<Vec<String>, BrowserError> {
    let bad = |m: &str| err("invalid", m);
    let v = &input["value"];
    let strings = |v: &Value| -> Option<Vec<String>> { v.as_array().filter(|a| !a.is_empty())?.iter().map(|x| x.as_str().map(str::to_string)).collect() };
    let mut out: Vec<String> = vec![];
    match input["type"].as_str() {
        Some("string") => {
            let s = v.as_str().ok_or_else(|| bad("The value must be text."))?;
            out.extend(["SET".into(), key.into(), s.into()]);
        }
        Some("hash") => {
            let pairs: Option<Vec<(String, String)>> = v.as_array().filter(|a| !a.is_empty()).and_then(|a| {
                a.iter().map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))).collect()
            });
            let pairs = pairs.ok_or_else(|| bad("A hash needs at least one field."))?;
            out.extend(["HSET".into(), key.into()]);
            pairs.into_iter().for_each(|(f, x)| out.extend([f, x]));
        }
        Some("list") => {
            let items = strings(v).ok_or_else(|| bad("A list needs at least one item."))?;
            out.extend(["RPUSH".into(), key.into()]);
            out.extend(items);
        }
        Some("set") => {
            let items = strings(v).ok_or_else(|| bad("A set needs at least one member."))?;
            out.extend(["SADD".into(), key.into()]);
            out.extend(items);
        }
        Some("zset") => {
            let pairs: Option<Vec<(String, f64)>> = v.as_array().filter(|a| !a.is_empty()).and_then(|a| {
                a.iter().map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_f64().filter(|f| f.is_finite())?))).collect()
            });
            let pairs = pairs.ok_or_else(|| bad("A sorted set needs members with numeric scores."))?;
            out.extend(["ZADD".into(), key.into()]);
            // JS's String(score): whole numbers print without ".0".
            pairs.into_iter().for_each(|(m, s)| out.extend([if s.fract() == 0.0 && s.abs() < 1e15 { format!("{}", s as i64) } else { s.to_string() }, m]));
        }
        _ => return Err(bad("Unsupported key type.")),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_info_and_writes() {
        assert_eq!(scan_pattern("  "), "*");
        assert_eq!(scan_pattern("user:*"), "user:*");
        assert_eq!(scan_pattern("a?[b]\\"), "*a\\?\\[b\\]\\\\*");
        let i = parse_info("# Server\r\nused_memory:1024\r\nkeyspace_hits:3\r\nkeyspace_misses:1\r\n# Keyspace\r\ndb2:keys=5,expires=0\r\ndb0:keys=2,expires=1\r\ndb3:keys=0\r\n");
        assert_eq!(i, json!({ "keys": 7, "usedMemoryBytes": 1024, "hitRatio": 0.75, "dbsWithKeys": [0, 2] }));
        assert_eq!(parse_info("")["hitRatio"], Value::Null);
        assert_eq!(write_command("k", &json!({ "type": "zset", "value": [["a", 1], ["b", 2.5]] })).unwrap(), ["ZADD", "k", "1", "a", "2.5", "b"]);
        assert_eq!(write_command("k", &json!({ "type": "hash", "value": [["f", "v"]] })).unwrap(), ["HSET", "k", "f", "v"]);
        for (bad, msg) in [
            (json!({ "type": "hash", "value": [] }), "A hash needs at least one field."),
            (json!({ "type": "list", "value": [1] }), "A list needs at least one item."),
            (json!({ "type": "zset", "value": [["a", "x"]] }), "A sorted set needs members with numeric scores."),
            (json!({ "type": "stream", "value": [] }), "Unsupported key type."),
        ] {
            assert_eq!(write_command("k", &bad).unwrap_err().message, msg);
        }
        assert_eq!(check_db(16).unwrap_err().code, "invalid");
        assert_eq!(check_key("").unwrap_err().message, "Invalid key name.");
        assert_eq!(envelope(Err(gone())), json!({ "ok": false, "code": "gone", "message": "This key no longer exists" }));
    }

    #[test]
    fn a_value_that_is_not_text_is_marked() {
        use std::io::{Read, Write};
        let ask = |value: &'static [u8]| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let served = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 4096];
                let mut answer = |reply: Vec<u8>| {
                    assert!(s.read(&mut buf).unwrap() > 0);
                    s.write_all(&reply).unwrap();
                };
                answer(b"+string\r\n:-1\r\n".to_vec());
                answer([format!(":1\r\n:{0}\r\n${0}\r\n", value.len()).as_bytes(), value, b"\r\n"].concat());
            });
            let v = Browser { port, password: String::new() }.get(0, "k").unwrap();
            served.join().unwrap();
            v
        };
        assert_eq!(ask(b"\x80\x04abc")["binary"], true);
        let text = ask("نص".as_bytes());
        assert_eq!((&text["binary"], &text["value"]), (&json!(false), &json!("نص")));
    }

    #[test]
    fn a_closed_port_is_stopped() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let b = Browser { port, password: String::new() };
        assert_eq!(b.info().unwrap_err().code, "stopped");
    }
}
