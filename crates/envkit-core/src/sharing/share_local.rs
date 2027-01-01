//! Share online (Electron's orchestrator.ts startSiteShare / stopSiteShare / getShareState /
//! claimShareName, the own-domain connect / zones, and control-server.ts's share_site /
//! stop_share / share_status / share_domains). The broker client is share.rs, the tunnels
//! share_tunnel.rs, the share host's vhost render.rs, its login share_auth.rs.
//! share.listNames / ownDomain.status / disconnect / retry are app_ops.rs, as is the op of
//! share.releaseName (`release_name` here).
//!
//! Providers: EnvKit Share (`envkit`, the broker's named tunnel), a Cloudflare quick tunnel
//! (`cloudflare`, `cloudflared tunnel --url`, a random trycloudflare.com host that lives as long
//! as the process) and Your own domain (`own-domain`, a named tunnel and DNS record in the user's
//! own Cloudflare account, made and removed with their token). The quick and own-domain hosts
//! are a runtime overlay on the site (ConfigStore::set_ephemeral_hosts), never saved.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::sharing::share_tunnel::Need;

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("share.getAuth", "The password protection saved for a site's share ({user, password} from sites.json share_auth), or null", false, &["name"]),
    op("share.check", "What a share of the site hides and what stays open: {tools: [{id, label, path, found, allowed}], vite: {running, builtAt, buildCommand} or null, warnings: [ids]}. Read-only", false, &["name"]),
    op("share.start", "Share a site publicly through request.provider (default EnvKit Share: https://<subdomain>.envkit.net through the broker's named tunnel). request: {provider?, subdomain?, hostname?, durationHours?, auth?: {enabled, user?, password?}, allow?: [ids], allowedMail?: [addresses]}; a list that is missing keeps what is saved, an empty one clears it. Returns the share's state; the code share_needs_build when Vite runs without built files", true, &["name", "request:object?"]),
    op("share.stop", "Stop a site's share (every share when no name) and release its tunnel; its Vite hot file goes back to local development", true, &["name:string|null?"]),
    op("share.state", "Every active share, oldest first (site, provider, subdomain, hostname, url, status, startedAt, expiresAt, error?, auth?, warnings, allowedMail?)", false, &[]),
    op("share.resumeNotices", "Shares that EnvKit tried to bring back after an update and could not (yet): [{site, provider, status: retrying|failed, reason, reconnect, tries}]. In memory only", false, &[]),
    op("share.resumeDismiss", "Dismiss a site's resume notice", true, &["name"]),
    op("share.claimName", "Reserve an envkit.net subdomain without starting a tunnel: {subdomain, hostname}", true, &["subdomain"]),
    op("share.ownDomain.connect", "Check a Cloudflare API token and keep it for this run (this build can't store it): the active domains it sees", true, &["token"]),
    op("share.ownDomain.zones", "The connected Cloudflare token's active domains: [{id, name, accountId}]", false, &[]),
    op("share_site", "Share a site publicly and return the URL. provider \"envkit\" (default, EnvKit Share): https://<subdomain>.envkit.net, the same address every time; reuses the previous subdomain for that site when one is not given; optionally require a password (HTTP basic auth on the share URL only; the .test site stays open): the result then carries `auth` {user, password} to hand to the user when you gave the password or it was made for this share; a password that was already saved is not returned (`passwordProtected`, `user` and `passwordNote` say that it is used); without password arguments the site keeps its previous protection setting. A login the user saved is theirs: only the user can remove or change it or share the site without it (no quick tunnel then), in EnvKit, Site → Share online. `duration_hours`: 1, 6 or 24 (default 24). Several sites can be shared at the same time; sharing a site again replaces its current share. Refused when another site shows the same project (the same folder, one inside the other, or a proxy to its port) behind a password or an email list this share doesn't have. Visitors never reach the project's developer tools (Telescope, Horizon, …) or Vite's dev server: with Vite running, the share needs the built files (the error names the build command; run it, then share again). Only the user can open a tool, in EnvKit; `allow` (comma list of tool ids) can only repeat or shorten what the user opened, \"none\" closes all; it is saved for the site before the share starts, also when the start then fails, and only the user can open the rest again, so leave it out unless the user asked for less. `allowed_mail` (comma list of `a@b.co` or `*@b.co`, provider \"cloudflare\"): only these people can open the site, after a code Cloudflare mails them; it is saved like `allow` and can only limit who gets in further. The result has `allowedMailCount` then, and `warnings`: what a visitor may still see, ids and sentences.", true, &["name", "provider?", "hostname?", "duration_hours:integer?", "subdomain?", "require_password:boolean?", "username?", "password?", "allow?", "allowed_mail?"]),
    op("stop_share", "Stop a public share and release its tunnel. Stops every share when no site name is given.", true, &["name?"]),
    op("share_status", "Every active public share (site, provider, URL, status, expiry, `passwordProtected`, the login's `user` and `passwordNote`: where the user finds the password, which is never here; `warnings`: what a visitor may still see, ids and sentences; `allowedMailCount`: how many email addresses it is limited to) as {shares:[...]}. A share that ended by itself stays listed until stop_share dismisses it; `error` says why. Read-only.", false, &[]),
    op("share_domains", "The domains share_site can use with provider \"own-domain\", as {connected, domains:[...], pendingCleanup:[...]}. connected false means the user has to connect a Cloudflare account in the Share dialog in the app. Read-only.", false, &[]),
];

pub fn is_op(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

fn failed(m: String) -> OpError {
    OpError::new("FAILED", m)
}

fn bad(m: impl Into<String>) -> OpError {
    OpError::new("BAD_PARAMS", m.into())
}

fn str_param<'a>(p: &'a Value, k: &str) -> Result<&'a str, OpError> {
    p.get(k).and_then(Value::as_str).ok_or_else(|| bad(format!("missing string parameter {k:?}")))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, OpError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| failed(e.to_string()))
}

/// How long the look at the project's files may take: a folder on a drive that is gone answers late.
const CHECK_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 2 });

/// What a share of the site hides and what stays open (share_tools, share_vite). A project that
/// doesn't answer in time lists no tools and says that it can't be read.
async fn check(engine: &Arc<Engine>, name: &str) -> Result<crate::sharing::share_tools::ShareCheck, String> {
    let cfg = engine.config.get();
    let site = cfg.sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site not found: {name}"))?;
    let data = engine.data.clone();
    let allowed_mail = site.share_allowed_mail.clone();
    let saved = |id: &str| site.share_allow.iter().any(|a| a == id);
    let (debug_allowed, vite_allowed) = (saved("debug"), saved("vite"));
    let look = tokio::task::spawn_blocking(move || {
        let frankenphp = (crate::services::web_server::unit(&cfg.web_server) == "frankenphp").then(|| crate::services::frankenphp_worker::installed_version(&data)).flatten();
        let mut c = crate::sharing::share_tools::check(&cfg, &site, frankenphp.as_deref(), &data.conf("nginx"));
        c.vite = crate::sharing::share_vite::state(&site, c.warnings.contains(&"dev_server"));
        c
    });
    let found = match tokio::time::timeout(CHECK_LIMIT, look).await {
        Ok(r) => r.map_err(|e| e.to_string())?,
        Err(_) => crate::sharing::share_tools::ShareCheck { warnings: vec!["project_unreadable"], ..Default::default() },
    };
    Ok(crate::sharing::share_tools::ShareCheck { allowed_mail, debug_allowed, vite_allowed, ..found })
}

/// The share's `warnings` for an assistant: the ids, then what the user opened for visitors.
async fn with_opened(engine: &Arc<Engine>, share: &mut Value) {
    let Some(site) = share["site"].as_str().map(str::to_string) else { return };
    let Ok(found) = check(engine, &site).await else { return };
    if let Some(list) = share["warnings"].as_array_mut() {
        list.extend(crate::sharing::share_tools::opened(&found).into_iter().map(Value::from));
    }
}

/// A comma list of the MCP tool; None when it is missing or empty, which keeps what is saved.
fn comma_list(a: &Value, k: &str) -> Option<Vec<String>> {
    text(a, k).map(|t| t.split(',').map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect())
}

/// Every wanted address is one the saved list lets in. Without a saved list any list is narrower.
pub(crate) fn narrower_mail(saved: &[String], wanted: &[String]) -> Result<(), String> {
    let covered = |w: &String| saved.iter().any(|s| s == w || s.strip_prefix('*').is_some_and(|domain| domain.starts_with('@') && w.ends_with(domain)));
    if saved.is_empty() || wanted.iter().all(covered) {
        return Ok(());
    }
    Err("Only the user can let more people in: this share is limited to the email addresses saved for it in EnvKit, Site → Share online.".into())
}

/// share_site's limits in the start request. An assistant can close a share further, never open
/// it: the saved login gone, changed or not asked for, a tool the user didn't open, a person they
/// didn't let in, or a provider that would let everybody in is refused before anything starts.
fn assistant_limits(site: &crate::settings::config::Site, a: &Value, req: &mut Value) -> Result<(), String> {
    if let Some(login) = &site.share_auth {
        if !crate::sharing::share_auth::keeps(login, req.get("auth")) {
            return Err("The user protects this site's share with a user name and a password. Only the user can change that, in EnvKit, Site → Share online. Leave out require_password, username and password to share with the saved ones.".into());
        }
        // With a saved email list the user limited that kind of share too.
        if req["provider"] == "cloudflare" && site.share_allowed_mail.is_empty() {
            return Err("The user protects this site's share with a password, and a Cloudflare quick tunnel asks for none, so everybody with the link could open the site. Use provider \"envkit\" or \"own-domain\". Only the user can start a quick tunnel for it, in EnvKit, Site → Share online.".into());
        }
    }
    if let Some(allow) = comma_list(a, "allow") {
        let allow = if allow == ["none"] { vec![] } else { allow };
        let new: Vec<&str> = allow.iter().filter(|x| !site.share_allow.contains(x)).map(String::as_str).collect();
        if !new.is_empty() {
            return Err(format!("Only the user can open {} to visitors: in EnvKit, Site → Share online → What visitors can open.", new.join(", ")));
        }
        req["allow"] = json!(allow);
    }
    // A list that names nobody (",") keeps the saved one, like a missing one.
    if let Some(mail) = comma_list(a, "allowed_mail").filter(|m| !m.is_empty()) {
        narrower_mail(&site.share_allowed_mail, &mail)?;
        req["allowedMail"] = json!(mail);
    }
    if !site.share_allowed_mail.is_empty() && req["provider"] != "cloudflare" {
        return Err("The user lets only certain email addresses into this site's share, and only a Cloudflare quick tunnel checks them. Use provider \"cloudflare\", or ask the user to share the site in EnvKit.".into());
    }
    Ok(())
}

const SAVED_PASSWORD: &str = "The share asks for the password saved for this site. The user finds it in EnvKit, Site → Share online.";

/// Whether a share has a login and for which user, without the password.
fn login_in_words(auth: Option<&Value>, out: &mut Value) {
    out["passwordProtected"] = json!(auth.is_some());
    if let Some(a) = auth {
        out["user"] = a["user"].clone();
        out["passwordNote"] = json!(SAVED_PASSWORD);
    }
}

/// share_status: what the window's share.state says, for an assistant.
fn without_passwords(mut states: Value) -> Value {
    for s in states.as_array_mut().into_iter().flatten() {
        if let Some(o) = s.as_object_mut() {
            let auth = o.remove("auth");
            if let Some(list) = o.remove("allowedMail") {
                o.insert("allowedMailCount".into(), json!(list.as_array().map(Vec::len)));
            }
            login_in_words(auth.as_ref(), s);
        }
    }
    states
}

pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let data = engine.data.root().to_path_buf();
    match name {
        "share.getAuth" => {
            let site = str_param(&params, "name")?;
            Ok(share_auth(&engine.data.config_file().with_file_name("sites.json"), site))
        }
        "share.check" => {
            let c = check(engine, str_param(&params, "name")?).await.map_err(failed)?;
            serde_json::to_value(c).map_err(|e| failed(e.to_string()))
        }
        "share.start" => {
            let site = str_param(&params, "name")?.to_string();
            let req = params.get("request").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
            start(engine, &site, &req).await
        }
        "share.stop" => {
            let site = params.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string);
            stop(engine, site.as_deref()).await;
            Ok(Value::Null)
        }
        "share.state" => Ok(engine.shares.states()),
        "share.resumeNotices" => Ok(resume::notices()),
        "share.resumeDismiss" => {
            resume::clear_notice(str_param(&params, "name")?);
            engine.shares.notify();
            Ok(Value::Null)
        }
        "share.claimName" => {
            let sub = str_param(&params, "subdomain")?.to_string();
            let check = crate::sharing::share::check_subdomain(&sub).ok_or_else(|| failed(crate::sharing::share::bad_subdomain(&sub)))?;
            blocking(move || crate::sharing::share::claim_name(&data, &check)).await?.map_err(failed)
        }
        "share.ownDomain.connect" => {
            let token = str_param(&params, "token")?.to_string();
            blocking(move || crate::sharing::share::own_domain_connect(&data, &token)).await?.map_err(failed)
        }
        "share.ownDomain.zones" => blocking(move || crate::sharing::share::own_domain_zones(&data)).await?.map_err(failed),
        "share_site" => {
            let site = str_param(&params, "name")?.to_string();
            let mut req = request_from_args(&params).map_err(failed)?;
            let mut saved_login = false;
            if let Some(s) = engine.config.get().sites.iter().find(|s| s.name == site) {
                assistant_limits(s, &params, &mut req).map_err(failed)?;
                saved_login = s.share_auth.is_some();
            }
            let _admitted = crate::sharing::share_assistant::admit(engine, &site, &req).await?;
            let mut st = start(engine, &site, &req).await?;
            with_opened(engine, &mut st).await;
            let mut out = json!({ "started": true, "provider": st["provider"], "url": st["url"], "hostname": st["hostname"], "subdomain": st["subdomain"], "status": st["status"], "expiresAt": st["expiresAt"], "warnings": st["warnings"], "warningFiles": st["warningFiles"] });
            // A login made for this share, or the password the caller gave itself. The user's own
            // stays with the user.
            let auth = st.get("auth");
            match auth.filter(|a| !saved_login || (a["password"].is_string() && a["password"] == req["auth"]["password"])) {
                Some(a) => out["auth"] = a.clone(),
                None => login_in_words(auth, &mut out),
            }
            if let Some(n) = st["allowedMail"].as_array().map(Vec::len) {
                out["allowedMailCount"] = json!(n);
            }
            Ok(out)
        }
        "stop_share" => {
            let site = params.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string);
            stop(engine, site.as_deref()).await;
            Ok(with_cleanup(json!({ "stopped": true }), &crate::sharing::share::own_domain_status(engine.data.root()), false))
        }
        "share_status" => {
            let mut states = without_passwords(engine.shares.states());
            for s in states.as_array_mut().into_iter().flatten() {
                with_opened(engine, s).await;
            }
            Ok(json!({ "shares": states }))
        }
        "share_domains" => {
            let st = crate::sharing::share::own_domain_status(&data);
            let domains: Vec<Value> = if st["connected"] == true {
                let data = data.clone();
                blocking(move || crate::sharing::share::own_domain_zones(&data)).await?.map_err(failed)?.as_array().cloned().unwrap_or_default().iter().map(|z| z["name"].clone()).collect()
            } else {
                vec![]
            };
            // A token Cloudflare just refused shows here as not connected.
            let connected = crate::sharing::share::own_domain_status(&data)["connected"].clone();
            Ok(with_cleanup(json!({ "connected": connected, "domains": domains }), &st, true))
        }
        _ => Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler"))),
    }
}

/// getShareAuth: the record's `share_auth` {user, password}; null when absent or malformed.
pub fn share_auth(sites_json: &std::path::Path, site: &str) -> Value {
    let Ok(text) = std::fs::read_to_string(sites_json) else { return Value::Null };
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text) else { return Value::Null };
    let Some(auth) = list.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(site)).and_then(|r| r.get("share_auth")) else { return Value::Null };
    match (auth.get("user").and_then(Value::as_str), auth.get("password").and_then(Value::as_str)) {
        (Some(user), Some(password)) => json!({ "user": user, "password": password }),
        _ => Value::Null,
    }
}

const PROVIDERS: &[&str] = &["envkit", "cloudflare", "own-domain"];

/// parseShareProvider: absent → envkit; an unknown id is refused, never silently replaced.
fn parse_provider(v: Option<&Value>) -> Result<&'static str, String> {
    let raw = match v {
        None | Some(Value::Null) => return Ok("envkit"),
        Some(Value::String(s)) if s.is_empty() => return Ok("envkit"),
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(other) => other.to_string(),
    };
    PROVIDERS.iter().copied().find(|p| *p == raw).ok_or_else(|| {
        let shown = v.and_then(Value::as_str).map(str::to_string).unwrap_or(raw);
        format!("Unknown share provider \"{shown}\". Use one of: {}.", PROVIDERS.join(", "))
    })
}

fn text<'a>(req: &'a Value, k: &str) -> Option<&'a str> {
    req.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

/// A list of a start request, trimmed and without doubles. None: the request doesn't name it, so
/// what is saved stays.
fn list(req: &Value, k: &str) -> Result<Option<Vec<String>>, String> {
    let Some(v) = req.get(k).filter(|v| !v.is_null()) else { return Ok(None) };
    let texts: Option<Vec<&str>> = v.as_array().map(|a| a.iter().map(Value::as_str).collect()).unwrap_or_default();
    let mut out: Vec<String> = vec![];
    for t in texts.ok_or_else(|| format!("{k} must be a list of texts."))? {
        let t = t.trim().to_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(Some(out))
}

/// assertShareRequestSupported: refuse what the provider can't honour before anything starts.
fn assert_supported(provider: &str, req: &Value) -> Result<(), String> {
    let until_stopped = provider != "envkit";
    // The window offers 1, 6 and 24 hours; a share that comes back after an update asks for what is
    // left of its time.
    if let Some(h) = req.get("durationHours").filter(|v| !v.is_null()) {
        let ok = h.as_f64().is_some_and(|h| (h > 0.0 && h <= 24.0) || (until_stopped && h == 0.0));
        if !ok {
            return Err(if until_stopped {
                "A share can run for 1, 6 or 24 hours, or until it is stopped (0).".into()
            } else {
                "EnvKit Share can run for 1, 6 or 24 hours. Use Your own domain or a Cloudflare quick tunnel for a share with no end.".into()
            });
        }
    }
    if provider == "cloudflare" && req.pointer("/auth/enabled") == Some(&Value::Bool(true)) {
        return Err("Cloudflare quick tunnels can't be password-protected. Use EnvKit Share for a password, or share without one.".into());
    }
    if provider != "cloudflare" && list(req, "allowedMail")?.is_some_and(|m| !m.is_empty()) {
        return Err(MAIL_QUICK_ONLY.into());
    }
    if provider != "envkit" && text(req, "subdomain").is_some() {
        return Err(if provider == "own-domain" {
            "Your own domain takes a hostname, not an envkit.net subdomain.".into()
        } else {
            "Cloudflare quick tunnels can't use a chosen subdomain — they always get a random trycloudflare.com address. Use EnvKit Share for a name of your own.".into()
        });
    }
    if provider != "own-domain" && text(req, "hostname").is_some() {
        return Err("Only Your own domain takes a hostname.".into());
    }
    Ok(())
}

/// shareStartRequestFromArgs: the MCP arguments as a start request, validated up front.
fn request_from_args(a: &Value) -> Result<Value, String> {
    let provider = parse_provider(a.get("provider"))?;
    let hostname = text(a, "hostname");
    if hostname.is_some() && provider != "own-domain" {
        return Err("hostname is only for provider \"own-domain\". Use subdomain for EnvKit Share.".into());
    }
    let mut req = json!({ "provider": provider });
    if let Some(s) = text(a, "subdomain") {
        req["subdomain"] = json!(s);
    }
    if let Some(h) = hostname {
        req["hostname"] = json!(h);
    }
    if let Some(d) = a.get("duration_hours").filter(|v| !v.is_null()) {
        req["durationHours"] = json!(d.as_f64().or_else(|| d.as_str().and_then(|s| s.parse().ok())).unwrap_or(f64::NAN));
    }
    if let Some(auth) = crate::sharing::share_auth::request_from_args(a) {
        req["auth"] = auth;
    }
    assert_supported(provider, &req)?;
    Ok(req)
}

/// shareLifetimeMs: what EnvKit has to time itself. None for EnvKit Share's 24 hours (the
/// broker's lease ends it) and for "until stopped".
fn lifetime(provider: &str, req: &Value) -> Option<Duration> {
    let hours = req.get("durationHours").and_then(Value::as_f64).unwrap_or(if provider == "envkit" { 24.0 } else { 0.0 });
    (hours != 0.0 && !(provider == "envkit" && hours == 24.0)).then(|| Duration::from_secs_f64(hours * 3600.0))
}

/// shareSiteRefusal: a share no vhost answers for would land on EnvKit's local overview.
fn site_refusal(data: &crate::base::paths::DataDir, site: &crate::settings::config::Site, provider: &str) -> Option<String> {
    if let Some(why) = crate::settings::site_root::Rule::new(data.root()).site(site) {
        return Some(why);
    }
    if site.disabled {
        return Some("This site is disabled, so no vhost answers for it and a shared link would open EnvKit's local overview instead. Enable the site, then share it.".into());
    }
    if !site.custom_config {
        // Which addresses to hide is in the project's files (a vhost of your own hides what it hides).
        return crate::sharing::share_tools::unreadable(site).map(|p| format!("EnvKit can't read {}, so it doesn't know which developer pages to hide from visitors. Check that it is there and that no other program holds it, then share again.", p.display()));
    }
    match provider {
        "own-domain" => Some("This site uses Custom config (a vhost you own), which Your own domain does not support yet. Turn off Custom config for this site, or use EnvKit Share and add its address to your vhost.".into()),
        "envkit" => None,
        _ => Some("This site uses Custom config (a vhost you own), and a Cloudflare quick tunnel gets a new random address every time, which that vhost can't answer for — visitors would land on EnvKit's local overview. Turn off Custom config for this site, or use EnvKit Share and add its address to your vhost.".into()),
    }
}

/// shareUnreachableReason: why a share of `name` through `provider` for public `host` would reach
/// no vhost, judged on the site as it is now (and, for EnvKit Share, as it will be once the
/// name is stored).
fn unreachable(engine: &Engine, name: &str, provider: &str, host: &str) -> Result<(), String> {
    let cfg = engine.config.get();
    let Some(site) = cfg.sites.iter().find(|s| s.name == name) else {
        return Err("Site not found: it was removed, or its folder is gone.".into());
    };
    if let Some(r) = site_refusal(&engine.data, site, provider) {
        return Err(r);
    }
    // Another site's Custom config vhost already declares this share host: Caddy would refuse
    // the address twice (the inactive Caddyfile too, so this holds on every web server).
    if !host.is_empty() {
        if let Some(why) = crate::services::caddy::custom_claim(&cfg, &engine.data, host, Some(name)) {
            return Err(why);
        }
    }
    if provider == "own-domain" && !host.is_empty() {
        return own_host_clash(&cfg, site, host);
    }
    if provider != "envkit" || host.is_empty() {
        return Ok(());
    }
    if site.custom_config {
        // A Custom config vhost is the user's: it answers for the share host only if it says so.
        let unit = crate::services::web_server::unit(&cfg.web_server);
        let text = match unit {
            "nginx" => std::fs::read_to_string(crate::services::render::custom_vhost_path(&engine.data, name)).unwrap_or_default(),
            "apache" => std::fs::read_to_string(crate::services::apache::custom_dir(&engine.data).join(format!("{name}.conf"))).unwrap_or_default(),
            "caddy" => std::fs::read_to_string(crate::services::caddy::custom_vhost_path(&engine.data, crate::services::caddy::Engine::Caddy, name)).unwrap_or_default(),
            "frankenphp" => std::fs::read_to_string(crate::services::caddy::custom_vhost_path(&engine.data, crate::services::caddy::Engine::FrankenPhp, name)).unwrap_or_default(),
            _ => String::new(),
        };
        let (answers, place) = match unit {
            "nginx" => (nginx_server_names(&text).iter().any(|n| host_matches(n, host, unit)), "its server_name"),
            "apache" => (apache_host_names(&text).iter().any(|n| host_matches(n, host, unit)), "a ServerAlias line"),
            _ => (caddy_site_hosts(&text).iter().any(|n| host_matches(n, host, unit)), "its site block's address line"),
        };
        if !answers {
            return Err(format!("This site uses Custom config (a vhost you own), and that vhost doesn't answer for {host} — visitors would land on EnvKit's local overview. Add {host} to {place}, or turn off Custom config for this site."));
        }
    }
    Ok(())
}

/// ownHostClash: a site already answers for that name locally (two blocks claiming one name).
fn own_host_clash(cfg: &crate::settings::config::Config, site: &crate::settings::config::Site, host: &str) -> Result<(), String> {
    let wanted = host.to_lowercase();
    let clash = cfg.sites.iter().find(|s| {
        let mut hosts = s.hostnames(&cfg.tld);
        if s.name != site.name {
            hosts.extend(crate::services::render::public_share_hosts(s));
        }
        hosts.iter().any(|h| h.to_lowercase() == wanted)
    });
    match clash {
        Some(c) => Err(format!("Your own domain: the site \"{}\" already answers for {host} on this computer. Pick another name.", c.name)),
        None => Ok(()),
    }
}

/// share-eligibility.ts hostMatches.
fn host_matches(name: &str, host: &str, server: &str) -> bool {
    let (name, host) = (name.to_lowercase(), host.trim().to_lowercase());
    if name == host {
        return true;
    }
    match server {
        "nginx" => {
            if name.starts_with('~') {
                false
            } else if let Some(rest) = name.strip_prefix('*') {
                host.ends_with(rest)
            } else if let Some(rest) = name.strip_prefix('.') {
                host == rest || host.ends_with(&name)
            } else if let Some(rest) = name.strip_suffix('*') {
                host.starts_with(rest)
            } else {
                false
            }
        }
        "apache" => {
            if !name.contains(['*', '?']) {
                return false;
            }
            let glob = regex::escape(&name).replace("\\*", ".*").replace("\\?", ".");
            regex::Regex::new(&format!("^{glob}$")).is_ok_and(|re| re.is_match(&host))
        }
        // Caddy / FrankenPHP: `*` stands for exactly one label.
        _ => match name.strip_prefix("*.") {
            Some(rest) => host.strip_suffix(rest).and_then(|h| h.strip_suffix('.')).is_some_and(|label| !label.is_empty() && !label.contains('.')),
            None => false,
        },
    }
}

/// The hosts a Caddy vhost's site blocks answer for (share-eligibility.ts caddySiteAddresses).
fn caddy_site_hosts(text: &str) -> Vec<String> {
    crate::services::caddy::site_address_keys(text).iter().filter_map(|a| crate::services::caddy::address_host(a)).collect()
}

/// nginxServerNames: every `server_name` argument, quotes and comments understood.
fn nginx_server_names(text: &str) -> Vec<String> {
    let (mut names, mut statement, mut token, mut quote): (Vec<String>, Vec<String>, String, Option<char>) = (vec![], vec![], String::new(), None);
    let mut chars = text.chars().peekable();
    let end_token = |statement: &mut Vec<String>, token: &mut String| {
        if !token.is_empty() {
            statement.push(std::mem::take(token));
        }
    };
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' {
                if let Some(n) = chars.next() {
                    token.push(n);
                }
            } else if ch == q {
                quote = None;
            } else {
                token.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '#' => {
                end_token(&mut statement, &mut token);
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            ';' | '{' | '}' => {
                end_token(&mut statement, &mut token);
                if statement.first().map(String::as_str) == Some("server_name") {
                    names.extend(statement.drain(1..));
                }
                statement.clear();
            }
            c if c.is_whitespace() => end_token(&mut statement, &mut token),
            c => token.push(c),
        }
    }
    names
}

/// apacheHostNames: ServerName (first value, scheme and port dropped) and every ServerAlias.
fn apache_host_names(text: &str) -> Vec<String> {
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut names = vec![];
    for raw in joined.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let d = parts.next().unwrap_or_default().to_lowercase();
        if d != "servername" && d != "serveralias" {
            continue;
        }
        let values: Vec<&str> = parts.take_while(|a| !a.starts_with('#')).collect();
        let take = if d == "servername" { values.len().min(1) } else { values.len() };
        for v in &values[..take] {
            let v = v.split_once("://").map(|(_, r)| r).unwrap_or(v);
            let v = match v.rsplit_once(':') {
                Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => h,
                _ => v,
            };
            names.push(v.to_string());
        }
    }
    names
}

/// The HTTPS port the selected web server listens on (webServerPorts ssl_port).
fn share_origin_port(cfg: &crate::settings::config::Config) -> u16 {
    match crate::services::web_server::unit(&cfg.web_server) {
        "caddy" => cfg.ports.caddy_https,
        "apache" => cfg.ports.apache_https,
        "frankenphp" => cfg.ports.frankenphp_https,
        _ => cfg.ports.https,
    }
}

/// stopUnreachableShares (orchestrator.ts): run on every apply, before the web server reloads. A
/// share whose site was removed or disabled, re-shared under another name, switched to a Custom
/// config vhost that doesn't name its host, or whose web server's HTTPS port changed reaches no
/// vhost any more (or, for a removed site, whichever block answers by default, with no
/// password): it leaves service now, its Vite hot file goes back, and the teardown runs behind
/// the reload. It stays on the Share panel, stopped with the reason, unless its site is gone.
pub async fn stop_unreachable(engine: &Engine) {
    let cfg = engine.config.get();
    let over: std::cell::RefCell<Vec<crate::settings::config::Site>> = Default::default();
    end_unreachable(engine, &cfg, &over);
    // A site that left the config by another way (sites.json edited by hand): its watch says
    // where its folder is.
    let mut over = over.into_inner();
    over.extend(engine.vite_watched(|name| !cfg.sites.iter().any(|s| s.name == name)));
    if !over.is_empty() {
        engine.vite_leave(&over).await;
    }
}

fn end_unreachable(engine: &Engine, cfg: &crate::settings::config::Config, over: &std::cell::RefCell<Vec<crate::settings::config::Site>>) {
    let wanted_port = share_origin_port(cfg);
    let providers: std::collections::HashMap<String, &'static str> = engine.shares.sites().into_iter().filter_map(|s| engine.shares.provider_of(&s).map(|p| (s, p))).collect();
    engine.shares.end_where(|name, host, origin_port, ended| {
        let site = cfg.sites.iter().find(|s| s.name == name);
        if ended {
            return site.is_none().then(|| (String::new(), false));
        }
        let provider = providers.get(name).copied().unwrap_or("envkit");
        let reason = unreachable(engine, name, provider, host).err().or_else(|| {
            let site = site?;
            if provider == "envkit" && !host.is_empty() && !crate::services::render::public_share_hosts(site).iter().any(|h| h.eq_ignore_ascii_case(host)) {
                let now = site.share_subdomain.as_deref().filter(|s| !s.is_empty()).map(crate::sharing::share::share_hostname);
                return Some(format!("This site is now shared as {}, not {host}.", now.as_deref().unwrap_or("nothing")));
            }
            // shareOriginMismatch: the tunnel forwards to the port it started with.
            (origin_port != 0 && origin_port != wanted_port)
                .then(|| format!("The web server now listens for HTTPS on port {wanted_port}, not {origin_port}, so the tunnel reached nothing. Share the site again."))
        })?;
        tracing::warn!("share: stopping {name}'s share — {reason}");
        over.borrow_mut().extend(site.cloned());
        Some((format!("The share was stopped. {reason}").trim().to_string(), site.is_some()))
    });
}

/// A start that failed. The window offers to build the files for its own code.
fn start_failed(m: String) -> OpError {
    let code = if m.contains(crate::sharing::share_vite::NEEDS_BUILD) { "share_needs_build" } else { "FAILED" };
    OpError::new(code, m)
}

/// Only a quick tunnel's client checks the email addresses: with a list, any other provider's
/// share would look closed and be open.
const MAIL_QUICK_ONLY: &str = "The email list works with a Cloudflare quick tunnel. Here, use a password.";

/// startSiteShare.
pub async fn start(engine: &Arc<Engine>, name: &str, req: &Value) -> Result<Value, OpError> {
    start_share(engine, name, req).await.map_err(start_failed)
}

/// Readies the site's Vite for a share on `host` (share_vite). True when the share block has to be
/// rendered again.
async fn enter_vite(engine: &Arc<Engine>, site: &crate::settings::config::Site, host: &str, still: impl Fn() -> Result<(), String>) -> Result<bool, String> {
    let entered = engine.vite_enter(site, host).map_err(|r| r.to_string())?;
    // Stopped in this moment: that stop found nothing to put back yet.
    if let Err(e) = still() {
        engine.vite_leave(std::slice::from_ref(site)).await;
        return Err(e);
    }
    if entered == crate::sharing::share_vite::Entered::Pointed {
        tracing::info!("share: routing the Vite dev server of {} through {host}", site.name);
    }
    Ok(entered == crate::sharing::share_vite::Entered::Pointed)
}

async fn start_share(engine: &Arc<Engine>, name: &str, req: &Value) -> Result<Value, String> {
    let provider = parse_provider(req.get("provider"))?;
    assert_supported(provider, req)?;
    let cfg = engine.config.get();
    let site = cfg.sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site not found: {name}"))?;
    let (allow, mail) = (list(req, "allow")?, list(req, "allowedMail")?);
    // The addresses this share lets in; none: everybody. The saved list counts like a sent one.
    let allowed_mail = crate::sharing::share_tunnel::mail_list(mail.as_ref().unwrap_or(&site.share_allowed_mail))?;
    if !allowed_mail.is_empty() && provider != "cloudflare" {
        return Err(MAIL_QUICK_ONLY.into());
    }
    let mut checked = site.clone();
    if let Some(allow) = &allow {
        checked.share_allow = allow.clone();
    }
    let data = engine.data.clone();
    let refused = tokio::task::spawn_blocking(move || site_refusal(&data, &checked, provider).or_else(|| crate::sharing::share_vite::needs_build(&checked).map(|r| r.to_string())));
    if let Some(r) = refused.await.map_err(|e| e.to_string())? {
        return Err(r);
    }
    // An asleep site answers its share host with the asleep page: sharing is a visit.
    if site.asleep {
        if let Err(e) = engine.wake_site(name, None).await {
            if engine.config.get().sites.iter().any(|s| s.name == name && s.asleep) {
                return Err(e);
            }
            tracing::warn!("share {name}: woke the site, but: {e}");
        }
    }
    // One share per site. Re-sharing through EnvKit Share keeps its own path (the tunnel is
    // replaced, the vhost keeps its host); anything involving an ephemeral tunnel stops the old
    // share first, so its host leaves the vhost and the Vite hot file goes back.
    if engine.shares.provider_of(name).is_some_and(|p| !(p == "envkit" && provider == "envkit")) {
        stop(engine, Some(name)).await;
    }
    // Before a name is claimed or a tunnel exists, so no visitor meets the old lists.
    engine.set_share_allow(name, allow, mail.map(|_| allowed_mail.clone())).await?;
    let was_shared = engine.shares.is_sharing(name);
    let token = engine.shares.start_token(name);
    // While this start runs, an old tunnel that gives up leaves the site to it.
    let starting = engine.shares.starting(name);
    let lifetime = lifetime(provider, req);
    let checked = check(engine, name).await.unwrap_or_default();
    let shown = crate::sharing::share_tunnel::Shown { warnings: checked.warnings, warning_files: checked.warning_files, allowed_mail };
    let r = match provider {
        "cloudflare" => start_quick(engine, name, &token, lifetime, shown).await,
        "own-domain" => start_own_domain(engine, name, req, &token, lifetime, shown).await,
        _ => start_envkit(engine, name, req, &token, lifetime, shown).await,
    };
    drop(starting);
    match &r {
        Ok(state) => {
            resume::remember(engine.data.root(), resume::Entry::of(name, provider, state, req, lifetime));
            if resume::clear_notice(name) {
                engine.shares.notify();
            }
            // Vite may have started while the tunnel came up.
            engine.vite_look(name);
            // It ended again before this was through (its end left the site to this start).
            if !engine.shares.is_sharing(name) {
                on_ended_job(engine, name, Some(token))().await;
            }
        }
        Err(_) => {
            // The old share ended while this one was coming up: not to bring back at a launch.
            if was_shared && !engine.shares.is_sharing(name) && engine.shares.still_wanted(&token).is_ok() {
                resume::forget(engine.data.root(), Some(name));
            }
            after_failed_start(engine, name, &token, provider != "envkit" || was_shared).await
        }
    }
    r
}

/// What an assistant hears about the names whose tunnel and DNS record are still in the user's
/// Cloudflare account: `pendingCleanup` (`always`: also when it is empty), and `cleanupUnknown`
/// with the reason when EnvKit's own list of them can't be read.
fn with_cleanup(mut answer: Value, own_domain: &Value, always: bool) -> Value {
    let pending: Vec<Value> = own_domain["pending"].as_array().map(|all| all.iter().map(|p| p["hostname"].clone()).collect()).unwrap_or_default();
    if always || !pending.is_empty() {
        answer["pendingCleanup"] = json!(pending);
    }
    if let Some(e) = own_domain.get("error") {
        answer["cleanupUnknown"] = e.clone();
    }
    answer
}

/// afterFailedShareStart: only the site's NEWEST start may touch its hot file or re-render. It
/// hands the hot file back, and takes an ephemeral host off the vhost, when no share is left.
/// The overlay has already dropped a failed ephemeral start's host (Electron reads a site list
/// that still has it), so any failed quick / own-domain start re-renders.
async fn after_failed_start(engine: &Arc<Engine>, name: &str, token: &crate::sharing::share_tunnel::StartToken, ephemeral: bool) {
    if engine.shares.still_wanted(token).is_err() {
        return;
    }
    if engine.shares.is_sharing(name) {
        follow_saved_lists(engine, name).await;
        // It may have ended meanwhile, and left the rest to this start.
        if engine.shares.is_sharing(name) {
            return;
        }
    }
    let Some(site) = engine.config.get().sites.into_iter().find(|s| s.name == name) else { return };
    let restored = engine.vite_leave(&[site]).await;
    if restored || ephemeral {
        rerender(engine).await;
    }
}

/// A new start of a shared site failed after its lists were saved: the share that goes on is
/// rendered by them, so its Vite follows them as well.
async fn follow_saved_lists(engine: &Arc<Engine>, name: &str) {
    let host = engine.vite_host(name);
    let Some(site) = engine.config.get().sites.into_iter().find(|s| s.name == name).filter(|_| !host.is_empty()) else { return };
    match engine.vite_enter(&site, &host) {
        Ok(_) => rerender(engine).await,
        Err(crate::sharing::share_vite::Refused::NeedsBuild { .. }) => end_without_build(engine, name).await,
        Err(e) => tracing::warn!("share: {name}: {e}"),
    }
}

/// Vite was started while the site is shared, visitors may not use it, and there are no built
/// files (share_vite's watch). Pages can print only one address, so visitors and the developer
/// can't both have a working one: the developer keeps Vite and the share ends, with the text a
/// start would have been refused with. One that is still coming up fails with it.
pub(crate) async fn end_without_build(engine: &Arc<Engine>, name: &str) {
    let Some(site) = engine.config.get().sites.into_iter().find(|s| s.name == name) else { return };
    // Not listed yet: the start looks again when it is through.
    if !engine.shares.is_sharing(name) {
        return;
    }
    let Some(why) = crate::engine::blocking(|| crate::sharing::share_vite::needs_build(&site)) else { return };
    tracing::warn!("share: stopping {name}'s share — {why}");
    engine.shares.end_where(|n, _, _, ended| (n == name && !ended).then(|| (format!("The share was stopped. {why}"), true)));
    resume::forget(engine.data.root(), Some(name));
    engine.vite_leave(&[site]).await;
    rerender(engine).await;
}

/// Render and reload after a share's host left (rerenderAfterShareEnded). Best-effort.
async fn rerender(engine: &Arc<Engine>) {
    engine.shares.sync_hosts();
    if let Err(e) = Box::pin(engine.apply_all()).await {
        tracing::warn!("share: re-render after the share ended failed: {e}");
    }
}

/// dropEndedShareHost: a share that ended by itself hands its hot file back and leaves the vhost.
fn on_ended_job(engine: &Arc<Engine>, name: &str, token: Option<crate::sharing::share_tunnel::StartToken>) -> crate::sharing::share_tunnel::Job {
    let (engine, name) = (engine.clone(), name.to_string());
    Box::new(move || {
        Box::pin(async move {
            // A newer start (or a Stop, or quit) owns the site's share by now.
            if engine.shares.is_sharing(&name) || engine.shares.is_starting(&name) || token.is_some_and(|t| engine.shares.still_wanted(&t).is_err()) {
                return;
            }
            // Its time ran out, or its tunnel gave up: nothing to bring back at the next launch.
            resume::forget(engine.data.root(), Some(&name));
            if let Some(site) = engine.config.get().sites.into_iter().find(|s| s.name == name) {
                engine.vite_leave(&[site]).await;
            }
            rerender(&engine).await;
        })
    })
}

/// The Laravel proxy trust and WordPress mu-plugin every provider sets up first.
fn prepare_framework(site: &crate::settings::config::Site) {
    // Trust the tunnel's proxy so shared URLs keep the https scheme and public host.
    if site.framework() == "laravel" {
        if let Some(note) = crate::sites::octane::ensure_trusted_proxies(&site.app_dir()) {
            tracing::info!("share: {note}");
        }
    }
    // Hides PHP's errors from visitors as well, so it goes by the files.
    if site.framework() == "wordpress" || crate::sharing::share_apps::find(site).is_ok_and(|a| a.wordpress) {
        let served = site.served_dir();
        let doc = served.strip_prefix(&site.root).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let doc = if site.doc_root.trim().is_empty() { &doc } else { &site.doc_root };
        if let Some(note) = crate::sharing::wordpress_share::ensure_mu_plugin(&site.root, doc) {
            tracing::info!("share: {note}");
        }
    }
}

async fn tunnel_client(engine: &Arc<Engine>, need: Need) -> Result<std::path::PathBuf, String> {
    let d = engine.data.clone();
    tokio::task::spawn_blocking(move || crate::sharing::share_tunnel::ensure_cloudflared(&d, need)).await.map_err(|e| e.to_string())?.map_err(|e| match need {
        Need::Any => format!("Couldn't set up the tunnel client ({e}). Check your internet connection."),
        Need::AllowedMail => format!("The email list needs a newer tunnel client. EnvKit could not download it: {}. Nothing was shared.", e.trim_end_matches('.')),
    })
}

async fn start_envkit(engine: &Arc<Engine>, name: &str, req: &Value, token: &crate::sharing::share_tunnel::StartToken, max_lifetime: Option<Duration>, shown: crate::sharing::share_tunnel::Shown) -> Result<Value, String> {
    let site = engine.config.get().sites.into_iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
    let wanted = text(req, "subdomain").map(|s| s.trim().to_string()).or_else(|| site.share_subdomain.clone()).unwrap_or_else(|| crate::sharing::share::suggest_subdomain(&site.name));
    let sub = crate::sharing::share::check_subdomain(&wanted).ok_or_else(|| crate::sharing::share::bad_subdomain(&wanted))?;
    // Another site already answers for this name locally.
    if let Some(clash) = engine.config.get().sites.iter().find(|s| s.name != name && s.share_subdomain.as_deref() == Some(sub.as_str())) {
        return Err(format!("\"{sub}\" is already used by the site \"{}\". Pick a different subdomain.", clash.name));
    }
    let host = crate::sharing::share::share_hostname(&sub);
    unreachable(engine, name, "envkit", &host)?;
    let still = || engine.shares.still_wanted(token).and_then(|_| unreachable(engine, name, "envkit", &host));

    // The login: `auth` omitted keeps what the site had. Resolved (and hashed) before anything
    // is spent on the broker, so a bad username/password fails fast.
    let auth = crate::sharing::share_auth::resolve(site.share_auth.as_ref(), req.get("auth"))?;
    crate::sharing::share_auth::assert_supported(site.custom_config, auth.as_ref())?;
    prepare_framework(&site);

    // Reserve the name before spending anything else on it.
    let (data, claim) = (engine.data.root().to_path_buf(), sub.clone());
    tokio::task::spawn_blocking(move || crate::sharing::share::claim_name(&data, &claim)).await.map_err(|e| e.to_string())??;
    still()?;
    // Route the public hostname to THIS site.
    engine.set_share_host(name, &sub, auth.clone()).await?;
    still()?;
    // A Vite dev server that runs writes its LOCAL origin into public/hot: parked, or pointed at
    // the public origin and re-rendered so the share block proxies Vite's paths.
    if enter_vite(engine, &site, &host, still).await? {
        Box::pin(engine.apply_all()).await?;
    }
    let exe = tunnel_client(engine, Need::Any).await?;
    still()?;
    let port = engine.ensure_share_origin(&site).await?;
    still()?;
    let on_ended = Some(on_ended_job(engine, name, None));
    let state = engine
        .shares
        .start(crate::sharing::share_tunnel::EnvkitStart { site: name.to_string(), subdomain: sub, local_port: port, exe, auth, shown, max_lifetime, on_ended }, still)
        .await?;
    // The broker's DNS record exists now: a negative lookup cached during setup must go.
    let _ = tokio::task::spawn_blocking(crate::os::dns_status::flush_background).await;
    Ok(state)
}

/// Cloudflare quick tunnel: no account, no broker, a random `https://<words>.trycloudflare.com`
/// that lives as long as the process. The vhost is updated once cloudflared prints the host
/// (re-rendered with it), and the share is live only after that and the edge connection. No
/// password, no hosts entry, no certificate name: the host is random and dies with the process.
async fn start_quick(engine: &Arc<Engine>, name: &str, token: &crate::sharing::share_tunnel::StartToken, max_lifetime: Option<Duration>, shown: crate::sharing::share_tunnel::Shown) -> Result<Value, String> {
    let site = engine.config.get().sites.into_iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
    let still = || engine.shares.still_wanted(token).and_then(|_| unreachable(engine, name, "cloudflare", ""));
    prepare_framework(&site);
    let exe = tunnel_client(engine, if shown.allowed_mail.is_empty() { Need::Any } else { Need::AllowedMail }).await?;
    still()?;
    let port = engine.ensure_share_origin(&site).await?;
    still()?;
    let mail_only = !shown.allowed_mail.is_empty();
    let config = if mail_only { crate::sharing::share_tunnel::write_mail_tunnel_config(&engine.data, name, &shown.allowed_mail)? } else { crate::sharing::share_tunnel::write_quick_tunnel_config(&engine.data)? };
    let start = crate::sharing::share_tunnel::EphemeralStart {
        site: name.to_string(),
        spec: crate::sharing::share_tunnel::EphemeralSpec::quick(exe, &config, port, &site.hostname(&engine.config.get().tld), mail_only),
        origin_port: port,
        auth: None,
        shown,
        max_lifetime,
        release: None,
        on_ended: Some(on_ended_job(engine, name, Some(token.clone()))),
    };
    let on_url = |host: String| async move {
        // Nothing is touched for a start that was stopped meanwhile (that stop already handed
        // the hot file back and rendered without this host).
        still()?;
        // The hot file first, so ONE render carries both the host and the Vite proxy.
        enter_vite(engine, &site, &host, still).await?;
        engine.shares.sync_hosts();
        Box::pin(engine.apply_all()).await?;
        tracing::info!("share: {name} is reachable at https://{host}");
        Ok(())
    };
    let started = engine.shares.start_ephemeral(start, still, on_url, || async { Ok(()) }).await;
    if mail_only {
        // cloudflared reads it once, when it starts.
        let _ = std::fs::remove_file(&config);
    }
    started
}

/// Your own domain: a tunnel and DNS record in the user's own Cloudflare account, no broker.
/// Nothing public exists until the tunnel is connected and the vhost answers: the DNS record is
/// the last step. Whatever ends the share releases the account side; daemon exit is the
/// exception (the next Retry or connect cleans up).
async fn start_own_domain(engine: &Arc<Engine>, name: &str, req: &Value, token: &crate::sharing::share_tunnel::StartToken, max_lifetime: Option<Duration>, shown: crate::sharing::share_tunnel::Shown) -> Result<Value, String> {
    let site = engine.config.get().sites.into_iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
    let hostname = text(req, "hostname").map(|h| h.trim().to_lowercase()).ok_or_else(|| "Your own domain: choose a name on your domain first.".to_string())?;
    let still = || engine.shares.still_wanted(token).and_then(|_| unreachable(engine, name, "own-domain", &hostname));
    still()?;
    let auth = crate::sharing::share_auth::resolve(site.share_auth.as_ref(), req.get("auth"))?;
    crate::sharing::share_auth::assert_supported(site.custom_config, auth.as_ref())?;
    prepare_framework(&site);
    let exe = tunnel_client(engine, Need::Any).await?;
    still()?;
    let port = engine.ensure_share_origin(&site).await?;
    still()?;
    // Rejects with nothing left behind, so a refused name can't disturb another site's share.
    let data = engine.data.root().to_path_buf();
    let prepared = {
        let (data, site_name, h) = (data.clone(), name.to_string(), hostname.clone());
        tokio::task::spawn_blocking(move || crate::sharing::share::own_domain_prepare(&data, &site_name, &h, port)).await.map_err(|e| e.to_string())??
    };
    let release_job = |data: std::path::PathBuf, host: String, tunnel: String| -> crate::sharing::share_tunnel::Job {
        Box::new(move || {
            Box::pin(async move {
                let _ = tokio::task::spawn_blocking(move || crate::sharing::share::own_domain_release(&data, &host, &tunnel)).await;
            })
        })
    };
    let r = async {
        still()?;
        // The password belongs to the site, as with EnvKit Share; the render in on_url reads it.
        if site.share_auth != auth {
            let a = auth.clone();
            engine.config.update_site(name, move |s| {
                s.share_auth = a;
                Ok(())
            }).map_err(|e| e.to_string())?;
        }
        still()?;
        let config = crate::sharing::share_tunnel::write_quick_tunnel_config(&engine.data)?;
        let start = crate::sharing::share_tunnel::EphemeralStart {
            site: name.to_string(),
            spec: crate::sharing::share_tunnel::EphemeralSpec::own_domain(exe, &config, prepared.url.clone(), prepared.run_token.clone()),
            origin_port: port,
            auth: auth.clone(),
            shown,
            max_lifetime,
            release: Some(release_job(data.clone(), hostname.clone(), prepared.tunnel_name.clone())),
            on_ended: Some(on_ended_job(engine, name, Some(token.clone()))),
        };
        let on_url = |host: String| async move {
            still()?;
            enter_vite(engine, &site, &host, still).await?;
            engine.shares.sync_hosts();
            Box::pin(engine.apply_all()).await.map(|_| ())
        };
        let on_connected = || {
            let (data, host, tunnel) = (data.clone(), hostname.clone(), prepared.tunnel_name.clone());
            async move { tokio::task::spawn_blocking(move || crate::sharing::share::own_domain_publish(&data, &host, &tunnel)).await.map_err(|e| e.to_string())? }
        };
        let state = engine.shares.start_ephemeral(start, still, on_url, on_connected).await?;
        let _ = tokio::task::spawn_blocking(crate::os::dns_status::flush_background).await;
        Ok::<Value, String>(state)
    }
    .await;
    if r.is_err() {
        release_job(data, hostname.clone(), prepared.tunnel_name.clone())().await;
    }
    r
}

/// stopSiteShare: one site's share, or every share. A start still preparing is cancelled too.
/// share.releaseName: the name goes back to the broker (shares.release_name), then leaves the
/// sites that kept it as their share name, so the next share doesn't ask for a released name.
pub async fn release_name(engine: &Arc<Engine>, subdomain: &str) -> Result<(), String> {
    let Some(name) = engine.shares.release_name(subdomain).await? else { return Ok(()) };
    // The name is released whatever happens here: a config that can't be re-rendered now
    // keeps the old host until the next share.
    if let Err(e) = engine.clear_share_host(&name).await {
        tracing::warn!("share: {name} was released, but its host stays on the site ({e})");
    }
    Ok(())
}

/// healStaleShareViteHot (orchestrator.ts): at launch, a Vite address a share left parked (the
/// daemon crashed or was ended while the site was shared) goes back to `public/hot`. It waits for
/// Vite's port, so it is a task of its own; a site shared by now is left alone.
pub async fn heal_stale_vite_hot(engine: &Engine) {
    let sites: Vec<_> = engine.config.get().sites.into_iter().filter(|s| !engine.shares.is_sharing(&s.name)).collect();
    if engine.vite_heal(&sites).await {
        tracing::info!("share: Vite's address is back in public/hot, left parked by a share that ended with EnvKit");
    }
}

pub async fn stop(engine: &Arc<Engine>, name: Option<&str>) {
    // Stopped on purpose: it doesn't come back at the next launch.
    resume::forget(engine.data.root(), name);
    engine.shares.cancel_pending(name);
    let affected: Vec<crate::settings::config::Site> = engine.config.get().sites.into_iter().filter(|s| name.is_none_or(|n| n == s.name)).collect();
    // An ephemeral host is on the vhost only while its tunnel runs: it leaves the render too.
    let had_ephemeral = affected.iter().any(|s| s.share_quick_host.is_some() || s.share_own_host.is_some());
    match name {
        Some(n) => {
            resume::clear_notice(n);
            engine.shares.stop(n).await
        }
        None => {
            resume::clear_all_notices();
            engine.shares.stop_all().await
        }
    }
    // Hand the Vite hot file back to local development (no-op when it was never rewritten).
    let restored = engine.vite_leave(&affected).await;
    if restored || had_ephemeral {
        rerender(engine).await;
    }
}

/// releaseSharesOnQuit: every shared site's Vite hot file back, then the tunnels killed.
pub async fn shutdown(engine: &Arc<Engine>) {
    // A start in flight has its watch before its share is listed.
    let mut shared = engine.vite_watched(|_| true);
    let listed = engine.shares.sites();
    let watched: Vec<String> = shared.iter().map(|s| s.name.clone()).collect();
    shared.extend(engine.config.get().sites.into_iter().filter(|s| listed.contains(&s.name) && !watched.contains(&s.name)));
    engine.shares.cancel_pending(None);
    tokio::join!(engine.vite_leave(&shared), engine.shares.shutdown());
}

/// Shares that come back after an update: every share still running when the engine stopped for
/// an update, until the user stops it or its time runs out (`<data>/share-resume.json`). Each
/// entry carries the EnvKit version it started on; a launch on another version is an update and
/// starts them again, a launch on the same one (a quit, a reboot) drops them (a site
/// going public again by itself after a reboot would surprise). EnvKit Share and Your own domain
/// come back on the same address;
/// a Cloudflare quick tunnel gets a new random one, as every start does.
pub mod resume {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde::{Deserialize, Serialize};
    use serde_json::{json, Value};

    /// EnvKit Share without its own time limit ends at the broker's 24 hours.
    const ENVKIT_SHARE_HOURS: u64 = 24;
    /// A share with less time left than this is not started again.
    const MIN_LEFT: Duration = Duration::from_secs(60);

    static LOCK: Mutex<()> = Mutex::new(());

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Entry {
        pub site: String,
        pub provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub subdomain: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hostname: Option<String>,
        /// The only email addresses it lets in. Sent again with the start, so it never comes back
        /// open to everybody, whatever happened to the site's own list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub allowed_mail: Vec<String>,
        /// Unix ms when it ends by itself; None: runs until stopped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expires_ms: Option<u64>,
        /// The EnvKit version the share started on.
        #[serde(default)]
        pub version: String,
    }

    /// This build's version (the workspace version).
    pub fn this_version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    pub(crate) fn now_ms() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }

    impl Entry {
        /// What a successful start leaves to bring back. `lifetime` None on EnvKit Share is the
        /// broker's 24 hours; on the Cloudflare providers it is "until I stop".
        pub fn of(site: &str, provider: &str, state: &Value, req: &Value, lifetime: Option<Duration>) -> Entry {
            let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let limit = match (provider, lifetime) {
                (_, Some(d)) => Some(d),
                ("envkit", None) => Some(Duration::from_secs(ENVKIT_SHARE_HOURS * 3600)),
                _ => None,
            };
            Entry {
                site: site.to_string(),
                provider: provider.to_string(),
                subdomain: if provider == "envkit" { text(&state["subdomain"]) } else { None },
                hostname: if provider == "own-domain" { text(&req["hostname"]).or_else(|| text(&state["hostname"])) } else { None },
                allowed_mail: state["allowedMail"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
                expires_ms: limit.map(|d| now_ms() + d.as_millis() as u64),
                version: this_version().to_string(),
            }
        }

        /// Whether this launch follows an update: the share started on another version.
        pub fn after_update(&self) -> bool {
            !self.version.is_empty() && self.version != this_version()
        }

        /// The share.start request that brings it back at `now`, or None when its time is up.
        pub fn request(&self, now: u64) -> Option<Value> {
            let hours = match self.expires_ms {
                Some(end) if end <= now + MIN_LEFT.as_millis() as u64 => return None,
                Some(end) => (end - now) as f64 / 3_600_000.0,
                None => 0.0,
            };
            let mut req = json!({ "provider": self.provider, "durationHours": hours });
            if let Some(s) = &self.subdomain {
                req["subdomain"] = json!(s);
            }
            if let Some(h) = &self.hostname {
                req["hostname"] = json!(h);
            }
            if !self.allowed_mail.is_empty() {
                req["allowedMail"] = json!(self.allowed_mail);
            }
            Some(req)
        }
    }

    /// What the Share panel shows about a resume that did not work: in memory only, per site.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Notice {
        pub provider: String,
        /// "retrying" while tries are left, "failed" once it gave up.
        pub status: &'static str,
        pub reason: String,
        /// The Cloudflare account has to be connected again (own domain, token missing/refused).
        pub reconnect: bool,
        pub tries: u32,
        /// The saved settings, so "Start again" is the normal share.start.
        pub request: Value,
    }

    static NOTICES: Mutex<BTreeMap<String, Notice>> = Mutex::new(BTreeMap::new());

    /// Whether a start error means the Cloudflare token is missing or was refused.
    pub fn needs_reconnect(provider: &str, err: &str) -> bool {
        provider == "own-domain" && (err.contains("connect your Cloudflare account") || err.contains("Cloudflare refused this token"))
    }

    /// A resume try failed: `final_try` when no tries are left.
    pub fn set_notice(site: &str, provider: &str, err: &str, req: &Value, tries: u32, final_try: bool) {
        let reconnect = needs_reconnect(provider, err);
        let reason = err.strip_prefix("Your own domain: ").unwrap_or(err).trim().to_string();
        let n = Notice { provider: provider.to_string(), status: if final_try || reconnect { "failed" } else { "retrying" }, reason, reconnect, tries, request: req.clone() };
        NOTICES.lock().unwrap_or_else(|e| e.into_inner()).insert(site.to_string(), n);
    }

    /// Dismissed, or the share started: true when there was one.
    pub fn clear_notice(site: &str) -> bool {
        NOTICES.lock().unwrap_or_else(|e| e.into_inner()).remove(site).is_some()
    }

    pub fn clear_all_notices() {
        NOTICES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn notices() -> Value {
        let m = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
        Value::Array(m.iter().map(|(site, n)| json!({ "site": site, "provider": n.provider, "status": n.status, "reason": n.reason, "reconnect": n.reconnect, "tries": n.tries, "request": n.request })).collect())
    }

    fn path(data: &Path) -> PathBuf {
        data.join("share-resume.json")
    }

    pub fn read(data: &Path) -> Vec<Entry> {
        crate::base::atomic::close_to_others(&path(data));
        std::fs::read_to_string(path(data)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn write(data: &Path, entries: &[Entry]) {
        let r = if entries.is_empty() {
            match std::fs::remove_file(path(data)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            crate::base::atomic::write_atomic_mode(&path(data), serde_json::to_string_pretty(entries).unwrap_or_default().as_bytes(), crate::base::atomic::USER_ONLY)
        };
        if let Err(e) = r {
            tracing::warn!("share: couldn't update {}: {e}", path(data).display());
        }
    }

    fn read_to_change(data: &Path) -> Option<Vec<Entry>> {
        crate::base::atomic::read_json_to_change(&path(data)).map_err(|e| tracing::warn!("share: {e}")).ok()
    }

    /// One entry per site: a new share of the site replaces its entry.
    pub fn remember(data: &Path, entry: Entry) {
        let _g = LOCK.lock();
        let Some(mut all) = read_to_change(data) else { return };
        all.retain(|e| e.site != entry.site);
        all.push(entry);
        write(data, &all);
    }

    /// The site's entry (every entry for None).
    pub fn forget(data: &Path, site: Option<&str>) {
        let _g = LOCK.lock();
        let Some(all) = read_to_change(data) else { return };
        let kept: Vec<Entry> = all.iter().filter(|e| site.is_some_and(|s| s != e.site)).cloned().collect();
        if kept.len() != all.len() {
            write(data, &kept);
        }
    }
}

/// At launch, after the services start: after an update, the shares that were running when
/// EnvKit stopped start again (resume above); after a quit or a reboot they are dropped. A start that fails is tried again a few times (the network may come up
/// after EnvKit), then given up and forgotten. `healed`: `heal_stale_vite_hot`'s task, which a
/// share that starts would get in the way of.
pub fn spawn_resume(engine: &Arc<Engine>, healed: tokio::task::JoinHandle<()>) {
    let entries = resume::read(engine.data.root());
    if entries.is_empty() {
        return;
    }
    let engine = engine.clone();
    tokio::spawn(async move {
        let _ = healed.await;
        for e in entries {
            if !e.after_update() {
                tracing::info!("share: {}'s share stays stopped: EnvKit restarted without an update", e.site);
                resume::forget(engine.data.root(), Some(&e.site));
                continue;
            }
            let Some(req) = e.request(resume::now_ms()) else {
                tracing::info!("share: {}'s share ran out while EnvKit was closed", e.site);
                resume::forget(engine.data.root(), Some(&e.site));
                continue;
            };
            if !engine.config.get().sites.iter().any(|s| s.name == e.site) {
                resume::forget(engine.data.root(), Some(&e.site));
                continue;
            }
            let mut tries = 0;
            loop {
                tries += 1;
                // Stopped (or shared again) by the user meanwhile: theirs now.
                if !resume::read(engine.data.root()).contains(&e) || engine.shares.is_sharing(&e.site) {
                    if resume::clear_notice(&e.site) {
                        engine.shares.notify();
                    }
                    break;
                }
                match start(&engine, &e.site, &req).await {
                    Ok(st) => {
                        tracing::info!("share: {}'s share is back at {}", e.site, st["url"].as_str().unwrap_or(""));
                        break;
                    }
                    // Waiting brings back neither a token that is gone nor built files.
                    Err(OpError { code, message: err, .. }) if tries < 5 && code != "share_needs_build" && !resume::needs_reconnect(&e.provider, &err) => {
                        tracing::warn!("share: bringing back {}'s share failed (try {tries} of 5): {err}", e.site);
                        resume::set_notice(&e.site, &e.provider, &err, &req, tries, false);
                        engine.shares.notify();
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                    Err(OpError { message: err, .. }) => {
                        tracing::warn!("share: gave up bringing back {}'s share: {err}", e.site);
                        resume::set_notice(&e.site, &e.provider, &err, &req, tries, true);
                        engine.shares.notify();
                        resume::forget(engine.data.root(), Some(&e.site));
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
#[path = "share_local_vite_tests.rs"]
mod vite_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Extra directives, a share's login, a share's request. Also a file an older EnvKit left open
    /// to the others, when it is opened and at its next write.
    #[cfg(unix)]
    #[tokio::test]
    async fn what_holds_a_secret_is_for_its_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        let root = tmp.path().join("projects").join("shop");
        std::fs::create_dir_all(&root).unwrap();
        let auth = json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2b$10$abc" });
        e.config
            .update(|c| {
                c.sites.push(crate::settings::config::Site { name: "shop".into(), root, share_auth: Some(auth), ..Default::default() });
                Ok(())
            })
            .unwrap();
        e.config.set_ephemeral_hosts([("shop".to_string(), "fuzzy-cats.trycloudflare.com".to_string())].into());
        let htpasswd = crate::sharing::share_auth::htpasswd_path(&e.data, "shop");
        let files = [e.data.root().join("sites.json"), e.data.root().join("share-resume.json"), htpasswd.clone()];
        for round in ["one", "two"] {
            e.config
                .update(|c| {
                    c.sites[0].group = Some(round.into());
                    Ok(())
                })
                .unwrap();
            super::resume::remember(e.data.root(), super::resume::Entry::of("shop", "quick", &json!({}), &json!({}), None));
            crate::engine::apply_current(&e.config, &e.data).unwrap();
            for f in &files {
                // (Started by root, nginx reads the logins as another user.)
                let want = if *f == htpasswd && nix::unistd::geteuid().is_root() { 0o044 } else { 0 };
                assert_eq!(f.metadata().unwrap().permissions().mode() & 0o077, want, "{}, {round}", f.display());
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
        }
        // An update starts with the files as the older version left them, and nothing is written.
        crate::settings::config::ConfigStore::open(&e.data.config_file()).unwrap();
        super::resume::read(e.data.root());
        for f in [&files[0], &files[1], &e.data.config_file()] {
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o077, 0, "{}", f.display());
        }
    }

    #[test]
    fn a_caddy_custom_vhost_answers_for_the_hosts_its_site_blocks_name() {
        let text = "(envkit_site_shop) {\n\troot * \"C:/x\"\n}\nhttps://shop.test:8443, https://shop.envkit.net:8443 {\n\timport envkit_site_shop\n}\nhttp://*.envkit.net:8080 {\n\trespond 1\n}\n";
        let hosts = caddy_site_hosts(text);
        assert_eq!(hosts, ["shop.test", "shop.envkit.net", "*.envkit.net"]);
        let answers = |h: &str| hosts.iter().any(|n| host_matches(n, h, "caddy"));
        assert!(answers("shop.envkit.net") && answers("blog.envkit.net"));
        assert!(!answers("a.b.envkit.net"), "a Caddy wildcard is one label");
        assert!(!answers("envkit.net") && !answers("other.test"));
        assert!(host_matches("*.envkit.net", "x.envkit.net", "frankenphp"));
    }

    /// An engine with "shop" and a site that already has the share name the tests ask for, so a
    /// start that is not refused ends there, before the broker or a tunnel.
    pub(super) fn engine_with_shop(tmp: &std::path::Path) -> (Arc<Engine>, std::path::PathBuf) {
        let engine = crate::test_engine::engine(tmp);
        let root = tmp.join("projects/shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::create_dir_all(tmp.join("projects/other")).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        let site = crate::settings::config::Site { name: "shop".into(), root: root.clone(), ..Default::default() };
        let other = crate::settings::config::Site { name: "other".into(), root: tmp.join("projects/other"), share_subdomain: Some("shop-demo".into()), ..Default::default() };
        engine.config.update(|c| {
            c.sites.extend([site, other]);
            Ok(())
        }).unwrap();
        (engine, root)
    }

    /// "shop", built, shared as shop-demo.envkit.net, with Vite's address parked.
    pub(super) fn shared_shop(tmp: &std::path::Path, vite: &str) -> (Arc<Engine>, std::path::PathBuf) {
        let (engine, root) = engine_with_shop(tmp);
        std::fs::create_dir_all(root.join("public/build")).unwrap();
        std::fs::write(root.join("public/build/manifest.json"), r#"{"resources/js/app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        std::fs::write(root.join("public/hot"), vite).unwrap();
        engine.config.update(|c| {
            for s in &mut c.sites {
                s.share_subdomain = (s.name == "shop").then(|| "shop-demo".into());
            }
            Ok(())
        }).unwrap();
        share_again(&engine);
        assert_eq!(hot_files(&root), (None, Some(vite.to_string())));
        (engine, root)
    }

    pub(super) fn share_again(engine: &Arc<Engine>) {
        let site = engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap();
        engine.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
        assert_eq!(engine.vite_enter(&site, "shop-demo.envkit.net"), Ok(crate::sharing::share_vite::Entered::Parked));
    }

    /// `public/hot` and the parked file.
    pub(super) fn hot_files(root: &std::path::Path) -> (Option<String>, Option<String>) {
        let read = |f: &str| std::fs::read_to_string(root.join("public").join(f)).ok();
        (read("hot"), read(crate::sharing::share_vite::PARKED))
    }

    /// A Vite that runs, on `[::1]` only, as Node binds `localhost`.
    pub(super) fn vite_running() -> (std::net::TcpListener, String) {
        let l = std::net::TcpListener::bind("[::1]:0").unwrap();
        let at = format!("http://localhost:{}", l.local_addr().unwrap().port());
        (l, at)
    }

    /// An address where no Vite runs. Its port belongs to a connection that is open, on both
    /// addresses the probe asks: once free, a test that runs beside this one could listen there.
    /// (A port that is only bound refuses on Linux and Windows, but never answers on macOS.)
    fn vite_gone() -> (Vec<(std::net::TcpListener, socket2::Socket)>, String) {
        use socket2::{Domain, Socket, Type};
        let hold = |domain: Domain, ip: std::net::IpAddr, port: u16| {
            let server = std::net::TcpListener::bind((ip, 0))?;
            let client = Socket::new(domain, Type::STREAM, None)?;
            client.bind(&std::net::SocketAddr::new(ip, port).into())?;
            client.connect(&server.local_addr()?.into())?;
            Ok::<_, std::io::Error>((server, client))
        };
        loop {
            let v4 = hold(Domain::IPV4, std::net::Ipv4Addr::LOCALHOST.into(), 0).unwrap();
            let port = v4.1.local_addr().unwrap().as_socket().unwrap().port();
            let held = match hold(Domain::IPV6, std::net::Ipv6Addr::LOCALHOST.into(), port) {
                Ok(v6) => vec![v4, v6],
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
                // A computer without IPv6: nothing can listen there.
                Err(_) => vec![v4],
            };
            return (held, format!("http://127.0.0.1:{port}"));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_comes_back_when_the_share_ends() {
        let (_vite, at) = vite_running();
        let back = (Some(at.clone()), None);
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = shared_shop(t.path(), &at);
        // Its time ran out, or its tunnel died.
        engine.shares.test_set_status("shop", "stopped");
        on_ended_job(&engine, "shop", None)().await;
        assert_eq!(hot_files(&root), back);
        // The user stops it.
        share_again(&engine);
        stop(&engine, Some("shop")).await;
        assert_eq!(hot_files(&root), back);
        // A start that fails half way.
        share_again(&engine);
        engine.shares.test_set_status("shop", "stopped");
        after_failed_start(&engine, "shop", &engine.shares.start_token("shop"), false).await;
        assert_eq!(hot_files(&root), back);
        // Its site is disabled: the next apply ends it.
        share_again(&engine);
        engine.config.update_site("shop", |s| {
            s.disabled = true;
            Ok(())
        }).unwrap();
        stop_unreachable(&engine).await;
        assert_eq!(hot_files(&root), back);
        engine.config.update_site("shop", |s| {
            s.disabled = false;
            Ok(())
        }).unwrap();
        // EnvKit quits.
        share_again(&engine);
        shutdown(&engine).await;
        assert_eq!(hot_files(&root), back);
        // EnvKit is killed; the next launch.
        share_again(&engine);
        drop(engine);
        let engine = Engine::open(crate::DataDir::new(t.path().join("data")), envkit_platform::shared(), Default::default()).unwrap();
        assert_eq!(hot_files(&root), (None, Some(at.clone())));
        heal_stale_vite_hot(&engine).await;
        assert_eq!(hot_files(&root), back);
        // The site leaves EnvKit, the folder stays.
        share_again(&engine);
        engine.remove_site("shop").await.unwrap();
        assert_eq!(hot_files(&root), back);
        assert!(engine.vite_watched(|_| true).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_that_stopped_leaves_no_file_behind() {
        let (_held, gone) = vite_gone();
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = shared_shop(t.path(), &gone);
        stop(&engine, Some("shop")).await;
        assert_eq!(hot_files(&root), (None, None));
        // A share address an older EnvKit left there goes too.
        std::fs::write(root.join("public/hot"), "https://shop-demo.envkit.net").unwrap();
        std::fs::write(root.join("public").join(crate::sharing::share_vite::PARKED), &gone).unwrap();
        heal_stale_vite_hot(&engine).await;
        assert_eq!(hot_files(&root), (None, None));
        // EnvKit and EnvKit Dev know the same project: what the other one's share parked is not ours.
        let other = root.join("public").join(if crate::base::identity::OFFICIAL { "hot.envkit-dev-local" } else { "hot.envkit-local" });
        std::fs::write(&other, &gone).unwrap();
        heal_stale_vite_hot(&engine).await;
        assert!(other.is_file(), "the other EnvKit's share is still running");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_lets_a_shared_site_be_deleted() {
        let (_vite, at) = vite_running();
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = shared_shop(t.path(), &at);
        let out = engine.delete_site("shop", true, false, false).await.unwrap();
        assert_eq!((&out["problems"], &out["deletedRoot"]), (&json!([]), &json!(root)), "{out}");
        assert!(!root.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_follows_the_site_to_another_folder() {
        let (_vite, at) = vite_running();
        let t = tempfile::tempdir().unwrap();
        let (engine, old) = shared_shop(t.path(), &at);
        let new = t.path().join("projects/shop-two");
        std::fs::create_dir_all(new.join("public")).unwrap();
        std::fs::write(new.join("artisan"), "").unwrap();
        std::fs::write(new.join("public/hot"), &at).unwrap();
        // The new folder has a Vite and no built files: refused, and nothing moved.
        let e = engine.set_site_root("shop", &new.to_string_lossy()).await.unwrap_err();
        assert!(e.contains("Build them first"), "{e}");
        assert_eq!((hot_files(&new), hot_files(&old)), ((Some(at.clone()), None), (None, Some(at.clone()))));
        std::fs::create_dir_all(new.join("public/build")).unwrap();
        std::fs::copy(old.join("public/build/manifest.json"), new.join("public/build/manifest.json")).unwrap();
        engine.set_site_root("shop", &new.to_string_lossy()).await.unwrap();
        assert_eq!((hot_files(&new), hot_files(&old)), ((None, Some(at.clone())), (Some(at.clone()), None)));
        stop(&engine, Some("shop")).await;
        assert_eq!(hot_files(&new), (Some(at), None));
    }

    /// The data folder moves (a project in it can't be moved on Windows while it is watched), or
    /// the move fails and the share goes on.
    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_lets_the_data_folder_move() {
        let (_vite, at) = vite_running();
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = shared_shop(t.path(), &at);
        engine.pause_for_data_move();
        let (projects, moved) = (t.path().join("projects"), t.path().join("moved"));
        until("the folder can be moved", || std::fs::rename(&projects, &moved).is_ok()).await;
        std::fs::rename(&moved, &projects).unwrap();
        engine.resume_after_failed_data_move();
        std::fs::write(root.join("public/hot"), &at).unwrap();
        until("Vite is parked again", || hot_files(&root) == (None, Some(at.clone()))).await;
        stop(&engine, Some("shop")).await;
        assert_eq!(hot_files(&root), (Some(at), None));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_vite_started_during_the_share_is_parked_too() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        let site = engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap();
        let hot = root.join("public/hot");
        std::fs::create_dir_all(root.join("public/build")).unwrap();
        std::fs::write(root.join("public/build/manifest.json"), r#"{"resources/js/app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        engine.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
        assert_eq!(engine.vite_enter(&site, "shop-demo.envkit.net"), Ok(crate::sharing::share_vite::Entered::NoVite));
        let (_vite, at) = vite_running();
        std::fs::write(&hot, "http://127.0.0.1:5173").unwrap();
        until("the first is parked", || hot_files(&root) == (None, Some("http://127.0.0.1:5173".into()))).await;
        std::fs::write(&hot, &at).unwrap();
        until("a restart too", || hot_files(&root) == (None, Some(at.clone()))).await;
        engine.vite_leave(std::slice::from_ref(&site)).await;
        assert_eq!(hot_files(&root), (Some(at.clone()), None));
        // After the share it is the developer's alone.
        std::fs::write(&hot, "http://127.0.0.1:5199").unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(hot_files(&root), (Some("http://127.0.0.1:5199".into()), None));
        // Visitors may use Vite: the share answers for it, on the port it has now.
        engine.config.update_site("shop", |s| {
            s.share_allow = vec!["vite".into()];
            // The name it is shared as: without it, the apply after Vite's new port ends the share.
            s.share_subdomain = Some("shop-demo".into());
            Ok(())
        }).unwrap();
        let site = engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap();
        assert_eq!(engine.vite_enter(&site, "shop-demo.envkit.net"), Ok(crate::sharing::share_vite::Entered::Pointed));
        std::fs::write(&hot, &at).unwrap();
        until("the share's address is back", || hot_files(&root) == (Some("https://shop-demo.envkit.net".into()), Some(at.clone()))).await;
        engine.vite_leave(&[site]).await;
        assert_eq!(hot_files(&root), (Some(at), None));
    }

    pub(super) async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..100 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never: {what}");
    }

    async fn start_error(engine: &Arc<Engine>) -> String {
        start(engine, "shop", &json!({ "provider": "envkit", "subdomain": "shop-demo" })).await.unwrap_err().message
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_share_with_vite_running_needs_the_built_files() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        let hot = root.join("public/hot");
        std::fs::write(&hot, "http://127.0.0.1:5173").unwrap();
        let e = start(&engine, "shop", &json!({ "provider": "envkit", "subdomain": "shop-demo" })).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.message.as_str()), ("share_needs_build", "Vite is running, but its files are not public. Build them first: npm run build"));
        assert!(crate::app::error_report::is_benign(&e.message), "said in the window, not reported: {e}");
        assert_eq!(std::fs::read_to_string(&hot).unwrap(), "http://127.0.0.1:5173", "the developer's page keeps its Vite");
        assert!(!root.join("public").join(crate::sharing::share_vite::PARKED).exists());
        // The user lets visitors use Vite: the start goes on (to its name, which is taken here).
        // The choice stays for a start that doesn't name it, until a list without it comes.
        let with = |allow: Value| {
            let engine = engine.clone();
            async move { start(&engine, "shop", &json!({ "provider": "envkit", "subdomain": "shop-demo", "allow": allow })).await.unwrap_err().message }
        };
        assert!(with(json!([" Vite ", "vite"])).await.contains("already used by the site"));
        assert!(start_error(&engine).await.contains("already used by the site"));
        let saved = |e: &Engine| e.config.get().sites.into_iter().find(|s| s.name == "shop").map(|s| (s.share_allow, s.share_allowed_mail)).unwrap();
        assert_eq!(saved(&engine), (vec!["vite".to_string()], vec![]));
        assert_eq!(list(&json!({ "allowedMail": [" A@b.co ", "a@b.co", ""] }), "allowedMail"), Ok(Some(vec!["a@b.co".to_string()])));
        // Only a quick tunnel checks the addresses: with a list, sent or saved, no other share starts.
        let mail = |list: Value, provider: &'static str| {
            let engine = engine.clone();
            async move { start(&engine, "shop", &json!({ "provider": provider, "allowedMail": list })).await.unwrap_err().message }
        };
        assert_eq!(mail(json!(["a@b.co"]), "envkit").await, MAIL_QUICK_ONLY);
        engine.set_share_allow("shop", None, Some(vec!["a@b.co".into()])).await.unwrap();
        for provider in ["envkit", "own-domain"] {
            assert_eq!(mail(Value::Null, provider).await, MAIL_QUICK_ONLY, "{provider}: the saved list counts");
        }
        assert_eq!(mail(json!(["b@b.co", "sara"]), "cloudflare").await, "This is not an email address: sara");
        assert!(crate::app::error_report::is_benign("This is not an email address: sara@") && crate::app::error_report::is_benign(MAIL_QUICK_ONLY), "said in the window; an address is never reported");
        assert_eq!(saved(&engine), (vec!["vite".to_string()], vec!["a@b.co".to_string()]));
        engine.set_share_allow("shop", None, Some(vec![])).await.unwrap();
        assert!(with(json!([])).await.contains("Build them first"), "judged on the list the user chose now");
        assert_eq!(saved(&engine).0, ["vite"], "a refusal saves nothing");
        assert_eq!(with(json!("vite")).await, "allow must be a list of texts.");
        engine.set_share_allow("shop", Some(vec![]), None).await.unwrap();
        assert_eq!(saved(&engine), (vec![], vec![]));
        // The built files are there: visitors get them, whether or not Vite runs.
        std::fs::create_dir_all(root.join("public/build")).unwrap();
        std::fs::write(root.join("public/build/manifest.json"), r#"{"resources/js/app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        assert!(start_error(&engine).await.contains("already used by the site"));
        assert_eq!(std::fs::read_to_string(&hot).unwrap(), "http://127.0.0.1:5173");
    }

    /// An assistant can share a site and close tools, never open one or let more people in.
    #[test]
    fn an_assistant_cannot_open_a_tool_to_visitors() {
        crate::test_engine::deep(assistant_cannot_open_a_tool);
    }

    async fn assistant_cannot_open_a_tool() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        let set = |allow: &[&str], mail: &[&str]| {
            engine.config.update_site("shop", |s| {
                s.share_allow = allow.iter().map(|x| x.to_string()).collect();
                s.share_allowed_mail = mail.iter().map(|x| x.to_string()).collect();
                Ok(())
            }).unwrap();
        };
        let saved = || engine.config.get().sites.into_iter().find(|s| s.name == "shop").map(|s| (s.share_allow, s.share_allowed_mail)).unwrap();
        let ask = |extra: Value| {
            let engine = engine.clone();
            async move {
                let mut p = json!({ "name": "shop", "provider": "envkit", "subdomain": "shop-demo" });
                p.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
                call(&engine, "share_site", p).await.unwrap_err()
            }
        };
        set(&["horizon", "debug"], &[]);
        for (allow, named) in [("horizon,telescope", "telescope"), ("vite", "vite"), ("Horizon, web-tinker ,dusk", "web-tinker, dusk")] {
            let e = ask(json!({ "allow": allow })).await;
            assert_eq!(e.message, format!("Only the user can open {named} to visitors: in EnvKit, Site → Share online → What visitors can open."));
            assert_eq!(saved().0, ["horizon", "debug"], "nothing changed");
        }
        // The same list or a shorter one starts (up to the name, which is taken here).
        for (allow, after) in [("", vec!["horizon", "debug"]), ("horizon,debug", vec!["horizon", "debug"]), ("horizon", vec!["horizon"]), ("none", vec![])] {
            let e = ask(json!({ "allow": allow })).await;
            assert!(e.message.contains("already used by the site"), "{e}");
            assert_eq!(saved().0, after, "{allow:?}");
        }
        // Vite runs without built files: the way out it is told is to build them.
        std::fs::write(root.join("public/hot"), "http://127.0.0.1:5173").unwrap();
        let e = ask(json!({})).await;
        assert_eq!((e.code.as_str(), e.message.ends_with("npm run build")), ("share_needs_build", true), "{e}");
        std::fs::remove_file(root.join("public/hot")).unwrap();
        // The people the user lets in.
        set(&[], &["*@b.co", "sara@example.com"]);
        for mail in ["eve@evil.example", "a@b.co,eve@evil.example", "*@example.com", "*"] {
            let e = ask(json!({ "provider": "cloudflare", "subdomain": "", "allowed_mail": mail })).await;
            assert!(e.message.starts_with("Only the user can let more people in"), "{mail}: {e}");
        }
        // A list that names nobody is no list: it keeps the saved one, it doesn't clear it.
        for mail in ["", ",", " , ", ",,"] {
            let mut req = json!({ "provider": "cloudflare" });
            let site = engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap();
            assert_eq!((assistant_limits(&site, &json!({ "allowed_mail": mail }), &mut req), req.get("allowedMail")), (Ok(()), None), "{mail:?}");
        }
        assert!(ask(json!({})).await.message.starts_with("The user lets only certain email addresses into"), "EnvKit Share would let everybody in");
        assert_eq!(saved().1, ["*@b.co", "sara@example.com"]);
        let ok = |saved: &[&str], wanted: &[&str]| narrower_mail(&saved.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &wanted.iter().map(|s| s.to_string()).collect::<Vec<_>>()).is_ok();
        assert!(ok(&["*@b.co", "sara@example.com"], &["a@b.co", "*@b.co"]) && ok(&[], &["a@b.co"]) && !ok(&["a@b.co"], &["*@b.co"]) && !ok(&["*@b.co"], &["a@xb.co"]));
        assert!(!without_passwords(json!([{ "site": "shop", "allowedMail": ["sara@example.com"] }])).to_string().contains("sara"));
        // The other ways to a site's settings don't reach the lists.
        let tool = |name: &'static str, p: Value| crate::api::ops::dispatch(&engine, name, p);
        let _ = tool("save_settings", json!({ "patch": { "general": { "share_allow": ["telescope"] }, "sites": [{ "name": "shop", "share_allow": ["telescope"] }], "share_allow": ["telescope"] } })).await;
        std::fs::write(root.join("envkit.json"), r#"{"share_allow":["telescope"],"shareAllow":["telescope"],"share":{"allow":["telescope"]}}"#).unwrap();
        let _ = tool("apply_project_config", json!({ "name": "shop" })).await;
        assert_eq!(saved(), (vec![], vec!["*@b.co".to_string(), "sara@example.com".to_string()]));
        for own in ["share.start", "share.check"] {
            assert!(crate::api::mcp_setup::prepare_call(&json!({ "name": own, "arguments": { "name": "shop" } })).is_err(), "{own} is the window's");
        }
    }

    /// The login the user saved stays on the share: an assistant can't take it off, change it, or
    /// start the kind of share that has none.
    #[test]
    fn an_assistant_cannot_loosen_a_saved_login() {
        crate::test_engine::deep(assistant_cannot_loosen_a_login);
    }

    async fn assistant_cannot_loosen_a_login() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        let login = json!({ "user": "guest", "password": "hunter2hunter2", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" });
        let set = |auth: Option<Value>, mail: &[&str]| {
            engine.config.update_site("shop", |s| {
                s.share_auth = auth.clone();
                s.share_allowed_mail = mail.iter().map(|x| x.to_string()).collect();
                Ok(())
            }).unwrap();
        };
        let saved = || engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap().share_auth;
        let ask = |extra: Value| {
            let engine = engine.clone();
            async move {
                let mut p = json!({ "name": "shop", "provider": "envkit", "subdomain": "shop-demo" });
                p.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
                call(&engine, "share_site", p).await.unwrap_err().message
            }
        };
        set(Some(login.clone()), &[]);
        for (extra, says) in [
            (json!({ "require_password": false }), "Only the user can change that, in EnvKit, Site → Share online"),
            (json!({ "require_password": false, "username": "guest", "password": "hunter2hunter2" }), "Only the user can change that"),
            (json!({ "password": "eve-knows-this" }), "Only the user can change that"),
            (json!({ "username": "eve" }), "Only the user can change that"),
            (json!({ "require_password": true, "username": "guest", "password": "eve-knows-this" }), "Only the user can change that"),
            (json!({ "provider": "own-domain", "subdomain": "", "hostname": "demo.example.com", "require_password": false }), "Only the user can change that"),
            (json!({ "provider": "cloudflare", "subdomain": "" }), "a Cloudflare quick tunnel asks for none"),
            (json!({ "provider": "cloudflare", "subdomain": "", "allowed_mail": "*@evil.example" }), "a Cloudflare quick tunnel asks for none"),
        ] {
            let e = ask(extra.clone()).await;
            assert!(e.contains(says), "{extra}: {e}");
            assert_eq!(saved().as_ref(), Some(&login), "{extra}: nothing is saved");
        }
        // The saved login, said again or not at all, goes on (up to the name, which is taken here).
        for extra in [json!({}), json!({ "require_password": true }), json!({ "username": " guest " }), json!({ "require_password": true, "username": "guest", "password": "hunter2hunter2" })] {
            let e = ask(extra.clone()).await;
            assert!(e.contains("already used by the site"), "{extra}: {e}");
            assert_eq!(saved().as_ref(), Some(&login), "{extra}");
        }
        // Both saved: the user limited the quick tunnel by address, so it may start.
        set(Some(login.clone()), &["sara@example.com"]);
        let site = engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap();
        assert_eq!(assistant_limits(&site, &json!({}), &mut json!({ "provider": "cloudflare" })), Ok(()));
        // Without a saved login the assistant may set one, or none.
        set(None, &[]);
        for extra in [json!({ "require_password": false }), json!({ "username": "guest", "password": "hunter2hunter2" })] {
            assert!(ask(extra.clone()).await.contains("already used by the site"), "{extra}");
        }
        // No other tool reaches the login.
        set(Some(login.clone()), &[]);
        let tool = |name: &'static str, p: Value| crate::api::ops::dispatch(&engine, name, p);
        let _ = tool("save_settings", json!({ "patch": { "general": { "share_auth": null }, "sites": [{ "name": "shop", "share_auth": null }], "share_auth": null } })).await;
        let _ = tool("set_dev_server", json!({ "name": "shop", "patch": { "share_auth": null }, "share_auth": null })).await;
        let _ = tool("set_site_domain", json!({ "name": "shop", "share_auth": null })).await;
        std::fs::write(root.join("envkit.json"), r#"{"schema":2,"share_auth":null,"shareAuth":null,"share":{"auth":null}}"#).unwrap();
        let _ = tool("apply_project_config", json!({ "name": "shop" })).await;
        assert_eq!(saved(), Some(login));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_check_says_what_a_share_hides_and_shows() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        std::fs::write(root.join("composer.lock"), r#"{"packages":[{"name":"laravel/telescope"}]}"#).unwrap();
        let check = || call(&engine, "share.check", json!({ "name": "shop" }));
        let v = check().await.unwrap();
        assert_eq!(v["tools"][0], json!({ "id": "telescope", "label": "Telescope", "path": "/telescope", "found": true, "allowed": false }));
        assert!(v["warnings"].is_array() && v["vite"].is_null(), "{v}");
        assert_eq!(v["allowedMail"], json!([]));
        assert_eq!((&v["debugAllowed"], &v["viteAllowed"]), (&json!(false), &json!(false)));
        std::fs::write(root.join("public/hot"), "http://127.0.0.1:5173").unwrap();
        std::fs::write(root.join("package.json"), r#"{"scripts":{"build":"vite build"}}"#).unwrap();
        assert_eq!(check().await.unwrap()["vite"], json!({ "running": true, "builtAt": null, "buildCommand": "npm run build" }));
        engine.config.update_site("shop", |s| {
            s.share_allowed_mail = vec!["a@b.co".into()];
            s.share_allow = vec!["debug".into(), "telescope".into()];
            Ok(())
        }).unwrap();
        let v = check().await.unwrap();
        assert_eq!(v["allowedMail"], json!(["a@b.co"]), "the window fills in the saved list");
        assert_eq!((&v["debugAllowed"], &v["viteAllowed"], &v["tools"][0]["allowed"]), (&json!(true), &json!(false), &json!(true)));
        engine.set_share_allow("shop", Some(vec!["vite".into()]), None).await.unwrap();
        let v = check().await.unwrap();
        assert_eq!((&v["debugAllowed"], &v["viteAllowed"], &v["tools"][0]["allowed"]), (&json!(false), &json!(true), &json!(false)));
        assert_eq!(std::fs::read_to_string(root.join("public/hot")).unwrap(), "http://127.0.0.1:5173", "read only");
        // A Node site's own dev server is what visitors get: it may need Vite's addresses.
        engine.config.update_site("shop", |s| {
            (s.framework, s.command, s.proxy_port) = (Some("vite".into()), Some("npm run dev".into()), Some(5173));
            Ok(())
        }).unwrap();
        std::fs::remove_file(root.join("public/hot")).unwrap();
        let v = check().await.unwrap();
        assert!(v["warnings"].as_array().unwrap().contains(&json!("dev_server")) && v["vite"]["running"] == true, "{v}");
        assert_eq!(call(&engine, "share.check", json!({ "name": "gone" })).await.unwrap_err().message, "Site not found: gone");
        assert!(OPS.iter().any(|o| o.name == "share.check" && !o.mutates));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_status_tells_an_assistant_what_the_user_opened() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        std::fs::write(root.join("composer.lock"), r#"{"packages":[{"name":"laravel/telescope"},{"name":"laravel/horizon"}]}"#).unwrap();
        engine.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
        let warnings = || async { call(&engine, "share_status", json!({})).await.unwrap()["shares"][0]["warnings"].clone() };
        assert_eq!(warnings().await, json!([]));
        engine.set_share_allow("shop", Some(vec!["debug".into(), "telescope".into()]), None).await.unwrap();
        let said = warnings().await.to_string();
        assert!(said.contains("Telescope at /telescope") && said.contains("full error pages") && !said.contains("Horizon"), "{said}");
        assert_eq!(call(&engine, "share.state", json!({})).await.unwrap()[0]["warnings"], json!([]), "the window has its own words");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_share_of_a_project_that_cannot_be_read_does_not_start() {
        let t = tempfile::tempdir().unwrap();
        let (engine, root) = engine_with_shop(t.path());
        assert!(start_error(&engine).await.contains("already used by the site"));
        std::fs::remove_dir_all(&root).unwrap();
        let e = start_error(&engine).await;
        assert!(e.starts_with("EnvKit can't read") && e.contains(&root.display().to_string()), "{e}");
        assert_eq!(unreachable(&engine, "shop", "envkit", "shop.envkit.net").unwrap_err(), e, "a share that runs is stopped with it");
        for said in [e.clone(), format!("The share was stopped. {e}")] {
            assert!(crate::app::error_report::is_benign(&said), "{said}");
        }
    }

    /// Shares "until I stop" must not end at an update. A running share is
    /// kept in share-resume.json until it is stopped or its time is up.
    #[test]
    fn a_running_share_is_kept_for_the_next_launch_until_stopped() {
        use resume::Entry;
        let dir = std::env::temp_dir().join(format!("ek-share-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let quick = Entry::of("blog", "cloudflare", &json!({ "hostname": "a-b.trycloudflare.com" }), &json!({}), None);
        assert_eq!((quick.expires_ms, quick.subdomain.clone(), quick.hostname.clone()), (None, None, None), "until I stop; a new random host next time");
        assert_eq!(quick.request(resume::now_ms()), Some(json!({ "provider": "cloudflare", "durationHours": 0.0 })));
        let own = Entry::of("shop", "own-domain", &json!({}), &json!({ "hostname": "demo.example.com" }), None);
        assert_eq!(own.request(resume::now_ms()).unwrap()["hostname"], "demo.example.com");
        let envkit = Entry::of("app", "envkit", &json!({ "subdomain": "my-app" }), &json!({}), None);
        let req = envkit.request(resume::now_ms()).unwrap();
        assert_eq!(req["subdomain"], "my-app");
        let left = req["durationHours"].as_f64().unwrap();
        assert!(left > 23.9 && left <= 24.0, "the broker's 24 hours, what is left of them: {left}");
        let timed = Entry::of("app", "envkit", &json!({ "subdomain": "my-app" }), &json!({}), Some(Duration::from_secs(3600)));
        assert_eq!(timed.request(resume::now_ms() + 3_600_000), None, "ran out while EnvKit was closed");
        // What is left of a share is a start the engine takes: 23.9 hours, not one of the window's
        // three choices.
        let soon = resume::now_ms() + 300_000;
        let quick6 = Entry::of("blog", "cloudflare", &json!({}), &json!({}), Some(Duration::from_secs(6 * 3600)));
        for (e, hours) in [(&envkit, 23.9), (&quick6, 5.9), (&quick, 0.0)] {
            let req = e.request(soon).unwrap();
            assert_eq!(assert_supported(&e.provider, &req), Ok(()), "{req}");
            assert!(req["durationHours"].as_f64().unwrap() >= hours, "{req}");
        }
        for (provider, hours) in [("envkit", 0.0), ("envkit", 24.5), ("cloudflare", -1.0), ("own-domain", 1e9)] {
            assert!(assert_supported(provider, &json!({ "durationHours": hours })).is_err(), "{provider} {hours}");
        }
        // A share for certain people comes back for them only, also when the site lost its list.
        let limited = Entry::of("blog", "cloudflare", &json!({ "allowedMail": ["a@b.co", "*@c.co"] }), &json!({}), Some(Duration::from_secs(3600)));
        assert_eq!(limited.request(resume::now_ms()).unwrap()["allowedMail"], json!(["a@b.co", "*@c.co"]));
        assert_eq!(serde_json::from_value::<Entry>(serde_json::to_value(&limited).unwrap()).unwrap(), limited);
        assert!(!serde_json::to_string(&quick).unwrap().contains("allowed_mail") && quick.request(resume::now_ms()).unwrap().get("allowedMail").is_none());
        // Only an update brings it back: same version = a quit or a reboot.
        assert!(!quick.after_update());
        assert!(Entry { version: "1.0.0-old".into(), ..quick.clone() }.after_update());
        assert!(!Entry { version: String::new(), ..quick.clone() }.after_update());

        resume::remember(&dir, quick.clone());
        resume::remember(&dir, own.clone());
        resume::remember(&dir, timed.clone());
        let again = Entry::of("blog", "cloudflare", &json!({}), &json!({}), Some(Duration::from_secs(3600)));
        resume::remember(&dir, again.clone());
        assert_eq!(resume::read(&dir), [own.clone(), timed, again], "one entry per site, the newest share");
        resume::forget(&dir, Some("app"));
        assert_eq!(resume::read(&dir).len(), 2);
        resume::forget(&dir, None);
        assert!(resume::read(&dir).is_empty() && !dir.join("share-resume.json").exists(), "Stop all leaves nothing");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_resume_is_kept_as_a_notice_until_dismissed() {
        use resume::*;
        let site = "notice-site";
        set_notice(site, "envkit", "network down", &json!({}), 1, false);
        let n = notices();
        let n = n.as_array().unwrap().iter().find(|v| v["site"] == site).unwrap().clone();
        assert_eq!((n["status"].as_str(), n["reconnect"].as_bool(), n["tries"].as_u64()), (Some("retrying"), Some(false), Some(1)));
        set_notice(site, "envkit", "network down", &json!({}), 5, true);
        assert!(notices().as_array().unwrap().iter().any(|v| v["site"] == site && v["status"] == "failed"));
        // A missing or refused token is final at once, and asks for a reconnect.
        set_notice(site, "own-domain", "Your own domain: connect your Cloudflare account first, or connect it again if the token was removed.", &json!({}), 1, false);
        let n = notices().as_array().unwrap().iter().find(|v| v["site"] == site).unwrap().clone();
        assert_eq!((n["status"].as_str(), n["reconnect"].as_bool()), (Some("failed"), Some(true)));
        assert!(!n["reason"].as_str().unwrap().starts_with("Your own domain"));
        assert!(!needs_reconnect("envkit", "connect your Cloudflare account first"));
        assert!(clear_notice(site));
        assert!(!clear_notice(site));
        assert!(!notices().as_array().unwrap().iter().any(|v| v["site"] == site));
    }

    #[test]
    fn reads_share_auth_of_the_named_site() {
        let dir = std::env::temp_dir().join(format!("ek-share-auth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("sites.json");
        std::fs::write(&f, r#"[{"name":"a","root":"/a"},{"name":"b","root":"/b","share_auth":{"user":"u","password":"p"}}]"#).unwrap();
        assert_eq!(share_auth(&f, "b"), json!({ "user": "u", "password": "p" }));
        assert_eq!(share_auth(&f, "a"), Value::Null);
        assert_eq!(share_auth(&dir.join("missing.json"), "b"), Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn requests_are_checked_as_electron() {
        assert_eq!(parse_provider(None).unwrap(), "envkit");
        assert_eq!(parse_provider(Some(&json!("ngrok"))).unwrap_err(), "Unknown share provider \"ngrok\". Use one of: envkit, cloudflare, own-domain.");
        assert!(assert_supported("envkit", &json!({"durationHours": 0})).unwrap_err().starts_with("EnvKit Share can run for 1, 6 or 24 hours."));
        assert!(assert_supported("cloudflare", &json!({"auth": {"enabled": true}})).unwrap_err().starts_with("Cloudflare quick tunnels can't be password-protected."));
        for provider in ["envkit", "own-domain"] {
            assert_eq!(assert_supported(provider, &json!({"allowedMail": ["a@b.co"]})).unwrap_err(), "The email list works with a Cloudflare quick tunnel. Here, use a password.");
            assert_eq!(assert_supported(provider, &json!({"allowedMail": []})), Ok(()));
        }
        assert_eq!(assert_supported("cloudflare", &json!({"allowedMail": ["a@b.co"]})), Ok(()));
        assert_eq!(assert_supported("envkit", &json!({"hostname": "a.example.com"})).unwrap_err(), "Only Your own domain takes a hostname.");
        assert_eq!(request_from_args(&json!({"name": "a", "hostname": "x.example.com"})).unwrap_err(), "hostname is only for provider \"own-domain\". Use subdomain for EnvKit Share.");
        let r = request_from_args(&json!({"name": "a", "subdomain": "demo", "duration_hours": 6, "password": "longenough"})).unwrap();
        assert_eq!(r, json!({"provider": "envkit", "subdomain": "demo", "durationHours": 6.0, "auth": {"enabled": true, "password": "longenough"}}));
        assert_eq!(lifetime("envkit", &json!({})), None);
        assert_eq!(lifetime("envkit", &json!({"durationHours": 1})), Some(Duration::from_secs(3600)));
        assert_eq!(lifetime("cloudflare", &json!({})), None);
    }
}
