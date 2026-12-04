//! The remote URL guard: the PHP twin's `RemoteUrlGuard`, step for step. It turns a URL into one
//! canonical spelling (or refuses it), then refuses blocked ports, names and addresses.

use std::net::Ipv6Addr;

use crate::config::MediaConfig;
use crate::error::RemoteFetchFailed;
use crate::remote::networks;
use crate::remote::resolver;

/// A URL in the one spelling every parser agrees on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalUrl {
    /// `http` or `https`.
    pub scheme: String,
    /// The lower-case host: a name, a dotted quad, or an IPv6 address without brackets.
    pub host: String,
    /// The port, defaulted from the scheme.
    pub port: u16,
    /// Whether the host is an IP address.
    pub ip_literal: bool,
    /// The path and query, starting with `/`, without the fragment.
    pub path_and_query: String,
}

impl CanonicalUrl {
    /// The URL as text, with the default port left out and IPv6 hosts bracketed.
    pub fn to_url(&self) -> String {
        let default = if self.scheme == "https" { 443 } else { 80 };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let port = if self.port == default {
            String::new()
        } else {
            format!(":{}", self.port)
        };
        format!("{}://{host}{port}{}", self.scheme, self.path_and_query)
    }
}

/// A URL that passed the guard, with the addresses the connection must be pinned to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VettedUrl {
    /// The canonical URL.
    pub url: String,
    /// The host.
    pub host: String,
    /// The port.
    pub port: u16,
    /// The vetted addresses. Empty for an allowlisted host name, which isn't resolved.
    pub addresses: Vec<String>,
}

/// The settings the guard reads.
#[derive(Debug, Clone, Default)]
pub struct GuardSettings {
    /// The ports a URL may use, or `None` for any.
    pub allowed_ports: Option<Vec<u16>>,
    /// Host names, addresses and ranges exempt from the guard.
    pub allowed_private_hosts: Vec<String>,
    /// Whether private destinations are refused at all.
    pub block_private_networks: bool,
}

impl GuardSettings {
    /// The settings from the config.
    pub fn from_config(config: &MediaConfig) -> Self {
        Self {
            allowed_ports: config.allowed_ports(),
            allowed_private_hosts: config.allowed_private_hosts(),
            block_private_networks: config.remote_block_private_networks,
        }
    }
}

/// Vets `url`: canonical form, allowed port, then every address the host resolves to.
///
/// # Errors
///
/// A [`RemoteFetchFailed`] naming the reason.
pub async fn vet(url: &str, settings: &GuardSettings) -> Result<VettedUrl, RemoteFetchFailed> {
    let canonical = canonicalise(url)?;
    if let Some(ports) = &settings.allowed_ports
        && !ports.contains(&canonical.port)
    {
        return Err(RemoteFetchFailed::blocked_port(url));
    }
    let allowlist = &settings.allowed_private_hosts;
    if !canonical.ip_literal {
        if networks::allows_host(&canonical.host, allowlist) {
            // Trusted as named: not resolved, so nothing to pin.
            return Ok(VettedUrl {
                url: canonical.to_url(),
                host: canonical.host,
                port: canonical.port,
                addresses: Vec::new(),
            });
        }
        if settings.block_private_networks && networks::is_blocked_hostname(&canonical.host) {
            return Err(RemoteFetchFailed::private_address(url));
        }
    }
    let addresses = if canonical.ip_literal {
        vec![canonical.host.clone()]
    } else {
        resolver::resolve(&canonical.host).await
    };
    if addresses.is_empty() {
        return Err(RemoteFetchFailed::unresolvable(url));
    }
    if settings.block_private_networks {
        for address in &addresses {
            if networks::is_private(address) && !networks::allows_address(address, allowlist) {
                return Err(RemoteFetchFailed::private_address(url));
            }
        }
    }
    Ok(VettedUrl {
        url: canonical.to_url(),
        host: canonical.host,
        port: canonical.port,
        addresses,
    })
}

/// Brings `url` into canonical form, or refuses it.
///
/// # Errors
///
/// A [`RemoteFetchFailed`] with reason `invalid_url`, `scheme`, `credentials`, `port` or
/// `non_canonical_host`.
pub fn canonicalise(url: &str) -> Result<CanonicalUrl, RemoteFetchFailed> {
    if url.chars().any(|character| character.is_ascii_control()) {
        return Err(RemoteFetchFailed::invalid_url(url));
    }
    let Some(colon) = scheme_end(url) else {
        return Err(RemoteFetchFailed::invalid_url(url));
    };
    let scheme = url[..colon].to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(RemoteFetchFailed::unsupported_scheme(url));
    }
    let Some(rest) = url[colon + 1..].strip_prefix("//") else {
        return Err(RemoteFetchFailed::invalid_url(url));
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, remainder) = rest.split_at(cut);
    if authority.is_empty() {
        return Err(RemoteFetchFailed::invalid_url(url));
    }
    // A space, a backslash or `%`, or any other whitespace a WHATWG parser knows, U+FEFF
    // included, which IDNA would drop without a trace.
    if authority.chars().any(|character| {
        matches!(character, ' ' | '\\' | '%')
            || matches!(
                character,
                '\u{00A0}' | '\u{1680}' | '\u{2000}'
                    ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
            )
    }) {
        return Err(RemoteFetchFailed::non_canonical_host(url));
    }
    if authority.contains('@') {
        return Err(RemoteFetchFailed::credentials(url));
    }
    let (host, port) = split_authority(authority, url)?;
    let port = parse_port(port, &scheme, url)?;
    let (host, ip_literal) = parse_host(host, url)?;
    if remainder.contains('\\') {
        return Err(RemoteFetchFailed::invalid_url(url));
    }
    let path_and_query = &remainder[..remainder.find('#').unwrap_or(remainder.len())];
    Ok(CanonicalUrl {
        scheme,
        host,
        port,
        ip_literal,
        path_and_query: if path_and_query.starts_with('/') {
            path_and_query.to_owned()
        } else {
            format!("/{path_and_query}")
        },
    })
}

/// `^([A-Za-z][A-Za-z0-9+.\-]*):`, returning the colon's index.
pub(crate) fn scheme_end(url: &str) -> Option<usize> {
    let bytes = url.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let length = bytes
        .iter()
        .skip(1)
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
        .count()
        + 1;
    (bytes.get(length) == Some(&b':')).then_some(length)
}

fn split_authority<'a>(authority: &'a str, url: &str) -> Result<(&'a str, Option<&'a str>), RemoteFetchFailed> {
    if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return Err(RemoteFetchFailed::non_canonical_host(url));
        };
        let after = &authority[close + 1..];
        if !after.is_empty() && !after.starts_with(':') {
            return Err(RemoteFetchFailed::non_canonical_host(url));
        }
        return Ok((&authority[..=close], after.strip_prefix(':')));
    }
    if authority.matches(':').count() > 1 {
        // An IPv6 address without brackets: where it ends and a port begins is a guess.
        return Err(RemoteFetchFailed::non_canonical_host(url));
    }
    let mut parts = authority.splitn(2, ':');
    let host = parts.next().unwrap_or_default();
    if host.is_empty() {
        return Err(RemoteFetchFailed::invalid_url(url));
    }
    Ok((host, parts.next()))
}

fn parse_port(port: Option<&str>, scheme: &str, url: &str) -> Result<u16, RemoteFetchFailed> {
    let port = match port {
        None | Some("") => return Ok(if scheme == "https" { 443 } else { 80 }),
        Some(port) => port,
    };
    if !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(RemoteFetchFailed::invalid_url(url));
    }
    let digits = port.trim_start_matches('0');
    if digits.is_empty() || digits.len() > 5 {
        return Err(RemoteFetchFailed::blocked_port(url));
    }
    digits.parse::<u16>().map_err(|_| RemoteFetchFailed::blocked_port(url))
}

fn parse_host(host: &str, url: &str) -> Result<(String, bool), RemoteFetchFailed> {
    if let Some(inner) = host.strip_prefix('[') {
        let address = inner.strip_suffix(']').unwrap_or(inner);
        return match address.parse::<Ipv6Addr>() {
            Ok(address) => Ok((address.to_string(), true)),
            Err(_) => Err(RemoteFetchFailed::non_canonical_host(url)),
        };
    }
    if host.contains(['[', ']']) {
        return Err(RemoteFetchFailed::non_canonical_host(url));
    }
    let converted = !host.is_ascii()
        || host
            .split('.')
            .any(|label| label.to_ascii_lowercase().starts_with("xn--"));
    let mut host = if converted {
        to_ascii(host, url)?
    } else {
        host.to_owned()
    };
    host.make_ascii_lowercase();
    if host.ends_with('.') {
        host.pop();
    }
    let labels: Vec<&str> = host.split('.').collect();
    let last = labels.last().copied().unwrap_or_default();
    if is_numeric_label(last) {
        // Ends in a number, so every parser reads an IPv4 address: accepted only as the one
        // spelling all of them agree on, and only when it was typed as one.
        if converted || labels.len() != 4 {
            return Err(RemoteFetchFailed::non_canonical_host(url));
        }
        for label in &labels {
            let canonical = *label == "0"
                || (!label.starts_with('0')
                    && (1..=3).contains(&label.len())
                    && label.bytes().all(|byte| byte.is_ascii_digit()));
            if !canonical || label.parse::<u16>().map_or(true, |octet| octet > 255) {
                return Err(RemoteFetchFailed::non_canonical_host(url));
            }
        }
        return Ok((host, true));
    }
    for label in &labels {
        let valid = (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-'));
        if !valid {
            return Err(RemoteFetchFailed::non_canonical_host(url));
        }
    }
    if host.len() > 253 {
        return Err(RemoteFetchFailed::non_canonical_host(url));
    }
    Ok((host, false))
}

/// `^(0x[0-9a-f]*|[0-9]+)$`
fn is_numeric_label(label: &str) -> bool {
    if let Some(hex) = label.strip_prefix("0x") {
        return hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
    }
    !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_digit())
}

/// UTS #46 non-transitional `ToASCII` with the bidi and CONTEXTJ checks, as PHP's `idn_to_ascii`
/// runs it.
fn to_ascii(host: &str, url: &str) -> Result<String, RemoteFetchFailed> {
    use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};

    // ICU, behind PHP's `idn_to_ascii`, always refuses a label with a leading or trailing hyphen
    // or `--` in positions 3–4, so the check is on here too.
    match Uts46::new().to_ascii(host.as_bytes(), AsciiDenyList::EMPTY, Hyphens::Check, DnsLength::Ignore) {
        Ok(ascii) if ascii.is_ascii() => Ok(ascii.into_owned()),
        _ => Err(RemoteFetchFailed::non_canonical_host(url)),
    }
}
