//! 06-04 acceptance tests for the read-only availability troubleshooter.
//!
//! Every case drives the production router with an authenticated session and
//! inspects SQLite before/after. The route did not exist during the first
//! RED run, so authenticated requests returned the public fallback's 404.

mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use bookie::calendar::{BusyRead, CalendarProvider, ProviderError};
use bookie::config::{CaldavSection, RuntimeConfig};
use bookie::secrets::SecretString;
use chrono::{DateTime, Utc};
use common::*;

struct PanickingProvider;

#[async_trait::async_trait]
impl CalendarProvider for PanickingProvider {
    async fn busy_read(
        &self,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<BusyRead, ProviderError> {
        panic!("the troubleshooter must never call a calendar provider")
    }
}

type Counts = (i64, i64, i64, i64, i64, i64);

async fn event_id(store: &bookie::db::Store) -> i64 {
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .expect("seeded event type");
    id
}

async fn table_counts(store: &bookie::db::Store) -> Counts {
    sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM bookings), \
         (SELECT COUNT(*) FROM email_outbox), \
         (SELECT COUNT(*) FROM availability_rules), \
         (SELECT COUNT(*) FROM date_overrides), \
         (SELECT COUNT(*) FROM busy_cache), \
         (SELECT COUNT(*) FROM calendar_connections)",
    )
    .fetch_one(store.pool())
    .await
    .expect("table counts")
}

fn assert_user_safe(body: &str) {
    let lower = body.to_ascii_lowercase();
    for forbidden in [
        "select ",
        "insert ",
        "update ",
        "sqlite",
        "password_bytes",
        "stack trace",
        "http://",
        "https://",
    ] {
        assert!(
            !lower.contains(forbidden),
            "rendered HTML leaked {forbidden}"
        );
    }
}

fn assert_reason(response: &AdminResponse, code: &str) {
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    let marker = format!("data-reason-code=\"{code}\"");
    assert!(response.body.contains(&marker), "{}", response.body);
    assert_user_safe(&response.body);
}

async fn cookie_for(app: &axum::Router) -> String {
    admin_session(app, ADMIN_PASSWORD).await.0
}

fn caldav_cfg() -> RuntimeConfig {
    let mut file = test_file_config();
    let admin = admin_cfg(ADMIN_PASSWORD);
    file.admin.username = admin.admin.username;
    file.admin.password_hash = admin.admin.password_hash;
    file.caldav.push(CaldavSection {
        url: "https://calendar.invalid".to_string(),
        username: "fixture-user".to_string(),
        password: SecretString::new("fixture-secret".to_string()),
        allow_private: false,
        exclude_calendars: Vec::new(),
    });
    bookie::config::resolve(file).expect("CalDAV test config resolves")
}

/// Synthetic test-only key. Fixture blobs are minted with crypto.rs's own
/// `encrypt`, so they carry the current MAGIC prefix and AEAD format and
/// decrypt only under this key. Nothing is provisioned through the
/// process-global environment (`BOOKIE_CALDAV_KEY_FILE` / systemd
/// credential): parallel tests stay isolated and fail-closed-without-key
/// behavior is preserved everywhere.
fn synthetic_caldav_key() -> bookie::crypto::CaldavKey {
    bookie::crypto::CaldavKey::from_bytes(*b"0123456789abcdef0123456789abcdef")
}

async fn seed_calendar(store: &bookie::db::Store, connection: &CaldavSection) {
    // The production seeder (`seed_caldav_connections`) encrypts via
    // `encrypt_stored`, which reads the key from the process-global
    // environment — mutating that environment from a test is unsafe under
    // parallel tests (edition 2024 `set_var` is `unsafe`) and would break
    // fail-closed-without-key cases. The fixture row is therefore inserted
    // directly, with the password blob minted by crypto.rs's `encrypt`
    // under the synthetic key above: the same at-rest format the production
    // seeder writes. The troubleshooter under test never reads
    // `password_bytes` (persisted busy state only), and seeder behavior
    // itself stays covered by tests/caldav_seeding.rs.
    let password_blob = bookie::crypto::encrypt(
        &synthetic_caldav_key(),
        connection.password.expose().as_bytes(),
    );
    assert!(
        bookie::crypto::is_encrypted_blob(&password_blob),
        "fixture blob must carry the current encrypted format"
    );
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(&connection.url)
    .bind(&connection.username)
    .bind(&password_blob)
    .bind(connection.allow_private as i64)
    .execute(store.pool())
    .await
    .expect("seed CalDAV connection");
    let (connection_id,): (i64,) = sqlx::query_as("SELECT id FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .expect("connection id");
    bookie::db::models::seed_calendars_for_connection(
        store.pool(),
        connection_id,
        &[("https://calendar.invalid/work/".to_string(), None)],
        &[],
    )
    .await
    .expect("seed calendar");
}

async fn seed_cache_row(
    store: &bookie::db::Store,
    range_start: &str,
    range_end: &str,
    fetched_at: &str,
    intervals_json: &str,
) {
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         SELECT id, ?1, ?2, ?3, ?4 FROM calendars",
    )
    .bind(range_start)
    .bind(range_end)
    .bind(fetched_at)
    .bind(intervals_json)
    .execute(store.pool())
    .await
    .expect("seed busy cache");
}

#[tokio::test]
async fn unauthenticated_troubleshoot_fails_closed_without_mutation() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );

    let response = admin_request(
        &app,
        "GET",
        "/admin/troubleshoot?event=1&date=2026-12-07",
        None,
        None,
    )
    .await;

    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(response.headers.get("location").unwrap(), "/admin/login");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn authenticated_blocked_day_renders_reason_and_preserves_sqlite() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    sqlx::query("INSERT INTO date_overrides (event_type_id, date, kind) VALUES (?, '2026-12-07', 'blocked')")
        .bind(id)
        .execute(store.pool())
        .await
        .unwrap();
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07&time="),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "blocked_day");
    assert!(response.body.contains("blocked"));
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn day_without_weekly_rule_renders_outside_hours() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-12"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "outside_hours");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn day_beyond_advance_window_renders_booking_window() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    sqlx::query("UPDATE event_types SET booking_window_days = 7 WHERE id = ?")
        .bind(id)
        .execute(store.pool())
        .await
        .unwrap();
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-21"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "booking_window");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn day_inside_min_notice_renders_min_notice() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    sqlx::query("UPDATE event_types SET min_notice_min = 600 WHERE id = ?")
        .bind(id)
        .execute(store.pool())
        .await
        .unwrap();
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "min_notice");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn injected_provider_without_persisted_cache_fails_closed_without_calling_it() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    // The config has no CalDAV sections, but persisted calendar state still
    // requires a fresh cache. The injected provider must never be consulted.
    seed_calendar(&store, &caldav_cfg().caldav[0]).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "calendar_unreachable");
    assert!(response.body.contains("failed"));
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn expired_persisted_cache_fails_closed_without_calling_provider() {
    let cfg = caldav_cfg();
    let store = memory_store_seeded(&cfg).await;
    seed_calendar(&store, &cfg.caldav[0]).await;
    seed_cache_row(
        &store,
        "2026-12-06T23:00:00Z",
        "2026-12-07T23:00:00Z",
        "2026-12-07 07:00:00",
        "[[\"2026-12-06T23:00:00Z\",\"2026-12-07T23:00:00Z\"]]",
    )
    .await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "calendar_unreachable");
    assert!(!response.body.contains("Open slots"));
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn calendar_busy_day_renders_fully_booked() {
    let cfg = caldav_cfg();
    let store = memory_store_seeded(&cfg).await;
    seed_calendar(&store, &cfg.caldav[0]).await;
    seed_cache_row(
        &store,
        "2026-12-06T23:00:00Z",
        "2026-12-07T23:00:00Z",
        "2026-12-07 08:00:00",
        "[[\"2026-12-06T23:00:00Z\",\"2026-12-07T23:00:00Z\"]]",
    )
    .await;
    sqlx::query("UPDATE busy_cache SET fetched_at = datetime('now')")
        .execute(store.pool())
        .await
        .expect("mark busy cache fresh");
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "fully_booked");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn taken_slot_with_buffer_renders_fully_booked() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    sqlx::query(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email, attendees_json, notes, status) VALUES (?, '2026-12-07T09:30:00', '2026-12-07T10:00:00', 'Europe/Paris', '2026-12-07T08:30:00', '2026-12-07T09:00:00', 'Test', 'test@example.com', '[]', '', 'confirmed')",
    )
    .bind(id)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE event_types SET buffer_before_min = 30 WHERE id = ?")
        .bind(id)
        .execute(store.pool())
        .await
        .unwrap();
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07&time=09:00"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "fully_booked");
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn off_grid_time_uses_outside_hours_engine_reason() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07&time=09:07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "outside_hours");
    assert!(response.body.contains("slot grid"));
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn unreachable_calendar_is_a_diagnostic_not_a_rule_exclusion() {
    let cfg = caldav_cfg();
    let store = memory_store_seeded(&cfg).await;
    seed_calendar(&store, &cfg.caldav[0]).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "calendar_unreachable");
    assert!(response.body.contains("provider"));
    assert!(response.body.contains("CalDAV"));
    assert!(response.body.contains("Corrective path"));
    for rule_code in [
        "blocked_day",
        "outside_hours",
        "booking_window",
        "min_notice",
        "fully_booked",
    ] {
        assert!(
            !response
                .body
                .contains(&format!("data-reason-code=\"{rule_code}\""))
        );
    }
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn configured_caldav_uses_only_persisted_busy_state() {
    let cfg = caldav_cfg();
    let store = memory_store_seeded(&cfg).await;
    seed_calendar(&store, &cfg.caldav[0]).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let provider = Arc::new(FakeProvider::unreachable());
    let app = router_with_calendar(Arc::new(store.clone()), Arc::new(cfg), provider.clone());
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07"),
        None,
        Some(&cookie),
    )
    .await;

    assert_reason(&response, "calendar_unreachable");
    assert_eq!(provider.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn invalid_inputs_are_clear_and_do_not_leak_or_mutate() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let id = event_id(&store).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let bad_date = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=not-a-date"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(bad_date.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad_date.body.contains("Invalid date"));
    assert_user_safe(&bad_date.body);

    let unknown_event = admin_request(
        &app,
        "GET",
        "/admin/troubleshoot?event=999999&date=2026-12-07",
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(unknown_event.status, StatusCode::NOT_FOUND);
    assert!(unknown_event.body.contains("Event type not found"));
    assert_user_safe(&unknown_event.body);

    let bad_time = admin_request(
        &app,
        "GET",
        &format!("/admin/troubleshoot?event={id}&date=2026-12-07&time=25:00"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(bad_time.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad_time.body.contains("Invalid time"));
    assert_user_safe(&bad_time.body);

    assert_eq!(table_counts(&store).await, before);
}

#[tokio::test]
async fn post_is_not_a_troubleshooter_mutation() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let before = table_counts(&store).await;
    let app = router_with_calendar(
        Arc::new(store.clone()),
        Arc::new(cfg),
        Arc::new(PanickingProvider),
    );
    let cookie = cookie_for(&app).await;

    let response = admin_request(
        &app,
        "POST",
        "/admin/troubleshoot",
        Some("event=1&date=2026-12-07"),
        Some(&cookie),
    )
    .await;

    assert_eq!(response.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(table_counts(&store).await, before);
}
