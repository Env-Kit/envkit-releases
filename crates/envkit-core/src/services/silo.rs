//! SILO (github.com/pgsty/silo), the maintained MinIO fork, next to MinIO (Electron's
//! engine/silo.ts + minio-policy.ts). The rule: an existing MinIO user sees no change.
//!   - SILO is its own service; `[services.silo]` exists only once SILO was installed, never
//!     added by defaults or a load/save of config.toml;
//!   - a FRESH machine (MinIO section at its defaults, no manifest record, no services/minio
//!     folder) gives SILO MinIO's ports 9500/9501, anything else 9510/9511 and its own data;
//!   - "Switch to SILO" (user-clicked only) moves SILO onto MinIO's port, console port, data dir
//!     and public buckets and disables MinIO; "Switch back" reverses it. Both compare the S3
//!     bucket list before/after and roll back on any failure. MinIO's binary and data stay.
//!
//! Sections are handled as the JSON of their TOML tables, so keys this build doesn't model
//! survive untouched.

use std::future::Future;
use std::time::Duration;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub const FRESH_PORT: u16 = 9500;
pub const FRESH_CONSOLE_PORT: u16 = 9501;
pub const STANDALONE_PORT: u16 = 9510;
pub const STANDALONE_CONSOLE_PORT: u16 = 9511;
/// The SILO build the mirror holds (Electron's SILO_STATIC_VERSIONS[0]).
pub const OFFERED_VERSION: &str = "20261018000000.0.0";
pub const MIN_MACOS: &str = "13";
/// Darwin 22 = macOS 13.
const MIN_DARWIN_KERNEL: u32 = 22;
/// Stock MinIO root credentials: EnvKit never sets MINIO_ROOT_USER/PASSWORD.
pub const ROOT_USER: &str = "minioadmin";
pub const ROOT_PASSWORD: &str = "minioadmin";
pub const REGION: &str = "us-east-1";

/// The MinIO section a config has when MinIO was never touched (Electron's defaults).
pub fn pristine_minio() -> Map<String, Value> {
    match json!({ "enabled": true, "binary": "", "port": 9500, "console_port": 9501, "data_dir": "" }) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// True only for a machine that has never had MinIO: its section exactly the default (same
/// keys, same values), no manifest record, no version folder.
pub fn is_fresh_s3_install(minio: &Map<String, Value>, minio_recorded: bool, minio_dirs_on_disk: usize) -> bool {
    if minio_recorded || minio_dirs_on_disk > 0 {
        return false;
    }
    let present: Map<String, Value> = minio.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    present == pristine_minio()
}

/// A brand-new SILO section, created the first time SILO's install is synced.
pub fn new_silo_section(fresh: bool, data_dir: &str) -> Map<String, Value> {
    let (port, console) = if fresh { (FRESH_PORT, FRESH_CONSOLE_PORT) } else { (STANDALONE_PORT, STANDALONE_CONSOLE_PORT) };
    match json!({ "enabled": true, "binary": "", "port": port, "console_port": console, "data_dir": data_dir }) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn port_of(m: &Map<String, Value>, k: &str, d: u16) -> u16 {
    m.get(k).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(d)
}

pub fn minio_ports(minio: &Map<String, Value>) -> (u16, u16) {
    (port_of(minio, "port", 9500), port_of(minio, "console_port", 9501))
}

pub fn silo_ports(silo: &Map<String, Value>) -> (u16, u16) {
    (port_of(silo, "port", STANDALONE_PORT), port_of(silo, "console_port", STANDALONE_CONSOLE_PORT))
}

pub fn replaces_minio(silo: Option<&Map<String, Value>>) -> bool {
    silo.and_then(|s| s.get("replaces_minio")).and_then(Value::as_bool) == Some(true)
}

/// MinIO's CLI on loopback (SILO's is the same): `server <data> --address … --console-address …`.
pub fn server_args(data_dir: &str, port: u16, console: u16) -> Vec<String> {
    let dir = std::path::absolute(data_dir).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| data_dir.to_string());
    vec!["server".into(), dir, "--address".into(), format!("127.0.0.1:{port}"), "--console-address".into(), format!("127.0.0.1:{console}")]
}

/// Starting `name` would put two S3 servers on one port, or start MinIO while SILO has taken its
/// place: the reason, or None when the start is fine.
pub fn start_conflict(name: &str, minio: &Map<String, Value>, silo: Option<&Map<String, Value>>, is_running: impl Fn(&str) -> bool) -> Option<String> {
    let silo = silo?;
    let (mp, mc) = minio_ports(minio);
    let (sp, sc) = silo_ports(silo);
    let overlap = sp == mp || sp == mc || sc == mp || sc == mc;
    if name == "minio" {
        if replaces_minio(Some(silo)) {
            return Some("MinIO is switched to SILO (SILO runs on its ports and data). Use \"Switch back to MinIO\" on the SILO page first.".into());
        }
        if overlap && is_running("silo") {
            return Some(format!("SILO is running on port {sp}/{sc}, which MinIO also uses. Stop SILO first."));
        }
    }
    if name == "silo" && overlap && is_running("minio") {
        return Some(format!("MinIO is running on port {mp}/{mc}, which SILO also uses. Stop MinIO first, or use \"Switch to SILO\" on MinIO's page."));
    }
    None
}

/// True when this macOS can run SILO (`release` is the Darwin kernel version, `uname -r`).
pub fn supported_on_darwin(release: &str) -> bool {
    release.split('.').next().and_then(|m| m.parse::<u32>().ok()).is_some_and(|m| m >= MIN_DARWIN_KERNEL)
}

// ---- bucket names and the download policy (minio-policy.ts) ----

fn valid_bucket(name: &str) -> bool {
    let b = name.as_bytes();
    (3..=63).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'.' || *c == b'-')
        && b.first().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.last().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Trim, drop empties and anything outside S3's bucket-name charset, dedupe (in order).
pub fn normalize_public_buckets<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in names.into_iter().map(str::trim) {
        if valid_bucket(n) && !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out
}

pub fn public_buckets_of(section: &Map<String, Value>) -> Vec<String> {
    normalize_public_buckets(section.get("public_buckets").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str))
}

/// The policy `mc anonymous set download` writes.
pub fn download_policy_document(bucket: &str) -> String {
    let st = |action: &str, res: String| json!({ "Effect": "Allow", "Principal": { "AWS": ["*"] }, "Action": [action], "Resource": [res] });
    json!({ "Version": "2012-10-17", "Statement": [st("s3:GetBucketLocation", format!("arn:aws:s3:::{bucket}")), st("s3:ListBucket", format!("arn:aws:s3:::{bucket}")), st("s3:GetObject", format!("arn:aws:s3:::{bucket}/*"))] }).to_string()
}

pub fn classify_policy_response(status: u16, body: &str) -> &'static str {
    if (200..300).contains(&status) {
        "applied"
    } else if status == 404 || body.to_ascii_lowercase().contains("nosuchbucket") {
        "skipped-missing-bucket"
    } else {
        "failed"
    }
}

// ---- S3 over SigV4 with the root credentials ----

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key), data.as_bytes()).as_ref().to_vec()
}

/// SigV4 headers for a request to `host` (`127.0.0.1:<port>`) at `amz_date` (`YYYYMMDDTHHMMSSZ`).
pub fn sign(method: &str, host: &str, path: &str, query: &str, payload: &str, amz_date: &str) -> Vec<(String, String)> {
    sign_as(ROOT_USER, ROOT_PASSWORD, method, host, path, query, payload, amz_date)
}

/// `sign` with another server's root credentials (RustFS keeps its own in config.toml).
#[allow(clippy::too_many_arguments)]
pub fn sign_as(user: &str, password: &str, method: &str, host: &str, path: &str, query: &str, payload: &str, amz_date: &str) -> Vec<(String, String)> {
    let payload_hash = sha256_hex(payload.as_bytes());
    let signed = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!("{method}\n{path}\n{query}\nhost:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n\n{signed}\n{payload_hash}");
    let date = amz_date.get(..8).unwrap_or_default();
    let scope = format!("{date}/{REGION}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha256_hex(canonical.as_bytes()));
    let k = hmac(&hmac(&hmac(&hmac(format!("AWS4{password}").as_bytes(), date), REGION), "s3"), "aws4_request");
    let auth = format!("AWS4-HMAC-SHA256 Credential={user}/{scope}, SignedHeaders={signed}, Signature={}", hex(&hmac(&k, &to_sign)));
    let mut h = vec![("x-amz-date".to_string(), amz_date.to_string()), ("x-amz-content-sha256".to_string(), payload_hash), ("Authorization".to_string(), auth)];
    if !payload.is_empty() {
        h.push(("Content-Type".into(), "application/json".into()));
    }
    h
}

fn amz_now() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!("{:04}{:02}{:02}T{:02}{:02}{:02}Z", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second())
}

fn url_path(bucket: &str) -> String {
    let enc: String = bucket.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("/{enc}")
}

/// One signed request to `127.0.0.1:<port>`: (status, body). Err only when nothing answered.
pub fn s3_request(port: u16, method: &str, bucket: &str, query: &str, payload: &str) -> Result<(u16, String), String> {
    s3_request_as((ROOT_USER, ROOT_PASSWORD), port, method, bucket, query, payload)
}

/// `s3_request` signed with `(access key, secret key)`.
pub fn s3_request_as(creds: (&str, &str), port: u16, method: &str, bucket: &str, query: &str, payload: &str) -> Result<(u16, String), String> {
    let host = format!("127.0.0.1:{port}");
    let path = url_path(bucket);
    let url = if query.is_empty() { format!("http://{host}{path}") } else { format!("http://{host}{path}?{query}") };
    let mut req = ureq::request(method, &url).timeout(Duration::from_secs(10));
    for (k, v) in sign_as(creds.0, creds.1, method, &host, &path, query, payload, &amz_now()) {
        req = req.set(&k, &v);
    }
    let res = if payload.is_empty() { req.call() } else { req.send_string(payload) };
    match res {
        Ok(r) => Ok((r.status(), r.into_string().unwrap_or_default())),
        Err(ureq::Error::Status(code, r)) => Ok((code, r.into_string().unwrap_or_default())),
        Err(e) => Err(e.to_string()),
    }
}

/// Bucket names from a ListAllMyBuckets XML body, sorted.
pub fn parse_list_buckets_xml(xml: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(start) = rest.find("<Bucket>") {
        let after = &rest[start + 8..];
        let Some(end) = after.find("</Bucket>") else { break };
        let b = &after[..end];
        if let (Some(s), Some(e)) = (b.find("<Name>"), b.find("</Name>")) {
            if e > s + 6 {
                out.push(b[s + 6..e].to_string());
            }
        }
        rest = &after[end..];
    }
    out.sort();
    out
}

/// Every bucket on `127.0.0.1:<port>` (GET /), retried while the server boots; a 4xx stops.
pub fn list_buckets(port: u16, attempts: usize, delay: Duration) -> Result<Vec<String>, String> {
    let mut last = String::new();
    for i in 0..attempts {
        match s3_request(port, "GET", "", "", "") {
            Ok((s, body)) if (200..300).contains(&s) => return Ok(parse_list_buckets_xml(&body)),
            Ok((s, body)) => {
                last = if body.is_empty() { format!("HTTP {s}") } else { format!("HTTP {s}: {}", body.chars().take(300).collect::<String>()) };
                if (400..500).contains(&s) {
                    break;
                }
            }
            Err(e) => last = e,
        }
        if i + 1 < attempts {
            std::thread::sleep(delay);
        }
    }
    Err(format!("could not list buckets on 127.0.0.1:{port}: {last}"))
}

/// Sets (PUT) or clears (DELETE) a bucket's anonymous download policy: {bucket, outcome, error?}.
pub fn apply_bucket_policy(port: u16, bucket: &str, public: bool) -> Value {
    let (method, payload) = if public { ("PUT", download_policy_document(bucket)) } else { ("DELETE", String::new()) };
    let mut res = Err(String::new());
    for i in 0..5 {
        res = s3_request(port, method, bucket, "policy=", &payload);
        if res.is_ok() {
            break;
        }
        if i < 4 {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    match res {
        Ok((s, body)) => match classify_policy_response(s, &body) {
            "failed" => json!({ "bucket": bucket, "outcome": "failed", "error": if body.is_empty() { format!("HTTP {s}") } else { format!("HTTP {s}: {}", body.chars().take(300).collect::<String>()) } }),
            o => json!({ "bucket": bucket, "outcome": o }),
        },
        Err(e) => json!({ "bucket": bucket, "outcome": "failed", "error": e }),
    }
}

/// {ok, missing (before but not after), extra}.
pub fn compare_bucket_lists(before: &[String], after: &[String]) -> (bool, Vec<String>, Vec<String>) {
    let mut missing: Vec<String> = before.iter().filter(|b| !after.contains(b)).cloned().collect();
    let mut extra: Vec<String> = after.iter().filter(|a| !before.contains(a)).cloned().collect();
    missing.sort();
    missing.dedup();
    extra.sort();
    extra.dedup();
    (missing.is_empty(), missing, extra)
}

// ---- config flips used by commit/revert ----

/// SILO takes MinIO's endpoint: same ports, data dir and public buckets; MinIO disabled.
pub fn apply_silo_replaces_minio(minio: &mut Map<String, Value>, silo: &mut Map<String, Value>) {
    if !replaces_minio(Some(silo)) {
        let (p, c) = silo_ports(silo);
        silo.insert("standalone".into(), json!({ "port": p, "console_port": c, "data_dir": silo.get("data_dir").cloned().unwrap_or(json!("")) }));
    }
    let (mp, mc) = minio_ports(minio);
    silo.insert("port".into(), json!(mp));
    silo.insert("console_port".into(), json!(mc));
    silo.insert("data_dir".into(), minio.get("data_dir").cloned().unwrap_or(json!("")));
    silo.insert("public_buckets".into(), json!(public_buckets_of(minio)));
    silo.insert("replaces_minio".into(), json!(true));
    silo.insert("enabled".into(), json!(true));
    minio.insert("enabled".into(), json!(false));
}

/// MinIO owns its endpoint again; SILO goes back to its own ports/data and is disabled.
pub fn apply_minio_restored(minio: &mut Map<String, Value>, silo: Option<&mut Map<String, Value>>) {
    minio.insert("enabled".into(), json!(true));
    let Some(silo) = silo else { return };
    if replaces_minio(Some(silo)) {
        // A public-bucket list edited while SILO stood in goes back to MinIO.
        if silo.get("public_buckets").is_some() {
            minio.insert("public_buckets".into(), json!(public_buckets_of(silo)));
        }
        match silo.get("standalone").and_then(Value::as_object).cloned() {
            Some(own) => {
                let (p, c) = silo_ports(&own);
                silo.insert("port".into(), json!(p));
                silo.insert("console_port".into(), json!(c));
                silo.insert("data_dir".into(), own.get("data_dir").cloned().unwrap_or(json!("")));
            }
            None => {
                silo.insert("port".into(), json!(STANDALONE_PORT));
                silo.insert("console_port".into(), json!(STANDALONE_CONSOLE_PORT));
            }
        }
        silo.insert("public_buckets".into(), json!([]));
    }
    silo.remove("standalone");
    silo.insert("replaces_minio".into(), json!(false));
    silo.insert("enabled".into(), json!(false));
}

// ---- the switch / rollback state machine ----

pub trait S3SwitchDeps: Send + Sync {
    fn is_running(&self, svc: &str) -> bool;
    fn start(&self, svc: &str) -> impl Future<Output = Result<(), String>> + Send;
    fn stop(&self, svc: &str) -> impl Future<Output = Result<(), String>> + Send;
    /// S3 port `svc` listens on under the CURRENT config.
    fn port_of(&self, svc: &str) -> u16;
    fn list_buckets(&self, port: u16) -> impl Future<Output = Result<Vec<String>, String>> + Send;
    /// Install SILO when it isn't (only used towards SILO).
    fn ensure_silo_installed(&self) -> impl Future<Output = Result<(), String>> + Send;
    /// Persist the config flip so `to` owns the endpoint.
    fn commit(&self, to: &str) -> Result<(), String>;
    /// Undo commit(): `from` owns the endpoint again.
    fn revert(&self, from: &str) -> Result<(), String>;
    fn log(&self, _msg: &str) {}
}

/// Electron's S3SwitchResult.
pub fn switch_result(ok: bool, from: &str, to: &str, before: &[String], after: Option<&[String]>, steps: &[&str]) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("ok".into(), json!(ok));
    m.insert("from".into(), json!(from));
    m.insert("to".into(), json!(to));
    m.insert("before".into(), json!(before));
    if let Some(a) = after {
        m.insert("after".into(), json!(a));
    }
    m.insert("steps".into(), json!(steps));
    m
}

/// Move the S3 endpoint from `from` to `to`: capture (start `from` if needed, list its
/// buckets) → install (SILO only) → stop `from` → commit → start `to` → list + compare. Any
/// failure after `from` was stopped rolls back (stop `to`, revert, start `from`); one before
/// that leaves everything as it was (re-stopping `from` only if it was started to capture).
pub async fn switch_s3_server(from: &str, to: &str, deps: &impl S3SwitchDeps) -> Value {
    let mut steps: Vec<&str> = vec![];
    let fail = |steps: &[&str], at: &str, e: &str, before: &[String], after: Option<&[String]>, rb: Option<Option<String>>| {
        let mut m = switch_result(false, from, to, before, after, steps);
        m.insert("failedAt".into(), json!(at));
        m.insert("error".into(), json!(e));
        if let Some(rb) = rb {
            m.insert("rolledBack".into(), json!(rb.is_none()));
            if let Some(e) = rb {
                m.insert("rollbackError".into(), json!(e));
            }
        }
        Value::Object(m)
    };

    steps.push("capture");
    let was_running = deps.is_running(from);
    let captured = async {
        if !was_running {
            deps.start(from).await?;
        }
        deps.list_buckets(deps.port_of(from)).await
    }
    .await;
    let before = match captured {
        Ok(b) => b,
        Err(e) => {
            if !was_running {
                let _ = deps.stop(from).await;
            }
            return fail(&steps, "capture", &e, &[], None, None);
        }
    };
    deps.log(&format!("switch {from}→{to}: {from} serves {} bucket(s): {}", before.len(), if before.is_empty() { "(none)".to_string() } else { before.join(", ") }));

    if to == "silo" {
        steps.push("install");
        if let Err(e) = deps.ensure_silo_installed().await {
            if !was_running {
                let _ = deps.stop(from).await;
            }
            return fail(&steps, "install", &e, &before, None, None);
        }
    }

    steps.push("stop-source");
    if let Err(e) = deps.stop(from).await {
        return fail(&steps, "stop-source", &e, &before, None, None);
    }

    async fn rollback(deps: &impl S3SwitchDeps, from: &str, to: &str) -> Option<String> {
        let _ = deps.stop(to).await;
        if let Err(e) = deps.revert(from) {
            return Some(e);
        }
        deps.start(from).await.err()
    }

    steps.push("commit");
    if let Err(e) = deps.commit(to) {
        steps.push("rollback");
        let rb = rollback(deps, from, to).await;
        return fail(&steps, "commit", &e, &before, None, Some(rb));
    }
    steps.push("start-target");
    if let Err(e) = deps.start(to).await {
        steps.push("rollback");
        deps.log(&format!("switch {from}→{to} failed at start-target: {e} — rolling back"));
        let rb = rollback(deps, from, to).await;
        return fail(&steps, "start-target", &e, &before, None, Some(rb));
    }
    steps.push("verify");
    let after = match deps.list_buckets(deps.port_of(to)).await {
        Ok(a) => a,
        Err(e) => {
            steps.push("rollback");
            let rb = rollback(deps, from, to).await;
            return fail(&steps, "verify", &e, &before, None, Some(rb));
        }
    };
    let (ok, missing, _) = compare_bucket_lists(&before, &after);
    if !ok {
        steps.push("rollback");
        let e = format!("{to} does not show bucket(s) {} that {from} had", missing.join(", "));
        let rb = rollback(deps, from, to).await;
        return fail(&steps, "verify", &e, &before, Some(&after), Some(rb));
    }
    steps.push("done");
    deps.log(&format!("switch {from}→{to}: verified {} bucket(s)", after.len()));
    Value::Object(switch_result(true, from, to, &before, Some(&after), &steps))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::sync::Mutex;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn fresh_only_for_an_untouched_minio_section() {
        assert!(is_fresh_s3_install(&pristine_minio(), false, 0));
        assert!(!is_fresh_s3_install(&pristine_minio(), true, 0));
        assert!(!is_fresh_s3_install(&pristine_minio(), false, 1));
        for (k, v) in [("binary", json!("/x/minio")), ("data_dir", json!("/x/data")), ("installed_version", json!("latest")), ("port", json!(9700)), ("console_port", json!(9701)), ("enabled", json!(false)), ("public_buckets", json!([]))] {
            let mut m = pristine_minio();
            m.insert(k.into(), v);
            assert!(!is_fresh_s3_install(&m, false, 0), "{k}");
        }
        assert_eq!(silo_ports(&new_silo_section(true, "/d")), (9500, 9501));
        assert_eq!(silo_ports(&new_silo_section(false, "/d")), (9510, 9511));
    }

    #[test]
    fn start_conflicts_like_electron() {
        let minio = obj(json!({ "port": 9500, "console_port": 9501 }));
        assert_eq!(start_conflict("minio", &minio, None, |_| true), None, "inert without a SILO section");
        let replaced = obj(json!({ "port": 9500, "console_port": 9501, "replaces_minio": true }));
        assert!(start_conflict("minio", &minio, Some(&replaced), |_| false).unwrap().starts_with("MinIO is switched to SILO"));
        let same = obj(json!({ "port": 9501, "console_port": 9600 }));
        assert_eq!(start_conflict("minio", &minio, Some(&same), |s| s == "silo").unwrap(), "SILO is running on port 9501/9600, which MinIO also uses. Stop SILO first.");
        assert!(start_conflict("silo", &minio, Some(&same), |s| s == "minio").unwrap().starts_with("MinIO is running on port 9500/9501"));
        let apart = obj(json!({ "port": 9510, "console_port": 9511 }));
        assert_eq!(start_conflict("silo", &minio, Some(&apart), |_| true), None);
        assert!(supported_on_darwin("22.1.0") && !supported_on_darwin("21.6.0") && !supported_on_darwin("x"));
    }

    #[test]
    fn buckets_xml_policy_and_signing() {
        let xml = "<ListAllMyBucketsResult><Buckets><Bucket><Name>zeta</Name><CreationDate>x</CreationDate></Bucket><Bucket><Name>avatars</Name></Bucket></Buckets></ListAllMyBucketsResult>";
        assert_eq!(parse_list_buckets_xml(xml), ["avatars", "zeta"]);
        assert_eq!(compare_bucket_lists(&["a".into(), "b".into()], &["a".into()]), (false, vec!["b".into()], vec![]));
        assert_eq!(compare_bucket_lists(&["a".into()], &["a".into(), "c".into()]), (true, vec![], vec!["c".into()]));
        assert_eq!(normalize_public_buckets([" avatars ", "", "Bad", "a", "avatars", "x..y-z"]), ["avatars", "x..y-z"]);
        assert_eq!(classify_policy_response(204, ""), "applied");
        assert_eq!(classify_policy_response(404, ""), "skipped-missing-bucket");
        assert_eq!(classify_policy_response(400, "<Code>NoSuchBucket</Code>"), "skipped-missing-bucket");
        assert_eq!(classify_policy_response(403, "denied"), "failed");
        let p: Value = serde_json::from_str(&download_policy_document("avatars")).unwrap();
        assert_eq!(p["Statement"][2]["Resource"], json!(["arn:aws:s3:::avatars/*"]));
        // AWS's documented SigV4 derivation, with the stock credentials: stable for a fixed time.
        let h = sign("GET", "127.0.0.1:9500", "/", "", "", "20261018T000000Z");
        assert_eq!(h[1].1, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert!(h[2].1.starts_with("AWS4-HMAC-SHA256 Credential=minioadmin/20261018/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="), "{}", h[2].1);
        assert_eq!(h[2].1.len(), "AWS4-HMAC-SHA256 Credential=minioadmin/20261018/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature=".len() + 64);
        assert_eq!(url_path("my.bucket"), "/my.bucket");
    }

    #[test]
    fn switch_to_silo_and_back_restores_both_sides() {
        let mut minio = obj(json!({ "enabled": true, "binary": "/m/minio", "port": 9500, "console_port": 9555, "data_dir": "/m/data", "installed_version": "latest", "public_buckets": ["avatars"] }));
        let original_minio = minio.clone();
        let mut silo = new_silo_section(false, "/s/data");
        silo.insert("binary".into(), json!("/s/silo"));
        let original_silo = silo.clone();
        apply_silo_replaces_minio(&mut minio, &mut silo);
        assert_eq!((silo["port"].clone(), silo["console_port"].clone(), silo["data_dir"].clone()), (json!(9500), json!(9555), json!("/m/data")));
        assert_eq!((silo["public_buckets"].clone(), silo["replaces_minio"].clone(), minio["enabled"].clone()), (json!(["avatars"]), json!(true), json!(false)));
        assert_eq!(silo["standalone"], json!({ "port": 9510, "console_port": 9511, "data_dir": "/s/data" }));
        assert_eq!((minio["binary"].clone(), minio["data_dir"].clone()), (json!("/m/minio"), json!("/m/data")), "MinIO disabled, not cleared");
        silo.insert("public_buckets".into(), json!(["avatars", "docs"]));
        apply_minio_restored(&mut minio, Some(&mut silo));
        assert_eq!(minio["public_buckets"], json!(["avatars", "docs"]), "edits carried back");
        minio.insert("public_buckets".into(), json!(["avatars"]));
        assert_eq!(minio, original_minio);
        let mut expect = original_silo;
        expect.insert("enabled".into(), json!(false));
        expect.insert("public_buckets".into(), json!([]));
        expect.insert("replaces_minio".into(), json!(false));
        assert_eq!(silo, expect);
    }

    /// The in-memory world of Electron's silo.test.ts.
    #[derive(Default)]
    struct World {
        running: Mutex<Vec<String>>,
        owner: Mutex<String>,
        reverted: Mutex<bool>,
        calls: Mutex<Vec<String>>,
        minio_buckets: Vec<String>,
        silo_buckets: Vec<String>,
        fail_start: Option<&'static str>,
        fail_install: bool,
        fail_list: Option<&'static str>,
        fail_rollback_start: bool,
    }

    impl World {
        fn new() -> Self {
            let w = Self { minio_buckets: vec!["a".into(), "b".into()], silo_buckets: vec!["a".into(), "b".into()], ..Default::default() };
            *w.owner.lock().unwrap() = "minio".into();
            w.running.lock().unwrap().push("minio".into());
            w
        }
        fn call(&self, s: String) {
            self.calls.lock().unwrap().push(s);
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl S3SwitchDeps for World {
        fn is_running(&self, svc: &str) -> bool {
            self.running.lock().unwrap().iter().any(|s| s == svc)
        }
        async fn start(&self, svc: &str) -> Result<(), String> {
            self.call(format!("start {svc}"));
            let reverted = *self.reverted.lock().unwrap();
            if self.fail_start == Some(svc) && !reverted {
                return Err(format!("{svc} exited"));
            }
            if self.fail_rollback_start && reverted {
                return Err(format!("{svc} refused to start"));
            }
            self.running.lock().unwrap().push(svc.into());
            Ok(())
        }
        async fn stop(&self, svc: &str) -> Result<(), String> {
            self.call(format!("stop {svc}"));
            self.running.lock().unwrap().retain(|s| s != svc);
            Ok(())
        }
        fn port_of(&self, svc: &str) -> u16 {
            if *self.owner.lock().unwrap() == svc {
                9500
            } else {
                9510
            }
        }
        async fn list_buckets(&self, port: u16) -> Result<Vec<String>, String> {
            let owner = self.owner.lock().unwrap().clone();
            let who = if port == 9500 { owner } else if owner == "minio" { "silo".into() } else { "minio".into() };
            self.call(format!("list {who}"));
            if self.fail_list == Some(who.as_str()) && !*self.reverted.lock().unwrap() {
                return Err("HTTP 503".into());
            }
            Ok(if who == "minio" { self.minio_buckets.clone() } else { self.silo_buckets.clone() })
        }
        async fn ensure_silo_installed(&self) -> Result<(), String> {
            self.call("install".into());
            if self.fail_install {
                return Err("download failed".into());
            }
            Ok(())
        }
        fn commit(&self, to: &str) -> Result<(), String> {
            self.call(format!("commit {to}"));
            *self.owner.lock().unwrap() = to.into();
            Ok(())
        }
        fn revert(&self, from: &str) -> Result<(), String> {
            self.call(format!("revert {from}"));
            *self.owner.lock().unwrap() = from.into();
            *self.reverted.lock().unwrap() = true;
            Ok(())
        }
    }

    fn run(from: &str, to: &str, w: &World) -> Value {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(switch_s3_server(from, to, w))
    }

    #[test]
    fn switch_happy_path_and_capture_of_a_stopped_source() {
        let w = World::new();
        let r = run("minio", "silo", &w);
        assert_eq!((r["ok"].clone(), r["before"].clone(), r["after"].clone()), (json!(true), json!(["a", "b"]), json!(["a", "b"])));
        assert_eq!(r["steps"], json!(["capture", "install", "stop-source", "commit", "start-target", "verify", "done"]));
        assert_eq!(w.calls(), ["list minio", "install", "stop minio", "commit silo", "start silo", "list silo"]);
        let w = World::new();
        w.running.lock().unwrap().clear();
        assert_eq!(run("minio", "silo", &w)["ok"], true);
        assert_eq!(w.calls()[..2], ["start minio".to_string(), "list minio".into()]);
    }

    #[test]
    fn failures_before_the_stop_change_nothing() {
        let mut w = World::new();
        w.running.lock().unwrap().clear();
        w.fail_list = Some("minio");
        let r = run("minio", "silo", &w);
        assert_eq!((r["ok"].clone(), r["failedAt"].clone()), (json!(false), json!("capture")));
        assert_eq!(w.calls(), ["start minio", "list minio", "stop minio"], "a source started only to capture is stopped again");
        let mut w = World::new();
        w.fail_install = true;
        let r = run("minio", "silo", &w);
        assert_eq!((r["failedAt"].clone(), r["error"].clone()), (json!("install"), json!("download failed")));
        assert!(w.is_running("minio") && *w.owner.lock().unwrap() == "minio");
        assert!(r.get("rolledBack").is_none());
    }

    #[test]
    fn failures_after_the_stop_roll_back() {
        let mut w = World::new();
        w.fail_start = Some("silo");
        let r = run("minio", "silo", &w);
        assert_eq!((r["failedAt"].clone(), r["rolledBack"].clone()), (json!("start-target"), json!(true)));
        assert_eq!(w.calls()[4..], ["start silo".to_string(), "stop silo".into(), "revert minio".into(), "start minio".into()]);
        assert!(w.is_running("minio") && *w.owner.lock().unwrap() == "minio");

        let mut w = World::new();
        w.silo_buckets = vec!["a".into()];
        let r = run("minio", "silo", &w);
        assert_eq!((r["failedAt"].clone(), r["error"].clone(), r["after"].clone()), (json!("verify"), json!("silo does not show bucket(s) b that minio had"), json!(["a"])));
        assert_eq!(r["steps"].as_array().unwrap().last().unwrap(), "rollback");

        let mut w = World::new();
        w.fail_list = Some("silo");
        assert_eq!(run("minio", "silo", &w)["rolledBack"], true);

        let mut w = World::new();
        w.fail_start = Some("silo");
        w.fail_rollback_start = true;
        let r = run("minio", "silo", &w);
        assert_eq!((r["rolledBack"].clone(), r["rollbackError"].clone()), (json!(false), json!("minio refused to start")));
    }

    #[test]
    fn switching_back_needs_no_install() {
        let w = World::new();
        w.commit("silo").unwrap();
        w.calls.lock().unwrap().clear();
        *w.running.lock().unwrap() = vec!["silo".into()];
        let r = run("silo", "minio", &w);
        assert_eq!(r["ok"], true);
        assert_eq!(r["steps"], json!(["capture", "stop-source", "commit", "start-target", "verify", "done"]));
        assert!(!w.calls().contains(&"install".to_string()));
    }
}
