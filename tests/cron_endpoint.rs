//! 04-06 acceptance tests: POST /api/cron/run (D-25 / PD-40) — the
//! operator drain trigger. Auth is the centerpiece: unset secret → 503
//! disabled (never 404 ambiguity, never a silent 200), wrong/missing
//! bearer → bare 401 (no detail, no timing oracle), correct → one bounded
//! pass with the drained count, concurrent → already_running. The secret
//! and the header value are NEVER echoed in any response body.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookie::calendar::NoopProvider;
use bookie::calendar::writer::NoopWriter;
use bookie::db::Store;
use bookie::db::outbox::OutboxRow;
use bookie::email::drain::{DRAIN_LIMIT, DrainGate};
use bookie::http::middleware::RateState;
use bookie::http::{AppState, build_router};
use bookie::secrets::SecretString;
use common::*;
use tower::ServiceExt;

const CRON_SECRET: &str = "test-cron-secret";

/// POST /api/cron/run with an optional Authorization header.
async fn post_cron(app: &Router, authorization: Option<&str>) -> (StatusCode, String) {
    let mut builder = Request::builder().method("POST").uri("/api/cron/run");
    if let Some(auth) = authorization {
        builder = builder.header("authorization", auth);
    }
    let resp = builder.body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(resp).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// Book a slot through the REAL handler (tests/outbox_seeding.rs pattern).
async fn book_slot(app: &Router, slot: &str, name: &str) -> i64 {
    let form = format!("name={name}&email={name}@example.com&slot={slot}");
    let (status, _, location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "booking must succeed");
    let location = location.expect("Location header on success");
    let path = location.split('?').next().unwrap();
    path.rsplit('/')
        .next()
        .unwrap()
        .parse()
        .expect("booking id in Location")
}

/// The confirmation row for a booking (house style: SQL via the pool).
async fn confirmation_row(store: &Store, booking_id: i64) -> OutboxRow {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE booking_id = ? AND kind = 'confirmation'",
    )
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .expect("confirmation row exists")
}

/// Everything a cron test needs: the production router with an injected
/// fake transport, a configurable CRON secret, and the shared gate.
struct CronFixture {
    app: Router,
    mail: Arc<FakeTransport>,
    store: Arc<Store>,
    cfg: Arc<bookie::config::RuntimeConfig>,
    gate: Arc<DrainGate>,
}

async fn fixture(secret: Option<&str>) -> CronFixture {
    let mut cfg = test_runtime_config();
    if let Some(s) = secret {
        // Struct mutation, never env — no ENV_LOCK contention.
        let cron_secret = SecretString::new(s.to_string());
        cfg.cron.secret = cron_secret;
    }
    let cfg = Arc::new(cfg);
    let store = Arc::new(memory_store_seeded(&cfg).await);
    let mail = fake_transport();
    let gate = Arc::new(DrainGate::new());
    let state = AppState {
        store: store.clone(),
        cfg: cfg.clone(),
        calendar: Arc::new(NoopProvider),
        clock: fixed_now,
        rate: Arc::new(RateState::default()),
        login_rate: Arc::new(RateState::default()),
        smtp_manager: smtp_manager_for(mail.clone()),
        smtp_admin: Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: Arc::new(NoopWriter),
        drain_gate: gate.clone(),
    };
    let app = build_router(state);
    CronFixture {
        app,
        mail,
        store,
        cfg,
        gate,
    }
}

/// PD-40: an install without a configured secret says so plainly — 503
/// with a disabled-status body, checked BEFORE auth (even a bearer
/// header changes nothing). Never a 404 ambiguity, never a silent 200.
#[tokio::test]
async fn unset_secret_returns_503() {
    let fx = fixture(None).await;
    let (status, body) = post_cron(&fx.app, Some(&format!("Bearer {CRON_SECRET}"))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("disabled"), "body: {body}");
    // And with no header at all — same honest verdict.
    let (status, body) = post_cron(&fx.app, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("disabled"), "body: {body}");
}

/// PD-40: a wrong bearer gets a bare 401 — empty body, no detail that
/// could confirm or deny anything about the configured secret.
#[tokio::test]
async fn wrong_secret_returns_401_bare() {
    let fx = fixture(Some(CRON_SECRET)).await;
    let (status, body) = post_cron(&fx.app, Some("Bearer wrong-secret")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.is_empty(), "401 must carry no detail: {body}");
    assert_eq!(fx.mail.count(), 0, "no drain ran");
}

/// A missing Authorization header is the same bare 401.
#[tokio::test]
async fn missing_header_returns_401() {
    let fx = fixture(Some(CRON_SECRET)).await;
    let (status, body) = post_cron(&fx.app, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.is_empty(), "401 must carry no detail: {body}");
    assert_eq!(fx.mail.count(), 0, "no drain ran");
}

/// The happy path: correct bearer → 200 with the drained count, and the
/// booked confirmation actually arrives at the INJECTED fake transport —
/// the endpoint drives the real drain, never live SMTP.
#[tokio::test]
async fn correct_bearer_runs_drain() {
    let fx = fixture(Some(CRON_SECRET)).await;
    // Slot 2026-12-07T10:00 Paris: the confirmation seeds due at the
    // fixed clock instant the endpoint drains with.
    let booking_id = book_slot(&fx.app, "2026-12-07T10:00:00", "Carol").await;
    assert_eq!(fx.mail.count(), 0, "booking never sends inline (PD-39)");

    let (status, body) = post_cron(&fx.app, Some(&format!("Bearer {CRON_SECRET}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"ok\""), "body: {body}");
    assert!(body.contains("drained"), "body: {body}");

    assert_eq!(fx.mail.count(), 1, "the confirmation was delivered");
    let row = confirmation_row(&fx.store, booking_id).await;
    assert_eq!(row.status, "done");
    assert!(row.sent_at.is_some());

    // A second call with nothing due: still 200 ok, drained 0.
    let (status, body) = post_cron(&fx.app, Some(&format!("Bearer {CRON_SECRET}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"ok\""), "body: {body}");
    assert_eq!(fx.mail.count(), 1, "nothing new to send");
}

/// TM-P4 security: no response — 503, 401 (missing or wrong), or 200 —
/// ever echoes the configured secret or the presented header value.
#[tokio::test]
async fn responses_never_echo_secret() {
    let fx = fixture(Some(CRON_SECRET)).await;
    let mut bodies = Vec::new();
    let (_, b) = post_cron(&fx.app, None).await;
    bodies.push(b);
    let (_, b) = post_cron(&fx.app, Some("Bearer nope")).await;
    bodies.push(b);
    let (_, b) = post_cron(&fx.app, Some(&format!("Bearer {CRON_SECRET}"))).await;
    bodies.push(b);
    let fx_empty = fixture(None).await;
    let (_, b) = post_cron(&fx_empty.app, Some("Bearer anything")).await;
    bodies.push(b);
    for body in &bodies {
        assert!(
            !body.contains(CRON_SECRET),
            "secret echoed in a response body: {body}"
        );
    }
}

/// D-25 single-flight at the endpoint: while a pass is mid-send (holding
/// the shared gate), POST /api/cron/run answers 200 already_running
/// instead of stacking a second pass; the in-flight pass completes.
#[tokio::test]
async fn already_running_under_contention() {
    let fx = fixture(Some(CRON_SECRET)).await;
    book_slot(&fx.app, "2026-12-07T10:00:00", "Eve").await;

    // Hold the gate open with a pass blocked inside send().
    let (gated, mut handle) = gated_transport();
    let gate = fx.gate.clone();
    let pool = fx.store.pool().clone();
    let cfg = fx.cfg.clone();
    let now = fixed_now();
    let task = tokio::spawn(async move {
        gate.try_drain(
            &pool,
            &verified_snapshot(gated.clone()),
            &NoopWriter,
            &cfg,
            now,
            DRAIN_LIMIT,
        )
        .await
    });
    handle.entered_rx.recv().await.expect("send started");

    let (status, body) = post_cron(&fx.app, Some(&format!("Bearer {CRON_SECRET}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("already_running"), "body: {body}");
    assert_eq!(fx.mail.count(), 0, "the endpoint ran no second pass");

    // Release the in-flight pass; it resolves the row exactly once.
    handle
        .release_tx
        .take()
        .expect("release tx")
        .send(())
        .expect("release");
    let report = task.await.expect("join").expect("pass").expect("report");
    assert_eq!(report.sent, 1);
}
