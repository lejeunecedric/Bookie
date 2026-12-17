//! Race proof (BOOK-03, TM-P1-01): 20-way concurrent booking against a single
//! slot on a file-backed WAL store yields exactly one winner. The DB partial
//! unique index `ux_bookings_slot` inside the `BEGIN IMMEDIATE` claim
//! transaction is the arbiter, not application-level checks.
//!
//! PD-23: `connect_memory` pins `max_connections(1)` — 20 tasks would serialize
//! on one connection and the test would prove nothing about the arbiter. We use
//! `Store::connect` on a temp-dir file DB (WAL, busy_timeout 5 s, max_connections 5).

mod common;

use std::sync::Arc;

use bookie::booking::error::BookingError;
use bookie::booking::service::{self, NewBooking, OutboxSeedPolicy};
use bookie::db::{Store, models};
use chrono::NaiveDateTime;
use chrono_tz::Tz;
use common::*;
use tokio::sync::Barrier;

/// Test 1 — 20-way race on the SAME slot: exactly one winner, 19× SlotTaken,
/// 1 DB row. Determinism guard: run the race body 3 times with fresh temp-dir
/// stores so a scheduler-lucky pass cannot mask a flaky arbiter.
#[tokio::test(flavor = "multi_thread")]
async fn twenty_way_race_single_slot_yields_exactly_one_winner() {
    for iteration in 0..3 {
        let dir = temp_dir(&format!("race-iter-{iteration}"));
        let db_path = dir.join("bookie.db");
        let store = Store::connect(&db_path).await.expect("file store");
        let cfg = test_runtime_config();
        models::seed_event_types(store.pool(), &cfg.event_types)
            .await
            .expect("seed event types");
        models::seed_availability(store.pool(), &cfg.availability.weekly)
            .await
            .expect("seed availability");
        models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides)
            .await
            .expect("seed overrides");

        let et = models::event_type_by_slug(store.pool(), "30min")
            .await
            .expect("query event type")
            .expect("30min event type seeded");

        let zone: Tz = "Europe/Paris".parse().unwrap();
        let now = fixed_now(); // 2026-12-07 08:00 UTC = 09:00 Paris
        let local_start =
            NaiveDateTime::parse_from_str("2026-12-07T09:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();

        // 20 tasks, barrier-released, each booking the SAME slot.
        let barrier = Arc::new(Barrier::new(21)); // 20 tasks + 1 for the test
        let mut handles = Vec::new();

        for i in 0..20 {
            let pool = store.pool().clone();
            let et = et.clone();
            let barrier = Arc::clone(&barrier);

            let handle = tokio::spawn(async move {
                let req = NewBooking {
                    event_type: &et,
                    local_start,
                    attendee_name: format!("Attendee {i}"),
                    attendee_email: format!("attendee{i}@example.com"),
                    attendees_json: "[]".to_string(),
                    notes: String::new(),
                };
                barrier.wait().await;
                service::book(
                    &pool,
                    req,
                    &zone,
                    now,
                    None,
                    OutboxSeedPolicy::all_enabled(),
                )
                .await
            });
            handles.push(handle);
        }

        // Release the barrier.
        barrier.wait().await;

        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.await.expect("task panic"));
        }

        // Assert exactly one Ok.
        let ok_count = results.iter().filter(|r| r.is_ok()).count();
        assert_eq!(
            ok_count, 1,
            "iteration {iteration}: expected exactly 1 winner, got {ok_count}"
        );

        // Assert the other 19 are SlotTaken (not Db — a busy error escaping
        // means the arbiter contract leaked).
        let slot_taken_count = results
            .iter()
            .filter(|r| matches!(r, Err(BookingError::SlotTaken)))
            .count();
        assert_eq!(
            slot_taken_count, 19,
            "iteration {iteration}: expected 19 SlotTaken, got {slot_taken_count}"
        );

        // Assert no Db errors (busy_timeout should absorb SQLITE_BUSY).
        let db_error_count = results
            .iter()
            .filter(|r| matches!(r, Err(BookingError::Db(_))))
            .count();
        assert_eq!(
            db_error_count, 0,
            "iteration {iteration}: expected 0 Db errors, got {db_error_count}"
        );

        // Assert the DB holds exactly one active row for (event_type_id, local_start).
        let local_start_s = local_start.format(models::DATETIME_FMT).to_string();
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM bookings WHERE event_type_id = ? AND local_start = ? AND status IN ('pending', 'confirmed')",
        )
        .bind(et.id)
        .bind(&local_start_s)
        .fetch_one(store.pool())
        .await
        .expect("count query");
        assert_eq!(
            count, 1,
            "iteration {iteration}: expected 1 DB row, got {count}"
        );

        // Assert the winner's row id is the one stored.
        let winner = results.iter().find_map(|r| r.as_ref().ok());
        let (stored_id,): (i64,) = sqlx::query_as(
            "SELECT id FROM bookings WHERE event_type_id = ? AND local_start = ? AND status IN ('pending', 'confirmed')",
        )
        .bind(et.id)
        .bind(&local_start_s)
        .fetch_one(store.pool())
        .await
        .expect("stored id query");
        assert_eq!(
            winner.map(|w| w.row.id),
            Some(stored_id),
            "iteration {iteration}: winner id mismatch"
        );

        drop(store);
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Test 2 — 20-way race on 20 DISTINCT slots: all succeed (no false contention).
/// BEGIN IMMEDIATE serialization must not turn legitimate concurrent claims into
/// false SlotTaken errors.
#[tokio::test(flavor = "multi_thread")]
async fn twenty_way_race_distinct_slots_all_succeed() {
    let dir = temp_dir("race-distinct");
    let db_path = dir.join("bookie.db");
    let store = Store::connect(&db_path).await.expect("file store");
    let cfg = test_runtime_config();
    models::seed_event_types(store.pool(), &cfg.event_types)
        .await
        .expect("seed event types");
    models::seed_availability(store.pool(), &cfg.availability.weekly)
        .await
        .expect("seed availability");
    models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides)
        .await
        .expect("seed overrides");

    let et = models::event_type_by_slug(store.pool(), "30min")
        .await
        .expect("query event type")
        .expect("30min event type seeded");

    let zone: Tz = "Europe/Paris".parse().unwrap();
    let now = fixed_now();

    // 16 distinct slots: 09:00, 09:30, 10:00, ... 16:30 (all within Mon-Fri 09:00-17:00).
    // (17:00 would be the end of the window, not a valid start for a 30-min booking.)
    let slots: Vec<NaiveDateTime> = (0..16)
        .map(|i| {
            let hour = 9 + i / 2;
            let minute = if i % 2 == 0 { 0 } else { 30 };
            NaiveDateTime::parse_from_str(
                &format!("2026-12-07T{hour:02}:{minute:02}:00"),
                "%Y-%m-%dT%H:%M:%S",
            )
            .unwrap()
        })
        .collect();

    let barrier = Arc::new(Barrier::new(17)); // 16 tasks + 1 for the test
    let mut handles = Vec::new();

    for (i, local_start) in slots.iter().enumerate() {
        let pool = store.pool().clone();
        let et = et.clone();
        let barrier = Arc::clone(&barrier);
        let local_start = *local_start;

        let handle = tokio::spawn(async move {
            let req = NewBooking {
                event_type: &et,
                local_start,
                attendee_name: format!("Attendee {i}"),
                attendee_email: format!("attendee{i}@example.com"),
                attendees_json: "[]".to_string(),
                notes: String::new(),
            };
            barrier.wait().await;
            service::book(
                &pool,
                req,
                &zone,
                now,
                None,
                OutboxSeedPolicy::all_enabled(),
            )
            .await
        });
        handles.push(handle);
    }

    barrier.wait().await;

    let mut results = Vec::new();
    for handle in handles {
        results.push(handle.await.expect("task panic"));
    }

    // Assert all 16 succeed.
    let ok_count = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(
        ok_count, 16,
        "expected 16 winners for 16 distinct slots, got {ok_count}"
    );

    // Assert 0 errors.
    let error_count = results.iter().filter(|r| r.is_err()).count();
    assert_eq!(error_count, 0, "expected 0 errors, got {error_count}");

    // Assert 16 DB rows.
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM bookings WHERE status IN ('pending', 'confirmed')")
            .fetch_one(store.pool())
            .await
            .expect("count query");
    assert_eq!(count, 16, "expected 16 DB rows, got {count}");

    drop(store);
    std::fs::remove_dir_all(&dir).ok();
}
