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
