//! Parsers for Linux `/proc/net/tcp` and `/proc/net/tcp6`, and for macOS lsof's connections.
//!
//! Pure functions so they are tested on every OS against fixtures.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::Connection;

/// State `0A` in the kernel's tcp_states enum is TCP_LISTEN.
const TCP_LISTEN: &str = "0A";
/// TCP_ESTABLISHED.
const TCP_ESTABLISHED: &str = "01";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawListener {
    pub addr: IpAddr,
    pub port: u16,
    pub inode: u64,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("bad /proc/net line {line}: {reason}")]
pub struct ParseError {
    pub line: usize,
    pub reason: &'static str,
}

/// Listening sockets in one `/proc/net/tcp{,6}` table. A malformed line fails
/// the whole parse: a half-read table must not look like "port free".
pub fn parse_listeners(text: &str, v6: bool) -> Result<Vec<RawListener>, ParseError> {
    Ok(parse_sockets(text, v6, TCP_LISTEN)?.into_iter().map(|(local, _, inode)| RawListener { addr: local.ip(), port: local.port(), inode }).collect())
}

/// Established connections in one table: this end, the other end, and this end's socket inode.
pub fn parse_connections(text: &str, v6: bool) -> Result<Vec<(SocketAddr, SocketAddr, u64)>, ParseError> {
    parse_sockets(text, v6, TCP_ESTABLISHED)
}

fn parse_sockets(text: &str, v6: bool, state: &str) -> Result<Vec<(SocketAddr, SocketAddr, u64)>, ParseError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate().skip(1) {
        let line_no = i + 1;
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            return Err(ParseError { line: line_no, reason: "too few columns" });
        }
        if cols[3] != state {
            continue;
        }
        let end = |col: &str| {
            let (addr_hex, port_hex) = col.split_once(':').ok_or(ParseError { line: line_no, reason: "no port in address" })?;
            let port = u16::from_str_radix(port_hex, 16).map_err(|_| ParseError { line: line_no, reason: "bad port" })?;
            let addr = if v6 { parse_v6(addr_hex) } else { parse_v4(addr_hex) }.ok_or(ParseError { line: line_no, reason: "bad address" })?;
            Ok(SocketAddr::new(addr, port))
        };
        let (local, remote) = (end(cols[1])?, end(cols[2])?);
        let inode = cols[9]
            .parse::<u64>()
            .map_err(|_| ParseError { line: line_no, reason: "bad inode" })?;
        out.push((local, remote, inode));
    }
    Ok(out)
}

/// IPv4 is one little-endian u32 in hex.
fn parse_v4(hex: &str) -> Option<IpAddr> {
    if hex.len() != 8 {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(n.swap_bytes())))
}

/// IPv6 is four little-endian u32 words in hex, in network word order.
fn parse_v6(hex: &str) -> Option<IpAddr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for w in 0..4 {
        let word = u32::from_str_radix(&hex[w * 8..w * 8 + 8], 16).ok()?;
        bytes[w * 4..w * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    Some(IpAddr::V6(Ipv6Addr::from(bytes)))
}

/// Parses `lsof -nP -iTCP -sTCP:ESTABLISHED -Fpn`: `p<pid>` starts a process,
/// `n127.0.0.1:50000->127.0.0.1:5173` is one of its connections. A socket shared by two processes
/// (a forked worker) is listed once for each.
pub fn parse_lsof_connections(text: &str) -> Vec<Connection> {
    let mut pid = None;
    let mut out = vec![];
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let Some((local, remote)) = line.strip_prefix('n').and_then(|n| n.split_once("->")) {
            if let (Ok(local), Ok(remote)) = (local.parse(), remote.parse()) {
                out.push(Connection { local, remote, pid });
            }
        }
    }
    out
}

/// `socket:[12345]` → 12345 (the target of a `/proc/<pid>/fd/<n>` link).
pub fn socket_inode(link_target: &str) -> Option<u64> {
    link_target.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP4: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41234 1 0000000000000000 100 0 0 10 0
   1: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 555 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1F90 0100007F:D2F0 01 00000000:00000000 00:00000000 00000000  1000        0 0 1 0000000000000000 20 4 30 10 -1
";

    const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 777 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 778 1 0000000000000000 100 0 0 10 0
";

    #[test]
    fn parses_v4_listeners_only() {
        let ls = parse_listeners(TCP4, false).unwrap();
        assert_eq!(
            ls,
            vec![
                RawListener { addr: "127.0.0.1".parse().unwrap(), port: 8080, inode: 41234 },
                RawListener { addr: "0.0.0.0".parse().unwrap(), port: 443, inode: 555 },
            ]
        );
    }

    #[test]
    fn parses_v6_loopback_and_any() {
        let ls = parse_listeners(TCP6, true).unwrap();
        assert_eq!(ls[0].addr, "::1".parse::<IpAddr>().unwrap());
        assert_eq!(ls[0].port, 8080);
        assert_eq!(ls[1].addr, "::".parse::<IpAddr>().unwrap());
        assert_eq!(ls[1].port, 80);
    }

    #[test]
    fn the_two_ends_of_a_connection_find_each_other() {
        assert_eq!(parse_connections(TCP4, false).unwrap(), vec![("127.0.0.1:8080".parse().unwrap(), "127.0.0.1:54000".parse().unwrap(), 0)]);
        assert_eq!(parse_connections(TCP6, true).unwrap(), vec![]);
        let mac = "p71\nf23\nn127.0.0.1:53984->127.0.0.1:8080\nf24\nn[::1]:53990->[::1]:8080\np90\nf11\nn127.0.0.1:8080->127.0.0.1:53984\nf12\nn[::1]:8080->[::1]:53990\nf13\nn192.168.1.5:8080->192.168.1.9:41000\nf14\nn*:8080\n";
        let all = parse_lsof_connections(mac);
        assert_eq!(all.len(), 5, "{all:?}");
        assert_eq!(crate::clients_of(8080, &all), vec![Some(71), Some(71), None], "a phone on the network has no process here");
        assert_eq!(crate::clients_of(3000, &all), vec![]);
    }

    #[test]
    fn malformed_table_fails_instead_of_reading_as_free() {
        let bad = "header\n   0: 0100007F 00000000:0000 0A 0 0 0 0 0 1\n";
        assert!(parse_listeners(bad, false).is_err());
        let short = "header\n   0: 0100007F:1F90 0A\n";
        assert!(parse_listeners(short, false).is_err());
    }

    #[test]
    fn header_only_is_empty() {
        assert_eq!(parse_listeners("  sl local_address\n", false).unwrap(), vec![]);
    }

    #[test]
    fn socket_link_inode() {
        assert_eq!(socket_inode("socket:[41234]"), Some(41234));
        assert_eq!(socket_inode("pipe:[1]"), None);
        assert_eq!(socket_inode("/dev/null"), None);
    }
}
