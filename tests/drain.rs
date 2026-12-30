//! 04-06 acceptance tests: the durable-outbox drain loop (MAIL-01
//! delivery, MAIL-03 retry/dead-letter, MAIL-05 bounded single-flight
//! passes). Everything here drives the production seam: `drain_once` /
//! `DrainGate::try_drain` with a controlled `now` — no sleeping, no real
//! SMTP (FakeTransport / GatedTransport only).

mod common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use bookie::calendar::writer::NoopWriter;
use bookie::db::models::{self, DATETIME_FMT};
use bookie::db::outbox::{self, OutboxRow};
use bookie::email::drain::{DRAIN_LIMIT, DrainGate, drain_once};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use common::*;
use sqlx::sqlite::SqlitePool;

/// DATETIME_FMT string for a fixed instant (the store layer's storage
/// format — lexicographic comparison is exact within one format).
fn fmt(now: DateTime<Utc>) -> String {
    now.format(DATETIME_FMT).to_string()
}

/// Minimal fixture booking row (same pattern as tests/outbox_store.rs) —
/// for drain tests that don't need the visitor request path.
async fn make_booking(pool: &SqlitePool, event_type_id: i64, local_start: &str) -> i64 {
    let local_end = {
        let s = NaiveDateTime::parse_from_str(local_start, DATETIME_FMT).expect("fixture slot");
        (s + Duration::minutes(30)).format(DATETIME_FMT).to_string()
    };
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, \
         utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, ?, ?, 'Europe/Paris', ?, ?, 'Drain Fixture', 'fixture@example.com') \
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

/// Book a slot through the REAL handler; returns the booking id parsed
/// from the redirect Location (tests/outbox_seeding.rs pattern).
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

/// The confirmation row for a booking (house style: SQL via the pool).
async fn confirmation_row(pool: &SqlitePool, booking_id: i64) -> OutboxRow {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE booking_id = ? AND kind = 'confirmation'",
    )
    .bind(booking_id)
    .fetch_one(pool)
    .await
    .expect("confirmation row exists")
}

async fn pending_count(pool: &SqlitePool) -> i64 {
    sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM email_outbox WHERE status = 'pending'")
        .fetch_one(pool)
        .await
        .expect("count pending")
        .0
}

/// MAIL-01 end-to-end: booking through the real router seeds the
/// confirmation; ONE drain pass at the due instant delivers exactly one
/// email with the full multipart shape (.ics attachment + PD-38 token
/// links), and the row lands 'done' with sent_at set. ROADMAP criterion 4:
/// the booking request itself never sends SMTP.
#[tokio::test]
async fn drain_sends_due_confirmation_e2e() {
    let cfg = Arc::new(test_runtime_config());
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), cfg.clone(), mail.clone());

    // Slot 2026-12-07T10:00 Paris = 09:00Z, 1 h after the fixed clock:
    // the confirmation seeds due IMMEDIATELY; both reminder fire times
    // (start − 24 h / − 1 h) are at-or-before booking now, so PD-37 seeds
    // no reminder rows → exactly one due email.
    let booking_id = book_slot(&app, "2026-12-07T10:00:00", "Alice").await;
    assert_eq!(
        mail.count(),
        0,
        "the visitor request must NEVER send SMTP inline (seeding only, PD-39)"
    );

    let now = fixed_now();
    let report = drain_once(
        &pool,
        &verified_snapshot(mail.clone()),
        &NoopWriter,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, 1);
    assert_eq!(report.sent, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.dead, 0);

    let sends = mail.recorded();
    assert_eq!(sends.len(), 1, "exactly one email delivered");
    let msg = &sends[0];
    assert_eq!(msg.to, "Alice@example.com");
    assert!(
        msg.subject.contains("Your booking"),
        "subject: {}",
        msg.subject
    );
    assert!(
        !msg.html.is_empty() && !msg.text.is_empty(),
        "multipart body"
    );
    // PD-38: actionable kinds carry tokenized self-service links.
    assert!(msg.html.contains("/reschedule?t="), "reschedule link");
    assert!(msg.html.contains("/cancel?t="), "cancel link");
    let (filename, bytes) = msg
        .attachment
        .clone()
        .expect("confirmation carries the .ics attachment");
    assert!(filename.ends_with(".ics"), "ics filename: {filename}");
    let ics = String::from_utf8_lossy(&bytes);
    assert!(ics.starts_with("BEGIN:VCALENDAR"), "ics content");

    let row = confirmation_row(&pool, booking_id).await;
    assert_eq!(row.status, "done");
    assert_eq!(row.attempts, 1);
    assert!(row.sent_at.is_some(), "sent_at stamped");
    assert_eq!(row.sent_at.as_deref(), Some(fmt(now).as_str()));
}

/// MAIL-03: a failed send retries on the D-23/PD-31 schedule — 60 s, then
/// 300 s, then 900 s, then 3600 s — and a row not yet due is NOT re-sent
/// before its offset elapses. last_error carries the sanitized class only.
#[tokio::test]
async fn failed_send_retries_with_backoff() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store.clone(), cfg.clone());
    let fake = fake_transport();
    fake.set_failure(true);

    let booking_id = book_slot(&app, "2026-12-07T10:00:00", "Bob").await;
    let t0 = fixed_now();

    // Attempt 1 fails → pending, next_retry_at = t0 + 60 s.
    let report = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        t0,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.sent, 0);
    assert_eq!(report.failed, 1);
    assert_eq!(fake.count(), 0, "failed send records nothing");
    let row = confirmation_row(&pool, booking_id).await;
    assert_eq!(row.status, "pending");
    assert_eq!(row.attempts, 1);
    assert_eq!(row.next_retry_at, fmt(t0 + Duration::seconds(60)));
    assert_eq!(
        row.last_error.as_deref(),
        Some("smtp transport: connection failed"),
        "sanitized class only (PD-42)"
    );

    // 30 s later the row is not due: the pass must skip it entirely.
    let report = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        t0 + Duration::seconds(30),
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, 0);
    assert_eq!(fake.count(), 0);

    // Attempts 2–4: offsets 300 s / 900 s / 3600 s from each failure.
    let mut t = t0 + Duration::seconds(60);
    for (i, offset) in [300, 900, 3600].into_iter().enumerate() {
        let report = drain_once(
            &pool,
            &verified_snapshot(fake.clone()),
            &NoopWriter,
            &cfg,
            t,
            DRAIN_LIMIT,
        )
        .await
        .expect("drain pass");
        assert_eq!(report.failed, 1, "attempt {}", i + 2);
        t += Duration::seconds(offset);
        let row = confirmation_row(&pool, booking_id).await;
        assert_eq!(row.status, "pending");
        assert_eq!(row.attempts, i as i64 + 2);
        assert_eq!(
            row.next_retry_at,
            fmt(t),
            "offset {offset} s after attempt {}",
            i + 2
        );
    }
}

/// MAIL-03 dead-letter: the 5th consecutive failure marks the row 'dead'
/// with a visible sanitized last_error (never the recipient), and no later
/// drain ever picks a dead row up again.
#[tokio::test]
async fn dead_after_max_attempts() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let app = router_for(store.clone(), cfg.clone());
    let fake = fake_transport();
    fake.set_failure(true);

    let booking_id = book_slot(&app, "2026-12-07T10:00:00", "Dana").await;

    // Walk the whole backoff ladder: 5 failed attempts, each at the
    // previous row's next_retry_at.
    let mut t = fixed_now();
    for offset in [60, 300, 900, 3600] {
        drain_once(
            &pool,
            &verified_snapshot(fake.clone()),
            &NoopWriter,
            &cfg,
            t,
            DRAIN_LIMIT,
        )
        .await
        .expect("drain pass");
        t += Duration::seconds(offset);
    }
    // Fifth attempt at t → dead.
    let report = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        t,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.dead, 1);
    assert_eq!(report.sent, 0);
    assert_eq!(fake.count(), 0);

    let row = confirmation_row(&pool, booking_id).await;
    assert_eq!(row.status, "dead");
    assert_eq!(row.attempts, 5);
    let last_error = row.last_error.expect("visible last_error");
    assert!(!last_error.is_empty());
    assert!(last_error.len() <= 200, "PD-42 class cap: {last_error}");
    assert!(
        !last_error.contains("dana@example.com") && !last_error.contains("Dana"),
        "no recipient data in last_error: {last_error}"
    );

    // Recovery: transport healthy again — the dead row must stay dead.
    fake.set_failure(false);
    let report = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        t + Duration::hours(1),
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, 0, "dead rows are never re-selected");
    assert_eq!(fake.count(), 0);
    assert_eq!(confirmation_row(&pool, booking_id).await.status, "dead");
}

/// D-22 under contention: two CONCURRENT drain passes over the same due
/// rows — the claim verdict is the whole arbiter, so every row is sent
/// exactly once (never twice, never zero).
#[tokio::test]
async fn claim_race_single_send() {
    let cfg = Arc::new(test_runtime_config());
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let et = models::event_type_by_slug(&pool, "30min")
        .await
        .expect("query")
        .expect("30min seeded");

    // Three fixture bookings, three confirmations due one hour ago.
    let now = fixed_now();
    let mut booking_ids = Vec::new();
    for i in 0..3 {
        let start = (NaiveDateTime::parse_from_str("2026-12-07T09:00:00", DATETIME_FMT).unwrap()
            + Duration::minutes(30 * i))
        .format(DATETIME_FMT)
        .to_string();
        let bid = make_booking(&pool, et.id, &start).await;
        outbox::seed_one_shot(&pool, bid, "confirmation", now - Duration::hours(1))
            .await
            .expect("seed");
        booking_ids.push(bid);
    }

    let fake = fake_transport();
    let snapshot_a = verified_snapshot(fake.clone());
    let snapshot_b = verified_snapshot(fake.clone());
    // Both passes race over the same three rows.
    let (a, b) = tokio::join!(
        drain_once(&pool, &snapshot_a, &NoopWriter, &cfg, now, DRAIN_LIMIT),
        drain_once(&pool, &snapshot_b, &NoopWriter, &cfg, now, DRAIN_LIMIT),
    );
    let a = a.expect("pass a");
    let b = b.expect("pass b");
    assert_eq!(
        a.processed + b.processed,
        3,
        "every row claimed exactly once across the two passes"
    );
    assert_eq!(fake.count(), 3, "exactly-once delivery under contention");
    for bid in booking_ids {
        assert_eq!(
            confirmation_row(&pool, bid).await.status,
            "done",
            "row {bid} resolved"
        );
    }
}

/// PD-32 bounded passes: with more due rows than DRAIN_LIMIT, one pass
/// processes at most the limit — the rest stay pending for later passes.
#[tokio::test]
async fn drain_limit_bounded() {
    let cfg = Arc::new(test_runtime_config());
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let et = models::event_type_by_slug(&pool, "30min")
        .await
        .expect("query")
        .expect("30min seeded");

    let now = fixed_now();
    let base = NaiveDateTime::parse_from_str("2026-12-07T09:00:00", DATETIME_FMT).unwrap();
    let total = (DRAIN_LIMIT + 5) as usize;
    for i in 0..total {
        let start = (base + Duration::minutes(30 * i as i64))
            .format(DATETIME_FMT)
            .to_string();
        let bid = make_booking(&pool, et.id, &start).await;
        outbox::seed_one_shot(&pool, bid, "confirmation", now - Duration::hours(1))
            .await
            .expect("seed");
    }

    let fake = fake_transport();
    let report = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, DRAIN_LIMIT as usize);
    assert_eq!(report.sent, DRAIN_LIMIT as usize);
    assert_eq!(fake.count(), DRAIN_LIMIT as usize);
    assert_eq!(
        pending_count(&pool).await,
        5,
        "the overflow rows stay pending for a later pass"
    );

    // A second pass drains the remainder.
    let report2 = drain_once(
        &pool,
        &verified_snapshot(fake.clone()),
        &NoopWriter,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("second pass");
    assert_eq!(report2.processed, 5);
    assert_eq!(pending_count(&pool).await, 0);
}

/// PD-32 / D-25 single-flight: while one pass is mid-send (holding the
/// gate), a concurrent try_drain returns None — passes never stack — and
/// the in-flight pass completes normally.
#[tokio::test]
async fn single_flight_no_stack() {
    let cfg = Arc::new(test_runtime_config());
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let et = models::event_type_by_slug(&pool, "30min")
        .await
        .expect("query")
        .expect("30min seeded");
    let bid = make_booking(&pool, et.id, "2026-12-07T09:00:00").await;
    let now = fixed_now();
    outbox::seed_one_shot(&pool, bid, "confirmation", now - Duration::hours(1))
        .await
        .expect("seed");

    let gate = Arc::new(DrainGate::new());
    let (gated, mut handle) = gated_transport();
    let pool_task = pool.clone();
    let cfg_task = cfg.clone();
    let gate_task = gate.clone();
    let task = tokio::spawn(async move {
        gate_task
            .try_drain(
                &pool_task,
                &verified_snapshot(gated.clone()),
                &NoopWriter,
                &cfg_task,
                now,
                DRAIN_LIMIT,
            )
            .await
    });

    // Wait until the in-flight pass is INSIDE send (gate held).
    handle.entered_rx.recv().await.expect("send started");

    // A concurrent caller gets None — it does NOT run a second pass.
    let fake = fake_transport();
    let outcome = gate
        .try_drain(
            &pool,
            &verified_snapshot(fake.clone()),
            &NoopWriter,
            &cfg,
            now,
            DRAIN_LIMIT,
        )
        .await
        .expect("contending call");
    assert!(outcome.is_none(), "already running — no stacked pass");
    assert_eq!(fake.count(), 0, "the contending pass sent nothing");

    // Release the in-flight pass; it completes and resolves the row.
    handle
        .release_tx
        .take()
        .expect("release tx")
        .send(())
        .expect("release");
    let report = task.await.expect("task").expect("pass").expect("report");
    assert_eq!(report.sent, 1);
    assert_eq!(confirmation_row(&pool, bid).await.status, "done");
}
