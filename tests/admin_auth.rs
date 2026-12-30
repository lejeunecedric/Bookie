//! 06-01 acceptance tests: admin authentication (AUTH-01/AUTH-02, D-51…D-54).
//!
//! Behavior-first TDD (D-63): every case here was observed RED before its
//! implementation existed and GREEN after (evidence in 06-01-SUMMARY.md).
//! Router-level flows drive the PRODUCTION router via
//! `tower::ServiceExt::oneshot` with real SQLite state inspection (D-65).

mod common;

use argon2::{Argon2, PasswordHasher};
use chrono::Duration;
use common::*;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use bookie::config::{RuntimeConfig, resolve};
use bookie::db::models::sha256_hex;
use bookie::db::{SessionStore, Store};
use bookie::http::AppState;
use bookie::http::admin::auth::verify_admin_password;
use bookie::secrets::SecretString;
use tower::ServiceExt;

pub const ADMIN_PASSWORD: &str = "correct horse battery staple";

/// Test config whose `[admin].username` + `password_hash` are a real
/// credential pair: the argon2id PHC of `password` (D-51: the config hash
/// is the only credential; the salt is OS-random per hash, exactly like
/// `bookie hash-password`) plus the shared `ADMIN_USERNAME` (username+password
/// lot: a blank username disables admin login, fail closed).
pub fn admin_cfg(password: &str) -> RuntimeConfig {
    let mut fc = test_file_config();
    let phc = Argon2::default()
        .hash_password(password.as_bytes())
        .expect("argon2id hash")
        .to_string();
    fc.admin.username = ADMIN_USERNAME.into();
    fc.admin.password_hash = SecretString::new(phc);
    resolve(fc).expect("admin test config resolves")
}

// ---------------------------------------------------------------------------
// Task 1 — credential verification + session persistence
// ---------------------------------------------------------------------------

#[test]
fn argon2_verify_accepts_correct_password_and_rejects_wrong() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let phc = cfg.admin.password_hash.expose();
    assert!(
        verify_admin_password(phc, ADMIN_PASSWORD),
        "correct password must verify against the config PHC"
    );
    assert!(
        !verify_admin_password(phc, "wrong password"),
        "wrong password must not verify"
    );
    // Fail-closed on malformed / unset config values: no panic, no oracle.
    assert!(!verify_admin_password("not-a-phc", ADMIN_PASSWORD));
    assert!(!verify_admin_password("", ADMIN_PASSWORD));
}

#[tokio::test]
async fn session_store_roundtrip_stores_hash_only() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();

    let issued = sessions.create(now).await.expect("create session");
    assert_eq!(issued.token.len(), 64, "32 random bytes rendered as hex");
    assert_eq!(issued.csrf_token.len(), 64, "per-session CSRF secret");

    // Lookup by SHA-256 hash works; the plaintext never touches the DB.
    let row = sessions
        .validate(&issued.token, now)
        .await
        .expect("validate")
        .expect("fresh session validates");
    assert_eq!(row.token_hash, sha256_hex(&issued.token));
    assert_eq!(row.csrf_hash, sha256_hex(&issued.csrf_token));
    assert_ne!(row.token_hash, issued.token, "plaintext token in DB");
    assert_ne!(row.csrf_hash, issued.csrf_token, "plaintext CSRF in DB");

    // Raw SQL inspection (D-65): only hashes are persisted.
    let (stored_hash, stored_csrf): (String, String) =
        sqlx::query_as("SELECT token_hash, csrf_hash FROM sessions")
            .fetch_one(store.pool())
            .await
            .expect("session row");
    assert_eq!(stored_hash, sha256_hex(&issued.token));
    assert_eq!(stored_csrf, sha256_hex(&issued.csrf_token));

    // Unknown token → None (fail closed).
    assert!(
        sessions
            .validate(&"0".repeat(64), now)
            .await
            .expect("validate")
            .is_none(),
        "unknown token must not validate"
    );
}

#[tokio::test]
async fn expired_session_is_rejected() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();
    let issued = sessions.create(now).await.expect("create session");

    // 8 h TTL (D-52): inside the window validates…
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(7))
            .await
            .expect("validate")
            .is_some(),
        "session inside the 8h window must validate"
    );
    // …at and past expiry it is rejected.
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(8))
            .await
            .expect("validate")
            .is_none(),
        "session at expiry must be rejected"
    );
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(9))
            .await
            .expect("validate")
            .is_none(),
        "session past expiry must be rejected"
    );
}

#[tokio::test]
async fn destroy_invalidates_server_side() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();
    let issued = sessions.create(now).await.expect("create session");

    assert!(
        sessions.destroy(&issued.token).await.expect("destroy"),
        "destroying a live session reports true"
    );
    assert!(
        sessions
            .validate(&issued.token, now)
            .await
            .expect("validate")
            .is_none(),
        "destroyed session must not validate (D-52 server-side invalidation)"
    );
    assert!(
        !sessions
            .destroy(&issued.token)
            .await
            .expect("destroy again"),
        "destroying a missing session reports false"
    );
}

// ---------------------------------------------------------------------------
// Task 2 — real router login/logout, hardened cookies, and CSRF
// ---------------------------------------------------------------------------

struct AdminResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

async fn admin_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    form: Option<&str>,
    cookie: Option<&str>,
) -> AdminResponse {
    let mut builder = Request::builder().method(method).uri(uri);
    if form.is_some() {
        builder = builder.header("content-type", "application/x-www-form-urlencoded");
    }
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    let body = form.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    AdminResponse {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// All `Set-Cookie` header values joined, lowercased checks happen at call
/// sites so each test asserts the exact scheme-dependent expectations.
fn all_set_cookies(headers: &HeaderMap) -> String {
    headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn session_cookie(headers: &HeaderMap) -> String {
    let values: Vec<String> = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter(|value| value.starts_with("bookie_admin=") || value.starts_with("bookie_csrf="))
        .map(|value| value.split(';').next().unwrap().to_string())
        .collect();
    assert_eq!(values.len(), 2, "session and CSRF cookies must be issued");
    let all_set_cookie = all_set_cookies(headers).to_ascii_lowercase();
    // `Secure` is scheme-dependent (see the dedicated test below): the
    // default test config serves plain HTTP, where browsers would drop a
    // Secure cookie and login would silently fail.
    for flag in ["httponly", "samesite=strict", "path=/"] {
        assert!(all_set_cookie.contains(flag), "missing {flag} in cookies");
    }
    values.join("; ")
}

/// The `Secure` cookie flag is only honored by browsers over HTTPS, but
/// Bookie ships plain-HTTP bindings by default — a hardcoded `Secure`
/// makes admin login silently impossible on http:// (cookie dropped, no
/// error shown). The flag must follow the configured public URL scheme.
#[tokio::test]
async fn login_cookie_secure_flag_follows_base_url_scheme() {
    // HTTP deployment (default base_url): Secure must be OMITTED.
    let http_cfg = admin_cfg(ADMIN_PASSWORD);
    assert!(http_cfg.server.base_url.starts_with("http://"));
    let http_app = router_for(memory_store_seeded(&http_cfg).await, http_cfg);
    let response = login(&http_app, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let cookies = all_set_cookies(&response.headers).to_ascii_lowercase();
    assert!(
        !cookies.contains("secure"),
        "Secure must be omitted on http:// deployments, got: {cookies}"
    );
    assert!(cookies.contains("httponly"));
    assert!(cookies.contains("samesite=strict"));

    // HTTPS deployment: Secure must be PRESENT.
    let mut fc = test_file_config();
    let phc = Argon2::default()
        .hash_password(ADMIN_PASSWORD.as_bytes())
        .expect("argon2id hash")
        .to_string();
    fc.admin.username = ADMIN_USERNAME.into();
    fc.admin.password_hash = SecretString::new(phc);
    fc.server.base_url = "https://book.example.com".into();
    let https_cfg = resolve(fc).expect("https test config resolves");
    let https_app = router_for(memory_store_seeded(&https_cfg).await, https_cfg);
    let response = login(&https_app, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let cookies = all_set_cookies(&response.headers).to_ascii_lowercase();
    assert!(
        cookies.contains("secure"),
        "Secure must be present on https:// deployments, got: {cookies}"
    );
}

async fn login_with(app: &axum::Router, username: &str, password: &str) -> AdminResponse {
    admin_request(
        app,
        "POST",
        "/admin/login",
        Some(&format!("username={username}&password={password}")),
        None,
    )
    .await
}

async fn login(app: &axum::Router, password: &str) -> AdminResponse {
    login_with(app, ADMIN_USERNAME, password).await
}

#[tokio::test]
async fn dashboard_links_to_existing_admin_sections() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let response = login(&app, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let cookie = session_cookie(&response.headers);

    let dashboard = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(dashboard.status, StatusCode::OK);
    for path in [
        "/admin/event_types",
        "/admin/availability",
        "/admin/calendars",
        "/admin/smtp",
        "/admin/templates",
        "/admin/branding",
        "/admin/bookings",
        "/admin/troubleshoot",
    ] {
        assert!(
            dashboard.body.contains(&format!("href=\"{path}\"")),
            "dashboard missing link to {path}"
        );
        let page = admin_request(&app, "GET", path, None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "cannot open {path}");
    }
}

#[tokio::test]
async fn login_sets_hardened_cookie_and_logout_revokes_session() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let page = admin_request(&app, "GET", "/admin/login", None, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("password"));

    let response = login(&app, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let cookie = session_cookie(&response.headers);
    let token = cookie
        .split(';')
        .map(str::trim)
        .find_map(|value| value.strip_prefix("bookie_admin="))
        .unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    let (stored,): (String,) = sqlx::query_as("SELECT token_hash FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(stored, sha256_hex(token));
    assert_ne!(stored, token);

    let dashboard = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(dashboard.status, StatusCode::OK);
    let csrf = dashboard
        .body
        .split("name=\"csrf\" value=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .expect("dashboard CSRF field");
    let (stored_csrf,): (String,) = sqlx::query_as("SELECT csrf_hash FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(stored_csrf, sha256_hex(csrf));

    let logout = admin_request(
        &app,
        "POST",
        "/admin/logout",
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(logout.status, StatusCode::SEE_OTHER);
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "logout must delete the server-side session");

    let after = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(after.status, StatusCode::SEE_OTHER);
    assert_eq!(after.headers.get("location").unwrap(), "/admin/login");
}

#[tokio::test]
async fn unauthenticated_pages_redirect_and_fragments_fail_closed() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let page = admin_request(&app, "GET", "/admin", None, None).await;
    assert_eq!(page.status, StatusCode::SEE_OTHER);
    assert_eq!(page.headers.get("location").unwrap(), "/admin/login");

    let fragment = admin_request(&app, "GET", "/admin?format=json", None, None).await;
    assert_eq!(fragment.status, StatusCode::SEE_OTHER);

    let forged = admin_request(
        &app,
        "GET",
        "/admin",
        None,
        Some("bookie_admin=attacker-chosen; bookie_csrf=attacker-chosen"),
    )
    .await;
    assert_eq!(
        forged.status,
        StatusCode::SEE_OTHER,
        "cookie fixation must fail"
    );

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "an arbitrary cookie must never create a session");
}

#[tokio::test]
async fn logout_requires_matching_csrf_and_rejects_cross_session_token() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let first = login(&app, ADMIN_PASSWORD).await;
    let first_cookie = session_cookie(&first.headers);
    let first_page = admin_request(&app, "GET", "/admin", None, Some(&first_cookie)).await;
    let first_csrf = first_page
        .body
        .split("name=\"csrf\" value=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap();

    let missing = admin_request(
        &app,
        "POST",
        "/admin/logout",
        Some("csrf=wrong"),
        Some(&first_cookie),
    )
    .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);

    let second = login(&app, ADMIN_PASSWORD).await;
    let second_cookie = session_cookie(&second.headers);
    let second_page = admin_request(&app, "GET", "/admin", None, Some(&second_cookie)).await;
    let second_csrf = second_page
        .body
        .split("name=\"csrf\" value=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .unwrap();
    assert_ne!(
        first_csrf, second_csrf,
        "each session needs an independent CSRF secret"
    );

    let cross = admin_request(
        &app,
        "POST",
        "/admin/logout",
        Some(&format!("csrf={first_csrf}")),
        Some(&second_cookie),
    )
    .await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 2, "rejected CSRF attempts must not destroy sessions");

    let valid = admin_request(
        &app,
        "POST",
        "/admin/logout",
        Some(&format!("csrf={second_csrf}")),
        Some(&second_cookie),
    )
    .await;
    assert_eq!(valid.status, StatusCode::SEE_OTHER);
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn login_failures_are_rate_limited_and_success_resets_bucket() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let state = AppState {
        store: std::sync::Arc::new(store.clone()),
        cfg: std::sync::Arc::new(cfg),
        calendar: std::sync::Arc::new(bookie::calendar::NoopProvider),
        clock: fixed_now,
        rate: std::sync::Arc::new(bookie::http::middleware::RateState::default()),
        login_rate: std::sync::Arc::new(bookie::http::middleware::RateState::default()),
        smtp_manager: smtp_manager_for(std::sync::Arc::new(FakeTransport::default())),
        smtp_admin: std::sync::Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: std::sync::Arc::new(bookie::calendar::writer::NoopWriter),
        drain_gate: std::sync::Arc::new(bookie::email::drain::DrainGate::new()),
    };
    let app = bookie::http::build_router(state);

    for _ in 0..5 {
        let response = login(&app, "wrong-password").await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        assert!(!response.body.contains(ADMIN_PASSWORD));
    }
    let limited = login(&app, "wrong-password").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers.contains_key("retry-after"));
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "limited attempts must not create sessions");

    // A fresh router has a fresh dedicated bucket; successful authentication
    // clears prior failures so the next five failures are allowed again.
    let reset_store = memory_store_seeded(&admin_cfg(ADMIN_PASSWORD)).await;
    let reset_app = router_for(reset_store.clone(), admin_cfg(ADMIN_PASSWORD));
    for _ in 0..4 {
        assert_eq!(
            login(&reset_app, "wrong-password").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login(&reset_app, ADMIN_PASSWORD).await.status,
        StatusCode::SEE_OTHER
    );
    for _ in 0..5 {
        assert_eq!(
            login(&reset_app, "wrong-password").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login(&reset_app, "wrong-password").await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

// ---------------------------------------------------------------------------
// Username+password lot — targeted credential matrix (all fail-closed)
// ---------------------------------------------------------------------------

async fn session_count(store: &Store) -> i64 {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
        .fetch_one(store.pool())
        .await
        .unwrap();
    count
}

/// Valid username + valid password authenticates and opens a session.
#[tokio::test]
async fn login_accepts_correct_username_and_password() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let response = login_with(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(response.headers.get("location").unwrap(), "/admin");
    let cookie = session_cookie(&response.headers);
    assert_eq!(
        session_count(&store).await,
        1,
        "valid credentials must create exactly one session"
    );
    let dashboard = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(dashboard.status, StatusCode::OK);
}

/// The correct password with a wrong username must not authenticate.
#[tokio::test]
async fn login_rejects_wrong_username() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let response = login_with(&app, "not-the-admin", ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(
        !all_set_cookies(&response.headers).contains("bookie_admin="),
        "wrong username must not issue a session cookie"
    );
    assert_eq!(
        session_count(&store).await,
        0,
        "wrong username must never create a session"
    );
}

/// The correct username with a wrong password must not authenticate.
#[tokio::test]
async fn login_rejects_wrong_password() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let response = login_with(&app, ADMIN_USERNAME, "wrong password").await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(
        !all_set_cookies(&response.headers).contains("bookie_admin="),
        "wrong password must not issue a session cookie"
    );
    assert_eq!(
        session_count(&store).await,
        0,
        "wrong password must never create a session"
    );
}

/// A login form without a username (field absent or blank) fails closed.
#[tokio::test]
async fn login_rejects_missing_username() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Field absent from the form body: extraction rejects before the
    // handler runs. The exact 4xx code is the framework's choice; the
    // pinned property is that no session is created.
    let missing = admin_request(
        &app,
        "POST",
        "/admin/login",
        Some(&format!("password={ADMIN_PASSWORD}")),
        None,
    )
    .await;
    assert!(
        missing.status.is_client_error(),
        "missing username field must be rejected, got {}",
        missing.status
    );
    assert!(!all_set_cookies(&missing.headers).contains("bookie_admin="));

    // Field present but blank: credential verification must fail.
    let blank = login_with(&app, "", ADMIN_PASSWORD).await;
    assert_eq!(blank.status, StatusCode::UNAUTHORIZED);
    assert!(!all_set_cookies(&blank.headers).contains("bookie_admin="));

    assert_eq!(
        session_count(&store).await,
        0,
        "missing/blank username must never create a session"
    );
}

/// Pre-username configs (password_hash set, username blank) fail closed:
/// admin login stays disabled until the operator adds a username.
#[tokio::test]
async fn legacy_password_only_config_fails_closed() {
    let mut fc = test_file_config();
    let phc = Argon2::default()
        .hash_password(ADMIN_PASSWORD.as_bytes())
        .expect("argon2id hash")
        .to_string();
    fc.admin.password_hash = SecretString::new(phc);
    // Deliberately NO username: the pre-lot config shape.
    let cfg = resolve(fc).expect("legacy config still resolves");
    assert!(
        cfg.admin.username.trim().is_empty(),
        "fixture must reproduce the legacy password-only shape"
    );
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Even the correct password with a plausible username is rejected.
    let response = login_with(&app, ADMIN_USERNAME, ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(
        !all_set_cookies(&response.headers).contains("bookie_admin="),
        "a config without username must not issue a session cookie"
    );
    assert_eq!(
        session_count(&store).await,
        0,
        "a config without username must keep admin login disabled"
    );
}
