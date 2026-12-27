//! EnvKit's encrypted export envelope (`.ekx`), shared by every export that carries secrets.
//! Today: the Secrets vault backup (`kind: "vault"`, vault.rs). The SSH sessions export
//! (`kind: "ssh-sessions"`, `ssh/ekx.rs`) writes the same format with its own code and can call
//! this module one day.
//!
//! A JSON envelope: `{envkitExport: 2, kind, kdf: {alg: "argon2id", v: 19, m, t, p, salt},
//! aead: {alg: "xchacha20poly1305", nonce}, ciphertext}` (base64). The key is
//! argon2id(passphrase, salt) and the header (everything but the ciphertext, in a fixed text
//! form, the kind included) is the AEAD's associated data, so a changed header fails like a
//! wrong passphrase, and a file of one kind never opens as another.
//!
//! On open the KDF parameters are bounded before any work ([`MAX_M_KIB`], [`MAX_T`],
//! [`MAX_P`]), and a wrong passphrase, a changed header, a cut or otherwise damaged file all give
//! the same message ([`DAMAGED`]). The derived key and the plaintext live in zeroized buffers.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use zeroize::Zeroizing;

pub const FORMAT: u64 = 2;
/// The biggest export file read.
pub const MAX_FILE: u64 = 8 * 1024 * 1024;
/// The most memory (KiB) a file may ask the KDF for: 1 GiB.
pub const MAX_M_KIB: u32 = 1024 * 1024;
pub const MAX_T: u32 = 10;
pub const MAX_P: u32 = 16;
/// The shortest passphrase the window and the op accept (no composition rules).
pub const MIN_PASSPHRASE: usize = 10;
/// A wrong passphrase and a damaged file look the same.
pub const DAMAGED: &str = "Wrong passphrase, or the file is damaged.";

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kdf {
    /// Memory in KiB.
    pub m: u32,
    pub t: u32,
    pub p: u32,
}

/// What an export is written with: 64 MiB, 3 passes, 1 lane.
pub const DEFAULT_KDF: Kdf = Kdf { m: 65536, t: 3, p: 1 };

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Whether a file's text is an encrypted export (also a cut one: the marker comes first).
pub fn looks_encrypted(text: &str) -> bool {
    let head: String = text.chars().take(200).collect();
    head.contains("\"envkitExport\"")
}

/// The header as the AEAD's associated data: a fixed text form, so the JSON's spacing or key
/// order doesn't matter.
fn aad(kind: &str, kdf: Kdf, salt: &str, nonce: &str) -> Vec<u8> {
    format!("envkitExport={FORMAT}\nkind={kind}\nkdf=argon2id;v=19;m={};t={};p={};salt={salt}\naead=xchacha20poly1305;nonce={nonce}", kdf.m, kdf.t, kdf.p).into_bytes()
}

fn derive(passphrase: &str, salt: &[u8], kdf: Kdf) -> Result<Zeroizing<[u8; 32]>, ()> {
    let params = Params::new(kdf.m, kdf.t, kdf.p, Some(32)).map_err(|_| ())?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(passphrase.as_bytes(), salt, &mut key[..]).map_err(|_| ())?;
    Ok(key)
}

/// The encrypted file's text for this plaintext.
pub fn seal(kind: &str, plain: &[u8], passphrase: &str, kdf: Kdf) -> Result<String, String> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(format!("Use a passphrase of at least {MIN_PASSPHRASE} characters."));
    }
    let rng = SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; SALT_LEN], [0u8; NONCE_LEN]);
    rng.fill(&mut salt).and_then(|_| rng.fill(&mut nonce)).map_err(|_| "This system gave EnvKit no random numbers to encrypt with.".to_string())?;
    let key = derive(passphrase, &salt, kdf).map_err(|_| "Could not derive the encryption key.".to_string())?;
    let (salt_s, nonce_s) = (b64().encode(salt), b64().encode(nonce));
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "Could not encrypt the export.".to_string())?;
    let ct = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: &aad(kind, kdf, &salt_s, &nonce_s) })
        .map_err(|_| "Could not encrypt the export.".to_string())?;
    let v = json!({
        "envkitExport": FORMAT,
        "kind": kind,
        "kdf": { "alg": "argon2id", "v": 19, "m": kdf.m, "t": kdf.t, "p": kdf.p, "salt": salt_s },
        "aead": { "alg": "xchacha20poly1305", "nonce": nonce_s },
        "ciphertext": b64().encode(ct),
    });
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// A checked header: the KDF parameters, the salt and nonce as written (for the AAD) and decoded.
type Header = (Kdf, String, String, Vec<u8>, [u8; NONCE_LEN]);

/// The header's KDF parameters, salt and nonce, checked (bounds before any work).
fn header(kind: &str, v: &Value) -> Option<Header> {
    if v.get("envkitExport").and_then(Value::as_u64) != Some(FORMAT) || v.get("kind").and_then(Value::as_str) != Some(kind) {
        return None;
    }
    let k = v.get("kdf")?;
    let a = v.get("aead")?;
    if k.get("alg").and_then(Value::as_str) != Some("argon2id") || k.get("v").and_then(Value::as_u64) != Some(19) || a.get("alg").and_then(Value::as_str) != Some("xchacha20poly1305") {
        return None;
    }
    let n = |key: &str| k.get(key).and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok());
    let kdf = Kdf { m: n("m")?, t: n("t")?, p: n("p")? };
    if kdf.m > MAX_M_KIB || kdf.t == 0 || kdf.t > MAX_T || kdf.p == 0 || kdf.p > MAX_P || kdf.m < 8 * kdf.p {
        return None;
    }
    let salt_s = k.get("salt").and_then(Value::as_str)?.to_string();
    let nonce_s = a.get("nonce").and_then(Value::as_str)?.to_string();
    let salt = b64().decode(&salt_s).ok().filter(|s| (8..=64).contains(&s.len()))?;
    let nonce: [u8; NONCE_LEN] = b64().decode(&nonce_s).ok()?.try_into().ok()?;
    Some((kdf, salt_s, nonce_s, salt, nonce))
}

/// The kind a file says it is (None: not an export envelope).
pub fn kind_of(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.get("envkitExport")?;
    v.get("kind").and_then(Value::as_str).map(str::to_string)
}

/// The plaintext of an encrypted export of this kind. Every failure is [`DAMAGED`].
pub fn open(kind: &str, text: &str, passphrase: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| DAMAGED.to_string())?;
    let (kdf, salt_s, nonce_s, salt, nonce) = header(kind, &v).ok_or(DAMAGED)?;
    let ct = v.get("ciphertext").and_then(Value::as_str).and_then(|c| b64().decode(c).ok()).ok_or(DAMAGED)?;
    let key = derive(passphrase, &salt, kdf).map_err(|_| DAMAGED.to_string())?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| DAMAGED.to_string())?;
    let plain = cipher.decrypt(&XNonce::from(nonce), Payload { msg: &ct, aad: &aad(kind, kdf, &salt_s, &nonce_s) }).map_err(|_| DAMAGED.to_string())?;
    Ok(Zeroizing::new(plain))
}

/// Overwrites every string in a JSON value (decrypted or to-be-encrypted secrets) before it is
/// dropped.
pub fn wipe(v: &mut Value) {
    use zeroize::Zeroize as _;
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Small parameters keep the debug-build tests fast; the format is the same.
    const FAST: Kdf = Kdf { m: 64, t: 1, p: 1 };
    const PASS: &str = "correct horse battery";
    const K: &str = "vault";

    fn edit(text: &str, f: impl FnOnce(&mut Value)) -> String {
        let mut v: Value = serde_json::from_str(text).unwrap();
        f(&mut v);
        serde_json::to_string(&v).unwrap()
    }

    #[test]
    fn round_trip_and_every_failure_looks_the_same() {
        let text = seal(K, b"{\"secret\":\"hunter2\"}", PASS, FAST).unwrap();
        assert!(looks_encrypted(&text) && !text.contains("hunter2"));
        assert_eq!(kind_of(&text).as_deref(), Some("vault"));
        assert_eq!(&open(K, &text, PASS).unwrap()[..], b"{\"secret\":\"hunter2\"}");
        assert_eq!(open(K, &text, "correct horse battery!").unwrap_err(), DAMAGED);
        // Another kind's file never opens as this one, even with its kind field rewritten (AAD).
        assert_eq!(open("ssh-sessions", &text, PASS).unwrap_err(), DAMAGED);
        let relabeled = edit(&seal("ssh-sessions", b"x", PASS, FAST).unwrap(), |v| v["kind"] = json!(K));
        assert_eq!(open(K, &relabeled, PASS).unwrap_err(), DAMAGED);
        let more_t = edit(&text, |v| v["kdf"]["t"] = json!(2));
        assert_eq!(open(K, &more_t, PASS).unwrap_err(), DAMAGED);
        let flipped = edit(&text, |v| {
            let mut ct = b64().decode(v["ciphertext"].as_str().unwrap()).unwrap();
            ct[0] ^= 1;
            v["ciphertext"] = json!(b64().encode(ct));
        });
        assert_eq!(open(K, &flipped, PASS).unwrap_err(), DAMAGED);
        let cut = &text[..text.len() / 2];
        assert!(looks_encrypted(cut));
        assert_eq!(open(K, cut, PASS).unwrap_err(), DAMAGED);
        assert_ne!(seal(K, b"x", PASS, FAST).unwrap(), seal(K, b"x", PASS, FAST).unwrap());
    }

    #[test]
    fn oversized_kdf_parameters_are_refused_before_any_work() {
        let text = seal(K, b"x", PASS, FAST).unwrap();
        for (k, n) in [("m", u64::from(MAX_M_KIB) + 1), ("t", u64::from(MAX_T) + 1), ("p", u64::from(MAX_P) + 1), ("t", 0), ("m", u64::from(u32::MAX) + 1)] {
            let big = edit(&text, |v| v["kdf"][k] = json!(n));
            assert!(header(K, &serde_json::from_str(&big).unwrap()).is_none(), "{k}={n}");
            assert_eq!(open(K, &big, PASS).unwrap_err(), DAMAGED);
        }
        let salt = edit(&text, |v| v["kdf"]["salt"] = json!(b64().encode([1u8; 4])));
        assert_eq!(open(K, &salt, PASS).unwrap_err(), DAMAGED);
        let nonce = edit(&text, |v| v["aead"]["nonce"] = json!(b64().encode([1u8; 12])));
        assert_eq!(open(K, &nonce, PASS).unwrap_err(), DAMAGED);
    }

    #[test]
    fn a_short_passphrase_is_refused() {
        assert!(seal(K, b"x", "123456789", FAST).unwrap_err().contains("at least 10"));
        assert!(seal(K, b"x", "ééééééééé", FAST).is_err());
        assert!(seal(K, b"x", "éééééééééé", FAST).is_ok());
    }

    #[test]
    fn default_parameters_are_inside_the_open_bounds() {
        let k = DEFAULT_KDF;
        assert!(k.m <= MAX_M_KIB && k.t <= MAX_T && k.p <= MAX_P);
    }

    #[test]
    fn wipe_clears_every_string() {
        let mut v = json!({ "a": "secret", "b": [{ "c": "pem" }], "n": 1 });
        wipe(&mut v);
        assert_eq!(v, json!({ "a": "", "b": [{ "c": "" }], "n": 1 }));
    }
}
