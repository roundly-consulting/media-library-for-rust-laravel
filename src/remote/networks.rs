//! The blocked-network table, shared with the PHP twin's `PrivateNetworks` and pinned by the
//! `blocked-networks.json` contract fixture.

use std::net::{IpAddr, Ipv4Addr};

/// Destinations a server must never dial: loopback, private, link-local, cloud metadata,
/// documentation and reserved ranges, IPv4 and IPv6.
pub const BLOCKED: &[&str] = &[
    "0.0.0.0/8",        // "this" network
    "10.0.0.0/8",       // private
    "100.64.0.0/10",    // carrier-grade NAT (Alibaba Cloud metadata at 100.100.100.200)
    "127.0.0.0/8",      // loopback
    "168.63.129.16/32", // Azure WireServer
    "169.254.0.0/16",   // link-local: AWS, GCP, Azure, OpenStack metadata
    "172.16.0.0/12",    // private
    "192.0.0.0/24",     // IETF protocol assignments (Oracle Cloud metadata at 192.0.0.192)
    "192.0.2.0/24",     // documentation
    "192.88.99.0/24",   // 6to4 relay anycast
    "192.168.0.0/16",   // private
    "198.18.0.0/15",    // benchmarking
    "198.51.100.0/24",  // documentation
    "203.0.113.0/24",   // documentation
    "224.0.0.0/4",      // multicast
    "240.0.0.0/4",      // reserved, broadcast
    "64:ff9b:1::/48",   // NAT64, local use
    "100::/64",         // discard
    "2001::/23",        // IETF protocol assignments (Teredo included)
    "2001:db8::/32",    // documentation
    "3fff::/20",        // documentation (RFC 9637)
    "5f00::/16",        // SRv6 SIDs (RFC 9602)
    "fc00::/7",         // unique local (AWS metadata over IPv6 at fd00:ec2::254)
    "fe80::/10",        // link-local
    "fec0::/10",        // site-local
    "ff00::/8",         // multicast
];

/// IPv6 ranges that carry an IPv4 address, with the byte offset it starts at. The embedded
/// address is judged as IPv4.
pub const IPV4_EMBEDDING: &[(&str, usize)] = &[
    ("::ffff:0:0/96", 12),   // IPv4-mapped
    ("::/96", 12),           // IPv4-compatible, incl. :: and ::1
    ("64:ff9b::/96", 12),    // NAT64
    ("::ffff:0:0:0/96", 12), // IPv4-translated (RFC 2765)
    ("2002::/16", 2),        // 6to4: 2002:AABB:CCDD::/48 carries AA.BB.CC.DD
];

/// Host names refused before any lookup.
pub const BLOCKED_HOSTNAMES: &[&str] = &["localhost"];

/// Host name suffixes refused before any lookup.
pub const BLOCKED_HOSTNAME_SUFFIXES: &[&str] = &[".localhost"];

/// Whether `address` is in a blocked range. Anything that doesn't parse as an IP address counts as
/// blocked; an IPv6 zone id (`fe80::1%eth0`) is ignored.
pub fn is_private(address: &str) -> bool {
    let address = if address.contains(':') {
        address.split('%').next().unwrap_or(address)
    } else {
        address
    };
    let Ok(ip) = address.parse::<IpAddr>() else {
        return true;
    };
    let bytes = octets(ip);
    if let Some(embedded) = embedded_ipv4(&bytes) {
        return is_private(&embedded.to_string());
    }
    BLOCKED.iter().any(|range| bytes_in_range(&bytes, range))
}

/// Whether `host` is a blocked name (`localhost`, `*.localhost`), with or without a trailing dot.
pub fn is_blocked_hostname(host: &str) -> bool {
    let host = without_trailing_dot(&host.to_ascii_lowercase()).to_owned();
    BLOCKED_HOSTNAMES.contains(&host.as_str()) || BLOCKED_HOSTNAME_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
}

/// Whether an allowlist entry is an address or an `address/prefix` range rather than a host name.
pub fn is_address_or_range(entry: &str) -> bool {
    entry.split('/').next().unwrap_or(entry).parse::<IpAddr>().is_ok()
}

/// Whether `entry` is a valid `address/prefix` range.
pub fn is_valid_range(entry: &str) -> bool {
    let mut parts = entry.splitn(2, '/');
    let network = parts.next().unwrap_or_default();
    let Some(prefix) = parts.next() else {
        return false;
    };
    let Ok(ip) = network.parse::<IpAddr>() else {
        return false;
    };
    !prefix.is_empty()
        && prefix.bytes().all(|byte| byte.is_ascii_digit())
        && prefix.parse::<usize>().is_ok_and(|bits| bits <= octets(ip).len() * 8)
}

/// Whether the allowlist names `host` (case-insensitive, trailing dot ignored).
pub fn allows_host(host: &str, allowlist: &[String]) -> bool {
    let host = host.to_ascii_lowercase();
    let host = without_trailing_dot(&host);
    allowlist
        .iter()
        .any(|entry| !is_address_or_range(entry) && without_trailing_dot(&entry.trim().to_ascii_lowercase()) == host)
}

/// Whether an allowlisted address or range covers `address` (or the IPv4 address it embeds).
pub fn allows_address(address: &str, allowlist: &[String]) -> bool {
    let Ok(ip) = address.parse::<IpAddr>() else {
        return false;
    };
    let bytes = octets(ip);
    let mut candidates = vec![bytes.clone()];
    if let Some(embedded) = embedded_ipv4(&bytes) {
        candidates.push(embedded.octets().to_vec());
    }
    allowlist
        .iter()
        .filter(|entry| is_address_or_range(entry))
        .any(|entry| {
            let range = if entry.contains('/') {
                entry.clone()
            } else {
                format!("{entry}/{}", if entry.contains(':') { 128 } else { 32 })
            };
            candidates.iter().any(|candidate| bytes_in_range(candidate, &range))
        })
}

fn without_trailing_dot(name: &str) -> &str {
    name.strip_suffix('.').unwrap_or(name)
}

fn octets(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(v4) => v4.octets().to_vec(),
        IpAddr::V6(v6) => v6.octets().to_vec(),
    }
}

fn embedded_ipv4(bytes: &[u8]) -> Option<Ipv4Addr> {
    if bytes.len() != 16 {
        return None;
    }
    IPV4_EMBEDDING
        .iter()
        .find(|(range, _)| bytes_in_range(bytes, range))
        .and_then(|&(_, offset)| {
            let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
            Some(Ipv4Addr::from(slice))
        })
}

fn bytes_in_range(bytes: &[u8], range: &str) -> bool {
    let mut parts = range.splitn(2, '/');
    let network = parts.next().unwrap_or_default();
    let bits: usize = parts.next().and_then(|bits| bits.parse().ok()).unwrap_or(0);
    let network_bytes = match network.parse::<IpAddr>() {
        Ok(ip) => octets(ip),
        Err(_) => return false,
    };
    if network_bytes.len() != bytes.len() {
        return false;
    }
    let whole = bits / 8;
    if bytes.get(..whole) != network_bytes.get(..whole) {
        return false;
    }
    let rest = bits % 8;
    if rest == 0 {
        return true;
    }
    let mask = 0xFF_u8 << (8 - rest);
    match (bytes.get(whole), network_bytes.get(whole)) {
        (Some(byte), Some(network_byte)) => byte & mask == network_byte & mask,
        _ => false,
    }
}
