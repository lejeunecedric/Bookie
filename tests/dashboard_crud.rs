//! 06-02 Task 1 — authenticated dashboard CRUD (DASH-01), first TDD cycle.
//!
//! Behavior-first (D-63): this test was observed RED (route missing → 404
//! from the fallback) before `src/http/admin/event_types.rs` existed, GREEN
//! after. It drives the PRODUCTION router via `tower::ServiceExt::oneshot`
//! with real SQLite state inspection (D-65).

mod common;

use axum::http::StatusCode;
use bookie::db::models;
use bookie::email::render::{RenderKind, build_context, render_email, validate_override};
use common::*;

/// POST /admin/event_types with a valid session cookie + matching CSRF token
/// creates a row in the existing `event_types` table (D-55). Missing session
/// or wrong CSRF fail closed and persist nothing (D-64).
#[tokio::test]
async fn authenticated_create_event_type_persists_sqlite_row() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Unauthenticated: redirected to login, nothing persisted.
    let anon = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some("slug=60min&title=Hour+Long&duration_min=60&slot_increment_min=15"),
        None,
    )
    .await;
    assert_eq!(anon.status, StatusCode::SEE_OTHER);
    assert_eq!(anon.headers.get("location").unwrap(), "/admin/login");

    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // Wrong CSRF token: 403, nothing persisted.
    let forged = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some("csrf=wrong&slug=60min&title=Hour+Long&duration_min=60&slot_increment_min=15"),
        Some(&cookie),
    )
    .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);

    // Valid session + CSRF: creation succeeds and lands in SQLite.
    let created = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some(&format!(
            "csrf={csrf}&slug=60min&title=Hour+Long&description=Deep+dive&duration_min=60&slot_increment_min=15"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(created.status, StatusCode::SEE_OTHER);
    assert_eq!(
        created.headers.get("location").unwrap(),
        "/admin/event_types"
    );

    let (slug, title, description, duration, increment, active): (
        String,
        String,
        String,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT slug, title, description, duration_min, slot_increment_min, active \
         FROM event_types WHERE slug = '60min'",
    )
    .fetch_one(store.pool())
    .await
    .expect("created event type row");
    assert_eq!(slug, "60min");
    assert_eq!(title, "Hour Long");
    assert_eq!(description, "Deep dive");
    assert_eq!(duration, 60);
    assert_eq!(increment, 15);
    assert_eq!(active, 1);

    // Exactly one new row: the seeded 30min type plus the created one.
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event_types")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
}

/// Cycle 2 — POST /admin/event_types/{id}/edit updates the existing row in
/// place (same `event_types` table, D-55). Observed RED (404 from the
/// fallback) before the route existed.
#[tokio::test]
async fn authenticated_edit_event_type_persists_sqlite_row() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    // Unauthenticated: redirected to login, row untouched.
    let anon = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some("slug=30min&title=Hacked&duration_min=99&slot_increment_min=99"),
        None,
    )
    .await;
    assert_eq!(anon.status, StatusCode::SEE_OTHER);
    assert_eq!(anon.headers.get("location").unwrap(), "/admin/login");

    let edited = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=45min&title=Deep+Dive&description=Now+longer&duration_min=45&slot_increment_min=15"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(edited.status, StatusCode::SEE_OTHER);
    assert_eq!(
        edited.headers.get("location").unwrap(),
        "/admin/event_types"
    );

    let (slug, title, description, duration, increment): (String, String, String, i64, i64) =
        sqlx::query_as(
            "SELECT slug, title, description, duration_min, slot_increment_min \
             FROM event_types WHERE id = ?",
        )
        .bind(id)
        .fetch_one(store.pool())
        .await
        .expect("edited event type row");
    assert_eq!(slug, "45min");
    assert_eq!(title, "Deep Dive");
    assert_eq!(description, "Now longer");
    assert_eq!(duration, 45);
    assert_eq!(increment, 15);

    // Update in place: still exactly one row, no duplicate created.
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event_types")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn deactivate_event_type_preserves_booking_and_outbox_history() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types LIMIT 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email, attendees_json, notes, status, created_at) VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', '2026-12-07T08:00:00Z', '2026-12-07T08:30:00Z', 'Test', 'test@example.com', '[]', '', 'confirmed', '2026-12-07T08:00:00')",
    )
    .bind(event_id)
    .execute(store.pool())
    .await
    .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as("SELECT id FROM bookings LIMIT 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO email_outbox (booking_id, kind, status, attempts, next_retry_at) VALUES (?, 'confirmation', 'pending', 0, '2026-12-07T08:00:00')")
        .bind(booking_id)
        .execute(store.pool())
        .await
        .unwrap();

    let response = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{event_id}/deactivate"),
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let (active,): (i64,) = sqlx::query_as("SELECT active FROM event_types WHERE id = ?")
        .bind(event_id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(active, 0);
    let (bookings, outbox): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM bookings WHERE id = ?), (SELECT COUNT(*) FROM email_outbox WHERE booking_id = ?)",
    )
    .bind(booking_id)
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((bookings, outbox), (1, 1));
}

#[tokio::test]
async fn invalid_event_type_is_rejected_without_persistence() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    for body in [
        format!("csrf={csrf}&slug=&title=Bad&duration_min=30&slot_increment_min=15"),
        format!("csrf={csrf}&slug=30min&title=Duplicate&duration_min=30&slot_increment_min=15"),
        format!("csrf={csrf}&slug=bad&title=Bad&duration_min=0&slot_increment_min=15"),
        format!("csrf={csrf}&slug=bad&title=Bad&duration_min=30&slot_increment_min=0"),
    ] {
        let response = admin_request(
            &app,
            "POST",
            "/admin/event_types",
            Some(&body),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM event_types")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn dashboard_rejects_invalid_slug_without_writing() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let created = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some(&format!(
            "csrf={csrf}&slug=Bad_Slug&title=Bad&duration_min=30&slot_increment_min=15"
        )),
        Some(&cookie),
    )
    .await;
    let edited = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=Bad_Slug&title=Changed&duration_min=30&slot_increment_min=15"
        )),
        Some(&cookie),
    )
    .await;

    assert_eq!(created.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(edited.status, StatusCode::UNPROCESSABLE_ENTITY);
    let (slug, title, count): (String, String, i64) = sqlx::query_as(
        "SELECT slug, title, (SELECT COUNT(*) FROM event_types) FROM event_types WHERE id = ?",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(slug, "30min");
    assert_eq!(title, "30 Minute Meeting");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn dashboard_create_persists_rule_and_video_fields() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let response = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some(&format!(
            "csrf={csrf}&slug=60min&title=Hour+Long&description=Deep+dive&duration_min=60&slot_increment_min=15&buffer_before_min=5&buffer_after_min=10&min_notice_min=60&booking_window_days=30&video_mode=custom&jitsi_host=meet.example.com&video_url_template=https%3A%2F%2Fmeet.example.com%2F%7Bslug%7D%3Fcode%3D%7Bcode%7D"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);

    let (before, after, notice, window, mode, host, template): (
        i64,
        i64,
        i64,
        i64,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template FROM event_types WHERE slug = '60min'",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((before, after, notice, window), (5, 10, 60, 30));
    assert_eq!(mode, "custom");
    assert_eq!(host.as_deref(), Some("meet.example.com"));
    assert_eq!(
        template.as_deref(),
        Some("https://meet.example.com/{slug}?code={code}")
    );
}

#[tokio::test]
async fn dashboard_edit_persists_rule_and_video_fields() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let response = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=45min&title=Deep+Dive&description=Now+longer&duration_min=45&slot_increment_min=15&buffer_before_min=7&buffer_after_min=14&min_notice_min=120&booking_window_days=45&video_mode=kmeet&jitsi_host=meet.example.com&video_url_template=https%3A%2F%2Fmeet.example.com%2F%7Bslug%7D"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);

    let (before, after, notice, window, mode, host, template): (
        i64,
        i64,
        i64,
        i64,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template FROM event_types WHERE id = ?",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((before, after, notice, window), (7, 14, 120, 45));
    assert_eq!(mode, "kmeet");
    assert_eq!(host.as_deref(), Some("meet.example.com"));
    assert_eq!(template.as_deref(), Some("https://meet.example.com/{slug}"));
}

#[tokio::test]
async fn dashboard_rejects_invalid_video_without_writing() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let created = admin_request(
        &app,
        "POST",
        "/admin/event_types",
        Some(&format!(
            "csrf={csrf}&slug=60min&title=Bad&duration_min=30&slot_increment_min=15&video_mode=zoom"
        )),
        Some(&cookie),
    )
    .await;
    let edited = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=30min&title=Changed&duration_min=30&slot_increment_min=15&video_mode=zoom"
        )),
        Some(&cookie),
    )
    .await;

    assert_eq!(created.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(edited.status, StatusCode::UNPROCESSABLE_ENTITY);
    let (title, mode, count): (String, String, i64) = sqlx::query_as(
        "SELECT title, video_mode, (SELECT COUNT(*) FROM event_types) FROM event_types WHERE id = ?",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(title, "30 Minute Meeting");
    assert_eq!(mode, "none");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn dashboard_edit_preserves_absent_rule_and_video_fields() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE event_types SET buffer_before_min = 5, buffer_after_min = 6, \
         min_notice_min = 7, booking_window_days = 8, video_mode = 'jitsi', \
         jitsi_host = 'meet.old', video_url_template = 'https://old/{slug}' WHERE id = ?",
    )
    .bind(id)
    .execute(store.pool())
    .await
    .unwrap();

    // A present field is updated while every omitted optional field survives.
    let partial = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=30min&title=Partial&duration_min=30&slot_increment_min=15&buffer_before_min=9"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(partial.status, StatusCode::SEE_OTHER);
    // A second edit omits all optional fields, including video fields.
    let omitted = admin_request(
        &app,
        "POST",
        &format!("/admin/event_types/{id}/edit"),
        Some(&format!(
            "csrf={csrf}&slug=45min&title=After&duration_min=45&slot_increment_min=15"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(omitted.status, StatusCode::SEE_OTHER);

    let (before, after, notice, window, mode, host, template): (
        i64,
        i64,
        i64,
        i64,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template FROM event_types WHERE id = ?",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((before, after, notice, window), (9, 6, 7, 8));
    assert_eq!(mode, "jitsi");
    assert_eq!(host.as_deref(), Some("meet.old"));
    assert_eq!(template.as_deref(), Some("https://old/{slug}"));
}

#[tokio::test]
async fn availability_weekly_save_and_blocks_are_crud_managed() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    // REQ-A1: one POST with a checked day creates the rule for that day.
    let weekly = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}&day_5=on&start_5=10:00&end_5=12:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(weekly.status, StatusCode::SEE_OTHER);
    let (day, start, end): (i64, String, String) = sqlx::query_as(
        "SELECT day_of_week, start_hhmm, end_hhmm FROM availability_rules WHERE event_type_id = ?",
    )
    .bind(event_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((day, start.as_str(), end.as_str()), (5, "10:00", "12:00"));

    // REQ-A3: one POST with a date range creates one blocked row per covered
    // day, all sharing a single generated block_id.
    let block = admin_request(
        &app,
        "POST",
        "/admin/availability/blocks",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}&start_date=2026-12-24&end_date=2026-12-26"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(block.status, StatusCode::SEE_OTHER);
    let rows = sqlx::query_as::<_, (String, String, Option<String>)>(
        "SELECT date, kind, block_id FROM date_overrides WHERE event_type_id = ? ORDER BY date",
    )
    .bind(event_id)
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 3, "one blocked row per covered day");
    assert_eq!(rows[0].0, "2026-12-24");
    assert_eq!(rows[2].0, "2026-12-26");
    assert!(rows.iter().all(|r| r.1 == "blocked"));
    assert!(
        rows.iter().all(|r| r.2.is_some()),
        "block rows carry a block_id"
    );
    let ids: std::collections::HashSet<&Option<String>> = rows.iter().map(|r| &r.2).collect();
    assert_eq!(ids.len(), 1, "all days of a range share one block_id");
}

#[tokio::test]
async fn event_date_override_overrides_global_for_public_render() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    // The event row wins over the global row for the same host-zone date.
    sqlx::query(
        "INSERT INTO date_overrides (event_type_id, date, kind, start_hhmm, end_hhmm) \
         VALUES (NULL, '2026-12-07', 'custom', '12:00', '14:00')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO date_overrides (event_type_id, date, kind, start_hhmm, end_hhmm) \
         VALUES (?, '2026-12-07', 'custom', '15:00', '16:00')",
    )
    .bind(event_id)
    .execute(store.pool())
    .await
    .unwrap();

    let (status, body) = get(&app, "/h/host/30min?day=2026-12-07").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("2026-12-07T15:00:00"),
        "event custom hours must be rendered: {body}"
    );
    assert!(
        !body.contains("2026-12-07T12:00:00"),
        "global hours must not override the event row for the same date: {body}"
    );
}

#[tokio::test]
async fn event_date_override_blocks_public_booking_without_persistence() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO date_overrides (event_type_id, date, kind) \
         VALUES (?, '2026-12-07', 'blocked')",
    )
    .bind(event_id)
    .execute(store.pool())
    .await
    .unwrap();

    let (status, _, _) = post_form(
        &app,
        "/h/host/30min/book",
        "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00",
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM bookings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "a blocked event date must not create a booking");
}

#[tokio::test]
async fn weekly_save_replaces_the_week_only_in_its_scope() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    for (day, start, end) in [(5, "10:00", "12:00"), (6, "13:00", "15:00")] {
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

    // REQ-A1: a single POST replaces the scope's week — Saturday is updated
    // with the common hours, Sunday (unchecked) is deleted.
    let response = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}&day_5=on&start_5=11:00&end_5=13:00"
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
        vec![(5, "11:00".to_string(), "13:00".to_string())],
        "checked day updated, unchecked day deleted"
    );
    let (global_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(
        global_count, 5,
        "the event save must not touch the global week"
    );
}

#[tokio::test]
async fn weekly_save_with_no_days_checked_clears_the_scope_week() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    for day in [5, 6] {
        sqlx::query(
            "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
             VALUES (?, ?, '10:00', '12:00')",
        )
        .bind(event_id)
        .bind(day)
        .execute(store.pool())
        .await
        .unwrap();
    }

    // No day_* field and no hours: the whole scope week is cleared, and the
    // time validation is skipped because there is nothing to write.
    let response = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!("csrf={csrf}&scope=event&event_type_id={event_id}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let (event_count, global_count): (i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NOT NULL), \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(event_count, 0, "unchecked week is fully cleared");
    assert_eq!(global_count, 5, "other scopes are untouched");
}

#[tokio::test]
async fn weekly_save_and_blocks_reject_forged_csrf_without_writes() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, _) = admin_session(&app, ADMIN_PASSWORD).await;

    let forged_weekly = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some("csrf=forged&scope=global&day_0=on&start_0=08:00&end_0=09:00"),
        Some(&cookie),
    )
    .await;
    assert_eq!(forged_weekly.status, StatusCode::FORBIDDEN);
    let forged_block = admin_request(
        &app,
        "POST",
        "/admin/availability/blocks",
        Some("csrf=forged&scope=global&start_date=2026-12-10&end_date=2026-12-12"),
        Some(&cookie),
    )
    .await;
    assert_eq!(forged_block.status, StatusCode::FORBIDDEN);

    let (global_rules, overrides): (i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL), \
         (SELECT COUNT(*) FROM date_overrides)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        (global_rules, overrides),
        (5, 0),
        "forged CSRF wrote nothing"
    );
}

#[tokio::test]
async fn availability_page_shows_per_scope_week_forms_and_blocks() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
         VALUES (?, 5, '10:00', '12:00')",
    )
    .bind(event_id)
    .execute(store.pool())
    .await
    .unwrap();
    let block = admin_request(
        &app,
        "POST",
        "/admin/availability/blocks",
        Some(&format!(
            "csrf={csrf}&scope=global&start_date=2026-12-24&end_date=2026-12-25"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(block.status, StatusCode::SEE_OTHER);

    let page = admin_request(&app, "GET", "/admin/availability", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    // New routes and per-scope week forms (REQ-A1/A2).
    assert!(
        page.body
            .contains("action=\"/admin/availability/weekly/save\"")
    );
    assert!(page.body.contains("action=\"/admin/availability/blocks\""));
    assert!(
        page.body.contains("Global") && page.body.contains("30 Minute Meeting"),
        "one week form per scope (global + each event type): {}",
        page.body
    );
    assert!(
        page.body.contains("name=\"day_5\""),
        "day checkboxes: {}",
        page.body
    );
    assert!(
        page.body.contains("checked"),
        "existing rules pre-check their day"
    );
    assert!(
        page.body.contains("10:00") && page.body.contains("12:00"),
        "the event rule hours stay visible: {}",
        page.body
    );
    assert!(
        page.body.contains("value=\"09:00\"") && page.body.contains("value=\"17:00\""),
        "the seeded global hours prefill the global form: {}",
        page.body
    );
    // Block list (REQ-A3): the created range is grouped and shown.
    assert!(
        page.body.contains("2026-12-24") && page.body.contains("2026-12-25"),
        "existing blocks are listed: {}",
        page.body
    );
    assert!(page.body.contains("name=\"start_date\""));
    assert!(page.body.contains("name=\"end_date\""));
    // REQ-A2: the obsolete single-day and override forms are gone.
    assert!(
        !page
            .body
            .contains("action=\"/admin/availability/overrides\"")
    );
    assert!(!page.body.contains("name=\"kind\""));
}

#[tokio::test]
async fn block_range_and_weekly_times_are_validated_without_writes() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let invalid = [
        (
            "/admin/availability/blocks",
            format!("csrf={csrf}&scope=global&start_date=2026-12-12&end_date=2026-12-10"),
        ),
        (
            "/admin/availability/blocks",
            format!("csrf={csrf}&scope=global&start_date=not-a-date&end_date=2026-12-10"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=global&day_0=on&start_0=12:00&end_0=12:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=global&day_0=on&start_0=13:00&end_0=12:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=global&day_0=on&start_0=25:00&end_0=17:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=global&day_0=on"),
        ),
    ];
    for (path, body) in invalid {
        let response = admin_request(&app, "POST", path, Some(&body), Some(&cookie)).await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    let (overrides, event_rules): (i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM date_overrides), \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NOT NULL)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        (overrides, event_rules),
        (0, 0),
        "invalid input wrote nothing"
    );
}

#[tokio::test]
async fn availability_scope_is_validated_without_writes_or_sql_errors() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let invalid_requests = [
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=tenant&day_0=on&start_0=08:00&end_0=09:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=event&day_0=on&start_0=08:00&end_0=09:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&scope=event&event_type_id=&day_0=on&start_0=08:00&end_0=09:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!("csrf={csrf}&day_0=on&start_0=08:00&end_0=09:00"),
        ),
        (
            "/admin/availability/weekly/save",
            format!(
                "csrf={csrf}&scope=event&event_type_id=999999&day_0=on&start_0=08:00&end_0=09:00"
            ),
        ),
        (
            "/admin/availability/blocks",
            format!("csrf={csrf}&scope=tenant&start_date=2026-12-10&end_date=2026-12-12"),
        ),
        (
            "/admin/availability/blocks",
            format!("csrf={csrf}&scope=event&start_date=2026-12-10&end_date=2026-12-12"),
        ),
        (
            "/admin/availability/blocks",
            format!(
                "csrf={csrf}&scope=event&event_type_id=&start_date=2026-12-10&end_date=2026-12-12"
            ),
        ),
        (
            "/admin/availability/blocks",
            format!("csrf={csrf}&start_date=2026-12-10&end_date=2026-12-12"),
        ),
        (
            "/admin/availability/blocks",
            format!(
                "csrf={csrf}&scope=event&event_type_id=999999&start_date=2026-12-10&end_date=2026-12-12"
            ),
        ),
    ];
    for (path, body) in invalid_requests {
        let response = admin_request(&app, "POST", path, Some(&body), Some(&cookie)).await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let response_text = response.body.to_lowercase();
        for forbidden in [
            "sqlx",
            "sqlite",
            "database error",
            "foreign key",
            "unique constraint",
        ] {
            assert!(
                !response_text.contains(forbidden),
                "database details leaked in response: {forbidden}"
            );
        }
    }

    let (global_rules, event_rules, overrides): (i64, i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL), \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NOT NULL), \
         (SELECT COUNT(*) FROM date_overrides)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((global_rules, event_rules, overrides), (5, 0, 0));

    // A global scope never turns the supplied event id into an event row.
    let global_weekly = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly/save",
        Some(&format!(
            "csrf={csrf}&scope=global&event_type_id={event_id}&day_0=on&start_0=08:00&end_0=09:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(global_weekly.status, StatusCode::SEE_OTHER);
    let global_block = admin_request(
        &app,
        "POST",
        "/admin/availability/blocks",
        Some(&format!(
            "csrf={csrf}&scope=global&event_type_id={event_id}&start_date=2026-12-10&end_date=2026-12-12"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(global_block.status, StatusCode::SEE_OTHER);
    let (event_rules, override_scope): (i64, Option<i64>) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NOT NULL), \
         (SELECT event_type_id FROM date_overrides WHERE date = '2026-12-10')",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(event_rules, 0);
    assert_eq!(override_scope, None);
}

#[tokio::test]
async fn removed_single_day_and_override_routes_answer_404() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // REQ-A2: the obsolete routes are removed from the router.
    let old_weekly = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly",
        Some(&format!(
            "csrf={csrf}&scope=global&day=monday&start=08:00&end=09:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(old_weekly.status, StatusCode::NOT_FOUND);
    let old_override = admin_request(
        &app,
        "POST",
        "/admin/availability/overrides",
        Some(&format!(
            "csrf={csrf}&scope=global&date=2026-12-10&kind=blocked"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(old_override.status, StatusCode::NOT_FOUND);

    let (global_rules, overrides): (i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL), \
         (SELECT COUNT(*) FROM date_overrides)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(
        (global_rules, overrides),
        (5, 0),
        "removed routes wrote nothing"
    );
}

#[tokio::test]
async fn block_delete_removes_only_its_own_days() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // Two overlapping global blocks: A covers 24–26, B covers 25–27.
    for (start, end) in [("2026-12-24", "2026-12-26"), ("2026-12-25", "2026-12-27")] {
        let response = admin_request(
            &app,
            "POST",
            "/admin/availability/blocks",
            Some(&format!(
                "csrf={csrf}&scope=global&start_date={start}&end_date={end}"
            )),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
    }
    let blocks = sqlx::query_as::<_, (String, String)>(
        "SELECT block_id, MIN(date) FROM date_overrides \
         WHERE block_id IS NOT NULL GROUP BY block_id ORDER BY MIN(date)",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(blocks.len(), 2, "two overlapping blocks coexist");
    let (block_a, block_b) = (&blocks[0].0, &blocks[1].0);
    assert_ne!(block_a, block_b);

    // Deleting A leaves B's days (including the shared 25–26) intact.
    let deleted = admin_request(
        &app,
        "POST",
        &format!("/admin/availability/blocks/{block_a}/delete"),
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    let remaining = sqlx::query_as::<_, (String, String)>(
        "SELECT date, block_id FROM date_overrides ORDER BY date",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(remaining.len(), 3, "only block B's rows remain");
    assert!(remaining.iter().all(|r| &r.1 == block_b));
    assert_eq!(remaining[0].0, "2026-12-25");
    assert_eq!(remaining[2].0, "2026-12-27");

    // Unknown block → 404; missing confirmation → 403 (calendars pattern).
    let unknown = admin_request(
        &app,
        "POST",
        "/admin/availability/blocks/deadbeefdeadbeef/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let unconfirmed = admin_request(
        &app,
        "POST",
        &format!("/admin/availability/blocks/{block_b}/delete"),
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(unconfirmed.status, StatusCode::FORBIDDEN);
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM date_overrides")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 3, "refused deletions wrote nothing");
}

#[tokio::test]
async fn authenticated_create_calendar_connection_persists_without_disclosing_password() {
    const PASSWORD: &str = "caldav-secret-do-not-render";
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let anonymous = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some("base_url=https%3A%2F%2Fcaldav.example.com%2Fdav&username=alice&password=secret"),
        None,
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");

    let forged = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some(&format!(
            "csrf=wrong&base_url=https%3A%2F%2Fcaldav.example.com%2Fdav&username=alice&password={PASSWORD}"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);

    let created = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some(&format!(
            "csrf={csrf}&base_url=https%3A%2F%2Fcaldav.example.com%2Fdav&username=alice&password={PASSWORD}&allow_private=1"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(created.status, StatusCode::SEE_OTHER);
    assert_eq!(created.headers.get("location").unwrap(), "/admin/calendars");

    let (url, username, password, enabled, allow_private): (String, String, Vec<u8>, i64, i64) =
        sqlx::query_as(
            "SELECT base_url, username, password_bytes, enabled, allow_private \
         FROM calendar_connections WHERE username = 'alice'",
        )
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(url, "https://caldav.example.com/dav");
    assert_eq!(username, "alice");
    assert_ne!(
        password,
        PASSWORD.as_bytes(),
        "stored blob must differ from the plaintext password"
    );
    assert_eq!(
        bookie::crypto::decrypt_stored(&password)
            .expect("stored blob decrypts under the provisioned key"),
        PASSWORD.as_bytes(),
        "decrypted blob must equal the submitted password"
    );
    assert_eq!((enabled, allow_private), (1, 1));

    let page = admin_request(&app, "GET", "/admin/calendars", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("https://caldav.example.com/dav"));
    assert!(page.body.contains("alice"));
    assert!(!page.body.contains(PASSWORD));
    assert!(!page.body.contains("password_bytes"));
    assert!(!page.body.contains("secret-do-not-render"));
    assert!(!created.body.contains(PASSWORD));
    assert!(!forged.body.contains(PASSWORD));
}

async fn insert_calendar(store: &bookie::db::Store, id: i64, password: &[u8]) {
    sqlx::query(
        "INSERT INTO calendar_connections (id, base_url, username, password_bytes, enabled) \
         VALUES (?, 'https://caldav.example.com/dav', 'alice', ?, 1)",
    )
    .bind(id)
    .bind(password)
    .execute(store.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn calendar_edit_retains_or_replaces_password_without_disclosure() {
    const OLD: &[u8] = b"old-caldav-secret";
    const NEW: &str = "new-caldav-secret";
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    // SEC-04: a stored connection holds an encrypted blob, never plaintext.
    // The fixture blob is minted under the provisioned key
    // (BOOKIE_CALDAV_KEY_FILE) so the retention assertion can require a blob
    // that differs from the clear password yet decrypts back to it.
    let old_blob =
        bookie::crypto::encrypt_stored(OLD).expect("fixture blob minted under the provisioned key");
    insert_calendar(&store, 41, &old_blob).await;

    let retained = admin_request(
        &app,
        "POST",
        "/admin/calendars/41/edit",
        Some(&format!(
            "csrf={csrf}&base_url=https%3A%2F%2Fcaldav.example.com%2Fnew&username=alice&password="
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(retained.status, StatusCode::SEE_OTHER);
    let (password, url): (Vec<u8>, String) =
        sqlx::query_as("SELECT password_bytes, base_url FROM calendar_connections WHERE id = 41")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(password, old_blob);
    assert_ne!(password, OLD);
    assert_eq!(bookie::crypto::decrypt_stored(&password).unwrap(), OLD);
    assert_eq!(url, "https://caldav.example.com/new");

    let replaced = admin_request(
        &app,
        "POST",
        "/admin/calendars/41/edit",
        Some(&format!(
            "csrf={csrf}&base_url=https%3A%2F%2Fcaldav.example.com%2Fnew&username=alice&password={NEW}"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(replaced.status, StatusCode::SEE_OTHER);
    let (password,): (Vec<u8>,) =
        sqlx::query_as("SELECT password_bytes FROM calendar_connections WHERE id = 41")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_ne!(password, NEW.as_bytes());
    assert_eq!(
        bookie::crypto::decrypt_stored(&password).unwrap(),
        NEW.as_bytes()
    );
    assert!(!retained.body.contains("old-caldav-secret"));
    assert!(!replaced.body.contains(NEW));

    let page = admin_request(&app, "GET", "/admin/calendars", None, Some(&cookie)).await;
    assert!(!page.body.contains(NEW));
    assert!(!page.body.contains("old-caldav-secret"));
}

#[tokio::test]
async fn calendar_edit_retains_null_password_bytes() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    sqlx::query(
        "INSERT INTO calendar_connections (id, base_url, username, password_bytes, enabled) \
         VALUES (43, 'https://caldav.example.com/dav', 'alice', NULL, 1)",
    )
    .execute(store.pool())
    .await
    .unwrap();

    let response = admin_request(
        &app,
        "POST",
        "/admin/calendars/43/edit",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=alice&password=&allow_private=1"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let (password_is_null, url): (bool, String) = sqlx::query_as(
        "SELECT password_bytes IS NULL, base_url FROM calendar_connections WHERE id = 43",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert!(password_is_null, "empty password must preserve NULL");
    assert_eq!(url, "http://127.0.0.1/dav");
}

#[tokio::test]
async fn calendar_url_validation_uses_ssrf_decisions_without_external_dns() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    insert_calendar(&store, 44, b"secret").await;

    let blocked_create = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=blocked&password=secret"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(blocked_create.status, StatusCode::UNPROCESSABLE_ENTITY);

    let allowed_create = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=allowed&password=secret&allow_private=1"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(allowed_create.status, StatusCode::SEE_OTHER);

    let blocked_edit = admin_request(
        &app,
        "POST",
        "/admin/calendars/44/edit",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=alice&password="
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(blocked_edit.status, StatusCode::UNPROCESSABLE_ENTITY);

    let allowed_edit = admin_request(
        &app,
        "POST",
        "/admin/calendars/44/edit",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=alice&password=&allow_private=1"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(allowed_edit.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn calendar_url_validation_rejects_unsafe_urls_without_writing() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let unsafe_urls = [
        "ftp://caldav.example.com/dav",
        "https://user:password@caldav.example.com/dav",
        "https://caldav.example.com/dav#fragment",
        "http://127.0.0.1/dav",
        "http://10.0.0.5/dav",
        "not a url",
    ];
    for (index, url) in unsafe_urls.into_iter().enumerate() {
        let body = format!(
            "csrf={csrf}&base_url={}&username=user{index}&password=secret",
            urlencoding(url)
        );
        let response =
            admin_request(&app, "POST", "/admin/calendars", Some(&body), Some(&cookie)).await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY, "{url}");
        assert!(!response.body.contains("secret"));
    }
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendar_connections")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);

    let allowed = admin_request(
        &app,
        "POST",
        "/admin/calendars",
        Some(&format!(
            "csrf={csrf}&base_url=http%3A%2F%2F127.0.0.1%2Fdav&username=lan&password=secret&allow_private=1"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(allowed.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn calendar_delete_preserves_historical_booking_pointers() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    insert_calendar(&store, 42, b"secret").await;
    sqlx::query(
        "INSERT INTO calendars (id, connection_id, url, display_name) \
         VALUES (7, 42, 'https://caldav.example.com/dav/personal/', 'Personal')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types LIMIT 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let booking = models::insert_booking(
        store.pool(),
        event_id,
        "2026-12-07T09:00:00",
        "2026-12-07T09:30:00",
        "Europe/Paris",
        "2026-12-07T08:00:00",
        "2026-12-07T08:30:00",
        "Alice",
        "alice@example.com",
        "[]",
        "private notes",
        None,
        &models::sha256_hex("secret"),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE bookings SET calendar_href = ?, calendar_etag = ? WHERE id = ?")
        .bind("https://caldav.example.com/dav/personal/booking.ics")
        .bind("etag-123")
        .bind(booking.id)
        .execute(store.pool())
        .await
        .unwrap();

    let response = admin_request(
        &app,
        "POST",
        "/admin/calendars/42/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let (connections, calendars): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM calendar_connections WHERE id = 42), \
         (SELECT COUNT(*) FROM calendars WHERE id = 7)",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((connections, calendars), (0, 0));
    let (href, etag): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?")
            .bind(booking.id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(
        href.as_deref(),
        Some("https://caldav.example.com/dav/personal/booking.ics")
    );
    assert_eq!(etag.as_deref(), Some("etag-123"));
}

#[tokio::test]
async fn email_template_override_is_saved_and_rendered_with_allowlisted_fields() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg.clone());
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let body = "<p>CUSTOM {{ attendee_name }} / {{ event_title }}</p>";
    let response = admin_request(
        &app,
        "POST",
        "/admin/templates/confirmation/edit",
        Some(&format!("csrf={csrf}&body={}", urlencoding(body))),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let (kind, saved): (String, String) =
        sqlx::query_as("SELECT kind, body FROM email_templates WHERE kind = 'confirmation'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(kind, "confirmation");
    assert_eq!(saved, body);

    let event = models::event_type_by_slug(store.pool(), "30min")
        .await
        .unwrap()
        .unwrap();
    let booking = models::insert_booking(
        store.pool(),
        event.id,
        "2026-12-07T09:00:00",
        "2026-12-07T09:30:00",
        "Europe/Paris",
        "2026-12-07T08:00:00",
        "2026-12-07T08:30:00",
        "Alice",
        "alice@example.com",
        "[\"other@example.com\"]",
        "CONFIDENTIAL-NOTES",
        None,
        &models::sha256_hex("secret"),
    )
    .await
    .unwrap();
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .unwrap();
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).unwrap();
    assert!(email.html.contains("CUSTOM Alice / 30 Minute Meeting"));
    assert!(!email.html.contains("other@example.com"));
    assert!(!email.html.contains("CONFIDENTIAL-NOTES"));
}

#[tokio::test]
async fn invalid_email_templates_are_rejected_and_invalid_stored_override_falls_back() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg.clone());
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    for (kind, body) in [
        ("confirmation", "<p>{{ notes }}</p>"),
        ("cancellation", "<p>{{ attendees_json }}</p>"),
        ("reschedule", "<p>{{ attendee_name }"),
    ] {
        let response = admin_request(
            &app,
            "POST",
            &format!("/admin/templates/{kind}/edit"),
            Some(&format!("csrf={csrf}&body={}", urlencoding(body))),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(!response.body.contains("{{ notes }}"));
        assert!(!response.body.contains("{{ attendees_json }}"));
    }
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM email_templates")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);

    sqlx::query(
        "INSERT INTO email_templates (kind, body) VALUES ('confirmation', '<p>{{ unknown }}</p>')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let event = models::event_type_by_slug(store.pool(), "30min")
        .await
        .unwrap()
        .unwrap();
    let booking = models::insert_booking(
        store.pool(),
        event.id,
        "2026-12-07T09:00:00",
        "2026-12-07T09:30:00",
        "Europe/Paris",
        "2026-12-07T08:00:00",
        "2026-12-07T08:30:00",
        "Alice",
        "alice@example.com",
        "[]",
        "",
        None,
        &models::sha256_hex("secret"),
    )
    .await
    .unwrap();
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .unwrap();
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).unwrap();
    assert!(email.html.contains("You're booked"));
    assert!(!email.html.contains("{{ unknown }}"));

    let page = admin_request(&app, "GET", "/admin/templates", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("invalid") || page.body.contains("Invalid"));
    assert!(!page.body.contains("{{ unknown }}"));
}

#[test]
fn validate_override_accepts_allowed_tokens_and_rejects_private_fields() {
    assert!(validate_override("<p>{{attendee_name}} / {{ event_title }}</p>").is_ok());
    assert!(validate_override("<p>{{ notes }}</p>").is_err());
    assert!(validate_override("<p>{{ attendees_json }}</p>").is_err());
}

#[tokio::test]
async fn email_template_aliases_are_not_routed() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    for uri in [
        "/admin/email-templates",
        "/admin/email-templates/confirmation/edit",
        "/admin/email-templates/confirmation/delete",
    ] {
        let response = admin_request(&app, "GET", uri, None, Some(&cookie)).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{uri}");
    }
    let page = admin_request(&app, "GET", "/admin/templates", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
}

#[tokio::test]
async fn email_template_delete_requires_session_csrf_and_confirmation() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    sqlx::query(
        "INSERT INTO email_templates (kind, body) VALUES ('confirmation', '<p>custom</p>')",
    )
    .execute(store.pool())
    .await
    .unwrap();

    let anonymous = admin_request(
        &app,
        "POST",
        "/admin/templates/confirmation/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        None,
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");

    for form in ["csrf=wrong&confirm=yes", "csrf=CSRF&confirm=no"] {
        let form = form.replace("CSRF", &csrf);
        let response = admin_request(
            &app,
            "POST",
            "/admin/templates/confirmation/delete",
            Some(&form),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
    }
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM email_templates WHERE kind = 'confirmation'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(count, 1, "failed deletes must preserve the override");

    let deleted = admin_request(
        &app,
        "POST",
        "/admin/templates/confirmation/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    assert_eq!(deleted.headers.get("location").unwrap(), "/admin/templates");
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM email_templates WHERE kind = 'confirmation'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(count, 0);
}

fn urlencoding(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
