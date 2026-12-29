//! 05-07 acceptance tests: detection-only reconciliation (D-32, CAL-06) —
//! orphan/ghost detection on the 60 s tick infrastructure. The pass is
//! STRICTLY read-only on the server: exactly one HTTP method (PROPFIND);
//! no CalDAV mutation exists in the module (TM-P5-08r). The only writes
//! are to the LOCAL `calendar_reconcile_issues` table (05-01, migration
//! 0009). Auto-deletion of orphans is Phase 6+ with dashboard confirmation.
//!
//! Fixed clock: 2026-12-07T08:00:00Z (the shared harness clock).
//! Write-back ENABLED fixtures seed a calendar_connections + calendars row
//! with write_back = 1 pointing at a wiremock server (allow_private = 1:
//! wiremock binds loopback, which the SSRF guard rejects otherwise).

mod common;

use std::sync::atomic::AtomicU64;

use bookie::calendar::reconcile::{
    RECONCILE_EVERY_TICKS, ReconcileReport, reconcile_due, reconcile_once,
};
use bookie::db::models;
use common::*;
use sqlx::sqlite::SqlitePool;
use wiremock::matchers;
use wiremock::{Mock, MockServer, ResponseTemplate};

// ── fixtures ──────────────────────────────────────────────────────────────

/// DAV:multistatus listing one response per href (garbage-free valid XML;
/// the reconcile parser matches bare `href` local names).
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

/// Write-back ENABLED fixture: one connection (loopback opt-in) + one
/// calendars row with write_back = 1 (D-28: write_back_count == 1).
async fn enable_write_back(pool: &SqlitePool, base_url: &str) {
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, 'fixture-user', ?, 1, 1)",
    )
    .bind(base_url)
    .bind(bookie::crypto::encrypt_stored(b"fixture-secret").expect("synthetic CalDAV key required"))
    .execute(pool)
    .await
    .expect("seed calendar connection");
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) \
         VALUES (1, ?, 'Fixture Cal', 1)",
    )
    .bind(format!("{base_url}/dav/work/"))
    .execute(pool)
    .await
    .expect("seed write-back calendar");
}

/// Mount the Depth-1 PROPFIND listing mock on the collection path.
async fn mount_propfind(mock: &MockServer, hrefs: &[&str]) {
    Mock::given(matchers::method("PROPFIND"))
        .and(matchers::path("/dav/work/"))
        .respond_with(ResponseTemplate::new(207).set_body_string(multistatus(hrefs)))
        .mount(mock)
        .await;
}

/// Direct booking insert (store-level fixture; distinct slots per call).
async fn book(pool: &SqlitePool, slot: &str, name: &str, email: &str) -> i64 {
    models::insert_booking(
        pool,
        1,
        slot,
        "2026-12-08T10:30:00",
        "UTC",
        "2026-12-08T09:00:00",
        "2026-12-08T09:30:00",
        name,
        email,
        "[]",
        "",
        None,
        "dummy_hash",
    )
    .await
    .expect("insert booking")
    .id
}

/// Pending calendar outbox row (the saga-is-working-on-it fixture).
async fn seed_pending_calendar_row(pool: &SqlitePool, booking_id: i64) {
    sqlx::query(
        "INSERT INTO email_outbox (booking_id, kind, status, attempts, next_retry_at) \
         VALUES (?, 'calendar_create', 'pending', 0, '2026-12-07T08:00:00')",
    )
    .bind(booking_id)
    .execute(pool)
    .await
    .expect("seed pending calendar row");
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

async fn harness() -> (MockServer, SqlitePool, bookie::config::RuntimeConfig) {
    let mock = MockServer::start().await;
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool, &mock.uri()).await;
    (mock, pool, cfg)
}

// ── Task 2 unit: the counter-gate helper (PD-49) ──────────────────────────

/// The first pass fires at tick N (not tick 0 — a fresh boot's first
/// minute belongs to the drain/backlog); then every N ticks.
#[test]
fn counter_fires_every_n_ticks() {
    let counter = AtomicU64::new(0);
    for tick in 1..RECONCILE_EVERY_TICKS {
        assert!(
            !reconcile_due(&counter, RECONCILE_EVERY_TICKS),
            "tick {tick} must not fire"
        );
    }
    assert!(
        reconcile_due(&counter, RECONCILE_EVERY_TICKS),
        "tick N must fire"
    );
    for tick in (RECONCILE_EVERY_TICKS + 1)..(2 * RECONCILE_EVERY_TICKS) {
        assert!(
            !reconcile_due(&counter, RECONCILE_EVERY_TICKS),
            "tick {tick} must not fire"
        );
    }
    assert!(
        reconcile_due(&counter, RECONCILE_EVERY_TICKS),
        "tick 2N must fire"
    );
}

// ── Task 1: orphan / ghost detection ──────────────────────────────────────

/// A `bookie-*` event on the server with no matching live booking row is
/// an ORPHAN, recorded with booking_id NULL.
#[tokio::test]
async fn orphan_detected_when_booking_gone() {
    let (mock, pool, cfg) = harness().await;
    // Booking 1 is live and its event is on the server; booking 2's event
    // exists server-side but the booking is gone.
    let b1 = book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    models::set_calendar_pointer(
        &pool,
        b1,
        &format!("{}/dav/work/bookie-{b1}@bookie.ics", mock.uri()),
        Some("etag-1"),
    )
    .await
    .unwrap();
    mount_propfind(
        &mock,
        &[
            "/dav/work/",
            &format!("/dav/work/bookie-{b1}@bookie.ics"),
            "/dav/work/bookie-2@bookie.ics",
            "/dav/work/unrelated-event.ics",
        ],
    )
    .await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");
    assert_eq!(
        report,
        ReconcileReport {
            orphans: 1,
            ghosts: 0
        }
    );
    let rows = issues(&pool).await;
    assert_eq!(rows.len(), 1, "exactly one issue row: {rows:?}");
    assert_eq!(rows[0].0, None, "orphan rows carry booking_id NULL");
    assert_eq!(rows[0].1, "orphan");
    assert_eq!(rows[0].2, "bookie-2@bookie");
}

/// A confirmed booking with a NULL pointer and no pending/sending calendar
/// outbox row is a GHOST (its write never landed and nothing retries it).
#[tokio::test]
async fn ghost_detected_when_write_never_landed() {
    let (mock, pool, cfg) = harness().await;
    let b1 = book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    // No pointer, no pending rows; the server already has the event.
    mount_propfind(&mock, &["/dav/work/", "/dav/work/bookie-1@bookie.ics"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");
    assert_eq!(
        report,
        ReconcileReport {
            orphans: 0,
            ghosts: 1
        }
    );
    let rows = issues(&pool).await;
    assert_eq!(rows.len(), 1, "exactly one issue row: {rows:?}");
    assert_eq!(rows[0].0, Some(b1), "ghost rows carry their booking_id");
    assert_eq!(rows[0].1, "ghost");
    assert_eq!(rows[0].2, format!("bookie-{b1}@bookie"));
}

/// A confirmed booking whose saga is still working (pending calendar row)
/// is NOT a ghost — the check excludes pending AND sending rows.
#[tokio::test]
async fn booking_with_pending_row_is_not_a_ghost() {
    let (mock, pool, cfg) = harness().await;
    let b1 = book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    seed_pending_calendar_row(&pool, b1).await;
    mount_propfind(&mock, &["/dav/work/"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");
    assert_eq!(report, ReconcileReport::default());
    assert!(issues(&pool).await.is_empty(), "no issue must be recorded");
}

/// Cancelled bookings are excluded from the snapshot: a cancelled booking
/// with no pointer is not a ghost, and its server event (no live booking
/// anymore) surfaces as an orphan instead.
#[tokio::test]
async fn cancelled_bookings_are_excluded() {
    let (mock, pool, cfg) = harness().await;
    let b1 = book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    models::cancel_booking(&pool, b1, "2026-12-07T08:05:00")
        .await
        .unwrap();
    mount_propfind(&mock, &["/dav/work/", "/dav/work/bookie-1@bookie.ics"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");
    assert_eq!(report.ghosts, 0, "a cancelled booking is never a ghost");
    assert_eq!(report.orphans, 1, "its event has no live booking anymore");
    let rows = issues(&pool).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "orphan");
    assert_eq!(rows[0].0, None);
}

/// Resolve semantics: each pass fully refreshes the table — an issue that
/// is no longer observed is deleted (fix the state, re-run).
#[tokio::test]
async fn second_pass_resolves_cleared_issues() {
    let (mock, pool, cfg) = harness().await;
    let b1 = book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_propfind(&mock, &["/dav/work/"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("first pass");
    assert_eq!(report.ghosts, 1);
    assert_eq!(issues(&pool).await.len(), 1);

    // Fix the state: the pointer now exists (the write landed).
    models::set_calendar_pointer(&pool, b1, "https://cal.example.com/x.ics", Some("etag"))
        .await
        .unwrap();
    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("second pass");
    assert_eq!(report, ReconcileReport::default());
    assert!(
        issues(&pool).await.is_empty(),
        "the cleared issue must be resolved on the next pass"
    );
}

/// A pass that ERRORS (network) deletes NOTHING — the previous state is
/// preserved (TM-P5-05r: a failed sweep must not erase prior findings).
#[tokio::test]
async fn propfind_failure_preserves_previous_issues() {
    let (mock, pool, cfg) = harness().await;
    book(&pool, "2026-12-08T10:00:00", "Alice", "alice@example.com").await;
    mount_propfind(&mock, &["/dav/work/"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("first pass");
    assert_eq!(report.ghosts, 1);
    let before = issues(&pool).await;
    assert_eq!(before.len(), 1);

    // Break the target: point the collection at a closed loopback port.
    sqlx::query("UPDATE calendars SET url = 'http://127.0.0.1:9/dead/'")
        .execute(&pool)
        .await
        .unwrap();
    let result = reconcile_once(&pool, &cfg, fixed_now()).await;
    assert!(result.is_err(), "the failed sweep must return an error");
    assert_eq!(
        issues(&pool).await,
        before,
        "a failed pass must preserve the previous issues"
    );
}

/// Detection-only proof (TM-P5-08r): across a pass with orphans present,
/// the wiremock server records ZERO mutating calls — only PROPFIND.
#[tokio::test]
async fn reconcile_never_mutates_the_server() {
    let (mock, pool, cfg) = harness().await;
    mount_propfind(&mock, &["/dav/work/", "/dav/work/bookie-9@bookie.ics"]).await;

    let _ = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");

    let requests = mock.received_requests().await.unwrap();
    assert!(!requests.is_empty(), "the PROPFIND must have been sent");
    for req in &requests {
        assert_eq!(
            req.method.as_str(),
            "PROPFIND",
            "reconcile must issue PROPFIND only, got {}",
            req.method
        );
    }
}

/// Disabled write-back (write_back_count != 1): the pass short-circuits
/// before any HTTP — zero requests recorded on the mock.
#[tokio::test]
async fn disabled_writeback_is_a_noop() {
    let mock = MockServer::start().await;
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    // A connection + calendar exist but write_back stays 0.
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, 'fixture-user', ?, 1, 1)",
    )
    .bind(mock.uri())
    .bind(bookie::crypto::encrypt_stored(b"fixture-secret").expect("synthetic CalDAV key required"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) \
         VALUES (1, ?, 'Fixture Cal', 0)",
    )
    .bind(format!("{}/dav/work/", mock.uri()))
    .execute(&pool)
    .await
    .unwrap();
    mount_propfind(&mock, &["/dav/work/", "/dav/work/bookie-9@bookie.ics"]).await;

    let report = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("disabled pass is a no-op");
    assert_eq!(report, ReconcileReport::default());
    let recorded = mock.received_requests().await;
    assert!(
        recorded.is_none_or(|r| r.is_empty()),
        "no HTTP request may be recorded when write-back is disabled"
    );
    assert!(issues(&pool).await.is_empty());
}

/// PII discipline (TM-P5-07r): issue rows carry uid + kind + a static
/// detail class only — no attendee names/emails, no server bodies.
#[tokio::test]
async fn issue_rows_carry_no_attendee_pii() {
    let (mock, pool, cfg) = harness().await;
    book(
        &pool,
        "2026-12-08T10:00:00",
        "Alice Secretname",
        "alice@secret.example",
    )
    .await;
    mount_propfind(&mock, &["/dav/work/"]).await;

    let _ = reconcile_once(&pool, &cfg, fixed_now())
        .await
        .expect("reconcile pass");

    let rows = issues(&pool).await;
    assert_eq!(rows.len(), 1);
    let blob = format!("{rows:?}");
    assert!(!blob.contains("Secretname"), "no attendee name in {blob}");
    assert!(
        !blob.contains("secret.example"),
        "no attendee email in {blob}"
    );
}
