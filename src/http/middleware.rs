//! Per-IP fixed-window rate limiter (SEC-03, TM-P1-02).
//!
//! Port of MoriNet's `api_rate_check` (`src/api.rs:212-235`) with the
//! sanctioned port notes (01-PATTERNS): the std Mutex is acquired and
//! released synchronously inside the sync `rate_check` fn — **never held
//! across an await**; `now` is injected so unit tests control the clock.
//!
//! Bookie divergences from the analog (per 01-SKELETON decision block):
//! - key = lowercase sha256 **hex of the socket IP** — the raw IP never sits
//!   in the map and never rides a log line (TM-P1-05 logging discipline);
//! - `X-Forwarded-For` is consulted **only** when `[server] trusted_proxy`
//!   (CIDR, validated at resolve) is configured AND the socket peer falls
//!   inside it — a spoofed XFF from an untrusted source cannot mint fresh
//!   buckets (PITFALLS security table);
//! - 429 renders the UI-SPEC Page 4 HTML page (browser route, not
//!   problem+json) with `Retry-After` + matching meta-refresh seconds.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use askama::Template;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header::RETRY_AFTER;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::Digest as _;

use crate::config::ServerConfig;

use super::AppState;
use super::templates::{HtmlTemplate, accent_css};

/// Fixed-window counter map: sha256-hex(IP) → (count, window_start_epoch_s).
/// Lives in `AppState` so every clone of the router shares one map.
#[derive(Default)]
pub struct RateState {
    pub map: Mutex<HashMap<String, (u32, u64)>>,
}

/// MoriNet `api_rate_check` port (fixed window + retain prune), with the
/// limit/window parameters injected. Returns `Err(retry_after_secs)` when
/// the key is over the limit. The Mutex is locked and dropped entirely
/// inside this synchronous fn — no `.await` exists between lock and unlock.
pub fn rate_check(
    map: &Mutex<HashMap<String, (u32, u64)>>,
    key: &str,
    now: u64,
    limit: u32,
    window: u64,
) -> Result<(), u64> {
    let mut map = map.lock().expect("rate map mutex poisoned");
    // prune: drop windows older than `now - window` (MoriNet retain idiom)
    map.retain(|_, (_, start)| *start + window >= now);
    let (count, start) = map.entry(key.to_string()).or_insert((0, now));
    if now.saturating_sub(*start) >= window {
        *count = 1;
        *start = now;
    } else {
        *count += 1;
    }
    if *count > limit {
        Err(window.saturating_sub(now.saturating_sub(*start)).max(1))
    } else {
        Ok(())
    }
}

/// Lowercase sha256 hex of the IP's canonical string form (64 chars).
/// Raw IPs never appear in map keys or logs (TM-P1-05).
pub fn hash_ip(ip: &IpAddr) -> String {
    hex::encode(sha2::Sha256::digest(ip.to_string().as_bytes()))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Client identity for the limiter key.
///
/// Default: the SOCKET IP (`ConnectInfo<SocketAddr>`, installed by
/// `axum::serve` via `into_make_service_with_connect_info`; absent in
/// oneshot tests → the unspecified address, i.e. one shared bucket).
/// `X-Forwarded-For`'s leftmost entry is honored ONLY when `trusted_proxy`
/// is configured AND the socket peer falls inside that CIDR (TM-P1-02,
/// PITFALLS: never trust XFF from untrusted sources).
pub fn client_ip(req: &Request, cfg: &ServerConfig) -> IpAddr {
    let socket = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if let Some(net) = cfg.trusted_proxy
        && net.contains(&socket)
        && let Some(first) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
    {
        return first;
    }
    socket
}

/// UI-SPEC Page 4 — 429 rate-limited (Copy table: "Slow down a little").
#[derive(Template)]
#[template(path = "rate_limited.html")]
pub struct RateLimitedView {
    pub retry_after: u64,
    pub accent_css: String,
}

/// Layer fn (applied in `build_router` as the OUTERMOST layer of the public
/// Router, so the check runs before every handler and before any DB write).
pub async fn rate_limit(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let key = hash_ip(&client_ip(&req, &state.cfg.server));

    // Mutex acquired + released synchronously inside rate_check — never
    // held across the `next.run(req).await` below.
    let limited = rate_check(
        &state.rate.map,
        &key,
        unix_now(),
        state.cfg.server.rate_limit_rpm,
        state.cfg.server.rate_limit_window_secs,
    )
    .err();

    if let Some(retry_after) = limited {
        // method/path/status/hex-key only — never raw IP, never bodies.
        tracing::info!(method = %method, path = %path, status = 429, key = %key, "rate limited");
        let view = RateLimitedView {
            retry_after,
            accent_css: accent_css(&state.cfg.server.accent_color),
        };
        let mut resp = (StatusCode::TOO_MANY_REQUESTS, HtmlTemplate(view)).into_response();
        if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, v);
        }
        return resp;
    }
    next.run(req).await
}

// ---------------------------------------------------------------------------
// Unit tests (MoriNet api_rate_check test shape, injected `now`)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FileConfig, resolve};

    fn cfg_with_trusted(trusted: Option<&str>) -> ServerConfig {
        let mut fc = FileConfig::default();
        fc.server.trusted_proxy = trusted.map(str::to_string);
        resolve(fc).expect("config resolves").server
    }

    fn req_with(socket: Option<IpAddr>, xff: Option<&str>) -> Request {
        let mut builder = Request::builder().uri("/h/host/30min");
        if let Some(x) = xff {
            builder = builder.header("x-forwarded-for", x);
        }
        let mut req = builder.body(axum::body::Body::empty()).unwrap();
        if let Some(ip) = socket {
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::new(ip, 54321)));
        }
        req
    }

    #[test]
    fn window_allows_limit_then_rejects_next() {
        // decision-block defaults: 30 allowed, 31st rejected (injected now).
        let map = Mutex::new(HashMap::new());
        let now = 1_000_000;
        for i in 1..=30 {
            rate_check(&map, "k", now, 30, 60).unwrap_or_else(|_| panic!("request {i} must pass"));
        }
        let err = rate_check(&map, "k", now, 30, 60).expect_err("31st must be rejected");
        assert!(err >= 1, "retry-after must be >= 1, got {err}");
    }

    #[test]
    fn window_rolls_after_window_elapses() {
        let map = Mutex::new(HashMap::new());
        let now = 1_000_000;
        for _ in 0..30 {
            rate_check(&map, "k", now, 30, 60).unwrap();
        }
        assert!(rate_check(&map, "k", now, 30, 60).is_err());
        // one second before the window closes: still limited
        assert!(rate_check(&map, "k", now + 59, 30, 60).is_err());
        // window rolled: fresh budget
        rate_check(&map, "k", now + 60, 30, 60).expect("window rolled over");
    }

    #[test]
    fn prune_drops_stale_entries() {
        let map = Mutex::new(HashMap::new());
        rate_check(&map, "stale", 100, 30, 60).unwrap();
        rate_check(&map, "fresh", 10_000, 30, 60).unwrap();
        // the retain prune runs on every check: "stale" (start 100, window
        // 60) must be gone by now = 10_000
        let m = map.lock().unwrap();
        assert!(!m.contains_key("stale"), "stale window must be pruned");
        assert!(m.contains_key("fresh"));
    }

    #[test]
    fn key_is_lowercase_sha256_hex() {
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let key = hash_ip(&ip);
        assert_eq!(key.len(), 64, "sha256 hex is 64 chars");
        assert!(
            key.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "must be lowercase hex: {key}"
        );
        assert_ne!(key, ip.to_string(), "raw IP must not be the key");
        // deterministic
        assert_eq!(key, hash_ip(&ip));
    }

    #[test]
    fn xff_ignored_when_trusted_proxy_unset() {
        let cfg = cfg_with_trusted(None);
        let req = req_with(Some("203.0.113.1".parse().unwrap()), Some("198.51.100.9"));
        assert_eq!(
            client_ip(&req, &cfg),
            "203.0.113.1".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn xff_honored_when_socket_inside_trusted_cidr() {
        let cfg = cfg_with_trusted(Some("127.0.0.0/8"));
        let req = req_with(
            Some("127.0.0.1".parse().unwrap()),
            Some("198.51.100.9, 10.0.0.1"),
        );
        assert_eq!(
            client_ip(&req, &cfg),
            "198.51.100.9".parse::<IpAddr>().unwrap(),
            "leftmost XFF entry wins behind a trusted proxy"
        );
    }

    #[test]
    fn xff_ignored_when_socket_outside_trusted_cidr() {
        let cfg = cfg_with_trusted(Some("10.0.0.0/8"));
        let req = req_with(Some("192.0.2.50".parse().unwrap()), Some("198.51.100.9"));
        assert_eq!(
            client_ip(&req, &cfg),
            "192.0.2.50".parse::<IpAddr>().unwrap(),
            "untrusted socket → socket IP governs"
        );
    }
}
