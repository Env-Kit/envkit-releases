//! Sharing at `<name>.envkit.net`: the broker client (Electron's engine/share/broker.ts,
//! identity.ts, context.ts): registration, names, the share's start / heartbeat / stop calls, and
//! Your own domain's connect / zones. The ops are share_local.rs; the tunnels share_tunnel.rs.
//!
//! The broker base is `ENVKIT_SHARE_BROKER`. Without it a build carrying the public dev secret
//! never reaches api.envkit.net (the production broker would refuse it anyway); a release
//! build (ENVKIT_APP_SECRET at compile time) talks to the real one, as Electron does.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::base::broker_protocol as proto;

const REQUEST_TIMEOUT_S: u64 = 20;
pub const SHARE_DOMAIN: &str = "envkit.net";

/// getBrokerBaseUrl, failing closed (see the module comment).
pub fn broker_base() -> Result<String, String> {
    if let Some(v) = std::env::var("ENVKIT_SHARE_BROKER").ok().map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()) {
        return Ok(v);
    }
    if proto::app_secret_is_dev() {
        return Err("Sharing is not available in this build of EnvKit: it has no release app secret.".into());
    }
    Ok("https://api.envkit.net".into())
}

fn identity_file(data: &Path) -> PathBuf {
    data.join("share.json")
}

/// describeFailure: the broker's answer as the message Electron shows.
fn describe_failure(status: u16, body: &Value) -> (String, String) {
    let code = body.get("code").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("http_{status}"));
    let server = body.get("message").or_else(|| body.get("error")).and_then(Value::as_str).map(|m| m.replace("Settings → Sharing", "Tools → Sharing"));
    let or = |d: &str| server.clone().unwrap_or_else(|| d.to_string());
    let msg = match status {
        400 => or("The share request was rejected."),
        401 => "This installation is no longer recognised by the share service. EnvKit will register again on the next attempt.".into(),
        403 if code == "stale_request" => "Your computer's clock is wrong, so the share service rejected the request. Turn on \"Set time automatically\" (Windows: Settings → Time & language; macOS: System Settings → General → Date & Time), then try again.".into(),
        403 => or("The share service rejected this request."),
        409 => or("That subdomain is already taken. Try a different name."),
        426 => "This version of EnvKit is too old to use sharing. Update EnvKit and try again.".into(),
        429 => or("You have reached the sharing limit for now. Try again later."),
        s if s >= 500 => "The share service is unavailable right now. Another name won't help, and running shares are unaffected. Try again later, or share the site with Cloudflare Quick Tunnel, which doesn't use this service.".into(),
        s => or(&format!("Share request failed ({s}).")),
    };
    (msg, code)
}

/// A broker refusal: the HTTP status (0 = unreachable), the broker's code and Electron's message.
#[derive(Debug, Clone)]
pub struct BrokerFail {
    pub status: u16,
    pub code: String,
    pub message: String,
}

/// callOnce + the one retry after learning the server's clock (broker.ts call).
fn call_full(data: &Path, path: &str, payload: &Value, identity: Option<(&str, &str)>) -> Result<Value, BrokerFail> {
    let base = broker_base().map_err(|message| BrokerFail { status: 0, code: "unavailable".into(), message })?;
    call_on(&proto::agent(&base, REQUEST_TIMEOUT_S), &base, data, path, payload, identity)
}

/// [`call_full`] through a given agent, on `base`.
fn call_on(agent: &ureq::Agent, base: &str, data: &Path, path: &str, payload: &Value, identity: Option<(&str, &str)>) -> Result<Value, BrokerFail> {
    let mut retried = false;
    loop {
        let r = proto::send_with(agent, base, "POST", path, payload, identity);
        if r.status == 0 {
            return Err(BrokerFail { status: 0, code: "network".into(), message: "The share service is unreachable. Check your internet connection and try again.".into() });
        }
        if (200..300).contains(&r.status) {
            return Ok(if r.json.is_null() { json!({}) } else { r.json });
        }
        let (message, code) = describe_failure(r.status, &r.json);
        if r.status == 401 {
            let _ = std::fs::remove_file(identity_file(data));
        }
        if code == "stale_request" && !retried && proto::learn_clock_offset(r.date.as_deref()) {
            retried = true;
            continue;
        }
        return Err(BrokerFail { status: r.status, code, message });
    }
}

/// The broker binds a challenge to the address it was asked from.
/// Every call is its own connection, so a dual-stack machine can ask over IPv6
/// and register over IPv4 (or a VPN/proxy hands out another exit) and the broker answers
/// `bad_challenge` (share:listNames); one that took longer
/// than its 5 minutes is `stale_challenge`. Both get a fresh challenge, twice at most.
/// The one fresh challenge 1.0.0 asked for still came back refused
/// (share:start and share:listNames, 1.0.0): each call was its own connection, so the
/// retry could switch address again. [`register_on`] now asks both over one connection.
fn retry_registration(code: &str, attempt: u32) -> bool {
    attempt < 3 && matches!(code, "bad_challenge" | "stale_challenge")
}

/// ensureRegistered: the stored identity, else a challenge, its proof-of-work and /v1/register.
pub fn ensure_registered(data: &Path) -> Result<(String, String), String> {
    if let Some(id) = proto::read_identity(&identity_file(data)) {
        return Ok(id);
    }
    register_on(data, &broker_base()?)
}

/// The challenge and the registration through one agent: its kept-alive connection asks both
/// from the same address, the one the broker binds the challenge to.
fn register_on(data: &Path, base: &str) -> Result<(String, String), String> {
    let agent = proto::agent(base, REQUEST_TIMEOUT_S);
    let hwid = crate::base::machine_state::hwid(data);
    let mut attempt = 0;
    let reg = loop {
        attempt += 1;
        let ch = call_on(&agent, base, data, "/v1/register/challenge", &json!({ "hwid": hwid }), None).map_err(|f| f.message)?;
        let challenge = ch.get("challenge").and_then(Value::as_str).unwrap_or_default().to_string();
        let difficulty = ch.get("difficulty").and_then(Value::as_u64).unwrap_or(16) as u32;
        let solution = proto::solve_challenge(&challenge, difficulty);
        match call_on(
            &agent,
            base,
            data,
            "/v1/register",
            &json!({ "hwid": hwid, "version": proto::app_version(), "platform": proto::node_platform(), "challenge": challenge, "solution": solution }),
            None,
        ) {
            Ok(reg) => break reg,
            Err(f) if retry_registration(&f.code, attempt) => continue,
            Err(f) => return Err(f.message),
        }
    };
    let (Some(id), Some(secret)) = (reg.get("installId").and_then(Value::as_str).filter(|s| !s.is_empty()), reg.get("secret").and_then(Value::as_str).filter(|s| !s.is_empty())) else {
        return Err("The share service returned an incomplete registration.".into());
    };
    proto::write_identity(&identity_file(data), id, secret)?;
    Ok((id.to_string(), secret.to_string()))
}

fn signed(data: &Path, path: &str, payload: &Value) -> Result<Value, String> {
    signed_full(data, path, payload).map_err(|f| f.message)
}

fn signed_full(data: &Path, path: &str, payload: &Value) -> Result<Value, BrokerFail> {
    let (id, secret) = ensure_registered(data).map_err(|message| BrokerFail { status: 0, code: "register".into(), message })?;
    call_full(data, path, payload, Some((&id, &secret)))
}

/// shareHostname: `<subdomain>.envkit.net`.
pub fn share_hostname(subdomain: &str) -> String {
    format!("{subdomain}.{SHARE_DOMAIN}")
}

/// suggestSubdomain (share-subdomain.ts): the site name as a label, else `<name>-app`, else "".
pub fn suggest_subdomain(name: &str) -> String {
    let mut v = String::new();
    for c in name.to_lowercase().chars() {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' { c } else { '-' };
        if !(c == '-' && v.ends_with('-')) {
            v.push(c);
        }
    }
    let base: String = v.trim_matches('-').chars().take(63).collect();
    if check_subdomain(&base).is_some() {
        return base;
    }
    let padded: String = format!("{}-app", if base.is_empty() { "site" } else { &base }).chars().take(63).collect();
    if check_subdomain(&padded).is_some() { padded } else { String::new() }
}

/// The message for a name checkSubdomain refuses (orchestrator.ts claimShareName / start).
pub fn bad_subdomain(wanted: &str) -> String {
    format!("\"{wanted}\" cannot be used as a subdomain. Use 3–63 letters, numbers and hyphens — and not a reserved name.")
}

/// claimName: reserve a subdomain (idempotent for one this install holds).
pub fn claim_name(data: &Path, subdomain: &str) -> Result<Value, String> {
    let r = signed(data, "/v1/names/claim", &json!({ "subdomain": subdomain }))?;
    let sub = r.get("subdomain").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(subdomain).to_string();
    let host = r.get("hostname").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| share_hostname(&sub));
    Ok(json!({ "subdomain": sub, "hostname": host }))
}

/// startShare: the broker mints the named tunnel + DNS record and returns its run token.
pub fn start_remote(data: &Path, subdomain: &str, local_port: u16) -> Result<Value, String> {
    signed(data, "/v1/share/start", &json!({ "subdomain": subdomain, "localPort": local_port }))
}

/// stopShare: release the tunnel and its record.
pub fn stop_remote(data: &Path, subdomain: &str) -> Result<(), String> {
    signed(data, "/v1/share/stop", &json!({ "subdomain": subdomain })).map(|_| ())
}

/// heartbeat: keeps the lease; the status tells a gone share (404/401/403) from a network miss.
pub fn heartbeat(data: &Path, subdomain: &str) -> Result<Value, BrokerFail> {
    signed_full(data, "/v1/share/heartbeat", &json!({ "subdomain": subdomain }))
}

/// shared/share-subdomain.ts checkSubdomain: the normalized label when it may be used.
pub fn check_subdomain(input: &str) -> Option<String> {
    let mut v = input.trim().to_lowercase();
    if let Some(stripped) = v.strip_suffix(&format!(".{SHARE_DOMAIN}")) {
        v = stripped.to_string();
    }
    let charset = v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let ok = (3..=63).contains(&v.len()) && !v.starts_with('-') && !v.ends_with('-') && charset && !v.starts_with("xn--") && v.get(2..4) != Some("--");
    (ok && !RESERVED.contains(&v.as_str())).then_some(v)
}

/// share-subdomain.ts RESERVED_SUBDOMAINS.
const RESERVED: &[&str] = &[
    "www", "api", "mail", "smtp", "imap", "pop", "mx", "ns", "ns1", "ns2", "ns3", "dns", "cdn", "static", "assets", "autodiscover", "autoconfig", "webmail", "ftp", "sftp", "vpn", "proxy", "gateway", "localhost", "test", "dmarc",
    "app", "admin", "share", "shares", "tunnel", "tunnels", "dashboard", "login", "signin", "signup", "auth", "account", "accounts", "billing", "pay", "payment", "payments", "checkout", "support", "help", "docs", "doc", "status", "download", "downloads", "release", "releases", "update", "updates", "mirror", "pro", "license", "licenses",
    "envkit", "official", "security", "secure", "verify", "verification", "team", "staff", "root", "system",
];

/// listShareNames: `{names, max}`.
pub fn list_names(data: &Path) -> Result<Value, String> {
    let r = signed(data, "/v1/names/list", &json!({}))?;
    Ok(json!({ "names": r.get("names").cloned().filter(Value::is_array).unwrap_or_else(|| json!([])), "max": r.get("max").and_then(Value::as_u64).unwrap_or(0) }))
}

/// releaseShareName: an invalid name is ignored (Electron returns without a call).
pub fn release_name(data: &Path, subdomain: &str) -> Result<(), String> {
    release_name_full(data, subdomain).map_err(|f| f.message)
}

/// release_name with the broker's code kept: `name_in_use` is a share the broker still holds.
pub fn release_name_full(data: &Path, subdomain: &str) -> Result<(), BrokerFail> {
    let Some(name) = check_subdomain(subdomain) else { return Ok(()) };
    signed_full(data, "/v1/names/release", &json!({ "subdomain": name })).map(|_| ())
}

// ── Vite hot file (engine/vite-hot.ts; the parking is share_vite.rs) ─────────────────────────────────────

pub(crate) fn hot_origin(raw: &str) -> Option<(String, u16)> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    let host = rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    let port = match host.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.contains('[') => p.parse().ok()?,
        _ => if secure { 443 } else { 80 },
    };
    Some((format!("{}://{host}", scheme.to_lowercase()), port))
}

pub(crate) fn read_origin(path: &Path) -> Option<(String, u16)> {
    std::fs::read_to_string(path).ok().and_then(|t| hot_origin(&t))
}

/// viteDevServer: the Vite dev server of a `public` folder (its address, port), from its hot file,
/// or None when none runs. A hot file we already pointed at the public origin carries the share
/// host, not the local port: the parked original is read instead.
pub fn vite_dev_server(public: &Path) -> Option<(String, u16)> {
    let (origin, port) = read_origin(&public.join("hot"))?;
    if port == 443 || port == 80 { read_origin(&public.join(crate::sharing::share_vite::PARKED)) } else { Some((origin, port)) }
}

/// pointViteHotAtShare: point the hot file at the share's public origin so `@vite` emits asset
/// URLs a visitor can fetch (the vhost proxies Vite's paths). The developer's original is parked
/// beside it the first time, and refreshed when Vite restarted on a local port. True when the
/// file changed.
pub fn point_vite_hot_at_share(public: &Path, host: &str) -> bool {
    let (hot, backup) = (public.join("hot"), public.join(crate::sharing::share_vite::PARKED));
    let Some((origin, port)) = read_origin(&hot) else { return false };
    let target = format!("https://{}", host.to_lowercase());
    if origin == target {
        return false;
    }
    if (!backup.exists() || (port != 443 && port != 80)) && std::fs::write(&backup, &origin).is_err() {
        return false;
    }
    std::fs::write(&hot, &target).is_ok()
}

// ── Your own domain (engine/share/own-domain: ledger.ts, vault.ts, lifecycle.ts) ─────────

fn ledger_file(data: &Path) -> PathBuf {
    data.join("own-domain-shares.json")
}

fn valid_host(h: &str) -> bool {
    let label = |l: &str| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !l.starts_with('-') && !l.ends_with('-');
    h.contains('.') && h.split('.').all(label)
}

fn is_entry(e: &Value) -> bool {
    let s = |k: &str| e.get(k).is_some_and(Value::is_string);
    let ns = |k: &str| e.get(k).is_some_and(|v| v.is_null() || v.is_string());
    e.get("hostname").and_then(Value::as_str).is_some_and(valid_host) && s("site") && s("zoneId") && s("accountId") && s("tunnelName") && ns("tunnelId") && ns("recordId")
}

/// Everything the ledger file holds, entries of another EnvKit version too. A missing file is an
/// empty list. One that can't be read, or that this version can't understand, is an error: it is
/// never taken for empty, because the next write would then lose the user's list.
fn ledger_all(data: &Path) -> Result<Vec<Value>, String> {
    let file = ledger_file(data);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(ledger_unreadable(&file, &e.to_string())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| ledger_unreadable(&file, &format!("the file is damaged: {e}")))?;
    match v.get("entries").and_then(Value::as_array) {
        Some(all) if v.get("version") == Some(&json!(1)) => Ok(all.clone()),
        _ => Err(ledger_unreadable(&file, "another version of EnvKit wrote it, or it is damaged")),
    }
}

fn ledger_unreadable(file: &Path, why: &str) -> String {
    format!("{OWN_DOMAIN_PREFIX}EnvKit can't read its list of shares, {} ({why}). It holds what still has to be removed from your Cloudflare account, so EnvKit doesn't change it. Repair the file or move it away, then try again.", file.display())
}

/// OwnDomainLedger.entries: the entries this version understands.
fn ledger_entries(data: &Path) -> Result<Vec<Value>, String> {
    Ok(ledger_all(data)?.into_iter().filter(is_entry).collect())
}

/// For the places that only show or clean up: an unreadable list is logged and nothing is done.
fn ledger_entries_or_none(data: &Path) -> Vec<Value> {
    ledger_entries(data).unwrap_or_else(|e| {
        tracing::warn!("share: {e}");
        vec![]
    })
}

/// Electron's vault file (safeStorage). This engine can't decrypt it, so it never counts as
/// connected; disconnect still removes it.
fn credentials_file(data: &Path) -> PathBuf {
    data.join("own-domain-credentials.bin")
}

/// The token this engine keeps (#220: it used to live in memory only, so every restart,
/// including each update, asked for it again). Private to the user (0600 / a protected ACL);
/// on Windows the token inside is also sealed with DPAPI for the current user. On macOS/Linux
/// the token lives in the OS keyring and this file is only the fallback (see TOKEN_IN_KEYRING).
fn token_file(data: &Path) -> PathBuf {
    data.join("own-domain-token.json")
}

/// A token Cloudflare refused this run (noteTokenRefused): it reads as not connected until a
/// Connect stores another, but the file stays, so one refused call never throws away what the
/// user pasted.
static REFUSED_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn refused() -> std::sync::MutexGuard<'static, Option<String>> {
    REFUSED_TOKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// macOS/Linux: the token goes in the OS credential store (service "EnvKit Share"), with the
/// private file as the fallback when no keyring answers. Windows keeps the DPAPI-sealed file.
const TOKEN_IN_KEYRING: bool = !cfg!(windows);

/// The token's account name in the credential store (see `crate::base::secret_store`).
const TOKEN_KEY: &str = "own-domain-token";

/// The token in the file, if one is there and readable.
fn file_token(data: &Path) -> Option<String> {
    let text = std::fs::read_to_string(token_file(data)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let sealed = v.get("token").and_then(Value::as_str)?;
    crate::base::local_secret::unseal(sealed).filter(|t| !t.is_empty())
}

/// Put the token in the keyring and read it back. `true` only when the read-back matches, so
/// a caller may then delete the file it came from.
fn keyring_keep(data: &Path, token: &str) -> bool {
    use crate::base::secret_store::{self as ss, Scope};
    ss::set(data, Scope::Share, TOKEN_KEY, token).is_ok() && ss::get(data, Scope::Share, TOKEN_KEY).ok().flatten().as_deref() == Some(token)
}

/// The token wherever it is kept, refused or not. With the keyring: a file still there wins
/// (it is either an older build's or was written while the keyring didn't answer, which is
/// newer than anything in the keyring), and is moved into the keyring once a read-back
/// confirms it; a failed read-back leaves the file as it is.
fn load_token(data: &Path, keyring: bool) -> Option<String> {
    if !keyring {
        return file_token(data);
    }
    if let Some(t) = file_token(data) {
        if keyring_keep(data, &t) {
            let _ = std::fs::remove_file(token_file(data));
        }
        return Some(t);
    }
    crate::base::secret_store::get(data, crate::base::secret_store::Scope::Share, TOKEN_KEY).ok().flatten().filter(|t| !t.is_empty())
}

/// Where the token is kept now: "encrypted" (DPAPI, or the OS keyring) or "private-file" (the
/// macOS/Linux fallback file, written when no keyring answered).
fn token_storage(data: &Path, keyring: bool) -> &'static str {
    if keyring && token_file(data).exists() {
        "private-file"
    } else {
        "encrypted"
    }
}

/// The stored token, unless Cloudflare refused it this run.
fn stored_token(data: &Path) -> Option<String> {
    let token = load_token(data, TOKEN_IN_KEYRING)?;
    if refused().as_deref() == Some(token.as_str()) {
        return None;
    }
    Some(token)
}

/// Keep (`Some`) or forget (`None`) the token.
fn store_token(data: &Path, token: Option<&str>) -> Result<(), String> {
    store_token_in(data, token, TOKEN_IN_KEYRING)
}

fn remove_token_file(data: &Path) -> Result<(), String> {
    let file = token_file(data);
    match std::fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
        _ => Ok(()),
    }
}

fn store_token_in(data: &Path, token: Option<&str>, keyring: bool) -> Result<(), String> {
    use crate::base::secret_store::{self as ss, Scope};
    let file = token_file(data);
    match token {
        Some(t) => {
            if keyring && keyring_keep(data, t) {
                // The file would win over the keyring on the next read: it must go.
                remove_token_file(data)?;
            } else {
                let body = json!({ "version": 1, "token": crate::base::local_secret::seal(t)? }).to_string();
                crate::base::atomic::write_atomic_mode(&file, body.as_bytes(), Some(0o600)).map_err(|e| format!("{}: {e}", file.display()))?;
            }
            let mut r = refused();
            if r.as_deref() == Some(t) {
                *r = None;
            }
            Ok(())
        }
        None => {
            remove_token_file(data)?;
            if keyring {
                if let Err(e) = ss::delete(data, Scope::Share, TOKEN_KEY) {
                    // No keyring answering means nothing is kept there; one that still holds
                    // the token must not read as forgotten.
                    if matches!(ss::get(data, Scope::Share, TOKEN_KEY), Ok(Some(_))) {
                        return Err(e);
                    }
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
fn forget_in_process_state() {
    *refused() = None;
}

const OWN_DOMAIN_PREFIX: &str = "Your own domain: ";

/// lifecycle.ts fromApi: a Cloudflare refusal as the panel's sentence.
fn own_domain_api_error(f: &crate::sites::cloudflare::ApiFail, doing: &str) -> String {
    match f.failure {
        "auth" => format!("{OWN_DOMAIN_PREFIX}Cloudflare refused this token. It needs Account > Cloudflare Tunnel > Edit, Zone > DNS > Edit and Zone > Zone > Read. Create one with those permissions and connect again."),
        "network" => format!("{OWN_DOMAIN_PREFIX}couldn't reach Cloudflare while {doing}. Check your connection and try again."),
        _ => format!("{OWN_DOMAIN_PREFIX}Cloudflare refused the request while {doing} ({}).", if f.status == 0 { "no status".to_string() } else { f.status.to_string() }),
    }
}

/// connect: check the token (it must see an active domain and read its account's tunnels),
/// then keep it (see token_file). Returns the domains it can see.
pub fn own_domain_connect(data: &Path, token: &str) -> Result<Value, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err(format!("{OWN_DOMAIN_PREFIX}paste the API token first."));
    }
    let zones = crate::sites::cloudflare::list_zones(token).map_err(|f| own_domain_api_error(&f, "checking the token"))?;
    let Some(first) = zones.first() else {
        return Err(format!("{OWN_DOMAIN_PREFIX}this token can't see any active domains. Add your domain to Cloudflare, or give the token access to it, then connect again."));
    };
    let account = first["accountId"].as_str().unwrap_or_default().to_string();
    crate::sites::cloudflare::find_tunnel_by_name(token, &account, &format!("envkit-share-{}", proto::random_hex(4))).map_err(|f| own_domain_api_error(&f, "checking the token"))?;
    store_token(data, Some(token)).map_err(|e| format!("{OWN_DOMAIN_PREFIX}couldn't keep the token on this computer: {e}"))?;
    own_domain_after_connect(data);
    Ok(Value::Array(zones))
}

/// zones: the connected token's active domains.
pub fn own_domain_zones(data: &Path) -> Result<Value, String> {
    let token = stored_token(data).ok_or_else(|| format!("{OWN_DOMAIN_PREFIX}connect your Cloudflare account first, or connect it again if the token was removed."))?;
    match crate::sites::cloudflare::list_zones(&token) {
        Ok(z) => Ok(Value::Array(z)),
        Err(f) => {
            // noteTokenRefused: a token Cloudflare refuses reads as not connected.
            if f.failure == "auth" && stored_token(data).as_deref() == Some(token.as_str()) {
                *refused() = Some(token.clone());
            }
            Err(own_domain_api_error(&f, "listing your domains"))
        }
    }
}

// ── The account side (lifecycle.ts OwnDomainShares) ──────────────────────────────────────

/// Marks a record as EnvKit's in the user's dashboard, and proves it in find_our_record.
pub const OWN_DOMAIN_RECORD_COMMENT: &str = "EnvKit share (remove by stopping the share in EnvKit)";
/// The record types that serve a website at a domain's root.
const ROOT_ADDRESS_TYPES: &[&str] = &["A", "AAAA", "CNAME"];

/// Waits after a hard-killed tunnel's delete is refused (measured: it cleared after 46 s).
/// `ENVKIT_OWN_DOMAIN_BUSY_RETRY_MS` replaces every wait, for the e2e test only.
fn tunnel_busy_waits() -> [std::time::Duration; 3] {
    match std::env::var("ENVKIT_OWN_DOMAIN_BUSY_RETRY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(ms) => [std::time::Duration::from_millis(ms); 3],
        None => [5, 15, 30].map(std::time::Duration::from_secs),
    }
}

#[derive(Default)]
struct OwnState {
    /// Names this process has a share for, from prepare until release.
    running: std::collections::HashSet<String>,
    /// Why the last release of a name did not finish, for the panel.
    last_failure: std::collections::HashMap<String, &'static str>,
    /// Records left in place because someone changed them (this session only).
    changed: std::collections::BTreeMap<String, String>,
}

static OWN: std::sync::Mutex<Option<OwnState>> = std::sync::Mutex::new(None);

fn own<T>(f: impl FnOnce(&mut OwnState) -> T) -> T {
    let mut g = OWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(g.get_or_insert_with(OwnState::default))
}

/// Start, release and reconcile for one name run one at a time (withLock).
fn name_lock(hostname: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::Mutex<Option<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>> = std::sync::Mutex::new(None);
    let mut g = LOCKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    g.get_or_insert_with(Default::default).entry(hostname.to_string()).or_default().clone()
}

fn with_lock<T>(hostname: &str, f: impl FnOnce() -> T) -> T {
    let l = name_lock(hostname);
    let _g = l.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f()
}

/// An own-domain failure: one of lifecycle.ts's own refusals (already a sentence), or a
/// Cloudflare one for fromApi to word.
enum OdErr {
    Own(String),
    Api(crate::sites::cloudflare::ApiFail),
}

impl From<crate::sites::cloudflare::ApiFail> for OdErr {
    fn from(f: crate::sites::cloudflare::ApiFail) -> Self {
        OdErr::Api(f)
    }
}

fn own_err(msg: impl AsRef<str>) -> OdErr {
    OdErr::Own(format!("{OWN_DOMAIN_PREFIX}{}", msg.as_ref()))
}

/// fromApi.
fn from_api(e: OdErr, doing: &str) -> String {
    match e {
        OdErr::Own(m) => m,
        OdErr::Api(f) => own_domain_api_error(&f, doing),
    }
}

/// noteTokenRefused: a token Cloudflare refuses reads as not connected. `used` is the token the
/// failed call sent (None: the call never got one): only that token is marked, and only while
/// it is still the stored one, so a token connected meanwhile is never marked by an older
/// token's refusal.
fn note_refused(data: &Path, used: Option<&str>, e: &OdErr) {
    if !matches!(e, OdErr::Api(f) if f.failure == "auth") {
        return;
    }
    let Some(used) = used else { return };
    if stored_token(data).as_deref() == Some(used) {
        *refused() = Some(used.to_string());
    }
}

fn no_token() -> OdErr {
    own_err("connect your Cloudflare account first, or connect it again if the token was removed.")
}

fn ledger_get(data: &Path, hostname: &str) -> Result<Option<Value>, String> {
    Ok(ledger_entries(data)?.into_iter().find(|e| e["hostname"] == hostname))
}

fn ledger_write(data: &Path, entries: Vec<Value>) -> Result<(), String> {
    let file = ledger_file(data);
    if entries.is_empty() {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
            _ => Ok(()),
        };
    }
    let text = serde_json::to_string_pretty(&json!({ "version": 1, "entries": entries })).map_err(|e| e.to_string())? + "\n";
    crate::base::atomic::write_atomic(&file, text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))
}

/// One read, change and write of the ledger; an entry this version doesn't understand stays.
fn ledger_change(data: &Path, hostname: &Value, entry: Option<&Value>) -> Result<(), String> {
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut all = ledger_all(data)?;
    all.retain(|e| !(is_entry(e) && e["hostname"] == *hostname));
    all.extend(entry.cloned());
    ledger_write(data, all)
}

fn ledger_put(data: &Path, entry: &Value) -> Result<(), String> {
    ledger_change(data, &entry["hostname"], Some(entry))
}

fn ledger_remove(data: &Path, hostname: &str) -> Result<(), String> {
    ledger_change(data, &json!(hostname), None)
}

/// shared/own-domain.ts isReservedShareHost: a name under EnvKit Share's or the quick tunnels'
/// apex belongs to another share option.
pub fn is_reserved_share_host(hostname: &str) -> bool {
    let h = hostname.to_lowercase();
    [SHARE_DOMAIN, "trycloudflare.com"].iter().any(|apex| h == *apex || h.ends_with(&format!(".{apex}")))
}

/// What prepare hands the tunnel.
pub struct PreparedOwnDomain {
    pub hostname: String,
    pub url: String,
    pub run_token: String,
    /// Names this start's tunnel, so its later calls can't touch a newer share of the name.
    pub tunnel_name: String,
}

/// prepare: everything up to the point where cloudflared can run: read-only checks, the ledger
/// entry, the tunnel and its token. No DNS name exists after this, so nobody can reach the site.
pub fn own_domain_prepare(data: &Path, site: &str, hostname: &str, local_port: u16) -> Result<PreparedOwnDomain, String> {
    let hostname = hostname.trim().to_lowercase();
    with_lock(&hostname, || {
        let mut entry: Option<Value> = None;
        let used = stored_token(data);
        let r = (|| -> Result<PreparedOwnDomain, OdErr> {
            let tok = used.clone().ok_or_else(no_token)?;
            let zone = preflight(data, &tok, &hostname)?;
            let account = zone["accountId"].as_str().unwrap_or_default().to_string();
            let mut e = json!({
                "hostname": hostname, "site": site, "zoneId": zone["id"], "accountId": account,
                "tunnelName": format!("envkit-share-{}", proto::random_hex(6)), "tunnelId": null, "recordId": null,
            });
            ledger_put(data, &e).map_err(OdErr::Own)?;
            entry = Some(e.clone());
            own(|o| {
                o.running.insert(hostname.clone());
                o.last_failure.remove(&hostname);
                o.changed.remove(&hostname);
            });
            let id = crate::sites::cloudflare::create_tunnel(&tok, &account, e["tunnelName"].as_str().unwrap_or_default())?;
            e["tunnelId"] = json!(id);
            ledger_put(data, &e).map_err(OdErr::Own)?;
            crate::sites::cloudflare::set_ingress(&tok, &account, &id, &hostname, local_port)?;
            let run_token = crate::sites::cloudflare::run_token(&tok, &account, &id)?;
            Ok(PreparedOwnDomain { hostname: hostname.clone(), url: format!("https://{hostname}"), run_token, tunnel_name: e["tunnelName"].as_str().unwrap_or_default().to_string() })
        })();
        r.map_err(|e| {
            note_refused(data, used.as_deref(), &e);
            // Only what this start created: a refusal comes before the entry exists, so it can't
            // touch another site's running share of the same name.
            if let Some(entry) = entry {
                own(|o| o.running.remove(&hostname));
                release_entry(data, &hostname, entry);
            }
            from_api(e, "setting up the tunnel")
        })
    })
}

fn preflight(data: &Path, tok: &str, hostname: &str) -> Result<Value, OdErr> {
    if is_reserved_share_host(hostname) {
        return Err(own_err(format!("{hostname} belongs to another EnvKit share option. Pick a name on your own domain.")));
    }
    let zones = crate::sites::cloudflare::list_zones(tok)?;
    let zone = zones
        .iter()
        .filter(|z| z["name"].as_str().is_some_and(|n| hostname == n || hostname.ends_with(&format!(".{n}"))))
        .max_by_key(|z| z["name"].as_str().map(str::len).unwrap_or(0))
        .cloned()
        .ok_or_else(|| own_err(format!("this connection can't see the domain of {hostname}. If the domain isn't on Cloudflare yet, add it there first.")))?;
    let zname = zone["name"].as_str().unwrap_or_default().to_string();
    let zid = zone["id"].as_str().unwrap_or_default().to_string();
    let is_root = hostname == zname;
    if !is_root && hostname[..hostname.len() - zname.len() - 1].contains('.') {
        return Err(own_err(format!("use {zname} itself or one word in front of it, like demo.{zname}. Cloudflare's free certificate doesn't cover deeper names.")));
    }
    if let Some(left) = ledger_get(data, hostname).map_err(OdErr::Own)? {
        if own(|o| o.running.contains(hostname)) {
            return Err(own_err(format!("{hostname} is already shared from the site \"{}\".", left["site"].as_str().unwrap_or_default())));
        }
        // An earlier share of this name that could not be cleaned up yet.
        if !release_locked(data, hostname) {
            return Err(own_err(format!("EnvKit couldn't remove the earlier share of {hostname} yet. Try again in a minute.")));
        }
    }
    let existing = crate::sites::cloudflare::records_at(tok, &zid, hostname)?;
    // A domain's root normally carries its mail records (MX, TXT), which a share leaves alone.
    let in_the_way: Vec<&Value> = existing.iter().filter(|r| !is_root || r["type"].as_str().is_some_and(|t| ROOT_ADDRESS_TYPES.contains(&t))).collect();
    if let Some(r) = in_the_way.first() {
        let ty = r["type"].as_str().unwrap_or_default();
        let pick = if is_root { format!("Use a name under it, like demo.{zname}.") } else { "Pick another name.".to_string() };
        return Err(own_err(format!("{hostname} already has {} {ty} record pointing at {}. EnvKit won't change it. {pick}", if ty.starts_with('A') { "an" } else { "a" }, r["content"].as_str().unwrap_or_default())));
    }
    // A wildcard doesn't cover the root.
    if is_root {
        return Ok(zone);
    }
    if !crate::sites::cloudflare::records_at(tok, &zid, &format!("*.{zname}"))?.is_empty() {
        return Err(own_err(format!("{zname} has a wildcard record (*.{zname}), so {hostname} may already be serving something. EnvKit won't take it over. Use a domain without a wildcard record.")));
    }
    Ok(zone)
}

/// publish: the last step of a start, making the name public.
pub fn own_domain_publish(data: &Path, hostname: &str, tunnel_name: &str) -> Result<(), String> {
    with_lock(hostname, || {
        let used = stored_token(data);
        let r = (|| -> Result<(), OdErr> {
            let mut e = ledger_get(data, hostname).map_err(OdErr::Own)?.filter(|e| e["tunnelId"].is_string() && e["tunnelName"] == tunnel_name).ok_or_else(|| own_err("the share was stopped before it came up."))?;
            let id = crate::sites::cloudflare::create_tunnel_record(&used.clone().ok_or_else(no_token)?, e["zoneId"].as_str().unwrap_or_default(), hostname, e["tunnelId"].as_str().unwrap_or_default(), OWN_DOMAIN_RECORD_COMMENT)?;
            e["recordId"] = json!(id);
            ledger_put(data, &e).map_err(OdErr::Own)
        })();
        r.map_err(|e| {
            note_refused(data, used.as_deref(), &e);
            match e {
                OdErr::Api(f) if f.failure == "record-exists" => format!("{OWN_DOMAIN_PREFIX}{hostname} just got a DNS record from somewhere else. EnvKit won't change it. Pick another name."),
                e => from_api(e, "creating the DNS record"),
            }
        })
    })
}

/// release: remove a share's record and tunnel. True when nothing is left. Never fails: a share
/// ends whether or not Cloudflare answers, and what remains stays pending. `tunnel_name` ties
/// the call to one start: a newer share under the name is not its to remove.
pub fn own_domain_release(data: &Path, hostname: &str, tunnel_name: &str) -> bool {
    with_lock(hostname, || {
        if ledger_get(data, hostname).ok().flatten().is_some_and(|e| e["tunnelName"] != tunnel_name) {
            return true;
        }
        own(|o| o.running.remove(hostname));
        release_locked(data, hostname)
    })
}

fn release_locked(data: &Path, hostname: &str) -> bool {
    match ledger_get(data, hostname) {
        Ok(None) => true,
        Ok(Some(entry)) => release_entry(data, hostname, entry),
        // Unknown isn't "nothing left".
        Err(e) => {
            own(|o| o.last_failure.insert(hostname.to_string(), "failed"));
            tracing::warn!("share: {e}");
            false
        }
    }
}

fn release_entry(data: &Path, hostname: &str, mut entry: Value) -> bool {
    let Some(tok) = stored_token(data) else {
        own(|o| o.last_failure.insert(hostname.to_string(), "no-token"));
        return false;
    };
    let r = (|| -> Result<bool, OdErr> {
        let (zone, account) = (entry["zoneId"].as_str().unwrap_or_default().to_string(), entry["accountId"].as_str().unwrap_or_default().to_string());
        let tunnel_id = match entry["tunnelId"].as_str() {
            Some(id) => Some(id.to_string()),
            None => crate::sites::cloudflare::find_tunnel_by_name(&tok, &account, entry["tunnelName"].as_str().unwrap_or_default())?,
        };
        let (record, foreign) = find_our_record(&tok, &entry, tunnel_id.as_deref())?;
        // The tunnel is still ours to remove; the record is now the user's.
        if foreign {
            own(|o| o.changed.insert(hostname.to_string(), entry["site"].as_str().unwrap_or_default().to_string()));
        }
        if let Some(rid) = &record {
            crate::sites::cloudflare::delete_record(&tok, &zone, rid)?;
        }
        if record.is_some() || entry["recordId"].is_string() {
            entry["recordId"] = Value::Null;
            ledger_put(data, &entry).map_err(OdErr::Own)?;
        }
        if let Some(id) = &tunnel_id {
            delete_tunnel_with_retry(&tok, &account, id)?;
        }
        ledger_remove(data, hostname).map_err(OdErr::Own)?;
        own(|o| o.last_failure.remove(hostname));
        Ok(!foreign)
    })();
    match r {
        Ok(done) => done,
        Err(e) => {
            note_refused(data, Some(&tok), &e);
            let reason = if stored_token(data).is_none() { "no-token" } else { "failed" };
            own(|o| o.last_failure.insert(hostname.to_string(), reason));
            let class = match &e {
                OdErr::Own(_) => "unexpected",
                OdErr::Api(f) => f.failure,
            };
            tracing::warn!("share: own-domain cleanup is pending ({class})");
            false
        }
    }
}

/// findOurRecord: the record to delete, proven ours: its saved id still points at our tunnel,
/// or (a crash before the id was saved) exactly one CNAME targets our tunnel with our comment.
/// `foreign`: a record we made that someone has since changed, left alone and reported.
fn find_our_record(tok: &str, entry: &Value, tunnel_id: Option<&str>) -> Result<(Option<String>, bool), OdErr> {
    let records = crate::sites::cloudflare::records_at(tok, entry["zoneId"].as_str().unwrap_or_default(), entry["hostname"].as_str().unwrap_or_default())?;
    let target = tunnel_id.map(crate::sites::cloudflare::tunnel_target);
    let points_at_us = |r: &Value| r["type"] == "CNAME" && target.as_deref().is_some_and(|t| r["content"] == t);
    let id_of = |r: &Value| r["id"].as_str().map(str::to_string);
    if let Some(saved_id) = entry["recordId"].as_str() {
        return Ok(match records.iter().find(|r| r["id"] == saved_id) {
            None => (None, false),
            Some(r) if points_at_us(r) => (id_of(r), false),
            Some(_) => (None, true),
        });
    }
    let candidates: Vec<&Value> = records.iter().filter(|r| points_at_us(r) && r["comment"] == OWN_DOMAIN_RECORD_COMMENT).collect();
    Ok((if candidates.len() == 1 { id_of(candidates[0]) } else { None }, false))
}

fn delete_tunnel_with_retry(tok: &str, account: &str, id: &str) -> Result<(), crate::sites::cloudflare::ApiFail> {
    let waits = tunnel_busy_waits();
    let mut attempt = 0;
    loop {
        match crate::sites::cloudflare::delete_tunnel(tok, account, id) {
            Ok(()) => return Ok(()),
            Err(f) if f.failure == "tunnel-busy" && attempt < waits.len() => {
                std::thread::sleep(waits[attempt]);
                attempt += 1;
            }
            Err(f) => return Err(f),
        }
    }
}

/// pending: names with something left in the account and no share running.
fn pending(data: &Path) -> Vec<Value> {
    let connected = stored_token(data).is_some();
    let (running, failures, changed) = own(|o| (o.running.clone(), o.last_failure.clone(), o.changed.clone()));
    let mut left: Vec<Value> = ledger_entries_or_none(data)
        .into_iter()
        .filter(|e| !e["hostname"].as_str().is_some_and(|h| running.contains(h)))
        .map(|e| {
            let h = e["hostname"].as_str().unwrap_or_default().to_string();
            let reason = if connected { failures.get(&h).copied().unwrap_or("failed") } else { "no-token" };
            json!({ "hostname": e["hostname"], "site": e["site"], "reason": reason })
        })
        .collect();
    for (h, site) in changed {
        if !left.iter().any(|p| p["hostname"] == h.as_str()) {
            left.push(json!({ "hostname": h, "site": site, "reason": "record-changed" }));
        }
    }
    left
}

/// knownHosts: hostnames that may have a stale Vite hot file pointing at them after a crash.
pub fn own_domain_known_hosts(data: &Path) -> std::collections::HashSet<String> {
    ledger_entries_or_none(data).iter().filter_map(|e| e["hostname"].as_str().map(str::to_string)).collect()
}

/// ownDomainStatus. `connected`: a stored token Cloudflare hasn't refused this run (a
/// credentials file from Electron can't be decrypted here, so it doesn't count). `canStore`:
/// the token is kept in the data folder (#220), so no `sessionOnly` any more.
pub fn own_domain_status(data: &Path) -> Value {
    // tokenStorage: what the window's hint may claim (DPAPI on Windows, the OS keyring on
    // macOS/Linux, a private file there when no keyring answers).
    let storage = token_storage(data, TOKEN_IN_KEYRING);
    let mut v = json!({ "connected": stored_token(data).is_some(), "canStore": true, "tokenStorage": storage, "pending": pending(data) });
    // The list of what to clean up can't be read: "nothing pending" would be a guess.
    if let Err(e) = ledger_entries(data) {
        v["error"] = json!(e);
    }
    v
}

/// reconcile (at connect, and the panel's Retry): clean up everything no share is using.
/// Returns what is still pending.
pub fn own_domain_retry(data: &Path) -> Value {
    for e in ledger_entries_or_none(data) {
        let Some(h) = e["hostname"].as_str().map(str::to_string) else { continue };
        if own(|o| o.running.contains(&h)) {
            continue;
        }
        // Re-checked under the lock: a start may have taken the name meanwhile.
        with_lock(&h, || {
            if !own(|o| o.running.contains(&h)) {
                release_locked(data, &h);
            }
        });
    }
    json!(pending(data))
}

/// After a successful connect: what waited for a token goes now (Electron's `void reconcile()`).
pub fn own_domain_after_connect(data: &Path) {
    own(|o| o.last_failure.retain(|_, r| *r != "no-token"));
    let data = data.to_path_buf();
    std::thread::spawn(move || {
        own_domain_retry(&data);
    });
}

/// disconnect: one last reconcile, then the token is forgotten. Refused while a share runs.
pub fn own_domain_disconnect(data: &Path) -> Result<(), String> {
    if own(|o| !o.running.is_empty()) {
        return Err("Your own domain: stop your running share first. EnvKit needs the token to remove its DNS record and tunnel.".into());
    }
    let _ = own_domain_retry(data);
    store_token(data, None)?;
    match std::fs::remove_file(credentials_file(data)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", credentials_file(data).display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_challenge_the_broker_did_not_accept_is_asked_for_again() {
        assert!(retry_registration("bad_challenge", 1) && retry_registration("stale_challenge", 2));
        assert!(!retry_registration("bad_challenge", 3), "twice at most");
        assert!(!retry_registration("bad_solution", 1) && !retry_registration("rate_limited", 1) && !retry_registration("network", 1));
    }

    /// A broker that, like routes.ts verifyChallenge, accepts a registration only from the
    /// address it gave the challenge to: here, only on the connection that asked for it.
    /// "The registration challenge was not accepted."
    #[test]
    fn the_challenge_and_the_registration_go_over_one_connection() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let connections = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = connections.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().flatten().enumerate() {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut r = BufReader::new(stream.try_clone().unwrap());
                    let mut w = stream;
                    let mut issued_here = false;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                        let mut len = 0usize;
                        loop {
                            let mut h = String::new();
                            r.read_line(&mut h).unwrap();
                            if h.trim().is_empty() {
                                break;
                            }
                            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                                len = v.trim().parse().unwrap();
                            }
                        }
                        let mut body = vec![0; len];
                        r.read_exact(&mut body).unwrap();
                        let (status, reply) = match path.as_str() {
                            "/v1/register/challenge" => {
                                issued_here = true;
                                ("200 OK", format!(r#"{{"challenge":"1.n{n}.mac","difficulty":1}}"#))
                            }
                            _ if issued_here => ("200 OK", r#"{"installId":"i1","secret":"s1"}"#.to_string()),
                            _ => ("400 Bad Request", r#"{"code":"bad_challenge","message":"The registration challenge was not accepted."}"#.to_string()),
                        };
                        let _ = write!(w, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{reply}", reply.len());
                    }
                });
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(register_on(tmp.path(), &base), Ok(("i1".to_string(), "s1".to_string())));
        assert_eq!(connections.load(std::sync::atomic::Ordering::SeqCst), 1, "one connection for both requests");
        assert_eq!(proto::read_identity(&identity_file(tmp.path())), Some(("i1".to_string(), "s1".to_string())));
    }

    #[test]
    fn subdomain_checks() {
        assert_eq!(check_subdomain(" My-Site "), Some("my-site".into()));
        assert_eq!(check_subdomain("ab"), None);
        assert_eq!(check_subdomain("-ab"), None);
        assert_eq!(check_subdomain("www"), None);
        assert_eq!(check_subdomain("a.b.c"), None);
        assert_eq!(check_subdomain("demo.envkit.net"), Some("demo".into()));
        assert_eq!(check_subdomain("ab--cd"), None);
        assert_eq!(check_subdomain("blog"), Some("blog".into()));
    }

    #[test]
    fn failures_read_as_electron() {
        assert_eq!(describe_failure(409, &json!({})).0, "That subdomain is already taken. Try a different name.");
        assert_eq!(describe_failure(400, &json!({"message": "See Settings → Sharing"})).0, "See Tools → Sharing");
        assert!(describe_failure(403, &json!({"code": "stale_request"})).0.starts_with("Your computer's clock is wrong"));
        assert_eq!(describe_failure(502, &json!({})).1, "http_502");
    }

    // #280: with the service down for hours, the reporter tried other names, because nothing said
    // that the name is not the cause or that a quick tunnel still works.
    #[test]
    fn a_service_that_is_down_names_the_way_that_still_works() {
        for status in [500, 502, 503, 504] {
            let (message, _) = describe_failure(status, &json!({}));
            // The start is what error_report's list of expected failures looks for.
            assert!(message.starts_with("The share service is unavailable"), "{message}");
            assert!(message.contains("Another name won't help") && message.contains("Cloudflare Quick Tunnel"), "{message}");
        }
    }

    #[test]
    fn own_domain_token_survives_a_restart() {
        // #220: the token Connect checked must outlive the daemon (an update restarts it).
        // A restart is a fresh process: nothing but the data folder carries over.
        let d = tempfile::tempdir().unwrap();
        let tok = "tok-220-survives";
        store_token(d.path(), Some(tok)).unwrap();
        forget_in_process_state();
        assert_eq!(stored_token(d.path()).as_deref(), Some(tok));
        assert_eq!(own_domain_status(d.path())["connected"], json!(true));
        // Never kept as plain text in the file on Windows (DPAPI); in the keyring elsewhere.
        if cfg!(windows) {
            let raw = std::fs::read(token_file(d.path())).unwrap();
            assert!(!String::from_utf8_lossy(&raw).contains(tok));
        } else {
            assert!(!token_file(d.path()).exists());
        }
        // A refusal makes it read as not connected for this run, without deleting what the
        // user pasted; Connect with another token replaces it.
        note_refused(d.path(), Some("tok-220-survives"), &OdErr::Api(crate::sites::cloudflare::ApiFail { failure: "auth", status: 403 }));
        assert_eq!(stored_token(d.path()), None);
        assert_eq!(load_token(d.path(), TOKEN_IN_KEYRING).as_deref(), Some(tok));
        store_token(d.path(), Some("tok-220-other")).unwrap();
        assert_eq!(stored_token(d.path()).as_deref(), Some("tok-220-other"));
        own_domain_disconnect(d.path()).unwrap();
        assert!(!token_file(d.path()).exists());
        assert_eq!(stored_token(d.path()), None);
    }

    /// Writes the token file the way an older build (or the no-keyring fallback) did.
    fn write_token_file(data: &Path, token: &str) {
        store_token_in(data, Some(token), false).unwrap();
        assert!(token_file(data).exists());
    }

    #[test]
    fn keyring_token_moves_an_old_file_in_after_a_read_back() {
        use crate::base::secret_store::{self as ss, Scope};
        let d = tempfile::tempdir().unwrap();
        write_token_file(d.path(), "tok-old-file");
        assert_eq!(token_storage(d.path(), true), "private-file");
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-old-file"));
        assert!(!token_file(d.path()).exists(), "moved into the keyring, file gone");
        assert_eq!(ss::get(d.path(), Scope::Share, TOKEN_KEY).unwrap().as_deref(), Some("tok-old-file"));
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-old-file"));
        assert_eq!(token_storage(d.path(), true), "encrypted");
        // Forget: gone from both.
        store_token_in(d.path(), None, true).unwrap();
        assert_eq!(load_token(d.path(), true), None);
        assert_eq!(ss::get(d.path(), Scope::Share, TOKEN_KEY).unwrap(), None);
    }

    #[test]
    fn a_failed_read_back_leaves_the_file() {
        use crate::base::secret_store::{self as ss, Fault, Scope};
        let d = tempfile::tempdir().unwrap();
        write_token_file(d.path(), "tok-keep-file");
        ss::set_fault(d.path(), Scope::Share, Some(Fault::Read));
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-keep-file"));
        assert!(token_file(d.path()).exists(), "read-back failed: the file stays");
        ss::set_fault(d.path(), Scope::Share, None);
        // Next run the keyring answers: moved then.
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-keep-file"));
        assert!(!token_file(d.path()).exists());
    }

    #[test]
    fn no_keyring_falls_back_to_the_file() {
        use crate::base::secret_store::{self as ss, Fault, Scope};
        let d = tempfile::tempdir().unwrap();
        ss::set_fault(d.path(), Scope::Share, Some(Fault::All));
        store_token_in(d.path(), Some("tok-fallback"), true).unwrap();
        assert!(token_file(d.path()).exists());
        assert_eq!(token_storage(d.path(), true), "private-file");
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-fallback"));
        assert!(token_file(d.path()).exists());
        // Disconnect works with no keyring answering.
        store_token_in(d.path(), None, true).unwrap();
        assert_eq!(load_token(d.path(), true), None);
        ss::set_fault(d.path(), Scope::Share, None);
    }

    #[test]
    fn a_newer_fallback_file_wins_over_the_keyring() {
        use crate::base::secret_store::{self as ss, Scope};
        let d = tempfile::tempdir().unwrap();
        store_token_in(d.path(), Some("tok-in-keyring"), true).unwrap();
        assert!(!token_file(d.path()).exists());
        // A later Connect while the keyring didn't answer wrote the file.
        write_token_file(d.path(), "tok-newer");
        assert_eq!(load_token(d.path(), true).as_deref(), Some("tok-newer"));
        assert_eq!(ss::get(d.path(), Scope::Share, TOKEN_KEY).unwrap().as_deref(), Some("tok-newer"));
        assert!(!token_file(d.path()).exists());
    }

    #[test]
    fn an_old_tokens_refusal_never_marks_a_newer_one() {
        // A call that started with token A fails after the user connected token B: B stays.
        let d = tempfile::tempdir().unwrap();
        let auth = OdErr::Api(crate::sites::cloudflare::ApiFail { failure: "auth", status: 403 });
        store_token(d.path(), Some("tok-220-new-b")).unwrap();
        note_refused(d.path(), Some("tok-220-old-a"), &auth);
        assert_eq!(stored_token(d.path()).as_deref(), Some("tok-220-new-b"));
        note_refused(d.path(), None, &auth);
        assert_eq!(stored_token(d.path()).as_deref(), Some("tok-220-new-b"));
        // Not an auth failure: never marks, even the stored token.
        note_refused(d.path(), Some("tok-220-new-b"), &OdErr::Api(crate::sites::cloudflare::ApiFail { failure: "network", status: 0 }));
        assert_eq!(stored_token(d.path()).as_deref(), Some("tok-220-new-b"));
        // The stored token itself refused: not connected.
        note_refused(d.path(), Some("tok-220-new-b"), &auth);
        assert_eq!(stored_token(d.path()), None);
    }

    #[test]
    fn a_damaged_token_file_reads_as_not_connected() {
        let d = tempfile::tempdir().unwrap();
        let file = token_file(d.path());
        let bad = [
            "{nope".to_string(),
            json!({"version": 1}).to_string(),
            json!({"version": 1, "token": 5}).to_string(),
            json!({"version": 1, "token": "dpapi:AAECAwQFBgcICQ=="}).to_string(),
            json!({"version": 1, "token": "plain:%%%"}).to_string(),
            json!({"version": 1, "token": "plain:"}).to_string(),
        ];
        for body in bad {
            std::fs::write(&file, &body).unwrap();
            assert_eq!(stored_token(d.path()), None, "{body}");
            assert_eq!(own_domain_status(d.path())["connected"], json!(false), "{body}");
            let e = own_domain_zones(d.path()).unwrap_err();
            assert!(e.starts_with("Your own domain: connect your Cloudflare account first"), "{e}");
            assert!(!e.contains("AAECAwQ") && !e.contains("nope"), "{e}");
        }
        // Unreadable: a folder where the file should be.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(stored_token(d.path()), None);
        assert_eq!(own_domain_status(d.path())["connected"], json!(false));
        // Connect writes over a damaged file; disconnect removes it.
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "{nope").unwrap();
        store_token(d.path(), Some("tok-220-fresh")).unwrap();
        assert_eq!(stored_token(d.path()).as_deref(), Some("tok-220-fresh"));
        own_domain_disconnect(d.path()).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn own_domain_ledger_and_status() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(own_domain_status(d.path()), json!({"connected": false, "canStore": true, "tokenStorage": "encrypted", "pending": []}));
        let e = json!({"hostname": "demo.example.com", "site": "blog", "zoneId": "z", "accountId": "a", "tunnelName": "envkit-share-1", "tunnelId": null, "recordId": null});
        std::fs::write(d.path().join("own-domain-shares.json"), json!({"version": 1, "entries": [e, {"hostname": "bad"}]}).to_string()).unwrap();
        std::fs::write(d.path().join("own-domain-credentials.bin"), "x").unwrap();
        let st = own_domain_status(d.path());
        assert_eq!(st["pending"], json!([{"hostname": "demo.example.com", "site": "blog", "reason": "no-token"}]));
        assert_eq!(st["connected"], json!(false));
        own_domain_disconnect(d.path()).unwrap();
        assert!(!d.path().join("own-domain-credentials.bin").exists());
        assert_eq!(own_domain_retry(d.path()).as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn two_writers_of_the_ledger_keep_each_others_entries() {
        let d = tempfile::tempdir().unwrap();
        let entry = |host: &str| json!({"hostname": host, "site": "blog", "zoneId": "z", "accountId": "a", "tunnelName": "envkit-share-1", "tunnelId": null, "recordId": null});
        std::thread::scope(|s| {
            for w in 0..2 {
                let (dir, entry) = (d.path(), &entry);
                s.spawn(move || {
                    for i in 0..30 {
                        ledger_put(dir, &entry(&format!("s{w}-{i}.example.com"))).unwrap();
                        if i % 3 == 0 {
                            ledger_remove(dir, &format!("s{w}-{i}.example.com")).unwrap();
                        }
                    }
                });
            }
        });
        assert_eq!(ledger_entries(d.path()).unwrap().len(), 40);
    }

    #[test]
    fn a_ledger_that_cannot_be_read_is_never_written_over() {
        let entry = |host: &str| json!({"hostname": host, "site": "blog", "zoneId": "z", "accountId": "a", "tunnelName": "envkit-share-1", "tunnelId": null, "recordId": null});
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("own-domain-shares.json");
        // Missing: an empty list, and the first share makes the file.
        assert_eq!(ledger_get(d.path(), "demo.example.com").ok().flatten(), None);
        ledger_put(d.path(), &entry("demo.example.com")).unwrap();
        // An entry of another EnvKit version stays in the file while the others change.
        let newer = json!({"hostname": "new.example.com", "kind": "later"});
        std::fs::write(&file, json!({"version": 1, "entries": [entry("demo.example.com"), newer]}).to_string()).unwrap();
        ledger_put(d.path(), &entry("two.example.com")).unwrap();
        ledger_remove(d.path(), "demo.example.com").unwrap();
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(kept["entries"], json!([newer, entry("two.example.com")]));
        // Damaged, cut off, or written by a later version: an error that names the file, which
        // stays as it is.
        for text in ["{nope", "", "{\"version\":2,\"entries\":[]}", "{\"version\":1}"] {
            std::fs::write(&file, text).unwrap();
            for r in [ledger_put(d.path(), &entry("three.example.com")), ledger_remove(d.path(), "two.example.com"), ledger_get(d.path(), "two.example.com").map(drop)] {
                assert!(r.expect_err(text).contains("own-domain-shares.json"), "{text}");
            }
            // A share's end can't say that nothing is left, and the panel still answers.
            assert!(!own_domain_release(d.path(), "two.example.com", "envkit-share-1"), "{text}");
            let st = own_domain_status(d.path());
            assert_eq!(st["pending"], json!([]));
            assert!(st["error"].as_str().is_some_and(|e| e.contains("own-domain-shares.json")), "the panel can say so: {st}");
            assert_eq!(own_domain_retry(d.path()), json!([]));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
        // There but not readable at all (a folder in its place fails the read on every system).
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(ledger_put(d.path(), &entry("three.example.com")).is_err());
        assert!(!own_domain_release(d.path(), "two.example.com", "envkit-share-1"));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "no copies are made");
    }
}
