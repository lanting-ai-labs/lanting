//! Workspace IP allowlist normalization and trusted-proxy client IP resolution.

use std::net::IpAddr;

use ipnet::IpNet;

/// Comma-separated CIDRs for reverse proxies trusted to append X-Forwarded-For.
pub const ENV_TRUSTED_PROXY_CIDRS: &str = "LANTING_TRUSTED_PROXY_CIDRS";
/// Maximum number of CIDRs stored on one workspace.
pub const MAX_ALLOWED_IP_CIDRS: usize = 64;

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(ipv6) => ipv6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(ipv6)),
        ipv4 => ipv4,
    }
}

fn parse_network(raw: &str) -> Result<IpNet, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("CIDR must not be empty".to_owned());
    }
    let network = if raw.contains('/') {
        raw.parse::<IpNet>()
            .map_err(|_| format!("invalid IP network {raw}"))?
    } else {
        raw.parse::<IpAddr>()
            .map(IpNet::from)
            .map_err(|_| format!("invalid IP address {raw}"))?
    };
    Ok(network.trunc())
}

/// Validates, canonicalizes, de-duplicates and bounds a workspace allowlist.
pub fn normalize_ip_allowlist(values: &[String]) -> Result<Vec<String>, String> {
    if values.len() > MAX_ALLOWED_IP_CIDRS {
        return Err(format!(
            "allowed_ip_cidrs must contain at most {MAX_ALLOWED_IP_CIDRS} entries"
        ));
    }
    let mut normalized = Vec::with_capacity(values.len());
    for value in values {
        let network = parse_network(value)?;
        if network.prefix_len() == 0 {
            return Err("allowed_ip_cidrs must not contain a zero-prefix network".to_owned());
        }
        let network = network.to_string();
        if !normalized.contains(&network) {
            normalized.push(network);
        }
    }
    Ok(normalized)
}

/// Parses trusted reverse-proxy networks from an environment-style list.
pub fn parse_trusted_proxy_cidrs(raw: &str) -> Result<Vec<IpNet>, String> {
    let mut networks = Vec::new();
    for value in raw
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let network = parse_network(value)?;
        if network.prefix_len() == 0 {
            return Err("trusted proxy CIDRs must not use a zero prefix".to_owned());
        }
        if !networks.contains(&network) {
            networks.push(network);
        }
    }
    Ok(networks)
}

/// Reads trusted reverse-proxy networks from [`ENV_TRUSTED_PROXY_CIDRS`].
pub fn trusted_proxy_cidrs_from_env() -> Vec<IpNet> {
    let raw = std::env::var(ENV_TRUSTED_PROXY_CIDRS).unwrap_or_default();
    match parse_trusted_proxy_cidrs(&raw) {
        Ok(networks) => networks,
        Err(error) => {
            tracing::warn!(%error, "ignoring invalid LANTING_TRUSTED_PROXY_CIDRS");
            Vec::new()
        }
    }
}

fn is_trusted(ip: IpAddr, trusted: &[IpNet]) -> bool {
    let ip = canonical_ip(ip);
    trusted.iter().any(|network| network.contains(&ip))
}

/// Resolves the effective client IP from a direct peer and X-Forwarded-For.
///
/// X-Forwarded-For is ignored unless the direct peer is a configured trusted
/// proxy. Trusted hops are removed right-to-left so a client cannot spoof the
/// left side of the header. Missing or malformed proxy evidence fails closed.
pub fn resolve_client_ip(
    peer: Option<IpAddr>,
    forwarded_for: &[String],
    trusted_proxies: &[IpNet],
) -> Option<IpAddr> {
    let peer = canonical_ip(peer?);
    if trusted_proxies.is_empty() || !is_trusted(peer, trusted_proxies) {
        return Some(peer);
    }
    let mut hops = Vec::new();
    for header in forwarded_for {
        for value in header
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            hops.push(canonical_ip(value.parse::<IpAddr>().ok()?));
        }
    }
    if hops.is_empty() {
        return None;
    }
    let mut candidate = peer;
    for hop in hops.into_iter().rev() {
        if !is_trusted(candidate, trusted_proxies) {
            break;
        }
        candidate = hop;
    }
    (!is_trusted(candidate, trusted_proxies)).then_some(candidate)
}

/// Returns whether `ip` matches at least one stored CIDR.
pub fn ip_is_allowed(ip: IpAddr, allowed_cidrs: &[String]) -> bool {
    let ip = canonical_ip(ip);
    allowed_cidrs.iter().any(|value| {
        value
            .parse::<IpNet>()
            .map(|network| network.contains(&ip))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidrs_are_validated_and_canonicalized() {
        assert_eq!(
            normalize_ip_allowlist(&[
                "203.0.113.9/24".to_owned(),
                "203.0.113.10".to_owned(),
                "2001:db8::1".to_owned(),
                "203.0.113.0/24".to_owned(),
            ])
            .unwrap(),
            vec!["203.0.113.0/24", "203.0.113.10/32", "2001:db8::1/128"]
        );
        assert!(normalize_ip_allowlist(&["0.0.0.0/0".to_owned()]).is_err());
        assert!(normalize_ip_allowlist(&["not-an-ip".to_owned()]).is_err());
    }

    #[test]
    fn forwarded_for_is_only_used_from_trusted_proxies() {
        let proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let client: IpAddr = "203.0.113.8".parse().unwrap();
        let trusted = parse_trusted_proxy_cidrs("10.0.0.0/8").unwrap();
        assert_eq!(
            resolve_client_ip(
                Some(proxy),
                &["198.51.100.4, 203.0.113.8, 10.0.0.9".to_owned()],
                &trusted
            ),
            Some(client)
        );
        assert_eq!(
            resolve_client_ip(Some(client), &["198.51.100.4".to_owned()], &trusted),
            Some(client)
        );
        assert_eq!(resolve_client_ip(Some(proxy), &[], &trusted), None);
        assert_eq!(
            resolve_client_ip(Some(proxy), &["invalid".to_owned()], &trusted),
            None
        );
    }

    #[test]
    fn allowlist_matches_ipv4_ipv6_and_mapped_addresses() {
        let allowed = vec!["203.0.113.0/24".to_owned(), "2001:db8::/32".to_owned()];
        assert!(ip_is_allowed("203.0.113.42".parse().unwrap(), &allowed));
        assert!(ip_is_allowed(
            "::ffff:203.0.113.42".parse().unwrap(),
            &allowed
        ));
        assert!(ip_is_allowed("2001:db8::42".parse().unwrap(), &allowed));
        assert!(!ip_is_allowed("198.51.100.42".parse().unwrap(), &allowed));
    }
}
