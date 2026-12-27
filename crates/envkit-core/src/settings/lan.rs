//! LAN access (Electron's lan-access.ts, lan-port.ts and lan-share.ts): `general.lan_access`
//! (unset or true = the web server listens on every IPv4 interface, false = loopback only),
//! a site's own plain-HTTP LAN port, and the "open from another device" info.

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

/// Why `port` can't be `self_name`'s LAN port, or None (lanPortProblem; the OS check that
/// no other program holds the port is the caller's).
pub fn port_problem(port: i64, cfg: &Config, self_name: &str, is_macos: bool, is_root: bool) -> Option<String> {
    if !(1..=65535).contains(&port) {
        return Some("Enter a port between 1 and 65535.".into());
    }
    if !cfg.lan_access {
        return Some("LAN access is off, so the web server only listens on this computer. Turn it on in Settings → Ports first.".into());
    }
    if cfg.sites.iter().any(|s| s.name == self_name && s.custom_config) {
        return Some("This site uses a custom vhost file, so EnvKit does not generate its config. Turn off Custom config first.".into());
    }
    if is_macos && !is_root && port < 1024 {
        return Some("macOS only lets an administrator use ports below 1024. Pick a port of 1024 or higher.".into());
    }
    let port = port as u16;
    if let Some(taken) = envkit_port(port, cfg) {
        return Some(taken);
    }
    for s in &cfg.sites {
        if s.name != self_name && s.lan_port == Some(port) {
            return Some(format!("Port {port} is already the LAN port of site \"{}\".", s.name));
        }
        if site_ports(s).contains(&port) {
            return Some(format!("Port {port} is already used by site \"{}\". Pick another port.", s.name));
        }
    }
    None
}

/// The sites that get a LAN block, first per port, none while LAN access is off (lanPortSites):
/// two `default_server` blocks on one port would stop nginx for every site.
pub fn port_sites(cfg: &Config) -> Vec<(&Site, u16)> {
    if !cfg.lan_access {
        return vec![];
    }
    let reserved: Vec<u16> = reserved_ports(cfg).into_iter().map(|(p, _)| p).collect();
    let mut seen: Vec<u16> = vec![];
    let mut out = vec![];
    for s in cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config) {
        let Some(p) = s.lan_port else { continue };
        if seen.contains(&p) || reserved.contains(&p) {
            continue;
        }
        seen.push(p);
        out.push((s, p));
    }
    out
}

pub fn port_urls(port: Option<u16>, addresses: &[(String, String)]) -> Vec<String> {
    port.map(|p| addresses.iter().map(|(a, _)| format!("http://{a}:{p}")).collect()).unwrap_or_default()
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
            Site { name: "a".into(), lan_port: Some(8081), ..Default::default() },
            Site { name: "b".into(), proxy_port: Some(5173), ..Default::default() },
            Site { name: "d".into(), lan_port: Some(8081), ..Default::default() },
            Site { name: "c".into(), lan_port: Some(3306), ..Default::default() },
        ];
        let p = |port: i64| port_problem(port, &cfg, "a", false, false);
        assert_eq!(p(0).unwrap(), "Enter a port between 1 and 65535.");
        assert!(p(3306).unwrap().contains("already used by EnvKit (mysql)"));
        assert!(p(5173).unwrap().contains("already used by site \"b\""));
        assert_eq!(port_problem(8081, &cfg, "c", false, false).unwrap(), "Port 8081 is already the LAN port of site \"a\".");
        assert_eq!(p(8082), None);
        assert!(port_problem(80, &cfg, "a", true, false).unwrap().contains("macOS only lets an administrator"));
        assert_eq!(port_sites(&cfg).iter().map(|(s, p)| (s.name.as_str(), *p)).collect::<Vec<_>>(), vec![("a", 8081)], "first per port; a reserved port is skipped");
        assert_eq!(port_urls(Some(8081), &[("10.0.0.2".into(), "eth0".into())]), vec!["http://10.0.0.2:8081"]);
        cfg.lan_access = false;
        assert!(port_problem(9999, &cfg, "a", false, false).unwrap().starts_with("LAN access is off"));
        assert!(port_sites(&cfg).is_empty());
    }
}
