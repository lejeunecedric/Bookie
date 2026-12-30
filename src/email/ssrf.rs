//! SMTP-specific resolve-then-pin policy (Phase 8 / D5).
//!
//! Unlike CalDAV's broad `allow_private=true`, SMTP opt-in adds ONLY loopback,
//! RFC1918, CGNAT/Tailscale and IPv6 ULA. Sensitive/special ranges stay blocked
//! in both states. Every address is IPv4-mapped normalized before classification
//! and the normalized, validated address is the one returned for pinning.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use thiserror::Error;

use crate::calendar::ssrf::unwrap_v4_mapped;
use crate::config::Cidr;

const fn v4(octets: [u8; 4], prefix: u8) -> Cidr {
    Cidr {
        network: IpAddr::V4(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3])),
        prefix,
    }
}

const fn v6(segments: [u16; 8], prefix: u8) -> Cidr {
    Cidr {
        network: IpAddr::V6(Ipv6Addr::new(
            segments[0],
            segments[1],
            segments[2],
            segments[3],
            segments[4],
            segments[5],
            segments[6],
            segments[7],
        )),
        prefix,
    }
}

/// Additional ranges allowed ONLY when the SMTP-specific opt-in is true.
const LAN_V4: &[Cidr] = &[
    v4([10, 0, 0, 0], 8),
    v4([127, 0, 0, 0], 8),
    v4([172, 16, 0, 0], 12),
    v4([192, 168, 0, 0], 16),
    v4([100, 64, 0, 0], 10),
];
const LAN_V6: &[Cidr] = &[
    v6([0, 0, 0, 0, 0, 0, 0, 1], 128),
    v6([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7),
];

/// Always forbidden, including with allow_private=true.
const ALWAYS_V4: &[Cidr] = &[
    v4([0, 0, 0, 0], 8),
    v4([169, 254, 0, 0], 16),
    v4([100, 100, 100, 200], 32), // Alibaba Cloud IMDS; deny before CGNAT LAN
    v4([192, 0, 0, 0], 24),
    v4([192, 0, 2, 0], 24),
    v4([192, 88, 99, 0], 24),
    v4([192, 31, 196, 0], 24),
    v4([192, 52, 193, 0], 24),
    v4([192, 175, 48, 0], 24),
    v4([198, 18, 0, 0], 15),
    v4([198, 51, 100, 0], 24),
    v4([203, 0, 113, 0], 24),
    v4([224, 0, 0, 0], 4),
    v4([240, 0, 0, 0], 4),
    v4([255, 255, 255, 255], 32),
];
const ALWAYS_V6: &[Cidr] = &[
    v6([0, 0, 0, 0, 0, 0, 0, 0], 128),
    v6([0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254], 128), // AWS IPv6 IMDS; deny before ULA
    v6([0x0100, 0, 0, 0, 0, 0, 0, 0], 64),
    v6([0x2001, 0, 0, 0, 0, 0, 0, 0], 23),
    v6([0x2001, 0x0db8, 0, 0, 0, 0, 0, 0], 32),
    v6([0x2002, 0, 0, 0, 0, 0, 0, 0], 16),
    v6([0x3fff, 0, 0, 0, 0, 0, 0, 0], 20),
    v6([0xfe80, 0, 0, 0, 0, 0, 0, 0], 10),
    v6([0xfec0, 0, 0, 0, 0, 0, 0, 0], 10),
    v6([0xff00, 0, 0, 0, 0, 0, 0, 0], 8),
];
const IPV6_GLOBAL_UNICAST: Cidr = v6([0x2000, 0, 0, 0, 0, 0, 0, 0], 3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SmtpSsrfError {
    #[error("smtp host resolved to no usable addresses")]
    Empty,
    #[error("smtp private network address requires explicit opt-in")]
    PrivateNotAllowed,
    #[error("smtp network address is forbidden")]
    Blocked,
}

fn matches(table: &[Cidr], ip: IpAddr) -> bool {
    table.iter().any(|cidr| cidr.contains(&ip))
}

/// Classify one address after mandatory mapped-IPv4 normalization.
/// Public display/errors deliberately omit the address and host.
pub fn classify_ip(ip: IpAddr, allow_private: bool) -> Result<IpAddr, SmtpSsrfError> {
    let ip = unwrap_v4_mapped(ip);
    let (always, lan) = match ip {
        IpAddr::V4(_) => (ALWAYS_V4, LAN_V4),
        IpAddr::V6(_) => (ALWAYS_V6, LAN_V6),
    };
    if matches(always, ip) {
        return Err(SmtpSsrfError::Blocked);
    }
    if matches(lan, ip) {
        return if allow_private {
            Ok(ip)
        } else {
            Err(SmtpSsrfError::PrivateNotAllowed)
        };
    }
    match ip {
        IpAddr::V4(_) => Ok(ip),
        IpAddr::V6(v6) => {
            // Deprecated IPv4-compatible addresses (not mapped) are not a
            // supported way to smuggle an IPv4 destination past classification.
            if v6.to_ipv4().is_some() {
                return Err(SmtpSsrfError::Blocked);
            }
            // Currently allocated IPv6 global unicast is 2000::/3. Everything
            // else not explicitly allowed above is reserved/unvalidated.
            if IPV6_GLOBAL_UNICAST.contains(&ip) {
                Ok(ip)
            } else {
                Err(SmtpSsrfError::Blocked)
            }
        }
    }
}

/// Validate EVERY resolved address and return normalized addresses for pinning.
/// Any offender rejects the whole answer; no fallback to a "safer-looking" IP.
pub fn validate_resolved(
    addresses: &[IpAddr],
    allow_private: bool,
) -> Result<Vec<IpAddr>, SmtpSsrfError> {
    if addresses.is_empty() {
        return Err(SmtpSsrfError::Empty);
    }
    addresses
        .iter()
        .map(|ip| classify_ip(*ip, allow_private))
        .collect()
}
