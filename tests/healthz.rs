//! 07-01 / DEPLOY-03 acceptance tests: GET /healthz — the infrastructure
//! health endpoint. Unauthenticated (probes carry no credentials), outside
//! the SEC-03 rate limiter (load balancers must never be rate-limited), and
//! read-only (BEGIN IMMEDIATE / ROLLBACK proves DB writability without
//! mutating any row). Three checks are distinguished in the JSON payload:
//! process-up, DB-writable, calendar-reachable (D-69..D-72).

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookie::calendar::writer::NoopWriter;
use bookie::calendar::{CalendarProvider, NoopProvider};
use bookie::db::Store;
use bookie::email::drain::DrainGate;
use bookie::http::middleware::RateState;
use bookie::http::{AppState, build_router};
use common::*;
use tower::ServiceExt;

// ── helpers ────────────────────────────────────────────────────────────────

/// GET /healthz with no credentials — infrastructure probes are
/// unauthenticated by design (D-69).
async fn get_healthz(app: &Router) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// Build a router with an explicit calendar provider and config.
fn router_with(
    store: Arc<Store>,
    cfg: Arc<bookie::config::RuntimeConfig>,
    calendar: Arc<dyn CalendarProvider>,
) -> Router {
    let state = AppState {
        store,
        cfg,
        calendar,
        clock: fixed_now,
        rate: Arc::new(RateState::default()),
        login_rate: Arc::new(RateState::default()),
        smtp_manager: smtp_manager_for(Arc::new(FakeTransport::default())),
        smtp_admin: Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: Arc::new(NoopWriter),
        drain_gate: Arc::new(DrainGate::new()),
    };
    build_router(state)
}

/// Count booking rows directly (house style: SQL via the pool).
async fn booking_count(store: &Store) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .expect("count bookings");
    n
}

/// Book a slot through the REAL handler (tests/outbox_seeding.rs pattern).
async fn book_slot(app: &Router, slot: &str, name: &str) {
    let form = format!("name={name}&email={name}@example.com&slot={slot}");
    let (status, _, _location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "booking must succeed");
}

// ── RED tests ──────────────────────────────────────────────────────────────

/// D-69/D-70: healthy provider + writable DB → 200 with all three checks
/// reported as passing in the JSON payload.
#[tokio::test]
async fn healthz_returns_200_with_all_checks_passing() {
    let cfg = Arc::new(test_runtime_config());
    let store = Arc::new(memory_store_seeded(&cfg).await);
    // Config has no [[caldav]] → calendar is not_configured, which is OK.
    let app = router_with(store, cfg, Arc::new(NoopProvider));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(status, StatusCode::OK, "healthy instance must return 200");
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(json["checks"]["process"], "up");
    assert_eq!(json["checks"]["db"], "writable");
    assert_eq!(
        json["checks"]["calendar"], "not_configured",
        "calendar-less install reports not_configured"
    );
}

/// D-70/D-72: a configured calendar that is reachable → 200, calendar=reachable.
#[tokio::test]
async fn healthz_returns_200_when_calendar_reachable() {
    let mut fc = test_file_config();
    // Add a dummy [[caldav]] entry so the config is non-empty (the SSRF
    // guard passes for example.com which does not resolve to private ranges).
    fc.caldav.push(bookie::config::CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "test".into(),
        password: bookie::secrets::SecretString::new("test".into()),
        allow_private: false,
        exclude_calendars: Vec::new(),
    });
    let cfg = Arc::new(bookie::config::resolve(fc).expect("config resolves"));
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store, cfg, Arc::new(FakeProvider::healthy()));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(status, StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(json["checks"]["calendar"], "reachable");
    assert_eq!(json["checks"]["db"], "writable");
    assert_eq!(json["checks"]["process"], "up");
}

/// D-70/D-72: a configured calendar that is unreachable → 503,
/// calendar=unreachable. Fail-closed: the probe reports the truth.
#[tokio::test]
async fn healthz_returns_503_when_calendar_unreachable() {
    let mut fc = test_file_config();
    fc.caldav.push(bookie::config::CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "test".into(),
        password: bookie::secrets::SecretString::new("test".into()),
        allow_private: false,
        exclude_calendars: Vec::new(),
    });
    let cfg = Arc::new(bookie::config::resolve(fc).expect("config resolves"));
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store, cfg, Arc::new(FakeProvider::unreachable()));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "unreachable calendar must yield 503"
    );
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(json["checks"]["calendar"], "unreachable");
    // DB is still writable — only the calendar check failed.
    assert_eq!(json["checks"]["db"], "writable");
    assert_eq!(json["checks"]["process"], "up");
}

/// D-70/D-71: a closed DB pool → 503, db=unreachable. The writability probe
/// (BEGIN IMMEDIATE / ROLLBACK) fails against a closed pool.
#[tokio::test]
async fn healthz_returns_503_when_db_unwritable() {
    let cfg = Arc::new(test_runtime_config());
    let store = Arc::new(memory_store_seeded(&cfg).await);
    // Close the pool — every subsequent query fails.
    store.pool().close().await;
    let app = router_with(store, cfg, Arc::new(NoopProvider));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "unwritable DB must yield 503"
    );
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(json["checks"]["db"], "unreachable");
    assert_eq!(json["checks"]["process"], "up");
}

/// D-69: /healthz is unauthenticated — no session cookie, no CSRF token,
/// no Authorization header. It always responds.
#[tokio::test]
async fn healthz_is_unauthenticated() {
    let cfg = Arc::new(test_runtime_config());
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store, cfg, Arc::new(NoopProvider));

    // No cookies, no auth header — just a bare GET.
    let (status, _) = get_healthz(&app).await;
    assert!(
        status == StatusCode::OK || status == StatusCode::SERVICE_UNAVAILABLE,
        "healthz must respond without credentials, got {status}"
    );
    // It must NOT redirect to login or return 401.
    assert_ne!(status, StatusCode::UNAUTHORIZED);
    assert_ne!(status, StatusCode::SEE_OTHER);
    assert_ne!(status, StatusCode::FOUND);
}

/// D-69: /healthz sits OUTSIDE the SEC-03 rate limiter. Hammering it
/// well beyond the configured limit must never produce a 429.
#[tokio::test]
async fn healthz_is_not_rate_limited() {
    let mut fc = test_file_config();
    // Very low limit: 2 requests per 60 s window.
    fc.server.rate_limit_rpm = 2;
    fc.server.rate_limit_window_secs = 60;
    let cfg = Arc::new(bookie::config::resolve(fc).expect("config resolves"));
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store, cfg, Arc::new(NoopProvider));

    // Hammer /healthz 10 times — far beyond the limit of 2.
    for i in 0..10 {
        let (status, _) = get_healthz(&app).await;
        assert_ne!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "healthz request {} was rate-limited — probes must never be limited",
            i + 1
        );
    }

    // Sanity: the public booking page IS rate-limited at this level.
    let mut limited = false;
    for _ in 0..10 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/h/host/30min")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
    }
    assert!(
        limited,
        "sanity check: the public page must be rate-limited at rpm=2"
    );
}

/// D-71: /healthz is read-only — it must not mutate bookings. Book a slot,
/// call /healthz, assert the booking count is unchanged.
#[tokio::test]
async fn healthz_does_not_mutate_bookings() {
    let cfg = Arc::new(test_runtime_config());
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store.clone(), cfg, Arc::new(NoopProvider));

    // Book a real slot through the production handler.
    book_slot(&app, "2026-12-08T10:00:00", "alice").await;
    let before = booking_count(&store).await;
    assert_eq!(before, 1, "one booking must exist");

    // Hammer /healthz several times.
    for _ in 0..5 {
        let _ = get_healthz(&app).await;
    }

    let after = booking_count(&store).await;
    assert_eq!(
        after, before,
        "healthz must not mutate bookings: before={before} after={after}"
    );
}

/// D-69: the JSON payload shape is stable — exact field names are part of
/// the operational contract (monitoring systems parse these).
#[tokio::test]
async fn healthz_json_shape_is_stable() {
    let cfg = Arc::new(test_runtime_config());
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let app = router_with(store, cfg, Arc::new(NoopProvider));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(status, StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");

    // Top-level: "status" and "checks".
    assert!(
        json.get("status").is_some(),
        "top-level 'status' field required: {json}"
    );
    assert!(
        json.get("checks").is_some(),
        "top-level 'checks' field required: {json}"
    );

    // checks must have exactly: process, db, calendar.
    let checks = json["checks"].as_object().expect("checks is an object");
    assert!(
        checks.contains_key("process"),
        "checks.process required: {json}"
    );
    assert!(checks.contains_key("db"), "checks.db required: {json}");
    assert!(
        checks.contains_key("calendar"),
        "checks.calendar required: {json}"
    );

    // Status value is one of the known strings.
    let status_str = json["status"].as_str().expect("status is a string");
    assert!(
        ["ok", "degraded", "failing"].contains(&status_str),
        "status must be ok|degraded|failing, got {status_str:?}"
    );
}

/// D-72: a degraded calendar (Partial health) still returns 200 — the
/// instance is serving, just with reduced calendar coverage.
#[tokio::test]
async fn healthz_returns_200_when_calendar_degraded() {
    let mut fc = test_file_config();
    fc.caldav.push(bookie::config::CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "test".into(),
        password: bookie::secrets::SecretString::new("test".into()),
        allow_private: false,
        exclude_calendars: Vec::new(),
    });
    let cfg = Arc::new(bookie::config::resolve(fc).expect("config resolves"));
    let store = Arc::new(memory_store_seeded(&cfg).await);

    // FakeProvider with Partial health.
    let provider = FakeProvider {
        read: bookie::calendar::BusyRead {
            intervals: Vec::new(),
            health: bookie::calendar::CalendarHealth::Partial { failed: 1 },
        },
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let app = router_with(store, cfg, Arc::new(provider));

    let (status, body) = get_healthz(&app).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "degraded calendar still serves — 200 expected"
    );
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    assert_eq!(json["checks"]["calendar"], "degraded");
}
