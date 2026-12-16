//! 02-05 Task 2 acceptance (BOOK-06, D-13/D-14, 02-UI-SPEC): the three
//! distinct no-slot states render distinctly — calendar-unreachable (exact
//! banner + role="status" + zero slots), fully-booked (neutral copy +
//! nudge), rules-excluded (neutral copy + derivable reason) — and the
//! day strip carries reason hints. Router-level tests with the canned
//! FakeProvider (tests/common) — engine and provider layers untouched.
//!
//! Fixtures only — never real servers, never real credentials.

mod common;

use std::sync::Arc;

use bookie::config::{CaldavSection, DateOverrideRaw, resolve};
use bookie::db::models;
use bookie::secrets::SecretString;
use common::{
    FakeProvider, get, memory_store_seeded, router_for, router_with_calendar, test_file_config,
    test_runtime_config,
};

/// UI-SPEC §1 banner copy — EXACT string (TM-P2-19: test-asserted).
const BANNER: &str = "Calendar temporarily unavailable — no slots can be shown right now. \
                      Please try again shortly.";

fn slot_count(body: &str) -> usize {
    body.matches("class=\"slot\"").count()
}

fn chip_count(body: &str) -> usize {
    body.matches("class=\"day ").count() + body.matches("class=\"day\"").count()
}

// ── State 1: calendar unreachable (D-13 fail-closed + D-14 banner) ───────

#[tokio::test]
async fn unreachable_state_renders_exactly_zero_slots_and_status_banner() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_with_calendar(
        Arc::new(store),
        Arc::new(cfg),
        Arc::new(FakeProvider::unreachable()),
    );

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, 200);
    // UI-SPEC §1: exact banner copy, role="status" — informative, NOT an
    // alert (UI-SPEC accessibility invariants).
    assert!(
        body.contains(BANNER),
        "the exact UI-SPEC §1 banner copy must render"
    );
    assert!(
        body.contains("role=\"status\""),
        "the banner uses role=status, never role=alert"
    );
    assert!(
        !body.contains("role=\"alert\""),
        "the unreachable banner is NOT an alert"
    );
    // D-13 fail-closed: exactly zero slot buttons, every day disabled.
    assert_eq!(
        slot_count(&body),
        0,
        "D-13: unreachable renders exactly zero slots"
    );
    assert_eq!(
        body.matches("is-disabled").count(),
        14,
        "every day of the strip is disabled"
    );
    assert_eq!(chip_count(&body), 14, "the strip itself still renders");
}

// ── State 2: fully booked (reachable + busy — never the banner) ──────────

#[tokio::test]
async fn reachable_busy_day_never_shows_unreachable_banner() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_with_calendar(
        Arc::new(store),
        Arc::new(cfg),
        Arc::new(FakeProvider::monday_busy()),
    );

    // Monday is fully booked (busy across the whole CET day).
    let (_, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert!(
        body.contains("Try another day on the strip, or a different event type."),
        "the busy day renders the fully-booked state"
    );
    assert!(
        !body.contains(BANNER),
        "reachable-busy NEVER shows the unreachable banner (UI-SPEC invariant)"
    );
    assert_eq!(slot_count(&body), 0, "the busy day has no slots");

    // Tuesday is untouched — the busy fixture is day-scoped. (The strip's
    // Monday chip carries a "Fully booked" title hint, so the negative
    // check targets the panel-specific nudge copy, not the bare phrase.)
    let (_, tuesday) = get(&app, "/h/host/30min?day=2026-12-08").await;
    assert!(
        tuesday.contains(">09:00</button>"),
        "the adjacent day still books normally"
    );
    assert!(
        !tuesday.contains("Try another day on the strip, or a different event type."),
        "the adjacent day is not fully booked"
    );
}

#[tokio::test]
async fn fully_booked_neutral_copy() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_with_calendar(
        Arc::new(store),
        Arc::new(cfg),
        Arc::new(FakeProvider::all_busy()),
    );

    let (_, body) = get(&app, "/h/host/30min").await;
    // UI-SPEC §2: neutral empty state (panel heading, not just the strip
    // chip hint) + nudge to other days/event types.
    assert!(body.contains("<h2 class=\"group\" tabindex=\"-1\">Fully booked</h2>"));
    assert!(
        body.contains("Try another day on the strip, or a different event type."),
        "the fully-booked nudge renders"
    );
    assert!(!body.contains(BANNER), "busy is not unreachable");
    assert_eq!(slot_count(&body), 0);
}

// ── State 3: rules-exclude (neutral copy + derivable reason) ─────────────

#[tokio::test]
async fn rules_excluded_day_shows_reason_copy() {
    // (a) BlockedDay — a blocked override closes Wed 2026-12-09.
    let mut cfg = test_file_config();
    cfg.availability.date_overrides.push(DateOverrideRaw {
        date: "2026-12-09".into(),
        kind: "blocked".into(),
        start: None,
        end: None,
    });
    let rc = resolve(cfg).expect("config resolves");
    let store = memory_store_seeded(&rc).await;
    let app = router_for(store, rc);
    let (_, body) = get(&app, "/h/host/30min?day=2026-12-09").await;
    assert!(body.contains("No availability"));
    assert!(body.contains("Day blocked"));

    // (b) OutsideHours — Saturday has no weekly hours.
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);
    let (_, body) = get(&app, "/h/host/30min?day=2026-12-12").await;
    assert!(body.contains("No availability"));
    assert!(body.contains("Outside your available hours"));

    // (c) MinNotice — a huge advance window pushes every candidate out.
    let mut cfg = test_file_config();
    cfg.event_types[0].min_notice_min = 100_000;
    let rc = resolve(cfg).expect("config resolves");
    let store = memory_store_seeded(&rc).await;
    let app = router_for(store, rc);
    let (_, body) = get(&app, "/h/host/30min").await;
    assert!(body.contains("No availability"));
    assert!(body.contains("Booked out of advance window"));

    // (d) BookingWindow — 3 days: today+4 is out, today+3 still books.
    let mut cfg = test_file_config();
    cfg.event_types[0].booking_window_days = 3;
    let rc = resolve(cfg).expect("config resolves");
    let store = memory_store_seeded(&rc).await;
    let app = router_for(store, rc);
    let (_, body) = get(&app, "/h/host/30min?day=2026-12-11").await;
    assert!(body.contains("No availability"));
    assert!(body.contains("Outside the booking window"));
    let (_, inside) = get(&app, "/h/host/30min?day=2026-12-10").await;
    assert!(
        inside.contains(">09:00</button>"),
        "today+3 is still bookable (boundary inclusive)"
    );
}

// ── Day strip: reason hints on disabled chips (UI-SPEC day-strip) ────────

#[tokio::test]
async fn day_strip_title_hints_present() {
    let mut cfg = test_file_config();
    cfg.availability.date_overrides.push(DateOverrideRaw {
        date: "2026-12-09".into(),
        kind: "blocked".into(),
        start: None,
        end: None,
    });
    let rc = resolve(cfg).expect("config resolves");
    let store = memory_store_seeded(&rc).await;
    let app = router_for(store, rc);

    let (_, body) = get(&app, "/h/host/30min").await;
    // Disabled days carry the derivable reason as title + aria-label.
    assert!(
        body.contains("title=\"Day blocked\""),
        "the blocked day chip carries its reason hint"
    );
    assert!(
        body.contains("title=\"Outside your available hours\""),
        "weekend chips (no weekly hours) carry their reason hint"
    );
    assert!(
        body.contains("aria-label=\"Wed 9 Dec — Day blocked\""),
        "the hint is also the chip's accessible name"
    );
}

// ── Self-heal poll (UI-SPEC §1 recovery) ──────────────────────────────────

#[tokio::test]
async fn self_heal_poll_fires_on_unreachable_fragment() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_with_calendar(
        Arc::new(store),
        Arc::new(cfg),
        Arc::new(FakeProvider::unreachable()),
    );

    // The unreachable FRAGMENT carries the 60 s self-heal poll.
    let (_, frag) = get(&app, "/h/host/30min/slots").await;
    assert!(frag.contains("role=\"status\""));
    assert!(frag.contains(BANNER));
    assert!(
        frag.contains("hx-trigger=\"every 60s\""),
        "the self-heal poll is present on the unreachable fragment"
    );
    assert!(frag.contains("hx-get=\"/h/host/30min/slots\""));

    // Healthy renders never carry the poll or the banner.
    let cfg2 = test_runtime_config();
    let store2 = memory_store_seeded(&cfg2).await;
    let app2 = router_with_calendar(
        Arc::new(store2),
        Arc::new(cfg2),
        Arc::new(FakeProvider::healthy()),
    );
    let (_, healthy) = get(&app2, "/h/host/30min/slots").await;
    assert!(!healthy.contains("every 60s"));
    assert!(!healthy.contains(BANNER));
    assert!(healthy.contains(">09:00</button>"));
}

#[tokio::test]
async fn poll_under_outage_stays_within_provider_caps() {
    // TM-P2-18: 3 sequential fragment fetches during an outage with an
    // EXPIRED cache produce <= 1 provider hit within the backoff window.
    let mock = wiremock::MockServer::start().await;
    // The only provider call possible: the calendar-query REPORT fails.
    wiremock::Mock::given(wiremock::matchers::method("REPORT"))
        .and(wiremock::matchers::path("/dav/work/"))
        .respond_with(wiremock::ResponseTemplate::new(500))
        .mount(&mock)
        .await;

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
    // Pin the free-busy fast path OFF (02-04's explicit models API) so the
    // REPORT is the ONLY possible provider call — the cap assertion then
    // counts every HTTP hit unambiguously.
    models::set_free_busy_supported(store.pool(), conn_id, Some(false))
        .await
        .unwrap();
    // An EXPIRED cache row: the provider must not serve it (02-03 PD-10).
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         SELECT id, ?1, ?2, datetime('now', '-600 seconds'), ?3 FROM calendars",
    )
    .bind("2026-12-06T23:00:00Z")
    .bind("2026-12-20T23:00:00Z")
    .bind(r#"[["2026-12-08T10:00:00Z","2026-12-08T10:30:00Z"]]"#)
    .execute(store.pool())
    .await
    .unwrap();

    let provider = Arc::new(bookie::calendar::caldav::CaldavProvider::new(
        store.clone(),
        Arc::new(cfg.clone()),
    ));
    let app = common::router_with_calendar(store.clone(), Arc::new(cfg), provider);

    // 3 sequential fragment fetches during the outage — each must still
    // render the fail-closed banner.
    for _ in 0..3 {
        let (_, frag) = common::get(&app, "/h/host/30min/slots").await;
        assert!(
            frag.contains(BANNER),
            "each fetch during the outage renders the unreachable banner"
        );
    }

    // <= 1 provider hit: the first fetch's REPORT fails and persists the
    // backoff; the next two fetches are gated entirely (02-04 PD-14).
    let requests = mock.received_requests().await.unwrap();
    assert!(
        requests.len() <= 1,
        "TM-P2-18: outage polling must not amplify provider load, got {} hits",
        requests.len()
    );
}

// ── Regression: healthy rendering is unchanged vs Phase 1 ─────────────────

#[tokio::test]
async fn healthy_day_output_unchanged_vs_phase1() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store, cfg);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, 200);
    // Monday 2026-12-07 auto-selects: the full 31-slot Phase 1 grid.
    assert_eq!(slot_count(&body), 31);
    assert!(body.contains(">09:00</button>"));
    assert!(body.contains(">16:30</button>"));
    assert!(body.contains("Morning"), "group headings render");
    assert!(body.contains("hx-get=\"/h/host/30min/form?slot=2026-12-07T09:00:00\""));
    // No BOOK-06 state markup on a healthy page.
    assert!(!body.contains("role=\"status\""));
    assert!(!body.contains(BANNER));
    assert!(!body.contains("Fully booked"));
    assert!(!body.contains("No availability"));
    // Day strip: 14 chips, the two weekends disabled (Phase 1 behavior).
    assert_eq!(chip_count(&body), 14);
    assert_eq!(
        body.matches("is-disabled").count(),
        4,
        "Sat 12/13 + Sun 19/20 Dec are disabled"
    );
}
