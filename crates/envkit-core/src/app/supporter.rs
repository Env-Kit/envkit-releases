//! EnvKit Supporter: the Ko-fi supporter token and the cosmetic `[general]` keys it unlocks
//! (Electron: shared/supporter.ts, src/main/supporter.ts, src/engine/supporter-prefs.ts).
//!
//! The token is `base64url(payload JSON bytes) "." base64url(Ed25519 signature over exactly those
//! bytes)` and the payload is
//! `{ v: 1, kind: "supporter", emailHash, issuedAt }`. The request is `{ email, installId }`
//! ([`install_id`], shared with Electron); `{ supporter: false, reason: "device_limit" }` means the
//! email already unlocked 3 other installs. The token is checked OFFLINE against
//! [`PUBLIC_KEYS`]. Keys: `supporter` (bool), `supporter_token`, `supporter_theme`, `app_icon`.
//! An unknown or default theme/icon id removes its key: a config without them is the default
//! theme and icon, locked.

use base64::Engine as _;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Theme ids (`default` sets nothing and is always free).
pub const THEMES: &[&str] = &["default", "midnight", "gold", "aurora", "mono", "rose", "forest"];
/// Old theme ids still found in config.toml, and what they are called now (shared/supporter.ts
/// LEGACY_THEME_IDS).
pub const LEGACY_THEMES: &[(&str, &str)] = &[("ember", "gold")];
/// App icon ids (`default` is the shipped icon).
pub const ICONS: &[&str] = &["default", "gold", "midnight", "mono", "outline"];
/// The ONLY keys a shipped build trusts (the same list as shared/supporter.ts): raw Ed25519
/// public keys (base64url), newest first. The production key, as SPKI PEM:
/// `MCowBQYDK2VwAyEAlt9rXOl5gcLYwcK1to9ihNoX3F6edvs2N+bBCX/KD/I=` (a test pins both forms).
pub const PUBLIC_KEYS: &[&str] = &["lt9rXOl5gcLYwcK1to9ihNoX3F6edvs2N-bBCX_KD_I"];

/// The keys a token may be signed by: [`PUBLIC_KEYS`], plus ENVKIT_SUPPORTER_TEST_PUBKEY (raw,
/// base64url) in debug and `test-seams` builds only, as ENVKIT_UPDATE_PUBKEYS (updates.rs).
pub fn trusted_keys() -> Vec<String> {
    let mut keys: Vec<String> = PUBLIC_KEYS.iter().map(|k| k.to_string()).collect();
    if cfg!(any(debug_assertions, feature = "test-seams")) {
        if let Some(k) = std::env::var("ENVKIT_SUPPORTER_TEST_PUBKEY").ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
            keys.push(k);
        }
    }
    keys
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// A known theme id, else "default".
pub fn theme_id(v: Option<&Value>) -> &'static str {
    known(THEMES, legacy_theme(v).map(|id| json!(id)).as_ref().or(v))
}

fn legacy_theme(v: Option<&Value>) -> Option<&'static str> {
    let s = v.and_then(Value::as_str)?;
    LEGACY_THEMES.iter().find(|(old, _)| *old == s).map(|(_, new)| *new)
}

/// Rewrites a stored old theme id under its new name (Electron's applySupporterPrefs does the
/// same on every save), so `supporter_theme = "ember"` becomes `"gold"` on the next save.
pub fn migrate_general(general: &mut std::collections::BTreeMap<String, Value>) {
    if let Some(new) = legacy_theme(general.get("supporter_theme")) {
        general.insert("supporter_theme".into(), json!(new));
    }
}

/// A known icon id, else "default".
pub fn icon_id(v: Option<&Value>) -> &'static str {
    known(ICONS, v)
}

fn known(list: &[&'static str], v: Option<&Value>) -> &'static str {
    let s = v.and_then(Value::as_str).unwrap_or("");
    list.iter().find(|id| **id == s).copied().unwrap_or("default")
}

fn decode(part: &str) -> Option<Vec<u8>> {
    // Accept padded base64url too (a server may pad).
    B64.decode(part.trim_end_matches('=')).ok()
}

/// True when `token` is a v1 supporter token signed by one of `keys`.
pub fn verify_token_with(token: &str, keys: &[&str]) -> bool {
    let mut parts = token.trim().split('.');
    let (Some(body), Some(sig), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    if body.is_empty() || sig.is_empty() {
        return false;
    }
    let Some(bytes) = decode(body) else { return false };
    let Some(payload) = serde_json::from_slice::<Value>(&bytes).ok() else { return false };
    if payload.get("v").and_then(Value::as_u64) != Some(1) || payload.get("kind").and_then(Value::as_str) != Some("supporter") {
        return false;
    }
    let Some(sig) = decode(sig).filter(|s| s.len() == 64) else { return false };
    keys.iter().filter_map(|k| decode(k)).filter(|k| k.len() == 32).any(|k| {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, k).verify(&bytes, &sig).is_ok()
    })
}

/// [`verify_token_with`] the trusted keys.
pub fn verify_token(token: &str) -> bool {
    let keys = trusted_keys();
    verify_token_with(token, &keys.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Whether a `[general]` map holds a token that verifies.
pub fn unlocked(general: &std::collections::BTreeMap<String, Value>) -> bool {
    general.get("supporter_token").and_then(Value::as_str).is_some_and(verify_token)
}

/// Normalizes a settings patch's supporter keys in place (Electron's applySupporterPrefs): a
/// default/unknown theme or icon becomes null (removes the key), `supporter: false` and an empty
/// token become null. A wrong type is refused.
pub fn normalize_patch(general: &mut Map<String, Value>) -> Result<(), String> {
    for (key, list) in [("supporter_theme", THEMES), ("app_icon", ICONS)] {
        if let Some(v) = general.get(key) {
            if !v.is_null() && !v.is_string() {
                return Err(format!("{key} must be a string"));
            }
            let id = if key == "supporter_theme" { theme_id(Some(v)) } else { known(list, Some(v)) };
            general.insert(key.into(), if id == "default" { Value::Null } else { json!(id) });
        }
    }
    if let Some(v) = general.get("supporter") {
        let on = match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            _ => return Err("supporter must be true or false".into()),
        };
        general.insert("supporter".into(), if on { json!(true) } else { Value::Null });
    }
    if let Some(v) = general.get("supporter_token") {
        let t = match v {
            Value::Null => String::new(),
            Value::String(s) => s.trim().to_string(),
            _ => return Err("supporter_token must be a string".into()),
        };
        general.insert("supporter_token".into(), if t.is_empty() { Value::Null } else { json!(t) });
    }
    Ok(())
}

/// What a stored `[general]` shows the renderer: an unknown theme/icon id is left out (default).
pub fn clean_general(g: &mut Map<String, Value>) {
    for (key, list) in [("supporter_theme", THEMES), ("app_icon", ICONS)] {
        if !g.contains_key(key) {
            continue;
        }
        let id = if key == "supporter_theme" { theme_id(g.get(key)) } else { known(list, g.get(key)) };
        if id == "default" {
            g.remove(key);
        } else {
            g.insert(key.into(), json!(id));
        }
    }
}

/// The verify endpoint: ENVKIT_SUPPORTER_URL (tests) or `<ENVKIT_STATS_URL>/public/supporter/verify`.
pub fn verify_url() -> String {
    if let Some(u) = std::env::var("ENVKIT_SUPPORTER_URL").ok().map(|u| u.trim().to_string()).filter(|u| !u.is_empty()) {
        return u;
    }
    let base = std::env::var("ENVKIT_STATS_URL").ok().map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
    format!("{}/public/supporter/verify", base.unwrap_or_else(|| "https://stats.envkit.net".into()))
}

/// The unlock request's outcome (Electron's SupporterVerifyResult) and the token to store.
pub struct VerifyOutcome {
    pub result: Value,
    pub token: Option<String>,
}

/// `<dataDir>/supporter-install-id`, the id the backend counts toward its 3 installs per Ko-fi
/// email. Electron reads and writes the same file (main/supporter.ts supporterInstallId), so the
/// app and the daemon on one machine are one device.
pub const INSTALL_ID_FILE: &str = "supporter-install-id";

/// What the backend accepts: 8-128 characters of `[A-Za-z0-9_-]`.
fn valid_install_id(v: &str) -> bool {
    (8..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// (file exists, its id when well formed)
fn read_install_id(file: &std::path::Path) -> (bool, Option<String>) {
    match std::fs::read_to_string(file) {
        Ok(v) => {
            let v = v.trim();
            (true, valid_install_id(v).then(|| v.to_string()))
        }
        Err(_) => (false, None),
    }
}

/// This install's id: 32 random hex characters, created once with an exclusive create so the
/// daemon and Electron converge on one value. None when it can't be stored (a throwaway id would
/// take a new device slot on every try).
pub fn install_id(data: &std::path::Path) -> Option<String> {
    use std::io::Write;
    let file = data.join(INSTALL_ID_FILE);
    let (exists, id) = read_install_id(&file);
    if id.is_some() {
        return id;
    }
    let fresh = crate::base::broker_protocol::random_hex(16);
    let _ = std::fs::create_dir_all(data);
    // A malformed file is replaced; a missing one is created only if nobody else just did.
    let opened = if exists { std::fs::File::create(&file) } else { std::fs::OpenOptions::new().write(true).create_new(true).open(&file) };
    match opened {
        Ok(mut f) => f.write_all(fresh.as_bytes()).ok().map(|_| fresh),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_install_id(&file).1,
        Err(_) => None,
    }
}

/// POSTs `{email, installId}` to `url` and checks the answer (blocking; run off the async
/// runtime). The email is sent once and never stored.
pub fn request_token(url: &str, email: &str, install_id: Option<&str>, keys: &[&str]) -> VerifyOutcome {
    let email = email.trim();
    let state = |s: &str| VerifyOutcome { result: json!({ "state": s }), token: None };
    if email.is_empty() || !email.contains('@') {
        return VerifyOutcome { result: json!({ "state": "invalid", "detail": "email" }), token: None };
    }
    let Some(install_id) = install_id else {
        return VerifyOutcome { result: json!({ "state": "offline", "detail": format!("couldn't store {INSTALL_ID_FILE}") }), token: None };
    };
    let agent = crate::base::http_client::builder(url).timeout(Duration::from_secs(15)).build();
    let body = match agent.post(url).set("content-type", "application/json").send_json(json!({ "email": email, "installId": install_id })) {
        Ok(r) => r.into_json::<Value>().unwrap_or(Value::Null),
        Err(ureq::Error::Status(404, _)) => return state("not_found"),
        Err(ureq::Error::Status(400 | 413, _)) => return VerifyOutcome { result: json!({ "state": "invalid", "detail": "email" }), token: None },
        Err(ureq::Error::Status(429, _)) => return state("rate_limited"),
        Err(ureq::Error::Status(503, _)) => return state("unavailable"),
        Err(ureq::Error::Status(code, _)) => return VerifyOutcome { result: json!({ "state": "offline", "detail": format!("HTTP {code}") }), token: None },
        Err(e) => return VerifyOutcome { result: json!({ "state": "offline", "detail": e.to_string() }), token: None },
    };
    if body.get("supporter") == Some(&Value::Bool(false)) {
        // The email already unlocked 3 other installs.
        if body.get("reason").and_then(Value::as_str) == Some("device_limit") {
            return state("device_limit");
        }
        return state("not_found");
    }
    match body.get("token").and_then(Value::as_str) {
        Some(t) if verify_token_with(t, keys) => VerifyOutcome { result: json!({ "state": "unlocked" }), token: Some(t.to_string()) },
        Some(_) => VerifyOutcome { result: json!({ "state": "invalid", "detail": "signature" }), token: None },
        None => state("not_found"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    /// A fresh key pair: (signer, base64url public key).
    pub(crate) fn keypair() -> (Ed25519KeyPair, String) {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pk = B64.encode(kp.public_key().as_ref());
        (kp, pk)
    }

    pub(crate) fn sign(kp: &Ed25519KeyPair, payload: &Value) -> String {
        let bytes = serde_json::to_vec(payload).unwrap();
        format!("{}.{}", B64.encode(&bytes), B64.encode(kp.sign(&bytes).as_ref()))
    }

    #[test]
    fn the_shipped_key_is_the_production_pem() {
        use base64::engine::general_purpose::STANDARD;
        let der = STANDARD.decode("MCowBQYDK2VwAyEAlt9rXOl5gcLYwcK1to9ihNoX3F6edvs2N+bBCX/KD/I=").unwrap();
        assert_eq!(der.len(), 44);
        assert_eq!(PUBLIC_KEYS, &[B64.encode(&der[12..]).as_str()]);
    }

    #[test]
    fn request_token_states_against_a_local_server() {
        use std::io::{BufRead, BufReader, Read, Write};
        let (kp, pk) = keypair();
        let good = sign(&kp, &json!({ "v": 1, "kind": "supporter", "emailHash": "x", "issuedAt": "t" }));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/public/supporter/verify", l.local_addr().unwrap());
        let answers = vec![
            (200, json!({ "supporter": true, "token": good }).to_string()),
            (200, json!({ "supporter": false }).to_string()),
            (200, json!({ "supporter": false, "reason": "device_limit", "limit": 3 }).to_string()),
            (429, json!({ "error": "Too many tries — wait a minute" }).to_string()),
            (503, json!({ "error": "supporter check unavailable" }).to_string()),
            (400, "{}".to_string()),
        ];
        let n = answers.len();
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        std::thread::spawn(move || {
            for ((code, body), s) in answers.into_iter().zip(l.incoming()) {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut b = vec![0; len];
                r.read_exact(&mut b).unwrap();
                tx.send(serde_json::from_slice(&b).unwrap()).unwrap();
                write!(s, "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let states: Vec<Value> = (0..n).map(|_| request_token(&url, "fan@example.com", Some("0123456789abcdef"), &[&pk]).result).collect();
        assert_eq!(
            states,
            vec![
                json!({ "state": "unlocked" }),
                json!({ "state": "not_found" }),
                json!({ "state": "device_limit" }),
                json!({ "state": "rate_limited" }),
                json!({ "state": "unavailable" }),
                json!({ "state": "invalid", "detail": "email" }),
            ]
        );
        let sent: Vec<Value> = rx.try_iter().collect();
        assert_eq!(sent.len(), n);
        assert!(sent.iter().all(|b| *b == json!({ "email": "fan@example.com", "installId": "0123456789abcdef" })), "{sent:?}");
        assert_eq!(request_token("http://127.0.0.1:9/x", "a@b.c", Some("0123456789abcdef"), &[&pk]).result["state"], json!("offline"));
        // No id that could be stored: nothing is sent.
        assert_eq!(request_token(&url, "a@b.c", None, &[&pk]).result["state"], json!("offline"));
    }

    #[test]
    fn install_id_is_created_once_and_shared_with_electron() {
        let d = tempfile::tempdir().unwrap();
        let id = install_id(d.path()).unwrap();
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(std::fs::read_to_string(d.path().join(INSTALL_ID_FILE)).unwrap(), id);
        assert_eq!(install_id(d.path()).as_deref(), Some(id.as_str()));
        // A file Electron wrote is used as is (whitespace trimmed); a malformed one is replaced.
        std::fs::write(d.path().join(INSTALL_ID_FILE), "4f1c0d2e9a8b7c6d5e4f3a2b1c0d9e8f\n").unwrap();
        assert_eq!(install_id(d.path()).as_deref(), Some("4f1c0d2e9a8b7c6d5e4f3a2b1c0d9e8f"));
        std::fs::write(d.path().join(INSTALL_ID_FILE), "no good").unwrap();
        let fresh = install_id(d.path()).unwrap();
        assert!(valid_install_id(&fresh) && fresh != "no good");
        // A data dir that is a file: no id.
        let blocker = d.path().join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();
        assert_eq!(install_id(&blocker), None);
    }

    fn good() -> Value {
        json!({ "v": 1, "kind": "supporter", "emailHash": "ab12", "issuedAt": "2026-11-12T00:00:00Z" })
    }

    #[test]
    fn a_signed_token_verifies_and_round_trips() {
        let (kp, pk) = keypair();
        let t = sign(&kp, &good());
        assert!(verify_token_with(&t, &[&pk]));
        // An old key second still works (rotation).
        let (_, other) = keypair();
        assert!(verify_token_with(&t, &[&other, &pk]));
    }

    #[test]
    fn bad_signature_wrong_kind_and_junk_are_refused() {
        let (kp, pk) = keypair();
        let (_, other) = keypair();
        let t = sign(&kp, &good());
        assert!(!verify_token_with(&t, &[&other]), "another key");
        let (body, sig) = t.split_once('.').unwrap();
        let mut bytes = B64.decode(sig).unwrap();
        bytes[0] ^= 1;
        assert!(!verify_token_with(&format!("{body}.{}", B64.encode(bytes)), &[&pk]), "flipped bit");
        let mut wrong = good();
        wrong["kind"] = json!("donor");
        assert!(!verify_token_with(&sign(&kp, &wrong), &[&pk]), "wrong kind");
        let mut v2 = good();
        v2["v"] = json!(2);
        assert!(!verify_token_with(&sign(&kp, &v2), &[&pk]), "unknown version");
        for junk in ["", ".", "abc", "a.b.c", "e30.AAAA"] {
            assert!(!verify_token_with(junk, &[&pk]), "{junk}");
        }
        // The production key did not sign this.
        assert!(!verify_token_with(&t, PUBLIC_KEYS));
    }

    #[test]
    fn unknown_theme_and_icon_fall_back_to_default() {
        assert_eq!(theme_id(Some(&json!("gold"))), "gold");
        assert_eq!(theme_id(Some(&json!("rose"))), "rose");
        assert_eq!(theme_id(Some(&json!("forest"))), "forest");
        assert_eq!(theme_id(Some(&json!("neon"))), "default");
        assert_eq!(theme_id(None), "default");
        assert_eq!(icon_id(Some(&json!("gold"))), "gold");
        assert_eq!(icon_id(Some(&json!(3))), "default");
        let mut p = json!({ "supporter_theme": "neon", "app_icon": "outline", "supporter": false, "supporter_token": "  " }).as_object().unwrap().clone();
        normalize_patch(&mut p).unwrap();
        assert_eq!(Value::Object(p), json!({ "supporter_theme": null, "app_icon": "outline", "supporter": null, "supporter_token": null }));
        assert!(normalize_patch(json!({ "supporter_theme": 1 }).as_object_mut().unwrap()).is_err());
        let mut g = json!({ "supporter_theme": "neon", "app_icon": "mono" }).as_object().unwrap().clone();
        clean_general(&mut g);
        assert_eq!(Value::Object(g), json!({ "app_icon": "mono" }));
    }

    #[test]
    fn the_old_ember_theme_loads_and_saves_as_gold() {
        assert_eq!(theme_id(Some(&json!("ember"))), "gold");
        let mut g = json!({ "supporter_theme": "ember" }).as_object().unwrap().clone();
        clean_general(&mut g);
        assert_eq!(Value::Object(g), json!({ "supporter_theme": "gold" }));
        let mut p = json!({ "supporter_theme": "ember" }).as_object().unwrap().clone();
        normalize_patch(&mut p).unwrap();
        assert_eq!(Value::Object(p), json!({ "supporter_theme": "gold" }));
        let mut stored: std::collections::BTreeMap<String, Value> = [("supporter_theme".to_string(), json!("ember")), ("app_icon".to_string(), json!("gold"))].into_iter().collect();
        migrate_general(&mut stored);
        assert_eq!(stored.get("supporter_theme"), Some(&json!("gold")));
        assert_eq!(stored.get("app_icon"), Some(&json!("gold")));
    }
}
