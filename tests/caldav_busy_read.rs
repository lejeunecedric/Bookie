//! 02-03 Task 2 acceptance (CAL-02, CAL-03, BOOK-06): the real CaldavProvider
//! end-to-end through the production router — calendar-query REPORT against a
//! wiremock CalDAV fixture, DTSTART-anchored RRULE expansion, TTL busy_cache
//! read-through, and the D-13 strict-global fail-closed render path.
//!
//! Wiremock fixtures only — never real servers, never real credentials.
//! Fixed clock: 2026-12-07T08:00:00Z (Monday, 09:00 Europe/Paris CET);
//! window = 2026-12-06T23:00:00Z .. 2026-12-20T23:00:00Z; slots Mon–Fri
//! 09:00–17:00 Paris, 30-min events, 15-min increments.

mod common;

use std::sync::Arc;

use axum::Router;
use bookie::calendar::CalendarHealth;
use bookie::calendar::CalendarProvider as _;
use bookie::config::CaldavSection;
use bookie::db::{Store, models};
use bookie::secrets::SecretString;
use wiremock::matchers;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The provider's window range keys for the fixed clock (host zone Paris).
const WIN_FROM: &str = "2026-12-06T23:00:00Z";
const WIN_TO: &str = "2026-12-20T23:00:00Z";

/// Wrap raw iCalendar text in a 207 multistatus REPORT body. The ICS text
/// carries no XML special characters, so raw embedding is safe; the parser
/// unescapes entity content regardless.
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

fn ics(events: &[String]) -> String {
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//bookie fixture//EN\r\n");
    for e in events {
        s.push_str(e);
        s.push_str("\r\n");
    }
    s.push_str("END:VCALENDAR\r\n");
    s
}

fn event(uid: &str, lines: &[&str]) -> String {
    let mut s = String::from("BEGIN:VEVENT\r\n");
    s.push_str(&format!("UID:{uid}\r\n"));
    s.push_str("DTSTAMP:20261201T000000Z\r\n");
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    s.push_str("END:VEVENT\r\n");
    s
}

struct Harness {
    app: Router,
    store: Arc<Store>,
    mock: MockServer,
}

/// Seed one connection + one VEVENT calendar pointing at the mock, mount the
/// REPORT mock, and build a CaldavProvider on the production router.
async fn harness(report_status: u16, calendar_data: Option<&str>) -> Harness {
    let mock = MockServer::start().await;
    let cfg = common::test_runtime_config();
    let store = Arc::new(common::memory_store_seeded(&cfg).await);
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

    let mut builder = ResponseTemplate::new(report_status);
    if let Some(data) = calendar_data {
        builder = builder.set_body_string(multistatus(data));
    }
    Mock::given(matchers::method("REPORT"))
        .and(matchers::path("/dav/work/"))
        .respond_with(builder)
        .mount(&mock)
        .await;

    let provider = Arc::new(bookie::calendar::caldav::CaldavProvider::new(
        store.clone(),
        Arc::new(cfg.clone()),
    ));
    let app = common::router_with_calendar(store.clone(), Arc::new(cfg), provider);
    Harness { app, store, mock }
}

/// Seed a busy_cache row directly (bypassing the provider) with a chosen age.
async fn seed_cache_row(store: &Store, age: &str, json: &str) {
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         SELECT id, ?1, ?2, datetime('now', ?3), ?4 FROM calendars",
    )
    .bind(WIN_FROM)
    .bind(WIN_TO)
    .bind(age)
    .bind(json)
    .execute(store.pool())
    .await
    .unwrap();
}

fn slot_count(body: &str) -> usize {
    body.matches("class=\"slot\"").count()
}

#[tokio::test]
async fn happy_path_busy_removed_from_slots() {
    // Single event Tue 10:00–10:30Z = Paris 11:00–11:30, plus a weekly
    // series Tue 14:00–14:30Z = Paris 15:00–15:30 (COUNT=4).
    let single = event(
        "fixture-single@bookie.test",
        &[
            "DTSTART:20261208T100000Z",
            "DTEND:20261208T103000Z",
            "SUMMARY:Fixture blocked call",
        ],
    );
    let weekly = event(
        "fixture-weekly@bookie.test",
        &[
            "DTSTART:20261208T140000Z",
            "DTEND:20261208T143000Z",
            "RRULE:FREQ=WEEKLY;COUNT=4",
            "SUMMARY:Fixture weekly sync",
        ],
    );
    let h = harness(207, Some(&ics(&[single, weekly]))).await;

    // Tuesday 2026-12-08 in Europe/Paris.
    let (_, body) = common::get(&h.app, "/h/host/30min?day=2026-12-08").await;
    assert!(
        body.contains(">09:00</button>"),
        "free slots must render: {}",
        &body[..body.len().min(400)]
    );
    assert!(
        !body.contains(">11:00</button>"),
        "single-event busy must remove the slot"
    );
    assert!(
        !body.contains(">11:15</button>"),
        "single-event busy must remove the overlapping slot"
    );
    assert!(
        body.contains(">11:30</button>"),
        "the slot right after the busy block must stay"
    );
    assert!(
        !body.contains(">15:00</button>"),
        "RRULE expansion must remove the series slot"
    );
    assert!(
        !body.contains(">15:15</button>"),
        "RRULE expansion must remove the series slot"
    );
    assert!(
        body.contains(">15:30</button>"),
        "the slot right after the series block must stay"
    );
    assert!(slot_count(&body) > 0, "the page must still be bookable");
    let requests = h
        .mock
        .received_requests()
        .await
        .expect("request recording enabled");
    assert!(
        requests.iter().any(|request| {
            request.method.as_str() == "REPORT"
                && request.url.path() == "/dav/work/"
                && String::from_utf8_lossy(&request.body).contains("calendar-query")
        }),
        "expected a CalDAV calendar-query REPORT to the fixture"
    );

    // The busy_cache row carries the merged UTC pairs.
    let (json,): (String,) = sqlx::query_as("SELECT intervals_json FROM busy_cache")
        .fetch_one(h.store.pool())
        .await
        .unwrap();
    assert!(json.contains("2026-12-08T10:00:00Z") && json.contains("2026-12-08T10:30:00Z"));
    assert!(json.contains("2026-12-08T14:00:00Z") && json.contains("2026-12-08T14:30:00Z"));
    assert!(
        json.contains("2026-12-15T14:00:00Z"),
        "the in-window series occurrence must be cached"
    );
    assert!(
        !json.contains("2026-12-22"),
        "out-of-window occurrences must not leak into the cache"
    );
}

#[tokio::test]
async fn rrule_expansion_is_dtstart_anchored_no_phantom() {
    // The Cal.com #30195 shape: a Tuesday series must NOT create a phantom
    // Monday busy block when the query window starts on Monday.
    let weekly = event(
        "fixture-weekly@bookie.test",
        &[
            "DTSTART:20261208T140000Z",
            "DTEND:20261208T143000Z",
            "RRULE:FREQ=WEEKLY;COUNT=4",
        ],
    );
    let h = harness(207, Some(&ics(&[weekly]))).await;

    let (_, monday) = common::get(&h.app, "/h/host/30min?day=2026-12-07").await;
    assert!(
        monday.contains(">15:00</button>"),
        "no phantom busy on Monday — expansion anchors at the event DTSTART, \
         not the query range"
    );
    assert!(
        monday.contains(">09:00</button>") && monday.contains(">16:30</button>"),
        "Monday must render its full slot list"
    );
    // The same fixture on Tuesday DOES remove the series slot.
    let (_, tuesday) = common::get(&h.app, "/h/host/30min?day=2026-12-08").await;
    assert!(!tuesday.contains(">15:00</button>"));
}

#[tokio::test]
async fn transparent_and_cancelled_do_not_block() {
    // Wednesday 2026-12-09: TRANSPARENT at Paris 13:00, CANCELLED at Paris
    // 14:00, an opaque control at Paris 15:00.
    let transparent = event(
        "fixture-transparent@bookie.test",
        &[
            "DTSTART:20261209T120000Z",
            "DTEND:20261209T123000Z",
            "TRANSP:TRANSPARENT",
        ],
    );
    let cancelled = event(
        "fixture-cancelled@bookie.test",
        &[
            "DTSTART:20261209T130000Z",
            "DTEND:20261209T133000Z",
            "STATUS:CANCELLED",
        ],
    );
    let control = event(
        "fixture-control@bookie.test",
        &["DTSTART:20261209T140000Z", "DTEND:20261209T143000Z"],
    );
    let h = harness(207, Some(&ics(&[transparent, cancelled, control]))).await;

    let (_, body) = common::get(&h.app, "/h/host/30min?day=2026-12-09").await;
    assert!(
        body.contains(">13:00</button>"),
        "TRANSP:TRANSPARENT must not block"
    );
    assert!(
        body.contains(">14:00</button>"),
        "STATUS:CANCELLED must not block"
    );
    assert!(
        !body.contains(">15:00</button>"),
        "the opaque control event must block"
    );
}

#[tokio::test]
async fn unreachable_plus_expired_cache_renders_zero_slots() {
    // D-13 strict global fail-closed: REPORT 500 + a cache row older than
    // the TTL must render the whole page with zero slots.
    let h = harness(500, None).await;
    seed_cache_row(
        &h.store,
        "-600 seconds",
        r#"[["2026-12-08T10:00:00Z","2026-12-08T10:30:00Z"]]"#,
    )
    .await;

    let (_, body) = common::get(&h.app, "/h/host/30min").await;
    assert_eq!(
        slot_count(&body),
        0,
        "fail-closed: zero slot buttons (TM-P2-09)"
    );
    assert_eq!(
        body.matches("is-disabled").count(),
        14,
        "fail-closed: every day of the strip disabled"
    );
    assert!(
        body.contains("day-strip"),
        "the day strip renders in the fail-closed state"
    );
    assert!(
        body.contains("Calendar temporarily unavailable — no slots can be shown right now. Please try again shortly."),
        "the 02-05 unreachable banner renders (D-14)"
    );
    let requests = h.mock.received_requests().await.unwrap();
    assert!(
        requests.iter().any(|r| r.method.as_str() == "REPORT"
            && r.url.path() == "/dav/work/"
            && String::from_utf8_lossy(&r.body).contains("calendar-query")),
        "expired cache must trigger REPORT against the failing fixture"
    );
    // last_error persists the variant name only (TM-P2-11).
    let (last_error,): (Option<String>,) =
        sqlx::query_as("SELECT last_error FROM calendar_connections")
            .fetch_one(h.store.pool())
            .await
            .unwrap();
    assert_eq!(last_error.as_deref(), Some("network"));
}

#[tokio::test]
async fn unreachable_plus_fresh_cache_serves_cached_intervals() {
    // PD-9: a fresh cache row within TTL is the ONLY path that serves
    // intervals while a provider is down.
    let h = harness(500, None).await;
    seed_cache_row(
        &h.store,
        "0 seconds",
        r#"[["2026-12-08T10:00:00Z","2026-12-08T10:30:00Z"]]"#,
    )
    .await;

    let (_, body) = common::get(&h.app, "/h/host/30min?day=2026-12-08").await;
    assert!(
        slot_count(&body) > 0,
        "fresh cache keeps the page open (PD-9)"
    );
    assert!(
        body.contains(">09:00</button>"),
        "fresh cache keeps the page open (PD-9)"
    );
    assert!(
        !body.contains(">11:00</button>"),
        "the cached busy interval is served"
    );
    assert!(body.contains("day-strip"));
    assert!(
        h.mock.received_requests().await.unwrap().is_empty(),
        "fresh cache must avoid network requests"
    );
    // A cache hit performs no fetch → no failure recorded.
    let (last_error,): (Option<String>,) =
        sqlx::query_as("SELECT last_error FROM calendar_connections")
            .fetch_one(h.store.pool())
            .await
            .unwrap();
    assert_eq!(
        last_error, None,
        "a cache hit must not mark the connection failed"
    );
}

#[tokio::test]
async fn unparseable_event_fails_closed_window_busy() {
    // PD-12: unparseable calendar-data blocks the whole window — a missing
    // event is time that looks free. (No XML-special characters: the
    // multistatus wrapper itself must parse; the ICS inside is the garbage.)
    let h = harness(207, Some("GARBAGE ]{[[ NOT AN ICS FILE AT ALL !!!")).await;

    let (_, body) = common::get(&h.app, "/h/host/30min").await;
    assert_eq!(
        slot_count(&body),
        0,
        "PD-12: unparseable calendar-data blocks the whole window"
    );
    // 02-05: the whole window is busy (PD-12) with honest health — the
    // fully-booked state renders, not the generic empty copy.
    assert!(body.contains("Fully booked"));
    let requests = h.mock.received_requests().await.unwrap();
    assert!(
        requests.iter().any(|r| r.method.as_str() == "REPORT"
            && r.url.path() == "/dav/work/"
            && String::from_utf8_lossy(&r.body).contains("calendar-query")),
        "malformed data must come from the fixture REPORT"
    );

    // The whole-window pair is cached; the connection is marked healthy
    // (the fetch itself succeeded).
    let (json,): (String,) = sqlx::query_as("SELECT intervals_json FROM busy_cache")
        .fetch_one(h.store.pool())
        .await
        .unwrap();
    assert!(json.contains(WIN_FROM) && json.contains(WIN_TO));
    let (last_sync, last_error): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT last_sync_at, last_error FROM calendar_connections")
            .fetch_one(h.store.pool())
            .await
            .unwrap();
    assert!(
        last_sync.is_some(),
        "a successful (if unparseable) fetch stamps last_sync_at"
    );
    assert_eq!(last_error, None);
}

#[tokio::test]
async fn calendarless_config_keeps_phase1_behavior() {
    // Green-state guarantee: no [[caldav]] entries → the boot swap keeps the
    // Phase 1 NoopProvider, and even a CaldavProvider over an empty
    // busy-calendar set stays Healthy/empty.
    let cfg = common::test_runtime_config();
    assert!(
        cfg.caldav.is_empty(),
        "the shared test config is calendar-less"
    );
    let store = common::memory_store_seeded(&cfg).await;
    let provider = bookie::boot_provider(Arc::new(store), Arc::new(cfg.clone()));

    // CaldavProvider over zero busy calendars: empty + Healthy.
    let caldav = bookie::calendar::caldav::CaldavProvider::new(
        Arc::new(common::memory_store_seeded(&cfg).await),
        Arc::new(cfg.clone()),
    );
    let from = chrono::DateTime::parse_from_rfc3339(WIN_FROM)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let to = chrono::DateTime::parse_from_rfc3339(WIN_TO)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let read = caldav
        .busy_read(from, to)
        .await
        .expect("empty set never fails");
    assert!(read.intervals.is_empty());
    assert_eq!(read.health, CalendarHealth::Healthy);

    // The rendered page is byte-identical to the Phase 1 NoopProvider page.
    let app = common::router_with_calendar(
        Arc::new(common::memory_store_seeded(&cfg).await),
        Arc::new(cfg.clone()),
        provider,
    );
    let phase1 = common::router_for(common::memory_store_seeded(&cfg).await, cfg);
    let (_, body_provider) = common::get(&app, "/h/host/30min").await;
    let (_, body_phase1) = common::get(&phase1, "/h/host/30min").await;
    assert_eq!(
        body_provider, body_phase1,
        "calendar-less config must render the Phase 1 page byte-for-byte"
    );
    assert!(
        body_provider.contains("class=\"slot\""),
        "the Phase 1 page must still show slots"
    );
}

/// 02-VERIFICATION Gap 1 (boot-discovery fail-open): an ENABLED connection
/// with ZERO seeded calendars — the exact state a failed boot discovery
/// leaves behind — must fail closed: Unreachable health, zero slots, and
/// the unreachable banner. It must NOT render the fully-open Phase 1 page.
#[tokio::test]
async fn enabled_connection_with_zero_calendars_fails_closed() {
    let cfg = common::test_runtime_config();
    let store = Arc::new(common::memory_store_seeded(&cfg).await);
    let conn = CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "fixture-user".into(),
        password: SecretString::new("fixture-secret".into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&conn))
        .await
        .unwrap();
    // NOTE: no `seed_calendars_for_connection` — this is exactly the
    // post-boot-discovery-failure state (connection row, zero calendars).

    // Provider level: the health verdict must be Unreachable, not Healthy.
    let provider = Arc::new(bookie::calendar::caldav::CaldavProvider::new(
        store.clone(),
        Arc::new(cfg.clone()),
    ));
    let from = chrono::DateTime::parse_from_rfc3339(WIN_FROM)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let to = chrono::DateTime::parse_from_rfc3339(WIN_TO)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let read = provider
        .busy_read(from, to)
        .await
        .expect("a health verdict, never an error");
    assert!(read.intervals.is_empty());
    assert!(
        matches!(read.health, CalendarHealth::Unreachable { .. }),
        "enabled connection with zero calendars must fail closed (Gap 1), got {:?}",
        read.health
    );

    // Render level: zero slots + the unreachable banner — the gap's
    // user-visible symptom was a fully-open page with no banner.
    let app = common::router_with_calendar(store.clone(), Arc::new(cfg), provider);
    let (_, body) = common::get(&app, "/h/host/30min").await;
    assert_eq!(
        slot_count(&body),
        0,
        "Gap 1: zero slots when a configured connection seeded no calendars"
    );
    assert!(
        body.contains("Calendar temporarily unavailable"),
        "the unreachable banner must render"
    );
}

/// Gap 1 boundary: an enabled connection whose calendars were ALL dropped
/// by the D-12 exclusion list (check_busy = 0) is an intentional opt-out,
/// NOT a discovery failure — it keeps the Healthy/empty green state.
#[tokio::test]
async fn fully_excluded_calendars_stay_healthy_not_unreachable() {
    let cfg = common::test_runtime_config();
    let store = common::memory_store_seeded(&cfg).await;
    let conn = CaldavSection {
        url: "https://caldav.example.com/dav/".into(),
        username: "fixture-user".into(),
        password: SecretString::new("fixture-secret".into()),
        allow_private: false,
        exclude_calendars: vec!["Work".to_string()],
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
            "https://caldav.example.com/dav/work/".to_string(),
            Some("Work".to_string()),
        )],
        &["Work".to_string()],
    )
    .await
    .unwrap();

    let provider = bookie::calendar::caldav::CaldavProvider::new(Arc::new(store), Arc::new(cfg));
    let from = chrono::DateTime::parse_from_rfc3339(WIN_FROM)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let to = chrono::DateTime::parse_from_rfc3339(WIN_TO)
        .unwrap()
        .with_timezone(&chrono::Utc);
    let read = provider
        .busy_read(from, to)
        .await
        .expect("an intentional opt-out never fails");
    assert!(read.intervals.is_empty());
    assert_eq!(
        read.health,
        CalendarHealth::Healthy,
        "all calendars excluded by D-12 is an opt-out, not a discovery failure"
    );
}
