//! Address rules for self-hosted OpenAI-compatible servers.
//!
//! Plain `http` is allowed only to home/private addresses so article text
//! never crosses the internet unencrypted; `https` is allowed anywhere.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use reqwest::Url;

/// Why a server address was rejected.
#[derive(Debug, PartialEq, Eq)]
pub enum AddressError {
    Invalid(String),
    PlainHttpPublic,
    Unresolved(String),
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AddressError::Invalid(why) => write!(f, "{why}"),
            AddressError::PlainHttpPublic => {
                write!(f, "Plain http is only allowed to servers on your home network. Use https for this address.")
            }
            AddressError::Unresolved(host) => {
                write!(f, "Couldn't find {host}. Check the address.")
            }
        }
    }
}

impl std::error::Error for AddressError {}

/// Where an allowed address points.
#[derive(Debug, PartialEq, Eq)]
pub struct Reach {
    /// Every resolved address is a home/private one.
    pub home: bool,
}

fn parse(input: &str) -> Result<Url, AddressError> {
    let invalid = |m: &str| AddressError::Invalid(m.to_string());
    let url = Url::parse(input.trim()).map_err(|_| invalid("Enter the address like http://192.168.1.50:11434"))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(invalid("The address must start with http:// or https://"));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(invalid("The address needs a host name or IP address."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("Don't put a user name or password in the address."));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("The address must not contain a query or fragment."));
    }
    Ok(url)
}

/// Trim and canonicalize a server address: `scheme://host[:port][/path]`
/// without a trailing slash or trailing `/v1`.
pub fn normalize(input: &str) -> Result<String, AddressError> {
    let url = parse(input)?;
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push_str(&format!(":{port}"));
    }
    let mut path = url.path().trim_end_matches('/');
    if let Some(rest) = path.strip_suffix("/v1") {
        path = rest.trim_end_matches('/');
    }
    out.push_str(path);
    Ok(out)
}

/// Loopback, RFC 1918, link-local, IPv6 ULA, and CGNAT 100.64.0.0/10.
/// IPv4-mapped IPv6 addresses are judged as IPv4.
pub fn is_home_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => home_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => home_v4(v4),
            None => home_v6(v6),
        },
    }
}

fn home_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || (o[0] == 100 && (64..=127).contains(&o[1]))
}

fn home_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
}

fn judge(scheme_is_http: bool, addrs: &[IpAddr]) -> Result<Reach, AddressError> {
    if addrs.is_empty() {
        return Err(AddressError::Unresolved(String::new()));
    }
    let home = addrs.iter().all(|ip| is_home_ip(*ip));
    if scheme_is_http && !home {
        return Err(AddressError::PlainHttpPublic);
    }
    Ok(Reach { home })
}

/// Resolve the server's host and apply the plain-http rule. Run at save time
/// and again before each run, since DNS can change.
pub async fn check(base_url: &str) -> Result<Reach, AddressError> {
    let url = parse(base_url)?;
    let is_http = url.scheme() == "http";
    let host = url.host_str().unwrap_or_default().to_string();
    let addrs: Vec<IpAddr> = match url.host() {
        Some(url::Host::Ipv4(ip)) => vec![IpAddr::V4(ip)],
        Some(url::Host::Ipv6(ip)) => vec![IpAddr::V6(ip)],
        _ => {
            let port = url.port_or_known_default().unwrap_or(if is_http { 80 } else { 443 });
            tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|_| AddressError::Unresolved(host.clone()))?
                .map(|a| a.ip())
                .collect()
        }
    };
    judge(is_http, &addrs).map_err(|e| match e {
        AddressError::Unresolved(_) => AddressError::Unresolved(host),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_trailing_v1_and_slash() {
        assert_eq!(normalize(" http://192.168.1.50:11434/v1/ ").unwrap(), "http://192.168.1.50:11434");
        assert_eq!(normalize("https://ai.example.com/").unwrap(), "https://ai.example.com");
        assert_eq!(normalize("http://[fd00::1]:8080/v1").unwrap(), "http://[fd00::1]:8080");
        assert!(normalize("ftp://x").is_err());
        assert!(normalize("http://user:pw@10.0.0.2").is_err());
        assert!(normalize("http://10.0.0.2/?a=1").is_err());
        assert!(normalize("http://10.0.0.2/#f").is_err());
        assert!(normalize("192.168.1.5:8080").is_err());
    }

    #[test]
    fn home_ranges() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.50",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.255.254",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(is_home_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "100.128.0.1", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_home_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn mixed_and_empty_resolution() {
        let mixed: Vec<IpAddr> = vec!["192.168.1.2".parse().unwrap(), "8.8.8.8".parse().unwrap()];
        assert_eq!(judge(true, &mixed), Err(AddressError::PlainHttpPublic));
        assert_eq!(judge(false, &mixed), Ok(Reach { home: false }));
        assert!(matches!(judge(true, &[]), Err(AddressError::Unresolved(_))));
    }

    #[test]
    fn messages() {
        assert_eq!(
            AddressError::PlainHttpPublic.to_string(),
            "Plain http is only allowed to servers on your home network. Use https for this address."
        );
        assert_eq!(AddressError::Unresolved("box.lan".into()).to_string(), "Couldn't find box.lan. Check the address.");
    }

    #[tokio::test]
    async fn plain_http_to_public_ip_is_refused_https_allowed() {
        assert!(matches!(check("http://8.8.8.8:80").await, Err(AddressError::PlainHttpPublic)));
        assert!(!check("https://8.8.8.8").await.unwrap().home);
        assert!(check("http://[::1]:11434").await.unwrap().home);
    }
}
