//! The Cloudflare API calls DNS-01 makes with the user's own token (Electron's
//! src/engine/acme/letsencrypt.ts: cloudflareZoneId, cloudflareCreateTxt, cloudflareDeleteTxt and
//! the error wording). The token is never stored.
//!
//! `ENVKIT_CLOUDFLARE_API` replaces the API base URL, for tests against a local stub only.

use serde_json::{json, Value};

pub const DEFAULT_API: &str = "https://api.cloudflare.com/client/v4";

fn api_base() -> String {
    std::env::var("ENVKIT_CLOUDFLARE_API").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| DEFAULT_API.to_string()).trim_end_matches('/').to_string()
}

/// Cloudflare API codes that mean "this token can't do that": 10000 Authentication error (a
/// token without DNS edit on the zone), 9109 invalid or unauthorized token, 6003 invalid request
/// headers with 6111 "Invalid format for Authorization header" in its error_chain.
const AUTH_CODES: &[i64] = &[6003, 6111, 9109, 10000];

/// Electron's hasCloudflareAuthCode (error_chain is searched too).
pub fn has_auth_code(errors: &Value) -> bool {
    let Some(list) = errors.as_array() else { return false };
    list.iter().any(|e| {
        let code = e.get("code").and_then(Value::as_i64).is_some_and(|c| AUTH_CODES.contains(&c));
        code || e.get("error_chain").is_some_and(has_auth_code)
    })
}

/// Electron's describeCloudflareApiError: an auth/permission failure gets a plain hint first;
/// the raw API errors always follow.
pub fn describe_api_error(action: &str, status: u16, errors: &Value) -> String {
    let raw = serde_json::to_string(errors).unwrap_or_else(|_| "null".into());
    if status == 401 || status == 403 || has_auth_code(errors) {
        return format!(
            "{action} failed: the Cloudflare API token is invalid or lacks Zone → DNS → Edit permission for this domain's zone. Create a token with that permission (Cloudflare dashboard → My Profile → API Tokens) and paste it again.\n({raw})"
        );
    }
    format!("{action} failed: {raw}")
}

fn agent() -> ureq::Agent {
    crate::base::http_client::builder(&api_base()).timeout(std::time::Duration::from_secs(30)).build()
}

/// Status + JSON body, for 4xx/5xx too (the body carries the API errors).
fn send(req: ureq::Request, body: Option<Value>) -> Result<(u16, Value), String> {
    let res = match body {
        Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
        None => req.call(),
    };
    let resp = match res {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(e.to_string()),
    };
    let status = resp.status();
    let text = resp.into_string().map_err(|e| e.to_string())?;
    let json = serde_json::from_str(&text).map_err(|e| format!("{e} (HTTP {status} from the Cloudflare API)"))?;
    Ok((status, json))
}

/// The zone that owns `domain`: the longest matching zone name among the token's zones.
pub fn zone_id(token: &str, domain: &str) -> Result<String, String> {
    let req = agent().get(&format!("{}/zones?per_page=50", api_base())).set("Authorization", &format!("Bearer {token}"));
    let (status, j) = send(req, None)?;
    // A rejected token used to fall through to "No Cloudflare zone found", which sent users
    // hunting for a DNS problem instead of fixing the token.
    if j.get("success") == Some(&Value::Bool(false)) {
        return Err(describe_api_error("Cloudflare zone lookup", status, j.get("errors").unwrap_or(&Value::Null)));
    }
    let mut zones: Vec<(&str, &str)> = j["result"]
        .as_array()
        .map(|a| a.iter().filter_map(|z| Some((z.get("id")?.as_str()?, z.get("name")?.as_str()?))).collect())
        .unwrap_or_default();
    zones.retain(|(_, name)| domain == *name || domain.ends_with(&format!(".{name}")));
    zones.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));
    zones.first().map(|(id, _)| id.to_string()).ok_or_else(|| format!("No Cloudflare zone found for {domain}"))
}

/// Creates the TXT record (TTL 120) and returns its id.
pub fn create_txt(token: &str, zone_id: &str, name: &str, content: &str) -> Result<String, String> {
    let req = agent().post(&format!("{}/zones/{zone_id}/dns_records", api_base())).set("Authorization", &format!("Bearer {token}"));
    let (status, j) = send(req, Some(json!({ "type": "TXT", "name": name, "content": content, "ttl": 120 })))?;
    match (j.get("success").and_then(Value::as_bool), j["result"]["id"].as_str()) {
        (Some(true), Some(id)) => Ok(id.to_string()),
        _ => Err(describe_api_error("Cloudflare TXT create", status, j.get("errors").unwrap_or(&Value::Null))),
    }
}

/// Best-effort removal (Electron ignores every failure here too).
pub fn delete_txt(token: &str, zone_id: &str, record_id: &str) {
    let req = agent().delete(&format!("{}/zones/{zone_id}/dns_records/{record_id}", api_base())).set("Authorization", &format!("Bearer {token}"));
    let _ = send(req, None);
}

/// A Your own domain API failure, classified as cf-client.ts does: `auth`, `record-exists`,
/// `tunnel-busy`, `not-found`, `network` or `api`.
#[derive(Debug, Clone)]
pub struct ApiFail {
    pub failure: &'static str,
    pub status: u16,
}

/// cf-client.ts request: the `result` of a successful call.
fn own_request(token: &str, method: &str, path: &str) -> Result<Value, ApiFail> {
    own_request_body(token, method, path, None)
}

fn own_request_body(token: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value, ApiFail> {
    let req = agent().request(method, &format!("{}{path}", api_base())).set("Authorization", &format!("Bearer {token}"));
    let res = match body {
        Some(b) => req.set("Content-Type", "application/json").send_string(&b.to_string()),
        None => req.call(),
    };
    let resp = match res {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(_) => return Err(ApiFail { failure: "network", status: 0 }),
    };
    let status = resp.status();
    let j: Value = resp.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    if (200..300).contains(&status) && j.get("success") != Some(&Value::Bool(false)) {
        return Ok(j.get("result").cloned().unwrap_or(Value::Null));
    }
    let errors = j.get("errors").cloned().unwrap_or(Value::Null);
    let codes: Vec<i64> = errors.as_array().map(|a| a.iter().filter_map(|e| e.get("code").and_then(Value::as_i64)).collect()).unwrap_or_default();
    let failure = if status == 401 || status == 403 || has_auth_code(&errors) {
        "auth"
    } else if codes.iter().any(|c| [81053, 81054, 81057, 81058].contains(c)) {
        "record-exists"
    } else if codes.contains(&1022) {
        "tunnel-busy"
    } else if status == 404 {
        "not-found"
    } else if status >= 500 || status == 429 {
        "network"
    } else {
        "api"
    };
    Err(ApiFail { failure, status })
}

/// listZones: every ACTIVE zone the token sees, `{id, name, accountId}`, 50 a page.
pub fn list_zones(token: &str) -> Result<Vec<Value>, ApiFail> {
    let mut out = vec![];
    for page in 1.. {
        let batch = own_request(token, "GET", &format!("/zones?per_page=50&page={page}"))?;
        let list = batch.as_array().cloned().unwrap_or_default();
        for z in &list {
            if let (Some("active"), Some(acct), Some(id), Some(name)) = (z.get("status").and_then(Value::as_str), z.pointer("/account/id").and_then(Value::as_str), z.get("id").and_then(Value::as_str), z.get("name").and_then(Value::as_str)) {
                out.push(json!({ "id": id, "name": name, "accountId": acct }));
            }
        }
        if list.len() < 50 {
            break;
        }
    }
    Ok(out)
}

/// findTunnelByName: the id of an undeleted tunnel with that name, if any.
pub fn find_tunnel_by_name(token: &str, account_id: &str, name: &str) -> Result<Option<String>, ApiFail> {
    let r = own_request(token, "GET", &format!("/accounts/{account_id}/cfd_tunnel?name={}&is_deleted=false&per_page=1", encode_component(name)))?;
    Ok(r.get(0).and_then(|t| t.get("id")).and_then(Value::as_str).map(str::to_string))
}

/// JavaScript's encodeURIComponent.
pub fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// tunnelTarget: what a CNAME to a tunnel points at.
pub fn tunnel_target(tunnel_id: &str) -> String {
    format!("{tunnel_id}.cfargotunnel.com")
}

fn api_fail(failure: &'static str, status: u16) -> ApiFail {
    ApiFail { failure, status }
}

/// recordsAt: every record of any type at exactly `name` (`{id, type, name, content, comment}`).
pub fn records_at(token: &str, zone_id: &str, name: &str) -> Result<Vec<Value>, ApiFail> {
    let r = own_request(token, "GET", &format!("/zones/{zone_id}/dns_records?name={}&per_page=100", encode_component(name)))?;
    Ok(r.as_array().cloned().unwrap_or_default())
}

/// createTunnelRecord: a proxied CNAME to the tunnel, with EnvKit's comment. Its id.
pub fn create_tunnel_record(token: &str, zone_id: &str, name: &str, tunnel_id: &str, comment: &str) -> Result<String, ApiFail> {
    let r = own_request_body(token, "POST", &format!("/zones/{zone_id}/dns_records"), Some(json!({ "type": "CNAME", "name": name, "content": tunnel_target(tunnel_id), "proxied": true, "ttl": 1, "comment": comment })))?;
    r.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| api_fail("api", 0))
}

/// deleteRecord: a record that is already gone is success (teardown has to be repeatable).
pub fn delete_record(token: &str, zone_id: &str, record_id: &str) -> Result<(), ApiFail> {
    match own_request(token, "DELETE", &format!("/zones/{zone_id}/dns_records/{record_id}")) {
        Err(f) if f.failure != "not-found" => Err(f),
        _ => Ok(()),
    }
}

/// createTunnel: a remotely-managed tunnel (`config_src: cloudflare`). Its id.
pub fn create_tunnel(token: &str, account_id: &str, name: &str) -> Result<String, ApiFail> {
    let r = own_request_body(token, "POST", &format!("/accounts/{account_id}/cfd_tunnel"), Some(json!({ "name": name, "config_src": "cloudflare" })))?;
    r.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| api_fail("api", 0))
}

/// setIngress: forward `hostname` only; every other name the tunnel might receive gets a 404.
/// `originServerName` sends the public name as SNI: without it Apache (2.4.64+) did the
/// handshake on its first vhost and answered 421 Misdirected Request for the share vhost.
pub fn set_ingress(token: &str, account_id: &str, tunnel_id: &str, hostname: &str, local_port: u16) -> Result<(), ApiFail> {
    let body = json!({ "config": { "ingress": [
        { "hostname": hostname, "service": format!("https://127.0.0.1:{local_port}"), "originRequest": { "noTLSVerify": true, "connectTimeout": 30, "originServerName": hostname } },
        { "service": "http_status:404" },
    ] } });
    own_request_body(token, "PUT", &format!("/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations"), Some(body)).map(|_| ())
}

/// runToken: the token cloudflared runs the tunnel with.
pub fn run_token(token: &str, account_id: &str, tunnel_id: &str) -> Result<String, ApiFail> {
    let r = own_request(token, "GET", &format!("/accounts/{account_id}/cfd_tunnel/{tunnel_id}/token"))?;
    r.as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| api_fail("api", 0))
}

/// deleteTunnel: its connections first (the broker's order), then the tunnel; one already gone
/// is success. Only a refused token stops at the first step.
pub fn delete_tunnel(token: &str, account_id: &str, tunnel_id: &str) -> Result<(), ApiFail> {
    let base = format!("/accounts/{account_id}/cfd_tunnel/{tunnel_id}");
    if let Err(f) = own_request(token, "DELETE", &format!("{base}/connections")) {
        if f.failure == "auth" {
            return Err(f);
        }
    }
    match own_request(token, "DELETE", &base) {
        Err(f) if f.failure != "not-found" => Err(f),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};

    /// One recorded request: method, path, Authorization header, body.
    #[derive(Debug, Clone)]
    pub struct Seen {
        pub method: String,
        pub path: String,
        pub auth: String,
        pub body: String,
    }

    /// A tiny HTTP/1.1 stub on 127.0.0.1: `answer(method, path)` gives the status and JSON body.
    pub fn stub(answer: impl Fn(&str, &str) -> (u16, Value) + Send + 'static) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let (mut len, mut auth) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        match k.to_ascii_lowercase().as_str() {
                            "content-length" => len = v.trim().parse().unwrap(),
                            "authorization" => auth = v.trim().to_string(),
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                log.lock().unwrap().push(Seen { method: method.clone(), path: path.clone(), auth, body: String::from_utf8_lossy(&body).into() });
                let (status, j) = answer(&method, &path);
                let text = j.to_string();
                let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
            }
        });
        (base, seen)
    }

    /// The env override is process-wide: tests that set it run one at a time.
    pub static ENV: Mutex<()> = Mutex::new(());

    #[test]
    fn auth_codes_are_found_in_error_chains() {
        assert!(has_auth_code(&json!([{ "code": 10000, "message": "Authentication error" }])));
        assert!(has_auth_code(&json!([{ "code": 6003, "error_chain": [{ "code": 6111 }] }])));
        assert!(has_auth_code(&json!([{ "code": 1, "error_chain": [{ "code": 9109 }] }])));
        assert!(!has_auth_code(&json!([{ "code": 81057, "message": "Record already exists." }])));
        assert!(!has_auth_code(&json!(null)));
        assert!(!has_auth_code(&json!({ "code": 10000 })));
    }

    #[test]
    fn api_errors_read_like_electron() {
        let e = describe_api_error("Cloudflare TXT create", 400, &json!([{ "code": 81057, "message": "dup" }]));
        assert_eq!(e, "Cloudflare TXT create failed: [{\"code\":81057,\"message\":\"dup\"}]");
        let e = describe_api_error("Cloudflare zone lookup", 403, &Value::Null);
        assert_eq!(e, "Cloudflare zone lookup failed: the Cloudflare API token is invalid or lacks Zone → DNS → Edit permission for this domain's zone. Create a token with that permission (Cloudflare dashboard → My Profile → API Tokens) and paste it again.\n(null)");
        assert!(describe_api_error("x", 200, &json!([{ "code": 10000 }])).contains("lacks Zone → DNS → Edit permission"));
    }

    #[test]
    fn requests_match_the_cloudflare_api() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let (base, seen) = stub(|method, path| match (method, path) {
            ("GET", "/zones?per_page=50") => (200, json!({ "success": true, "result": [
                { "id": "z-com", "name": "example.com" },
                { "id": "z-shop", "name": "shop.example.com" },
                { "id": "z-other", "name": "ample.com" },
            ] })),
            ("POST", "/zones/z-shop/dns_records") => (200, json!({ "success": true, "result": { "id": "rec-1" } })),
            ("DELETE", "/zones/z-shop/dns_records/rec-1") => (200, json!({ "success": true })),
            _ => (404, json!({ "success": false, "errors": [{ "code": 7003 }] })),
        });
        std::env::set_var("ENVKIT_CLOUDFLARE_API", &base);
        assert_eq!(zone_id("tok", "www.shop.example.com").unwrap(), "z-shop", "the longest matching zone");
        assert_eq!(zone_id("tok", "example.com").unwrap(), "z-com");
        assert_eq!(zone_id("tok", "badexample.com").unwrap_err(), "No Cloudflare zone found for badexample.com");
        assert_eq!(create_txt("tok", "z-shop", "_acme-challenge.www.shop.example.com", "digest").unwrap(), "rec-1");
        delete_txt("tok", "z-shop", "rec-1");
        std::env::remove_var("ENVKIT_CLOUDFLARE_API");
        let seen = seen.lock().unwrap().clone();
        assert!(seen.iter().all(|s| s.auth == "Bearer tok"), "{seen:?}");
        let post = seen.iter().find(|s| s.method == "POST").unwrap();
        assert_eq!(serde_json::from_str::<Value>(&post.body).unwrap(), json!({ "type": "TXT", "name": "_acme-challenge.www.shop.example.com", "content": "digest", "ttl": 120 }));
        assert!(seen.iter().any(|s| s.method == "DELETE" && s.path == "/zones/z-shop/dns_records/rec-1"));
    }

    #[test]
    fn a_rejected_token_says_so() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let (base, _) = stub(|method, _| match method {
            "GET" => (403, json!({ "success": false, "errors": [{ "code": 9109, "message": "Invalid access token" }] })),
            _ => (400, json!({ "success": false, "errors": [{ "code": 81057, "message": "Record already exists." }] })),
        });
        std::env::set_var("ENVKIT_CLOUDFLARE_API", format!("{base}/"));
        let e = zone_id("bad", "example.com").unwrap_err();
        assert!(e.starts_with("Cloudflare zone lookup failed: the Cloudflare API token is invalid") && e.ends_with("\n([{\"code\":9109,\"message\":\"Invalid access token\"}])"), "{e}");
        let e = create_txt("tok", "z", "n", "v").unwrap_err();
        assert_eq!(e, "Cloudflare TXT create failed: [{\"code\":81057,\"message\":\"Record already exists.\"}]");
        std::env::remove_var("ENVKIT_CLOUDFLARE_API");
    }
}
