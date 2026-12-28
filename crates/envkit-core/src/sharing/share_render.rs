//! What a shared site's vhosts carry for its public hosts (Electron's render/share-split.ts and
//! render/share-rewrite.ts), for every web server: the share host's own block(s), and the
//! rewrite of links an app builds from its `.test` address so they point at the public host.
//!
//! The tunnel passes the public Host through (#54): never rewritten to `.test`. What an app builds
//! from config at boot is not right yet, hence two layers, both only on the share host's block:
//!  1. APP_URL (Laravel) / ENVKIT_SHARE_URL (WordPress) = the public origin, per request.
//!  2. A response-body rewrite of the local origins (nginx `sub_filter`, Apache
//!     `mod_substitute`) for text types, plus the `Location` header of redirects. Caddy and
//!     FrankenPHP have no body filter without a plugin, so they get the header only.

use std::path::Path;

use crate::settings::config::Site;

/// The `X-Robots-Tag` value every response for a share host carries (nginx, Apache, Caddy and
/// FrankenPHP alike): a share is a temporary preview of a local site, and search engines
/// indexed them (Google crawled a `<name>.envkit.net` share). Share traffic never passes the
/// broker (Cloudflare edge -> cloudflared -> the local web server), so the share host's own
/// vhost sends it. Local `.test` vhosts never carry it.
pub const SHARE_ROBOTS: &str = "noindex, nofollow";

/// Name and value of the header, set next to [`SHARE_ROBOTS`], that keeps every answer of a share
/// out of Cloudflare's cache: a cached file would still be served to anybody after the share has
/// ended or got a password. Only Cloudflare reads it, so the visitor's browser keeps its cache.
pub const CDN_CACHE: (&str, &str) = ("Cloudflare-CDN-Cache-Control", "no-store");

/// sitePublicShareHosts: every public hostname a site's vhost answers for now: the EnvKit Share
/// host (persisted), a live quick tunnel's and a live Your own domain share's (runtime
/// overlays). Concrete names, never a wildcard.
pub fn public_share_hosts(site: &Site) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if let Some(sub) = site.share_subdomain.as_deref().filter(|s| !s.is_empty()) {
        out.push(crate::sharing::share::share_hostname(sub));
    }
    for h in [&site.share_quick_host, &site.share_own_host].into_iter().flatten() {
        let h = h.trim().to_lowercase();
        if !h.is_empty() && !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// passwordCoveredHosts: the hosts a site's password covers (a quick tunnel's never is).
pub fn password_covered_hosts(site: &Site) -> Vec<String> {
    public_share_hosts(&Site { share_quick_host: None, ..site.clone() })
}

/// One share host block (shareOnlySites): its public names, whether the share's login guards
/// it, and the site's local hostnames (for the link rewrite).
#[derive(Debug, Clone, PartialEq)]
pub struct ShareBlock {
    pub names: Vec<String>,
    pub protected: bool,
    pub local_hosts: Vec<String>,
}

fn protected(site: &Site) -> bool {
    site.share_auth.as_ref().and_then(crate::sharing::share_auth::render_parts).is_some()
}

/// The hosts of a share whose stored login is damaged. Nobody can sign in with it, and without it
/// they would be open to everyone: every web server answers them with a 404. `hash_missing`: the
/// login lacks the hash this web server takes.
pub fn closed_share_hosts(site: &Site, hash_missing: bool) -> Vec<String> {
    if crate::services::not_ready_page::is_held(site) || site.disabled || site.share_auth.is_none() || (protected(site) && !hash_missing) {
        return vec![];
    }
    password_covered_hosts(site)
}

/// shareOnlySites: at most two blocks, an OPEN one for every public host the password does not
/// cover (a quick tunnel's always, the others when the share has no password), then the
/// PROTECTED one for the envkit.net and own-domain hosts. None for a site that isn't shared,
/// is asleep (the share fallback's 503 answers its hosts) or disabled; not for
/// [`closed_share_hosts`] either.
pub fn share_blocks(site: &Site, tld: &str) -> Vec<ShareBlock> {
    if crate::services::not_ready_page::is_held(site) || site.disabled || public_share_hosts(site).is_empty() {
        return vec![];
    }
    let local_hosts = site.hostnames(tld);
    let mut out = vec![];
    let open = if site.share_auth.is_some() { site.share_quick_host.iter().map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect() } else { public_share_hosts(site) };
    if !open.is_empty() {
        out.push(ShareBlock { names: open, protected: false, local_hosts: local_hosts.clone() });
    }
    let covered = password_covered_hosts(site);
    if protected(site) && !covered.is_empty() {
        out.push(ShareBlock { names: covered, protected: true, local_hosts });
    }
    out
}

/// shareFallbackWildcards: `*.trycloudflare.com`, `*.envkit.net` (Apache ServerAlias / Caddy
/// host-matcher form).
pub fn share_fallback_wildcards() -> Vec<String> {
    ["trycloudflare.com", crate::sharing::share::SHARE_DOMAIN].iter().map(|d| format!("*.{d}")).collect()
}

/// Response types the body rewrite applies to (text/html is always included).
pub const SHARE_REWRITE_TYPES: &[&str] = &["application/json", "application/ld+json", "application/xml", "text/xml", "application/rss+xml", "application/atom+xml"];

/// shareLocalOrigins: the local origins a share block rewrites: each concrete local hostname,
/// the web server's own port form first when it isn't the default, over https and http.
pub fn local_origins(local_hosts: &[String], http: u16, https: u16) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for host in local_hosts.iter().filter(|h| !h.is_empty() && !h.contains('*')) {
        let mut add = |o: String| {
            if !out.contains(&o) {
                out.push(o);
            }
        };
        if https != 443 {
            add(format!("https://{host}:{https}"));
        }
        if http != 80 {
            add(format!("http://{host}:{http}"));
        }
        add(format!("https://{host}"));
        add(format!("http://{host}"));
    }
    out
}

/// jsonEscapedOrigin: `https://x.test` as json_encode writes it (`https:\/\/x.test`).
pub fn json_escaped_origin(origin: &str) -> String {
    origin.replace('/', "\\/")
}

/// shareAppUrlEnv: the public origin for the app, in the web server's placeholder syntax. EnvKit's
/// WordPress plugin does nothing without its own, so that one goes to every WordPress there is.
pub fn app_url_env(site: &Site, public_origin: &str) -> Vec<(&'static str, String)> {
    let framework = site.framework();
    let wordpress = framework == "wordpress" || crate::sharing::share_apps::find(site).is_ok_and(|a| a.wordpress);
    let mut out = vec![];
    if framework == "laravel" {
        out.push(("APP_URL", public_origin.to_string()));
    }
    if wordpress {
        out.push(("ENVKIT_SHARE_URL", public_origin.to_string()));
    }
    out
}

/// What turns debug mode off for one request, as request variables, by the apps in the folder
/// (share_apps) and never by the framework setting alone. Empty: they read no such variable
/// (CodeIgniter, ThinkPHP, CakePHP, plain PHP).
fn debug_switches(site: &Site) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![];
    let apps = crate::sharing::share_apps::find(site);
    match &apps {
        // Laravel reads "0" as off too; Symfony reads "false" as on.
        Ok(a) if a.symfony => out.push(("APP_DEBUG", "0")),
        Ok(a) if a.laravel.is_empty() => {}
        // Not sure when it can't be read: the variable means nothing to an app that doesn't read it.
        _ => out.push(("APP_DEBUG", "false")),
    }
    if site.framework() == "wordpress" || apps.is_ok_and(|a| a.wordpress) {
        // Read by EnvKit's own plugin (wordpress_share.rs).
        out.push(("ENVKIT_SHARE_DEBUG", "0"));
    }
    out
}

/// A share block's debug switches: a visitor gets no error page with code, paths and settings,
/// while the site's own address keeps it. While the user lets visitors see them, only Debugbar is
/// off, which has a permission of its own.
pub fn debug_off_env(site: &Site) -> Vec<(&'static str, String)> {
    let mut out = if crate::sharing::share_tools::allowed(site, "debug") { vec![] } else { debug_switches(site) };
    if !crate::sharing::share_tools::allowed(site, "debugbar") && !crate::sharing::share_apps::find(site).is_ok_and(|a| a.laravel.is_empty()) {
        out.push(("DEBUGBAR_ENABLED", "false"));
    }
    out.into_iter().map(|(k, v)| (k, v.to_string())).collect()
}

/// nginxShareRewriteDirectives: the server-level body rewrite (`$host` is the public host the
/// request came in on). In an nginx string `\\` is one backslash, so the JSON form is doubled.
pub fn nginx_rewrite_directives(local_hosts: &[String], http: u16, https: u16) -> Vec<String> {
    let origins = local_origins(local_hosts, http, https);
    if origins.is_empty() {
        return vec![];
    }
    let mut lines = vec![
        "# Share host: links built from the .test address point at the public host (share-rewrite.ts).".to_string(),
        "sub_filter_once off;".to_string(),
        format!("sub_filter_types {};", SHARE_REWRITE_TYPES.join(" ")),
    ];
    for o in &origins {
        lines.push(format!("sub_filter '{o}' 'https://$host';"));
        lines.push(format!("sub_filter '{}' 'https:\\\\/\\\\/$host';", json_escaped_origin(o).replace('\\', "\\\\")));
    }
    lines
}

/// A regex alternation of the concrete local hostnames, dots escaped, or None.
fn local_hosts_pattern(local_hosts: &[String]) -> Option<String> {
    let hosts: Vec<String> = local_hosts.iter().filter(|h| !h.is_empty() && !h.contains('*')).map(|h| regex::escape(h)).collect();
    (!hosts.is_empty()).then(|| format!("(?:{})", hosts.join("|")))
}

/// nginxShareProxyRedirect: a redirect a proxied upstream built from the .test address goes
/// to the public host. Quoted: `#` starts an nginx comment outside quotes.
pub fn nginx_proxy_redirect(local_hosts: &[String]) -> Option<String> {
    let hosts = local_hosts_pattern(local_hosts)?;
    Some(format!("proxy_redirect \"~*^https?://{hosts}(?::\\d+)?([/?#].*)?$\" https://$host$1;"))
}

/// nginxShareLocationVar: the variable holding a share block's rewritten FastCGI `Location`.
/// nginx refuses a variable name that doesn't fit a 64-byte hash bucket (46 characters), so
/// the readable part is cut to 16 and a hash of the full name keeps it unique.
pub fn nginx_location_var(site_name: &str) -> String {
    let readable: String = site_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).take(16).collect();
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, site_name.as_bytes());
    let hash: String = digest.as_ref().iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("$envkit_share_loc_{readable}_{hash}")
}

/// nginxShareLocationMap: http-level; PHP's `Location` rewritten, or unchanged.
pub fn nginx_location_map(site_name: &str, local_hosts: &[String]) -> Option<String> {
    let hosts = local_hosts_pattern(local_hosts)?;
    Some(format!(
        "map $upstream_http_location {var} {{\n  \"~*^https?://{hosts}(?::\\d+)?(?<envkit_location_rest>[/?#].*)?$\" https://$host$envkit_location_rest;\n  default $upstream_http_location;\n}}",
        var = nginx_location_var(site_name)
    ))
}

/// Caddy's line for it, on whatever answers (PHP, a proxied app, Caddy itself). `{host}` is the
/// public host the request came in on. `defer`: without it Caddy looks at the header before there is one.
pub fn caddy_location(local_hosts: &[String]) -> Option<String> {
    let hosts = local_hosts_pattern(local_hosts)?;
    Some(format!("header {{\n\t\tLocation `(?i)^https?://{hosts}(?::\\d+)?([/?#].*)?$` `https://{{host}}$1`\n\t\tdefer\n\t}}"))
}

/// nginx makes its own redirects (a folder without its slash) absolute, with the port it listens on
/// here, which a visitor can't reach: in every location of `body` they stay without host and port.
/// Per location, not once for the server: a site's extra lines may set it there, and nginx refuses
/// a second one. An nginx without that directive (`relative` false) at least leaves its port out.
pub fn nginx_relative_redirects(body: &str, relative: bool) -> String {
    let directive = if relative { "absolute_redirect" } else { "port_in_redirect" };
    let mut out = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        out.push_str(line);
        let rest = line.trim_start();
        if rest.starts_with("location ") && rest.trim_end().ends_with('{') {
            out.push_str(&format!("{}    {directive} off;\n", &line[..line.len() - rest.len()]));
        }
    }
    out
}

/// What a visitor says about the address they are on. The tunnel comes from this computer, which
/// EnvKit tells Laravel to trust (octane::ensure_trusted_proxies): a link in a password mail or a
/// redirect would get the visitor's host, folder or port. None of them reaches the app. What is left
/// is right by itself: `Host` is the share's name, and without a port header an address on https is
/// on port 443. The scheme is always [`PROTO`]: the public address is https.
pub const FORGED: [&str; 4] = ["X-Forwarded-Host", "X-Forwarded-Prefix", "X-Forwarded-Port", "Forwarded"];
pub const PROTO: (&str, &str) = ("X-Forwarded-Proto", "https");
/// Old Symfony takes the path from these two, past the share's 404.
pub const FORGED_PATH: [&str; 2] = ["X-Original-URL", "X-Rewrite-URL"];

/// The same as PHP's request variables, with the port of the public address (Apache and Caddy say
/// 443 by themselves). nginx leaves a header out whose variable is empty.
pub fn fastcgi_env() -> Vec<(&'static str, String)> {
    let mut out: Vec<(&str, String)> = ["HTTP_X_FORWARDED_HOST", "HTTP_X_FORWARDED_PREFIX", "HTTP_X_FORWARDED_PORT", "HTTP_FORWARDED", "HTTP_X_ORIGINAL_URL", "HTTP_X_REWRITE_URL"].map(|k| (k, String::new())).into();
    out.push(("HTTP_X_FORWARDED_PROTO", PROTO.1.into()));
    out.push(("SERVER_PORT", "443".into()));
    out
}

/// Every spelling of `name` an app reads as the same header: PHP makes `-` and `_` one.
fn spellings(name: &str) -> Vec<String> {
    name.split('-').fold(vec![], |all: Vec<String>, word| if all.is_empty() { vec![word.into()] } else { all.iter().flat_map(|a| [format!("{a}-{word}"), format!("{a}_{word}")]).collect() })
}

/// Apache's lines for it. A proxied app gets `X-Forwarded-Host` from mod_proxy itself, after these.
pub fn apache_request_headers() -> String {
    let unset: String = FORGED.iter().chain(&FORGED_PATH).chain([&PROTO.0]).flat_map(|h| spellings(h)).map(|h| format!("  RequestHeader unset {h}\n")).collect();
    format!("{unset}  RequestHeader set {} {}\n", PROTO.0, PROTO.1)
}

/// Caddy's lines for it: `*` takes what stands before the last separator, in every spelling.
pub fn caddy_request_headers() -> Vec<String> {
    let mut out: Vec<String> = ["original-url", "rewrite-url", "forwarded-host", "forwarded-prefix", "forwarded-port", "forwarded-proto"].iter().flat_map(|h| [format!("request_header -*{h}"), format!("request_header -*{}", h.replace('-', "_"))]).collect();
    out.extend(["request_header -Forwarded".into(), format!("request_header {} {}", PROTO.0, PROTO.1)]);
    out
}

/// Whether the block around line `at` sets this request header for its upstream.
fn sets_header(lines: &[&str], at: usize, header: &str) -> bool {
    let braces = |l: &str| l.matches('{').count() as i32 - l.matches('}').count() as i32;
    let inside = |rest: &mut dyn Iterator<Item = &&str>, sign: i32| {
        let mut depth = 0;
        rest.take_while(|l| {
            depth += sign * braces(l);
            depth >= 0
        })
        .any(|l| l.trim_start().to_lowercase().starts_with(&format!("proxy_set_header {} ", header.to_lowercase())))
    };
    inside(&mut lines[..at].iter().rev(), -1) || inside(&mut lines[at + 1..].iter(), 1)
}

/// Every proxied upstream of a share block gets none of [`FORGED`] and [`FORGED_PATH`] and, for the
/// link rewrite, is asked for an `uncompressed` body. After each `proxy_pass`, since a location's
/// own proxy_set_header hides the server-level ones. A header the location sets itself stays.
pub fn nginx_share_upstreams(body: &str, uncompressed: bool) -> String {
    // The local web server's port is nothing a visitor can reach.
    let body = body.replace("proxy_set_header X-Forwarded-Port $server_port;", "proxy_set_header X-Forwarded-Port 443;").replace("proxy_set_header X-Forwarded-Proto $scheme;", "proxy_set_header X-Forwarded-Proto https;");
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out = String::with_capacity(body.len());
    for (i, &line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let rest = &line[indent.len()..];
        if rest.starts_with("proxy_pass ") && rest.ends_with(';') && !rest[..rest.len() - 1].contains(';') {
            let mut add = |h: &str, v: &str| out.push_str(&format!("\n{indent}proxy_set_header {h} {v};"));
            if uncompressed {
                add("Accept-Encoding", "\"\"");
            }
            for (h, v) in FORGED_PATH.iter().chain(&FORGED).map(|h| (*h, "\"\"")).chain([PROTO]) {
                if !sets_header(&lines, i, h) {
                    add(h, v);
                }
            }
        }
    }
    out
}

/// apacheShareRewriteBlock: the rewrite and APP_URL for a share vhost pair, one `<If>` per public
/// host because `Substitute` takes no variables. mod_substitute is optional, hence the guards.
pub fn apache_rewrite_block(site: &Site, local_hosts: &[String], public_hosts: &[String], http: u16, https: u16) -> String {
    let origins = local_origins(local_hosts, http, https);
    if origins.is_empty() || public_hosts.is_empty() {
        return String::new();
    }
    let mut out: Vec<String> = vec![
        "  # Share host: links built from the .test address point at the public host (share-rewrite.ts).".into(),
        "  <IfModule substitute_module>".into(),
        "    <IfModule headers_module>".into(),
        "      RequestHeader unset Accept-Encoding".into(),
        "    </IfModule>".into(),
        "    SubstituteMaxLineLength 16m".into(),
        format!("    AddOutputFilterByType SUBSTITUTE text/html {}", SHARE_REWRITE_TYPES.join(" ")),
        "  </IfModule>".into(),
    ];
    if let Some(hosts) = local_hosts_pattern(local_hosts) {
        let re = format!("(?i)^https?://{hosts}(?::\\d+)?(?=[/?#]|$)");
        out.push("  <IfModule headers_module>".into());
        for host in public_hosts {
            let when = format!("\"expr=%{{SERVER_NAME}} == '{host}'\"");
            out.push(format!("    Header edit Location \"{re}\" \"https://{host}\" {when}"));
            out.push(format!("    Header always edit Location \"{re}\" \"https://{host}\" {when}"));
        }
        out.push("  </IfModule>".into());
    }
    for host in public_hosts {
        let to = format!("https://{host}");
        out.push(format!("  <If \"%{{SERVER_NAME}} == '{host}'\">"));
        let env = app_url_env(site, &to);
        if !env.is_empty() {
            out.push("    <IfModule env_module>".into());
            for (k, v) in env {
                out.push(format!("      SetEnv {k} {v}"));
            }
            out.push("    </IfModule>".into());
        }
        out.push("    <IfModule substitute_module>".into());
        for o in &origins {
            out.push(format!("      Substitute \"s|{o}|{to}|in\""));
            out.push(format!("      Substitute \"s|{}|{}|in\"", json_escaped_origin(o), json_escaped_origin(&to)));
        }
        out.push("    </IfModule>".into());
        out.push("  </If>".into());
    }
    out.join("\n")
}

/// nginx-modules.ts nginxHasSubFilter: whether an nginx binary was built with
/// `ngx_http_sub_module`. nginx has no `<IfModule>` (an unknown directive stops it), so a share
/// block only gets the body rewrite when this is true. EnvKit's own macOS builds up to 1.26.2
/// lack it. Cached per binary path, size and mtime; a failed spawn is not cached.
pub fn nginx_has_sub_filter(binary: Option<&Path>) -> bool {
    type Key = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    static CACHE: std::sync::Mutex<Vec<(Key, bool)>> = std::sync::Mutex::new(Vec::new());
    let Some(binary) = binary else { return false };
    let Ok(meta) = std::fs::metadata(binary) else { return false };
    if !meta.is_file() {
        return false;
    }
    let key: Key = (binary.to_path_buf(), meta.len(), meta.modified().ok());
    if let Some((_, v)) = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|(k, _)| *k == key) {
        return *v;
    }
    let mut cmd = crate::base::process::std_command(binary);
    cmd.arg("-V").stdin(std::process::Stdio::null());
    let Ok(out) = cmd.output() else { return false };
    // nginx prints its build flags to stderr.
    let text = format!("{}{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let has = regex::Regex::new(r"--with-http_sub_module\b").map(|re| re.is_match(&text)).unwrap_or(false);
    CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((key, has));
    has
}

/// Whether the nginx the engine runs knows `absolute_redirect` (1.11.8 and newer). An older one,
/// kept from an earlier install, refuses the whole file over it. A version that can't be read
/// counts as new: every nginx EnvKit offers has it.
pub fn nginx_has_absolute_redirect(data: &crate::base::paths::DataDir) -> bool {
    let nginx = crate::settings::manifest::builtin().ok().and_then(|all| all.into_iter().find(|m| m.id == "nginx"));
    nginx.and_then(|m| m.nginx_version(&m.resolve_binary(data)?)).is_none_or(|v| v >= (1, 11, 8))
}

/// The nginx binary the engine runs (the active install, else the one on PATH).
pub fn nginx_binary(data: &crate::base::paths::DataDir) -> Option<std::path::PathBuf> {
    crate::settings::manifest::builtin().ok()?.into_iter().find(|m| m.id == "nginx")?.resolve_binary(data)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn debug_off_env_follows_the_framework() {
        let t = tempfile::tempdir().unwrap();
        let mk = |name: &str, file: &str| {
            let f = t.path().join(name).join(file);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "").unwrap();
            Site { name: name.into(), root: t.path().join(name), ..Default::default() }
        };
        let (laravel, symfony, codeigniter) = (mk("l", "artisan"), mk("s", "bin/console"), mk("c", "spark"));
        let wordpress = Site { framework: Some("wordpress".into()), ..mk("w", "wp-config.php") };
        let debugbar_off = ("DEBUGBAR_ENABLED", "false".to_string());
        assert_eq!(debug_off_env(&laravel), [("APP_DEBUG", "false".to_string()), debugbar_off.clone()]);
        assert_eq!(debug_off_env(&symfony), [("APP_DEBUG", "0".to_string())]);
        assert_eq!(debug_off_env(&wordpress), [("ENVKIT_SHARE_DEBUG", "0".to_string())]);
        assert!(debug_off_env(&codeigniter).is_empty());
        let allow = |ids: &[&str], s: &Site| debug_off_env(&Site { share_allow: ids.iter().map(|i| i.to_string()).collect(), ..s.clone() });
        assert_eq!(allow(&["debug"], &laravel), [debugbar_off], "full error pages don't open Debugbar");
        assert!(allow(&["debug", "debugbar"], &laravel).is_empty() && allow(&["debug"], &symfony).is_empty());
    }

    fn shop() -> Site {
        Site { name: "shop".into(), root: "/srv/shop".into(), framework: Some("laravel".into()), aliases: vec!["*.shop.test".into(), "www.shop.test".into()], ..Default::default() }
    }

    #[test]
    fn local_origins_match_share_rewrite_ts() {
        let hosts = vec!["shop.test".to_string(), "*.shop.test".into(), "www.shop.test".into()];
        assert_eq!(local_origins(&hosts, 80, 443), ["https://shop.test", "http://shop.test", "https://www.shop.test", "http://www.shop.test"]);
        assert_eq!(local_origins(&["shop.test".into()], 8080, 8443), ["https://shop.test:8443", "http://shop.test:8080", "https://shop.test", "http://shop.test"]);
        assert!(local_origins(&[], 80, 443).is_empty());
        assert_eq!(json_escaped_origin("https://shop.test"), "https:\\/\\/shop.test");
    }

    #[test]
    fn nginx_directives_are_byte_for_byte_electron() {
        let hosts = vec!["shop.test".to_string(), "*.shop.test".into(), "www.shop.test".into()];
        let d = nginx_rewrite_directives(&hosts, 80, 443).join("\n");
        assert!(d.contains("sub_filter_once off;"));
        assert!(d.contains("sub_filter_types application/json application/ld+json application/xml text/xml application/rss+xml application/atom+xml;"));
        assert!(d.contains("sub_filter 'https://shop.test' 'https://$host';"));
        assert!(d.contains("sub_filter 'http://www.shop.test' 'https://$host';"));
        assert!(d.contains("sub_filter 'https:\\\\/\\\\/shop.test' 'https:\\\\/\\\\/$host';"), "{d}");
        assert!(!d.contains("*.shop.test"));
        let local = vec!["shop.test".to_string(), "www.shop.test".into()];
        assert_eq!(nginx_proxy_redirect(&local).unwrap(), "proxy_redirect \"~*^https?://(?:shop\\.test|www\\.shop\\.test)(?::\\d+)?([/?#].*)?$\" https://$host$1;");
        assert_eq!(nginx_location_var("shop"), "$envkit_share_loc_shop_5042d146");
        let map = nginx_location_map("shop", &local).unwrap();
        assert!(map.starts_with("map $upstream_http_location $envkit_share_loc_shop_5042d146 {"), "{map}");
        assert!(map.contains("\"~*^https?://(?:shop\\.test|www\\.shop\\.test)(?::\\d+)?(?<envkit_location_rest>[/?#].*)?$\" https://$host$envkit_location_rest;"), "{map}");
        assert!(map.contains("default $upstream_http_location;"));
        // Short and unique variable names.
        let names: Vec<String> = ["my-very-long-laravel-ecommerce-project-name", "my-shop", "my_shop"].iter().map(|n| nginx_location_var(n)).collect();
        assert!(names.iter().all(|n| n.len() - 1 <= 46), "{names:?}");
        assert_eq!(names.iter().collect::<std::collections::HashSet<_>>().len(), 3);
    }

    #[test]
    fn a_proxied_app_on_a_share_gets_no_header_a_visitor_made_up() {
        let made = nginx_share_upstreams("  location / {\n    proxy_pass http://a;\n  }\n  location /b {\n    proxy_set_header X-Forwarded-Host $host;\n    if ($x) { set $y 1; }\n    proxy_pass $up;\n    proxy_set_header X-Forwarded-Port $server_port;\n    proxy_set_header X-Forwarded-Proto $scheme;\n  }", true);
        let (a, b) = made.split_once("location /b").unwrap();
        for h in ["Accept-Encoding", "X-Original-URL", "X-Rewrite-URL", "X-Forwarded-Host", "X-Forwarded-Prefix", "X-Forwarded-Port", "Forwarded"] {
            assert!(a.contains(&format!("\n    proxy_set_header {h} \"\";")), "{h}: {made}");
        }
        assert!(a.contains("X-Forwarded-Proto https;"), "{made}");
        // What the location sets is set once, with the port and the scheme the visitor is on.
        for line in ["X-Forwarded-Host $host;", "X-Forwarded-Port 443;", "X-Forwarded-Proto https;", "X-Forwarded-Prefix \"\";"] {
            assert_eq!(b.matches(line.split(' ').next().unwrap()).count(), 1, "{made}");
            assert!(b.contains(line), "{line}: {made}");
        }
        assert!(!nginx_share_upstreams("  proxy_pass http://a;", false).contains("Accept-Encoding"));
        assert_eq!(spellings("X-Forwarded-Host"), ["X-Forwarded-Host", "X-Forwarded_Host", "X_Forwarded-Host", "X_Forwarded_Host"]);
    }

    #[test]
    fn apache_block_matches_share_rewrite_ts() {
        const OWN: &str = "demo.example.com";
        const QUICK: &str = "fuzzy-cats.trycloudflare.com";
        let local = vec!["shop.test".to_string(), "www.shop.test".into()];
        let out = apache_rewrite_block(&shop(), &local, &[OWN.into(), QUICK.into()], 80, 443);
        assert!(out.contains(&format!("<If \"%{{SERVER_NAME}} == '{OWN}'\">")));
        assert!(out.contains(&format!("<If \"%{{SERVER_NAME}} == '{QUICK}'\">")));
        assert!(out.contains(&format!("Substitute \"s|https://shop.test|https://{OWN}|in\"")));
        assert!(out.contains(&format!("Substitute \"s|https:\\/\\/shop.test|https:\\/\\/{QUICK}|in\"")));
        assert!(out.contains("AddOutputFilterByType SUBSTITUTE text/html application/json"));
        assert!(out.contains("RequestHeader unset Accept-Encoding"));
        assert!(out.contains(&format!("SetEnv APP_URL https://{OWN}")));
        let re = "(?i)^https?://(?:shop\\.test|www\\.shop\\.test)(?::\\d+)?(?=[/?#]|$)";
        assert!(out.contains(&format!("Header edit Location \"{re}\" \"https://{OWN}\" \"expr=%{{SERVER_NAME}} == '{OWN}'\"")), "{out}");
        assert!(out.contains(&format!("Header always edit Location \"{re}\" \"https://{QUICK}\" \"expr=%{{SERVER_NAME}} == '{QUICK}'\"")));
        let wp = Site { framework: Some("wordpress".into()), ..shop() };
        let out = apache_rewrite_block(&wp, &local, &[OWN.into()], 80, 443);
        assert!(out.contains(&format!("SetEnv ENVKIT_SHARE_URL https://{OWN}")) && !out.contains("APP_URL"));
    }

    #[test]
    fn caddy_rewrites_the_location_of_the_sites_own_names_only() {
        assert_eq!(caddy_location(&["*.shop.test".into()]), None);
        let line = caddy_location(&["shop.test".into(), "*.shop.test".into(), "www.shop.test".into()]).unwrap();
        let re = regex::Regex::new(line.split('`').nth(1).unwrap()).unwrap();
        let sent = |to: &str| re.replace_all(to, line.split('`').nth(3).unwrap().replace("{host}", "demo.example.com")).into_owned();
        for (to, visitor) in [("https://shop.test/a?b=1#c", "https://demo.example.com/a?b=1#c"), ("http://WWW.shop.test:8080", "https://demo.example.com"), ("https://shop.test?x", "https://demo.example.com?x")] {
            assert_eq!(sent(to), visitor);
        }
        for other in ["/login", "//shop.test/", "https://shop.test.evil.example/", "https://shop.test@evil.example/", "https://shop.test:x@evil.example/", "https://a.shop.test/", "https://shopxtest/", "https://evil.example/?to=https://shop.test/"] {
            assert_eq!(sent(other), other);
        }
    }

    #[test]
    fn nginx_makes_no_absolute_redirect_in_a_location() {
        let made = nginx_relative_redirects("        index index.php;\n        location / {\n            try_files $uri $uri/;\n        }\n        location ~ \\.php$ {\n        }\n        # location of nothing {\n", true);
        assert_eq!(made, "        index index.php;\n        location / {\n            absolute_redirect off;\n            try_files $uri $uri/;\n        }\n        location ~ \\.php$ {\n            absolute_redirect off;\n        }\n        # location of nothing {\n");
        assert_eq!(nginx_relative_redirects("location / {\n}\n", false), "location / {\n    port_in_redirect off;\n}\n");
    }

    #[test]
    fn blocks_split_open_and_protected() {
        let mut s = shop();
        assert!(share_blocks(&s, "test").is_empty());
        s.share_subdomain = Some("shop-demo".into());
        s.share_quick_host = Some("fuzzy-cats.trycloudflare.com".into());
        // No password: one open block for every public host.
        let b = share_blocks(&s, "test");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].names, ["shop-demo.envkit.net", "fuzzy-cats.trycloudflare.com"]);
        assert_eq!(b[0].local_hosts, ["shop.test", "*.shop.test", "www.shop.test"]);
        // A password: the quick tunnel's host stays open, the others behind the login.
        s.share_auth = Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" }));
        let b = share_blocks(&s, "test");
        assert_eq!(b.iter().map(|b| (b.names.clone(), b.protected)).collect::<Vec<_>>(), vec![(vec!["fuzzy-cats.trycloudflare.com".to_string()], false), (vec!["shop-demo.envkit.net".to_string()], true)]);
        assert!(closed_share_hosts(&s, false).is_empty());
        assert_eq!(closed_share_hosts(&s, true), ["shop-demo.envkit.net"]);
        // A damaged one: no block for the hosts it covered.
        let login = s.share_auth.replace(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw" }));
        assert_eq!(share_blocks(&s, "test").iter().flat_map(|b| b.names.clone()).collect::<Vec<_>>(), ["fuzzy-cats.trycloudflare.com"]);
        assert_eq!(closed_share_hosts(&s, false), ["shop-demo.envkit.net"]);
        s.share_auth = login;
        s.asleep = true;
        assert!(share_blocks(&s, "test").is_empty());
    }

    #[test]
    fn sub_filter_probe_reads_the_build_flags() {
        assert!(!nginx_has_sub_filter(None));
        assert!(!nginx_has_sub_filter(Some(Path::new("/nonexistent/nginx"))));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let d = tempfile::tempdir().unwrap();
            for (name, flags, want) in [("with", "--with-http_ssl_module --with-http_sub_module --with-pcre", true), ("without", "--with-http_ssl_module --with-http_stub_status_module", false)] {
                let f = d.path().join(name);
                std::fs::write(&f, format!("#!/bin/sh\necho 'configure arguments: {flags}' >&2\n")).unwrap();
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
                assert_eq!(nginx_has_sub_filter(Some(&f)), want, "{name}");
            }
        }
    }
}
