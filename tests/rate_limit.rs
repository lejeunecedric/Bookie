//! SEC-03 acceptance: per-IP fixed-window rate limiter on the public Router.
//! Burst → 429 + Retry-After + UI-SPEC Page 4 BEFORE the handler runs;
//! spoofed X-Forwarded-For cannot mint fresh buckets unless a trusted_proxy
//! CIDR is configured AND the socket peer falls inside it (TM-P1-02).

mod common;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use bookie::config::{RuntimeConfig, resolve};
use common::*;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tower::ServiceExt;

/// Test config with explicit limiter parameters (the shared test config is
/// permissive so the regression spine never trips; these tests lower it).
fn limiter_cfg(rpm: u32, window_secs: u64, trusted_proxy: Option<&str>) -> RuntimeConfig {
    let mut fc = test_file_config();
    fc.server.rate_limit_rpm = rpm;
    fc.server.rate_limit_window_secs = window_secs;
    fc.server.trusted_proxy = trusted_proxy.map(str::to_string);
    resolve(fc).expect("limiter test config resolves")
}

/// GET through the router as a specific socket peer, optionally carrying an
/// X-Forwarded-For header (the oneshot equivalent of a real socket).
async fn get_as(
    app: &axum::Router,
    uri: &str,
    socket: IpAddr,
    xff: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder().uri(uri);
    if let Some(x) = xff {
        builder = builder.header("x-forwarded-for", x);
    }
    let mut req = builder.body(Body::empty()).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(socket, 54321)));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

async fn post_book_as(
    app: &axum::Router,
    socket: IpAddr,
    form: &str,
) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/h/host/30min/book")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form.to_string()))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(socket, 54321)));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// 5/60 config: burst of 6 GETs → 5 pass, 6th is 429 with Retry-After >= 1
/// and the UI-SPEC Page 4 body ("Slow down a little" + meta refresh).
#[tokio::test]
async fn burst_of_six_gets_gets_429_with_retry_after() {
    let cfg = limiter_cfg(5, 60, None);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    for i in 1..=5 {
        let (status, _, _) = get_as(&app, "/h/host/30min", LOOPBACK, None).await;
        assert_eq!(status, StatusCode::OK, "request {i} must pass the limit");
    }
    let (status, headers, body) = get_as(&app, "/h/host/30min", LOOPBACK, None).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "6th must be 429");
    let retry: u64 = headers
        .get("retry-after")
        .expect("429 carries Retry-After")
        .to_str()
        .unwrap()
        .parse()
        .expect("Retry-After is integer seconds");
    assert!(retry >= 1, "Retry-After must be >= 1 second, got {retry}");
    assert!(
        body.contains("Slow down a little"),
        "429 renders UI-SPEC Page 4; body:\n{body}"
    );
    // The body now renders through Askama's auto-escaping ({{ body }} in
    // rate_limited.html), which escapes the copy's apostrophe — accept
    // the raw OR the escaped form (same convention as i18n_public.rs).
    assert!(
        body.contains("You've made too many requests from this address.")
            || body.contains("You&#39;ve made too many requests from this address."),
        "Page 4 body copy; body:\n{body}"
    );
    assert!(
        body.contains("http-equiv=\"refresh\""),
        "auto-refresh meta tag per UI-SPEC Page 4; body:\n{body}"
    );
}

/// SEC-03 covers the booking path: with rpm=1 the first POST books (303) and
/// the second is 429 BEFORE the handler — no second bookings row is written.
#[tokio::test]
async fn post_book_path_is_limited_before_handler() {
    let cfg = limiter_cfg(1, 60, None);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let form = "slot=2026-12-07T10%3A00%3A00&name=Alice&email=alice%40example.com&notes=";
    let (status, _, _) = post_book_as(&app, LOOPBACK, form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "first POST books");
    let (status, headers, body) = post_book_as(&app, LOOPBACK, form).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "second POST is 429");
    assert!(headers.contains_key("retry-after"));
    assert!(body.contains("Slow down a little"));

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1, "the limited POST must not touch the DB");
}

/// TM-P1-02 bypass proof: 10 requests each with a DIFFERENT spoofed
/// X-Forwarded-For and NO trusted_proxy configured — the socket IP governs,
/// so the limit still trips on the 6th. Bypass via header is impossible.
#[tokio::test]
async fn xff_spoof_without_trusted_proxy_still_trips() {
    let cfg = limiter_cfg(5, 60, None);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let mut statuses = Vec::new();
    for i in 1..=10u8 {
        let xff = format!("203.0.113.{i}");
        let (status, _, _) = get_as(&app, "/h/host/30min", LOOPBACK, Some(&xff)).await;
        statuses.push(status);
    }
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == StatusCode::TOO_MANY_REQUESTS)
            .count(),
        5,
        "requests 6..=10 must all be 429 — spoofed XFF must not mint buckets: {statuses:?}"
    );
    assert_eq!(statuses[4], StatusCode::OK, "5th passes");
    assert_eq!(statuses[5], StatusCode::TOO_MANY_REQUESTS, "6th trips");
}

/// Documented trusted-topology behavior: with trusted_proxy = the loopback
/// socket's CIDR, the leftmost XFF entry is honored — rotating XFF values
/// mint fresh buckets (that is what a real reverse proxy provides).
#[tokio::test]
async fn trusted_proxy_xff_rotation_mints_fresh_buckets() {
    let cfg = limiter_cfg(2, 60, Some("127.0.0.0/8"));
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    for i in 1..=10u8 {
        let xff = format!("198.51.100.{i}");
        let (status, _, _) = get_as(&app, "/h/host/30min", LOOPBACK, Some(&xff)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "each rotated XFF is its own bucket behind the trusted proxy (request {i})"
        );
    }
}

/// Defense in depth: trusted_proxy configured but the SOCKET peer is outside
/// the CIDR → XFF is ignored again (an attacker cannot claim to be the proxy).
#[tokio::test]
async fn xff_ignored_when_socket_outside_trusted_cidr() {
    let cfg = limiter_cfg(2, 60, Some("10.0.0.0/8"));
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let external: IpAddr = "192.0.2.50".parse().unwrap();
    for i in 1..=2u8 {
        let xff = format!("198.51.100.{i}");
        let (status, _, _) = get_as(&app, "/h/host/30min", external, Some(&xff)).await;
        assert_eq!(status, StatusCode::OK, "requests within limit pass ({i})");
    }
    let xff = "198.51.100.99";
    let (status, _, _) = get_as(&app, "/h/host/30min", external, Some(xff)).await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "socket outside the trusted CIDR → XFF ignored, socket bucket trips"
    );
}
