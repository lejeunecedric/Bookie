//! 06-03 acceptance tests: authenticated booking list and cancellation.
//!
//! These tests drive the production router and inspect the real SQLite state.
//! Each behavior was observed RED before its route/handler existed.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookie::db::Store;
use common::*;
use tower::ServiceExt;

async fn seed_booking(store: &Store, attendee_name: &str) -> i64 {
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', \
         '2026-12-07T08:00:00Z', '2026-12-07T08:30:00Z', ?, 'alice@example.com') \
         RETURNING id",
    )
    .bind(event_id)
    .bind(attendee_name)
    .fetch_one(store.pool())
    .await
    .unwrap();
    booking_id
}

async fn seed_outbox(
    store: &Store,
    booking_id: i64,
    kind: &str,
    status: &str,
    last_error: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO email_outbox (booking_id, kind, status, attempts, next_retry_at, last_error) \
         VALUES (?, ?, ?, 0, '2026-12-07T08:00:00', ?)",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(status)
    .bind(last_error)
    .execute(store.pool())
    .await
    .unwrap();
}

async fn enable_write_back(store: &Store) {
    sqlx::query("INSERT INTO calendar_connections (base_url, username) VALUES ('https://caldav.example.test/', 'fixture')")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) \
         VALUES ((SELECT id FROM calendar_connections), 'https://caldav.example.test/work/', 'Work', 1)",
    )
    .execute(store.pool())
    .await
    .unwrap();
}

async fn admin_get_with_header(
    app: &axum::Router,
    uri: &str,
    header_name: &'static str,
    header_value: &'static str,
) -> AdminResponse {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .header(header_name, header_value)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    AdminResponse {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

#[tokio::test]
async fn authenticated_list_renders_status_and_pending_calendar_sync() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Alice").await;
    seed_outbox(&store, booking_id, "calendar_create", "pending", None).await;

    let anonymous = admin_request(&app, "GET", "/admin/bookings", None, None).await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");

    let fragment = admin_get_with_header(&app, "/admin/bookings", "hx-request", "true").await;
    assert_eq!(fragment.status, StatusCode::UNAUTHORIZED);

    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let page = admin_request(&app, "GET", "/admin/bookings", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Alice"));
    assert!(page.body.contains("confirmed"));
    assert!(page.body.contains("Calendar sync pending"));
    assert!(
        page.body
            .contains(&format!("/admin/bookings/{booking_id}/cancel"))
    );
}

#[tokio::test]
async fn list_marks_failed_sync_without_leaking_internal_details() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Bob").await;
    seed_outbox(
        &store,
        booking_id,
        "calendar_create",
        "dead",
        Some("internal SQL failure"),
    )
    .await;
    sqlx::query("UPDATE bookings SET calendar_href = ? WHERE id = ?")
        .bind("https://caldav.internal/private/event.ics")
        .bind(booking_id)
        .execute(store.pool())
        .await
        .unwrap();

    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let page = admin_request(&app, "GET", "/admin/bookings", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Calendar sync failed"));
    assert!(!page.body.contains("internal SQL failure"));
    assert!(!page.body.contains("caldav.internal"));
    assert!(!page.body.contains("SELECT"));
}

#[tokio::test]
async fn cancel_confirmation_requires_explicit_csrf_form_without_mutating() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Carol").await;
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let anonymous = admin_request(
        &app,
        "GET",
        &format!("/admin/bookings/{booking_id}/cancel"),
        None,
        None,
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");

    let confirmation = admin_request(
        &app,
        "GET",
        &format!("/admin/bookings/{booking_id}/cancel"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(confirmation.status, StatusCode::OK);
    assert!(confirmation.body.contains("Cancel booking"));
    assert!(confirmation.body.contains("method=\"post\""));
    assert!(confirmation.body.contains("name=\"csrf\""));
    assert!(
        confirmation
            .body
            .contains(&format!("action=\"/admin/bookings/{booking_id}/cancel\""))
    );
    assert!(confirmation.body.contains(&csrf));

    let (status, cancelled_at): (String, Option<String>) =
        sqlx::query_as("SELECT status, cancelled_at FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(status, "confirmed");
    assert!(cancelled_at.is_none());
    let (outbox_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM email_outbox")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(outbox_count, 0);
}

#[tokio::test]
async fn cancel_rejects_missing_invalid_and_cross_session_csrf() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Dan").await;
    enable_write_back(&store).await;
    let (first_cookie, first_csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let (second_cookie, _second_csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let uri = format!("/admin/bookings/{booking_id}/cancel");

    let missing = admin_request(&app, "POST", &uri, Some(""), Some(&first_cookie)).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let invalid = admin_request(&app, "POST", &uri, Some("csrf=wrong"), Some(&first_cookie)).await;
    assert_eq!(invalid.status, StatusCode::FORBIDDEN);

    let cross_session = admin_request(
        &app,
        "POST",
        &uri,
        Some(&format!("csrf={first_csrf}")),
        Some(&second_cookie),
    )
    .await;
    assert_eq!(cross_session.status, StatusCode::FORBIDDEN);

    let (status,): (String,) = sqlx::query_as("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(status, "confirmed");
    let (outbox_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM email_outbox")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(outbox_count, 0);
}

#[tokio::test]
async fn cancel_preserves_booking_and_drives_outbox_calendar_saga() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Eve").await;
    seed_outbox(&store, booking_id, "calendar_create", "pending", None).await;
    seed_outbox(&store, booking_id, "reminder_24h", "pending", None).await;
    enable_write_back(&store).await;
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let response = admin_request(
        &app,
        "POST",
        &format!("/admin/bookings/{booking_id}/cancel"),
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(response.headers.get("location").unwrap(), "/admin/bookings");

    let (status, cancelled_at, rows): (String, Option<String>, i64) = sqlx::query_as(
        "SELECT status, cancelled_at, (SELECT COUNT(*) FROM bookings WHERE id = ?) \
         FROM bookings WHERE id = ?",
    )
    .bind(booking_id)
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(status, "cancelled");
    assert!(cancelled_at.is_some());
    assert_eq!(rows, 1, "historical booking row must remain inspectable");

    let (cancellation, calendar_delete, retired_create, retired_reminder): (
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'cancellation' AND status = 'pending'), \
         (SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'calendar_delete' AND status = 'pending'), \
         (SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'calendar_create' AND status = 'dead' AND last_error = 'booking cancelled'), \
         (SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'reminder_24h' AND status = 'dead' AND last_error = 'booking cancelled')",
    )
    .bind(booking_id)
    .bind(booking_id)
    .bind(booking_id)
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!((cancellation, calendar_delete), (1, 1));
    assert_eq!((retired_create, retired_reminder), (1, 1));

    let list = admin_request(&app, "GET", "/admin/bookings", None, Some(&cookie)).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("Eve"));
    assert!(list.body.contains("cancelled"));
}
