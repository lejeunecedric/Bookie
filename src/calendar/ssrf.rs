//! Hand-rolled SSRF guard for admin-supplied CalDAV URLs (SEC-02, TM-P2-01).
//!
//! Default-deny blocklist of the ranges a server must never dial: loopback,
//! RFC1918, link-local + cloud metadata, CGNAT, IETF protocol assignments,
//! documentation ranges, multicast, reserved, and the IPv6 equivalents.
//! Enforced at config [`resolve`](crate::config::resolve) time (boot) and,
//! in 02-02, again per request (resolve-then-pin, D-13 fail-closed).
//!
//! Zero dependencies: the blocklist is a const table of [`Cidr`] networks
//! reusing the trusted-proxy CIDR type from `config` (research §5.1/D3).
//! Std IP predicates are deliberately NOT used: `is_loopback()` and
//! `is_private()` both return false for v4-mapped IPv6 (`::ffff:127.0.0.1`),
//! research pitfall C4 — mapped addresses are unwrapped and re-checked as v4
//! before classification instead.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use reqwest::Url;

use crate::config::Cidr;

/// Default-deny IPv4 networks (research §5.1). Order is irrelevant: a match
/// on ANY entry blocks; the first match is reported for the error message.
const BLOCKED_V4: &[Cidr] = &[
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(0, 0, 0, 0)),
        prefix: 8, // "this" network
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 0)),
        prefix: 8, // RFC1918
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 0)),
        prefix: 8, // loopback
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(169, 254, 0, 0)),
        prefix: 16, // link-local + cloud metadata (169.254.169.254)
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(172, 16, 0, 0)),
        prefix: 12, // RFC1918
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(192, 168, 0, 0)),
        prefix: 16, // RFC1918
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(100, 64, 0, 0)),
        prefix: 10, // CGNAT
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 0, 0)),
        prefix: 24, // IETF protocol assignments
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 0)),
        prefix: 24, // documentation (TEST-NET-1)
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(198, 18, 0, 0)),
        prefix: 15, // benchmarking
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 0)),
        prefix: 24, // documentation (TEST-NET-2)
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 0)),
        prefix: 24, // documentation (TEST-NET-3)
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(224, 0, 0, 0)),
        prefix: 4, // multicast
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(240, 0, 0, 0)),
        prefix: 4, // reserved + limited broadcast
    },
    Cidr {
        network: IpAddr::V4(std::net::Ipv4Addr::new(255, 255, 255, 255)),
        prefix: 32, // limited broadcast (subsumed by /4, listed per plan)
    },
];

/// Default-deny IPv6 networks (research §5.1).
const BLOCKED_V6: &[Cidr] = &[
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0)),
        prefix: 128, // :: unspecified
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1)),
        prefix: 128, // ::1 loopback
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0)),
        prefix: 96, // ::/96 deprecated IPv4-compatible IPv6 (includes :: and ::1)
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)),
        prefix: 7, // fc00::/7 unique-local
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0)),
        prefix: 10, // fe80::/10 link-local
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 0)),
        prefix: 32, // 2001:db8::/32 documentation
    },
    Cidr {
        network: IpAddr::V6(std::net::Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0)),
        prefix: 8, // ff00::/8 multicast
    },
];

/// Why a host failed (or did not fail) the SSRF check.
#[derive(Debug)]
pub enum SsrfBlock {
    /// At least one resolved address fell inside the default-deny blocklist;
    /// each offender carries the CIDR range that caught it.
    Blocked {
        host: String,
        offenders: Vec<(IpAddr, Cidr)>,
    },
    /// DNS resolution failed. Boot treats this as a warning and continues
    /// (Phase 1's own test config uses an unresolvable example.com host);
    /// the request-time check fail-closes per D-13 (02-02).
    Unresolvable { host: String },
}

/// Unwrap v4-mapped IPv6 (`::ffff:a.b.c.d`) to the plain v4 address.
/// Std's `is_loopback()` / `is_private()` return false for mapped addresses
/// (research C4), so classification must never see them un-unwrapped.
pub(crate) fn unwrap_v4_mapped(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// The blocklist range that catches `ip` (after v4-mapped unwrap), if any.
fn matching_block(ip: IpAddr) -> Option<Cidr> {
    let ip = unwrap_v4_mapped(ip);
    let table = match ip {
        IpAddr::V4(_) => BLOCKED_V4,
        IpAddr::V6(_) => BLOCKED_V6,
    };
    table.iter().find(|cidr| cidr.contains(&ip)).copied()
}

/// True when `ip` falls inside the default-deny SSRF blocklist.
pub fn ip_is_blocked(ip: IpAddr) -> bool {
    matching_block(ip).is_some()
}

/// Resolve `host` and reject it when any resolved address is inside the
/// blocklist — unless `allow_private` opts this connection out (per-connection
/// flag for LAN calendars, SEC-02). IP literals resolve without DNS.
pub fn resolve_and_check(host: &str, allow_private: bool) -> Result<Vec<IpAddr>, SsrfBlock> {
    let addrs: Vec<IpAddr> = (host, 0u16)
        .to_socket_addrs()
        .map_err(|_| SsrfBlock::Unresolvable {
            host: host.to_string(),
        })?
        .map(|sa| sa.ip())
        .collect();
    if addrs.is_empty() {
        return Err(SsrfBlock::Unresolvable {
            host: host.to_string(),
        });
    }
    if allow_private {
        return Ok(addrs);
    }
    let offenders: Vec<(IpAddr, Cidr)> = addrs
        .iter()
        .filter_map(|addr| matching_block(*addr).map(|cidr| (*addr, cidr)))
        .collect();
    if offenders.is_empty() {
        Ok(addrs)
    } else {
        Err(SsrfBlock::Blocked {
            host: host.to_string(),
            offenders,
        })
    }
}

/// Extract the host from an `http(s)` URL for the SSRF check. Strips scheme,
/// userinfo, port, path/query/fragment, and IPv6 brackets. Returns `None` for
/// non-http(s) schemes, a missing/empty authority, or a scheme-less string —
/// config validation treats that as a fail-fast error.
pub fn url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    // Authority runs up to the first path/query/fragment delimiter.
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .filter(|a| !a.is_empty())?;
    // Strip userinfo (credentials must never reach the resolver).
    let authority = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let host = if let Some(rest) = authority.strip_prefix('[') {
        // Bracketed IPv6 literal: up to the closing bracket.
        let end = rest.find(']')?;
        &rest[..end]
    } else {
        // Unbracketed: strip a port only when there is exactly one colon and
        // the port part is digits — otherwise keep the whole authority (a
        // bare, non-conforming IPv6 literal must not be truncated).
        match authority.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && !h.contains(':') && !p.is_empty() => h,
            _ => authority,
        }
    };
    if host.is_empty() { None } else { Some(host) }
}

/// Per-step default timeouts (research §1.1 "timeouts per step"). `connect`
/// bounds TCP+TLS establishment; `read` is the total per-request budget —
/// reqwest exposes no separate read deadline, so `.timeout()` serves as it.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Resolve-then-pin HTTP client factory (PD-6, TM-P2-05).
///
/// Resolves `base`'s host, rejects it when ANY resolved IP falls in the
/// default-deny blocklist (unless the per-connection `allow_private` opt-in
/// is set), then builds a [`reqwest::Client`] whose DNS is **pinned** to the
/// vetted IPs — the connect target is therefore exactly the checked target,
/// closing the DNS-rebinding TOCTOU a check-then-connect would leave open.
///
/// Redirects are NOT followed by the client (`Policy::none()`): the discovery
/// module ([`super::discovery`]) enforces the same-host-only, re-pinned
/// redirect policy itself (TM-P2-07), so credentials never reach a cross-host
/// Location. Timeouts use the [`DEFAULT_CONNECT_TIMEOUT`] /
/// [`DEFAULT_READ_TIMEOUT`] constants.
pub fn pinned_client(base: &Url, allow_private: bool) -> Result<reqwest::Client, SsrfBlock> {
    pinned_client_with_timeouts(
        base,
        allow_private,
        DEFAULT_CONNECT_TIMEOUT,
        DEFAULT_READ_TIMEOUT,
    )
}

/// [`pinned_client`] with explicit connect/read timeouts. Production uses the
/// defaults via [`pinned_client`]; the discovery chain exposes a
/// `discover_with_timeouts` seam so tests inject short deadlines and exercise
/// the [`StepStatus::Timeout`](crate::calendar::discovery::StepStatus::Timeout)
/// path without waiting 30s.
pub fn pinned_client_with_timeouts(
    base: &Url,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Result<reqwest::Client, SsrfBlock> {
    let host = base.host_str().ok_or_else(|| SsrfBlock::Unresolvable {
        host: String::new(),
    })?;
    // Resolve + blocklist check FIRST; only vetted IPs may be pinned (PD-6).
    let ips = resolve_and_check(host, allow_private)?;
    let port = base
        .port_or_known_default()
        .ok_or_else(|| SsrfBlock::Unresolvable {
            host: host.to_string(),
        })?;
    let addrs: Vec<SocketAddr> = ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
    // The builder only ever receives a vetted, non-empty IP list, a valid
    // port, and fixed TLS/redirect config — a build failure here would be a
    // programming error, not a runtime condition.
    // 07-01 / D-67: use_preconfigured_tls with the webpki-roots-backed
    // ClientConfig bypasses rustls-platform-verifier (which needs a system
    // trust store). This makes HTTPS CalDAV work in FROM scratch containers
    // with zero system files. The Mozilla root program covers all public
    // CAs; LAN calendars with internal CAs should use allow_private + a
    // plain-HTTP URL or add their CA to the system store on non-scratch
    // deployments.
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(crate::tls::webpki_root_store_client_config())
        .resolve_to_addrs(host, &addrs)
        .connect_timeout(connect)
        .timeout(read)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client builder misconfigured");
    Ok(client)
}

/// The single vetted IP for `host` (first resolved address after the
/// blocklist check) for simple flows that do not need a full client.
pub fn pin_for(host: &str, allow_private: bool) -> Result<IpAddr, SsrfBlock> {
    resolve_and_check(host, allow_private)?
        .into_iter()
        .next()
        .ok_or_else(|| SsrfBlock::Unresolvable {
            host: host.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_mapped_unwrap_precedes_classification() {
        // The std trap (research C4): mapped loopback must classify as v4.
        let expected: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(
            unwrap_v4_mapped("::ffff:127.0.0.1".parse().unwrap()),
            expected
        );
        let public: IpAddr = "2001:4860:4860::8888".parse().unwrap();
        assert_eq!(unwrap_v4_mapped(public), public);
    }

    #[test]
    fn deprecated_ipv4_compatible_v6_is_blocked() {
        for value in ["::127.0.0.1", "::10.0.0.1", "::8.8.8.8"] {
            let address: IpAddr = value.parse().unwrap();
            assert!(
                ip_is_blocked(address),
                "IPv4-compatible {value} must not bypass CalDAV classification"
            );
        }
        // Mapped addresses retain their existing normalize-then-classify path.
        assert!(ip_is_blocked("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!ip_is_blocked("::ffff:8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn url_host_strips_userinfo_and_port() {
        assert_eq!(
            url_host("https://u:***@caldav.lan:8443/dav"),
            Some("caldav.lan")
        );
        assert_eq!(url_host("http://10.0.0.5:8080"), Some("10.0.0.5"));
        assert_eq!(url_host("https://[fd00::1]:443/x?y=1"), Some("fd00::1"));
        assert_eq!(
            url_host("https://caldav.example.com"),
            Some("caldav.example.com")
        );
    }

    /// 02-02 Task 1: the request-time resolve-then-pin factory (PD-6) must
    /// reject a loopback host unless the per-connection `allow_private` opt-in
    /// is set (TM-P2-05). `https://127.0.0.1/` resolves into the blocklist.
    #[test]
    fn pinned_client_rejects_blocked_host() {
        let url = reqwest::Url::parse("https://127.0.0.1/").unwrap();
        // Default-deny: 127.0.0.1 is blocked → Err without the opt-in.
        assert!(
            matches!(pinned_client(&url, false), Err(SsrfBlock::Blocked { .. })),
            "pinned_client must reject a loopback host unless allow_private"
        );
        // allow_private is the only escape → a vetted client is built.
        assert!(
            pinned_client(&url, true).is_ok(),
            "allow_private must permit the loopback host"
        );
    }
}
