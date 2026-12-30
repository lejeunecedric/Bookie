//! 05-05 acceptance tests (CAL-04/05/06, D-29/D-31/D-33): the calendar
//! write-back saga. Task 1 drives `saga::execute_calendar_row` DIRECTLY
//! with a scripted FakeWriter (no drain, no claim — the saga's own
//! outcome vocabulary). Task 2 (appended below) drives the same flows
//! through `drain_once` once the kind-dispatch routing lands.
//!
//! Fixture values are neutral placeholders — never real credentials.
//! The FakeWriter records every call in memory and never touches a
//! network (mirrors the FakeTransport pattern from 04-06).

mod common;

use std::collections::VecDeque;
use std::sync::Mutex;

use bookie::calendar::saga::{SagaOutcome, execute_calendar_row};
use bookie::calendar::writer::{
    CalWriteCtx, CalendarWriter, NoopWriter, ReadOutcome, WriteOutcome,
};
use bookie::config::RuntimeConfig;
use bookie::db::models::{self, DATETIME_FMT};
use bookie::db::outbox::{self, OutboxRow};
use bookie::email::drain::{DRAIN_LIMIT, drain_once};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use common::*;
use sqlx::sqlite::SqlitePool;

const ORGANIZER: &str = "host@example.test";

/// DATETIME_FMT string for a fixed instant (the store layer's format).
fn fmt(now: DateTime<Utc>) -> String {
    now.format(DATETIME_FMT).to_string()
}

// ── FakeWriter: the 05-02 seam driven by scripted outcomes ────────────────

/// Records every call (method + arguments) and pops scripted outcomes
/// per method. An unscripted call resolves `Failed("unscripted")` so a
/// test can never pass on a default outcome by accident.
pub struct FakeWriter {
    calls: Mutex<Vec<String>>,
    creates: Mutex<VecDeque<WriteOutcome>>,
    updates: Mutex<VecDeque<WriteOutcome>>,
    deletes: Mutex<VecDeque<WriteOutcome>>,
    reads: Mutex<VecDeque<ReadOutcome>>,
}

impl FakeWriter {
    pub fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            creates: Mutex::new(VecDeque::new()),
            updates: Mutex::new(VecDeque::new()),
            deletes: Mutex::new(VecDeque::new()),
            reads: Mutex::new(VecDeque::new()),
        }
    }

    pub fn script_create(&self, outcome: WriteOutcome) {
        self.creates.lock().unwrap().push_back(outcome);
    }
    pub fn script_update(&self, outcome: WriteOutcome) {
        self.updates.lock().unwrap().push_back(outcome);
    }
    pub fn script_delete(&self, outcome: WriteOutcome) {
        self.deletes.lock().unwrap().push_back(outcome);
    }
    pub fn script_read(&self, outcome: ReadOutcome) {
        self.reads.lock().unwrap().push_back(outcome);
    }

    /// Recorded call descriptions, in order (e.g. `create:bookie-5@bookie`).
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl Default for FakeWriter {
    fn default() -> Self {
        Self::new()
    }
}

fn unscripted() -> WriteOutcome {
    WriteOutcome::Failed("unscripted".to_string())
}

#[async_trait::async_trait]
impl CalendarWriter for FakeWriter {
    async fn create(&self, _ctx: CalWriteCtx<'_>, uid: &str, _ics_body: &str) -> WriteOutcome {
        self.record(format!("create:{uid}"));
        self.creates
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(unscripted)
    }

    async fn update(
        &self,
        _ctx: CalWriteCtx<'_>,
        href: &str,
        etag: &str,
        _ics_body: &str,
    ) -> WriteOutcome {
        self.record(format!("update:{href}@{etag}"));
        self.updates
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(unscripted)
    }

    async fn delete(&self, _ctx: CalWriteCtx<'_>, href: &str, etag: Option<&str>) -> WriteOutcome {
        self.record(format!("delete:{href}@{}", etag.unwrap_or("none")));
        self.deletes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(unscripted)
    }

    async fn read_etag(&self, _ctx: CalWriteCtx<'_>, href: &str) -> ReadOutcome {
        self.record(format!("read_etag:{href}"));
        self.reads
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(ReadOutcome::Failed("unscripted".to_string()))
    }
}

// ── Fixture helpers ───────────────────────────────────────────────────────

/// Minimal fixture booking row (same pattern as tests/drain.rs).
async fn make_booking(pool: &SqlitePool, event_type_id: i64, local_start: &str) -> i64 {
    let local_end = {
        let s = NaiveDateTime::parse_from_str(local_start, DATETIME_FMT).expect("fixture slot");
        (s + Duration::minutes(30)).format(DATETIME_FMT).to_string()
    };
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, \
         utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, ?, ?, 'Europe/Paris', ?, ?, 'Saga Fixture', 'fixture@example.com') \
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

/// Seed one CalDAV connection + one discovered calendar flagged
/// write_back = 1 (the 05-03 selection end state). Returns the calendar
/// collection URL used as the writer's base_url.
async fn seed_writeback_calendar(store: &bookie::db::Store) -> String {
    use bookie::config::CaldavSection;
    use bookie::secrets::SecretString;

    let base_url = "https://caldav.example.com/dav/";
    let cal_url = "https://caldav.example.com/dav/work/";
    let cal = CaldavSection {
        url: base_url.into(),
        username: "fixture-user".into(),
        password: SecretString::new("fixture-secret".into()),
        allow_private: false,
        exclude_calendars: vec![],
    };
    models::seed_caldav_connections(store.pool(), std::slice::from_ref(&cal))
        .await
        .expect("seed connection");
    let conn_id = models::connection_id_for(store.pool(), base_url, "fixture-user")
        .await
        .expect("connection_id_for")
        .expect("connection row exists");
    let discovered = vec![(cal_url.to_string(), Some("Work".to_string()))];
    models::seed_calendars_for_connection(store.pool(), conn_id, &discovered, &[])
        .await
        .expect("seed calendars");
    let calendar_id: (i64,) = sqlx::query_as("SELECT id FROM calendars WHERE url = ?")
        .bind(cal_url)
        .fetch_one(store.pool())
        .await
        .expect("calendar row");
    models::set_write_back(store.pool(), calendar_id.0, true)
        .await
        .expect("flag write_back");
    cal_url.to_string()
}

/// The saga's cfg: the organizer is supplied explicitly at each call site.
fn saga_cfg() -> RuntimeConfig {
    test_runtime_config()
}

/// An OutboxRow as the drain's claim would leave it (status 'sending',
/// attempts already bumped).
fn sending_row(id: i64, booking_id: i64, kind: &str, now: DateTime<Utc>) -> OutboxRow {
    OutboxRow {
        id,
        booking_id,
        kind: kind.to_string(),
        status: "sending".to_string(),
        attempts: 1,
        next_retry_at: fmt(now),
        last_error: None,
        sent_at: None,
    }
}

async fn fixture(with_writeback: bool) -> (bookie::db::Store, RuntimeConfig, i64, DateTime<Utc>) {
    let cfg = saga_cfg();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let et = models::event_type_by_slug(&pool, "30min")
        .await
        .expect("query")
        .expect("30min seeded");
    let booking_id = make_booking(&pool, et.id, "2026-12-07T10:00:00").await;
    if with_writeback {
        seed_writeback_calendar(&store).await;
    }
    (store, cfg, booking_id, fixed_now())
}

/// Seed an outbox row directly, without going through the booking router.
/// Calendar kinds are repeatable notices, so this is also the seed primitive
/// used by the drain tests; confirmation uses the same SQL shape.
async fn seed_outbox_row(pool: &SqlitePool, booking_id: i64, kind: &str, now: DateTime<Utc>) {
    sqlx::query("INSERT INTO email_outbox (booking_id, kind, next_retry_at) VALUES (?, ?, ?)")
        .bind(booking_id)
        .bind(kind)
        .bind(fmt(now))
        .execute(pool)
        .await
        .expect("seed outbox row");
}

async fn outbox_row(pool: &SqlitePool, booking_id: i64, kind: &str) -> OutboxRow {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE booking_id = ? AND kind = ?",
    )
    .bind(booking_id)
    .bind(kind)
    .fetch_one(pool)
    .await
    .expect("outbox row")
}

async fn booking_status(pool: &SqlitePool, booking_id: i64) -> String {
    sqlx::query_as::<_, (String,)>("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(pool)
        .await
        .expect("booking status")
        .0
}

// ── Task 1: saga-direct tests (RED first) ─────────────────────────────────

/// calendar_create → Written: the pointer is stored (href = the PD-47
/// resource URL, etag verbatim) and the row resolves Done.
#[tokio::test]
async fn saga_create_stores_pointer_and_done() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::Written {
        etag: Some("W/\"v1\"".to_string()),
    });
    let row = sending_row(1, booking_id, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    assert_eq!(
        writer.calls(),
        vec![format!("create:bookie-{booking_id}@bookie")]
    );

    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer,
        (
            "https://caldav.example.com/dav/work/bookie-".to_string()
                + &booking_id.to_string()
                + "@bookie.ics",
            Some("W/\"v1\"".to_string())
        )
    );
}

/// CR-02 interleaving: cancel wins after claim. Creates/updates must not
/// mutate a cancelled booking; deletes still clean up a prior remote write.
#[tokio::test]
async fn cancelled_booking_blocks_create_but_allows_delete() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"v1\""))
        .await
        .expect("seed pointer");
    models::cancel_booking(&pool, booking_id, &fmt(now))
        .await
        .expect("cancel booking");

    let create_writer = FakeWriter::new();
    let create_row = sending_row(1, booking_id, "calendar_create", now);
    assert_eq!(
        execute_calendar_row(&pool, &create_writer, &cfg, &create_row, now, ORGANIZER).await,
        SagaOutcome::Dead("booking cancelled".to_string())
    );
    assert!(create_writer.calls().is_empty());

    let delete_writer = FakeWriter::new();
    delete_writer.script_delete(WriteOutcome::Written { etag: None });
    let delete_row = sending_row(2, booking_id, "calendar_delete", now);
    assert_eq!(
        execute_calendar_row(&pool, &delete_writer, &cfg, &delete_row, now, ORGANIZER).await,
        SagaOutcome::Done
    );
    assert_eq!(delete_writer.calls().len(), 1);
}

/// A successful create without an ETag must leave the pointer incomplete,
/// not persist an empty etag that would produce an empty If-Match later.
#[tokio::test]
async fn saga_create_without_etag_keeps_href_without_etag() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::Written { etag: None });
    let row = sending_row(1, booking_id, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);

    let (href, etag): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(&pool)
            .await
            .expect("pointer columns");
    assert!(
        href.is_some(),
        "the successful create keeps its resource URL"
    );
    assert!(
        etag.is_none(),
        "an absent response ETag must be stored as NULL"
    );
}

/// A successful update without an ETag must not replace a valid pointer
/// with href + empty string, which would later send an empty If-Match.
#[tokio::test]
async fn saga_update_without_etag_does_not_store_empty_etag() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"old\""))
        .await
        .expect("seed pointer");
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::Written { etag: None });
    let row = sending_row(1, booking_id, "calendar_update", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);

    let (stored_href, etag): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(&pool)
            .await
            .expect("pointer columns");
    assert_eq!(stored_href.as_deref(), Some(href.as_str()));
    assert!(
        etag.is_none(),
        "an absent response ETag must be stored as NULL"
    );
}

/// calendar_create → ConflictOnCreate: falls through to the update path
/// (read_etag → update) — no duplicate-event path.
#[tokio::test]
async fn saga_create_conflict_falls_through_to_update() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::ConflictOnCreate);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"existing\"".to_string(),
    });
    writer.script_update(WriteOutcome::Written {
        etag: Some("W/\"v2\"".to_string()),
    });
    let row = sending_row(1, booking_id, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    let calls = writer.calls();
    assert_eq!(calls.len(), 3, "create, read_etag, update: {calls:?}");
    assert!(calls[0].starts_with("create:"), "first call is create");
    assert!(calls[1].starts_with("read_etag:"), "then re-read");
    assert!(
        calls[2].contains("@W/\"existing\""),
        "update carries the re-read etag: {}",
        calls[2]
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored from the update");
    assert_eq!(
        pointer.1.as_deref(),
        Some("W/\"v2\""),
        "etag from the update wins"
    );
}

/// calendar_update → PreconditionFailed: ONE re-read + ONE in-pass retry;
/// the fresh etag is persisted before the retry.
#[tokio::test]
async fn saga_update_412_rereads_then_retries_once() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = "https://caldav.example.com/dav/work/bookie-x@bookie.ics";
    models::set_calendar_pointer(&pool, booking_id, href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"fresh\"".to_string(),
    });
    writer.script_update(WriteOutcome::Written {
        etag: Some("W/\"v3\"".to_string()),
    });
    let row = sending_row(1, booking_id, "calendar_update", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    let calls = writer.calls();
    assert_eq!(
        calls.len(),
        3,
        "update, read_etag, update (one retry): {calls:?}"
    );
    assert!(
        calls[0].contains("@W/\"stale\""),
        "first update uses stored etag"
    );
    assert!(
        calls[2].contains("@W/\"fresh\""),
        "retry uses the fresh etag: {}",
        calls[2]
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer.1.as_deref(),
        Some("W/\"v3\""),
        "final etag from the retried update"
    );
}

/// calendar_update → 412 then the retry ALSO fails: Retry outcome (the
/// drain applies the PD-31 backoff) — the one-in-pass budget is respected.
#[tokio::test]
async fn saga_update_412_second_failure_is_retry() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = "https://caldav.example.com/dav/work/bookie-x@bookie.ics";
    models::set_calendar_pointer(&pool, booking_id, href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"fresh\"".to_string(),
    });
    writer.script_update(WriteOutcome::PreconditionFailed);
    let row = sending_row(1, booking_id, "calendar_update", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    match outcome {
        SagaOutcome::Retry(class) => assert!(!class.is_empty(), "sanitized class"),
        other => panic!("expected Retry, got {other:?}"),
    }
    assert_eq!(writer.calls().len(), 3, "exactly one in-pass retry");
}

/// calendar_update → 412 + re-read 404: the event is GONE → re-create.
#[tokio::test]
async fn saga_update_event_gone_recreates() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = "https://caldav.example.com/dav/work/bookie-x@bookie.ics";
    models::set_calendar_pointer(&pool, booking_id, href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::NotFound);
    writer.script_create(WriteOutcome::Written {
        etag: Some("W/\"v4\"".to_string()),
    });
    let row = sending_row(1, booking_id, "calendar_update", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    let calls = writer.calls();
    assert_eq!(calls.len(), 3, "update, read_etag, create: {calls:?}");
    assert!(
        calls[2].starts_with("create:"),
        "re-create after gone: {calls:?}"
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer replaced by the create");
    assert!(
        pointer
            .0
            .ends_with(&format!("bookie-{booking_id}@bookie.ics")),
        "pointer href is the deterministic create URL: {}",
        pointer.0
    );
}

/// calendar_delete → NotFound: idempotent success (D-31) — the pointer is
/// CLEARED and the row resolves Done.
#[tokio::test]
async fn saga_delete_404_clears_pointer_and_done() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = "https://caldav.example.com/dav/work/bookie-x@bookie.ics";
    models::set_calendar_pointer(&pool, booking_id, href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    let writer = FakeWriter::new();
    writer.script_delete(WriteOutcome::NotFound);
    let row = sending_row(1, booking_id, "calendar_delete", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    assert_eq!(writer.calls().len(), 1, "one delete call, no re-read");
    assert!(
        models::calendar_pointer(&pool, booking_id)
            .await
            .expect("pointer read")
            .is_none(),
        "pointer cleared"
    );
}

/// calendar_delete with NO stored pointer: Done without any writer call
/// (nothing was ever written — the 05-06 cancel no-op leg).
#[tokio::test]
async fn saga_delete_without_pointer_is_noop_done() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    let row = sending_row(1, booking_id, "calendar_delete", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    assert!(
        writer.calls().is_empty(),
        "no writer call without a pointer"
    );
}

/// A failed write resolves Retry with the writer's sanitized class —
/// never a panic, never a booking.status write.
#[tokio::test]
async fn saga_failed_write_is_retry_with_sanitized_class() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::Failed("server_error".to_string()));
    let row = sending_row(1, booking_id, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    match outcome {
        SagaOutcome::Retry(class) => assert_eq!(class, "server_error"),
        other => panic!("expected Retry, got {other:?}"),
    }
    let status: (String,) = sqlx::query_as("SELECT status FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(&pool)
        .await
        .expect("booking status");
    assert_eq!(
        status.0, "confirmed",
        "the saga never writes bookings.status"
    );
}

/// Unknown calendar_* kind: Dead with the static class, no writer call.
#[tokio::test]
async fn saga_unknown_kind_dead_letters() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    let row = sending_row(1, booking_id, "calendar_bogus", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    match outcome {
        SagaOutcome::Dead(class) => assert_eq!(class, "unknown calendar kind"),
        other => panic!("expected Dead, got {other:?}"),
    }
    assert!(
        writer.calls().is_empty(),
        "no writer call for an unknown kind"
    );
}

/// No write-back calendar: Retry with the honest disabled class.
#[tokio::test]
async fn saga_writeback_disabled_is_retry() {
    let (store, cfg, booking_id, now) = fixture(false).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    let row = sending_row(1, booking_id, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    match outcome {
        SagaOutcome::Retry(class) => assert_eq!(class, "calendar write-back disabled"),
        other => panic!("expected Retry, got {other:?}"),
    }
    assert!(writer.calls().is_empty(), "no writer call while disabled");
}

/// Booking row gone: Dead("booking gone") — terminal, no retry value.
#[tokio::test]
async fn saga_booking_gone_is_dead() {
    let (store, cfg, _booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let writer = FakeWriter::new();
    let row = sending_row(1, 999_999, "calendar_create", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    match outcome {
        SagaOutcome::Dead(class) => assert_eq!(class, "booking gone"),
        other => panic!("expected Dead, got {other:?}"),
    }
}

// ── Task 2: drain_once kind-dispatch tests (D-29/D-31/D-33) ───────────────

/// A seeded calendar_create row is claimed by the drain, executed through
/// FakeWriter, and resolved done with the pointer stored verbatim.
#[tokio::test]
async fn create_flow_puts_inm_star_and_stores_pointer() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::Written {
        etag: Some("W/\"drain-v1\"".to_string()),
    });
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, 1);
    assert_eq!(report.calendar_done, 1);
    assert_eq!(report.sent, 0);
    assert_eq!(
        writer.calls(),
        vec![format!("create:bookie-{booking_id}@bookie")]
    );
    let row = outbox_row(&pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "done");
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(
        pointer,
        (
            format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics"),
            Some("W/\"drain-v1\"".to_string())
        )
    );
}

/// INM:* collision falls through to re-read + update, never a second
/// create/event path.
#[tokio::test]
async fn create_conflict_falls_through_to_update() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::ConflictOnCreate);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"existing\"".to_string(),
    });
    writer.script_update(WriteOutcome::Written {
        etag: Some("W/\"drain-v2\"".to_string()),
    });
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.calendar_done, 1);
    let calls = writer.calls();
    assert_eq!(calls.len(), 3, "create, read_etag, update: {calls:?}");
    assert!(calls[0].starts_with("create:"));
    assert!(calls[1].starts_with("read_etag:"));
    assert!(
        calls[2].contains("@W/\"existing\""),
        "update etag: {}",
        calls[2]
    );
    assert_eq!(
        outbox_row(&pool, booking_id, "calendar_create")
            .await
            .status,
        "done"
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(pointer.1.as_deref(), Some("W/\"drain-v2\""));
}

/// A 412 update re-reads once, persists the fresh etag, and retries once.
#[tokio::test]
async fn update_412_rereads_then_retries_once() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    seed_outbox_row(&pool, booking_id, "calendar_update", now).await;
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"fresh\"".to_string(),
    });
    writer.script_update(WriteOutcome::Written {
        etag: Some("W/\"drain-v3\"".to_string()),
    });
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.calendar_done, 1);
    let calls = writer.calls();
    assert_eq!(calls.len(), 3, "update, read_etag, one retry: {calls:?}");
    assert!(calls[0].contains("@W/\"stale\""));
    assert!(
        calls[2].contains("@W/\"fresh\""),
        "retry etag: {}",
        calls[2]
    );
    assert_eq!(
        outbox_row(&pool, booking_id, "calendar_update")
            .await
            .status,
        "done"
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer stored");
    assert_eq!(pointer.1.as_deref(), Some("W/\"drain-v3\""));
}

/// A second 412 exhausts the one-in-pass budget and uses the shared PD-31
/// backoff; the booking remains confirmed.
#[tokio::test]
async fn update_412_second_failure_backs_off() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    seed_outbox_row(&pool, booking_id, "calendar_update", now).await;
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::Found {
        etag: "W/\"fresh\"".to_string(),
    });
    writer.script_update(WriteOutcome::PreconditionFailed);
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.failed, 1);
    assert_eq!(report.calendar_failed, 1);
    let row = outbox_row(&pool, booking_id, "calendar_update").await;
    assert_eq!(row.status, "pending");
    assert_eq!(row.attempts, 1);
    assert_eq!(row.next_retry_at, fmt(now + Duration::seconds(60)));
    assert_eq!(row.last_error.as_deref(), Some("calendar update failed"));
    assert_eq!(booking_status(&pool, booking_id).await, "confirmed");
}

/// A 412 followed by a 404 re-read means the event is gone: re-create it.
#[tokio::test]
async fn update_412_event_gone_recreates() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    seed_outbox_row(&pool, booking_id, "calendar_update", now).await;
    let writer = FakeWriter::new();
    writer.script_update(WriteOutcome::PreconditionFailed);
    writer.script_read(ReadOutcome::NotFound);
    writer.script_create(WriteOutcome::Written {
        etag: Some("W/\"drain-v4\"".to_string()),
    });
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.calendar_done, 1);
    let calls = writer.calls();
    assert_eq!(calls.len(), 3, "update, read_etag, create: {calls:?}");
    assert!(calls[2].starts_with("create:"), "re-create: {calls:?}");
    assert_eq!(
        outbox_row(&pool, booking_id, "calendar_update")
            .await
            .status,
        "done"
    );
    let pointer = models::calendar_pointer(&pool, booking_id)
        .await
        .expect("pointer read")
        .expect("pointer replaced");
    assert_eq!(pointer.0, href);
    assert_eq!(pointer.1.as_deref(), Some("W/\"drain-v4\""));
}

/// DELETE 404 is idempotent success and clears the pointer (D-31).
#[tokio::test]
async fn delete_404_is_success() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    models::set_calendar_pointer(&pool, booking_id, &href, Some("W/\"stale\""))
        .await
        .expect("seed pointer");
    seed_outbox_row(&pool, booking_id, "calendar_delete", now).await;
    let writer = FakeWriter::new();
    writer.script_delete(WriteOutcome::NotFound);
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.calendar_done, 1);
    assert_eq!(writer.calls().len(), 1);
    assert_eq!(
        outbox_row(&pool, booking_id, "calendar_delete")
            .await
            .status,
        "done"
    );
    assert!(
        models::calendar_pointer(&pool, booking_id)
            .await
            .expect("pointer read")
            .is_none()
    );
}

/// TM-P5-06d: repeated failed writes dead-letter through the normal
/// backoff, while bookings.status is never mutated.
#[tokio::test]
async fn failed_write_never_touches_booking_status() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = FakeWriter::new();
    let mail = fake_transport();
    let mut t = now;

    for attempt in 1..=outbox::MAX_ATTEMPTS {
        writer.script_create(WriteOutcome::Failed("server_error".to_string()));
        let report = drain_once(
            &pool,
            &snapshot_with_sender(mail.clone(), ORGANIZER, true),
            &writer,
            &cfg,
            t,
            DRAIN_LIMIT,
        )
        .await
        .expect("drain pass");
        assert_eq!(report.processed, 1, "attempt {attempt}");
        if attempt < outbox::MAX_ATTEMPTS {
            assert_eq!(report.failed, 1, "attempt {attempt}");
            t += Duration::seconds(outbox::BACKOFF_SECS[(attempt - 1) as usize] as i64);
        } else {
            assert_eq!(report.dead, 1, "final attempt dead-letters");
        }
    }

    let row = outbox_row(&pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "dead");
    assert_eq!(row.attempts, outbox::MAX_ATTEMPTS as i64);
    assert_eq!(row.last_error.as_deref(), Some("server_error"));
    assert_eq!(booking_status(&pool, booking_id).await, "confirmed");
}

/// A stored href without an ETag is a valid unconditional delete target;
/// it must not be treated as no pointer and skipped.
#[tokio::test]
async fn saga_delete_without_etag_sends_plain_delete() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    let href = format!("https://caldav.example.com/dav/work/bookie-{booking_id}@bookie.ics");
    sqlx::query("UPDATE bookings SET calendar_href = ?, calendar_etag = NULL WHERE id = ?")
        .bind(&href)
        .bind(booking_id)
        .execute(&pool)
        .await
        .expect("seed href without etag");
    let writer = FakeWriter::new();
    writer.script_delete(WriteOutcome::Written { etag: None });
    let row = sending_row(1, booking_id, "calendar_delete", now);

    let outcome = execute_calendar_row(&pool, &writer, &cfg, &row, now, ORGANIZER).await;
    assert_eq!(outcome, SagaOutcome::Done);
    assert_eq!(writer.calls(), vec![format!("delete:{href}@none")]);
}

/// Unknown free-TEXT calendar kinds dead-letter with a static class and
/// never reach the writer.
#[tokio::test]
async fn unknown_calendar_kind_dead_letters() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_bogus", now).await;
    let writer = FakeWriter::new();
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.dead, 1);
    assert_eq!(report.calendar_failed, 1);
    assert!(writer.calls().is_empty());
    let row = outbox_row(&pool, booking_id, "calendar_bogus").await;
    assert_eq!(row.status, "dead");
    assert_eq!(row.last_error.as_deref(), Some("unknown calendar kind"));
}

/// No selected write-back calendar is an honest retry class, then the
/// normal MAX_ATTEMPTS dead-letter; no panic and no writer call.
#[tokio::test]
async fn writeback_disabled_resolves_honestly() {
    let (store, cfg, booking_id, now) = fixture(false).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = FakeWriter::new();
    let mail = fake_transport();
    let mut t = now;

    for attempt in 1..=outbox::MAX_ATTEMPTS {
        let report = drain_once(
            &pool,
            &snapshot_with_sender(mail.clone(), ORGANIZER, true),
            &writer,
            &cfg,
            t,
            DRAIN_LIMIT,
        )
        .await
        .expect("drain pass");
        assert_eq!(report.processed, 1, "attempt {attempt}");
        if attempt == 1 {
            let row = outbox_row(&pool, booking_id, "calendar_create").await;
            assert_eq!(row.status, "pending");
            assert_eq!(
                row.last_error.as_deref(),
                Some("calendar write-back disabled")
            );
        }
        if attempt < outbox::MAX_ATTEMPTS {
            t += Duration::seconds(outbox::BACKOFF_SECS[(attempt - 1) as usize] as i64);
        }
    }
    let row = outbox_row(&pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "dead");
    assert_eq!(
        row.last_error.as_deref(),
        Some("calendar write-back disabled")
    );
    assert!(writer.calls().is_empty());
}

/// One pass handles both vocabularies: the confirmation goes through
/// FakeTransport and the calendar row through FakeWriter.
#[tokio::test]
async fn email_kinds_still_route_to_smtp() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "confirmation", now).await;
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = FakeWriter::new();
    writer.script_create(WriteOutcome::Written { etag: None });
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.processed, 2);
    assert_eq!(report.sent, 1);
    assert_eq!(report.calendar_done, 1);
    assert_eq!(mail.count(), 1, "email still sent through SMTP seam");
    assert_eq!(writer.calls().len(), 1, "calendar still executed");
    assert_eq!(
        outbox_row(&pool, booking_id, "confirmation").await.status,
        "done"
    );
    assert_eq!(
        outbox_row(&pool, booking_id, "calendar_create")
            .await
            .status,
        "done"
    );
}

/// NoopWriter is the calendar-less fail-safe: its writer class is
/// normalized to the same honest disabled retry vocabulary.
#[tokio::test]
async fn noop_writer_disabled_resolves_honestly() {
    let (store, cfg, booking_id, now) = fixture(true).await;
    let pool = store.pool().clone();
    seed_outbox_row(&pool, booking_id, "calendar_create", now).await;
    let writer = NoopWriter;
    let mail = fake_transport();

    let report = drain_once(
        &pool,
        &snapshot_with_sender(mail.clone(), ORGANIZER, true),
        &writer,
        &cfg,
        now,
        DRAIN_LIMIT,
    )
    .await
    .expect("drain pass");
    assert_eq!(report.calendar_failed, 1);
    let row = outbox_row(&pool, booking_id, "calendar_create").await;
    assert_eq!(row.status, "pending");
    assert_eq!(
        row.last_error.as_deref(),
        Some("calendar write-back disabled")
    );
    assert_eq!(booking_status(&pool, booking_id).await, "confirmed");
}
