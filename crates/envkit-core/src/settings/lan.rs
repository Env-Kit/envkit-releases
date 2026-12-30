//! LAN access (Electron's lan-access.ts, lan-port.ts and lan-share.ts): `general.lan_access`
//! (unset or true = the web server listens on every IPv4 interface, false = loopback only),
//! a site's own plain-HTTP LAN ports, the site this computer's IP address opens, and the "open from another device" info.

use std::net::Ipv4Addr;

use serde_json::{json, Value};

use crate::settings::config::{Config, Site};

/// The address part of nginx `listen` lines: `[""]` (every IPv4 interface) with LAN access
/// on, else loopback (and `[::1]` only when the OS has it: `listen [::1]` stops nginx on a
/// machine with IPv6 off).
pub fn listen_hosts(lan_access: bool, has_v6_loopback: bool) -> Vec<&'static str> {
    match (lan_access, has_v6_loopback) {
        (true, _) => vec![""],
        (false, true) => vec!["127.0.0.1:", "[::1]:"],
        (false, false) => vec!["127.0.0.1:"],
    }
}

/// Whether a listener on `addr` blocks the web server from its port. With LAN access on it binds
/// every interface, so any listener does. With it off it binds only 127.0.0.1 and [::1], so a
/// listener on another specific address leaves it free (envkit-releases#245: Docker publishing
/// 127.0.0.2:80 was named as Nginx's port conflict). A wildcard listener (0.0.0.0, [::]) or one
/// on our own loopback still counts.
pub fn web_listener_conflicts(lan_access: bool, addr: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    let addr = match addr {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    lan_access || addr.is_unspecified() || addr == IpAddr::V4(Ipv4Addr::LOCALHOST) || addr == IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
}

/// macOS refuses an unprivileged loopback bind below 1024 while allowing the wildcard, so
/// LAN access can't be turned off there with web ports under 1024.
pub fn macos_loopback_port_blocker(ports: &[u16], is_macos: bool, is_root: bool) -> Option<u16> {
    if !is_macos || is_root {
        return None;
    }
    ports.iter().copied().find(|p| *p < 1024)
}

pub fn blocker_message(port: u16) -> String {
    format!("macOS only lets an administrator bind 127.0.0.1 to a port below 1024, and the web server uses port {port}. Move its ports to 1024 or higher in Settings → Ports first.")
}

pub fn is_private(a: Ipv4Addr) -> bool {
    let [x, y, ..] = a.octets();
    x == 10 || (x == 172 && (16..=31).contains(&y)) || (x == 192 && y == 168)
}

/// An adapter that leads to no other device in the room: a VPN, or the network of virtual
/// machines and containers.
#[derive(PartialEq)]
enum Virtual {
    Vpn,
    Machines,
}

fn virtual_adapter(e: &envkit_platform::netif::Ipv4Entry) -> Option<Virtual> {
    const VPN: &[&str] = &["tailscale", "zerotier", "wireguard", "openvpn", "nordlynx", "hamachi", "radmin vpn", "wintun", "tap-windows", "anyconnect", "fortinet", "globalprotect", "cloudflare warp", "vpn"];
    const MACHINES: &[&str] = &["vethernet", "hyper-v", "wsl", "docker", "virtualbox", "vmware", "podman", "parallels"];
    // Linux and macOS: whole names, or a name and a number.
    const VPN_NAMES: &[&str] = &["tun", "tap", "wg", "utun", "ppp", "zt", "ipsec"];
    const MACHINE_NAMES: &[&str] = &["br-", "veth", "virbr", "vboxnet", "vmnet", "lxcbr", "lxdbr", "cni", "vnet", "bridge"];
    let text = format!("{} {}", e.interface, e.description).to_lowercase();
    let name = e.interface.to_lowercase();
    if VPN.iter().any(|w| text.contains(w)) || (e.description.is_empty() && VPN_NAMES.iter().any(|w| name.starts_with(w))) {
        return Some(Virtual::Vpn);
    }
    (MACHINES.iter().any(|w| text.contains(w)) || (e.description.is_empty() && MACHINE_NAMES.iter().any(|w| name.starts_with(w)))).then_some(Virtual::Machines)
}

/// External IPv4 addresses, the one other devices most likely reach first: the adapter that leads
/// to the internet (`route`; a Hyper-V switch can be it, a VPN isn't), then the other real ones,
/// then virtual ones. In each group private ranges first, then by address.
pub fn lan_addresses(entries: &[envkit_platform::netif::Ipv4Entry], route: Option<Ipv4Addr>) -> Vec<(String, String)> {
    let mut rows: Vec<_> = entries
        .iter()
        .filter(|e| !e.internal && !e.address.is_link_local() && !e.address.is_unspecified())
        .map(|e| {
            let group = match virtual_adapter(e) {
                Some(Virtual::Vpn) => 3,
                _ if route == Some(e.address) => 0,
                None => 1,
                Some(Virtual::Machines) => 2,
            };
            (group, !is_private(e.address), e.address, e.interface.clone())
        })
        .collect();
    rows.sort();
    rows.dedup();
    rows.into_iter().map(|(_, _, a, i)| (a.to_string(), i)).collect()
}

/// This computer's addresses as [`lan_addresses`] orders them.
pub fn own_addresses() -> Vec<(String, String)> {
    lan_addresses(&envkit_platform::netif::ipv4_entries(), envkit_platform::netif::default_route_ipv4())
}

fn sort_hosts(mut hosts: Vec<String>) -> Vec<String> {
    hosts.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    hosts
}

/// A site's hostname then its aliases, without duplicates (lanHostnamesForSite).
fn site_hosts(site: &Site, tld: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for h in std::iter::once(site.hostname(tld)).chain(site.aliases.iter().cloned()) {
        let h = h.trim().to_string();
        if !h.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&h)) {
            out.push(h);
        }
    }
    out
}

/// `<ip> <host>` lines for another device's hosts file.
pub fn hosts_lines(ip: &str, hosts: &[String]) -> String {
    let mut unique: Vec<String> = vec![];
    for h in hosts.iter().map(|h| h.trim()).filter(|h| !h.is_empty()) {
        if !unique.iter().any(|u| u.eq_ignore_ascii_case(h)) {
            unique.push(h.to_string());
        }
    }
    sort_hosts(unique).iter().map(|h| format!("{ip} {h}")).collect::<Vec<_>>().join("\n")
}

/// SHA-256 of the certificate's DER, `AB:CD:…` (formatCaFingerprint); empty when unreadable.
pub fn ca_fingerprint(pem_text: &str) -> String {
    use sha2::{Digest, Sha256};
    let Ok(p) = pem::parse(pem_text) else { return String::new() };
    Sha256::digest(p.contents()).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// lan.info (buildLanShareInfo): one site's hostnames, or every site's.
pub fn info(cfg: &Config, site: Option<&str>, addresses: &[(String, String)], ca_path: &std::path::Path, blocker: Option<u16>) -> Value {
    let hosts = match site {
        Some(name) => cfg.sites.iter().find(|s| s.name == name).map(|s| sort_hosts(site_hosts(s, &cfg.tld))).unwrap_or_default(),
        None => {
            let mut all: Vec<String> = vec![];
            for h in cfg.sites.iter().flat_map(|s| site_hosts(s, &cfg.tld)) {
                if !all.iter().any(|a| a.eq_ignore_ascii_case(&h)) {
                    all.push(h);
                }
            }
            sort_hosts(all)
        }
    };
    let lines = addresses.first().map(|(ip, _)| hosts_lines(ip, &hosts)).unwrap_or_default();
    json!({
        "addresses": addresses.iter().map(|(a, i)| json!({ "address": a, "interface": i })).collect::<Vec<_>>(),
        "hostnames": hosts,
        "hostsLines": lines,
        "caCertPath": ca_path,
        "caFingerprint": std::fs::read_to_string(ca_path).map(|p| ca_fingerprint(&p)).unwrap_or_default(),
        // The sites' ports: the active web server's.
        "webPorts": { "http": crate::services::web_server::site_ports(cfg).0, "https": crate::services::web_server::site_ports(cfg).1 },
        "lanAccess": cfg.lan_access,
        "lanAccessBlocker": blocker.map(|port| json!({ "kind": "macos-privileged-port", "port": port })),
    })
}

/// Ports EnvKit's own services use, with a label for the message (envkitReservedPorts).
fn reserved_ports(cfg: &Config) -> Vec<(u16, &'static str)> {
    crate::settings::config::Ports::NAMES.iter().filter_map(|n| cfg.ports.by_name(n).map(|p| (p, *n))).collect()
}

/// Ports a site's own processes and proxies use.
fn site_ports(s: &Site) -> Vec<u16> {
    [s.proxy_port, s.prod_port].into_iter().flatten().chain(s.proxy_routes.iter().map(|r| r.port)).collect()
}

fn envkit_port(port: u16, cfg: &Config) -> Option<String> {
    let (_, label) = reserved_ports(cfg).into_iter().find(|(p, _)| *p == port)?;
    Some(format!("Port {port} is already used by EnvKit ({label}). Pick another port."))
}

/// Why a proxy site can't pass its requests on to `port`: a web server that runs answers there,
/// with this same site. A service's port is fine (Mailpit's pages behind a name of their own).
pub fn proxy_port_problem(port: u16, cfg: &Config) -> Option<String> {
    crate::services::web_server::running_web_ports(cfg).contains(&port).then(|| envkit_port(port, cfg)).flatten()
}

/// A site's LAN ports as stored: `lan_port` is the first one (all that versions before the list
/// know) and `lan_ports` the whole list. The list counts only while it starts with `lan_port`: an
/// older version that changed the port or turned it off leaves the list behind, and its word is
/// the last one.
pub fn stored_ports(first: Option<&Value>, list: Option<&Value>) -> Vec<u16> {
    let port = |v: &Value| v.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    let Some(first) = first.and_then(port) else { return vec![] };
    let mut out = vec![];
    for p in list.and_then(Value::as_array).into_iter().flatten().filter_map(port) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.first() == Some(&first) { out } else { vec![first] }
}

/// The web server that serves the LAN ports: the active one, or nginx when it runs next to an
/// active Caddy or FrankenPHP. Only one may, since two can't listen on the same port.
fn port_server(cfg: &Config) -> Option<&'static str> {
    use crate::services::web_server::{extras, unit};
    let active = unit(&cfg.web_server);
    if can_serve(active) {
        return Some(active);
    }
    extras(active, &cfg.extra_web_servers).contains(&"nginx").then_some("nginx")
}

fn can_serve(server: &str) -> bool {
    matches!(server, "nginx" | "apache")
}

/// What stops both a LAN port and the IP address, whichever is asked for.
fn lan_problem(cfg: &Config, self_name: &str) -> Option<String> {
    if !cfg.lan_access {
        return Some("LAN access is off, so the web server only listens on this computer. Turn it on in Settings → Ports first.".into());
    }
    if cfg.sites.iter().any(|s| s.name == self_name && s.custom_config) {
        return Some("This site uses a custom vhost file, so EnvKit does not generate its config. Turn off Custom config first.".into());
    }
    None
}

fn unsupported(cfg: &Config) -> String {
    format!("{} can't open a site by IP address or on a LAN port yet. Switch the web server to nginx or Apache in Settings → Web server first.", crate::services::web_server::label(&cfg.web_server))
}

/// Why `port` can't be one of `self_name`'s LAN ports, or None (lanPortProblem; the OS check that
/// no other program holds the port is the caller's).
pub fn port_problem(port: i64, cfg: &Config, self_name: &str, is_macos: bool, is_root: bool) -> Option<String> {
    if !(1..=65535).contains(&port) {
        return Some("Enter a port between 1 and 65535.".into());
    }
    if let Some(problem) = lan_problem(cfg, self_name) {
        return Some(problem);
    }
    if port_server(cfg).is_none() {
        return Some(unsupported(cfg));
    }
    if is_macos && !is_root && port < 1024 {
        return Some("macOS only lets an administrator use ports below 1024. Pick a port of 1024 or higher.".into());
    }
    let port = port as u16;
    if let Some(taken) = envkit_port(port, cfg) {
        return Some(taken);
    }
    for s in &cfg.sites {
        if s.name != self_name && s.lan_ports.contains(&port) {
            return Some(format!("Port {port} is already the LAN port of site \"{}\".", s.name));
        }
        if site_ports(s).contains(&port) {
            return Some(format!("Port {port} is already used by site \"{}\". Pick another port.", s.name));
        }
    }
    None
}

/// Why `self_name` can't be the site this computer's IP address opens, or None. No new port is
/// bound for it, so the rules for ports don't apply.
pub fn ip_problem(cfg: &Config, self_name: &str) -> Option<String> {
    if let Some(problem) = lan_problem(cfg, self_name) {
        return Some(problem);
    }
    if !can_serve(crate::services::web_server::unit(&cfg.web_server)) {
        return Some(unsupported(cfg));
    }
    let other = cfg.sites.iter().find(|s| s.lan_ip && s.name != self_name)?;
    Some(format!("This computer's IP address already opens site \"{}\". Turn it off there first.", other.name))
}

/// The sites that get a LAN block from `server` and their ports, a port only for the first site
/// that has it, none while LAN access is off (lanPortSites): two `default_server` blocks on one
/// port would stop nginx for every site.
pub fn port_sites<'a>(cfg: &'a Config, server: &str) -> Vec<(&'a Site, Vec<u16>)> {
    if !cfg.lan_access || port_server(cfg) != Some(server) {
        return vec![];
    }
    let reserved: Vec<u16> = reserved_ports(cfg).into_iter().map(|(p, _)| p).collect();
    let mut seen: Vec<u16> = vec![];
    let mut out = vec![];
    for s in cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config) {
        let mut ports = vec![];
        for p in &s.lan_ports {
            if !seen.contains(p) && !reserved.contains(p) {
                seen.push(*p);
                ports.push(*p);
            }
        }
        if !ports.is_empty() {
            out.push((s, ports));
        }
    }
    out
}

/// The site `server` answers with when it is asked for an IPv4 address, on its own HTTP port.
/// Only the active web server does, and only while LAN access is on. The first one, should a file
/// edited by hand name two.
pub fn ip_site<'a>(cfg: &'a Config, server: &str) -> Option<&'a Site> {
    if !cfg.lan_access || !can_serve(server) || crate::services::web_server::unit(&cfg.web_server) != server {
        return None;
    }
    cfg.sites.iter().find(|s| s.lan_ip).filter(|s| !s.disabled && !s.custom_config)
}

/// The addresses other devices open `site` at, as it is served now: the bare IP first, then each
/// port. `addresses` is asked only when there is something to list.
pub fn site_urls(cfg: &Config, site: &Site, addresses: impl FnOnce() -> Vec<(String, String)>) -> Vec<String> {
    let ip = ["nginx", "apache"].iter().any(|server| ip_site(cfg, server).is_some_and(|s| s.name == site.name));
    let ports = port_server(cfg).map(|server| port_sites(cfg, server)).unwrap_or_default().into_iter().find(|(s, _)| s.name == site.name).map(|(_, p)| p).unwrap_or_default();
    if !ip && ports.is_empty() {
        return vec![];
    }
    let addresses = addresses();
    let http = ip.then(|| crate::services::web_server::site_ports(cfg).0);
    http.into_iter().chain(ports).flat_map(|p| addresses.iter().map(move |(a, _)| crate::services::web_server::url("http", a, p))).collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn web_conflicts_only_on_the_addresses_the_web_server_binds() {
        use std::net::IpAddr;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        // envkit-releases#245: "127.0.0.2:80   com.docker.backend.exe" next to EnvKit's nginx on 127.0.0.1:80.
        assert!(!web_listener_conflicts(false, ip("127.0.0.2")), "Docker on another loopback address");
        assert!(!web_listener_conflicts(false, ip("192.168.1.20")));
        assert!(!web_listener_conflicts(false, ip("::ffff:127.0.0.2")));
        for a in ["127.0.0.1", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1"] {
            assert!(web_listener_conflicts(false, ip(a)), "{a}");
        }
        assert!(web_listener_conflicts(true, ip("127.0.0.2")), "LAN access binds every interface");
    }
    use super::*;
    use envkit_platform::netif::Ipv4Entry;

    fn entry(i: &str, a: [u8; 4], internal: bool) -> Ipv4Entry {
        Ipv4Entry { interface: i.into(), description: String::new(), address: Ipv4Addr::from(a), internal }
    }

    #[test]
    fn addresses_hosts_and_fingerprint() {
        assert_eq!(listen_hosts(true, true), vec![""]);
        assert_eq!(listen_hosts(false, false), vec!["127.0.0.1:"]);
        assert_eq!(listen_hosts(false, true), vec!["127.0.0.1:", "[::1]:"]);
        assert_eq!(macos_loopback_port_blocker(&[80, 443], true, false), Some(80));
        assert_eq!((macos_loopback_port_blocker(&[80], false, false), macos_loopback_port_blocker(&[80], true, true), macos_loopback_port_blocker(&[8080], true, false)), (None, None, None));
        let got = lan_addresses(&[entry("lo", [127, 0, 0, 1], true), entry("eth1", [8, 8, 4, 4], false), entry("wlan", [192, 168, 1, 9], false), entry("eth0", [10, 0, 0, 2], false), entry("x", [169, 254, 1, 1], false)], None);
        assert_eq!(got, vec![("10.0.0.2".into(), "eth0".into()), ("192.168.1.9".into(), "wlan".into()), ("8.8.4.4".into(), "eth1".into())]);
        assert!(is_private(Ipv4Addr::new(172, 20, 0, 1)) && !is_private(Ipv4Addr::new(172, 32, 0, 1)));
        assert_eq!(hosts_lines("10.0.0.2", &["b.test".into(), "A.test".into(), "a.test".into(), " ".into()]), "10.0.0.2 A.test\n10.0.0.2 b.test");
        assert_eq!(ca_fingerprint("not pem"), "");
        let pem_text = pem::encode(&pem::Pem::new("CERTIFICATE", vec![1u8, 2, 3]));
        assert_eq!(ca_fingerprint(&pem_text), "03:90:58:C6:F2:C0:CB:49:2C:53:3B:0A:4D:14:EF:77:CC:0F:78:AB:CC:CE:D5:28:7D:84:A1:A2:01:1C:FB:81");
    }

    #[test]
    fn the_address_a_phone_can_reach_comes_first() {
        let named = |i: &str, d: &str, a: [u8; 4]| Ipv4Entry { description: d.into(), ..entry(i, a, false) };
        let first = |entries: &[Ipv4Entry], route: Option<[u8; 4]>| lan_addresses(entries, route.map(Ipv4Addr::from)).into_iter().map(|(a, _)| a).collect::<Vec<_>>();
        let windows = [
            named("vEthernet (WSL (Hyper-V firewall))", "Hyper-V Virtual Ethernet Adapter", [172, 17, 96, 1]),
            named("Ethernet 3", "VirtualBox Host-Only Ethernet Adapter", [192, 168, 56, 1]),
            named("Tailscale", "Tailscale Tunnel", [100, 80, 1, 2]),
            named("Wi-Fi", "Intel(R) Wi-Fi 6 AX201", [192, 168, 1, 40]),
            named("Ethernet", "Realtek PCIe GbE", [10, 0, 0, 9]),
        ];
        assert_eq!(first(&windows, None), ["10.0.0.9", "192.168.1.40", "172.17.96.1", "192.168.56.1", "100.80.1.2"]);
        assert_eq!(first(&windows, Some([192, 168, 1, 40]))[0], "192.168.1.40");
        assert_eq!(first(&windows, Some([100, 80, 1, 2]))[0], "10.0.0.9", "a VPN leads to the internet, not to the phone");
        let switch = [named("vEthernet (External)", "Hyper-V Virtual Ethernet Adapter #2", [192, 168, 1, 40]), windows[0].clone()];
        assert_eq!(first(&switch, Some([192, 168, 1, 40]))[0], "192.168.1.40");
        let linux = [entry("docker0", [172, 17, 0, 1], false), entry("br-1f2e", [172, 18, 0, 1], false), entry("wg0", [10, 8, 0, 2], false), entry("wlp2s0", [192, 168, 1, 40], false)];
        assert_eq!(first(&linux, None), ["192.168.1.40", "172.17.0.1", "172.18.0.1", "10.8.0.2"]);
    }

    /// A proxy site on the port that serves it would only ask itself, again and again.
    #[tokio::test]
    async fn a_proxy_site_refuses_the_web_servers_own_ports() {
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        e.config.update(|c| { (c.ports.http, c.ports.https, c.ports.caddy_http, c.ports.caddy_https) = (18080, 18443, 18081, 18444); c.extra_web_servers = vec!["caddy".into()]; Ok(()) }).unwrap();
        e.create_proxy_site("app", 3000, None).await.unwrap();
        for (port, label) in [(18080u16, "http"), (18443, "https"), (18081, "caddy_http"), (18444, "caddy_https")] {
            let why = format!("Port {port} is already used by EnvKit ({label}). Pick another port.");
            // Word for word what the LAN port form says.
            assert_eq!(port_problem(port.into(), &e.config.get(), "app", false, false).as_deref(), Some(why.as_str()));
            assert_eq!(e.set_site_proxy_port("app", port.into()).await.unwrap_err(), why);
            assert_eq!(e.create_proxy_site("other", port.into(), None).await.unwrap_err(), why);
            assert!(crate::app::error_report::is_benign(&why), "{why}");
        }
        let cfg = e.config.get();
        assert_eq!(cfg.sites.iter().map(|s| (s.name.as_str(), s.proxy_port)).collect::<Vec<_>>(), [("app", Some(3000))]);
        // A page of an EnvKit service (Mailpit's here) is fine behind a name of its own.
        e.set_site_proxy_port("app", cfg.ports.mailpit_http.into()).await.unwrap();
    }

    #[test]
    fn port_rules() {
        let mut cfg = Config { lan_access: true, ..Config::default() };
        cfg.sites = vec![
            Site { name: "a".into(), lan_ports: vec![8081], ..Default::default() },
            Site { name: "b".into(), proxy_port: Some(5173), ..Default::default() },
            Site { name: "d".into(), lan_ports: vec![8081], ..Default::default() },
            Site { name: "c".into(), lan_ports: vec![3306], ..Default::default() },
        ];
        let p = |port: i64| port_problem(port, &cfg, "a", false, false);
        assert_eq!(p(0).unwrap(), "Enter a port between 1 and 65535.");
        assert!(p(3306).unwrap().contains("already used by EnvKit (mysql)"));
        assert!(p(5173).unwrap().contains("already used by site \"b\""));
        assert_eq!(port_problem(8081, &cfg, "c", false, false).unwrap(), "Port 8081 is already the LAN port of site \"a\".");
        assert_eq!(p(8082), None);
        assert!(port_problem(80, &cfg, "a", true, false).unwrap().contains("macOS only lets an administrator"));
        assert_eq!(port_sites(&cfg, "nginx").iter().map(|(s, p)| (s.name.as_str(), p.clone())).collect::<Vec<_>>(), vec![("a", vec![8081])], "first per port; a reserved port is skipped");
        let addresses = || vec![("10.0.0.2".to_string(), "eth0".to_string())];
        assert_eq!(site_urls(&cfg, &cfg.sites[0], addresses), vec!["http://10.0.0.2:8081"]);
        assert!(site_urls(&cfg, &cfg.sites[2], addresses).is_empty(), "the port is site a's");
        cfg.lan_access = false;
        assert!(port_problem(9999, &cfg, "a", false, false).unwrap().starts_with("LAN access is off"));
        assert!(port_sites(&cfg, "nginx").is_empty());
    }

    #[test]
    fn stored_ports_read_the_old_shape_and_trust_an_older_versions_change() {
        let read = |site: Value| stored_ports(site.get("lan_port"), site.get("lan_ports"));
        assert_eq!(read(json!({ "lan_port": 8081 })), [8081], "written before there was a list");
        assert_eq!(read(json!({ "lan_port": 8081, "lan_ports": [8081, 8082, 8082, 0, "x", 70000] })), [8081, 8082]);
        assert_eq!(read(json!({ "lan_port": 9000, "lan_ports": [8081, 8082] })), [9000], "an older version changed it");
        assert!(read(json!({ "lan_ports": [8081, 8082] })).is_empty(), "an older version turned it off");
        assert!(read(json!({ "lan_port": 0 })).is_empty() && read(json!({})).is_empty());
    }

    #[test]
    fn one_site_answers_the_ip_address() {
        let mut cfg = Config { lan_access: true, ..Config::default() };
        (cfg.ports.http, cfg.ports.apache_http) = (80, 8088);
        cfg.sites = vec![
            Site { name: "a".into(), lan_ip: true, lan_ports: vec![8081, 8082], ..Default::default() },
            Site { name: "b".into(), ..Default::default() },
        ];
        let addresses = || vec![("10.0.0.2".to_string(), "eth0".to_string()), ("10.0.0.3".to_string(), "eth1".to_string())];
        assert_eq!(ip_problem(&cfg, "a"), None);
        assert_eq!(ip_problem(&cfg, "b").unwrap(), "This computer's IP address already opens site \"a\". Turn it off there first.");
        assert_eq!(site_urls(&cfg, &cfg.sites[0], addresses), ["http://10.0.0.2", "http://10.0.0.3", "http://10.0.0.2:8081", "http://10.0.0.3:8081", "http://10.0.0.2:8082", "http://10.0.0.3:8082"]);
        assert!(site_urls(&cfg, &cfg.sites[1], || panic!("nothing to list")).is_empty());

        // One web server at a time: nginx next to an active Apache leaves both to it.
        let here = |id: &str| crate::services::web_server::AVAILABLE.contains(&id);
        if here("apache") {
            cfg.web_server = "apache".into();
            cfg.extra_web_servers = vec!["nginx".into()];
            assert!(ip_site(&cfg, "nginx").is_none() && port_sites(&cfg, "nginx").is_empty());
            assert!(ip_site(&cfg, "apache").is_some() && port_sites(&cfg, "apache").len() == 1);
            assert_eq!(site_urls(&cfg, &cfg.sites[0], addresses)[0], "http://10.0.0.2:8088");
        }

        cfg.extra_web_servers.clear();
        for (server, label) in [("caddy", "Caddy"), ("frankenphp", "FrankenPHP")].into_iter().filter(|(id, _)| here(id)) {
            cfg.web_server = server.into();
            for why in [ip_problem(&cfg, "a").unwrap(), port_problem(9999, &cfg, "a", false, false).unwrap()] {
                assert!(why.starts_with(&format!("{label} can't open a site by IP address")), "{why}");
            }
            assert!(site_urls(&cfg, &cfg.sites[0], addresses).is_empty());
        }
        cfg.web_server = "nginx".into();
        cfg.sites[0].custom_config = true;
        assert!(ip_problem(&cfg, "a").unwrap().contains("custom vhost file") && ip_site(&cfg, "nginx").is_none());
        cfg.sites[0].custom_config = false;
        cfg.lan_access = false;
        assert!(ip_problem(&cfg, "a").unwrap().starts_with("LAN access is off") && ip_site(&cfg, "nginx").is_none());
    }
}
