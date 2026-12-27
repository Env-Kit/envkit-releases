//! Let's Encrypt certificates for a site's real domain (Electron's src/engine/acme/letsencrypt.ts
//! and orchestrator.issueLetsEncrypt). ACME client: instant-acme on ring, its HTTP client is ureq
//! (no hyper, no OpenSSL). HTTP-01 is answered by the one shared listener in `acme_http01`,
//! DNS-01 through Cloudflare (`cloudflare`) or a TXT record the user adds by hand, polled with
//! `dns_txt`. The certificate lands in `certs/letsencrypt/<host>/{fullchain,privkey}.pem`, which
//! the vhost renderers serve for a site in letsencrypt mode (`ca::serve_cert_paths`).
//!
//! Environment overrides, for the end-to-end test against Pebble only:
//! `ENVKIT_ACME_DIRECTORY` (directory URL, replaces both staging and production),
//! `ENVKIT_ACME_CA_PEM` (a PEM file: the only roots the ACME connection trusts),
//! `ENVKIT_ACME_HTTP01_PORT`, `ENVKIT_DNS_RESOLVER`, `ENVKIT_CLOUDFLARE_API`, and
//! `ENVKIT_LE_RENEW_INTERVAL_MS` (repeat the renewal sweep at this interval; Electron sweeps once
//! per launch, and so does the daemon without it).
//!
//! Account key: instant-acme signs with P-256 only, and Electron's `account.key` is an RSA key
//! from acme-client, so this build keeps its own key in `certs/letsencrypt/account-p256.key` and
//! never touches `account.key`. Staging and production register separately with the same key,
//! as in Electron.

use std::future::Future;
use std::io::Read;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::BodyExt;
use instant_acme::{Account, AuthorizationStatus, BodyWrapper, BytesResponse, ChallengeType, HttpClient, Identifier, LetsEncrypt, NewOrder, OrderStatus, RetryPolicy};
use serde_json::{json, Map, Value};

use crate::sites::acme_http01::{self, Lease};
use crate::engine::Engine;
use crate::base::paths::DataDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Challenge {
    Http01,
    Dns01,
}

impl Challenge {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "http-01" => Some(Self::Http01),
            "dns-01" => Some(Self::Dns01),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http01 => "http-01",
            Self::Dns01 => "dns-01",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IssueOptions {
    pub domain: String,
    /// Extra SANs (the site's real-domain aliases).
    pub alt_names: Vec<String>,
    pub email: String,
    pub challenge: Challenge,
    /// dns-01: "cloudflare" (with a token) or anything else = manual.
    pub dns_provider: Option<String>,
    pub cloudflare_token: Option<String>,
    /// The staging directory (untrusted certificates, higher rate limits).
    pub staging: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueResult {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
    /// The certificate's validity window, epoch milliseconds (0 when it can't be read).
    pub issued_at: i64,
    pub expires_at: i64,
}

/// Progress lines (Electron's onProgress): logged, kept for the op's answer, and sent live as
/// `progress` events to the running op's sink (taken when it is made, on the op's task).
#[derive(Clone)]
pub struct Progress(Arc<Mutex<Vec<String>>>, Option<crate::base::progress::Sink>);

impl Default for Progress {
    fn default() -> Self {
        Self(Arc::default(), crate::base::progress::current())
    }
}

impl Progress {
    pub fn say(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!("letsencrypt: {msg}");
        if let Some(s) = &self.1 {
            s.send(&msg, None);
        }
        if let Ok(mut v) = self.0.lock() {
            v.push(msg);
        }
    }
    pub fn lines(&self) -> Vec<String> {
        self.0.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

/// Electron's isRealDomain: not the local TLD and not `.test`.
pub fn is_real_domain(hostname: &str, tld: &str) -> bool {
    !hostname.is_empty() && !hostname.ends_with(&format!(".{tld}")) && !hostname.ends_with(".test")
}

/// Suffixes no public CA issues for (on top of the site TLD and `.test`).
const NON_PUBLIC_SUFFIXES: &[&str] = &["localhost", "local", "internal", "lan", "home.arpa", "invalid", "test"];

/// A name Let's Encrypt can put in a certificate: real by [`is_real_domain`], with a dot, and not
/// under a local-only suffix (`.localhost`, `.local`, …). A `*.` wildcard is judged by its base.
pub fn is_public_name(name: &str, tld: &str) -> bool {
    let n = name.strip_prefix("*.").unwrap_or(name);
    is_real_domain(n, tld) && n.contains('.') && !n.starts_with('.') && !n.ends_with('.') && !NON_PUBLIC_SUFFIXES.iter().any(|s| n.ends_with(&format!(".{s}")))
}

/// The names a site's Let's Encrypt certificate covers, the one that names it (its folder under
/// `certs/letsencrypt/`) first: the primary domain when it is public, then every public alias,
/// wildcards last. A site can keep a local primary (`shop.test`) and get a certificate for its
/// real-domain aliases. Empty when there is nothing to issue for, or only
/// wildcards (a wildcard can't name the folder).
pub fn le_names(site: &crate::settings::config::Site, tld: &str) -> Vec<String> {
    let host = site.hostname(tld);
    let mut out: Vec<String> = vec![];
    if !host.starts_with("*.") && is_public_name(&host, tld) {
        out.push(host);
    }
    let mut wild: Vec<String> = vec![];
    for a in &site.aliases {
        let a = a.trim().to_lowercase();
        if a.is_empty() || out.contains(&a) || wild.contains(&a) || !is_public_name(&a, tld) {
            continue;
        }
        if a.starts_with("*.") { wild.push(a) } else { out.push(a) }
    }
    if out.is_empty() {
        return vec![];
    }
    out.extend(wild);
    out
}

pub fn directory_url(staging: bool) -> String {
    if let Ok(v) = std::env::var("ENVKIT_ACME_DIRECTORY") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    if staging { LetsEncrypt::Staging.url() } else { LetsEncrypt::Production.url() }.to_string()
}

/// Electron's describeAcmeError: an HTTP-01 verification failure gets actionable guidance (a
/// Cloudflare-proxied domain can never pass HTTP-01; otherwise port 80 isn't reachable).
pub fn describe_acme_error(msg: &str, challenge: Challenge) -> String {
    // The CA names the LAST URL it fetched: a challenge the domain's web server redirected (to
    // https, www or an error page) no longer contains acme-challenge.
    let on_path = msg.to_ascii_lowercase().contains("acme-challenge");
    let redirected = !on_path
        && regex::Regex::new(r"(?i)Invalid response from https?://\S+: \d{3}\b").map(|r| r.is_match(msg)).unwrap_or(false);
    if challenge != Challenge::Http01 || !(on_path || redirected) {
        return msg.to_string();
    }
    // 521/522/523/525/526 are Cloudflare-only statuses; 2606:4700::/32 is Cloudflare's IPv6 range.
    let status = regex::Regex::new(r":\s*52[12356]\b").map(|r| r.is_match(msg)).unwrap_or(false);
    let via_cloudflare = status || msg.contains("2606:4700:") || msg.to_ascii_lowercase().contains("cloudflare");
    let hint = if via_cloudflare {
        "the domain is proxied through Cloudflare (or another CDN), so Let's Encrypt reached the proxy instead of this machine. Turn the DNS record's proxy off (grey cloud in Cloudflare) — or use the DNS-01 challenge, which works through the proxy."
    } else if redirected {
        "Let's Encrypt was redirected away from the challenge, so the domain is served by another web server, not this machine. Make sure the domain's A/AAAA records point at this machine's public IP and port 80 is reachable from the internet — or use the DNS-01 challenge, which needs no inbound connection."
    } else {
        "Let's Encrypt couldn't fetch the challenge from this machine over port 80. Make sure the domain's A/AAAA records point at this machine's public IP and port 80 is reachable from the internet (router port-forward, firewall) — or use the DNS-01 challenge, which needs no inbound connection."
    };
    format!("HTTP-01 validation failed: {hint}\n({msg})")
}

/// notBefore/notAfter of the first certificate in a PEM chain, epoch ms ((0, 0) when unreadable).
pub fn cert_validity(pem_chain: &str) -> (i64, i64) {
    let Ok((_, pem)) = x509_parser::pem::parse_x509_pem(pem_chain.as_bytes()) else { return (0, 0) };
    let Ok(cert) = pem.parse_x509() else { return (0, 0) };
    let v = cert.validity();
    (v.not_before.timestamp() * 1000, v.not_after.timestamp() * 1000)
}

/// Electron's waitForTxt: poll DNS every 10 s until a TXT record with `value` appears for
/// `name`, up to five minutes.
pub async fn wait_for_txt(name: &str, value: &str, timeout: Duration) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let n = name.to_string();
        let records = tokio::task::spawn_blocking(move || crate::os::dns_txt::resolve_txt(&n)).await.unwrap_or_default();
        if records.iter().any(|r| r.trim() == value) {
            return Ok(());
        }
        if tokio::time::Instant::now() > deadline {
            return Err(format!("Timed out waiting for DNS TXT {name} to publish. Add it and retry."));
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

// ── the ACME connection ────────────────────────────────────────────────────────────────────────

/// instant-acme's HTTP client trait on ureq (blocking calls on the blocking pool). 4xx/5xx
/// answers are ordinary responses: ACME reads problem documents from them (badNonce retries).
struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    fn new() -> Result<Self, String> {
        let mut b = crate::base::http_client::builder(&directory_url(false)).timeout(Duration::from_secs(60)).redirects(0).user_agent(concat!("EnvKit/", env!("CARGO_PKG_VERSION")));
        if let Some(path) = std::env::var_os("ENVKIT_ACME_CA_PEM").filter(|p| !p.is_empty()) {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", PathBuf::from(&path).display()))?;
            let mut roots = rustls::RootCertStore::empty();
            for block in pem::parse_many(&text).map_err(|e| e.to_string())? {
                roots.add(rustls::pki_types::CertificateDer::from(block.contents().to_vec())).map_err(|e| e.to_string())?;
            }
            b = b.tls_config(crate::base::http_client::client_config(roots).map_err(|e| e.to_string())?);
        }
        Ok(Self { agent: b.build() })
    }
}

fn other(msg: impl Into<String>) -> instant_acme::Error {
    instant_acme::Error::Other(msg.into().into())
}

fn ureq_send(agent: &ureq::Agent, parts: &http::request::Parts, body: &[u8]) -> Result<BytesResponse, instant_acme::Error> {
    let mut req = agent.request(parts.method.as_str(), &parts.uri.to_string());
    for (k, v) in &parts.headers {
        if let Ok(v) = v.to_str() {
            req = req.set(k.as_str(), v);
        }
    }
    let res = if parts.method == http::Method::POST { req.send_bytes(body) } else { req.call() };
    let resp = match res {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(other(e.to_string())),
    };
    let mut builder = http::Response::builder().status(resp.status());
    for name in resp.headers_names() {
        for v in resp.all(&name) {
            builder = builder.header(name.as_str(), v);
        }
    }
    let mut bytes = Vec::new();
    resp.into_reader().take(16 << 20).read_to_end(&mut bytes).map_err(|e| other(e.to_string()))?;
    let (parts, ()) = builder.body(()).map_err(instant_acme::Error::Http)?.into_parts();
    Ok(BytesResponse { parts, body: Box::new(Bytes::from(bytes)) })
}

impl HttpClient for UreqHttp {
    fn request(&self, req: http::Request<BodyWrapper<Bytes>>) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        let agent = self.agent.clone();
        Box::pin(async move {
            let (parts, body) = req.into_parts();
            let body = match body.collect().await {
                Ok(c) => c.to_bytes(),
                Err(never) => match never {},
            };
            tokio::task::spawn_blocking(move || ureq_send(&agent, &parts, &body)).await.map_err(|e| other(e.to_string()))?
        })
    }
}

/// The text a failed ACME call shows: the CA's problem detail where there is one (what
/// acme-client's errors carry), else instant-acme's description.
fn acme_err(e: instant_acme::Error) -> String {
    match e {
        instant_acme::Error::Api(p) => p.detail.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| p.to_string()),
        other => other.to_string(),
    }
}

/// This build's account key (P-256 PKCS#8 PEM), created on first use.
fn account_key(data: &DataDir) -> Result<(instant_acme::Key, rustls::pki_types::PrivatePkcs8KeyDer<'static>), String> {
    let path = data.certs().join("letsencrypt").join("account-p256.key");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let der = pem::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?.into_contents();
        let der = rustls::pki_types::PrivatePkcs8KeyDer::from(der);
        let key = instant_acme::Key::from_pkcs8_der(der.clone_key()).map_err(acme_err)?;
        return Ok((key, der));
    }
    let (key, der) = instant_acme::Key::generate_pkcs8().map_err(acme_err)?;
    let text = pem::encode(&pem::Pem::new("PRIVATE KEY", der.secret_pkcs8_der().to_vec()));
    crate::base::atomic::write_atomic_mode(&path, text.as_bytes(), Some(0o600)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((key, der))
}

/// Cloudflare records this order created (zone id, record id), removed when it ends.
type CfRecords = Vec<(String, String)>;

const POLL: RetryPolicy = RetryPolicy::new().initial_delay(Duration::from_millis(500)).backoff(1.5).timeout(Duration::from_secs(120));

/// Issue (or renew) a certificate: one ACME order for `domain` + `alt_names`. HTTP-01 serves the
/// challenge from the shared listener (the caller frees port 80 first); DNS-01 creates the TXT
/// record through Cloudflare, or tells the user to add it and polls DNS until it is published.
pub async fn issue_certificate(data: &DataDir, opts: &IssueOptions, progress: &Progress) -> Result<IssueResult, String> {
    let mut lease = Lease::new(acme_http01::shared());
    let mut cf: CfRecords = Vec::new();
    let result = run_order(data, opts, progress, &mut lease, &mut cf).await;
    // Never leave the port bound or a TXT record behind, whatever failed.
    lease.release().await;
    if let Some(token) = opts.cloudflare_token.clone() {
        for (zone, rec) in cf {
            let t = token.clone();
            let _ = tokio::task::spawn_blocking(move || crate::sites::cloudflare::delete_txt(&t, &zone, &rec)).await;
        }
    }
    result.map_err(|e| describe_acme_error(&e, opts.challenge))
}

async fn run_order(data: &DataDir, opts: &IssueOptions, progress: &Progress, lease: &mut Lease, cf: &mut CfRecords) -> Result<IssueResult, String> {
    let (key, der) = account_key(data)?;
    let http = UreqHttp::new()?;
    let (account, _) = Account::builder_with_http(Box::new(http))
        .create_from_key((key, rustls::pki_types::PrivateKeyDer::Pkcs8(der)), directory_url(opts.staging))
        .await
        .map_err(acme_err)?;
    let contact = format!("mailto:{}", opts.email);
    account.update_contacts(&[contact.as_str()]).await.map_err(acme_err)?;

    let mut names = vec![opts.domain.clone()];
    for a in &opts.alt_names {
        if !names.contains(a) {
            names.push(a.clone());
        }
    }
    let ids: Vec<Identifier> = names.iter().map(|n| Identifier::Dns(n.clone())).collect();
    progress.say(format!("Creating the order for {}…", names.join(", ")));
    let mut order = account.new_order(&NewOrder::new(&ids)).await.map_err(acme_err)?;

    let ty = match opts.challenge {
        Challenge::Http01 => ChallengeType::Http01,
        Challenge::Dns01 => ChallengeType::Dns01,
    };
    let cloudflare = opts.dns_provider.as_deref() == Some("cloudflare") && opts.cloudflare_token.as_deref().is_some_and(|t| !t.is_empty());
    let mut authzs = order.authorizations();
    while let Some(authz) = authzs.next().await {
        let mut authz = authz.map_err(acme_err)?;
        let ident = authz.identifier().to_string();
        match authz.status {
            // Reused from an earlier order of this account (a renewal soon after the first issue).
            AuthorizationStatus::Valid => continue,
            AuthorizationStatus::Pending => {}
            other => return Err(format!("The authorization for {ident} is {other:?}")),
        }
        let Some(mut ch) = authz.challenge(ty.clone()) else {
            return Err(format!("Unable to find a {} challenge for {ident}", opts.challenge.as_str()));
        };
        let key_auth = ch.key_authorization();
        match opts.challenge {
            Challenge::Http01 => {
                if lease.is_empty() {
                    progress.say(format!("Serving HTTP-01 challenge on port {}…", acme_http01::shared().port()));
                }
                let token = ch.token.clone();
                lease.add(&token, key_auth.as_str()).await?;
            }
            Challenge::Dns01 => {
                // The identifier's own name (a wildcard's record sits on its base name).
                let record = format!("_acme-challenge.{}", ident.trim_start_matches("*."));
                let value = key_auth.dns_value();
                if cloudflare {
                    let token = opts.cloudflare_token.clone().unwrap_or_default();
                    let (base, rec, val) = (ident.trim_start_matches("*.").to_string(), record.clone(), value.clone());
                    let created = tokio::task::spawn_blocking(move || {
                        let zone = crate::sites::cloudflare::zone_id(&token, &base)?;
                        crate::sites::cloudflare::create_txt(&token, &zone, &rec, &val).map(|id| (zone, id))
                    })
                    .await
                    .map_err(|e| e.to_string())??;
                    cf.push(created);
                    progress.say("Created Cloudflare TXT record; waiting for propagation…");
                } else {
                    progress.say(format!("Add this DNS TXT record, then it will continue automatically:\n  {record}  TXT  \"{value}\""));
                }
                wait_for_txt(&record, &value, Duration::from_secs(300)).await?;
            }
        }
        ch.set_ready().await.map_err(acme_err)?;
    }

    progress.say("Waiting for Let's Encrypt to validate…");
    let status = order.poll_ready(&POLL).await;
    if !matches!(status, Ok(OrderStatus::Ready)) {
        let mut details = Vec::new();
        let mut authzs = order.authorizations();
        while let Some(Ok(mut authz)) = authzs.next().await {
            if let Ok(state) = authz.refresh().await {
                details.extend(state.challenges.iter().filter_map(|c| c.error.as_ref()).map(|p| p.detail.clone().unwrap_or_else(|| p.to_string())));
            }
        }
        if details.is_empty() {
            return Err(match status {
                Err(e) => acme_err(e),
                Ok(s) => format!("The order is {s:?}"),
            });
        }
        return Err(details.join("; "));
    }

    // The leaf key and CSR (CN = the domain, every name as a SAN).
    let leaf = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let mut params = rcgen::CertificateParams::new(names.clone()).map_err(|e| e.to_string())?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, opts.domain.clone());
    params.distinguished_name = dn;
    let csr = params.serialize_request(&leaf).map_err(|e| e.to_string())?;
    progress.say("Finalizing the order…");
    order.finalize_csr(csr.der()).await.map_err(acme_err)?;
    let chain = order.poll_certificate(&POLL).await.map_err(acme_err)?;

    let (cert_path, key_path) = crate::os::ca::le_cert_paths(data, &opts.domain);
    crate::base::atomic::write_atomic(&cert_path, chain.as_bytes()).map_err(|e| format!("{}: {e}", cert_path.display()))?;
    crate::base::atomic::write_atomic_mode(&key_path, leaf.serialize_pem().as_bytes(), Some(0o600)).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let (issued_at, expires_at) = cert_validity(&chain);
    Ok(IssueResult { cert_path, key_path, issued_at, expires_at })
}

// ── renewal (Electron's renewExpiringCerts) ────────────────────────────────────────────────────

/// Certificates expiring within this window are renewed (Electron: 30 days).
pub const RENEW_WINDOW_MS: i64 = 30 * 86_400_000;

/// Why the renewal sweep takes or leaves a site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewCheck {
    Due,
    /// Not in letsencrypt mode.
    NotLetsEncrypt,
    /// No (or a zero) `expires_at`: never issued.
    NoExpiry,
    /// Expires later than the window.
    NotDue,
    /// dns-01 needs the Cloudflare token (or a person adding the record), which is never stored.
    NotHttp01,
}

/// Electron's renewExpiringCerts filter over a site's stored `ssl`: letsencrypt mode, an
/// `expires_at` within 30 days of `now_ms` (or past), and the HTTP-01 challenge (a missing
/// challenge is HTTP-01). Status, enabled and asleep don't matter: a renewal that failed is
/// retried while the old expiry is still stored.
pub fn renew_check(ssl: Option<&Value>, now_ms: i64) -> RenewCheck {
    let Some(ssl) = ssl.and_then(Value::as_object) else { return RenewCheck::NotLetsEncrypt };
    if ssl.get("mode").and_then(Value::as_str) != Some("letsencrypt") {
        return RenewCheck::NotLetsEncrypt;
    }
    let expires = ssl.get("expires_at").and_then(Value::as_f64).unwrap_or(0.0);
    if expires == 0.0 || expires.is_nan() {
        return RenewCheck::NoExpiry;
    }
    if expires > (now_ms + RENEW_WINDOW_MS) as f64 {
        return RenewCheck::NotDue;
    }
    match ssl.get("challenge") {
        None | Some(Value::Null) => RenewCheck::Due,
        Some(c) if c.as_str() == Some("http-01") => RenewCheck::Due,
        Some(_) => RenewCheck::NotHttp01,
    }
}

/// After a renewal that failed, the daemon's own sweep waits this long before it tries the
/// site again: an HTTP-01 attempt stops the web server, and a domain that no longer points
/// here failed the same way every day.
pub const RENEW_RETRY_MS: i64 = 7 * 86_400_000;

/// Why the daemon's own sweep leaves a due site alone after a failed renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewWait {
    /// The last failure is less than [`RENEW_RETRY_MS`] old.
    RetryLater,
    /// The certificate has expired and its renewal failed: nothing more is tried until the
    /// user issues it again (Site → SSL, or `sites.renewLetsEncrypt`).
    UntilUserActs,
}

/// The stored `ssl.renew_failed_at` (epoch ms of the last failed renewal; a successful or a
/// newly started issue clears it) against `now_ms`. None = the sweep may try.
pub fn renew_wait(ssl: Option<&Value>, now_ms: i64) -> Option<RenewWait> {
    let ssl = ssl.and_then(Value::as_object)?;
    let failed = ssl.get("renew_failed_at").and_then(Value::as_f64).filter(|f| *f > 0.0)?;
    let expires = ssl.get("expires_at").and_then(Value::as_f64).unwrap_or(0.0);
    if expires <= now_ms as f64 {
        return Some(RenewWait::UntilUserActs);
    }
    ((now_ms as f64 - failed) < RENEW_RETRY_MS as f64).then_some(RenewWait::RetryLater)
}

/// What public DNS says about a domain before an HTTP-01 renewal stops the web server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsCheck {
    /// One of the domain's addresses is this computer's public address.
    PointsHere,
    /// The domain has public addresses and none is this computer's.
    Elsewhere(Vec<std::net::IpAddr>),
    /// The domain has no public address at all: no CA can reach this computer through it.
    NoPublicAddress,
    /// DNS didn't answer, or this computer's public address couldn't be told.
    Unknown,
}

/// `records`: the domain's A/AAAA records (None = no resolver answered); `mine`: this
/// computer's public addresses (empty = unknown).
pub fn dns_check(records: Option<&[std::net::IpAddr]>, mine: &[std::net::IpAddr]) -> DnsCheck {
    let Some(records) = records else { return DnsCheck::Unknown };
    let public: Vec<std::net::IpAddr> = records.iter().filter(|ip| crate::os::dns_txt::is_public(ip)).copied().collect();
    if public.is_empty() {
        return DnsCheck::NoPublicAddress;
    }
    if mine.is_empty() {
        return DnsCheck::Unknown;
    }
    if public.iter().any(|ip| mine.contains(ip)) { DnsCheck::PointsHere } else { DnsCheck::Elsewhere(public) }
}

/// Why the daemon's sweep does not even try a renewal (so the web server is not stopped for
/// it), or None to go ahead. A domain with no public address can never validate. One that
/// points somewhere else may still reach this computer (a proxy such as Cloudflare, a
/// forwarded port), so it is tried once; after a failure (`retry`) it is tried again only
/// once DNS points here. An unknown answer never blocks a renewal.
pub fn renewal_blocker(domain: &str, check: &DnsCheck, retry: bool) -> Option<String> {
    match check {
        DnsCheck::NoPublicAddress => Some(format!("Not renewed: {domain} has no public DNS address, so Let's Encrypt can't reach this computer. Point the domain at this computer, then issue the certificate again.")),
        DnsCheck::Elsewhere(ips) if retry => {
            let ips = ips.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ");
            Some(format!("Not renewed: {domain} points at {ips}, not at this computer, and the last renewal failed. Point the domain at this computer, then issue the certificate again."))
        }
        _ => None,
    }
}

/// A private ACME directory (the Pebble end-to-end test) validates wherever its own DNS says:
/// public DNS has nothing to say about it.
fn directory_overridden() -> bool {
    std::env::var("ENVKIT_ACME_DIRECTORY").is_ok_and(|v| !v.trim().is_empty())
}

/// The sites the sweep renews, in site order, with the email stored for each. `auto` (the
/// daemon's own timer) leaves out a site whose last renewal failed until its retry is due
/// ([`renew_wait`]); a sweep the user starts tries every due site.
pub fn due_for_renewal<'a>(sites: impl IntoIterator<Item = (&'a str, Option<&'a Value>)>, now_ms: i64, auto: bool) -> Vec<(String, Option<String>)> {
    sites
        .into_iter()
        .filter(|(_, ssl)| renew_check(*ssl, now_ms) == RenewCheck::Due && !(auto && renew_wait(*ssl, now_ms).is_some()))
        .map(|(name, ssl)| (name.to_string(), ssl.and_then(|s| s.get("email")).and_then(Value::as_str).map(str::to_string)))
        .collect()
}

/// One sweep at a time (the timer and a manual run never renew the same site twice at once).
fn renew_lock() -> &'static tokio::sync::Mutex<()> {
    static L: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// How often the daemon repeats the sweep. Electron sweeps once per launch, which is once per
/// login; the daemon stays up for weeks, so it repeats daily. `ENVKIT_LE_RENEW_INTERVAL_MS`
/// sets another interval in milliseconds ("0" = once, after the daemon starts, like Electron).
pub fn renew_interval() -> Option<Duration> {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    match std::env::var("ENVKIT_LE_RENEW_INTERVAL_MS").ok().and_then(|v| v.trim().parse::<i64>().ok()) {
        Some(0) => None,
        Some(ms) if ms > 0 => Some(Duration::from_millis(ms as u64)),
        _ => Some(DAY),
    }
}

// ── the engine op ──────────────────────────────────────────────────────────────────────────────

/// Port 80 for HTTP-01: the first order in flight stops the running web server, the last one
/// starts it again (orders for two sites at once would otherwise restart it under each other).
#[derive(Default)]
struct WebPause {
    holders: usize,
    stopped: Option<String>,
}

fn web_pause() -> &'static tokio::sync::Mutex<WebPause> {
    static P: OnceLock<tokio::sync::Mutex<WebPause>> = OnceLock::new();
    P.get_or_init(Default::default)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Electron's mergeSitePatch for `ssl`: merged into what is stored (null removes a key), a missing
/// mode is local, and local drops every ACME field.
pub fn merge_ssl(stored: Option<&Value>, patch: &Map<String, Value>) -> Value {
    let mut merged = stored.and_then(Value::as_object).cloned().unwrap_or_default();
    for (k, v) in patch {
        if v.is_null() {
            merged.remove(k);
        } else {
            merged.insert(k.clone(), v.clone());
        }
    }
    match merged.get("mode").and_then(Value::as_str) {
        None | Some("") | Some("local") => json!({ "mode": "local" }),
        Some(_) => Value::Object(merged),
    }
}

impl Engine {
    fn patch_site_ssl(&self, name: &str, patch: Value) -> Result<(), String> {
        let patch = patch.as_object().cloned().unwrap_or_default();
        self.config
            .update_site(name, |s| {
                s.ssl = Some(merge_ssl(s.ssl.as_ref(), &patch));
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        self.notify_sites();
        Ok(())
    }

    async fn pause_web_server(&self) -> Result<(), String> {
        let mut p = web_pause().lock().await;
        if p.holders == 0 {
            let unit = crate::services::web_server::unit(&self.config.get().web_server).to_string();
            if self.supervisor.status(&unit).is_some_and(|s| s.state == crate::services::supervisor::State::Running) {
                self.supervisor.stop(&unit).await.map_err(|e| e.to_string())?;
                p.stopped = Some(unit);
            }
        }
        p.holders += 1;
        Ok(())
    }

    /// Best-effort: a web server that won't start again is left stopped (the issue's own outcome
    /// is what the caller reports).
    async fn resume_web_server(&self) {
        let mut p = web_pause().lock().await;
        p.holders = p.holders.saturating_sub(1);
        if p.holders == 0 {
            if let Some(unit) = p.stopped.take() {
                if let Err(e) = self.supervisor.start_up(&unit).await {
                    tracing::warn!("letsencrypt: restarting {unit}: {e}");
                }
            }
        }
    }

    /// Electron's issueLetsEncrypt: issue (or renew) a certificate for the site's real domain,
    /// then re-render so its vhost serves it. `opts` = `{ challenge: 'http-01' | 'dns-01', email?,
    /// dnsProvider?: 'cloudflare' | 'manual', cloudflareToken?, staging? }`. HTTP-01 stops the
    /// running web server for the duration (port 80) and starts it again after. Answers
    /// `{ sites, progress }`.
    pub async fn issue_letsencrypt(&self, name: &str, opts: &Map<String, Value>) -> Result<Value, String> {
        self.issue_letsencrypt_with(name, opts, &Progress::default()).await
    }

    /// `issue_letsencrypt` reporting to `progress` (the renewal sweep keeps each site's lines).
    async fn issue_letsencrypt_with(&self, name: &str, opts: &Map<String, Value>, progress: &Progress) -> Result<Value, String> {
        let cfg = self.config.get();
        let site = cfg.sites.iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
        let names = le_names(site, &cfg.tld);
        let Some((hostname, alt_names)) = names.split_first().map(|(h, rest)| (h.clone(), rest.to_vec())) else {
            return Err("Let's Encrypt needs a real public domain: set the site's Primary domain to one you own, or keep the .test one and add your real domain under Aliases.".into());
        };
        let text = |k: &str| opts.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let email = text("email").or_else(|| cfg.general.get("acme_email").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string));
        let Some(email) = email else { return Err("An email is required for Let's Encrypt.".into()) };
        let raw = text("challenge").unwrap_or_default();
        let challenge = Challenge::parse(&raw).ok_or_else(|| format!("Unknown challenge: {raw:?} (http-01 or dns-01)"))?;
        let dns_provider = text("dnsProvider");
        let issue = IssueOptions {
            domain: hostname.clone(),
            alt_names,
            email: email.clone(),
            challenge,
            dns_provider: dns_provider.clone(),
            cloudflare_token: text("cloudflareToken"),
            staging: opts.get("staging").and_then(Value::as_bool).unwrap_or(false),
        };
        drop(cfg);

        // A new attempt (the user's or the sweep's) starts clean: only the sweep records a
        // failed renewal again (`renew_failed_at`, see `renew_wait`).
        self.patch_site_ssl(name, json!({ "mode": "letsencrypt", "challenge": challenge.as_str(), "email": email, "dns_provider": dns_provider, "status": "pending", "last_error": null, "renew_failed_at": null }))?;
        let http = challenge == Challenge::Http01;
        if http {
            if let Err(e) = self.pause_web_server().await {
                self.patch_site_ssl(name, json!({ "status": "error", "last_error": e }))?;
                return Err(e);
            }
        }
        let result = issue_certificate(&self.data, &issue, progress).await;
        match result {
            Ok(r) => {
                let issued = if r.issued_at > 0 { r.issued_at } else { now_ms() };
                let expires = if r.expires_at > 0 { r.expires_at } else { now_ms() + 90 * 86_400_000 };
                let saved = self.patch_site_ssl(name, json!({ "mode": "letsencrypt", "challenge": challenge.as_str(), "email": email, "dns_provider": dns_provider, "status": "issued", "issued_at": issued, "expires_at": expires, "last_error": null }));
                if http {
                    self.resume_web_server().await;
                }
                saved?;
                progress.say("Installing the certificate…");
                self.apply_all().await?;
                progress.say("Certificate installed");
                Ok(json!({ "sites": self.sites_value(), "progress": progress.lines() }))
            }
            Err(msg) => {
                let _ = self.patch_site_ssl(name, json!({ "status": "error", "last_error": msg }));
                if http {
                    self.resume_web_server().await;
                }
                Err(msg)
            }
        }
    }

    /// Electron's renewExpiringCerts: re-issue, one site after the other, every HTTP-01
    /// certificate expiring within 30 days, through the same path as a manual issue (the stored
    /// email, the production directory). A failure is recorded on the site (`status: error`,
    /// `last_error`; the old certificate and expiry stay) and logged, and the sweep goes on.
    /// Answers `[{ name, status: "issued", expires_at, progress } | { name, status: "error", error,
    /// progress }]` for the sites it tried; each site's lines (`Renewing <name>…` first) also go
    /// out live under the op's opId when the sweep runs as an op.
    ///
    /// `auto` is the daemon's own timer. An HTTP-01 renewal stops the web server, so the timer
    /// holds back where the user's own sweep (`sites.renewLetsEncrypt`) does not: a site whose
    /// renewal failed waits a week (`renew_wait`; after the certificate expired, until the user
    /// issues it again), and a domain whose public DNS can't lead here is not tried at all
    /// (`renewal_blocker`), which is recorded like a failure, without touching the web server.
    pub async fn renew_letsencrypt(&self, auto: bool) -> Value {
        let _g = renew_lock().lock().await;
        let due = {
            let cfg = self.config.get();
            due_for_renewal(cfg.sites.iter().map(|s| (s.name.as_str(), s.ssl.as_ref())), now_ms(), auto)
        };
        let mut results = Vec::new();
        for (name, email) in due {
            if auto && !directory_overridden() {
                let found = {
                    let cfg = self.config.get();
                    cfg.sites.iter().find(|s| s.name == name).map(|s| (le_names(s, &cfg.tld).into_iter().next().unwrap_or_else(|| s.hostname(&cfg.tld)), s.ssl.as_ref().and_then(|v| v.get("renew_failed_at")).and_then(Value::as_f64).is_some_and(|f| f > 0.0)))
                };
                let Some((domain, retry)) = found else { continue };
                let host = domain.clone();
                let check = tokio::task::spawn_blocking(move || {
                    let records = crate::os::dns_txt::resolve_addrs(&host, &crate::os::dns_txt::public_nameservers());
                    // This computer's own address is only asked for when it decides something.
                    let mine = if records.as_ref().is_some_and(|r| r.iter().any(crate::os::dns_txt::is_public)) { crate::os::dns_txt::public_addrs() } else { vec![] };
                    dns_check(records.as_deref(), &mine)
                })
                .await
                .unwrap_or(DnsCheck::Unknown);
                if let Some(why) = renewal_blocker(&domain, &check, retry) {
                    tracing::warn!("letsencrypt renew {name}: {why}");
                    let _ = self.patch_site_ssl(&name, json!({ "status": "error", "last_error": why, "renew_failed_at": now_ms() }));
                    results.push(json!({ "name": name, "status": "error", "error": why, "progress": [why] }));
                    continue;
                }
            }
            let mut opts = Map::new();
            opts.insert("challenge".into(), json!("http-01"));
            if let Some(email) = email {
                opts.insert("email".into(), json!(email));
            }
            let progress = Progress::default();
            progress.say(format!("Renewing {name}…"));
            match Box::pin(self.issue_letsencrypt_with(&name, &opts, &progress)).await {
                Ok(_) => {
                    let cfg = self.config.get();
                    let expires = cfg.sites.iter().find(|s| s.name == name).and_then(|s| s.ssl.as_ref()).and_then(|s| s.get("expires_at")).cloned().unwrap_or(Value::Null);
                    results.push(json!({ "name": name, "status": "issued", "expires_at": expires, "progress": progress.lines() }));
                }
                Err(msg) => {
                    tracing::warn!("letsencrypt renew {name}: {msg}");
                    let _ = self.patch_site_ssl(&name, json!({ "renew_failed_at": now_ms() }));
                    progress.say(format!("Renewing {name} failed: {msg}"));
                    results.push(json!({ "name": name, "status": "error", "error": msg, "progress": progress.lines() }));
                }
            }
        }
        Value::Array(results)
    }

    /// The renewal sweep the daemon starts after its launch work (Electron's bootstrapOnLaunch
    /// runs renewExpiringCerts once, after autostart); the daemon then repeats it daily (see `renew_interval`).
    pub fn spawn_letsencrypt_renewer(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let every = renew_interval();
        tokio::spawn(async move {
            loop {
                let Some(engine) = weak.upgrade() else { break };
                engine.renew_letsencrypt(true).await;
                drop(engine);
                let Some(every) = every else { break };
                tokio::time::sleep(every).await;
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn progress_lines_go_out_live_with_the_op_id() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let line = "Add this DNS TXT record, then it will continue automatically:\n  _acme-challenge.shop.example.com  TXT  \"abc\"";
        let lines = crate::base::progress::scope(crate::base::progress::Sink::new(tx, "sites.issueLetsEncrypt", Some("le-1".into())), async {
            let p = Progress::default();
            p.say(line);
            p.lines()
        })
        .await;
        assert_eq!(lines, [line]);
        let crate::services::supervisor::Event::Progress(ev) = rx.recv().await.unwrap() else { panic!("not a progress event") };
        assert_eq!((ev.op.as_str(), ev.op_id.as_deref(), ev.message.as_str()), ("sites.issueLetsEncrypt", Some("le-1"), line));
        // Outside an op (the daemon's own renewal timer) the lines are only kept.
        let quiet = Progress::default();
        quiet.say("Renewing shop…");
        assert_eq!(quiet.lines(), ["Renewing shop…"]);
    }

    #[test]
    fn real_domains_are_not_local_names() {
        assert!(is_real_domain("shop.example.com", "test"));
        assert!(is_public_name("example.com", "test") && is_public_name("*.example.com", "test"));
        for n in ["shop.test", "localhost", "a.localhost", "a.local", "a.internal", "a.home.arpa", "*.app.test", "ir"] {
            assert!(!is_public_name(n, "test"), "{n}");
        }
        let site = |domain: &str, aliases: &[&str]| crate::settings::config::Site { name: "s".into(), domain: Some(domain.into()), aliases: aliases.iter().map(|a| a.to_string()).collect(), ..Default::default() };
        assert_eq!(le_names(&site("shop.test", &["*.shop.ir", "Shop.ir", "a.localhost"]), "test"), vec!["shop.ir", "*.shop.ir"]);
        assert_eq!(le_names(&site("shop.ir", &["www.shop.ir", "shop.test"]), "test"), vec!["shop.ir", "www.shop.ir"]);
        assert!(le_names(&site("shop.test", &["*.shop.ir"]), "test").is_empty(), "a wildcard alone can't name the folder");
        assert!(le_names(&site("shop.test", &[]), "test").is_empty());
        assert!(!is_real_domain("shop.test", "test"));
        assert!(!is_real_domain("shop.test", "localhost"), ".test is never real");
        assert!(!is_real_domain("shop.localhost", "localhost"));
        assert!(!is_real_domain("", "test"));
        // Electron refuses only the local TLD and .test; the CA judges everything else.
        assert!(is_real_domain("localhost", "test"));
    }

    #[test]
    fn challenges_parse() {
        assert_eq!(Challenge::parse("http-01"), Some(Challenge::Http01));
        assert_eq!(Challenge::parse("dns-01").map(Challenge::as_str), Some("dns-01"));
        assert_eq!(Challenge::parse("tls-alpn-01"), None);
    }

    #[test]
    fn acme_errors_get_electrons_hints() {
        let raw = "Invalid response from http://shop.example.com/.well-known/acme-challenge/abc: 522";
        let e = describe_acme_error(raw, Challenge::Http01);
        assert!(e.starts_with("HTTP-01 validation failed: the domain is proxied through Cloudflare"), "{e}");
        assert!(e.ends_with(&format!("\n({raw})")));
        let raw = "2606:4700:3033::ac43:a1b2: Invalid response from http://x/.well-known/acme-challenge/t: 404";
        assert!(describe_acme_error(raw, Challenge::Http01).contains("proxied through Cloudflare"));
        // The domain's own server redirected the validator.
        let raw = "203.0.113.10: Invalid response from https://www.example.com/404.shtml: 404";
        let e = describe_acme_error(raw, Challenge::Http01);
        assert!(e.starts_with("HTTP-01 validation failed: Let's Encrypt was redirected away from the challenge"), "{e}");
        assert_eq!(describe_acme_error(raw, Challenge::Dns01), raw);
        let raw = "Get \"http://x:5002/.well-known/acme-challenge/t\": dial tcp 127.0.0.1:5002: connect: connection refused";
        let e = describe_acme_error(raw, Challenge::Http01);
        assert!(e.starts_with("HTTP-01 validation failed: Let's Encrypt couldn't fetch the challenge from this machine over port 80."), "{e}");
        // Untouched: other challenges, and failures that aren't about the challenge URL.
        assert_eq!(describe_acme_error(raw, Challenge::Dns01), raw);
        assert_eq!(describe_acme_error("rateLimited", Challenge::Http01), "rateLimited");
    }

    #[test]
    fn ssl_patches_merge_like_electron() {
        let stored = json!({ "mode": "letsencrypt", "email": "a@b.c", "status": "issued", "expires_at": 5 });
        let p = json!({ "status": "error", "last_error": "boom" });
        assert_eq!(merge_ssl(Some(&stored), p.as_object().unwrap()), json!({ "mode": "letsencrypt", "email": "a@b.c", "status": "error", "expires_at": 5, "last_error": "boom" }));
        let p = json!({ "status": "issued", "last_error": null, "dns_provider": null });
        let merged = merge_ssl(Some(&json!({ "mode": "letsencrypt", "last_error": "x", "dns_provider": "manual" })), p.as_object().unwrap());
        assert_eq!(merged, json!({ "mode": "letsencrypt", "status": "issued" }));
        // No mode at all is local, and local keeps nothing else.
        assert_eq!(merge_ssl(None, json!({ "status": "error" }).as_object().unwrap()), json!({ "mode": "local" }));
        assert_eq!(merge_ssl(Some(&stored), json!({ "mode": "local" }).as_object().unwrap()), json!({ "mode": "local" }));
    }

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn renewal_takes_http01_certs_within_30_days() {
        let le = |extra: Value| {
            let mut v = json!({ "mode": "letsencrypt", "status": "issued", "email": "a@b.c" });
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        let check = |v: Value| renew_check(Some(&v), NOW);
        // Due: inside the window, on its edge, already expired; a missing or null challenge is HTTP-01.
        assert_eq!(check(le(json!({ "challenge": "http-01", "expires_at": NOW + 29 * DAY }))), RenewCheck::Due);
        assert_eq!(check(le(json!({ "challenge": "http-01", "expires_at": NOW + 30 * DAY }))), RenewCheck::Due, "exactly 30 days is due (Electron: expires_at > soon is skipped)");
        assert_eq!(check(le(json!({ "expires_at": NOW - DAY }))), RenewCheck::Due);
        assert_eq!(check(le(json!({ "challenge": null, "expires_at": NOW + DAY }))), RenewCheck::Due);
        // A failed renewal keeps its expiry and is tried again; status doesn't matter.
        assert_eq!(check(le(json!({ "status": "error", "last_error": "x", "expires_at": NOW + DAY }))), RenewCheck::Due);
        assert_eq!(check(le(json!({ "expires_at": (NOW + DAY) as f64 }))), RenewCheck::Due, "a float expiry reads too");
        // Left alone.
        assert_eq!(check(le(json!({ "challenge": "http-01", "expires_at": NOW + 30 * DAY + 1 }))), RenewCheck::NotDue);
        assert_eq!(check(le(json!({ "challenge": "dns-01", "dnsProvider": "cloudflare", "expires_at": NOW + DAY }))), RenewCheck::NotHttp01);
        assert_eq!(check(le(json!({ "challenge": "", "expires_at": NOW + DAY }))), RenewCheck::NotHttp01, "Electron's ?? keeps an empty string");
        assert_eq!(check(le(json!({}))), RenewCheck::NoExpiry);
        assert_eq!(check(le(json!({ "expires_at": 0 }))), RenewCheck::NoExpiry);
        assert_eq!(check(le(json!({ "expires_at": "soon" }))), RenewCheck::NoExpiry);
        assert_eq!(check(json!({ "mode": "local", "expires_at": NOW })), RenewCheck::NotLetsEncrypt);
        assert_eq!(check(json!({ "expires_at": NOW })), RenewCheck::NotLetsEncrypt);
        assert_eq!(renew_check(None, NOW), RenewCheck::NotLetsEncrypt);
    }

    #[test]
    fn due_sites_keep_order_and_email() {
        let a = json!({ "mode": "letsencrypt", "challenge": "http-01", "email": "a@b.c", "expires_at": NOW + 5 * DAY });
        let b = json!({ "mode": "letsencrypt", "challenge": "http-01", "expires_at": NOW + 60 * DAY });
        let c = json!({ "mode": "letsencrypt", "challenge": "dns-01", "expires_at": NOW + DAY });
        let d = json!({ "mode": "letsencrypt", "expires_at": NOW - DAY });
        let sites = [("a", Some(&a)), ("b", Some(&b)), ("c", Some(&c)), ("plain", None), ("d", Some(&d))];
        assert_eq!(due_for_renewal(sites, NOW, false), vec![("a".to_string(), Some("a@b.c".to_string())), ("d".to_string(), None)]);
        assert_eq!(due_for_renewal(sites, NOW, true), due_for_renewal(sites, NOW, false), "no failure recorded: the timer takes the same sites");
        // 31 days later b is due too.
        let later = due_for_renewal(sites, NOW + 31 * DAY, false);
        assert_eq!(later.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["a", "b", "d"]);
    }

    /// A renewal that can't succeed stopped the web server once a day, forever.
    #[test]
    fn a_failed_renewal_backs_off_and_stops_at_expiry() {
        let le = |expires: i64, failed: Value| json!({ "mode": "letsencrypt", "challenge": "http-01", "status": "error", "expires_at": expires, "renew_failed_at": failed });
        // No failure recorded: nothing to wait for (an expired certificate is tried once too).
        assert_eq!(renew_wait(Some(&le(NOW + 10 * DAY, Value::Null)), NOW), None);
        assert_eq!(renew_wait(Some(&le(NOW - DAY, Value::Null)), NOW), None);
        assert_eq!(renew_wait(Some(&json!({ "mode": "letsencrypt", "expires_at": NOW + DAY })), NOW), None);
        assert_eq!(renew_wait(None, NOW), None);
        // Failed: a week of quiet, then one more try, as long as the certificate is still valid.
        let failed = le(NOW + 20 * DAY, json!(NOW));
        assert_eq!(renew_wait(Some(&failed), NOW + DAY), Some(RenewWait::RetryLater));
        assert_eq!(renew_wait(Some(&failed), NOW + 7 * DAY - 1), Some(RenewWait::RetryLater));
        assert_eq!(renew_wait(Some(&failed), NOW + 7 * DAY), None);
        // Expired and failed: nothing more until the user issues it again.
        assert_eq!(renew_wait(Some(&failed), NOW + 20 * DAY), Some(RenewWait::UntilUserActs));
        assert_eq!(renew_wait(Some(&failed), NOW + 400 * DAY), Some(RenewWait::UntilUserActs));
        // The daemon's timer honours it; the user's own sweep tries every due site.
        let ok = json!({ "mode": "letsencrypt", "expires_at": NOW + 5 * DAY });
        let sites = [("ok", Some(&ok)), ("failed", Some(&failed))];
        let names = |now: i64, auto: bool| due_for_renewal(sites, now, auto).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(names(NOW + DAY, true), ["ok"]);
        assert_eq!(names(NOW + DAY, false), ["ok", "failed"]);
        assert_eq!(names(NOW + 8 * DAY, true), ["ok", "failed"]);
        assert_eq!(names(NOW + 30 * DAY, true), ["ok"], "both expired; only the one that never failed is still tried");
        // What the engine stores: the sweep's failure sets it, a new attempt clears it.
        let recorded = merge_ssl(Some(&ok), json!({ "status": "error", "last_error": "x", "renew_failed_at": NOW }).as_object().unwrap());
        assert_eq!(renew_wait(Some(&recorded), NOW + DAY), Some(RenewWait::RetryLater));
        let again = merge_ssl(Some(&recorded), json!({ "status": "pending", "last_error": null, "renew_failed_at": null }).as_object().unwrap());
        assert!(again.get("renew_failed_at").is_none());
        assert_eq!(renew_wait(Some(&again), NOW + DAY), None);
    }

    /// The web server is only stopped for a renewal that public DNS allows.
    #[test]
    fn dns_decides_whether_a_renewal_is_tried() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        let mine = [ip("1.1.1.1")];
        assert_eq!(dns_check(None, &mine), DnsCheck::Unknown, "no resolver answered");
        assert_eq!(dns_check(Some(&[]), &mine), DnsCheck::NoPublicAddress);
        assert_eq!(dns_check(Some(&[ip("127.0.0.1"), ip("192.168.1.9")]), &mine), DnsCheck::NoPublicAddress, "the hosts-file answer is no public address");
        assert_eq!(dns_check(Some(&[ip("8.8.4.4"), ip("1.1.1.1")]), &mine), DnsCheck::PointsHere);
        assert_eq!(dns_check(Some(&[ip("8.8.4.4")]), &mine), DnsCheck::Elsewhere(vec![ip("8.8.4.4")]));
        assert_eq!(dns_check(Some(&[ip("8.8.4.4")]), &[]), DnsCheck::Unknown, "this computer's address is unknown");
        // Never tried: no public address. Tried once, then only when DNS points here: elsewhere.
        for retry in [false, true] {
            assert!(renewal_blocker("shop.example.com", &DnsCheck::NoPublicAddress, retry).unwrap().starts_with("Not renewed: shop.example.com has no public DNS address"));
            assert_eq!(renewal_blocker("shop.example.com", &DnsCheck::PointsHere, retry), None);
            assert_eq!(renewal_blocker("shop.example.com", &DnsCheck::Unknown, retry), None, "unknown never blocks");
        }
        let elsewhere = DnsCheck::Elsewhere(vec![ip("8.8.4.4")]);
        assert_eq!(renewal_blocker("shop.example.com", &elsewhere, false), None, "a proxied or forwarded domain may still validate");
        assert!(renewal_blocker("shop.example.com", &elsewhere, true).unwrap().contains("points at 8.8.4.4, not at this computer"));
    }

    #[test]
    fn a_failed_renewal_keeps_the_old_expiry() {
        // What issue_letsencrypt writes around a renewal: pending, then error.
        let issued = json!({ "mode": "letsencrypt", "challenge": "http-01", "email": "a@b.c", "status": "issued", "issued_at": NOW - 80 * DAY, "expires_at": NOW + 10 * DAY });
        let pending = merge_ssl(Some(&issued), json!({ "mode": "letsencrypt", "challenge": "http-01", "email": "a@b.c", "dns_provider": null, "status": "pending", "last_error": null }).as_object().unwrap());
        let failed = merge_ssl(Some(&pending), json!({ "status": "error", "last_error": "HTTP-01 validation failed" }).as_object().unwrap());
        assert_eq!(failed["status"], "error");
        assert_eq!(failed["last_error"], "HTTP-01 validation failed");
        assert_eq!((failed["issued_at"].clone(), failed["expires_at"].clone()), (issued["issued_at"].clone(), issued["expires_at"].clone()));
        assert_eq!(renew_check(Some(&failed), NOW), RenewCheck::Due, "the next sweep tries again");
        // A success replaces the window and clears the error.
        let renewed = merge_ssl(Some(&failed), json!({ "status": "issued", "issued_at": NOW, "expires_at": NOW + 90 * DAY, "last_error": null }).as_object().unwrap());
        assert!(renewed.get("last_error").is_none());
        assert_eq!(renew_check(Some(&renewed), NOW), RenewCheck::NotDue);
    }

    #[test]
    fn renew_interval_override() {
        let _g = crate::sites::cloudflare::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::remove_var("ENVKIT_LE_RENEW_INTERVAL_MS");
        let day = Some(Duration::from_secs(86_400));
        assert_eq!(renew_interval(), day, "the daemon repeats daily by default");
        for (v, want) in [("1500", Some(Duration::from_millis(1500))), (" 20 ", Some(Duration::from_millis(20))), ("0", None), ("-1", day), ("x", day)] {
            std::env::set_var("ENVKIT_LE_RENEW_INTERVAL_MS", v);
            assert_eq!(renew_interval(), want, "{v:?}");
        }
        std::env::remove_var("ENVKIT_LE_RENEW_INTERVAL_MS");
    }

    #[test]
    fn validity_of_a_chain() {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(vec!["shop.example.com".to_string()]).unwrap();
        p.not_before = time::OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        p.not_after = time::OffsetDateTime::from_unix_timestamp(1_707_776_000).unwrap();
        let pem = p.self_signed(&key).unwrap().pem();
        assert_eq!(cert_validity(&format!("{pem}{pem}")), (1_700_000_000_000, 1_707_776_000_000));
        assert_eq!(cert_validity("not a cert"), (0, 0));
    }

    #[test]
    fn directory_override() {
        let _g = crate::sites::cloudflare::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(directory_url(true), "https://acme-staging-v02.api.letsencrypt.org/directory");
        assert_eq!(directory_url(false), "https://acme-v02.api.letsencrypt.org/directory");
        std::env::set_var("ENVKIT_ACME_DIRECTORY", "https://pebble:14000/dir");
        assert_eq!(directory_url(false), "https://pebble:14000/dir");
        std::env::remove_var("ENVKIT_ACME_DIRECTORY");
    }

    #[test]
    fn account_key_is_kept_and_never_electrons() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let electron = data.certs().join("letsencrypt").join("account.key");
        std::fs::create_dir_all(electron.parent().unwrap()).unwrap();
        std::fs::write(&electron, "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n").unwrap();
        let (_, a) = account_key(&data).unwrap();
        let (_, b) = account_key(&data).unwrap();
        assert_eq!(a.secret_pkcs8_der(), b.secret_pkcs8_der(), "the same key on the next issue");
        assert!(std::fs::read_to_string(&electron).unwrap().contains("RSA PRIVATE KEY"), "Electron's key untouched");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.certs().join("letsencrypt/account-p256.key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
