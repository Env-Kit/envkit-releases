//! The wire format both EnvKit backends check (Electron's shared/share-protocol.ts): the share
//! broker (api.envkit.net) and the analytics backend (stats.envkit.net) take the same
//! User-Agent, the same per-release app gate (`X-EnvKit-Client`), the same per-install
//! signature (`Authorization: EnvKit <id>:<ts>:<hmac>`) and the same registration
//! proof-of-work. One module, so the two clients can't drift (the reason the TS lives in
//! shared/). HMAC-SHA256 and the random bytes come from `ring`, already a dependency.

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The public dev secret (sha256 of "envkit-dev-app-secret") the Electron app bakes in when no release
/// secret is set (`APP_SECRET_IS_DEV`). The production broker refuses it; a release build
/// passes its own through `ENVKIT_APP_SECRET` at compile time.
pub(crate) const DEV_APP_SECRET: &str = "85793799a71e7d47e9dc757765c147ea36543bfc43e1c0dfc81cfb0efc1cf0d0";

/// The per-release app secret: `ENVKIT_APP_SECRET` at build time, else the public dev one.
pub fn app_secret() -> &'static str {
    option_env!("ENVKIT_APP_SECRET").filter(|s| !s.is_empty()).unwrap_or(DEV_APP_SECRET)
}

pub fn app_secret_is_dev() -> bool {
    app_secret() == DEV_APP_SECRET
}

/// The version both backends see (User-Agent and gate). The Rust build is its own product
/// line for now; Electron sends app.getVersion().
pub fn app_version() -> String {
    std::env::var("ENVKIT_APP_VERSION").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Electron's process.platform / process.arch names.
pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

pub fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

pub fn body_hash(body: &str) -> String {
    hex(&Sha256::digest(body.as_bytes()))
}

pub fn hmac_hex(key: &str, message: &str) -> String {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hex(hmac::sign(&k, message.as_bytes()).as_ref())
}

pub fn canonical_request(method: &str, path: &str, timestamp: &str, discriminator: &str, body: &str) -> String {
    [method.to_uppercase(), path.to_string(), timestamp.to_string(), discriminator.to_string(), body_hash(body)].join("\n")
}

pub fn user_agent(version: &str) -> String {
    format!("EnvKit/{version} ({}; {})", node_platform(), node_arch())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    // SystemRandom only fails when the OS has no entropy source; a zero nonce is then still
    // well-formed and the broker's replay cache rejects a repeat.
    let _ = SystemRandom::new().fill(&mut buf);
    hex(&buf)
}

/// A random (v4) UUID, as Node's randomUUID.
pub fn random_uuid() -> String {
    let mut b = [0u8; 16];
    let _ = SystemRandom::new().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex(&b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// Seconds the server's clock is ahead of ours, learnt from a `stale_request` answer's Date
/// (clock.ts). Process-wide, as Electron's module variable.
static CLOCK_OFFSET: AtomicI64 = AtomicI64::new(0);

pub fn now_seconds() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    (now + CLOCK_OFFSET.load(Ordering::Relaxed)).to_string()
}

/// learnClockOffset: adopt the server's clock when it is a minute or more off ours.
pub fn learn_clock_offset(date_header: Option<&str>) -> bool {
    let Some(server) = date_header.and_then(parse_http_date) else { return false };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let next = server - now;
    if (next - CLOCK_OFFSET.load(Ordering::Relaxed)).abs() < 60 {
        return false;
    }
    CLOCK_OFFSET.store(next, Ordering::Relaxed);
    true
}

/// An IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) as unix seconds.
fn parse_http_date(s: &str) -> Option<i64> {
    // "Sun, 06 Nov 1994 08:49:37 GMT"
    let p: Vec<&str> = s.split_whitespace().collect();
    if p.len() != 6 || p[5] != "GMT" {
        return None;
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let month = MONTHS.iter().position(|m| *m == p[2])? as u8 + 1;
    let date = time::Date::from_calendar_date(p[3].parse().ok()?, time::Month::try_from(month).ok()?, p[1].parse().ok()?).ok()?;
    let hms: Vec<u8> = p[4].split(':').map(|x| x.parse().ok()).collect::<Option<Vec<u8>>>()?;
    let t = time::Time::from_hms(*hms.first()?, *hms.get(1)?, *hms.get(2)?).ok()?;
    Some(time::PrimitiveDateTime::new(date, t).assume_utc().unix_timestamp())
}

/// `X-EnvKit-Client: <version>:<ts>:<nonce>:<hmac>` (app-auth.ts).
pub fn app_gate_header(version: &str, method: &str, path: &str, body: &str) -> String {
    let (ts, nonce) = (now_seconds(), random_hex(16));
    let mac = hmac_hex(app_secret(), &canonical_request(method, path, &ts, &nonce, body));
    [version, &ts, &nonce, &mac].join(":")
}

/// `Authorization: EnvKit <installId>:<ts>:<hmac>` (identity.ts signRequest).
pub fn install_auth(install_id: &str, secret: &str, method: &str, path: &str, body: &str) -> String {
    let ts = now_seconds();
    let mac = hmac_hex(secret, &canonical_request(method, path, &ts, install_id, body));
    format!("EnvKit {install_id}:{ts}:{mac}")
}

pub fn has_leading_zero_bits(digest: &[u8], bits: u32) -> bool {
    let full = (bits / 8) as usize;
    if digest.len() < full + usize::from(!bits.is_multiple_of(8)) {
        return false;
    }
    if digest[..full].iter().any(|b| *b != 0) {
        return false;
    }
    let rem = bits % 8;
    rem == 0 || digest[full] & ((0xffu16 << (8 - rem)) as u8) == 0
}

/// solveChallenge: the first counter whose sha256(`challenge:counter`) has `difficulty`
/// leading zero bits.
pub fn solve_challenge(challenge: &str, difficulty: u32) -> String {
    let mut counter: u64 = 0;
    loop {
        let solution = counter.to_string();
        if has_leading_zero_bits(&Sha256::digest(format!("{challenge}:{solution}").as_bytes()), difficulty) {
            return solution;
        }
        counter += 1;
    }
}

/// A stored per-install identity: `share.json` (the broker's) and `analytics.json` (the
/// analytics backend's) keep `{installId, secret, registeredAt}` in Electron's shape.
pub fn read_identity(file: &Path) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let id = v.get("installId")?.as_str().filter(|s| !s.is_empty())?;
    let secret = v.get("secret")?.as_str().filter(|s| !s.is_empty())?;
    Some((id.to_string(), secret.to_string()))
}

/// writeIdentity: tmp + fsync + rename, owner-only. Keys the file already has (analytics.json's
/// seenAnnouncements…) are kept.
pub fn write_identity(file: &Path, install_id: &str, secret: &str) -> Result<(), String> {
    // The install's secret: the user's file only (0600; on Windows its own access list).
    crate::base::json_store::update(file, Some(0o600), |v| {
        v.insert("installId".into(), json!(install_id));
        v.insert("secret".into(), json!(secret));
        v.insert("registeredAt".into(), json!(iso_now()));
    })
    .map(drop)
    .map_err(|e| format!("{}: {e}", file.display()))
}

pub fn iso_now() -> String {
    crate::services::installer::iso_now()
}

/// One POST (or GET) to a backend: `(status, json body, Date header)`; status 0 = no answer.
pub struct Reply {
    pub status: u16,
    pub json: Value,
    pub date: Option<String>,
}

/// The part of a request path the signatures cover: everything before `?`.
pub fn signed_path(path: &str) -> &str {
    path.split_once('?').map_or(path, |(p, _)| p)
}

/// The request both clients send: JSON body, Accept, the User-Agent and the app gate, plus the
/// install signature when `identity` is given.
pub fn send(base: &str, method: &str, path: &str, payload: &Value, identity: Option<(&str, &str)>, timeout_s: u64) -> Reply {
    send_with(&agent(base, timeout_s), base, method, path, payload, identity)
}

/// The HTTP agent [`send`] makes for one request. Kept across requests, it reuses its connection.
pub fn agent(base: &str, timeout_s: u64) -> ureq::Agent {
    crate::base::http_client::builder(base).timeout(std::time::Duration::from_secs(timeout_s)).build()
}

/// [`send`] through a given agent.
pub fn send_with(agent: &ureq::Agent, base: &str, method: &str, path: &str, payload: &Value, identity: Option<(&str, &str)>) -> Reply {
    let version = app_version();
    let body = if method == "GET" { String::new() } else { payload.to_string() };
    // Both servers sign the path without its query string (Hono's `c.req.path`).
    let signed = signed_path(path);
    let mut req = agent
        .request(method, &format!("{base}{path}"))
        .set("Accept", "application/json")
        .set("User-Agent", &user_agent(&version))
        .set("X-EnvKit-Client", &app_gate_header(&version, method, signed, &body));
    if let Some((id, secret)) = identity {
        req = req.set("Authorization", &install_auth(id, secret, method, signed, &body));
    }
    let res = if method == "GET" { req.call() } else { req.set("Content-Type", "application/json").send_string(&body) };
    let read = |r: ureq::Response| {
        let status = r.status();
        let date = r.header("date").map(str::to_string);
        let text = r.into_string().unwrap_or_default();
        Reply { status, json: serde_json::from_str(&text).unwrap_or(Value::Null), date }
    };
    match res {
        Ok(r) => read(r),
        Err(ureq::Error::Status(_, r)) => read(r),
        Err(_) => Reply { status: 0, json: Value::Null, date: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_path_drops_the_query() {
        assert_eq!(signed_path("/v1/polls/suggestions?statuses=done"), "/v1/polls/suggestions");
        assert_eq!(signed_path("/v1/polls"), "/v1/polls");
        assert_eq!(signed_path("/v1/x?"), "/v1/x");
    }

    #[test]
    fn hmac_matches_rfc4231_case_2() {
        assert_eq!(hmac_hex("Jefe", "what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn canonical_request_and_gate_shape() {
        let c = canonical_request("post", "/v1/x", "100", "nonce", "");
        assert_eq!(c, format!("POST\n/v1/x\n100\nnonce\n{}", body_hash("")));
        assert_eq!(body_hash(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        let g = app_gate_header("1.2.3", "POST", "/v1/x", "{}");
        let parts: Vec<&str> = g.split(':').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "1.2.3");
        assert!(parts[1].chars().all(|c| c.is_ascii_digit()));
        assert_eq!(parts[2].len(), 32);
        assert_eq!(parts[3], hmac_hex(app_secret(), &canonical_request("POST", "/v1/x", parts[1], parts[2], "{}")));
        let a = install_auth("abc", "s3cret", "POST", "/v1/y", "b");
        let re = regex::Regex::new(r"^EnvKit abc:(\d+):([0-9a-f]{64})$").unwrap();
        let m = re.captures(&a).unwrap();
        assert_eq!(&m[2], hmac_hex("s3cret", &canonical_request("POST", "/v1/y", &m[1], "abc", "b")));
    }

    #[test]
    fn user_agent_matches_the_brokers_pattern() {
        let re = regex::Regex::new(r"^EnvKit/(\S+) \(([a-z0-9]+); ([a-z0-9]+)\)$").unwrap();
        assert!(re.is_match(&user_agent("0.1.0-m3")));
    }

    #[test]
    fn proof_of_work() {
        assert!(has_leading_zero_bits(&[0, 0x0f], 12));
        assert!(!has_leading_zero_bits(&[0, 0x1f], 12));
        let s = solve_challenge("abc", 10);
        assert!(has_leading_zero_bits(&Sha256::digest(format!("abc:{s}").as_bytes()), 10));
    }

    #[test]
    fn uuid_shape_and_dates() {
        let u = random_uuid();
        assert!(regex::Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$").unwrap().is_match(&u));
        assert_eq!(parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784111777));
    }

    #[test]
    fn identity_round_trip_keeps_other_keys() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("analytics.json");
        std::fs::write(&f, r#"{"seenAnnouncements":["a"]}"#).unwrap();
        write_identity(&f, "id1", "sec").unwrap();
        assert_eq!(read_identity(&f), Some(("id1".into(), "sec".into())));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(v["seenAnnouncements"], json!(["a"]));
    }
}
