//! 04-01 acceptance tests: the durable outbox store layer (MAIL-05) and the
//! no-double-send primitives (MAIL-03, D-22 claim-before-send, D-23/PD-31
//! backoff, TM-P4-01 database-enforced dedup, TM-P4-02 crash recovery).
//!
//! Everything here drives the production seam: `Store::connect`/
//! `connect_memory` run the embedded migrations (including 0008), and
//! `boot_open_recovers_orphans` drives the exact production boot sequence.

mod common;

use bookie::config::resolve;
use bookie::db::outbox::{self, BACKOFF_SECS, MAX_ATTEMPTS};
use bookie::db::{Store, models};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use common::*;
use sqlx::sqlite::SqlitePool;

/// DATETIME_FMT string for a fixed instant (the store layer's storage
/// format — lexicographic comparison is exact within one format).
fn fmt(now: DateTime<Utc>) -> String {
    now.format(models::DATETIME_FMT).to_string()
}

/// Minimal fixture booking row (the outbox FK target). Slot values are
/// irrelevant to the outbox layer; a distinct local_start per store is
/// enough (ux_bookings_slot is per event_type + slot).
async fn make_booking(pool: &SqlitePool, event_type_id: i64, local_start: &str) -> i64 {
    let local_end = {
        let s =
            NaiveDateTime::parse_from_str(local_start, models::DATETIME_FMT).expect("fixture slot");
        (s + Duration::minutes(30))
            .format(models::DATETIME_FMT)
            .to_string()
    };
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, \
         utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, ?, ?, 'Europe/Paris', ?, ?, 'Outbox Fixture', 'fixture@example.com') \
         RETURNING id",
    )
    .bind(event_type_id)
    .bind(local_start)
    .bind(&local_end)
    .bind(local_start)
    .bind(&local_end)
    .fetch_one(pool)
    .await
    .expect("fixture booking insert")
    .0
}

/// Seeded store + event type + one fixture booking, ready for outbox work.
async fn fixture_store() -> (Store, i64, i64) {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let et = models::event_type_by_slug(store.pool(), "30min")
        .await
        .expect("query event type")
        .expect("30min event type seeded");
    let booking_id = make_booking(store.pool(), et.id, "2026-12-07T09:00:00").await;
    (store, booking_id, et.id)
}

/// The D-22 verdict: claim is an atomic UPDATE gated on status='pending' —
/// rows_affected is the whole story. Exactly one caller can own a row.
#[tokio::test]
async fn claim_is_atomic_single_winner() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let past = fixed_now() - Duration::hours(1);
    outbox::seed_one_shot(pool, booking_id, "confirmation", past)
        .await
        .expect("seed one-shot");
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM email_outbox WHERE booking_id = ?")
        .bind(booking_id)
        .fetch_one(pool)
        .await
        .expect("fetch seeded row");

    let first = outbox::claim(pool, id).await.expect("claim 1");
    let second = outbox::claim(pool, id).await.expect("claim 2");
    assert_eq!(first, 1, "the winner claims the row (rows_affected = 1)");
    assert_eq!(
        second, 0,
        "the loser sees rows_affected = 0 — it MUST skip sending"
    );

    let (status, attempts): (String, i64) =
        sqlx::query_as("SELECT status, attempts FROM email_outbox WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("fetch claimed row");
    assert_eq!(
        status, "sending",
        "claimed row sits in 'sending' (0008 CHECK)"
    );
    assert_eq!(
        attempts, 1,
        "exactly one increment, from the winning claim only"
    );
}

/// TM-P4-01: dedup is database-enforced. The partial unique index
/// ux_outbox_one_shot makes a second one-shot seed for the same booking a
/// no-op (INSERT OR IGNORE); cancellation/reschedule stay repeatable (D-21).
#[tokio::test]
async fn one_shot_kinds_dedup_via_unique_index() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let now = fixed_now();

    outbox::seed_one_shot(pool, booking_id, "confirmation", now)
        .await
        .expect("seed 1");
    outbox::seed_one_shot(pool, booking_id, "confirmation", now)
        .await
        .expect("re-seed must no-op, not error (INSERT OR IGNORE)");
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'confirmation'",
    )
    .bind(booking_id)
    .fetch_one(pool)
    .await
    .expect("count confirmations");
    assert_eq!(
        n, 1,
        "ux_outbox_one_shot: a duplicate one-shot seed is impossible"
    );

    outbox::seed_notice(pool, booking_id, "cancellation", now)
        .await
        .expect("notice 1");
    outbox::seed_notice(pool, booking_id, "cancellation", now)
        .await
        .expect("notice 2");
    let (n2,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM email_outbox WHERE booking_id = ? AND kind = 'cancellation'",
    )
    .bind(booking_id)
    .fetch_one(pool)
    .await
    .expect("count cancellations");
    assert_eq!(
        n2, 2,
        "notices are intentionally non-unique per booking (D-21)"
    );
}

/// PD-31: a failed attempt n re-arms the row at now + BACKOFF_SECS[n-1]
/// (exact offsets), keeps last_error, and returns it to 'pending'. At
/// MAX_ATTEMPTS the drain-side transition is mark_dead — status 'dead' with
/// last_error preserved, never dropped silently (D-23).
#[tokio::test]
async fn retry_then_dead_per_backoff_schedule() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let now = fixed_now();
    outbox::seed_one_shot(pool, booking_id, "confirmation", now - Duration::hours(1))
        .await
        .expect("seed");
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM email_outbox WHERE booking_id = ?")
        .bind(booking_id)
        .fetch_one(pool)
        .await
        .expect("fetch row");

    for (i, backoff) in BACKOFF_SECS.iter().enumerate() {
        assert_eq!(outbox::claim(pool, id).await.expect("claim"), 1);
        let err = format!("smtp failure {i}");
        outbox::mark_retry(pool, id, now, &err)
            .await
            .expect("mark_retry");
        let (status, next_retry, last_error): (String, String, Option<String>) = sqlx::query_as(
            "SELECT status, next_retry_at, last_error FROM email_outbox WHERE id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("fetch row");
        let expected = fmt(now + Duration::seconds(*backoff as i64));
        assert_eq!(status, "pending", "a retried row goes back to pending");
        assert_eq!(
            next_retry,
            expected,
            "PD-31 offset after failed attempt {}",
            i + 1
        );
        assert_eq!(
            last_error.as_deref(),
            Some(err.as_str()),
            "last_error preserved"
        );
    }

    // The 5th claim brings attempts to MAX_ATTEMPTS — the drain marks dead.
    assert_eq!(outbox::claim(pool, id).await.expect("claim 5"), 1);
    let (attempts,): (i64,) = sqlx::query_as("SELECT attempts FROM email_outbox WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("fetch attempts");
    assert_eq!(attempts as u64, MAX_ATTEMPTS, "attempts tracks every claim");
    outbox::mark_dead(pool, id, "smtp permanent failure")
        .await
        .expect("mark_dead");
    let (status, last_error): (String, Option<String>) =
        sqlx::query_as("SELECT status, last_error FROM email_outbox WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("fetch dead row");
    assert_eq!(status, "dead", "max attempts ⇒ dead (D-22/D-23)");
    assert_eq!(
        last_error.as_deref(),
        Some("smtp permanent failure"),
        "dead rows keep their last_error — never dropped silently"
    );
}

/// The drain select: only status='pending' rows past their due time, oldest
/// first, LIMIT honored. 'done', future 'pending', and (crucially for D-22)
/// 'sending' rows are outside the predicate forever.
#[tokio::test]
async fn due_rows_selects_only_pending_past_due() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let now = fixed_now();

    outbox::seed_one_shot(pool, booking_id, "confirmation", now - Duration::hours(1))
        .await
        .expect("past-due pending");
    outbox::seed_one_shot(pool, booking_id, "reminder_24h", now + Duration::hours(1))
        .await
        .expect("future pending");
    outbox::seed_one_shot(pool, booking_id, "reminder_1h", now - Duration::hours(2))
        .await
        .expect("done row seed");
    let (done_id,): (i64,) =
        sqlx::query_as("SELECT id FROM email_outbox WHERE booking_id = ? AND kind = 'reminder_1h'")
            .bind(booking_id)
            .fetch_one(pool)
            .await
            .expect("fetch done-row id");
    outbox::claim(pool, done_id).await.expect("claim done row");
    outbox::mark_done(pool, done_id, now)
        .await
        .expect("mark_done");

    let rows = outbox::due_rows(pool, now, 10).await.expect("due_rows");
    assert_eq!(rows.len(), 1, "done and future-pending rows are excluded");
    assert_eq!(rows[0].kind, "confirmation");
    assert_eq!(rows[0].status, "pending");

    // Two more past-due notices with distinct times: ordering + LIMIT.
    outbox::seed_notice(pool, booking_id, "cancellation", now - Duration::hours(3))
        .await
        .expect("notice 1");
    outbox::seed_notice(pool, booking_id, "reschedule", now - Duration::hours(2))
        .await
        .expect("notice 2");
    let rows = outbox::due_rows(pool, now, 2)
        .await
        .expect("due_rows limit 2");
    assert_eq!(rows.len(), 2, "LIMIT is honored");
    assert_eq!(
        rows[0].kind, "cancellation",
        "ordered by next_retry_at ascending"
    );
    assert_eq!(rows[1].kind, "reschedule");
}

/// TM-P4-02: rows stuck in 'sending' (crash mid-send) flip to 'dead' with a
/// visible last_error; pending/done rows are untouched. The direct
/// status='sending' INSERTs also prove migration 0008's widened CHECK is
/// live — a stale migrate! embed would fail HERE, loudly.
#[tokio::test]
async fn recover_orphans_flips_sending_to_dead() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let now = fixed_now();

    for kind in ["confirmation", "cancellation"] {
        sqlx::query(
            "INSERT INTO email_outbox (booking_id, kind, status, next_retry_at) VALUES (?, ?, 'sending', ?)",
        )
        .bind(booking_id)
        .bind(kind)
        .bind(fmt(now))
        .execute(pool)
        .await
        .expect("0008 CHECK must admit status='sending'");
    }
    outbox::seed_notice(pool, booking_id, "reschedule", now)
        .await
        .expect("pending row");
    outbox::seed_one_shot(pool, booking_id, "reminder_24h", now)
        .await
        .expect("done-row seed");
    let (done_id,): (i64,) = sqlx::query_as(
        "SELECT id FROM email_outbox WHERE booking_id = ? AND kind = 'reminder_24h'",
    )
    .bind(booking_id)
    .fetch_one(pool)
    .await
    .expect("fetch id");
    outbox::claim(pool, done_id).await.expect("claim");
    outbox::mark_done(pool, done_id, now)
        .await
        .expect("mark_done");

    let recovered = outbox::recover_orphans(pool)
        .await
        .expect("recover_orphans");
    assert_eq!(recovered, 2, "both 'sending' rows recovered");
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT \
         (SELECT COUNT(*) FROM email_outbox WHERE status = 'dead'), \
         (SELECT COUNT(*) FROM email_outbox WHERE status = 'dead' AND last_error = 'interrupted by restart'), \
         (SELECT COUNT(*) FROM email_outbox WHERE status = 'sending'), \
         (SELECT COUNT(*) FROM email_outbox WHERE status IN ('pending', 'done'))",
    )
    .fetch_one(pool)
    .await
    .expect("fetch counts");
    assert_eq!(
        counts,
        (2, 2, 0, 2),
        "orphans dead+annotated; nothing else touched"
    );
}

/// CR-02 interleaving: cancel wins after claim. A late failure cannot
/// re-arm the calendar row or overwrite the cancellation's dead state.
#[tokio::test]
async fn late_failure_does_not_rearm_cancelled_calendar_row() {
    let (store, booking_id, _et) = fixture_store().await;
    let pool = store.pool();
    let now = fixed_now();
    outbox::seed_one_shot(pool, booking_id, "calendar_create", now)
        .await
        .expect("seed claimed calendar row");
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM email_outbox WHERE booking_id = ?")
        .bind(booking_id)
        .fetch_one(pool)
        .await
        .expect("fetch row");
    assert_eq!(outbox::claim(pool, id).await.expect("claim"), 1);
    assert_eq!(
        outbox::cancel_pending_calendar_rows(pool, booking_id)
            .await
            .expect("retire sending row"),
        1
    );

    outbox::mark_retry(pool, id, now, "server_error")
        .await
        .expect("late failure is a no-op");
    outbox::mark_done(pool, id, now)
        .await
        .expect("late success is a no-op");
    let (status, error): (String, Option<String>) =
        sqlx::query_as("SELECT status, last_error FROM email_outbox WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("read cancelled row");
    assert_eq!(status, "dead");
    assert_eq!(error.as_deref(), Some("booking cancelled"));
}

/// MAIL-03 restart criterion, end to end: a 'sending' row planted in the DB
/// file is recovered by the PRODUCTION boot sequence (boot_open), so a
/// restart can never double-send — the loss is visible (dead + last_error),
/// never silent (D-22).
#[tokio::test]
async fn boot_open_recovers_orphans() {
    let dir = temp_dir("outbox-boot");
    let db = dir.join("bookie.db");

    // Pre-boot: open the store directly, seed the fixture, plant a crash orphan.
    let store = Store::connect(&db).await.expect("file store");
    let cfg0 = test_runtime_config();
    models::seed_event_types(store.pool(), &cfg0.event_types)
        .await
        .expect("seed event types");
    let et = models::event_type_by_slug(store.pool(), "30min")
        .await
        .expect("query event type")
        .expect("30min event type seeded");
    let booking_id = make_booking(store.pool(), et.id, "2026-12-07T09:00:00").await;
    sqlx::query(
        "INSERT INTO email_outbox (booking_id, kind, status, next_retry_at) VALUES (?, 'confirmation', 'sending', ?)",
    )
    .bind(booking_id)
    .bind(fmt(fixed_now()))
    .execute(store.pool())
    .await
    .expect("plant orphan");
    drop(store);

    let mut fc = test_file_config();
    fc.server.db_path = db.to_string_lossy().into_owned();
    let legacy_smtp = fc.smtp.clone();
    let cfg = resolve(fc).expect("config resolves");
    let (store2, _cfg, _smtp_manager) = bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("boot_open");
    let (status, last_error): (String, Option<String>) =
        sqlx::query_as("SELECT status, last_error FROM email_outbox WHERE booking_id = ?")
            .bind(booking_id)
            .fetch_one(store2.pool())
            .await
            .expect("fetch recovered row");
    assert_eq!(
        status, "dead",
        "boot carries orphan recovery — restart can never double-send (D-22)"
    );
    assert_eq!(
        last_error.as_deref(),
        Some("interrupted by restart"),
        "the loss is visible, never silent"
    );
    std::fs::remove_dir_all(&dir).ok();
}
