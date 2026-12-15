//! SEC-02 / TM-P2-01 acceptance tests: the hand-rolled SSRF guard.
//!
//! All IPs below are neutral, well-known fixture addresses (documentation
//! ranges, RFC1918, public DNS resolvers) — never real credentials or hosts.

use std::net::IpAddr;

use bookie::calendar::ssrf::{self, SsrfBlock};
use bookie::config::{CaldavSection, FileConfig, resolve};
use bookie::secrets::SecretString;

fn ip(s: &str) -> IpAddr {
    s.parse().expect("valid IP fixture")
}

#[test]
fn blocks_rfc1918_and_loopback() {
    for blocked in [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "10.255.255.255",
        "127.0.0.1",
        "127.1.2.3",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.0.1",
        "192.168.255.255",
    ] {
        assert!(
            ssrf::ip_is_blocked(ip(blocked)),
            "{blocked} must be blocked"
        );
    }
    // Just outside the ranges stays allowed.
    for allowed in [
        "1.1.1.1",
        "9.255.255.255",
        "11.0.0.1",
        "128.0.0.1",
        "172.15.255.255",
        "172.32.0.1",
        "192.169.0.1",
    ] {
        assert!(
            !ssrf::ip_is_blocked(ip(allowed)),
            "{allowed} must be allowed"
        );
    }
}

#[test]
fn blocks_linklocal_metadata_and_cgnat() {
    for blocked in [
        "100.64.0.1",
        "100.127.255.255",
        "169.254.0.1",
        "169.254.169.254",
        "169.254.255.255",
        "192.0.0.1",
        "192.0.2.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "239.255.255.255",
        "240.0.0.1",
        "255.255.255.255",
    ] {
        assert!(
            ssrf::ip_is_blocked(ip(blocked)),
            "{blocked} must be blocked"
        );
    }
    for allowed in [
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "169.253.255.255",
        "192.1.0.1",
        "198.17.255.255",
        "198.20.0.1",
        "198.51.101.1",
        "203.0.114.1",
        "223.0.0.1",
    ] {
        assert!(
            !ssrf::ip_is_blocked(ip(allowed)),
            "{allowed} must be allowed"
        );
    }
}

#[test]
fn blocks_v4_mapped_loopback_and_private() {
    // The std trap (research C4): is_loopback() is FALSE for mapped addresses.
    assert!(
        !ip("::ffff:127.0.0.1").is_loopback(),
        "std predicate must not catch v4-mapped loopback"
    );
    for blocked in [
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:172.16.0.1",
        "::ffff:192.168.1.1",
        "::ffff:169.254.169.254",
    ] {
        assert!(
            ssrf::ip_is_blocked(ip(blocked)),
            "{blocked} must be blocked via v4-mapped unwrap"
        );
    }
    assert!(
        !ssrf::ip_is_blocked(ip("::ffff:8.8.8.8")),
        "mapped public IP must stay allowed"
    );
}

#[test]
fn blocks_ula_linklocal_multicast_v6() {
    for blocked in [
        "::",
        "::1",
        "fc00::1",
        "fc00::ffff:ffff",
        "fd12:3456::1",
        "fe80::1",
        "febf::ffff",
        "ff00::1",
        "ff02::1",
        "2001:db8::1",
        "2001:db8:ffff::1",
    ] {
        assert!(
            ssrf::ip_is_blocked(ip(blocked)),
            "{blocked} must be blocked"
        );
    }
    for allowed in [
        "2001:4860:4860::8888",
        "2606:4700:4700::1111",
        "2001:db9::1",
        "fe70::1",
    ] {
        assert!(
            !ssrf::ip_is_blocked(ip(allowed)),
            "{allowed} must be allowed"
        );
    }
}

#[test]
fn allow_private_bypasses_blocklist() {
    let ips = ssrf::resolve_and_check("127.0.0.1", true)
        .expect("allow_private = true must bypass the blocklist");
    assert!(ips.contains(&ip("127.0.0.1")));
    let ips = ssrf::resolve_and_check("169.254.169.254", true)
        .expect("allow_private = true must bypass even cloud-metadata range");
    assert!(!ips.is_empty());
}

#[test]
fn public_ip_allowed() {
    let ips = ssrf::resolve_and_check("1.1.1.1", false).expect("public IP must pass");
    assert_eq!(ips, vec![ip("1.1.1.1")]);
    assert!(
        !ssrf::ip_is_blocked(ip("2606:4700:4700::1111")),
        "public IPv6 must pass"
    );
}

#[test]
fn resolve_and_check_rejects_blocked_host() {
    let err = ssrf::resolve_and_check("127.0.0.1", false).expect_err("loopback must be rejected");
    match err {
        SsrfBlock::Blocked { host, offenders } => {
            assert_eq!(host, "127.0.0.1");
            assert!(
                offenders
                    .iter()
                    .any(|(addr, cidr)| *addr == ip("127.0.0.1")
                        && cidr.to_string() == "127.0.0.0/8"),
                "{offenders:?}"
            );
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
    // An unresolvable host is a DISTINCT variant: boot warns and continues
    // (02-02 fail-closes at request time, D-13) — it must not be a Blocked.
    assert!(matches!(
        ssrf::resolve_and_check("bookie-test-nonexistent.invalid", false),
        Err(SsrfBlock::Unresolvable { .. })
    ));
}

#[test]
fn resolve_rejects_blocked_caldav_url() {
    // Behavior contract (plan 02-01 Task 1): resolve() on a config with
    // url = "https://127.0.0.1/dav/" returns Err naming caldav + the range.
    let fc = FileConfig {
        caldav: vec![CaldavSection {
            url: "https://127.0.0.1/dav/".into(),
            username: "alice".into(),
            password: SecretString::new("fixture-not-a-secret".into()),
            allow_private: false,
            exclude_calendars: vec![],
        }],
        ..FileConfig::default()
    };
    let err = resolve(fc).expect_err("blocked caldav URL must abort boot");
    let msg = err.to_string();
    assert!(msg.contains("caldav"), "{msg}");
    assert!(msg.contains("127.0.0.0/8"), "{msg}");
}

#[test]
fn resolve_allows_private_for_lan_calendar() {
    let fc = FileConfig {
        caldav: vec![CaldavSection {
            url: "https://192.168.1.10/dav/".into(),
            username: "alice".into(),
            password: SecretString::new("fixture-not-a-secret".into()),
            allow_private: true,
            exclude_calendars: vec![],
        }],
        ..FileConfig::default()
    };
    let rt = resolve(fc).expect("allow_private = true must resolve");
    assert!(rt.caldav[0].allow_private);
    assert!(rt.caldav[0].exclude_calendars.is_empty());
}

#[test]
fn url_host_extracts_host_and_rejects_non_http() {
    assert_eq!(
        ssrf::url_host("https://caldav.example.com/dav/"),
        Some("caldav.example.com")
    );
    assert_eq!(
        ssrf::url_host("http://192.168.1.10:8080/dav"),
        Some("192.168.1.10")
    );
    assert_eq!(
        ssrf::url_host("https://user:***@caldav.lan:8443"),
        Some("caldav.lan")
    );
    assert_eq!(
        ssrf::url_host("https://[fd00::1]:8443/dav"),
        Some("fd00::1")
    );
    assert_eq!(ssrf::url_host("ftp://caldav.example.com/"), None);
    assert_eq!(ssrf::url_host("caldav.example.com/dav"), None);
    assert_eq!(ssrf::url_host("https:///dav"), None);
}
