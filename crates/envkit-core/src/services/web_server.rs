//! The active web server (Electron's engine/web-server.ts and setWebServer): nginx, Caddy,
//! Apache and FrankenPHP on Windows and macOS. Apache on macOS is new in this app (Electron
//! offered it on Windows only; .htaccess sites on a Mac). The Electron app
//! has no Linux FrankenPHP build, so choosing it on Linux is refused with that reason instead of
//! a half-working switch. Apache on Linux gets Electron's own refusal.

pub const IDS: &[&str] = &["nginx", "apache", "caddy", "frankenphp"];

/// The servers this build can run on this OS.
#[cfg(windows)]
pub const AVAILABLE: &[&str] = &["nginx", "apache", "caddy", "frankenphp"];
#[cfg(target_os = "macos")]
pub const AVAILABLE: &[&str] = &["nginx", "apache", "caddy", "frankenphp"];
#[cfg(not(any(windows, target_os = "macos")))]
pub const AVAILABLE: &[&str] = &["nginx", "caddy"];

pub fn is_id(id: &str) -> bool {
    IDS.contains(&id)
}

pub fn label(id: &str) -> &'static str {
    match id {
        "apache" => "Apache",
        "caddy" => "Caddy",
        "frankenphp" => "FrankenPHP",
        _ => "Nginx",
    }
}

fn labels(sep: &str, last: &str) -> String {
    let all: Vec<&str> = AVAILABLE.iter().map(|i| label(i)).collect();
    match all.split_last() {
        Some((tail, rest)) if !rest.is_empty() => format!("{}{last}{tail}", rest.join(sep)),
        _ => all.join(sep),
    }
}

/// Why `id` can't be chosen, in Electron's words where it has them.
pub fn problem(id: &str) -> Option<String> {
    if !is_id(id) {
        return Some(format!("Unknown web server: {id}"));
    }
    if AVAILABLE.contains(&id) {
        return None;
    }
    if id == "apache" {
        return Some(format!("Apache is not available on this platform — the web servers here are {}.", labels(", ", ", ")));
    }
    Some(format!("{} is not available in this build yet — the web servers here are {}.", label(id), labels(", ", " and ")))
}

/// "A", "A or B", "A, B or C" (Electron's orList).
fn or_list(labels: &[&str]) -> String {
    match labels.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => labels.join(""),
    }
}

/// Electron's webServerPreconditionError: adding a site needs the SELECTED web server installed
/// (#244: an Apache-only install with Apache selected was refused because only nginx counted).
/// `installed` are the installed servers; None when fine, else the message to return. The two
/// messages keep the prefixes the error reporter's benign filter matches.
pub fn precondition_error(selected: &str, installed: &[&str], missing: impl FnOnce() -> String) -> Option<String> {
    let installed: Vec<&str> = AVAILABLE.iter().copied().filter(|id| installed.contains(id)).collect();
    if installed.is_empty() {
        return Some(missing());
    }
    let selected = unit(selected);
    if installed.contains(&selected) {
        return None;
    }
    let sel = label(selected);
    let others = or_list(&installed.iter().map(|i| label(i)).collect::<Vec<_>>());
    Some(format!("{sel} is the selected web server, but it is not installed. Switch the web server to {others} in Settings → Web server (or install {sel} from Services), then add or share a site."))
}

/// The supervisor unit that serves sites: an unknown or unavailable value falls back to nginx.
pub fn unit(configured: &str) -> &'static str {
    match configured {
        "caddy" => "caddy",
        "apache" if AVAILABLE.contains(&"apache") => "apache",
        "frankenphp" if AVAILABLE.contains(&"frankenphp") => "frankenphp",
        _ => "nginx",
    }
}

/// The web servers turned on to also run next to the active one (#234), in a fixed order:
/// stored ids this build can run, never the active one.
pub fn extras(active: &str, stored: &[String]) -> Vec<&'static str> {
    let active = unit(active);
    AVAILABLE.iter().copied().filter(|id| *id != active && stored.iter().any(|s| s == id)).collect()
}

/// A web server's own HTTP and HTTPS ports (Settings → Ports).
pub fn ports(p: &crate::settings::config::Ports, id: &str) -> (u16, u16) {
    match id {
        "apache" => (p.apache_http, p.apache_https),
        "caddy" => (p.caddy_http, p.caddy_https),
        "frankenphp" => (p.frankenphp_http, p.frankenphp_https),
        _ => (p.http, p.https),
    }
}

/// The ports sites are served on: the ACTIVE web server's own (webServerPorts). `ports.http` /
/// `ports.https` are nginx's own, which differ from the sites' while nginx only runs as an extra
/// server (#234), so a site URL, a doctor probe or an env suggestion reads this, never those.
pub fn site_ports(cfg: &crate::settings::config::Config) -> (u16, u16) {
    ports(&cfg.ports, unit(&cfg.web_server))
}

/// Every port the web servers that run bind: the active one's and each extra one's.
pub fn running_web_ports(cfg: &crate::settings::config::Config) -> Vec<u16> {
    std::iter::once(unit(&cfg.web_server))
        .chain(extras(&cfg.web_server, &cfg.extra_web_servers))
        .flat_map(|id| {
            let (h, s) = ports(&cfg.ports, id);
            [h, s]
        })
        .collect()
}

pub fn set_ports(p: &mut crate::settings::config::Ports, id: &str, (http, https): (u16, u16)) {
    match id {
        "apache" => (p.apache_http, p.apache_https) = (http, https),
        "caddy" => (p.caddy_http, p.caddy_https) = (http, https),
        "frankenphp" => (p.frankenphp_http, p.frankenphp_https) = (http, https),
        _ => (p.http, p.https) = (http, https),
    }
}

/// `scheme://host[:port]`, the port left out when it is the scheme's own.
pub fn url(scheme: &str, host: &str, port: u16) -> String {
    match (scheme, port) {
        ("https", 443) | ("http", 80) => format!("{scheme}://{host}"),
        _ => format!("{scheme}://{host}:{port}"),
    }
}

/// The ports a web server gets when it is turned on next to the active one and its own ports
/// are taken (by default every server has 80/443).
pub fn extra_default_ports(id: &str) -> (u16, u16) {
    match id {
        "apache" => (8080, 8443),
        "caddy" => (8081, 8444),
        "frankenphp" => (8082, 8445),
        _ => (8083, 8446),
    }
}

/// Every port EnvKit itself uses while `cfg`'s web servers run, labelled: the services' ports
/// (Settings → Ports), `raw` (the ports kept only in config.toml: Valkey, Typesense, …), the
/// active web server's and each extra one's. Inactive web servers that don't also run are left
/// out (they all default to 80/443 and never run together).
pub fn used_ports(cfg: &crate::settings::config::Config, raw: &[(String, u16)]) -> Vec<(String, u16)> {
    let p = &cfg.ports;
    let mut out: Vec<(String, u16)> = [
        ("PHP FastCGI", p.php_fpm),
        ("MySQL / MariaDB", p.mysql),
        ("PostgreSQL", p.postgres),
        ("Redis", p.redis),
        ("Memcached", p.memcached),
        ("Mailpit SMTP", p.mailpit_smtp),
        ("Mailpit web UI", p.mailpit_http),
        ("MongoDB", p.mongodb),
    ]
    .into_iter()
    .map(|(l, v)| (l.to_string(), v))
    .chain(raw.iter().cloned())
    .collect();
    for id in std::iter::once(unit(&cfg.web_server)).chain(extras(&cfg.web_server, &cfg.extra_web_servers)) {
        let (http, https) = ports(p, id);
        out.push((format!("{} HTTP", label(id)), http));
        out.push((format!("{} HTTPS", label(id)), https));
    }
    for s in &cfg.sites {
        if let Some(lan) = s.lan_port {
            out.push((format!("the LAN port of site \"{}\"", s.name), lan));
        }
    }
    out
}

/// Why the extra web servers' ports can't be used as `cfg` has them: one of them is also
/// another EnvKit port (`used_ports`). None when no extra server runs, so nothing changes for
/// an install that never turns one on.
pub fn extra_port_clash(cfg: &crate::settings::config::Config, raw: &[(String, u16)]) -> Option<String> {
    let used = used_ports(cfg, raw);
    for id in extras(&cfg.web_server, &cfg.extra_web_servers) {
        let (http, https) = ports(&cfg.ports, id);
        for (kind, port) in [("HTTP", http), ("HTTPS", https)] {
            let me = format!("{} {kind}", label(id));
            if let Some((other, _)) = used.iter().find(|(l, p)| *p == port && *l != me) {
                return Some(format!("{me} port {port} is also {other}'s port. Pick another port for {} in Settings → Ports.", label(id)));
            }
        }
    }
    None
}

/// A web server whose HTTP and HTTPS ports `next` makes the same: it can't start on them (nginx:
/// `a duplicate listen 0.0.0.0:8080`). Only a server whose ports changed from `before` is
/// checked, so a pair saved like that earlier never blocks saving another port.
pub fn same_http_https_port(before: &crate::settings::config::Ports, next: &crate::settings::config::Ports) -> Option<String> {
    ["nginx", "apache", "caddy", "frankenphp"].into_iter().find_map(|id| {
        let (http, https) = ports(next, id);
        let name = label(id);
        (http == https && ports(before, id) != (http, https))
            .then(|| format!("{name} HTTP port {http} is also {name} HTTPS's port. Pick another port for {name} in Settings → Ports."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// nginx's HTTP and HTTPS ports both saved as 8080, so
    /// it stopped and `nginx: [emerg] a duplicate listen 0.0.0.0:8080` was the only answer.
    #[test]
    fn one_port_for_http_and_https_is_refused_only_when_it_is_new() {
        let before = crate::settings::config::Ports::default();
        for id in ["nginx", "apache", "caddy", "frankenphp"] {
            let mut next = before.clone();
            assert_eq!(same_http_https_port(&before, &next), None);
            set_ports(&mut next, id, (8080, 8443));
            assert_eq!(same_http_https_port(&before, &next), None, "{id}");
            set_ports(&mut next, id, (8080, 8080));
            let name = label(id);
            let e = same_http_https_port(&before, &next).unwrap();
            assert_eq!(e, format!("{name} HTTP port 8080 is also {name} HTTPS's port. Pick another port for {name} in Settings → Ports."));
            // The user's own input, answered in the window: not an EnvKit error to report.
            assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:ports:set': Error: {e}")));
            // Saved like that by an older version: another port can still be changed.
            let mut later = next.clone();
            later.redis = 6390;
            assert_eq!(same_http_https_port(&next, &later), None, "{id}");
        }
        // The report itself stays one: any other way to get there is EnvKit's fault.
        assert!(!crate::app::error_report::is_benign("Error occurred in handler for 'envkit:ports:set': Error: The ports are saved, but not every service came back on them:\n\nnginx didn't start on port 8080, 8080: nginx exited while starting (exit status: 1): nginx: [emerg] a duplicate listen 0.0.0.0:8080 in ~/Library/Application Support/envkit/conf/nginx/nginx.conf:37"));
    }

    #[test]
    fn extras_and_their_port_clashes() {
        use crate::settings::config::Config;
        let mut cfg = Config::default();
        assert!(extras(&cfg.web_server, &cfg.extra_web_servers).is_empty());
        assert_eq!(extra_port_clash(&cfg, &[]), None, "no extra server: never a clash");
        cfg.extra_web_servers = vec!["caddy".into(), "nginx".into(), "iis".into()];
        assert_eq!(extras(&cfg.web_server, &cfg.extra_web_servers), vec!["caddy"], "never the active one");
        // Caddy keeps the default 80/443: the active nginx has them.
        assert_eq!(extra_port_clash(&cfg, &[]).as_deref(), Some("Caddy HTTP port 80 is also Nginx HTTP's port. Pick another port for Caddy in Settings → Ports."));
        set_ports(&mut cfg.ports, "caddy", extra_default_ports("caddy"));
        assert_eq!(ports(&cfg.ports, "caddy"), (8081, 8444));
        assert_eq!(extra_port_clash(&cfg, &[]), None);
        assert!(extra_port_clash(&cfg, &[("Typesense API".into(), 8444)]).unwrap().contains("Caddy HTTPS port 8444 is also Typesense API's port"));
        cfg.ports.mailpit_http = 8081;
        assert!(extra_port_clash(&cfg, &[]).unwrap().starts_with("Caddy HTTP port 8081 is also Mailpit web UI's port"));
        cfg.ports.mailpit_http = 8025;
        cfg.ports.caddy_https = 8081;
        assert!(extra_port_clash(&cfg, &[]).unwrap().starts_with("Caddy HTTP port 8081 is also Caddy HTTPS's port"));
    }

    /// Review fix: nginx as an extra moves `ports.http/https` (nginx's own), never the sites'.
    #[test]
    fn site_ports_are_the_active_servers_not_an_extra_nginxs() {
        use crate::settings::config::Config;
        let mut cfg = Config::default();
        assert_eq!(site_ports(&cfg), (80, 443), "nginx active: unchanged for existing installs");
        assert_eq!(running_web_ports(&cfg), vec![80, 443]);
        if !AVAILABLE.contains(&"apache") {
            return;
        }
        cfg.web_server = "apache".into();
        cfg.extra_web_servers = vec!["nginx".into()];
        set_ports(&mut cfg.ports, "nginx", extra_default_ports("nginx"));
        assert_eq!(site_ports(&cfg), (80, 443), "the sites stay on Apache's ports");
        assert_eq!(running_web_ports(&cfg), vec![80, 443, 8083, 8446]);
        cfg.ports.apache_https = 8443;
        assert_eq!(site_ports(&cfg), (80, 8443));
        cfg.extra_web_servers.clear();
        assert_eq!(site_ports(&cfg), (80, 8443), "an extra nginx turned off keeps its ports, the sites don't follow them");
        assert_eq!(running_web_ports(&cfg), vec![80, 8443]);
    }

    #[test]
    fn ids_and_refusals() {
        assert_eq!(problem("caddy"), None);
        assert_eq!(problem("nginx"), None);
        assert_eq!(problem("iis").as_deref(), Some("Unknown web server: iis"));
        assert_eq!((unit("caddy"), unit("nginx")), ("caddy", "nginx"));
        if cfg!(any(windows, target_os = "macos")) {
            // Apache on macOS too (EnvKit's own build, PHP through php-fpm).
            assert_eq!((problem("apache"), problem("frankenphp")), (None, None));
            assert_eq!((unit("apache"), unit("frankenphp")), ("apache", "frankenphp"));
        } else {
            assert_eq!(problem("apache").as_deref(), Some("Apache is not available on this platform — the web servers here are Nginx, Caddy."));
            assert_eq!(unit("apache"), "nginx");
            assert_eq!(problem("frankenphp").as_deref(), Some("FrankenPHP is not available in this build yet — the web servers here are Nginx and Caddy."));
            assert_eq!(unit("frankenphp"), "nginx");
        }
    }
}
