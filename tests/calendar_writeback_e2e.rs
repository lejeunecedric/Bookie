//! 05-08 acceptance tests: phase e2e close-out — the calendar write-back
//! saga proven at the WIRE level against a wiremock CalDAV server through
//! the REAL production entry points (HTTP form booking → seeded outbox →
//! DrainGate::try_drain → saga → CaldavWriter → wiremock), plus
//! detection-only reconciliation and the security sweep.
//!
//! Requirements: CAL-04, CAL-05, CAL-06 (ROADMAP criteria 1-4).
//!
//! Wiremock fixtures only — never real servers, never real credentials.
//! Loopback fixtures use allow_private = 1 on the seeded connection (the
//! SSRF guard rejects 127.0.0.1 otherwise — 02-02 environment note).
//!
//! Fixed clock: 2026-12-07T08:00:00Z (the shared harness clock); every
//! drain/reconcile pass is driven with a controlled `now` — no sleeping,
//! no real timers.
//!
//! The drain is driven through `DrainGate::try_drain` with the REAL
//! `CaldavWriter` (the tests/drain.rs precedent); the booking/
//! reschedule/cancel flows go through the production router. Wire
//! assertions are on RECORDED REQUESTS (method + headers + body), not on
//! internal state alone.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use bookie::calendar::reconcile::reconcile_once;
use bookie::calendar::writer::CaldavWriter;
use bookie::config::{RuntimeConfig, resolve};
use bookie::db::models;
use bookie::db::models::DATETIME_FMT;
use bookie::db::outbox::{self, OutboxRow};
use bookie::email::drain::{DRAIN_LIMIT, DrainGate, DrainedReport};
use chrono::{DateTime, Duration, Utc};
use common::*;
use sqlx::sqlite::SqlitePool;
use wiremock::matchers;
use wiremock::{Mock, MockServer, ResponseTemplate};

// ── fixture constants ─────────────────────────────────────────────────────

const FIXTURE_USER: &str = "fixture-user";
const FIXTURE_PASSWORD: &str = "fixture-secret-e2e";
/// base64("fixture-user:fixture-secret-e2e") — the exact Basic value
/// reqwest emits for the fixture credentials (computed offline, pinned).
const EXPECTED_AUTH: &str = "Basic Zml4dHVyZS11c2VyOmZpeHR1cmUtc2VjcmV0LWUyZQ==";
/// The saga's organizer comes from the drain snapshot sender (D-30).
const ORGANIZER: &str = "host@example.test";

/// DATETIME_FMT string for a fixed instant (the store layer's format).
fn fmt(now: DateTime<Utc>) -> String {
    now.format(DATETIME_FMT).to_string()
}

// ── harness ───────────────────────────────────────────────────────────────

struct Harness {
    mock: MockServer,
    app: Router,
    pool: SqlitePool,
    cfg: RuntimeConfig,
    gate: DrainGate,
    mail: Arc<FakeTransport>,
}

/// Write-back ENABLED fixture: one connection (loopback opt-in, distinctive
/// password) + one calendars row with write_back = 1 (D-28:
/// write_back_count == 1), pointing at the wiremock collection.
///
/// The password blob is minted with `crypto::encrypt_stored` under the
/// synthetic key provisioned to the process via `BOOKIE_CALDAV_KEY_FILE` —
/// the same key the saga/reconcile read path (`decrypt_stored`) decrypts
/// with. Never plaintext: the read path fails closed on legacy plaintext
/// rows, and there is no fallback here either.
async fn enable_write_back(pool: &SqlitePool, base_url: &str) {
    let password_blob = bookie::crypto::encrypt_stored(FIXTURE_PASSWORD.as_bytes()).expect(
        "fixture password must encrypt under the synthetic key provisioned via \
         BOOKIE_CALDAV_KEY_FILE (32 raw bytes or 64 hex chars) — fail closed, no plaintext fallback",
    );
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, ?, ?, 1, 1)",
    )
    .bind(base_url)
    .bind(FIXTURE_USER)
    .bind(password_blob)
    .execute(pool)
    .await
    .expect("seed calendar connection");
    let (conn_id,): (i64,) =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE username = ?")
            .bind(FIXTURE_USER)
            .fetch_one(pool)
            .await
            .expect("connection id");
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) \
         VALUES (?, ?, 'Fixture Cal', 1)",
    )
    .bind(conn_id)
    .bind(format!("{base_url}/dav/work/"))
    .execute(pool)
    .await
    .expect("seed write-back calendar");
}

async fn harness() -> Harness {
    let mock = MockServer::start().await;
    let mut fc = test_file_config();
    // jitsi mode ⇒ every booking carries a video link (D-09), which the
    // write-back VEVENT's DESCRIPTION must carry (criterion 1).
    fc.event_types[0].video = "jitsi".into();
    let cfg = resolve(fc).expect("test config resolves");
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool, &mock.uri()).await;
    let app = router_for(store, cfg.clone());
    Harness {
        mock,
        app,
        pool,
        cfg,
        gate: DrainGate::new(),
        mail: fake_transport(),
    }
}

/// One drain pass under the single-flight gate, with the REAL writer
/// against the wiremock server (the tests/drain.rs try_drain precedent).
async fn drain(h: &Harness, now: DateTime<Utc>) -> DrainedReport {
    h.gate
        .try_drain(
            &h.pool,
            &snapshot_with_sender(h.mail.clone(), ORGANIZER, true),
            &CaldavWriter,
            &h.cfg,
            now,
            DRAIN_LIMIT,
        )
        .await
        .expect("drain pass")
        .expect("single-flight gate is free")
}

// ── wiremock mount helpers ────────────────────────────────────────────────
// Every PUT mount carries a distinguishing conditional-header matcher, so
// the create leg (If-None-Match: *) and each update leg (If-Match: <etag>)
// can never shadow one another — the matcher itself pins the verbatim
// header value on the wire.

async fn resource_path(booking_id: i64) -> String {
    format!("/dav/work/bookie-{booking_id}@bookie.ics")
}

/// The create leg: PUT {collection}/{uid}.ics with If-None-Match: *.
async fn mount_create(mock: &MockServer, booking_id: i64, status: u16, etag: Option<&str>) {
    let mut t = ResponseTemplate::new(status);
    if let Some(e) = etag {
        t = t.insert_header("ETag", e);
    }
    Mock::given(matchers::method("PUT"))
        .and(matchers::path(resource_path(booking_id).await))
        .and(matchers::header("If-None-Match", "*"))
        .respond_with(t)
        .mount(mock)
        .await;
}

/// An update leg pinned to a verbatim If-Match value.
async fn mount_update(
    mock: &MockServer,
    booking_id: i64,
    if_match: &str,
    status: u16,
    etag: Option<&str>,
) {
    let mut t = ResponseTemplate::new(status);
    if let Some(e) = etag {
        t = t.insert_header("ETag", e);
    }
    Mock::given(matchers::method("PUT"))
        .and(matchers::path(resource_path(booking_id).await))
        .and(matchers::header("If-Match", if_match))
        .respond_with(t)
        .mount(mock)
        .await;
}

async fn recorded(mock: &MockServer) -> Vec<wiremock::Request> {
    mock.received_requests().await.unwrap_or_default()
}

fn header<'a>(req: &'a wiremock::Request, name: &str) -> Option<&'a str> {
    req.headers.get(name).and_then(|v| v.to_str().ok())
}

fn req_body(req: &wiremock::Request) -> String {
    String::from_utf8_lossy(&req.body).to_string()
}

/// Undo RFC 5545 line folding before substring assertions.
fn unfold(text: &str) -> String {
    text.replace("\r\n ", "")
}

// ── booking-flow helpers (the tests/calendar_seeding.rs patterns) ─────────

/// Book a slot through the REAL handler; returns (booking_id, confirm body).
async fn book_and_confirm(app: &Router, slot: &str, name: &str, email: &str) -> (i64, String) {
    let form = format!("slot={slot}&name={name}&email={email}&notes=Hello+there");
    let (status, _, location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "booking must succeed");
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path
        .rsplit('/')
        .next()
        .unwrap()
        .parse()
        .expect("booking id in Location");
    let (status, body) = get(app, &location).await;
    assert_eq!(status, StatusCode::OK);
    (booking_id, body)
}

/// Find the link text, then look for the href before it.
fn extract_link(body: &str, link_text: &str) -> String {
    let search = format!(">{link_text}<");
    let idx = body
        .find(&search)
        .unwrap_or_else(|| panic!("link text '{link_text}' not found"));
    let before = &body[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let href_content = &before[href_start + 6..];
    let href_end = href_content.find('"').expect("href end not found");
    href_content[..href_end].to_string()
}

/// Extract the absolute tokenized link from the latest confirmation email.
/// The first drain rotates the page-issued token pair, so subsequent
/// reschedule/cancel actions must use the emailed links (the real visitor
/// flow), not stale links captured before that drain.
fn emailed_link(h: &Harness, action: &str) -> String {
    let sends = h.mail.recorded();
    let msg = sends
        .iter()
        .rev()
        .find(|msg| msg.subject.contains("booking"))
        .unwrap_or_else(|| panic!("confirmation email not found"));
    let marker = format!("/{action}?t=");
    let idx = msg
        .html
        .find(&marker)
        .unwrap_or_else(|| panic!("emailed {action} link not found"));
    let before = &msg.html[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let value = &msg.html[href_start + 6..];
    let href_end = value.find('"').expect("href end not found");
    let url = &value[..href_end];
    url.strip_prefix(h.cfg.server.base_url.trim_end_matches('/'))
        .unwrap_or(url)
        .to_string()
}

/// Drive the reschedule token flow: GET the picker, then POST the move.
async fn reschedule_to(app: &Router, reschedule_url: &str, slot: &str) -> String {
    let (status, _picker) = get(app, reschedule_url).await;
    assert_eq!(status, StatusCode::OK, "reschedule picker must render");
    let form = format!("name=Alice&email=alice@example.com&slot={slot}");
    let (status, body, _) = post_form(app, reschedule_url, &form).await;
    assert_eq!(status, StatusCode::OK, "reschedule must succeed: {body}");
    body
}

// ── store probes ──────────────────────────────────────────────────────────

async fn outbox_row(pool: &SqlitePool, booking_id: i64, kind: &str) -> OutboxRow {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE booking_id = ? AND kind = ?",
    )
    .bind(booking_id)
    .bind(kind)
    .fetch_one(pool)
    .await
    .expect("outbox row")
}

async fn booking_status(pool: &SqlitePool, booking_id: i64) -> String {
    sqlx::query_as::<_, (String,)>("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(pool)
        .await
        .expect("booking status")
        .0
}

// ── reconcile fixtures (the tests/calendar_reconcile.rs patterns) ─────────

/// DAV:multistatus listing one response per href (valid XML; the reconcile
/// parser matches bare `href` local names).
fn multistatus(hrefs: &[&str]) -> String {
    let responses: String = hrefs
        .iter()
        .map(|h| {
            format!(
                "<d:response><d:href>{h}</d:href><d:propstat><d:prop>\
                 <d:getetag>\"fixture-etag\"</d:getetag></d:prop>\
                 <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <d:multistatus xmlns:d=\"DAV:\">{responses}</d:multistatus>"
    )
}

/// Probe the issues table: (booking_id, kind, uid, detail).
async fn issues(pool: &SqlitePool) -> Vec<(Option<i64>, String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT booking_id, kind, uid, detail FROM calendar_reconcile_issues ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("probe calendar_reconcile_issues")
}

// ── Task 1: happy paths at the wire level (CAL-04, CAL-05) ────────────────

/// Criterion 1 / CAL-04: post_form the booking → drain → the mock's
/// recorded PUT carries `If-None-Match: *` and a VEVENT body with the
/// reconciliation UID, TZID-qualified (never Z) times, ORGANIZER, the
/// escaped ATTENDEE, and DESCRIPTION with notes + video link; the pointer
/// is stored VERBATIM from the response headers; the row is 'done'.
#[tokio::test]
async fn confirm_books_and_puts_vevent_with_inm_star() {
    let h = harness().await;
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"v 1""#)).await;

    let report = drain(&h, fixed_now()).await;
    assert_eq!(report.calendar_done, 1, "the calendar row resolved done");

    let reqs = recorded(&h.mock).await;
    assert_eq!(reqs.len(), 1, "exactly one wire request: {reqs:?}");
    let put = &reqs[0];
    assert_eq!(put.method.as_str(), "PUT");
    assert_eq!(
        header(put, "If-None-Match"),
        Some("*"),
        "create must send If-None-Match: *"
    );
    assert_eq!(
        header(put, "Content-Type"),
        Some("text/calendar; charset=utf-8")
    );

    let body = unfold(&req_body(put));
    assert!(
        body.contains(&format!("UID:bookie-{booking_id}@bookie")),
        "reconciliation UID on the wire: {body}"
    );
    let dtstart = body
        .lines()
        .find(|l| l.starts_with("DTSTART;"))
        .expect("TZID-qualified DTSTART present");
    assert!(
        dtstart.contains("TZID=Europe/Paris"),
        "TZID-qualified wall time, never Z: {dtstart}"
    );
    for line in body
        .lines()
        .filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND"))
    {
        assert!(
            !line.trim_end().ends_with('Z'),
            "no Z-suffixed DTSTART/DTEND: {line}"
        );
    }
    assert!(
        body.contains(&format!("ORGANIZER:mailto:{ORGANIZER}")),
        "ORGANIZER line from snapshot sender: {body}"
    );
    assert!(
        body.contains("ATTENDEE;CN=\"Alice\";RSVP=TRUE:mailto:alice@example.com"),
        "escaped visitor ATTENDEE: {body}"
    );
    assert!(body.contains("DESCRIPTION"), "DESCRIPTION present: {body}");
    assert!(body.contains("Notes: Hello there"), "notes in DESCRIPTION");
    assert!(
        body.contains("Video: https://meet.jit.si/bookie-30min-"),
        "video link in DESCRIPTION: {body}"
    );

    // The pointer is stored VERBATIM from the mock's response headers.
    let pointer = models::calendar_pointer(&h.pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.0,
        format!("{}/dav/work/bookie-{booking_id}@bookie.ics", h.mock.uri())
    );
    assert_eq!(
        pointer.1.as_deref(),
        Some(r#"W/"v 1""#),
        "etag captured verbatim"
    );

    let row = outbox_row(&h.pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "done");
}

/// Criterion 2 / CAL-05: after the create, reschedule via the token flow
/// → drain → the recorded PUT carries `If-Match:` EXACTLY the stored etag
/// and the NEW TZID times; the pointer is refreshed from the response.
#[tokio::test]
async fn reschedule_puts_with_verbatim_if_match() {
    let h = harness().await;
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"v1""#)).await;
    drain(&h, fixed_now()).await;

    // The move goes through the real token flow; the stored pointer makes
    // 05-06 seed a calendar_update (the pointer leg).
    let reschedule_url = emailed_link(&h, "reschedule");
    reschedule_to(&h.app, &reschedule_url, "2026-12-08T11:00:00").await;

    mount_update(&h.mock, booking_id, r#"W/"v1""#, 204, Some(r#"W/"v2""#)).await;
    let before = recorded(&h.mock).await.len();
    let report = drain(&h, fixed_now()).await;
    assert_eq!(report.calendar_done, 1, "the update row resolved done");

    let reqs = recorded(&h.mock).await;
    let leg = &reqs[before..];
    assert_eq!(leg.len(), 1, "one update PUT on the wire: {leg:?}");
    assert_eq!(leg[0].method.as_str(), "PUT");
    assert_eq!(
        header(&leg[0], "If-Match"),
        Some(r#"W/"v1""#),
        "the stored etag arrives byte-for-byte"
    );
    let body = unfold(&req_body(&leg[0]));
    assert!(
        body.contains("DTSTART;TZID=Europe/Paris:20261208T110000"),
        "the NEW times are on the wire: {body}"
    );

    let pointer = models::calendar_pointer(&h.pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.1.as_deref(),
        Some(r#"W/"v2""#),
        "pointer refreshed from the response"
    );
    let row = outbox_row(&h.pool, booking_id, "calendar_update").await;
    assert_eq!(row.status, "done");
}

/// Criterion 2 / CAL-05: first update PUT → 412; the mock's GET serves a
/// fresh etag; the ONE retried PUT succeeds with `If-Match: "fresh"`;
/// recorded call order is PUT, GET, PUT (exactly — no third attempt); the
/// stored etag == "fresh" byte-for-byte.
#[tokio::test]
async fn update_412_rereads_and_retries_once_at_the_wire() {
    let h = harness().await;
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"stale""#)).await;
    drain(&h, fixed_now()).await;

    let reschedule_url = emailed_link(&h, "reschedule");
    reschedule_to(&h.app, &reschedule_url, "2026-12-08T11:00:00").await;

    // The stale-etag update collides; the re-read serves a fresh etag; the
    // one in-pass retry (budget = one, D-31) succeeds.
    mount_update(&h.mock, booking_id, r#"W/"stale""#, 412, None).await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path(resource_path(booking_id).await))
        .respond_with(ResponseTemplate::new(200).insert_header("ETag", r#""fresh""#))
        .mount(&h.mock)
        .await;
    mount_update(&h.mock, booking_id, r#""fresh""#, 204, Some(r#""fresh""#)).await;

    let before = recorded(&h.mock).await.len();
    let report = drain(&h, fixed_now()).await;
    assert_eq!(report.calendar_done, 1, "the retried update resolved done");

    let reqs = recorded(&h.mock).await;
    let leg = &reqs[before..];
    let methods: Vec<&str> = leg.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(
        methods,
        ["PUT", "GET", "PUT"],
        "PUT, GET, PUT — exactly one retry, no third attempt: {methods:?}"
    );
    assert_eq!(header(&leg[0], "If-Match"), Some(r#"W/"stale""#));
    assert_eq!(
        header(&leg[2], "If-Match"),
        Some(r#""fresh""#),
        "the retry carries the re-read etag verbatim"
    );

    let pointer = models::calendar_pointer(&h.pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.1.as_deref(),
        Some(r#""fresh""#),
        "stored etag == fresh byte-for-byte"
    );
    let row = outbox_row(&h.pool, booking_id, "calendar_update").await;
    assert_eq!(row.status, "done");
}

/// Criterion 2 / CAL-05: cancel via the token flow → drain → the recorded
/// DELETE carries If-Match when an etag is stored; the pointer is cleared;
/// the row is 'done'. The no-pointer leg: a cancelled booking that never
/// wrote issues NO DELETE — the saga's honest no-op.
#[tokio::test]
async fn cancel_deletes_with_if_match_and_clears_pointer() {
    let h = harness().await;

    // Leg 1 — a stored pointer: the delete is conditional and verbatim.
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"v1""#)).await;
    drain(&h, fixed_now()).await;

    let cancel_url = emailed_link(&h, "cancel");
    let (status, _) = get(&h.app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");
    assert_eq!(booking_status(&h.pool, booking_id).await, "cancelled");

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path(resource_path(booking_id).await))
        .and(matchers::header("If-Match", r#"W/"v1""#))
        .respond_with(ResponseTemplate::new(204))
        .mount(&h.mock)
        .await;

    let before = recorded(&h.mock).await.len();
    let report = drain(&h, fixed_now()).await;
    assert_eq!(report.calendar_done, 1, "the delete row resolved done");

    let reqs = recorded(&h.mock).await;
    let leg = &reqs[before..];
    assert_eq!(leg.len(), 1, "one DELETE on the wire: {leg:?}");
    assert_eq!(leg[0].method.as_str(), "DELETE");
    assert_eq!(
        header(&leg[0], "If-Match"),
        Some(r#"W/"v1""#),
        "the delete carries the stored etag verbatim"
    );
    assert!(
        models::calendar_pointer(&h.pool, booking_id)
            .await
            .expect("pointer read")
            .is_none(),
        "the pointer is cleared"
    );
    let row = outbox_row(&h.pool, booking_id, "calendar_delete").await;
    assert_eq!(row.status, "done");

    // Leg 2 — no pointer: the booking never wrote, so the seeded
    // calendar_delete resolves as an honest no-op (zero writer calls).
    h.mock.reset().await;
    let (booking_id2, body2) =
        book_and_confirm(&h.app, "2026-12-09T10:00:00", "Bob", "bob@example.com").await;
    // NOTE: the create row is deliberately NEVER drained — no pointer is
    // ever stored for this booking. Cancel through the still-live
    // page-issued token pair without an intervening drain.
    let cancel_url2 = extract_link(&body2, "Cancel");
    let (status, _) = get(&h.app, &cancel_url2).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");

    let report = drain(&h, fixed_now()).await;
    assert_eq!(report.calendar_done, 1, "the no-op delete resolved done");
    let reqs = recorded(&h.mock).await;
    assert!(
        reqs.is_empty(),
        "no PUT/DELETE may be recorded for a booking that never wrote: {reqs:?}"
    );
    let row = outbox_row(&h.pool, booking_id2, "calendar_delete").await;
    assert_eq!(row.status, "done", "the no-pointer delete is 'done'");
    assert_eq!(booking_status(&h.pool, booking_id2).await, "cancelled");
}

// ── Task 2: failure isolation, reconciliation, security sweep ─────────────

/// Criterion 3 / CAL-06: the create PUT answers 500 with a PII-laden body
/// → drain → the booking stays 'confirmed', the visitor's flow is
/// unaffected (303 + a 200 confirm page BEFORE any calendar work), the row
/// retries on the PD-31 schedule and dead-letters at MAX_ATTEMPTS with a
/// sanitized last_error; a healed mock is NOT re-attempted for a dead row.
#[tokio::test]
async fn failed_write_keeps_booking_confirmed_and_retries() {
    let h = harness().await;
    // The visitor's flow is unaffected: book_and_confirm asserts the 303
    // PRG redirect and the 200 confirm page — both happen BEFORE any
    // calendar write is attempted.
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;

    // The mock answers 500 with a body carrying PII + a fake credential.
    Mock::given(matchers::method("PUT"))
        .and(matchers::path(resource_path(booking_id).await))
        .and(matchers::header("If-None-Match", "*"))
        .respond_with(
            ResponseTemplate::new(500)
                .set_body_string("db password=fixture-secret-e2e attendee=alice@secret.example"),
        )
        .mount(&h.mock)
        .await;

    let t0 = fixed_now();
    // Attempt 1 (the confirmation email drains in the same pass).
    let report = drain(&h, t0).await;
    assert_eq!(report.calendar_failed, 1, "the calendar write failed");
    assert_eq!(report.sent, 1, "the confirmation email still flows");
    let row = outbox_row(&h.pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "pending");
    assert_eq!(row.attempts, 1);
    assert_eq!(
        row.next_retry_at,
        fmt(t0 + Duration::seconds(60)),
        "PD-31 first backoff (60 s)"
    );
    assert_eq!(
        row.last_error.as_deref(),
        Some("server_error"),
        "sanitized static class — never the server body"
    );
    assert_eq!(
        booking_status(&h.pool, booking_id).await,
        "confirmed",
        "D-33: the saga never writes bookings.status"
    );

    // Step the controlled clock through the PD-31 schedule to dead-letter.
    let mut t = t0;
    for attempt in 2..=outbox::MAX_ATTEMPTS {
        t += Duration::seconds(outbox::BACKOFF_SECS[(attempt - 2) as usize] as i64);
        let report = drain(&h, t).await;
        if attempt < outbox::MAX_ATTEMPTS {
            assert_eq!(report.failed, 1, "attempt {attempt} backs off");
            let row = outbox_row(&h.pool, booking_id, "calendar_create").await;
            assert_eq!(row.status, "pending");
            assert_eq!(row.attempts, attempt as i64);
            assert_eq!(
                row.next_retry_at,
                fmt(t + Duration::seconds(outbox::BACKOFF_SECS[(attempt - 1) as usize] as i64)),
                "PD-31 backoff schedule at attempt {attempt}"
            );
        } else {
            assert_eq!(report.dead, 1, "attempt {attempt} dead-letters");
        }
    }

    let row = outbox_row(&h.pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "dead");
    assert_eq!(row.attempts, outbox::MAX_ATTEMPTS as i64);
    let err = row.last_error.expect("last_error");
    assert_eq!(err, "server_error");
    assert!(
        !err.contains("fixture-secret-e2e")
            && !err.contains("alice@secret.example")
            && !err.contains("db password"),
        "no PII or credential material in last_error: {err}"
    );
    assert_eq!(booking_status(&h.pool, booking_id).await, "confirmed");

    // A healed mock is NOT re-attempted for a dead row — visible loss,
    // never silent: zero writer calls on the next pass.
    h.mock.reset().await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"healed""#)).await;
    let _ = drain(&h, t + Duration::seconds(3600)).await;
    assert!(
        recorded(&h.mock).await.is_empty(),
        "the dead row must not be re-attempted after the mock heals"
    );
    let row = outbox_row(&h.pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "dead");
}

/// Criterion 4 / CAL-06: a `bookie-*` resource on the mock with no live
/// booking + a pointer-less confirmed booking with no pending rows → one
/// reconcile pass records one orphan (booking_id NULL) + one ghost; the
/// pass issues ONLY PROPFIND (detection-only at the wire level); issue
/// rows carry no attendee PII.
#[tokio::test]
async fn reconcile_detects_orphan_and_ghost_detection_only() {
    let h = harness().await;
    // A real booking whose write never landed: confirmed, pointer-less,
    // no pending calendar rows (the create row marked done out-of-band).
    let (booking_id, _body) = book_and_confirm(
        &h.app,
        "2026-12-08T10:00:00",
        "Alice Secretname",
        "alice@secret.example",
    )
    .await;
    sqlx::query(
        "UPDATE email_outbox SET status = 'done' WHERE booking_id = ? AND kind = 'calendar_create'",
    )
    .bind(booking_id)
    .execute(&h.pool)
    .await
    .expect("mark create done");

    // The mock lists an orphan `bookie-9@bookie` (no live booking 9).
    Mock::given(matchers::method("PROPFIND"))
        .and(matchers::path("/dav/work/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(multistatus(&[
            "/dav/work/",
            "/dav/work/bookie-9@bookie.ics",
        ])))
        .mount(&h.mock)
        .await;

    let report = reconcile_once(&h.pool, &h.cfg, fixed_now())
        .await
        .expect("reconcile pass");
    assert_eq!(report.orphans, 1, "one orphan");
    assert_eq!(report.ghosts, 1, "one ghost");

    let rows = issues(&h.pool).await;
    assert_eq!(rows.len(), 2, "exactly one orphan + one ghost: {rows:?}");
    let orphan = rows.iter().find(|r| r.1 == "orphan").expect("orphan row");
    assert_eq!(orphan.0, None, "orphan rows carry booking_id NULL");
    assert_eq!(orphan.2, "bookie-9@bookie");
    let ghost = rows.iter().find(|r| r.1 == "ghost").expect("ghost row");
    assert_eq!(
        ghost.0,
        Some(booking_id),
        "ghost rows carry their booking_id"
    );
    assert_eq!(ghost.2, format!("bookie-{booking_id}@bookie"));

    // Detection-only at the wire level: PROPFIND and nothing else.
    let reqs = recorded(&h.mock).await;
    assert!(!reqs.is_empty(), "the PROPFIND must have been sent");
    for req in &reqs {
        assert_eq!(
            req.method.as_str(),
            "PROPFIND",
            "reconciliation must issue no mutating call, got {}",
            req.method
        );
    }

    // PII sweep: issue rows carry no attendee name/email.
    let blob = format!("{rows:?}");
    assert!(
        !blob.contains("Secretname") && !blob.contains("secret.example"),
        "no attendee PII in issue rows: {blob}"
    );
}

/// Security req 1: no credential material anywhere in the saga. Every
/// recorded mutating request carries exactly the expected Basic encoding
/// of the fixture credentials (single exposure point); the dead-row
/// last_error and every recorded request surface carry no substring of
/// the fixture password.
#[tokio::test]
async fn no_credential_leak_across_the_saga() {
    let h = harness().await;

    // Happy cycle: create → reschedule → cancel. After the reschedule the
    // fresh cancel link comes from the reschedule success page (the
    // notices are link-free and the move rotated the token pair).
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(r#"W/"v1""#)).await;
    drain(&h, fixed_now()).await;

    let reschedule_url = emailed_link(&h, "reschedule");
    let success = reschedule_to(&h.app, &reschedule_url, "2026-12-08T11:00:00").await;
    mount_update(&h.mock, booking_id, r#"W/"v1""#, 204, Some(r#"W/"v2""#)).await;
    drain(&h, fixed_now()).await;

    let cancel_url = extract_link(&success, "Cancel");
    let (status, _) = get(&h.app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");
    Mock::given(matchers::method("DELETE"))
        .and(matchers::path(resource_path(booking_id).await))
        .respond_with(ResponseTemplate::new(204))
        .mount(&h.mock)
        .await;
    drain(&h, fixed_now()).await;

    let reqs = recorded(&h.mock).await;
    let mutating: Vec<&wiremock::Request> = reqs
        .iter()
        .filter(|r| r.method.as_str() == "PUT" || r.method.as_str() == "DELETE")
        .collect();
    assert_eq!(
        mutating.len(),
        3,
        "create + update + delete on the wire: {reqs:?}"
    );
    for req in &mutating {
        assert_eq!(
            header(req, "Authorization"),
            Some(EXPECTED_AUTH),
            "exactly the expected Basic encoding, once per request"
        );
    }

    // Failure leg: drive a second booking's create to the dead-letter; the
    // stored last_error must carry no credential material.
    let (booking_id2, _b) =
        book_and_confirm(&h.app, "2026-12-09T10:00:00", "Bob", "bob@example.com").await;
    Mock::given(matchers::method("PUT"))
        .and(matchers::path(resource_path(booking_id2).await))
        .and(matchers::header("If-None-Match", "*"))
        .respond_with(ResponseTemplate::new(500).set_body_string("password=fixture-secret-e2e"))
        .mount(&h.mock)
        .await;
    let mut t = fixed_now();
    for attempt in 1..=outbox::MAX_ATTEMPTS {
        let _ = drain(&h, t).await;
        if attempt < outbox::MAX_ATTEMPTS {
            t += Duration::seconds(outbox::BACKOFF_SECS[(attempt - 1) as usize] as i64);
        }
    }
    let row = outbox_row(&h.pool, booking_id2, "calendar_create").await;
    assert_eq!(row.status, "dead");
    let err = row.last_error.expect("last_error");
    assert!(
        !err.contains(FIXTURE_PASSWORD) && !err.contains("Basic "),
        "no credential material in last_error: {err}"
    );

    // Every recorded mutating request still carries only the expected
    // auth — the raw password never appears on the wire beyond it.
    let reqs = recorded(&h.mock).await;
    for req in reqs
        .iter()
        .filter(|r| r.method.as_str() == "PUT" || r.method.as_str() == "DELETE")
    {
        assert_eq!(header(req, "Authorization"), Some(EXPECTED_AUTH));
        let surface = format!("{:?} {}", req.headers, req_body(req));
        assert!(
            !surface.contains(FIXTURE_PASSWORD),
            "the password never appears beyond the Basic encoding"
        );
    }
}

/// Security req 3: a crafted attendee name + CRLF-laden notes must not
/// inject anything into the VEVENT on the wire — exactly ONE ATTENDEE
/// line for the visitor, the name RFC-5545-escaped, zero raw CRLF inside
/// a property value, zero `X-INJ` as a parsed property.
#[tokio::test]
async fn crafted_attendee_name_is_escaped_on_the_wire() {
    let h = harness().await;
    // Form-encoded crafted name (`Evil, Inc.;X-INJ:pwned`) + CRLF notes.
    let form = "slot=2026-12-08T10:00:00&name=Evil%2C+Inc.%3BX-INJ%3Apwned&email=evil@example.com&notes=line1%0D%0Aline2";
    let (status, _, location) = post_form(&h.app, "/h/host/30min/book", form).await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the crafted booking must be accepted"
    );
    let location = location.expect("Location header");
    let booking_id: i64 = location
        .split('?')
        .next()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .parse()
        .expect("booking id in Location");

    mount_create(&h.mock, booking_id, 201, None).await;
    drain(&h, fixed_now()).await;

    let reqs = recorded(&h.mock).await;
    assert_eq!(reqs.len(), 1, "one create PUT on the wire");
    let raw = req_body(&reqs[0]);
    let unfolded = unfold(&raw);

    // Exactly ONE ATTENDEE line (no extras were booked).
    let attendees: Vec<&str> = unfolded
        .lines()
        .filter(|l| l.starts_with("ATTENDEE"))
        .collect();
    assert_eq!(
        attendees.len(),
        1,
        "exactly one ATTENDEE line for the visitor: {attendees:?}"
    );
    assert!(
        attendees[0].contains(r#"CN="Evil\, Inc.\;X-INJ:pwned""#),
        "the crafted name is RFC-5545-escaped inside CN: {}",
        attendees[0]
    );
    // The raw unescaped name never reaches the wire; X-INJ never starts a
    // property line; it appears only inside the escaped CN value.
    assert!(
        !raw.contains("Evil, Inc.;X-INJ:pwned"),
        "no raw unescaped name on the wire"
    );
    assert!(!raw.contains("\r\nX-INJ"), "no injected property line");
    assert_eq!(
        raw.matches("X-INJ").count(),
        1,
        "X-INJ appears only inside the escaped CN value"
    );
    // CRLF in the notes never reaches the wire raw.
    assert!(
        !raw.contains("line1\r\nline2"),
        "no raw CRLF inside a property value"
    );
}

/// Security req 4: an odd etag (W/ prefix, quotes, space) set via the mock
/// response is stored byte-for-byte and replayed verbatim in If-Match on
/// the next update — zero transformation anywhere.
#[tokio::test]
async fn stored_etag_roundtrips_byte_for_byte() {
    const ODD: &str = r#"W/"v 1""#;
    let h = harness().await;
    let (booking_id, _body) =
        book_and_confirm(&h.app, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_create(&h.mock, booking_id, 201, Some(ODD)).await;
    drain(&h, fixed_now()).await;

    // The odd etag is stored byte-for-byte.
    let pointer = models::calendar_pointer(&h.pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.1.as_deref(),
        Some(ODD),
        "stored etag verbatim: {:?}",
        pointer.1
    );

    // An update replays it byte-for-byte on the wire. The mount matcher
    // itself pins the verbatim value: a transformed etag would not match
    // and the drain would record a different call sequence.
    let reschedule_url = emailed_link(&h, "reschedule");
    reschedule_to(&h.app, &reschedule_url, "2026-12-08T11:00:00").await;
    mount_update(&h.mock, booking_id, ODD, 204, Some(r#"W/"v2""#)).await;
    let before = recorded(&h.mock).await.len();
    drain(&h, fixed_now()).await;

    let reqs = recorded(&h.mock).await;
    let leg = &reqs[before..];
    assert_eq!(leg.len(), 1, "one update PUT on the wire: {leg:?}");
    assert_eq!(
        header(&leg[0], "If-Match"),
        Some(ODD),
        "If-Match == the stored string exactly"
    );

    let pointer = models::calendar_pointer(&h.pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.1.as_deref(),
        Some(r#"W/"v2""#),
        "pointer refreshed verbatim"
    );
}
