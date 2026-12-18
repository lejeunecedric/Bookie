//! 06-02 Task 1 — authenticated dashboard CRUD (DASH-01), first TDD cycle.
//!
//! Behavior-first (D-63): this test was observed RED (route missing → 404
//! from the fallback) before `src/http/admin/event_types.rs` existed, GREEN
//! after. It drives the PRODUCTION router via `tower::ServiceExt::oneshot`
//! with real SQLite state inspection (D-65).

mod common;

use axum::http::StatusCode;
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
async fn availability_rules_and_date_overrides_are_crud_managed() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types LIMIT 1")
        .fetch_one(store.pool())
        .await
        .unwrap();

    let weekly = admin_request(
        &app,
        "POST",
        "/admin/availability/weekly",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}&day=saturday&start=10:00&end=12:00"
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

    let override_response = admin_request(
        &app,
        "POST",
        "/admin/availability/overrides",
        Some(&format!(
            "csrf={csrf}&scope=event&event_type_id={event_id}&date=2026-12-26&kind=blocked"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(override_response.status, StatusCode::SEE_OTHER);
    let (date, kind): (String, String) =
        sqlx::query_as("SELECT date, kind FROM date_overrides WHERE event_type_id = ?")
            .bind(event_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!((date.as_str(), kind.as_str()), ("2026-12-26", "blocked"));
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
async fn weekly_post_preserves_other_days_in_the_same_scope() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();

    for (day, start, end) in [
        ("saturday", "10:00", "12:00"),
        ("sunday", "13:00", "15:00"),
        ("saturday", "11:00", "13:00"),
    ] {
        let response = admin_request(
            &app,
            "POST",
            "/admin/availability/weekly",
            Some(&format!(
                "csrf={csrf}&scope=event&event_type_id={event_id}&day={day}&start={start}&end={end}"
            )),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
    }

    let mut rows = sqlx::query_as::<_, (i64, String, String)>(
        "SELECT day_of_week, start_hhmm, end_hhmm FROM availability_rules \
         WHERE event_type_id = ? ORDER BY day_of_week",
    )
    .bind(event_id)
    .fetch_all(store.pool())
    .await
    .unwrap();
    rows.sort();
    assert_eq!(
        rows,
        vec![
            (5, "11:00".to_string(), "13:00".to_string()),
            (6, "13:00".to_string(), "15:00".to_string()),
        ]
    );
    let (global_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM availability_rules WHERE event_type_id IS NULL")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(
        global_count, 5,
        "the event update must not delete global days"
    );
}

#[tokio::test]
async fn availability_page_lists_existing_rules_for_day_management() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, _) = admin_session(&app, ADMIN_PASSWORD).await;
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

    let page = admin_request(&app, "GET", "/admin/availability", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Global") && page.body.contains("Event"),
        "the admin page must expose both scopes: {}",
        page.body
    );
    assert!(
        page.body.contains("saturday")
            && page.body.contains("10:00")
            && page.body.contains("12:00"),
        "existing rules must be shown for management by day: {}",
        page.body
    );
    assert!(
        page.body.contains("value=\"monday\"") && page.body.contains("value=\"09:00\""),
        "the global fallback rules must also be visible: {}",
        page.body
    );
}

#[tokio::test]
async fn custom_override_requires_start_before_end_without_writing() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    for (date, start, end) in [
        ("2026-12-08", "12:00", "12:00"),
        ("2026-12-09", "13:00", "12:00"),
    ] {
        let response = admin_request(
            &app,
            "POST",
            "/admin/availability/overrides",
            Some(&format!(
                "csrf={csrf}&scope=global&date={date}&kind=custom&start={start}&end={end}"
            )),
            Some(&cookie),
        )
        .await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM date_overrides")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0, "invalid custom ranges must not be inserted");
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
            "/admin/availability/weekly",
            format!("csrf={csrf}&scope=tenant&day=monday&start=08:00&end=09:00"),
        ),
        (
            "/admin/availability/weekly",
            format!("csrf={csrf}&scope=event&day=monday&start=08:00&end=09:00"),
        ),
        (
            "/admin/availability/weekly",
            format!("csrf={csrf}&scope=event&event_type_id=&day=monday&start=08:00&end=09:00"),
        ),
        (
            "/admin/availability/weekly",
            format!("csrf={csrf}&day=monday&start=08:00&end=09:00"),
        ),
        (
            "/admin/availability/weekly",
            format!(
                "csrf={csrf}&scope=event&event_type_id=999999&day=monday&start=08:00&end=09:00"
            ),
        ),
        (
            "/admin/availability/overrides",
            format!("csrf={csrf}&scope=tenant&date=2026-12-10&kind=blocked"),
        ),
        (
            "/admin/availability/overrides",
            format!("csrf={csrf}&scope=event&date=2026-12-10&kind=blocked"),
        ),
        (
            "/admin/availability/overrides",
            format!("csrf={csrf}&scope=event&event_type_id=&date=2026-12-10&kind=blocked"),
        ),
        (
            "/admin/availability/overrides",
            format!("csrf={csrf}&date=2026-12-10&kind=blocked"),
        ),
        (
            "/admin/availability/overrides",
            format!("csrf={csrf}&scope=event&event_type_id=999999&date=2026-12-10&kind=blocked"),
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
        "/admin/availability/weekly",
        Some(&format!(
            "csrf={csrf}&scope=global&event_type_id={event_id}&day=monday&start=08:00&end=09:00"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(global_weekly.status, StatusCode::SEE_OTHER);
    let global_override = admin_request(
        &app,
        "POST",
        "/admin/availability/overrides",
        Some(&format!(
            "csrf={csrf}&scope=global&event_type_id={event_id}&date=2026-12-10&kind=blocked"
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(global_override.status, StatusCode::SEE_OTHER);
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
