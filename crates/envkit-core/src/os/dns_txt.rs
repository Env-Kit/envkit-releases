//! A TXT lookup for the DNS-01 wait (Electron polls `dns.resolveTxt`, the system resolver).
//! One UDP query per nameserver, no resolver crate: the nameservers come from
//! `ENVKIT_DNS_RESOLVER` (`host:port`, for tests), else /etc/resolv.conf on unix, else public
//! resolvers (Windows: 1.1.1.1 and 8.8.8.8 — the system's own servers are not read there yet).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

/// The query for `name` (TXT, IN, recursion desired).
pub fn build_query(id: u16, name: &str) -> Vec<u8> {
    build_query_type(id, name, 16)
}

/// The query for `name` and a record type (16 TXT, 1 A, 28 AAAA), IN, recursion desired.
pub fn build_query_type(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.').filter(|l| !l.is_empty()) {
        let bytes = &label.as_bytes()[..label.len().min(63)];
        q.push(bytes.len() as u8);
        q.extend_from_slice(bytes);
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]);
    q
}

/// The A and AAAA records in a response to query `id` (a CNAME chain's final addresses are in
/// the same answer). None = not an answer to trust (another query's, cut short, or a server
/// failure); a name that doesn't exist (NXDOMAIN) or has no such record is `Some(vec![])`.
pub fn parse_addrs(msg: &[u8], id: u16) -> Option<Vec<IpAddr>> {
    if msg.len() < 12 || u16::from_be_bytes([msg[0], msg[1]]) != id || msg[2] & 0x80 == 0 {
        return None;
    }
    match msg[3] & 0x0F {
        0 => {}
        3 => return Some(vec![]),
        _ => return None,
    }
    let qd = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let an = u16::from_be_bytes([msg[6], msg[7]]) as usize;
    let mut pos = 12;
    for _ in 0..qd {
        pos = skip_name(msg, pos)? + 4;
    }
    let mut out = Vec::new();
    for _ in 0..an {
        let p = skip_name(msg, pos)?;
        let h = msg.get(p..p + 10)?;
        let (ty, rdlen) = (u16::from_be_bytes([h[0], h[1]]), u16::from_be_bytes([h[8], h[9]]) as usize);
        let rdata = msg.get(p + 10..p + 10 + rdlen)?;
        match (ty, rdata.len()) {
            (1, 4) => out.push(IpAddr::V4(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]))),
            (28, 16) => {
                let mut b = [0u8; 16];
                b.copy_from_slice(rdata);
                out.push(IpAddr::V6(Ipv6Addr::from(b)));
            }
            _ => {}
        }
        pos = p + 10 + rdlen;
    }
    Some(out)
}

/// An address the public internet can route to: not loopback, private, link-local, carrier NAT
/// (100.64/10), documentation or unspecified.
pub fn is_public(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_loopback() || a.is_private() || a.is_link_local() || a.is_unspecified() || a.is_broadcast() || a.is_documentation() || a.is_multicast() || (o[0] == 100 && o[1] & 0xC0 == 64))
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return is_public(&IpAddr::V4(v4));
            }
            let s = a.segments();
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || s[0] & 0xFE00 == 0xFC00 || s[0] & 0xFFC0 == 0xFE80 || (s[0] == 0x2001 && s[1] == 0x0DB8))
        }
    }
}

/// The resolvers for a question about PUBLIC DNS: `ENVKIT_DNS_RESOLVER` (tests), else public
/// ones. Never the system's: it answers from the hosts file, where EnvKit maps a site's own
/// domain to loopback.
pub fn public_nameservers() -> Vec<SocketAddr> {
    if let Ok(v) = std::env::var("ENVKIT_DNS_RESOLVER") {
        if let Ok(addrs) = v.trim().to_socket_addrs() {
            return addrs.collect();
        }
    }
    vec![SocketAddr::from(([1, 1, 1, 1], 53)), SocketAddr::from(([8, 8, 8, 8], 53))]
}

/// One query to one nameserver; the raw answer (2 s).
fn ask(ns: SocketAddr, query: &[u8]) -> Option<Vec<u8>> {
    let local: SocketAddr = if ns.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
    let sock = UdpSocket::bind(local).ok()?;
    sock.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    sock.send_to(query, ns).ok()?;
    let mut buf = [0u8; 4096];
    let (n, from) = sock.recv_from(&mut buf).ok()?;
    (from == ns).then(|| buf[..n].to_vec())
}

fn query_id() -> u16 {
    (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(7) & 0xFFFF) as u16
}

/// The public A and AAAA records of `name`, from the first of `servers` that answers both
/// questions. None = nobody answered (offline, DNS blocked): unknown, not "no address".
/// Blocking; up to 4 s per nameserver.
pub fn resolve_addrs(name: &str, servers: &[SocketAddr]) -> Option<Vec<IpAddr>> {
    for ns in servers {
        let mut out = Vec::new();
        let mut answered = true;
        for qtype in [1u16, 28] {
            let id = query_id();
            match ask(*ns, &build_query_type(id, name, qtype)).and_then(|m| parse_addrs(&m, id)) {
                Some(addrs) => out.extend(addrs),
                None => {
                    answered = false;
                    break;
                }
            }
        }
        if answered {
            return Some(out);
        }
    }
    None
}

/// This computer's public addresses, as far as they can be told without asking a web service:
/// the address its own interface sends from (public only on a machine with no NAT in front),
/// and what Google's authoritative server sees the query come from (`o-o.myaddr.l.google.com`,
/// asked directly, so it is this network's address and no resolver's). `ENVKIT_PUBLIC_IP`
/// (comma-separated) replaces both. Empty = unknown. Blocking; a few seconds at most.
pub fn public_addrs() -> Vec<IpAddr> {
    if let Ok(v) = std::env::var("ENVKIT_PUBLIC_IP") {
        return v.split(',').filter_map(|a| a.trim().parse().ok()).collect();
    }
    let mut out: Vec<IpAddr> = Vec::new();
    let mut add = |ip: IpAddr| {
        if is_public(&ip) && !out.contains(&ip) {
            out.push(ip);
        }
    };
    // connect() on a UDP socket sends nothing: it only picks the route and its source address.
    for (local, remote) in [("0.0.0.0:0", "1.1.1.1:53"), ("[::]:0", "[2606:4700:4700::1111]:53")] {
        if let Some(ip) = UdpSocket::bind(local).ok().and_then(|s| s.connect(remote).ok().and_then(|_| s.local_addr().ok())) {
            add(ip.ip());
        }
    }
    let id = query_id();
    let google: SocketAddr = ([216, 239, 32, 10], 53).into();
    if let Some(answer) = ask(google, &build_query(id, "o-o.myaddr.l.google.com")) {
        for txt in parse_txt(&answer, id) {
            if let Ok(ip) = txt.trim().parse() {
                add(ip);
            }
        }
    }
    out
}

/// Skips a (possibly compressed) name at `pos`; returns the position after it.
fn skip_name(msg: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *msg.get(pos)?;
        match len {
            0 => return Some(pos + 1),
            l if l & 0xC0 == 0xC0 => return Some(pos + 2).filter(|p| *p <= msg.len()),
            l => pos += 1 + l as usize,
        }
    }
}

/// The TXT records in a response to query `id`, each record's strings joined (Node's
/// `chunks.join('')`). An error response or one for another query is no records.
pub fn parse_txt(msg: &[u8], id: u16) -> Vec<String> {
    let mut out = Vec::new();
    if msg.len() < 12 || u16::from_be_bytes([msg[0], msg[1]]) != id || msg[3] & 0x0F != 0 {
        return out;
    }
    let qd = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let an = u16::from_be_bytes([msg[6], msg[7]]) as usize;
    let mut pos = 12;
    for _ in 0..qd {
        let Some(p) = skip_name(msg, pos) else { return out };
        pos = p + 4;
    }
    for _ in 0..an {
        let Some(p) = skip_name(msg, pos) else { return out };
        let Some(h) = msg.get(p..p + 10) else { return out };
        let (ty, rdlen) = (u16::from_be_bytes([h[0], h[1]]), u16::from_be_bytes([h[8], h[9]]) as usize);
        let Some(rdata) = msg.get(p + 10..p + 10 + rdlen) else { return out };
        if ty == 16 {
            let (mut i, mut joined) = (0, Vec::new());
            while i < rdata.len() {
                let l = rdata[i] as usize;
                joined.extend_from_slice(rdata.get(i + 1..i + 1 + l).unwrap_or(&[]));
                i += 1 + l;
            }
            out.push(String::from_utf8_lossy(&joined).into_owned());
        }
        pos = p + 10 + rdlen;
    }
    out
}

/// `nameserver` lines of a resolv.conf (port 53).
pub fn parse_resolv_conf(text: &str) -> Vec<SocketAddr> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|ip| ip.trim().split('%').next()?.parse::<std::net::IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .collect()
}

pub fn nameservers() -> Vec<SocketAddr> {
    if let Ok(v) = std::env::var("ENVKIT_DNS_RESOLVER") {
        if let Ok(addrs) = v.trim().to_socket_addrs() {
            return addrs.collect();
        }
    }
    #[cfg(unix)]
    {
        let ns = std::fs::read_to_string("/etc/resolv.conf").map(|t| parse_resolv_conf(&t)).unwrap_or_default();
        if !ns.is_empty() {
            return ns;
        }
    }
    vec![SocketAddr::from(([1, 1, 1, 1], 53)), SocketAddr::from(([8, 8, 8, 8], 53))]
}

/// The TXT values of `name` from the first nameserver that answers (empty when none does or
/// the name has none). Blocking; up to 3 s per nameserver.
pub fn resolve_txt(name: &str) -> Vec<String> {
    let id = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(7) & 0xFFFF) as u16;
    let query = build_query(id, name);
    for ns in nameservers() {
        let local: SocketAddr = if ns.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
        let Ok(sock) = UdpSocket::bind(local) else { continue };
        let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
        if sock.send_to(&query, ns).is_err() {
            continue;
        }
        let mut buf = [0u8; 4096];
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            if from == ns {
                return parse_txt(&buf[..n], id);
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A response to `build_query(id, name)` with the given TXT records (each a list of strings),
    /// the answer names compressed to the question.
    fn response(id: u16, name: &str, records: &[&[&str]]) -> Vec<u8> {
        let mut m = build_query(id, name);
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = records.len() as u8;
        for r in records {
            m.extend_from_slice(&[0xC0, 12, 0, 16, 0, 1, 0, 0, 0, 60]);
            let rdata: Vec<u8> = r.iter().flat_map(|s| std::iter::once(s.len() as u8).chain(s.bytes())).collect();
            m.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            m.extend_from_slice(&rdata);
        }
        m
    }

    #[test]
    fn query_layout() {
        let q = build_query(0x1234, "_acme-challenge.shop.example.com.");
        assert_eq!(&q[..12], &[0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..33], b"\x0f_acme-challenge\x04shop");
        assert!(q.ends_with(b"\x07example\x03com\x00\x00\x10\x00\x01"));
    }

    #[test]
    fn txt_answers_join_their_strings() {
        let m = response(7, "a.example.com", &[&["abc", "def"], &["other"]]);
        assert_eq!(parse_txt(&m, 7), vec!["abcdef".to_string(), "other".to_string()]);
        assert!(parse_txt(&m, 8).is_empty(), "another query's answer");
        let mut nx = response(7, "a.example.com", &[]);
        nx[3] = 0x83;
        assert!(parse_txt(&nx, 7).is_empty());
        assert!(parse_txt(&m[..m.len() - 3], 7).len() == 1, "a cut record is dropped, not misread");
    }

    #[test]
    fn address_answers() {
        let q = build_query_type(9, "shop.example.com", 28);
        assert!(q.ends_with(b"\x03com\x00\x00\x1c\x00\x01"));
        // An A answer behind a CNAME, then an AAAA: both addresses, the CNAME skipped.
        let mut m = build_query_type(9, "shop.example.com", 1);
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = 3;
        m.extend_from_slice(&[0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xC0, 12]);
        m.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 203, 0, 113, 7]);
        m.extend_from_slice(&[0xC0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        m.extend_from_slice(&"2606:4700::1".parse::<Ipv6Addr>().unwrap().octets());
        assert_eq!(parse_addrs(&m, 9), Some(vec!["203.0.113.7".parse().unwrap(), "2606:4700::1".parse().unwrap()]));
        assert_eq!(parse_addrs(&m, 10), None, "another query's answer");
        assert_eq!(parse_addrs(&m[..m.len() - 3], 9), None, "a cut answer is unknown, not a shorter list");
        let mut nx = build_query_type(9, "gone.example.com", 1);
        nx[2] = 0x81;
        nx[3] = 0x83;
        assert_eq!(parse_addrs(&nx, 9), Some(vec![]), "NXDOMAIN: the name has no address");
        nx[3] = 0x82;
        assert_eq!(parse_addrs(&nx, 9), None, "SERVFAIL: unknown");
        assert_eq!(parse_addrs(&build_query_type(9, "x.dev", 1), 9), None, "a query is not an answer");
    }

    #[test]
    fn public_addresses() {
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(is_public(&ip.parse().unwrap()), "{ip}");
        }
        for ip in ["127.0.0.1", "10.1.2.3", "192.168.1.5", "172.16.0.1", "169.254.1.1", "100.64.0.1", "100.127.255.255", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1", "192.0.2.1"] {
            assert!(!is_public(&ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_local_resolver_answers_addresses() {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let mut b = [0u8; 512];
                let (n, from) = sock.recv_from(&mut b).unwrap();
                let mut m = b[..n].to_vec();
                m[2] = 0x81;
                m[3] = 0x80;
                // Only the A question has a record; the AAAA answer is empty.
                if m[n - 3] == 1 {
                    m[7] = 1;
                    m.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 198, 18, 0, 9]);
                }
                sock.send_to(&m, from).unwrap();
            }
        });
        assert_eq!(resolve_addrs("shop.example.com", &[addr]), Some(vec!["198.18.0.9".parse().unwrap()]));
        // Nobody listening: unknown.
        let dead = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(resolve_addrs("shop.example.com", &[dead]), None);
    }

    #[test]
    fn resolv_conf_nameservers() {
        let ns = parse_resolv_conf("# x\nsearch lan\nnameserver 10.0.0.1\nnameserver fe80::1%en0\nnameserver bogus\n");
        assert_eq!(ns, vec!["10.0.0.1:53".parse().unwrap(), "[fe80::1]:53".parse().unwrap()]);
    }

    #[test]
    fn a_local_resolver_answers() {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 512];
            let (n, from) = sock.recv_from(&mut b).unwrap();
            let id = u16::from_be_bytes([b[0], b[1]]);
            assert_eq!(&b[12..n], &build_query(id, "_acme-challenge.x.dev")[12..]);
            sock.send_to(&response(id, "_acme-challenge.x.dev", &[&["token-digest"]]), from).unwrap();
        });
        let _g = crate::sites::cloudflare::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("ENVKIT_DNS_RESOLVER", addr.to_string());
        let got = resolve_txt("_acme-challenge.x.dev");
        std::env::remove_var("ENVKIT_DNS_RESOLVER");
        assert_eq!(got, vec!["token-digest".to_string()]);
    }
}
