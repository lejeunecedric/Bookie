//! 05-06 acceptance tests: booking-transaction seeding of the calendar
//! saga rows (D-29, CAL-04/05/06 seeding half). The saga that CONSUMES
//! these rows is 05-05; reconciliation is 05-07 — this file only proves
//! the seeds land atomically in the booking/reschedule/cancel
//! transactions and that the default config seeds NOTHING (D-33).
//!
//! Fixed clock: 2026-12-07T08:00:00Z = 09:00 Europe/Paris (CET = UTC+1),
//! the shared harness clock. Write-back ENABLED fixtures seed a
//! calendar_connections + calendars row with write_back = 1 directly
//! (write_back_count == 1); the DEFAULT fixture has no calendars rows at
//! all (write_back_count == 0 ⇒ every seed gated off).

mod common;

use axum::Router;
use axum::http::StatusCode;
use bookie::db::outbox::{self, OutboxRow};
use common::*;
use sqlx::Row;
use sqlx::sqlite::SqlitePool;

/// Fetch every outbox row (house style: SQL via the store's pool).
async fn outbox_rows(pool: &SqlitePool) -> Vec<OutboxRow> {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("probe email_outbox")
}

/// Book a slot through the REAL handler; returns the booking id parsed
/// from the redirect Location (the tests/outbox_seeding.rs pattern).
async fn book_slot(app: &Router, slot: &str, name: &str) -> i64 {
    let form = format!("name={name}&email={name}@example.com&slot={slot}");
    let (status, _, location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "booking must succeed");
    let location = location.expect("Location header on success");
    let path = location.split('?').next().unwrap();
    path.rsplit('/')
        .next()
        .unwrap()
        .parse()
        .expect("booking id in Location")
}

/// Write-back ENABLED fixture: one connection + one calendars row with
/// write_back = 1 seeded directly (D-28: write_back_count == 1).
async fn enable_write_back(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO calendar_connections (base_url, username, enabled) \
         VALUES ('https://cal.example.com', 'fixture', 1)",
    )
    .execute(pool)
    .await
    .expect("seed calendar connection");
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, write_back) \
         VALUES (1, 'https://cal.example.com/cal/', 'Fixture Cal', 1)",
    )
    .execute(pool)
    .await
    .expect("seed write-back calendar");
}

/// Direct outbox row seed (store-level fixture; kind is free TEXT).
async fn seed_row(pool: &SqlitePool, booking_id: i64, kind: &str, status: &str, attempts: i64) {
    sqlx::query(
        "INSERT INTO email_outbox (booking_id, kind, status, attempts, next_retry_at) \
         VALUES (?, ?, ?, ?, '2026-12-07T08:00:00')",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(status)
    .bind(attempts)
    .execute(pool)
    .await
    .expect("seed outbox row");
}

// ── Task 1: outbox helpers (store level) ─────────────────────────────────

/// CR-01 calendar idiom: cancel retires ONLY the pending calendar rows —
/// pending calendar_create + calendar_update go 'dead' with the static
/// class 'booking cancelled'; a pending EMAIL row (confirmation) and a
/// 'done' calendar row are NEVER touched; the retired count is returned.
#[tokio::test]
async fn cancel_retires_pending_calendar_rows_only() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Alice").await;
    // The real flow already seeded a pending 'confirmation' email row.
    seed_row(&pool, booking_id, "calendar_create", "pending", 0).await;
    seed_row(&pool, booking_id, "calendar_update", "pending", 3).await;
    seed_row(&pool, booking_id, "calendar_create", "done", 1).await;

    let retired = outbox::cancel_pending_calendar_rows(&pool, booking_id)
        .await
        .expect("retire calendar rows");
    assert_eq!(retired, 2, "exactly the two pending calendar rows");

    let rows = outbox_rows(&pool).await;
    let calendar: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| r.kind.starts_with("calendar_"))
        .collect();
    let dead: Vec<&OutboxRow> = calendar
        .iter()
        .copied()
        .filter(|r| r.status == "dead")
        .collect();
    assert_eq!(
        dead.len(),
        2,
        "both pending calendar rows retired: {rows:?}"
    );
    for row in &dead {
        assert_eq!(
            row.last_error.as_deref(),
            Some("booking cancelled"),
            "static cancel class"
        );
    }
    let done = calendar
        .iter()
        .find(|r| r.status == "done")
        .expect("the done calendar row survives");
    assert_eq!(done.kind, "calendar_create");
    let confirmation = rows
        .iter()
        .find(|r| r.kind == "confirmation")
        .expect("the confirmation email row exists");
    assert_eq!(
        confirmation.status, "pending",
        "email kinds are NEVER touched by the calendar retirement"
    );
}

/// CR-02: cancel retires pending AND sending creates/updates. A claimed
/// CalDAV call may finish after cancellation; its late resolution must not
/// re-arm the row or overwrite the cancellation state. calendar_delete is
/// seeded separately and is NOT retired by this helper.
#[tokio::test]
async fn cancel_retires_sending_create_update_but_not_delete() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);
    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Sending").await;

    seed_row(&pool, booking_id, "calendar_create", "sending", 1).await;
    seed_row(&pool, booking_id, "calendar_update", "sending", 2).await;
    seed_row(&pool, booking_id, "calendar_delete", "pending", 0).await;
    sqlx::query("UPDATE email_outbox SET status = 'sending', attempts = 1 WHERE booking_id = ? AND kind = 'confirmation'")
        .bind(booking_id)
        .execute(&pool)
        .await
        .expect("claim existing confirmation row");

    let retired = outbox::cancel_pending_calendar_rows(&pool, booking_id)
        .await
        .expect("retire claimed calendar rows");
    assert_eq!(retired, 2);

    let rows = outbox_rows(&pool).await;
    for kind in ["calendar_create", "calendar_update"] {
        let row = rows.iter().find(|r| r.kind == kind).expect("calendar row");
        assert_eq!(row.status, "dead");
        assert_eq!(row.last_error.as_deref(), Some("booking cancelled"));
    }
    assert_eq!(
        rows.iter()
            .find(|r| r.kind == "calendar_delete")
            .expect("delete row")
            .status,
        "pending"
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.kind == "confirmation")
            .expect("email row")
            .status,
        "sending"
    );
}

/// PD-36 UPDATE-not-reseed: retarget moves a pending calendar_create row
/// to calendar_update IN PLACE — attempts history preserved, still
/// pending; a 'done' create row is NEVER touched.
#[tokio::test]
async fn retarget_moves_pending_create_to_update() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Bob").await;
    seed_row(&pool, booking_id, "calendar_create", "pending", 2).await;
    seed_row(&pool, booking_id, "calendar_create", "done", 1).await;

    let retargeted = outbox::retarget_pending_calendar_create(&pool, booking_id)
        .await
        .expect("retarget pending create");
    assert_eq!(retargeted, 1, "exactly the one pending create row");

    let rows = outbox_rows(&pool).await;
    let updated = rows
        .iter()
        .find(|r| r.kind == "calendar_update")
        .expect("the pending create became calendar_update");
    assert_eq!(updated.status, "pending", "re-target keeps it pending");
    assert_eq!(updated.attempts, 2, "attempts history preserved (PD-36)");
    let done = rows
        .iter()
        .find(|r| r.kind == "calendar_create" && r.status == "done")
        .expect("the done create row is untouched");
    assert_eq!(done.attempts, 1);
}

/// D-28/D-29 seed gate: write_back_enabled is true iff exactly one
/// calendars row carries write_back = 1 (models::write_back_count == 1).
#[tokio::test]
async fn write_back_enabled_gate_follows_the_count() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();

    assert!(
        !outbox::write_back_enabled(&pool).await.expect("gate read"),
        "default fixture: no calendars rows ⇒ disabled"
    );

    enable_write_back(&pool).await;
    assert!(
        outbox::write_back_enabled(&pool).await.expect("gate read"),
        "one write_back = 1 row ⇒ enabled"
    );
}

// ── Task 2: book/reschedule/cancel flow seeding ───────────────────────────

/// CAL-05 cancellation parity: with write-back enabled, the public token
/// cancellation preserves the booking/outbox saga rows and consumes its token.
/// This is a coverage lock for the shared booking::service cancellation path.
#[tokio::test]
async fn public_cancel_preserves_booking_outbox_saga_and_consumes_token() {
    let cfg = test_runtime_config();
    let cancellation_email = cfg.email.cancellation.enabled;
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    // Seed pending rows directly: book() only seeds reminders whose fire time
    // is in the future, and the fixed test slot is too close.
    sqlx::query(
        "INSERT INTO email_outbox (booking_id, kind, status, attempts, next_retry_at) \
         VALUES (?, 'reminder_24h', 'pending', 0, '2026-12-08T09:00:00')",
    )
    .bind(booking_id)
    .execute(&pool)
    .await
    .expect("seed pending reminder");
    let cancel_url = extract_link(&body, "Cancel");
    let token = cancel_url.split("?t=").nth(1).expect("cancel token in URL");
    let (status, _page) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");

    let (status, cancelled_at): (String, Option<String>) =
        sqlx::query_as("SELECT status, cancelled_at FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(&pool)
            .await
            .expect("booking row");
    assert_eq!(status, "cancelled");
    assert!(cancelled_at.is_some());

    let token_used: Option<String> =
        sqlx::query("SELECT used_at FROM booking_tokens WHERE booking_id = ? AND kind = 'cancel'")
            .bind(booking_id)
            .fetch_one(&pool)
            .await
            .expect("cancel token row")
            .get("used_at");
    assert!(
        token_used.is_some(),
        "the cancel token must be consumed in the same transaction"
    );

    let rows = outbox_rows(&pool).await;
    let deletes: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| r.booking_id == booking_id && r.kind == "calendar_delete")
        .collect();
    assert_eq!(
        deletes.len(),
        1,
        "exactly one calendar_delete row: {rows:?}"
    );
    assert_eq!(deletes[0].status, "pending");

    let retired: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| {
            r.booking_id == booking_id
                && (r.kind == "calendar_create" || r.kind == "reminder_24h")
                && r.status == "dead"
        })
        .collect();
    assert_eq!(
        retired.len(),
        2,
        "calendar and reminder rows retired: {rows:?}"
    );
    assert!(
        retired
            .iter()
            .all(|r| r.last_error.as_deref() == Some("booking cancelled"))
    );

    let confirmation = rows
        .iter()
        .find(|r| r.booking_id == booking_id && r.kind == "confirmation")
        .expect("confirmation row untouched");
    assert_eq!(confirmation.status, "pending");
    let cancellation = rows
        .iter()
        .find(|r| r.booking_id == booking_id && r.kind == "cancellation");
    if cancellation_email {
        assert_eq!(
            cancellation.expect("cancellation email row").status,
            "pending"
        );
    } else {
        assert!(cancellation.is_none(), "disabled ⇒ no cancellation row");
    }

    // Replaying the consumed link must not create another saga row.
    let (status, _page) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(outbox_rows(&pool).await.len(), rows.len());

    // Keep the token binding explicit even if the URL format changes.
    assert!(!token.is_empty());
}

/// Helper: book a slot through the real handler and follow the confirmation
/// Location. Returns (booking_id, confirmation body).
async fn book_and_confirm(app: &Router, slot: &str, name: &str) -> (i64, String) {
    let form = format!("name={name}&email={name}@example.com&slot={slot}");
    let (status, _, location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();
    let (status, body) = get(app, &location).await;
    assert_eq!(status, StatusCode::OK);
    (booking_id, body)
}

/// Find the link text, then look for the href before it (the
/// tests/self_service.rs pattern; local to this file).
fn extract_link(body: &str, link_text: &str) -> String {
    let search = format!(">{}<", link_text);
    let idx = body
        .find(&search)
        .unwrap_or_else(|| panic!("link text '{}' not found", link_text));
    let before = &body[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let href_content = &before[href_start + 6..];
    let href_end = href_content.find('"').expect("href end not found");
    href_content[..href_end].to_string()
}

/// Drive the reschedule token flow: GET the picker, then POST the move.
async fn reschedule_to(app: &Router, reschedule_url: &str, slot: &str) -> String {
    let (status, _picker) = get(app, reschedule_url).await;
    assert_eq!(status, StatusCode::OK, "reschedule picker must render");
    let form = format!("name=Alice&email=Alice@example.com&slot={slot}");
    let (status, body, _) = post_form(app, reschedule_url, &form).await;
    assert_eq!(status, StatusCode::OK, "reschedule must succeed: {body}");
    body
}

/// CAL-04 + D-33: with write-back ENABLED, book() seeds exactly one
/// pending calendar_create row INSIDE the claim transaction (due at
/// booking); with write-back DISABLED (default fixture) the booking still
/// succeeds and seeds ZERO calendar rows.
#[tokio::test]
async fn book_seeds_calendar_create_atomically() {
    // Enabled fixture.
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Alice").await;
    let (status,): (String,) = sqlx::query_as("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(&pool)
        .await
        .expect("booking row");
    assert_eq!(status, "confirmed", "booking must succeed");

    let rows = outbox_rows(&pool).await;
    let creates: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| r.kind == "calendar_create")
        .collect();
    assert_eq!(
        creates.len(),
        1,
        "exactly one calendar_create row: {rows:?}"
    );
    assert_eq!(creates[0].booking_id, booking_id);
    assert_eq!(creates[0].status, "pending");
    assert!(
        creates[0].next_retry_at.as_str() <= "2026-12-07T08:00:00",
        "calendar_create is due at booking (next_retry_at = now): {}",
        creates[0].next_retry_at
    );

    // Disabled fixture (default config ⇒ D-33 no-op proof).
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Bob").await;
    let (status,): (String,) = sqlx::query_as("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(&pool)
        .await
        .expect("booking row");
    assert_eq!(
        status, "confirmed",
        "booking must succeed with write-back off"
    );
    let rows = outbox_rows(&pool).await;
    assert!(
        rows.iter().all(|r| !r.kind.starts_with("calendar_")),
        "write-back disabled ⇒ ZERO calendar rows: {rows:?}"
    );
}

/// CAL-05 leg (1): a reschedule move re-targets the PENDING calendar_create
/// row IN PLACE to calendar_update — attempts history preserved, still
/// pending, no duplicate row (PD-36).
#[tokio::test]
async fn reschedule_retargets_pending_create() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    // Simulate prior drain attempts on the pending create row.
    sqlx::query(
        "UPDATE email_outbox SET attempts = 2 WHERE booking_id = ? AND kind = 'calendar_create'",
    )
    .bind(booking_id)
    .execute(&pool)
    .await
    .expect("bump attempts");

    let reschedule_url = extract_link(&body, "Reschedule");
    reschedule_to(&app, &reschedule_url, "2026-12-07T10:30:00").await;

    let rows = outbox_rows(&pool).await;
    let pending_creates = rows
        .iter()
        .filter(|r| {
            r.booking_id == booking_id && r.kind == "calendar_create" && r.status == "pending"
        })
        .count();
    assert_eq!(
        pending_creates, 0,
        "no pending calendar_create may survive the move: {rows:?}"
    );
    let updates: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| r.booking_id == booking_id && r.kind == "calendar_update")
        .collect();
    assert_eq!(
        updates.len(),
        1,
        "the create row became one update row: {rows:?}"
    );
    assert_eq!(updates[0].status, "pending", "re-target keeps it pending");
    assert_eq!(
        updates[0].attempts, 2,
        "attempts history preserved (PD-36): {:?}",
        updates[0]
    );
}

/// CAL-05 leg (2): pointer stored + no pending calendar rows ⇒ the move
/// seeds a plain calendar_update (repeatable notice).
#[tokio::test]
async fn reschedule_seeds_update_when_pointer_stored() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    // The create row already fired (done) and the pointer landed.
    sqlx::query(
        "UPDATE email_outbox SET status = 'done' WHERE booking_id = ? AND kind = 'calendar_create'",
    )
    .bind(booking_id)
    .execute(&pool)
    .await
    .expect("mark create done");
    bookie::db::models::set_calendar_pointer(
        &pool,
        booking_id,
        "https://cal.example.com/cal/event.ics",
        Some("\"etag-1\""),
    )
    .await
    .expect("set pointer");

    let reschedule_url = extract_link(&body, "Reschedule");
    reschedule_to(&app, &reschedule_url, "2026-12-07T10:30:00").await;

    let rows = outbox_rows(&pool).await;
    let updates: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| {
            r.booking_id == booking_id && r.kind == "calendar_update" && r.status == "pending"
        })
        .collect();
    assert_eq!(
        updates.len(),
        1,
        "pointer stored ⇒ exactly one pending calendar_update: {rows:?}"
    );
    assert!(
        rows.iter().all(|r| !(r.booking_id == booking_id
            && r.kind == "calendar_create"
            && r.status == "pending")),
        "no fresh calendar_create while a pointer is stored: {rows:?}"
    );
}

/// CAL-05 leg (3): no pointer + the create row died ⇒ the move seeds a
/// FRESH calendar_create (the event must exist at the NEW time).
#[tokio::test]
async fn reschedule_recreates_when_pointer_missing() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    // The create row died before ever firing; no pointer was ever stored.
    sqlx::query("UPDATE email_outbox SET status = 'dead', last_error = 'simulated failure' WHERE booking_id = ? AND kind = 'calendar_create'")
        .bind(booking_id)
        .execute(&pool)
        .await
        .expect("kill create row");

    let reschedule_url = extract_link(&body, "Reschedule");
    reschedule_to(&app, &reschedule_url, "2026-12-07T10:30:00").await;

    let rows = outbox_rows(&pool).await;
    let pending_creates: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| {
            r.booking_id == booking_id && r.kind == "calendar_create" && r.status == "pending"
        })
        .collect();
    assert_eq!(
        pending_creates.len(),
        1,
        "no pointer ⇒ a fresh pending calendar_create: {rows:?}"
    );
    let dead_creates = rows
        .iter()
        .filter(|r| r.booking_id == booking_id && r.kind == "calendar_create" && r.status == "dead")
        .count();
    assert_eq!(
        dead_creates, 1,
        "the dead row is preserved (dead-letter visibility): {rows:?}"
    );
}

/// CAL-05 cancel + CR-01: the cancel flip transaction seeds one pending
/// calendar_delete AND retires the pending calendar rows to 'dead' with
/// the static class 'booking cancelled'; the cancellation EMAIL row
/// behavior is unchanged.
#[tokio::test]
async fn cancel_seeds_delete_and_retires_pending() {
    let cfg = test_runtime_config();
    let cancellation_email = cfg.email.cancellation.enabled;
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    enable_write_back(&pool).await;
    let app = router_for(store, cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let cancel_url = extract_link(&body, "Cancel");
    let (status, _page) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");

    let (status,): (String,) = sqlx::query_as("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(&pool)
        .await
        .expect("booking row");
    assert_eq!(status, "cancelled");

    let rows = outbox_rows(&pool).await;
    let deletes: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| r.booking_id == booking_id && r.kind == "calendar_delete")
        .collect();
    assert_eq!(
        deletes.len(),
        1,
        "exactly one calendar_delete row: {rows:?}"
    );
    assert_eq!(deletes[0].status, "pending");

    let retired: Vec<&OutboxRow> = rows
        .iter()
        .filter(|r| {
            r.booking_id == booking_id
                && (r.kind == "calendar_create" || r.kind == "calendar_update")
                && r.status == "dead"
        })
        .collect();
    assert_eq!(
        retired.len(),
        1,
        "the pending create row is retired: {rows:?}"
    );
    assert_eq!(
        retired[0].last_error.as_deref(),
        Some("booking cancelled"),
        "static cancel class"
    );

    // Email kinds behave exactly as Phase 4.
    let confirmation = rows
        .iter()
        .find(|r| r.booking_id == booking_id && r.kind == "confirmation")
        .expect("confirmation row untouched");
    assert_eq!(confirmation.status, "pending");
    let cancellation = rows
        .iter()
        .find(|r| r.booking_id == booking_id && r.kind == "cancellation");
    if cancellation_email {
        assert_eq!(
            cancellation.expect("cancellation email row").status,
            "pending"
        );
    } else {
        assert!(cancellation.is_none(), "disabled ⇒ no cancellation row");
    }
}

/// D-33 default-config guarantee: the FULL book/reschedule/cancel cycle
/// with the DEFAULT test config seeds ZERO rows with kind LIKE
/// 'calendar_%' — the Phase-1..4 byte-identical behavior.
#[tokio::test]
async fn default_config_seeds_no_calendar_rows() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    let (_booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    let success = reschedule_to(&app, &reschedule_url, "2026-12-07T10:30:00").await;
    let cancel_url = extract_link(&success, "Cancel");
    let (status, _page) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK, "cancel must succeed");

    let rows = outbox_rows(&pool).await;
    assert!(
        rows.iter().all(|r| !r.kind.starts_with("calendar_")),
        "default config ⇒ zero calendar rows after the full cycle: {rows:?}"
    );
}
