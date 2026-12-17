//! 04-04 acceptance tests: router-level outbox seeding proofs (MAIL-01
//! seeding half, MAIL-03, MAIL-05, TM-P4-11/12). Every test drives the
//! REAL booking POST through the production router, then asserts on the
//! email_outbox rows via the store's pool: booking success must leave the
//! confirmation + reminder rows behind it atomically (inside the claim
//! transaction), disabled kinds must leave NONE (PD-39 seed-time
//! enforcement), and a lost race must leave NONE (rollback as a unit).
//!
//! Fixed clock: 2026-12-07T08:00:00Z = 09:00 Europe/Paris (CET = UTC+1).
//! PD-37 note: a reminder row exists only while its fire time is still in
//! the future at booking time — the far-slot tests book ≥ 25 h out so
//! reminder_24h seeds; the near-slot test books +3 h out, where the 24 h
//! reminder would be stale and legitimately does NOT seed. All expected
//! timestamps are DATETIME_FMT ("%Y-%m-%dT%H:%M:%S") UTC strings.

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

/// (kind, next_retry_at) pairs — the full per-row seeding contract
/// (OutboxRow does not implement PartialEq).
fn row_shape(rows: &[OutboxRow]) -> Vec<(String, String)> {
    rows.iter()
        .map(|r| (r.kind.clone(), r.next_retry_at.clone()))
        .collect()
}

/// Book a slot through the REAL handler; returns the booking id parsed
/// from the redirect Location (the tests/self_service.rs pattern).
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

/// MAIL-01 (seeding half) + MAIL-05: a slot ≥ 25 h out seeds exactly
/// three rows — confirmation due IMMEDIATELY (next_retry_at <= now, the
/// locked decision), reminder_24h at utc_start − 24 h and reminder_1h at
/// utc_start − 1 h (D-21 offsets), all pending / attempts = 0, scoped to
/// the new booking.
#[tokio::test]
async fn booking_seeds_confirmation_and_reminders() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    // 2026-12-08T10:00 Paris (CET = UTC+1) = 2026-12-08T09:00Z — 25 h
    // after the fixed clock (2026-12-07T08:00Z), so BOTH reminder fire
    // times are still in the future (PD-37).
    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Alice").await;

    let rows = outbox_rows(&pool).await;
    assert_eq!(rows.len(), 3, "expected exactly 3 seeded rows: {rows:?}");
    for row in &rows {
        assert_eq!(row.booking_id, booking_id, "rows belong to the new booking");
        assert_eq!(row.status, "pending");
        assert_eq!(row.attempts, 0);
    }
    let mut kinds: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["confirmation", "reminder_1h", "reminder_24h"]);

    let confirmation = rows
        .iter()
        .find(|r| r.kind == "confirmation")
        .expect("confirmation row");
    // Locked decision: due IMMEDIATELY — at or before the booking instant.
    assert!(
        confirmation.next_retry_at.as_str() <= "2026-12-07T08:00:00",
        "confirmation must be due at booking: {}",
        confirmation.next_retry_at
    );

    // utc_start = 2026-12-08T09:00:00Z → D-21 offsets as DATETIME_FMT strings.
    let r24 = rows
        .iter()
        .find(|r| r.kind == "reminder_24h")
        .expect("reminder_24h row");
    assert_eq!(r24.next_retry_at, "2026-12-07T09:00:00");
    let r1 = rows
        .iter()
        .find(|r| r.kind == "reminder_1h")
        .expect("reminder_1h row");
    assert_eq!(r1.next_retry_at, "2026-12-08T08:00:00");
}

/// PD-37 at the 24 h boundary: a same-day slot booked +3 h out (12:00
/// Paris = 11:00Z; its reminder_24h fire time 2026-12-06T11:00Z is in
/// the PAST) seeds ONLY the confirmation + reminder_1h (fire
/// 2026-12-07T10:00Z — still future). A slot < 1 h out is not reachable
/// through the availability config, so the rule is proven here at the
/// 24 h boundary — this is the PD-37 rule, not a flaky clock.
#[tokio::test]
async fn near_slot_seeds_confirmation_only() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    book_slot(&app, "2026-12-07T12:00:00", "Bob").await;

    let rows = outbox_rows(&pool).await;
    assert_eq!(
        rows.len(),
        2,
        "PD-37: the stale reminder_24h must NOT seed: {rows:?}"
    );
    let mut kinds: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["confirmation", "reminder_1h"]);
    let r1 = rows
        .iter()
        .find(|r| r.kind == "reminder_1h")
        .expect("reminder_1h row");
    assert_eq!(r1.next_retry_at, "2026-12-07T10:00:00");
}

/// PD-39: enable flags are enforced AT SEED TIME — a disabled kind creates
/// NO row (no zombie pending rows, no drain-side skipping). Full disable
/// (confirmation + reminder off) → booking succeeds, ZERO rows. Partial
/// disable (confirmation off, reminders on) → reminders only.
#[tokio::test]
async fn disabled_kinds_seed_no_rows() {
    // Full disable: both kinds off.
    let mut cfg = test_runtime_config();
    cfg.email.confirmation.enabled = false;
    cfg.email.reminder.enabled = false;
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);
    book_slot(&app, "2026-12-08T10:00:00", "Carol").await;
    let rows = outbox_rows(&pool).await;
    assert!(
        rows.is_empty(),
        "disabled kinds must seed no rows: {rows:?}"
    );

    // Partial disable: confirmation off, reminders on.
    let mut cfg = test_runtime_config();
    cfg.email.confirmation.enabled = false;
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);
    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Dan").await;
    let rows = outbox_rows(&pool).await;
    assert_eq!(rows.len(), 2, "partial disable → reminders only: {rows:?}");
    for row in &rows {
        assert_eq!(row.booking_id, booking_id);
    }
    let mut kinds: Vec<&str> = rows.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["reminder_1h", "reminder_24h"]);
}

/// TM-P4-11 / MAIL-05 atomicity: the SECOND POST for an already-taken
/// slot loses to the arbiter (409 SlotTaken) and rolls back as a unit —
/// it seeds ZERO rows; the table still holds exactly the winner's three.
#[tokio::test]
async fn failed_booking_seeds_no_rows() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    book_slot(&app, "2026-12-08T10:00:00", "Erin").await;
    let before = outbox_rows(&pool).await;
    assert_eq!(before.len(), 3, "the winning booking seeds 3 rows");

    // Same slot again → SlotTaken (the shipped arbiter pattern).
    let form = "name=Frank&email=frank@example.com&slot=2026-12-08T10:00:00";
    let (status, _, _) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "second POST must lose the race"
    );

    let after = outbox_rows(&pool).await;
    assert_eq!(
        after.len(),
        3,
        "the failed attempt must seed nothing (rollback as a unit)"
    );
    assert_eq!(
        row_shape(&after),
        row_shape(&before),
        "no pre-existing row may appear, change, or vanish"
    );
}

/// TM-P4-12 / MAIL-03: dedup is database-enforced. Re-seeding the
/// confirmation for the SAME booking through the store layer (the
/// retry / replay vector) no-ops against ux_outbox_one_shot — COUNT
/// stays 1, the row is not mutated, and the table still holds exactly
/// the three rows the real booking flow seeded.
#[tokio::test]
async fn one_shot_dedup_through_real_flow() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store, cfg);

    let booking_id = book_slot(&app, "2026-12-08T10:00:00", "Gina").await;
    let before = outbox_rows(&pool).await;
    assert_eq!(before.len(), 3, "the real flow seeds 3 rows first");

    // Direct re-seed with a DIFFERENT due time — INSERT OR IGNORE must
    // neither add a row nor mutate the existing one.
    outbox::seed_one_shot(
        &pool,
        booking_id,
        "confirmation",
        fixed_now() + chrono::Duration::hours(60),
    )
    .await
    .expect("re-seed must no-op, not error");

    let after = outbox_rows(&pool).await;
    assert_eq!(after.len(), 3, "the duplicate seed must not add a row");
    let confirmations = after.iter().filter(|r| r.kind == "confirmation").count();
    assert_eq!(confirmations, 1, "exactly one confirmation per booking");
    assert_eq!(
        row_shape(&after),
        row_shape(&before),
        "the ignored seed must not mutate the existing row"
    );
}
