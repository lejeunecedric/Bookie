//! 02-04 Task 2 acceptance: provider resilience — single-flight dedup
//! (PD-16), the per-connection ≥1 s request floor, Retry-After + persisted
//! backoff (PD-14: `backoff_until` / `consecutive_failures`, the migration
//! 0005 columns 02-01 owns and this plan consumes), the 5-failure stop, and
//! the free-busy opportunistic fast path (PD-15: sticky
//! `free_busy_supported` capability flag + hand-parsed VFREEBUSY).
//!
//! Wiremock fixtures only — never real servers, never real credentials.
//! The provider is driven directly via `busy_read` (no router): these tests
//! are about provider behavior, not the render path.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bookie::calendar::Interval;
use bookie::calendar::caldav::CaldavProvider;
use bookie::calendar::{CalendarHealth, CalendarProvider as _};
use bookie::config::CaldavSection;
use bookie::db::{Store, models};
use bookie::secrets::SecretString;
use chrono::{DateTime, Utc};
use wiremock::matchers;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Window 1 range keys (match the provider's cache keys) + a disjoint window 2.
const WIN_FROM: &str = "2026-12-06T23:00:00Z";
const WIN_TO: &str = "2026-12-20T23:00:00Z";
const WIN2_FROM: &str = "2026-12-21T23:00:00Z";
const WIN2_TO: &str = "2027-01-04T23:00:00Z";

/// Request-body needles that distinguish the two REPORT shapes.
const CQ: &str = "calendar-query";
const FB: &str = "free-busy-query";

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

/// One busy VEVENT: 2026-12-08 09:00–09:30 Paris (= 08:00–08:30Z, CET).
fn one_event_ics() -> String {
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//bookie fixture//EN\r\n");
    s.push_str("BEGIN:VEVENT\r\nUID:res-1@bookie.test\r\nDTSTAMP:20261201T000000Z\r\n");
    s.push_str("DTSTART;TZID=Europe/Paris:20261208T090000\r\n");
    s.push_str("DTEND;TZID=Europe/Paris:20261208T093000\r\n");
    s.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");
    s
}

/// Wrap raw iCalendar text in a 207 multistatus REPORT body (the 02-03 idiom).
fn multistatus(calendar_data: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/dav/work/</d:href>
    <d:propstat>
      <d:prop>
        <d:getetag>W/"fixture-etag"</d:getetag>
        <c:calendar-data>{calendar_data}</c:calendar-data>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#
    )
}

fn cq_mock() -> Mock {
    Mock::given(matchers::method("REPORT"))
        .and(matchers::path("/dav/work/"))
        .and(matchers::body_string_contains(CQ))
        .respond_with(ResponseTemplate::new(207).set_body_string(multistatus(&one_event_ics())))
}

fn fb_mock(status: u16, body: &str) -> Mock {
    Mock::given(matchers::method("REPORT"))
        .and(matchers::path("/dav/work/"))
        .and(matchers::body_string_contains(FB))
        .respond_with(ResponseTemplate::new(status).set_body_string(body.to_string()))
}

struct Fix {
    provider: Arc<CaldavProvider>,
    store: Arc<Store>,
    conn_id: i64,
    mock: MockServer,
}

/// Seed one connection + one VEVENT calendar pointing at the mock, mount the
/// given mocks, and build a provider over a memory store (the 02-03 harness
/// idiom, minus the router — these tests drive `busy_read` directly).
async fn harness(mocks: Vec<Mock>) -> Fix {
    let mock = MockServer::start().await;
    let cfg = common::test_runtime_config();
    let store = Arc::new(common::memory_store_seeded(&cfg).await);
    let conn_id = seed_connection(&store, &mock).await;
    for m in mocks {
        m.mount(&mock).await;
    }
    let provider = Arc::new(CaldavProvider::new(store.clone(), Arc::new(cfg)));
    Fix {
        provider,
        store,
        conn_id,
        mock,
    }
}

/// Seed the fixture connection + calendar; returns the connection id.
async fn seed_connection(store: &Store, mock: &MockServer) -> i64 {
    let conn = CaldavSection {
        url: mock.uri(),
        username: "fixture-user".into(),
        password: SecretString::new("fixture-secret".into()),
        // Loopback fixture host: wiremock binds 127.0.0.1, which the SSRF
        // blocklist rejects unless opted in (02-02 environment note).
        allow_private: true,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&conn))
        .await
        .unwrap();
    let (conn_id,): (i64,) =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE username = ?")
            .bind("fixture-user")
            .fetch_one(store.pool())
            .await
            .unwrap();
    models::seed_calendars_for_connection(
        store.pool(),
        conn_id,
        &[(
            format!("{}/dav/work/", mock.uri()),
            Some("Work".to_string()),
        )],
        &[],
    )
    .await
    .unwrap();
    conn_id
}

/// Count the provider requests whose body carries `needle` (the two REPORT
/// shapes are distinguishable by their report name).
async fn count_requests(mock: &MockServer, needle: &str) -> usize {
    mock.received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| String::from_utf8_lossy(&r.body).contains(needle))
        .count()
}

async fn resilience(store: &Store, conn_id: i64) -> models::ConnectionResilience {
    models::connection_resilience(store.pool(), conn_id)
        .await
        .unwrap()
        .unwrap()
}

/// Clear ONLY the persisted backoff window — simulating window expiry
/// between test attempts. The gate itself is asserted separately by
/// `retry_after_honored` and `backoff_persisted_across_restart`.
async fn clear_backoff(store: &Store, conn_id: i64) {
    sqlx::query("UPDATE calendar_connections SET backoff_until = NULL WHERE id = ?")
        .bind(conn_id)
        .execute(store.pool())
        .await
        .unwrap();
}

async fn last_error(store: &Store, conn_id: i64) -> Option<String> {
    let (value,): (Option<String>,) =
        sqlx::query_as("SELECT last_error FROM calendar_connections WHERE id = ?")
            .bind(conn_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    value
}

// ── PD-16: single-flight dedup ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_pageviews_fire_single_report() {
    let fix = harness(vec![cq_mock()]).await;
    // Isolate the backoff path: no free-busy probe noise in the counts.
    models::set_free_busy_supported(fix.store.pool(), fix.conn_id, Some(false))
        .await
        .unwrap();

    let from = utc(WIN_FROM);
    let to = utc(WIN_TO);
    let mut tasks = Vec::new();
    for _ in 0..10 {
        let p = fix.provider.clone();
        tasks.push(tokio::spawn(async move { p.busy_read(from, to).await }));
    }
    let mut first: Option<bookie::calendar::BusyRead> = None;
    for t in tasks {
        let read = t.await.unwrap().unwrap();
        assert!(matches!(read.health, CalendarHealth::Healthy));
        match &first {
            Some(f) => assert_eq!(f.intervals, read.intervals),
            None => first = Some(read),
        }
    }
    assert_eq!(
        count_requests(&fix.mock, CQ).await,
        1,
        "10 concurrent pageviews on one (connection, window) must fire exactly one REPORT (PD-16)"
    );
    assert!(!first.unwrap().intervals.is_empty());
}

// ── PD-14: request floor + Retry-After + persisted backoff ───────────────

#[tokio::test]
async fn request_floor_enforced() {
    let fix = harness(vec![cq_mock()]).await;
    models::set_free_busy_supported(fix.store.pool(), fix.conn_id, Some(false))
        .await
        .unwrap();
    let from = utc(WIN_FROM);
    let to = utc(WIN_TO);

    // Refresh 1: cache miss → REPORT.
    let t0 = Instant::now();
    let r1 = fix.provider.busy_read(from, to).await.unwrap();
    assert_eq!(count_requests(&fix.mock, CQ).await, 1);

    // Refresh 2 (same window, <1 s later): served from cache — no REPORT.
    let r2 = fix.provider.busy_read(from, to).await.unwrap();
    assert_eq!(
        count_requests(&fix.mock, CQ).await,
        1,
        "a fresh cache hit must not touch the provider"
    );
    assert_eq!(r1.intervals, r2.intervals);

    // Refresh 3 (disjoint window → cache miss): the per-connection ≥1 s
    // floor delays the second REPORT to ≥1 s after the first.
    let _r3 = fix
        .provider
        .busy_read(utc(WIN2_FROM), utc(WIN2_TO))
        .await
        .unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(count_requests(&fix.mock, CQ).await, 2);
    assert!(
        elapsed >= Duration::from_millis(900),
        "request floor not honored: {elapsed:?}"
    );
}

#[tokio::test]
async fn retry_after_honored() {
    let fix = harness(vec![
        Mock::given(matchers::method("REPORT"))
            .and(matchers::path("/dav/work/"))
            .and(matchers::body_string_contains(CQ))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "2")
                    .set_body_string("slow down"),
            ),
    ])
    .await;
    models::set_free_busy_supported(fix.store.pool(), fix.conn_id, Some(false))
        .await
        .unwrap();

    let read = fix
        .provider
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    // Fail closed: no cache → Unreachable (D-13), last_error recorded.
    assert!(matches!(read.health, CalendarHealth::Unreachable { .. }));
    assert_eq!(
        last_error(&fix.store, fix.conn_id).await.as_deref(),
        Some("rate_limited")
    );

    let res = resilience(&fix.store, fix.conn_id).await;
    assert_eq!(res.consecutive_failures, 1);
    // Retry-After: 2 → backoff_until ≈ now+2 s (exact — the RA path has no
    // jitter; the jitter applies to the computed exponential delay only).
    let until = DateTime::parse_from_rfc3339(res.backoff_until.as_deref().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let now = Utc::now();
    assert!(
        until > now + chrono::Duration::seconds(1),
        "backoff must honor Retry-After: 2, got {until}"
    );
    assert!(until < now + chrono::Duration::seconds(10));

    // The next attempt inside the window: the gate blocks — no new REPORT.
    let _ = fix
        .provider
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert_eq!(
        count_requests(&fix.mock, CQ).await,
        1,
        "the provider must not be retried before Retry-After expires"
    );
}

#[tokio::test]
async fn backoff_persisted_across_restart() {
    let dir = common::temp_dir("resilience-restart");
    let db_path = dir.join("bookie.db");
    let mock = MockServer::start().await;
    let store = Arc::new(Store::connect(&db_path).await.unwrap());
    let conn_id = seed_connection(&store, &mock).await;
    models::set_free_busy_supported(store.pool(), conn_id, Some(false))
        .await
        .unwrap();
    // A working mock — the gate must keep it from ever being hit.
    cq_mock().mount(&mock).await;
    // Persist a backoff window + failure counter (PD-14) + a last_error.
    let until = (Utc::now() + chrono::Duration::hours(1))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    models::set_connection_backoff(store.pool(), conn_id, Some(&until), 3)
        .await
        .unwrap();
    sqlx::query("UPDATE calendar_connections SET last_error = 'network' WHERE id = ?")
        .bind(conn_id)
        .execute(store.pool())
        .await
        .unwrap();

    // Provider A: the gate is active → the provider is skipped entirely.
    let provider_a = CaldavProvider::new(store.clone(), Arc::new(common::test_runtime_config()));
    let read = provider_a
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert!(matches!(read.health, CalendarHealth::Unreachable { .. }));
    assert_eq!(
        count_requests(&mock, CQ).await,
        0,
        "a persisted backoff window must skip the provider"
    );

    // Restart: reopen the store, fresh provider — persisted state survives.
    drop(provider_a);
    drop(store);
    let store2 = Arc::new(Store::connect(&db_path).await.unwrap());
    let provider_b = CaldavProvider::new(store2.clone(), Arc::new(common::test_runtime_config()));
    let _read_b = provider_b
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert_eq!(
        count_requests(&mock, CQ).await,
        0,
        "a restart must not re-ramp instantly (PD-14)"
    );
    let res = models::connection_resilience(store2.pool(), conn_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        res.consecutive_failures, 3,
        "the counter must survive restart"
    );
    assert!(res.backoff_until.is_some());
    assert_eq!(
        last_error(&store2, conn_id).await.as_deref(),
        Some("network"),
        "last_error stays set for the dashboard"
    );
}

#[tokio::test]
async fn five_failures_stop_and_surface_last_error() {
    let fix = harness(vec![
        Mock::given(matchers::method("REPORT"))
            .and(matchers::path("/dav/work/"))
            .and(matchers::body_string_contains(CQ))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom")),
    ])
    .await;
    models::set_free_busy_supported(fix.store.pool(), fix.conn_id, Some(false))
        .await
        .unwrap();
    let from = utc(WIN_FROM);
    let to = utc(WIN_TO);

    // Five consecutive 500s. Each attempt clears the persisted backoff window
    // first (simulating window expiry); the ~1 s request floor spaces them.
    for i in 1..=5i64 {
        clear_backoff(&fix.store, fix.conn_id).await;
        let read = fix.provider.busy_read(from, to).await.unwrap();
        assert!(matches!(read.health, CalendarHealth::Unreachable { .. }));
        let res = resilience(&fix.store, fix.conn_id).await;
        assert_eq!(res.consecutive_failures, i, "failure {i} not counted");
    }
    let res = resilience(&fix.store, fix.conn_id).await;
    assert_eq!(res.consecutive_failures, 5);
    assert!(
        res.backoff_until.is_some(),
        "the 5-failure stop must persist a backoff window"
    );
    assert_eq!(
        last_error(&fix.store, fix.conn_id).await.as_deref(),
        Some("network")
    );

    // The stop: no further provider calls until the window expires, and the
    // gated refresh does not touch the counter.
    let _ = fix.provider.busy_read(from, to).await.unwrap();
    assert_eq!(
        count_requests(&fix.mock, CQ).await,
        5,
        "five consecutive failures must halt provider calls"
    );
    let res2 = resilience(&fix.store, fix.conn_id).await;
    assert_eq!(res2.consecutive_failures, 5);
}

// ── PD-15: free-busy opportunistic fast path ─────────────────────────────

#[tokio::test]
async fn freebusy_200_uses_fast_path_then_cached_flag() {
    let vfb_ok = include_str!("fixtures/caldav/vfreebusy_ok.ics");
    let fix = harness(vec![fb_mock(200, vfb_ok), cq_mock()]).await;
    // Flag stays NULL (unprobed) — the first refresh probes.

    let read1 = fix
        .provider
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert!(matches!(read1.health, CalendarHealth::Healthy));
    // The probe's VFREEBUSY served window 1 (both periods inside the window).
    assert_eq!(
        read1.intervals,
        vec![
            Interval::new(utc("2026-12-08T10:00:00Z"), utc("2026-12-08T10:30:00Z")),
            Interval::new(utc("2026-12-09T14:00:00Z"), utc("2026-12-09T14:30:00Z")),
        ]
    );
    assert_eq!(count_requests(&fix.mock, FB).await, 1);
    assert_eq!(
        count_requests(&fix.mock, CQ).await,
        0,
        "a working fast path must not fall through to calendar-query"
    );
    assert_eq!(
        resilience(&fix.store, fix.conn_id)
            .await
            .free_busy_supported,
        Some(true),
        "the capability must persist"
    );

    // Window 2 (cache miss): the cached flag goes straight to VFREEBUSY.
    let _read2 = fix
        .provider
        .busy_read(utc(WIN2_FROM), utc(WIN2_TO))
        .await
        .unwrap();
    assert_eq!(count_requests(&fix.mock, FB).await, 2);
    assert_eq!(count_requests(&fix.mock, CQ).await, 0);
}

#[tokio::test]
async fn freebusy_400_marks_unsupported_and_falls_back_to_calendar_query() {
    let fix = harness(vec![fb_mock(400, "bad request"), cq_mock()]).await;
    // Flag stays NULL (unprobed).

    let read1 = fix
        .provider
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert!(
        matches!(read1.health, CalendarHealth::Healthy),
        "fast-path absence must NEVER produce Unreachable (research §1.3)"
    );
    assert!(
        !read1.intervals.is_empty(),
        "the calendar-query fallback must serve the event"
    );
    assert_eq!(
        resilience(&fix.store, fix.conn_id)
            .await
            .free_busy_supported,
        Some(false),
        "a 4xx must stick the capability flag to 0"
    );
    assert_eq!(count_requests(&fix.mock, FB).await, 1);
    assert_eq!(count_requests(&fix.mock, CQ).await, 1);

    // Sticky: window 2 goes straight to calendar-query — no re-probe.
    let _read2 = fix
        .provider
        .busy_read(utc(WIN2_FROM), utc(WIN2_TO))
        .await
        .unwrap();
    assert_eq!(count_requests(&fix.mock, FB).await, 1);
    assert_eq!(count_requests(&fix.mock, CQ).await, 2);
}

#[tokio::test]
async fn vfreebusy_malformed_falls_back_not_trusted() {
    let vfb_bad = include_str!("fixtures/caldav/vfreebusy_malformed.ics");
    let fix = harness(vec![fb_mock(200, vfb_bad), cq_mock()]).await;

    let read = fix
        .provider
        .busy_read(utc(WIN_FROM), utc(WIN_TO))
        .await
        .unwrap();
    assert!(matches!(read.health, CalendarHealth::Healthy));
    // The malformed VFREEBUSY is NOT trusted: the calendar-query event serves.
    assert_eq!(
        read.intervals,
        vec![Interval::new(
            utc("2026-12-08T08:00:00Z"),
            utc("2026-12-08T08:30:00Z")
        )]
    );
    assert_eq!(
        resilience(&fix.store, fix.conn_id)
            .await
            .free_busy_supported,
        Some(false),
        "a malformed VFREEBUSY must not stick the flag to 1"
    );
    assert_eq!(count_requests(&fix.mock, FB).await, 1);
    assert_eq!(count_requests(&fix.mock, CQ).await, 1);
}
