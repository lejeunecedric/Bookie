//! Phase 7.1 (INSERTED) — Availability Blocks Hardening (GitHub issue #2).
//!
//! Decisions recorded 2026-12-29 (see .planning/phases/7.1-availability-blocks-hardening/CONTEXT.md):
//! - D1: the admin owns availability data after first boot; config seeding is
//!   bootstrap-only and never wipes admin changes (AVAIL-06).
//! - D2: an event without its own weekly rules keeps inheriting the global
//!   hours; explicit unavailability is expressed through blocks (AVAIL-08).
//! - D3: `blocked` beats `custom` whatever the scope; at equal kind the
//!   event's exception beats the global one (AVAIL-07).
//! - AVAIL-09: saving a week preserves each day's own hours.
//! - AVAIL-10: pre-migration exceptions stay visible and deletable.

mod common;

use axum::http::StatusCode;
use bookie::config::resolve;
use bookie::db::Store;
use common::*;

/// Insert a date override row and return its id. `event = None` = global.
async fn insert_override(
    store: &Store,
    event: Option<i64>,
    date: &str,
    kind: &str,
    start: Option<&str>,
    end: Option<&str>,
) -> i64 {
    sqlx::query(
        "INSERT INTO date_overrides (event_type_id, date, kind, start_hhmm, end_hhmm) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(event)
    .bind(date)
    .bind(kind)
    .bind(start)
    .bind(end)
    .execute(store.pool())
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn event_id(store: &Store) -> i64 {
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    id
}

// ---------------------------------------------------------------------------
// D1 / AVAIL-06 — config seeding is bootstrap-only
// ---------------------------------------------------------------------------

#[tokio::test]
async fn boot_seeds_fresh_db_then_preserves_admin_changes_across_restarts() {
    let dir = common::temp_dir("phase71-d1-restart");
    let db = dir.join("bookie.db");
    let mut fc = common::test_file_config();
    fc.server.db_path = db.to_string_lossy().into_owned();
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).expect("config resolves");

    // First boot on a fresh DB: config seeds availability data (bootstrap).
    let (store, cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp.clone())
        .await
        .expect("first boot");
    let (global_rules,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(global_rules, 5, "fresh DB is seeded from config");
    let flag: Option<(String,)> =
        sqlx::query_as("SELECT value FROM app_meta WHERE key = 'config_seeded'")
            .fetch_optional(store.pool())
            .await
            .unwrap();
    assert!(flag.is_some(), "bootstrap flag is set after first boot");

    // Admin changes (same tables the dashboard writes): different global
    // hours, a deleted global day, an admin block, per-event hours and a
    // deactivated event type.
    sqlx::query(
        "UPDATE availability_rules SET start_hhmm = '08:00', end_hhmm = '12:00' \
         WHERE event_type_id IS NULL AND day_of_week = 0",
    )
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query("DELETE FROM availability_rules WHERE event_type_id IS NULL AND day_of_week = 2")
        .execute(store.pool())
        .await
        .unwrap();
    insert_override(&store, None, "2026-12-24", "blocked", None, None).await;
    let event_id = event_id(&store).await;
    sqlx::query(
        "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
         VALUES (?, 0, '10:00', '11:00')",
    )
    .bind(event_id)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE event_types SET active = 0 WHERE id = ?")
        .bind(event_id)
        .execute(store.pool())
        .await
        .unwrap();
    drop(store);

    // Second boot with the SAME config: every admin change must survive (D1).
    let (store2, _cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("second boot");
    let (start_hhmm, end_hhmm): (String, String) = sqlx::query_as(
        "SELECT start_hhmm, end_hhmm FROM availability_rules \
         WHERE event_type_id IS NULL AND day_of_week = 0",
    )
    .fetch_one(store2.pool())
    .await
    .unwrap();
    assert_eq!(
        (start_hhmm.as_str(), end_hhmm.as_str()),
        ("08:00", "12:00"),
        "admin global hours survive the restart"
    );
    let (wednesday,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL AND day_of_week = 2",
    )
    .fetch_one(store2.pool())
    .await
    .unwrap();
    assert_eq!(
        wednesday, 0,
        "an admin-deleted day is NOT resurrected from config"
    );
    let (block,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM date_overrides WHERE date = '2026-12-24' AND kind = 'blocked'",
    )
    .fetch_one(store2.pool())
    .await
    .unwrap();
    assert_eq!(block, 1, "admin global block survives the restart");
    let (event_hours,): (String,) = sqlx::query_as(
        "SELECT start_hhmm FROM availability_rules WHERE event_type_id = ? AND day_of_week = 0",
    )
    .bind(event_id)
    .fetch_one(store2.pool())
    .await
    .unwrap();
    assert_eq!(event_hours, "10:00", "admin per-event hours survive");
    let (active,): (i64,) = sqlx::query_as("SELECT active FROM event_types WHERE id = ?")
        .bind(event_id)
        .fetch_one(store2.pool())
        .await
        .unwrap();
    assert_eq!(active, 0, "admin deactivation is not forced back to active");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn boot_marks_existing_installation_without_reseeding() {
    let dir = common::temp_dir("phase71-d1-existing");
    let db = dir.join("bookie.db");

    // Simulate a pre-0014 installation: schema migrated, data present, no
    // config_seeded flag yet.
    let store = Store::connect(&db)
        .await
        .expect("store connects and migrates");
    sqlx::query(
        "INSERT INTO event_types (slug, title, duration_min, slot_increment_min) \
         VALUES ('legacy', 'Legacy Event', 45, 15)",
    )
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
         VALUES (NULL, 0, '07:00', '08:00')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    drop(store);

    // Boot with a config that defines DIFFERENT data: nothing may be seeded
    // over the existing installation (D1 migration path).
    let mut fc = common::test_file_config();
    fc.server.db_path = db.to_string_lossy().into_owned();
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).expect("config resolves");
    let (store2, _cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp).await.expect("boot");

    let (legacy,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM event_types WHERE slug = 'legacy'")
            .fetch_one(store2.pool())
            .await
            .unwrap();
    assert_eq!(legacy, 1, "existing event type preserved");
    let (seeded,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event_types WHERE slug = '30min'")
        .fetch_one(store2.pool())
        .await
        .unwrap();
    assert_eq!(
        seeded, 0,
        "config event types are NOT seeded into an existing installation"
    );
    let (hours,): (String,) = sqlx::query_as(
        "SELECT start_hhmm FROM availability_rules WHERE event_type_id IS NULL AND day_of_week = 0",
    )
    .fetch_one(store2.pool())
    .await
    .unwrap();
    assert_eq!(hours, "07:00", "existing global rule untouched");
    let (global_rules,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL")
            .fetch_one(store2.pool())
            .await
            .unwrap();
    assert_eq!(global_rules, 1, "config weekly hours are not seeded");
    let flag: Option<(String,)> =
        sqlx::query_as("SELECT value FROM app_meta WHERE key = 'config_seeded'")
            .fetch_optional(store2.pool())
            .await
            .unwrap();
    assert!(
        flag.is_some(),
        "flag is set WITHOUT seeding (safe migration)"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------------
// D3 / AVAIL-07 — priority: blocked > custom, then event > global
// All scenarios use the fixed "today" 2026-12-07 (Monday, global 09:00-17:00).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn global_blocked_beats_event_custom_at_display_and_submission() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let event_id = event_id(&store).await;
    insert_override(&store, None, "2026-12-07", "blocked", None, None).await;
    insert_override(
        &store,
        Some(event_id),
        "2026-12-07",
        "custom",
        Some("12:00"),
        Some("14:00"),
    )
    .await;

    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("2026-12-07T12:00:00"),
        "global block must beat the event custom at display: {body}"
    );
    assert!(
        !body.contains("2026-12-07T09:00:00"),
        "a blocked day offers no weekly slots either: {body}"
    );

    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T12:00:00&name=Alice&email=alice%40example.com",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "booking on a globally blocked day is rejected at submission"
    );
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "no booking persisted on a blocked day");
}

#[tokio::test]
async fn event_blocked_beats_global_custom_at_display_and_submission() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let event_id = event_id(&store).await;
    insert_override(
        &store,
        None,
        "2026-12-07",
        "custom",
        Some("12:00"),
        Some("14:00"),
    )
    .await;
    insert_override(&store, Some(event_id), "2026-12-07", "blocked", None, None).await;

    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("2026-12-07T12:00:00"),
        "event block must beat the global custom at display: {body}"
    );
    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T12:00:00&name=Alice&email=alice%40example.com",
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn custom_custom_event_wins_at_display_and_submission() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let event_id = event_id(&store).await;
    insert_override(
        &store,
        None,
        "2026-12-07",
        "custom",
        Some("12:00"),
        Some("14:00"),
    )
    .await;
    insert_override(
        &store,
        Some(event_id),
        "2026-12-07",
        "custom",
        Some("15:00"),
        Some("16:00"),
    )
    .await;

    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("2026-12-07T15:00:00"),
        "at equal kind the event exception wins at display: {body}"
    );
    assert!(!body.contains("2026-12-07T12:00:00"));

    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T15:00:00&name=Alice&email=alice%40example.com",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the event's custom hours are bookable"
    );
    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T12:00:00&name=Alice&email=alice%40example.com",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "the global custom hours do not apply to this event"
    );
}

// ---------------------------------------------------------------------------
// D2 / AVAIL-08 — inheritance kept, explicit unavailability distinct
// ---------------------------------------------------------------------------

#[tokio::test]
async fn inheritance_and_explicit_unavailability_are_distinct_at_display_and_submission() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let event_id = event_id(&store).await;

    // D2: an event with NO weekly rules of its own inherits the global week.
    sqlx::query("DELETE FROM availability_rules WHERE event_type_id = ?")
        .bind(event_id)
        .execute(store.pool())
        .await
        .unwrap();
    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("2026-12-07T09:00:00"),
        "an event without rules inherits global hours at display: {body}"
    );
    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T09:00:00&name=Bob&email=bob%40example.com",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "inherited hours are bookable at submission"
    );

    // Explicit unavailability (D3 blocked) is a distinct state: same event,
    // same day, now globally blocked.
    insert_override(&store, None, "2026-12-07", "blocked", None, None).await;
    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("2026-12-07T10:00:00"),
        "an explicit block hides the inherited slots at display: {body}"
    );
    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "slot=2026-12-07T10:00:00&name=Bob&email=bob%40example.com",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "an explicit block rejects the submission"
    );
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1, "only the pre-block inheritance booking exists");
}

// ---------------------------------------------------------------------------
// AVAIL-09 — saving a week preserves each day's own hours
// ---------------------------------------------------------------------------

#[tokio::test]
async fn week_save_preserves_heterogeneous_hours_per_day() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let event_id = event_id(&store).await;

    // Existing heterogeneous week: Monday 09:00-12:00, Tuesday 13:00-17:00.
    for (day, start, end) in [(0, "09:00", "12:00"), (1, "13:00", "17:00")] {
        sqlx::query(
            "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(event_id)
        .bind(day)
        .bind(start)
        .bind(end)
        .execute(store.pool())
        .await
        .unwrap();
    }

    // Save the week AS IS through the form: nothing is homogenized.
    let response = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}\
             &day_0=on&start_0=09:00&end_0=12:00&day_1=on&start_1=13:00&end_1=17:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT day_of_week, start_hhmm, end_hhmm FROM availability_rules \
         WHERE event_type_id = ? ORDER BY day_of_week",
    )
    .bind(event_id)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (0, "09:00".to_string(), "12:00".to_string()),
            (1, "13:00".to_string(), "17:00".to_string()),
        ],
        "heterogeneous hours are preserved, not homogenized"
    );

    // Change ONLY Monday: Tuesday keeps its own hours.
    let response = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}\
             &day_0=on&start_0=10:00&end_0=11:00&day_1=on&start_1=13:00&end_1=17:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT day_of_week, start_hhmm, end_hhmm FROM availability_rules \
         WHERE event_type_id = ? ORDER BY day_of_week",
    )
    .bind(event_id)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (0, "10:00".to_string(), "11:00".to_string()),
            (1, "13:00".to_string(), "17:00".to_string()),
        ],
        "only the edited day changes"
    );

    // Invalid per-day hours → 422 and nothing is written.
    let response = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}\
             &day_0=on&start_0=25:00&end_0=11:00&day_1=on&start_1=13:00&end_1=17:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    let rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT day_of_week, start_hhmm, end_hhmm FROM availability_rules \
         WHERE event_type_id = ? ORDER BY day_of_week",
    )
    .bind(event_id)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 2, "a rejected save writes nothing");
    assert_eq!(rows[0].1, "10:00");
}

// ---------------------------------------------------------------------------
// AVAIL-10 — legacy exceptions (no block_id) listed, honored, deletable
// ---------------------------------------------------------------------------

#[tokio::test]
async fn legacy_exceptions_are_listed_honored_and_deletable() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let event_id = event_id(&store).await;

    // Legacy rows (no block_id): an event custom exception on today and a
    // global blocked day tomorrow (admin list only).
    let legacy_custom = insert_override(
        &store,
        Some(event_id),
        "2026-12-07",
        "custom",
        Some("10:00"),
        Some("12:00"),
    )
    .await;
    let legacy_blocked = insert_override(&store, None, "2026-12-08", "blocked", None, None).await;

    // The engine still honors the legacy custom exception.
    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("2026-12-07T10:00:00"),
        "legacy custom hours still honored: {body}"
    );
    assert!(!body.contains("2026-12-07T09:00:00"));

    // The admin page lists both legacy rows with their delete routes.
    let page = admin_request(&app, "GET", "/admin/availability", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("2026-12-07") && page.body.contains("2026-12-08"),
        "legacy rows are listed: {}",
        page.body
    );
    assert!(
        page.body.contains("blocked") && page.body.contains("custom"),
        "legacy kinds are shown: {}",
        page.body
    );
    assert!(
        page.body.contains(&format!(
            "/admin/availability/legacy/{legacy_custom}/delete"
        )),
        "legacy delete route is rendered"
    );

    // Deletion requires CSRF + confirmation; unknown id → 404.
    let no_confirm = admin_request(
        &app,
        "POST",
        &format!("/admin/availability/legacy/{legacy_custom}/delete"),
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(no_confirm.status, StatusCode::FORBIDDEN);
    let unknown = admin_request(
        &app,
        "POST",
        "/admin/availability/legacy/999999/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    let deleted = admin_request(
        &app,
        "POST",
        &format!("/admin/availability/legacy/{legacy_custom}/delete"),
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    let (remaining,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM date_overrides WHERE id = ?")
        .bind(legacy_custom)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(remaining, 0, "legacy row deleted");
    let (remaining,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM date_overrides WHERE id = ?")
        .bind(legacy_blocked)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(remaining, 1, "other legacy rows are untouched");

    // After deletion the day falls back to the weekly hours.
    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("2026-12-07T09:00:00"),
        "after deletion the day falls back to the weekly hours: {body}"
    );
}
