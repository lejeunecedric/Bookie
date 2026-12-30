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

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use askama::Template;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE, COOKIE, RETRY_AFTER, SET_COOKIE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::Digest as _;

use crate::config::ServerConfig;
use crate::i18n::copy::fill;
use crate::i18n::{LOCALE_COOKIE, Locale, PublicCopy};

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

pub(crate) fn unix_now() -> u64 {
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
    /// Localized copy table — the visitor locale resolved by the
    /// outermost `locale` middleware (inserted into request extensions
    /// before this inner limiter runs).
    pub t: &'static PublicCopy,
    /// `slow_down_body` filled with the retry-after seconds.
    pub body: String,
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
        // The `locale` middleware is the OUTERMOST layer, so it has already
        // resolved the visitor's locale and inserted it into the request
        // extensions — the 429 page renders in the visitor's language too.
        let locale = req
            .extensions()
            .get::<Locale>()
            .copied()
            .unwrap_or_default();
        let copy = locale.public_copy();
        let secs = retry_after.to_string();
        let view = RateLimitedView {
            retry_after,
            accent_css: accent_css(&state.cfg.server.accent_color),
            t: copy,
            body: fill(copy.slow_down_body, &[("n", secs.as_str())]),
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
// i18n lot: visitor locale resolution (integrates src/i18n.rs into HTTP)
// ---------------------------------------------------------------------------

/// Hard cap for buffering an HTML response during the `lang` rewrite —
/// Bookie pages are small; anything near this is pathological.
const HTML_BUFFER_LIMIT: usize = 16 * 1024 * 1024;

/// Raw `lang` query-pair value, NO URL decoding — strict exact codes only,
/// mirroring `Locale::parse` (`%66r` is rejected, never decoded to `fr`).
/// The first `lang` pair wins, like the first `bookie_lang` cookie.
fn lang_query_value(query: &str) -> Option<&str> {
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == "lang").then_some(value)
    })
}

/// Bounded persistence cookie for an explicit choice: one-year Max-Age
/// (same lifetime as the D-04 `bookie_tz` cookie — never a session
/// cookie), Path=/ so public and admin pages share it, SameSite=Lax.
/// Deliberately NOT HttpOnly: the inline selector script marks the active
/// choice from the cookie — the same precedent as `bookie_tz`.
fn locale_cookie_value(locale: Locale) -> String {
    format!(
        "{LOCALE_COOKIE}={}; Max-Age=31536000; Path=/; SameSite=Lax",
        locale.code()
    )
}

/// Swap the base templates' hardcoded `<html lang="en"` marker for the
/// visitor's exact code. First occurrence only; responses without the
/// marker (htmx fragments, partials) pass through untouched, and English —
/// the templates' default — is a byte-identical no-op.
fn rewrite_html_lang<'a>(html: &'a str, locale: Locale) -> Cow<'a, str> {
    const MARKER: &str = "<html lang=\"en\"";
    if locale == Locale::En {
        return Cow::Borrowed(html);
    }
    match html.find(MARKER) {
        Some(at) => {
            let mut out = String::with_capacity(html.len());
            out.push_str(&html[..at]);
            out.push_str("<html lang=\"");
            out.push_str(locale.code());
            out.push('"');
            out.push_str(&html[at + MARKER.len()..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(html),
    }
}

/// Preserve request query pairs in the static language selector's fallback
/// links, including tokenized self-service links when JavaScript is disabled.
/// Only the exact selector anchors are changed; the query is HTML-escaped as
/// an attribute and never logged. Existing lang pairs are replaced.
fn rewrite_language_links(html: &str, query: &str) -> String {
    let prefix = query
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("lang"))
        .collect::<Vec<_>>()
        .join("&");
    if prefix.is_empty() {
        return html.to_string();
    }
    let escaped = prefix
        .replace('&', "&amp;")
        .replace('<', "&#60;")
        .replace('>', "&#62;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;");
    let mut result = html.to_string();
    for code in ["fr", "en", "de", "es"] {
        let marker = format!("href=\"?lang={code}\" data-bookie-lang=\"{code}\"");
        let replacement =
            format!("href=\"?{escaped}&amp;lang={code}\" data-bookie-lang=\"{code}\"");
        result = result.replace(&marker, &replacement);
    }
    result
}

fn is_html_response(resp: &Response) -> bool {
    resp.headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"))
}

/// Outermost layer in `build_router` (applied after the rate limiter, so it
/// runs FIRST): resolve the visitor's locale before anything else — even
/// the 429 page carries the right `lang`. Resolution: a valid
/// `?lang=<code>` on GET/HEAD wins and is persisted as the bounded
/// `bookie_lang` cookie; otherwise the cookie decides; absent or invalid
/// everything falls back to English (src/i18n.rs strict parsing — forbidden
/// codes are ignored, never persisted). The resolved locale is inserted
/// into the request extensions so every downstream handler (public pages,
/// htmx fragments, the inner rate limiter's 429 page) renders the same
/// choice via `Extension<Locale>` — this middleware is the SINGLE
/// resolution point. The `lang` attribute is rewritten on the way out for
/// non-English visitors; the English default never touches the body, so
/// every existing render stays byte-identical.
pub async fn locale(mut req: Request, next: Next) -> Response {
    let cookie_header = req
        .headers()
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect::<Vec<_>>()
        .join("; ");
    let mut locale = Locale::from_cookie(if cookie_header.is_empty() {
        None
    } else {
        Some(cookie_header.as_str())
    });
    let mut persist = false;
    if matches!(req.method(), &Method::GET | &Method::HEAD)
        && let Some(query) = req.uri().query()
        && let Some(raw) = lang_query_value(query)
        && let Some(chosen) = Locale::parse(raw)
    {
        locale = chosen;
        persist = true;
    }
    // Single resolution point: propagate the resolved locale to every
    // downstream handler via request extensions (extracted as
    // `Extension<Locale>`); the inner rate limiter reads it for the 429
    // page. `Locale` is `Copy + Send + Sync + 'static`.
    // Retain the query for server-rendered language links without JavaScript.
    let original_query = req.uri().query().unwrap_or_default().to_owned();
    req.extensions_mut().insert(locale);
    let mut resp = next.run(req).await;
    if persist && let Ok(value) = HeaderValue::from_str(&locale_cookie_value(locale)) {
        resp.headers_mut().append(SET_COOKIE, value);
    }
    if (locale != Locale::En || !original_query.is_empty()) && is_html_response(&resp) {
        let (mut parts, body) = resp.into_parts();
        match axum::body::to_bytes(body, HTML_BUFFER_LIMIT).await {
            Ok(bytes) => {
                let html = String::from_utf8_lossy(&bytes);
                let with_language = rewrite_html_lang(html.as_ref(), locale);
                let rewritten = rewrite_language_links(&with_language, &original_query);
                // The body length changed — drop any stale Content-Length.
                parts.headers.remove(CONTENT_LENGTH);
                resp = Response::from_parts(parts, Body::from(rewritten));
            }
            Err(e) => {
                tracing::error!(error = %e, "locale: HTML buffer failed");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    crate::http::public::SERVER_ERROR_COPY,
                )
                    .into_response();
            }
        }
    }
    resp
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

// ---------------------------------------------------------------------------
// i18n lot unit tests (choice extraction, bounded cookie, lang rewrite)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod locale_tests {
    use super::*;

    #[test]
    fn lang_query_value_extracts_raw_codes_first_pair_wins() {
        assert_eq!(lang_query_value("lang=fr"), Some("fr"));
        assert_eq!(lang_query_value("day=2026-12-08&lang=de"), Some("de"));
        assert_eq!(lang_query_value("lang=es&lang=fr"), Some("es"));
        assert_eq!(lang_query_value("day=2026-12-08"), None);
        assert_eq!(lang_query_value(""), None);
        assert_eq!(lang_query_value("lang"), None);
    }

    #[test]
    fn forbidden_query_codes_are_never_accepted() {
        for raw in [
            "FR",
            "En",
            "DE",
            "fr-FR",
            "en-US",
            "de_DE",
            "english",
            "français",
            "",
            " fr",
            "fr ",
            "%66r",
            "fr%20",
        ] {
            let query = format!("lang={raw}");
            let value = lang_query_value(&query).unwrap_or("");
            assert_eq!(Locale::parse(value), None, "lang={raw:?} must be rejected");
        }
        // A differently-named pair is not a lang choice at all.
        assert_eq!(lang_query_value("xlang=fr"), None);
    }

    #[test]
    fn locale_cookie_is_bounded_and_scoped() {
        assert_eq!(
            locale_cookie_value(Locale::Fr),
            "bookie_lang=fr; Max-Age=31536000; Path=/; SameSite=Lax"
        );
        for locale in Locale::ALL {
            let value = locale_cookie_value(locale);
            assert!(
                value.starts_with(&format!("bookie_lang={};", locale.code())),
                "{value}"
            );
            assert!(value.contains("Max-Age=31536000"), "bounded: {value}");
            assert!(value.contains("Path=/"), "{value}");
            assert!(value.contains("SameSite=Lax"), "{value}");
        }
    }

    #[test]
    fn language_links_keep_query_and_escape_attribute_values() {
        let html =
            "<a href=\"?lang=fr\" data-bookie-lang=\"fr\">FR</a><a href=\"?lang=fr\">other</a>";
        let out = rewrite_language_links(html, "s=token&x=1&x=2&lang=en&evil=\"<tag>");
        assert!(out.contains("href=\"?s=token&amp;x=1&amp;x=2&amp;evil=&#34;&#60;tag&#62;&amp;lang=fr\" data-bookie-lang=\"fr\""));
        assert!(out.contains("<a href=\"?lang=fr\">other</a>"));
        assert!(!out.contains("lang=en"));
    }

    #[test]
    fn rewrite_swaps_the_exact_lang_marker_only() {
        let page = "<!DOCTYPE html>\n<html lang=\"en\">\n<body></body></html>";
        assert_eq!(
            rewrite_html_lang(page, Locale::De).as_ref(),
            "<!DOCTYPE html>\n<html lang=\"de\">\n<body></body></html>"
        );
        // English — the templates' hardcoded default — is a no-op.
        assert_eq!(rewrite_html_lang(page, Locale::En).as_ref(), page);
        // Fragments carry no marker: untouched.
        let fragment = "<div id=\"slots-panel\">Morning</div>";
        assert_eq!(rewrite_html_lang(fragment, Locale::Fr).as_ref(), fragment);
        // First occurrence only.
        let twice = "<html lang=\"en\"><html lang=\"en\">";
        assert_eq!(
            rewrite_html_lang(twice, Locale::Es).as_ref(),
            "<html lang=\"es\"><html lang=\"en\">"
        );
    }
}
