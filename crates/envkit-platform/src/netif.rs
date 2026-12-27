//! Network interfaces (Node's os.networkInterfaces, the parts LAN access reads): every IPv4
//! address with its interface name and whether it is internal, and whether `::1` exists.

use std::net::Ipv4Addr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ipv4Entry {
    pub interface: String,
    /// What Windows calls the adapter itself ("VirtualBox Host-Only Ethernet Adapter"); empty elsewhere.
    pub description: String,
    pub address: Ipv4Addr,
    pub internal: bool,
}

/// This computer's address on the way to the internet. Connecting a UDP socket only asks the
/// routing table: nothing is sent.
pub fn default_route_ipv4() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

#[cfg(unix)]
pub fn ipv4_entries() -> Vec<Ipv4Entry> {
    let Ok(addrs) = nix::ifaddrs::getifaddrs() else { return vec![] };
    addrs
        .filter_map(|a| {
            let ip = a.address.as_ref()?.as_sockaddr_in()?.ip();
            Some(Ipv4Entry { internal: ip.is_loopback(), interface: a.interface_name, description: String::new(), address: ip })
        })
        .collect()
}

#[cfg(unix)]
pub fn has_ipv6_loopback() -> bool {
    let Ok(addrs) = nix::ifaddrs::getifaddrs() else { return false };
    addrs.into_iter().any(|a| a.address.as_ref().and_then(|s| s.as_sockaddr_in6()).is_some_and(|s| s.ip().is_loopback()))
}

#[cfg(windows)]
fn adapters() -> Vec<(String, String, Vec<std::net::IpAddr>)> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH};
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = vec![];
    for _ in 0..3 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is `size` bytes, 8-aligned, and lives for the call.
        let rc = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size) };
        if rc == 0 {
            break;
        }
        if rc != 111 {
            return vec![]; // anything but ERROR_BUFFER_OVERFLOW
        }
    }
    let mut out = vec![];
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: GetAdaptersAddresses filled `buf` with a linked list that stays inside it.
    unsafe {
        while !p.is_null() {
            let a = &*p;
            let text = |s: *const u16| {
                if s.is_null() {
                    return String::new();
                }
                let mut n = 0;
                while *s.add(n) != 0 {
                    n += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(s, n))
            };
            let (name, description) = (text(a.FriendlyName), text(a.Description));
            let mut ips = vec![];
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let sa = (*u).Address.lpSockaddr;
                if !sa.is_null() {
                    match (*sa).sa_family {
                        AF_INET => {
                            let v4 = &*(sa as *const SOCKADDR_IN);
                            ips.push(std::net::IpAddr::V4(Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr))));
                        }
                        AF_INET6 => {
                            let v6 = &*(sa as *const SOCKADDR_IN6);
                            ips.push(std::net::IpAddr::V6(std::net::Ipv6Addr::from(v6.sin6_addr.u.Byte)));
                        }
                        _ => {}
                    }
                }
                u = (*u).Next;
            }
            out.push((name, description, ips));
            p = a.Next;
        }
    }
    out
}

#[cfg(windows)]
pub fn ipv4_entries() -> Vec<Ipv4Entry> {
    adapters()
        .into_iter()
        .flat_map(|(name, description, ips)| {
            ips.into_iter().filter_map(move |ip| match ip {
                std::net::IpAddr::V4(v4) => Some(Ipv4Entry { interface: name.clone(), description: description.clone(), address: v4, internal: v4.is_loopback() }),
                _ => None,
            })
        })
        .collect()
}

#[cfg(windows)]
pub fn has_ipv6_loopback() -> bool {
    adapters().iter().flat_map(|(_, _, ips)| ips).any(|ip| matches!(ip, std::net::IpAddr::V6(v6) if v6.is_loopback()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_is_listed_as_internal() {
        let all = super::ipv4_entries();
        assert!(all.iter().any(|e| e.address == std::net::Ipv4Addr::LOCALHOST && e.internal), "{all:?}");
        assert!(all.iter().filter(|e| !e.address.is_loopback()).all(|e| !e.internal));
    }
}
