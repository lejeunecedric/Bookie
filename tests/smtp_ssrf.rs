use std::net::IpAddr;

use bookie::email::ssrf::{SmtpSsrfError, classify_ip, validate_resolved};

fn ip(value: &str) -> IpAddr {
    value.parse().unwrap()
}

#[test]
fn public_addresses_are_allowed_in_both_states() {
    for value in ["8.8.8.8", "1.1.1.1", "2001:4860:4860::8888"] {
        for allow_private in [false, true] {
            assert_eq!(classify_ip(ip(value), allow_private), Ok(ip(value)));
        }
    }
}

#[test]
fn only_explicit_lan_ranges_are_added_by_opt_in() {
    for value in [
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.1.20",
        "127.0.0.1",
        "100.64.0.1",
        "100.127.255.254",
        "::1",
        "fc00::1",
        "fd12:3456::1",
    ] {
        assert_eq!(
            classify_ip(ip(value), false),
            Err(SmtpSsrfError::PrivateNotAllowed),
            "{value} must be denied without opt-in"
        );
        assert_eq!(
            classify_ip(ip(value), true),
            Ok(ip(value)),
            "{value} must be allowed with SMTP opt-in"
        );
    }

    // Neighbouring non-LAN special ranges do not become allowed by opt-in.
    for value in ["11.0.0.1", "172.32.0.1", "100.128.0.1"] {
        assert_eq!(classify_ip(ip(value), false), Ok(ip(value)));
        assert_eq!(classify_ip(ip(value), true), Ok(ip(value)));
    }
}

#[test]
fn sensitive_and_special_ranges_are_always_blocked() {
    for value in [
        "0.0.0.0",
        "0.1.2.3",
        "169.254.169.254",
        "192.0.0.1",
        "192.0.2.10",
        "192.88.99.1",
        "198.18.0.1",
        "198.51.100.2",
        "203.0.113.3",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "100::1",
        "2001::1",
        "2001:2::1",
        "2001:db8::1",
        "2002::1",
        "3fff::1",
        "fe80::1",
        "fec0::1",
        "ff02::1",
        "64:ff9b::127.0.0.1",
        "::127.0.0.1",
    ] {
        for allow_private in [false, true] {
            assert_eq!(
                classify_ip(ip(value), allow_private),
                Err(SmtpSsrfError::Blocked),
                "{value} must stay blocked when allow_private={allow_private}"
            );
        }
    }
}

#[test]
fn cloud_metadata_is_blocked_even_with_opt_in_and_mapped() {
    for value in ["100.100.100.200", "::ffff:100.100.100.200", "fd00:ec2::254"] {
        for allow_private in [false, true] {
            assert_eq!(
                classify_ip(ip(value), allow_private),
                Err(SmtpSsrfError::Blocked),
                "cloud metadata {value} leaked with allow_private={allow_private}"
            );
        }
    }
}

#[test]
fn mapped_ipv4_is_normalized_before_every_classification() {
    for (mapped, normalized, private) in [
        ("::ffff:127.0.0.1", "127.0.0.1", true),
        ("::ffff:10.0.0.8", "10.0.0.8", true),
        ("::ffff:100.64.0.1", "100.64.0.1", true),
        ("::ffff:169.254.169.254", "169.254.169.254", false),
        ("::ffff:192.0.2.1", "192.0.2.1", false),
        ("::ffff:8.8.8.8", "8.8.8.8", false),
    ] {
        let expected = if private {
            Err(SmtpSsrfError::PrivateNotAllowed)
        } else if normalized == "8.8.8.8" {
            Ok(ip(normalized))
        } else {
            Err(SmtpSsrfError::Blocked)
        };
        assert_eq!(classify_ip(ip(mapped), false), expected);
        let opted_in = if normalized == "169.254.169.254" || normalized == "192.0.2.1" {
            Err(SmtpSsrfError::Blocked)
        } else {
            Ok(ip(normalized))
        };
        assert_eq!(classify_ip(ip(mapped), true), opted_in);
    }
}

#[test]
fn mixed_dns_answers_are_all_or_nothing() {
    let lan_mix = [ip("8.8.8.8"), ip("::ffff:127.0.0.1")];
    assert_eq!(
        validate_resolved(&lan_mix, false),
        Err(SmtpSsrfError::PrivateNotAllowed)
    );
    assert_eq!(
        validate_resolved(&lan_mix, true),
        Ok(vec![ip("8.8.8.8"), ip("127.0.0.1")])
    );

    let metadata_mix = [ip("8.8.8.8"), ip("::ffff:169.254.169.254")];
    for allow_private in [false, true] {
        assert_eq!(
            validate_resolved(&metadata_mix, allow_private),
            Err(SmtpSsrfError::Blocked)
        );
    }
    assert_eq!(validate_resolved(&[], true), Err(SmtpSsrfError::Empty));
}
