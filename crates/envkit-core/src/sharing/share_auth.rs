//! A password-protected public share (Electron's shared/share-auth.ts and
//! engine/share/share-auth.ts): what a valid username/password is, the stored login
//! (`share_auth` in sites.json: `{user, password, apr1, bcrypt}`), the `$apr1$` hash nginx
//! and Apache check, the bcrypt hash Caddy takes, and the htpasswd file the share host's
//! block reads. The `.test` host stays open: only the share host's block asks for it.

use std::path::PathBuf;

use md5::{Digest, Md5};
use serde_json::{json, Value};

use crate::base::paths::DataDir;

pub const DEFAULT_USER: &str = "guest";
const USER_MAX: usize = 64;
const PASSWORD_MIN: usize = 8;
/// bcrypt ignores everything past 72 bytes; refuse rather than silently truncate.
const PASSWORD_MAX: usize = 72;
/// No 0/O, 1/l/I: the password is read off a screen and typed on a phone.
const PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
const APR1_MAGIC: &str = "$apr1$";
/// apr's (and crypt's) base-64 alphabet, not RFC 4648.
const ITOA64: &[u8] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

pub const USER_ERROR: &str = "The share username can use letters, numbers, dots, underscores and hyphens (up to 64 characters).";
pub const DAMAGED_ERROR: &str = "The share password saved for this site is damaged. Set a new one, or turn the password off.";
pub const PASSWORD_ERROR: &str = "The share password must be 8–72 printable characters, without spaces at the start or end.";

/// checkShareUser: letters, digits, `.`, `_`, `-` (no `:`, the htpasswd separator; no
/// whitespace, Caddyfile tokens split on it). The trimmed name when valid.
pub fn check_user(raw: &str) -> Option<String> {
    let v = raw.trim();
    (!v.is_empty() && v.len() <= USER_MAX && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))).then(|| v.to_string())
}

/// checkSharePassword: taken verbatim (never trimmed), printable ASCII, 8–72 characters.
pub fn check_password(raw: &str) -> bool {
    (PASSWORD_MIN..=PASSWORD_MAX).contains(&raw.len()) && raw.bytes().all(|b| (0x20..=0x7e).contains(&b)) && raw == raw.trim()
}

fn random_bytes(n: usize) -> Vec<u8> {
    use ring::rand::SecureRandom;
    let mut buf = vec![0u8; n];
    let _ = ring::rand::SystemRandom::new().fill(&mut buf);
    buf
}

/// generateSharePassword: rejection sampling, so every character is equally likely.
pub fn generate_password(length: usize) -> String {
    let limit = 256 - (256 % PASSWORD_ALPHABET.len());
    let mut out = String::with_capacity(length);
    while out.len() < length {
        for b in random_bytes(length * 2) {
            if (b as usize) >= limit {
                continue;
            }
            out.push(PASSWORD_ALPHABET[b as usize % PASSWORD_ALPHABET.len()] as char);
            if out.len() == length {
                break;
            }
        }
    }
    out
}

fn to64(mut v: u32, count: usize) -> String {
    let mut out = String::new();
    for _ in 0..count {
        out.push(ITOA64[(v & 0x3f) as usize] as char);
        v >>= 6;
    }
    out
}

fn random_apr1_salt() -> String {
    random_bytes(8).into_iter().map(|b| ITOA64[(b & 0x3f) as usize] as char).collect()
}

/// apr1Hash: APR's apr_md5_encode, the `$apr1$` hash `htpasswd -m` writes.
pub fn apr1_hash(password: &str, salt: &str) -> String {
    let pw = password.as_bytes();
    let salt: String = salt.split('$').next().unwrap_or_default().chars().take(8).collect();
    let sl = salt.as_bytes();
    let mut ctx = Md5::new();
    ctx.update(pw);
    ctx.update(APR1_MAGIC.as_bytes());
    ctx.update(sl);
    let alt = Md5::new().chain_update(pw).chain_update(sl).chain_update(pw).finalize();
    let mut pl = pw.len() as isize;
    while pl > 0 {
        ctx.update(&alt[..pl.min(16) as usize]);
        pl -= 16;
    }
    let mut i = pw.len();
    while i > 0 {
        if i & 1 == 1 {
            ctx.update([0u8]);
        } else {
            ctx.update(&pw[..pw.len().min(1)]);
        }
        i >>= 1;
    }
    let mut fin = ctx.finalize();
    for i in 0..1000 {
        let mut r = Md5::new();
        if i & 1 == 1 {
            r.update(pw);
        } else {
            r.update(fin);
        }
        if i % 3 != 0 {
            r.update(sl);
        }
        if i % 7 != 0 {
            r.update(pw);
        }
        if i & 1 == 1 {
            r.update(fin);
        } else {
            r.update(pw);
        }
        fin = r.finalize();
    }
    let f = |n: usize| fin[n] as u32;
    let encoded = [
        to64((f(0) << 16) | (f(6) << 8) | f(12), 4),
        to64((f(1) << 16) | (f(7) << 8) | f(13), 4),
        to64((f(2) << 16) | (f(8) << 8) | f(14), 4),
        to64((f(3) << 16) | (f(9) << 8) | f(15), 4),
        to64((f(4) << 16) | (f(10) << 8) | f(5), 4),
        to64(f(11), 2),
    ]
    .concat();
    format!("{APR1_MAGIC}{salt}${encoded}")
}

/// buildStoredShareAuth: the login with both hashes (bcrypt cost 10, what Caddy takes).
pub fn build_stored(user: &str, password: &str) -> Result<Value, String> {
    let bcrypt = bcrypt::hash(password, 10).map_err(|e| format!("Couldn't hash the share password: {e}"))?;
    Ok(json!({ "user": user, "password": password, "apr1": apr1_hash(password, &random_apr1_salt()), "bcrypt": bcrypt }))
}

/// resolveShareAuthRequest: no request keeps what the site has; `enabled: false` removes it;
/// `enabled: true` takes the given user/password, else the stored ones, else `guest` and a
/// generated password. An unchanged login returns the stored object (nothing re-hashed), unless a
/// hash of it is missing: the web servers keep such a share closed.
pub fn resolve(stored: Option<&Value>, request: Option<&Value>) -> Result<Option<Value>, String> {
    let field = |v: Option<&Value>, k: &str| v.and_then(|v| v.get(k)).and_then(Value::as_str).map(str::to_string);
    let whole = stored.is_some_and(|s| render_parts(s).is_some() && caddy_hash(s).is_some());
    let Some(req) = request.filter(|r| r.is_object()) else {
        if stored.is_none() || whole {
            return Ok(stored.cloned());
        }
        let user = field(stored, "user").and_then(|u| check_user(&u)).ok_or(DAMAGED_ERROR)?;
        let password = field(stored, "password").filter(|p| check_password(p)).ok_or(DAMAGED_ERROR)?;
        return build_stored(&user, &password).map(Some);
    };
    if req.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let user = field(Some(req), "user").or_else(|| field(stored, "user")).unwrap_or_else(|| DEFAULT_USER.into());
    let user = check_user(&user).ok_or(USER_ERROR)?;
    let password = field(Some(req), "password").or_else(|| field(stored, "password")).unwrap_or_else(|| generate_password(16));
    if !check_password(&password) {
        return Err(PASSWORD_ERROR.into());
    }
    if whole && field(stored, "user").as_deref() == Some(&user) && field(stored, "password").as_deref() == Some(&password) {
        return Ok(stored.cloned());
    }
    build_stored(&user, &password).map(Some)
}

/// The request keeps the login of the site as it is: it says nothing about one, or the same.
pub fn keeps(stored: &Value, request: Option<&Value>) -> bool {
    let Some(req) = request.filter(|r| r.is_object()) else { return true };
    let same = |k: &str, given: Option<String>| given.is_none_or(|g| stored.get(k).and_then(Value::as_str) == Some(&g));
    let given = |k: &str| req.get(k).and_then(Value::as_str);
    req.get("enabled").and_then(Value::as_bool) == Some(true) && same("user", given("user").map(|u| u.trim().to_string())) && same("password", given("password").map(str::to_string))
}

/// shareAuthRequestFromArgs (the MCP `share_site` arguments): None when the caller said
/// nothing about protection; a password implies it unless `require_password: false`.
pub fn request_from_args(args: &Value) -> Option<Value> {
    let (rp, un, pw) = (args.get("require_password"), args.get("username"), args.get("password"));
    if rp.is_none() && un.is_none() && pw.is_none() {
        return None;
    }
    let text = |v: Option<&Value>| v.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let enabled = rp.is_none_or(|v| v.as_bool() == Some(true));
    let mut out = json!({ "enabled": enabled });
    if let Some(u) = text(un) {
        out["user"] = json!(u);
    }
    if let Some(p) = text(pw) {
        out["password"] = json!(p);
    }
    Some(out)
}

/// assertShareAuthSupported: a Custom config vhost is the user's, so a password on it would be
/// claimed and not enforced.
pub fn assert_supported(custom_config: bool, auth: Option<&Value>) -> Result<(), String> {
    if auth.is_some() && custom_config {
        return Err("This site uses Custom config (a vhost you own), so EnvKit cannot add a share password to it. Turn off Custom config for this site, or share it without a password.".into());
    }
    Ok(())
}

/// The `{user, apr1}` a stored login renders with, when it is a whole login. None for one that lost
/// its user, password or apr1 hash, or whose hash is something else: Apache on Windows compares
/// that as the password itself.
pub fn render_parts(auth: &Value) -> Option<(String, String)> {
    auth.get("password")?.as_str()?;
    let user = auth.get("user")?.as_str().filter(|u| check_user(u).as_deref() == Some(u))?;
    let apr1 = auth.get("apr1")?.as_str().filter(|h| h.starts_with(APR1_MAGIC) && hash_only(h))?;
    Some((user.to_string(), apr1.to_string()))
}

/// The bcrypt hash of a stored login, the only one Caddy and FrankenPHP take.
pub fn caddy_hash(auth: &Value) -> Option<&str> {
    auth.get("bcrypt")?.as_str().filter(|h| h.starts_with("$2") && hash_only(h))
}

fn hash_only(hash: &str) -> bool {
    hash.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'$' | b'.' | b'/'))
}

/// htpasswdPath: `<data>/generated/share-auth/<site>.htpasswd`.
pub fn htpasswd_path(data: &DataDir, site: &str) -> PathBuf {
    data.root().join("generated").join("share-auth").join(format!("{site}.htpasswd"))
}

/// renderHtpasswd: one line for nginx / Apache.
pub fn render_htpasswd(user: &str, apr1: &str) -> String {
    format!("{user}:{apr1}\n")
}

/// The stored login for display / MCP: `{user, password}`.
pub fn credentials(auth: &Value) -> Option<Value> {
    Some(json!({ "user": auth.get("user")?.as_str()?, "password": auth.get("password")?.as_str()? }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apr1_matches_htpasswd() {
        // Electron's share-auth.test.ts vectors (checked there against `openssl passwd -apr1`).
        assert_eq!(apr1_hash("correct horse", "Zq3f9xL2"), "$apr1$Zq3f9xL2$kol82OLPU2V7t7jZGOioP/");
        assert_eq!(apr1_hash("Tr0ub4dor&3", "miM99fRO"), "$apr1$miM99fRO$yeNM00pGX6fr1wxgv3Gbh0");
        assert_eq!(apr1_hash("correct horse", "abcdefgh"), "$apr1$abcdefgh$sIQmFnT1CuEXAsyjuXjUX/");
    }

    #[test]
    fn users_and_passwords() {
        assert_eq!(check_user(" guest "), Some("guest".into()));
        assert_eq!(check_user("a:b"), None);
        assert_eq!(check_user(""), None);
        assert!(check_password("12345678"));
        assert!(!check_password("1234567"));
        assert!(!check_password(" 12345678"));
        assert!(!check_password("pässwörd1"));
        let p = generate_password(16);
        assert_eq!(p.len(), 16);
        assert!(p.bytes().all(|b| PASSWORD_ALPHABET.contains(&b)));
    }

    #[test]
    fn resolving_a_request() {
        assert_eq!(resolve(None, None).unwrap(), None);
        let stored = build_stored("guest", "hunter2hunter2").unwrap();
        assert!(bcrypt::verify("hunter2hunter2", stored["bcrypt"].as_str().unwrap()).unwrap());
        assert_eq!(resolve(Some(&stored), None).unwrap(), Some(stored.clone()));
        assert_eq!(resolve(Some(&stored), Some(&json!({"enabled": false}))).unwrap(), None);
        assert_eq!(resolve(Some(&stored), Some(&json!({"enabled": true}))).unwrap(), Some(stored.clone()), "unchanged: not re-hashed");
        // A login that lost a hash gets it back; one that lost more is no login.
        for lost in ["apr1", "bcrypt"] {
            let mut damaged = stored.clone();
            damaged.as_object_mut().unwrap().remove(lost);
            for request in [None, Some(json!({"enabled": true}))] {
                let again = resolve(Some(&damaged), request.as_ref()).unwrap().unwrap();
                assert!(render_parts(&again).is_some() && caddy_hash(&again).is_some() && again["password"] == "hunter2hunter2", "{lost} {request:?}");
            }
        }
        for damaged in [json!("guest"), json!({"user": "guest"}), json!({"password": "hunter2hunter2"})] {
            assert_eq!(resolve(Some(&damaged), None).unwrap_err(), DAMAGED_ERROR);
        }
        let hash = |apr1: &str| render_parts(&json!({ "user": "guest", "password": "hunter2hunter2", "apr1": apr1 }));
        assert!(hash("$apr1$x$y").is_some() && hash("").is_none() && hash("hunter2hunter2").is_none() && hash("$apr1$x$y\nx:y").is_none());
        let fresh = resolve(None, Some(&json!({"enabled": true}))).unwrap().unwrap();
        assert_eq!(fresh["user"], "guest");
        assert_eq!(fresh["password"].as_str().unwrap().len(), 16);
        assert_eq!(resolve(None, Some(&json!({"enabled": true, "password": "short"}))).unwrap_err(), PASSWORD_ERROR);
        assert_eq!(resolve(None, Some(&json!({"enabled": true, "user": "a b"}))).unwrap_err(), USER_ERROR);
        assert_eq!(request_from_args(&json!({})), None);
        assert_eq!(request_from_args(&json!({"password": "longenough"})), Some(json!({"enabled": true, "password": "longenough"})));
        assert_eq!(request_from_args(&json!({"require_password": false})), Some(json!({"enabled": false})));
    }
}
