//! The Settings tabs of Mercure, Valkey, Typesense and RustFS (Electron's orchestrator
//! getMercureSettings … saveRustfsSettings, src/engine/mercure.ts, rustfs.ts, rustfs-keys.ts,
//! typesense-key.ts). The values are read from and written to their `[services.<id>]` sections
//! of config.toml exactly as Electron keeps them. The engine restarts a running one after
//! a change.

use serde_json::{json, Map, Value};

pub const MERCURE_DEFAULT_PORT: u16 = 3700;
pub const MERCURE_DEFAULT_HOST: &str = "mercure.test";
pub const MERCURE_ISSUER: &str = "https://localhost";
pub const MERCURE_HUB_PATH: &str = "/.well-known/mercure";
pub const VALKEY_DEFAULT_PORT: u16 = 6380;
pub const TYPESENSE_DEFAULT_PORT: u16 = 8108;
pub const TYPESENSE_DEFAULT_PEERING_PORT: u16 = 8107;
pub const TYPESENSE_SAME_PORTS: &str = "Typesense needs two different ports: the API port and the peering port.";
pub const RUSTFS_DEFAULT_PORT: u16 = 9600;
pub const RUSTFS_DEFAULT_CONSOLE_PORT: u16 = 9601;
pub const RUSTFS_REGION: &str = "us-east-1";
pub const RUSTFS_DEFAULT_BUCKET: &str = "local";
pub const RUSTFS_CONSOLE_PATH: &str = "/rustfs/console/";

fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b);
    b
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn str_of<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A port as Electron stores it; 0 (or missing) reads as `default` where Electron uses `||`.
fn port_of(m: &Map<String, Value>, k: &str, default: u16) -> u16 {
    m.get(k).and_then(Value::as_u64).filter(|p| *p > 0 && *p <= 65535).map_or(default, |p| p as u16)
}

/// Electron's isUsablePort: a whole number 1–65535 (anything else keeps the stored port).
pub fn usable_port(v: Option<&Value>) -> Option<u16> {
    let f = v?.as_f64()?;
    (f.fract() == 0.0 && f > 0.0 && f <= 65535.0).then_some(f as u16)
}

/// Electron's isValidBucketName (BUCKET_NAME_RE on the trimmed name).
pub fn valid_bucket_name(name: &str) -> bool {
    let b = name.trim().as_bytes();
    let edge = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    (3..=63).contains(&b.len()) && edge(b[0]) && edge(b[b.len() - 1]) && b.iter().all(|&c| edge(c) || c == b'.' || c == b'-')
}

// ---- Mercure ----

/// ensureMercureJwtKeys: both blank → one shared 64-hex secret; one blank → it copies the
/// other. True when `m` changed.
pub fn ensure_mercure_keys(m: &mut Map<String, Value>) -> bool {
    let (p, s) = (str_of(m, "publisher_jwt_key").trim().to_string(), str_of(m, "subscriber_jwt_key").trim().to_string());
    if !p.is_empty() && !s.is_empty() {
        return false;
    }
    let secret = if !p.is_empty() {
        p.clone()
    } else if !s.is_empty() {
        s.clone()
    } else {
        hex(&random_bytes(32))
    };
    m.insert("publisher_jwt_key".into(), json!(if p.is_empty() { secret.clone() } else { p }));
    m.insert("subscriber_jwt_key".into(), json!(if s.is_empty() { secret } else { s }));
    true
}

/// mercureProxyHostname: the `.test` host proxied to the hub, None when that vhost is off,
/// Mercure isn't installed, or a site already serves that name.
pub fn mercure_proxy_host(m: &Map<String, Value>, site_hosts: &[String]) -> Option<String> {
    if m.get("enabled") == Some(&json!(false)) || str_of(m, "binary").is_empty() {
        return None;
    }
    let host = m.get("hostname").and_then(Value::as_str).unwrap_or(MERCURE_DEFAULT_HOST).trim().to_lowercase();
    if host.is_empty() || !host.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'.' || c == b'-') {
        return None;
    }
    (!site_hosts.iter().any(|h| h.trim().to_lowercase() == host)).then_some(host)
}

/// mercureConnection + defaultHostname (getMercureSettings). `https_url` turns the proxy host
/// into its https URL (the web server's SSL port).
pub fn mercure_settings(m: &Map<String, Value>, site_hosts: &[String], https_url: &dyn Fn(&str) -> String) -> Value {
    let port = port_of(m, "port", MERCURE_DEFAULT_PORT);
    let local = format!("http://127.0.0.1:{port}");
    let host = mercure_proxy_host(m, site_hosts).unwrap_or_default();
    let public = if host.is_empty() { local.clone() } else { https_url(&host) };
    json!({
        "port": port,
        "url": format!("{local}{MERCURE_HUB_PATH}"),
        "publicUrl": format!("{public}{MERCURE_HUB_PATH}"),
        "jwtSecret": str_of(m, "publisher_jwt_key"),
        "subscriberJwtSecret": str_of(m, "subscriber_jwt_key"),
        "issuer": MERCURE_ISSUER,
        "hostname": host,
        "debuggerUrl": format!("{public}{MERCURE_HUB_PATH}/debug/"),
        "defaultHostname": MERCURE_DEFAULT_HOST,
    })
}

/// saveMercureSettings on the section: a new port (validated as Electron does) and/or a fresh
/// secret (both keys cleared, then one new shared secret).
pub fn save_mercure(m: &mut Map<String, Value>, patch: &Map<String, Value>) -> Result<(), String> {
    if let Some(p) = patch.get("port").filter(|p| !p.is_null()) {
        let stored = port_of(m, "port", MERCURE_DEFAULT_PORT);
        if p.as_f64() != Some(f64::from(stored)) {
            let port = usable_port(Some(p)).ok_or_else(|| format!("Mercure port {} is not a valid TCP port (1–65535).", js_number(p)))?;
            m.insert("port".into(), json!(port));
        }
    }
    if patch.get("regenerateSecret").and_then(Value::as_bool) == Some(true) {
        m.insert("publisher_jwt_key".into(), json!(""));
        m.insert("subscriber_jwt_key".into(), json!(""));
    }
    ensure_mercure_keys(m);
    Ok(())
}

/// A value as JS prints it in a template string (`${patch.port}`).
fn js_number(v: &Value) -> String {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15).map_or_else(|| n.to_string(), |f| format!("{}", f as i64)),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ---- Valkey ----

pub fn valkey_settings(v: &Map<String, Value>) -> Value {
    json!({ "host": "127.0.0.1", "port": port_of(v, "port", VALKEY_DEFAULT_PORT) })
}

/// saveValkeySettings: a usable port replaces the stored one; anything else keeps it.
pub fn save_valkey(v: &mut Map<String, Value>, patch: &Map<String, Value>) {
    if let Some(p) = usable_port(patch.get("port")) {
        v.insert("port".into(), json!(p));
    }
}

// ---- Typesense ----

/// ensureTypesenseApiKey: a 48-hex admin key when there is none. True when it changed.
pub fn ensure_typesense_key(t: &mut Map<String, Value>) -> bool {
    if !str_of(t, "api_key").trim().is_empty() {
        return false;
    }
    t.insert("api_key".into(), json!(hex(&random_bytes(24))));
    true
}

pub fn typesense_settings(t: &Map<String, Value>) -> Value {
    json!({ "host": "127.0.0.1", "port": port_of(t, "port", TYPESENSE_DEFAULT_PORT), "peeringPort": port_of(t, "peering_port", TYPESENSE_DEFAULT_PEERING_PORT), "apiKey": str_of(t, "api_key") })
}

/// saveTypesenseSettings: the two ports must differ; a new API key only on request.
pub fn save_typesense(t: &mut Map<String, Value>, patch: &Map<String, Value>) -> Result<(), String> {
    let port = usable_port(patch.get("port")).unwrap_or_else(|| port_of(t, "port", TYPESENSE_DEFAULT_PORT));
    let peering = usable_port(patch.get("peeringPort")).unwrap_or_else(|| port_of(t, "peering_port", TYPESENSE_DEFAULT_PEERING_PORT));
    if port == peering {
        return Err(TYPESENSE_SAME_PORTS.into());
    }
    t.insert("port".into(), json!(port));
    t.insert("peering_port".into(), json!(peering));
    if patch.get("regenerateApiKey").and_then(Value::as_bool) == Some(true) {
        t.insert("api_key".into(), json!(""));
    }
    ensure_typesense_key(t);
    Ok(())
}

// ---- RustFS ----

/// ensureRustfsCredentials: a 20-character AWS-style access key and a 40-hex secret key when
/// missing; existing keys are never replaced. True when anything was generated.
pub fn ensure_rustfs_credentials(r: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    if str_of(r, "access_key").trim().is_empty() {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        // Rejection sampling keeps every character equally likely (crypto.randomInt).
        let mut key = String::new();
        while key.len() < 20 {
            for b in random_bytes(32) {
                if (b as usize) < 252 && key.len() < 20 {
                    key.push(ALPHABET[b as usize % ALPHABET.len()] as char);
                }
            }
        }
        r.insert("access_key".into(), json!(key));
        changed = true;
    }
    if str_of(r, "secret_key").trim().is_empty() {
        r.insert("secret_key".into(), json!(hex(&random_bytes(20))));
        changed = true;
    }
    changed
}

/// rustfsConnection: endpoint, console, credentials, region, bucket and the Laravel .env block.
pub fn rustfs_settings(r: &Map<String, Value>) -> Value {
    let port = port_of(r, "port", RUSTFS_DEFAULT_PORT);
    let console = port_of(r, "console_port", RUSTFS_DEFAULT_CONSOLE_PORT);
    let endpoint = format!("http://127.0.0.1:{port}");
    let bucket = Some(str_of(r, "bucket")).filter(|b| !b.is_empty()).unwrap_or(RUSTFS_DEFAULT_BUCKET);
    let (ak, sk) = (str_of(r, "access_key"), str_of(r, "secret_key"));
    let env = [
        format!("AWS_ACCESS_KEY_ID={ak}"),
        format!("AWS_SECRET_ACCESS_KEY={sk}"),
        format!("AWS_DEFAULT_REGION={RUSTFS_REGION}"),
        format!("AWS_BUCKET={bucket}"),
        format!("AWS_ENDPOINT={endpoint}"),
        "AWS_USE_PATH_STYLE_ENDPOINT=true".into(),
    ]
    .join("\n");
    json!({
        "port": port, "consolePort": console, "endpoint": endpoint,
        "consoleUrl": format!("http://127.0.0.1:{console}{RUSTFS_CONSOLE_PATH}"),
        "accessKey": ak, "secretKey": sk, "region": RUSTFS_REGION, "bucket": bucket, "env": env,
    })
}

/// saveRustfsSettings: the S3 and console ports must differ; a bucket name is checked.
pub fn save_rustfs(r: &mut Map<String, Value>, patch: &Map<String, Value>) -> Result<(), String> {
    let port = usable_port(patch.get("port")).unwrap_or_else(|| port_of(r, "port", RUSTFS_DEFAULT_PORT));
    let console = usable_port(patch.get("consolePort")).unwrap_or_else(|| port_of(r, "console_port", RUSTFS_DEFAULT_CONSOLE_PORT));
    if port == console {
        return Err("RustFS needs two different ports: the S3 API port and the console port.".into());
    }
    let mut bucket = str_of(r, "bucket").to_string();
    if let Some(b) = patch.get("bucket").filter(|b| !b.is_null()) {
        bucket = b.as_str().unwrap_or_default().trim().to_string();
        if !valid_bucket_name(&bucket) {
            return Err(format!("\"{bucket}\" is not a valid bucket name (3–63 lowercase letters, digits, dots or hyphens)."));
        }
    }
    r.insert("port".into(), json!(port));
    r.insert("console_port".into(), json!(console));
    r.insert("bucket".into(), json!(bucket));
    ensure_rustfs_credentials(r);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn mercure_keys_ports_and_urls_follow_electron() {
        let mut m = map(json!({ "port": 3700, "publisher_jwt_key": "", "subscriber_jwt_key": "" }));
        assert!(ensure_mercure_keys(&mut m));
        let k = str_of(&m, "publisher_jwt_key").to_string();
        assert_eq!(k.len(), 64);
        assert_eq!(str_of(&m, "subscriber_jwt_key"), k);
        assert!(!ensure_mercure_keys(&mut m));
        let mut one = map(json!({ "publisher_jwt_key": "mine" }));
        ensure_mercure_keys(&mut one);
        assert_eq!(str_of(&one, "subscriber_jwt_key"), "mine");

        let url = |h: &str| format!("https://{h}");
        let s = mercure_settings(&m, &[], &url);
        assert_eq!(s["publicUrl"], "http://127.0.0.1:3700/.well-known/mercure");
        assert_eq!(s["hostname"], "");
        m.insert("binary".into(), json!("/x/mercure"));
        assert_eq!(mercure_settings(&m, &[], &url)["debuggerUrl"], "https://mercure.test/.well-known/mercure/debug/");
        assert_eq!(mercure_settings(&m, &["mercure.test".into()], &url)["hostname"], "");

        assert_eq!(save_mercure(&mut m, &map(json!({ "port": 70000 }))).unwrap_err(), "Mercure port 70000 is not a valid TCP port (1–65535).");
        assert_eq!(save_mercure(&mut m, &map(json!({ "port": 3.5 }))).unwrap_err(), "Mercure port 3.5 is not a valid TCP port (1–65535).");
        save_mercure(&mut m, &map(json!({ "port": 3710, "regenerateSecret": true }))).unwrap();
        assert_eq!(m["port"], 3710);
        assert_ne!(str_of(&m, "publisher_jwt_key"), k);
    }

    #[test]
    fn valkey_typesense_and_rustfs_validate_like_electron() {
        let mut v = Map::new();
        save_valkey(&mut v, &map(json!({ "port": 0 })));
        assert_eq!(valkey_settings(&v), json!({ "host": "127.0.0.1", "port": 6380 }));
        save_valkey(&mut v, &map(json!({ "port": 6390 })));
        assert_eq!(v["port"], 6390);

        let mut t = Map::new();
        assert_eq!(save_typesense(&mut t, &map(json!({ "port": 8107 }))).unwrap_err(), "Typesense needs two different ports: the API port and the peering port.");
        save_typesense(&mut t, &map(json!({ "port": 8200 }))).unwrap();
        let key = str_of(&t, "api_key").to_string();
        assert_eq!(key.len(), 48);
        save_typesense(&mut t, &map(json!({}))).unwrap();
        assert_eq!(str_of(&t, "api_key"), key);
        save_typesense(&mut t, &map(json!({ "regenerateApiKey": true }))).unwrap();
        assert_ne!(str_of(&t, "api_key"), key);
        assert_eq!(typesense_settings(&t)["peeringPort"], 8107);

        let mut r = Map::new();
        assert_eq!(save_rustfs(&mut r, &map(json!({ "consolePort": 9600 }))).unwrap_err(), "RustFS needs two different ports: the S3 API port and the console port.");
        assert_eq!(save_rustfs(&mut r, &map(json!({ "bucket": " Bad_Name " }))).unwrap_err(), "\"Bad_Name\" is not a valid bucket name (3–63 lowercase letters, digits, dots or hyphens).");
        save_rustfs(&mut r, &map(json!({ "bucket": " media " }))).unwrap();
        let s = rustfs_settings(&r);
        assert_eq!(s["bucket"], "media");
        let ak = s["accessKey"].as_str().unwrap();
        assert!(ak.len() == 20 && ak.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()), "{ak}");
        assert_eq!(s["secretKey"].as_str().unwrap().len(), 40);
        assert!(s["env"].as_str().unwrap().ends_with("AWS_BUCKET=media\nAWS_ENDPOINT=http://127.0.0.1:9600\nAWS_USE_PATH_STYLE_ENDPOINT=true"));
        assert_eq!(s["consoleUrl"], "http://127.0.0.1:9601/rustfs/console/");
        assert!(valid_bucket_name("a.b-c") && !valid_bucket_name("ab") && !valid_bucket_name("-ab"));
    }
}
