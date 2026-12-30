//! Phase 8 D9/D12 outbox acceptance tests.
//!
//! These tests drive the real SQLite store, drain, claim/resolve primitives,
//! and calendar saga. SMTP and CalDAV are in-memory fakes; no network or
//! external key provisioning is needed.

mod common;

use std::sync::{Arc, Mutex};

use bookie::calendar::writer::{CalWriteCtx, CalendarWriter, ReadOutcome, WriteOutcome};
use bookie::config::RuntimeConfig;
use bookie::db::models::{self, DATETIME_FMT};
use bookie::db::outbox::{self, OutboxRow};
use bookie::email::drain::{DRAIN_LIMIT, drain_once};
use bookie::email::manager::{ManagerSnapshot, SmtpManager};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use common::*;
use sqlx::sqlite::SqlitePool;

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedCreate {
    uid: String,
    body: String,
}

#[derive(Default)]
struct RecordingWriter {
    creates: Mutex<Vec<RecordedCreate>>,
}

impl RecordingWriter {
    fn creates(&self) -> Vec<RecordedCreate> {
        self.creates.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl CalendarWriter for RecordingWriter {
    async fn create(&self, _ctx: CalWriteCtx<'_>, uid: &str, ics_body: &str) -> WriteOutcome {
        self.creates.lock().unwrap().push(RecordedCreate {
            uid: uid.to_string(),
            body: ics_body.to_string(),
        });
        WriteOutcome::Written {
            etag: Some("\"smtp-outbox-v1\"".to_string()),
        }
    }

    async fn update(
        &self,
        _ctx: CalWriteCtx<'_>,
        _href: &str,
        _etag: &str,
        _ics_body: &str,
    ) -> WriteOutcome {
        WriteOutcome::Failed("unscripted update".to_string())
    }

    async fn delete(
        &self,
        _ctx: CalWriteCtx<'_>,
        _href: &str,
        _etag: Option<&str>,
    ) -> WriteOutcome {
        WriteOutcome::Failed("unscripted delete".to_string())
    }

    async fn read_etag(&self, _ctx: CalWriteCtx<'_>, _href: &str) -> ReadOutcome {
        ReadOutcome::Failed("unscripted read".to_string())
    }
}

struct Fixture {
    cfg: RuntimeConfig,
    pool: SqlitePool,
    booking_id: i64,
    now: DateTime<Utc>,
}

fn fmt(now: DateTime<Utc>) -> String {
    now.format(DATETIME_FMT).to_string()
}

async fn make_booking(pool: &SqlitePool, event_type_id: i64, local_start: &str) -> i64 {
    let start = NaiveDateTime::parse_from_str(local_start, DATETIME_FMT).expect("fixture slot");
    let local_end = (start + Duration::minutes(30))
        .format(DATETIME_FMT)
        .to_string();
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, \
         utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, ?, ?, 'Europe/Paris', ?, ?, 'SMTP Outbox Fixture', 'fixture@example.com') \
         RETURNING id",
    )
    .bind(event_type_id)
    .bind(local_start)
    .bind(&local_end)
    .bind(local_start)
    .bind(&local_end)
    .fetch_one(pool)
    .await
    .expect("fixture booking")
    .0
}

/// Seed a real write-back target without requiring a process-global CalDAV
/// key. The saga accepts the schema's NULL password as an empty credential;
/// RecordingWriter never performs network I/O.
async fn seed_writeback_calendar(pool: &SqlitePool) {
    let connection_id = sqlx::query_as::<_, (i64,)>(
        "INSERT INTO calendar_connections \
         (base_url, username, password_bytes, enabled, allow_private) \
         VALUES ('https://caldav.example.com/dav/', 'fixture-user', NULL, 1, 0) \
         RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("calendar connection")
    .0;
    sqlx::query(
        "INSERT INTO calendars (connection_id, url, display_name, check_busy, write_back) \
         VALUES (?, 'https://caldav.example.com/dav/work/', 'Work', 0, 1)",
    )
    .bind(connection_id)
    .execute(pool)
    .await
    .expect("write-back calendar");
}

async fn fixture(with_writeback: bool) -> Fixture {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let event_type = models::event_type_by_slug(&pool, "30min")
        .await
        .expect("event type query")
        .expect("seeded event type");
    let booking_id = make_booking(&pool, event_type.id, "2026-12-07T10:00:00").await;
    if with_writeback {
        seed_writeback_calendar(&pool).await;
    }
    Fixture {
        cfg,
        pool,
        booking_id,
        now: fixed_now(),
    }
}

async fn insert_row(
    pool: &SqlitePool,
    booking_id: i64,
    kind: &str,
    due: DateTime<Utc>,
    attempts: i64,
    last_error: Option<&str>,
) -> i64 {
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO email_outbox \
         (booking_id, kind, status, attempts, next_retry_at, last_error) \
         VALUES (?, ?, 'pending', ?, ?, ?) RETURNING id",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(attempts)
    .bind(fmt(due))
    .bind(last_error)
    .fetch_one(pool)
    .await
    .expect("outbox fixture row")
    .0
}

async fn seed_category(
    pool: &SqlitePool,
    booking_id: i64,
    kind: &str,
    count: usize,
    first_due: DateTime<Utc>,
) -> Vec<i64> {
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        ids.push(
            insert_row(
                pool,
                booking_id,
                kind,
                first_due + Duration::seconds(index as i64),
                0,
                None,
            )
            .await,
        );
    }
    ids
}

async fn outbox_row(pool: &SqlitePool, id: i64) -> OutboxRow {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("outbox row")
}

type EmailState = (String, i64, String, Option<String>, Option<String>);

async fn email_state(pool: &SqlitePool, id: i64) -> EmailState {
    sqlx::query_as::<_, EmailState>(
        "SELECT status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("email state")
}

fn row_ids(rows: &[OutboxRow]) -> Vec<i64> {
    rows.iter().map(|row| row.id).collect()
}

fn category_counts(rows: &[OutboxRow]) -> (usize, usize) {
    let calendars = rows
        .iter()
        .filter(|row| row.kind.starts_with("calendar_"))
        .count();
    (calendars, rows.len() - calendars)
}

async fn mark_selected_done(pool: &SqlitePool, rows: &[OutboxRow]) {
    for id in row_ids(rows) {
        let result = sqlx::query(
            "UPDATE email_outbox SET status = 'done' WHERE id = ? AND status = 'pending'",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("resolve selected row");
        assert_eq!(result.rows_affected(), 1, "selected row {id} was pending");
    }
}

/// Assert the complete D9 blocked-pass contract. The email starts with
/// non-zero attempts and an existing retry marker so any accidental claim,
/// render, send, or retry resolution changes at least one compared field.
async fn assert_blocked_pass(
    snapshot: ManagerSnapshot,
    mail: Arc<FakeTransport>,
    expected_sender: Option<&str>,
) {
    let fixture = fixture(true).await;
    let pool = fixture.pool;
    let calendar_id = insert_row(
        &pool,
        fixture.booking_id,
        "calendar_create",
        fixture.now - Duration::minutes(5),
        2,
        Some("calendar previous retry"),
    )
    .await;
    let email_id = insert_row(
        &pool,
        fixture.booking_id,
        "confirmation",
        fixture.now - Duration::minutes(10),
        3,
        Some("existing email retry"),
    )
    .await;
    let before = email_state(&pool, email_id).await;
    let writer = RecordingWriter::default();

    let report = drain_once(
        &pool,
        &snapshot,
        &writer,
        &fixture.cfg,
        fixture.now,
        DRAIN_LIMIT,
    )
    .await
    .expect("blocked drain pass");

    assert_eq!(report.processed, 1, "only the calendar row is claimed");
    assert_eq!(report.calendar_done, 1);
    assert_eq!(report.calendar_failed, 0);
    assert_eq!(report.sent, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.dead, 0);
    assert_eq!(mail.count(), 0, "blocked SMTP is never called");
    assert_eq!(
        email_state(&pool, email_id).await,
        before,
        "pending status, attempts, retry timestamp, error and sent_at are untouched"
    );

    let calendar = outbox_row(&pool, calendar_id).await;
    assert_eq!(calendar.status, "done");
    assert_eq!(calendar.attempts, 3, "only the calendar claim increments");
    assert_eq!(calendar.sent_at.as_deref(), Some(fmt(fixture.now).as_str()));

    let creates = writer.creates();
    assert_eq!(creates.len(), 1, "calendar saga completed exactly once");
    assert_eq!(
        creates[0].uid,
        format!("bookie-{}@bookie", fixture.booking_id)
    );
    match expected_sender {
        Some(sender) => assert!(
            creates[0]
                .body
                .contains(&format!("ORGANIZER:mailto:{sender}")),
            "ORGANIZER must come from the frozen snapshot"
        ),
        None => assert!(
            !creates[0].body.contains("ORGANIZER:"),
            "missing sender omits ORGANIZER without dead-lettering"
        ),
    }
}

#[tokio::test]
async fn missing_or_undecryptable_snapshot_preserves_email_and_completes_calendar() {
    // install_smtp_manager maps both an absent row and a decrypt/load failure
    // to this exact drain-facing snapshot. The boot owner must exercise key
    // rotation integration separately; this proves the outbox consequence.
    let mail = fake_transport();
    let snapshot = ManagerSnapshot::unconfigured();
    assert!(!snapshot.email_delivery_enabled());
    assert_eq!(snapshot.sender(), "");
    assert_blocked_pass(snapshot, mail, None).await;
}

#[tokio::test]
async fn unverified_snapshot_preserves_email_retry_and_uses_snapshot_organizer() {
    let mail = fake_transport();
    let snapshot = snapshot_with_sender(mail.clone(), "unverified@example.com", false);
    assert!(snapshot.is_configured());
    assert!(!snapshot.email_delivery_enabled());
    assert_blocked_pass(snapshot, mail, Some("unverified@example.com")).await;
}

#[tokio::test]
async fn verified_snapshot_delivers_email_and_calendar_with_frozen_sender() {
    let fixture = fixture(true).await;
    let pool = fixture.pool;
    let calendar_id = insert_row(
        &pool,
        fixture.booking_id,
        "calendar_create",
        fixture.now - Duration::minutes(5),
        0,
        None,
    )
    .await;
    let email_id = insert_row(
        &pool,
        fixture.booking_id,
        "confirmation",
        fixture.now - Duration::minutes(10),
        0,
        None,
    )
    .await;
    let mail = fake_transport();
    let snapshot = snapshot_with_sender(mail.clone(), "verified@example.com", true);
    assert!(snapshot.email_delivery_enabled());
    assert_eq!(snapshot.sender(), "verified@example.com");
    let writer = RecordingWriter::default();

    let report = drain_once(
        &pool,
        &snapshot,
        &writer,
        &fixture.cfg,
        fixture.now,
        DRAIN_LIMIT,
    )
    .await
    .expect("verified drain pass");

    assert_eq!(report.processed, 2);
    assert_eq!(report.sent, 1);
    assert_eq!(report.calendar_done, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.dead, 0);
    assert_eq!(mail.count(), 1, "verified email is delivered");
    assert_eq!(mail.recorded()[0].to, "fixture@example.com");
    assert_eq!(outbox_row(&pool, email_id).await.status, "done");
    assert_eq!(outbox_row(&pool, email_id).await.attempts, 1);
    assert_eq!(outbox_row(&pool, calendar_id).await.status, "done");
    assert_eq!(outbox_row(&pool, calendar_id).await.attempts, 1);

    let creates = writer.creates();
    assert_eq!(creates.len(), 1);
    assert!(
        creates[0]
            .body
            .contains("ORGANIZER:mailto:verified@example.com"),
        "SMTP and CalDAV use the same ManagerSnapshot sender"
    );
}

#[tokio::test]
async fn limit_one_alternates_categories_across_consecutive_drain_passes() {
    let fixture = fixture(true).await;
    let pool = fixture.pool;
    // Keep a calendar row pending after pass one: a broken always-calendar
    // implementation cannot pass by merely filling from an empty category.
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_create",
        2,
        fixture.now - Duration::hours(2),
    )
    .await;
    let email_id = insert_row(
        &pool,
        fixture.booking_id,
        "confirmation",
        fixture.now - Duration::hours(1),
        0,
        None,
    )
    .await;
    let mail = fake_transport();
    let snapshot = snapshot_with_sender(mail.clone(), "verified@example.com", true);
    let writer = RecordingWriter::default();

    let first = drain_once(&pool, &snapshot, &writer, &fixture.cfg, fixture.now, 1)
        .await
        .expect("even limit-one pass");
    assert_eq!(first.processed, 1);
    assert_eq!(first.calendar_done, 1);
    assert_eq!(first.sent, 0);
    assert_eq!(outbox_row(&pool, calendars[0]).await.status, "done");
    assert_eq!(outbox_row(&pool, calendars[1]).await.status, "pending");
    assert_eq!(outbox_row(&pool, email_id).await.status, "pending");
    assert_eq!(mail.count(), 0);

    // A clone must share the turn counter as well as the frozen settings and
    // transport. Turn two therefore prefers email despite the calendar backlog.
    let cloned_snapshot = snapshot.clone();
    let second = drain_once(
        &pool,
        &cloned_snapshot,
        &writer,
        &fixture.cfg,
        fixture.now,
        1,
    )
    .await
    .expect("odd limit-one pass");
    assert_eq!(second.processed, 1);
    assert_eq!(second.calendar_done, 0);
    assert_eq!(second.sent, 1);
    assert_eq!(outbox_row(&pool, email_id).await.status, "done");
    assert_eq!(outbox_row(&pool, email_id).await.attempts, 1);
    assert_eq!(outbox_row(&pool, calendars[1]).await.status, "pending");
    assert_eq!(outbox_row(&pool, calendars[1]).await.attempts, 0);
    assert_eq!(mail.count(), 1);
    assert_eq!(
        writer.creates().len(),
        1,
        "no second calendar row was claimed"
    );
}

#[tokio::test]
async fn limit_one_alternates_across_activation_with_exact_replacement_snapshot() {
    let fixture = fixture(true).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_create",
        2,
        fixture.now - Duration::hours(2),
    )
    .await;
    let email_id = insert_row(
        &pool,
        fixture.booking_id,
        "confirmation",
        fixture.now - Duration::hours(1),
        0,
        None,
    )
    .await;
    let original_mail = fake_transport();
    let manager = SmtpManager::new(snapshot_with_sender(
        original_mail.clone(),
        "original@example.com",
        true,
    ));
    let writer = RecordingWriter::default();

    // Keep this old-generation snapshot alive across activation. Pass one
    // consumes even turn zero and claims only the oldest calendar row.
    let original_snapshot = manager.snapshot();
    let first = drain_once(
        &pool,
        &original_snapshot,
        &writer,
        &fixture.cfg,
        fixture.now,
        1,
    )
    .await
    .expect("pre-activation limit-one pass");
    assert_eq!(first.processed, 1);
    assert_eq!(first.calendar_done, 1);
    assert_eq!(first.sent, 0);
    assert_eq!(outbox_row(&pool, calendars[0]).await.status, "done");
    assert_eq!(outbox_row(&pool, calendars[1]).await.status, "pending");
    assert_eq!(outbox_row(&pool, email_id).await.status, "pending");

    let replacement_mail = fake_transport();
    manager.activate(snapshot_with_sender(
        replacement_mail.clone(),
        "replacement@example.com",
        true,
    ));
    let replacement_snapshot = manager.snapshot();
    assert_eq!(original_snapshot.sender(), "original@example.com");
    assert_eq!(replacement_snapshot.sender(), "replacement@example.com");

    // Activation must carry the generation counter, not restart at zero.
    // Turn one therefore selects email while another calendar row remains due.
    let second = drain_once(
        &pool,
        &replacement_snapshot,
        &writer,
        &fixture.cfg,
        fixture.now,
        1,
    )
    .await
    .expect("post-activation limit-one pass");
    assert_eq!(second.processed, 1);
    assert_eq!(second.calendar_done, 0);
    assert_eq!(second.sent, 1);
    assert_eq!(outbox_row(&pool, email_id).await.status, "done");
    assert_eq!(outbox_row(&pool, calendars[1]).await.status, "pending");
    assert_eq!(outbox_row(&pool, calendars[1]).await.attempts, 0);
    assert_eq!(original_mail.count(), 0, "old transport was not reused");
    assert_eq!(
        replacement_mail.count(),
        1,
        "exact replacement transport delivered the email"
    );
    assert_eq!(
        writer.creates().len(),
        1,
        "parity did not restart at calendar"
    );
}

#[tokio::test]
async fn limit_one_fills_other_category_when_preferred_is_empty() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let email_id = insert_row(
        &pool,
        fixture.booking_id,
        "cancellation",
        fixture.now - Duration::hours(1),
        0,
        None,
    )
    .await;

    // Even turn: calendar is preferred but absent, so email fills the slot.
    let email_fill = outbox::due_rows_for_pass(&pool, fixture.now, 1, true, 0)
        .await
        .expect("calendar-preferred empty pass");
    assert_eq!(row_ids(&email_fill), vec![email_id]);
    mark_selected_done(&pool, &email_fill).await;

    let calendar_id = insert_row(
        &pool,
        fixture.booking_id,
        "calendar_create",
        fixture.now - Duration::hours(2),
        0,
        None,
    )
    .await;
    // Odd turn: email is preferred but its only row is done, so calendar fills.
    let calendar_fill = outbox::due_rows_for_pass(&pool, fixture.now, 1, true, 1)
        .await
        .expect("email-preferred empty pass");
    assert_eq!(row_ids(&calendar_fill), vec![calendar_id]);
}

#[tokio::test]
async fn verified_selection_reserves_25_25_and_next_pass_drains_remainder() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_create",
        30,
        fixture.now - Duration::hours(2),
    )
    .await;
    let emails = seed_category(
        &pool,
        fixture.booking_id,
        "cancellation",
        30,
        fixture.now - Duration::hours(1),
    )
    .await;
    let quota = outbox::CATEGORY_QUOTA as usize;

    // An excessive caller limit is clamped to the absolute 50-row maximum.
    let first = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT * 4, true, 0)
        .await
        .expect("first quota pass");
    assert_eq!(first.len(), outbox::MAX_PASS_ROWS as usize);
    assert_eq!(category_counts(&first), (25, 25));
    let mut expected = calendars[..quota].to_vec();
    expected.extend_from_slice(&emails[..quota]);
    assert_eq!(
        row_ids(&first),
        expected,
        "each category contributes its oldest 25 and the merged pass is oldest-due ordered"
    );
    mark_selected_done(&pool, &first).await;

    let second = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT, true, 1)
        .await
        .expect("second quota pass");
    assert_eq!(category_counts(&second), (5, 5));
    let mut expected = calendars[quota..].to_vec();
    expected.extend_from_slice(&emails[quota..]);
    assert_eq!(
        row_ids(&second),
        expected,
        "neither backlog starves the other on the following pass"
    );
    mark_selected_done(&pool, &second).await;

    let remaining = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT, true, 2)
        .await
        .expect("empty pass");
    assert!(remaining.is_empty());
}

#[tokio::test]
async fn calendar_shortfall_is_filled_by_email_remainder() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_update",
        10,
        fixture.now - Duration::hours(2),
    )
    .await;
    let emails = seed_category(
        &pool,
        fixture.booking_id,
        "reschedule",
        40,
        fixture.now - Duration::hours(1),
    )
    .await;

    let rows = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT, true, 0)
        .await
        .expect("calendar-shortfall pass");
    assert_eq!(rows.len(), 50);
    assert_eq!(category_counts(&rows), (10, 40));
    let mut expected = calendars;
    expected.extend(emails);
    assert_eq!(row_ids(&rows), expected);
}

#[tokio::test]
async fn email_shortfall_is_filled_by_calendar_remainder() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_delete",
        40,
        fixture.now - Duration::hours(2),
    )
    .await;
    let emails = seed_category(
        &pool,
        fixture.booking_id,
        "cancellation",
        10,
        fixture.now - Duration::hours(1),
    )
    .await;

    let rows = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT, true, 1)
        .await
        .expect("email-shortfall pass");
    assert_eq!(rows.len(), 50);
    assert_eq!(category_counts(&rows), (40, 10));
    let mut expected = calendars;
    expected.extend(emails);
    assert_eq!(row_ids(&rows), expected);
}

#[tokio::test]
async fn blocked_selection_is_calendar_only_oldest_first_and_capped_at_50() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_create",
        60,
        fixture.now - Duration::hours(2),
    )
    .await;
    let _emails = seed_category(
        &pool,
        fixture.booking_id,
        "cancellation",
        60,
        fixture.now - Duration::hours(1),
    )
    .await;

    let rows = outbox::due_rows_for_pass(&pool, fixture.now, DRAIN_LIMIT * 4, false, 0)
        .await
        .expect("blocked selection");
    assert_eq!(rows.len(), 50);
    assert_eq!(category_counts(&rows), (50, 0));
    assert_eq!(
        row_ids(&rows),
        calendars[..outbox::MAX_PASS_ROWS as usize].to_vec(),
        "calendar-only selection retains oldest-due order and the total cap"
    );
}

#[tokio::test]
async fn smaller_verified_pass_still_split_quotas_without_starvation() {
    let fixture = fixture(false).await;
    let pool = fixture.pool;
    let calendars = seed_category(
        &pool,
        fixture.booking_id,
        "calendar_create",
        30,
        fixture.now - Duration::hours(2),
    )
    .await;
    let emails = seed_category(
        &pool,
        fixture.booking_id,
        "cancellation",
        30,
        fixture.now - Duration::hours(1),
    )
    .await;

    let rows = outbox::due_rows_for_pass(&pool, fixture.now, 10, true, 0)
        .await
        .expect("small quota pass");
    assert_eq!(category_counts(&rows), (5, 5));
    let mut expected = calendars[..5].to_vec();
    expected.extend_from_slice(&emails[..5]);
    assert_eq!(row_ids(&rows), expected);
}
