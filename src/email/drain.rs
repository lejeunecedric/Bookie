//! 04-06: the durable-outbox drain — MAIL-01 delivery (confirmation /
//! reminder emails leave here), MAIL-03 retry + dead-letter, MAIL-05
//! bounded single-flight passes.
//!
//! Contract (D-22): every row is CLAIMED before any SMTP call —
//! `outbox::claim`'s rows_affected is the whole verdict (1 = send, 0 =
//! another pass won, skip). A crash between claim and send leaves the row
//! `sending`; the next boot's `recover_orphans` marks it dead, so a send
//! is never duplicated and a lost send is always visible.
//!
//! The kind string is the ONLY vocabulary the drain knows:
//! `RenderKind::from_kind_str` maps it (unknown → render-class failure —
//! never a second string site). Backoff offsets live in
//! `outbox::BACKOFF_SECS` via `mark_retry`, and the dead line is
//! `outbox::MAX_ATTEMPTS` — both stay in the store layer's single home
//! (04-01); the drain only decides retry-vs-dead.
//!
//! PD-42: `last_error` carries error CLASSES only — every string written
//! here is static text (the TransportError/RenderError Displays are
//! sanitized constants); logs carry row id + kind + attempt only, never
//! the recipient, subject, or the CRON/SMTP secrets.
//!
//! Every write to `last_error` funnels through `sanitize_class` — the
//! 200-char truncate cap from PD-42 — at the single `resolve_failure`
//! chokepoint.

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

use crate::calendar::saga::{self, SagaOutcome};
use crate::calendar::writer::CalendarWriter;
use crate::config::RuntimeConfig;
use crate::db::DbError;
use crate::db::{models, outbox};
use crate::email::manager::ManagerSnapshot;
use crate::email::render::{RenderKind, build_context, render_email};
use crate::email::transport::{OutboundEmail, SmtpTransport};

/// PD-32/D9: one drain pass is bounded — 50 rows per pass, oldest-due-first
/// (`due_rows_for_pass` applies category quotas before ordering).
pub const DRAIN_LIMIT: i64 = outbox::MAX_PASS_ROWS;

/// What one drain pass did. `processed` counts rows CLAIMED this pass
/// (sent + failed + dead); rows lost to a concurrent claim are skipped
/// and not counted (D-22).
#[derive(Debug, Default)]
pub struct DrainedReport {
    pub processed: usize,
    pub sent: usize,
    pub failed: usize,
    pub dead: usize,
    /// Calendar rows resolved successfully by the write-back saga (D-29).
    pub calendar_done: usize,
    /// Calendar rows sent back through retry/dead resolution.
    pub calendar_failed: usize,
}

/// One bounded drain pass. NO internal lock — callers own single-flight
/// (the 60 s tick in main.rs and POST /api/cron/run share [`DrainGate`]).
/// `now` is injected so tests drive a controlled instant (no sleeping).
pub async fn drain_once(
    pool: &SqlitePool,
    snapshot: &ManagerSnapshot,
    writer: &dyn CalendarWriter,
    cfg: &RuntimeConfig,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<DrainedReport, DbError> {
    // D9: consume exactly one shared turn, then use one frozen snapshot for
    // selection BEFORE any claim. Missing, unverified or undecryptable SMTP
    // leaves every email row untouched.
    let pass_turn = snapshot.next_pass_turn();
    let rows = outbox::due_rows_for_pass(
        pool,
        now,
        limit,
        snapshot.email_delivery_enabled(),
        pass_turn,
    )
    .await?;
    let mut report = DrainedReport::default();
    for row in rows {
        // D-22: claim BEFORE any SMTP call; rows_affected is the verdict.
        // The claim commits on its own — never wrap it in a transaction
        // that spans the send.
        match outbox::claim(pool, row.id).await {
            Ok(0) => {
                // Lost the race to another pass — skip, never send twice.
                tracing::debug!(row_id = row.id, "outbox row claimed elsewhere — skipping");
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                // DB trouble: leave the row pending for a later pass.
                tracing::warn!(row_id = row.id, error = %e, "outbox claim failed — row left pending");
                continue;
            }
        }
        report.processed += 1;
        // claim incremented the row: this is the attempt number just made
        // (the in-memory snapshot predates the claim).
        let attempt = row.attempts + 1;
        // D-29/PD-48: calendar kinds leave the email render+send path
        // AFTER the claim. The claim has already committed, so the saga
        // gets the same claim-before-send semantics as SMTP (D-22).
        if row.kind.starts_with("calendar_") {
            match saga::execute_calendar_row(pool, writer, cfg, &row, now, snapshot.sender()).await
            {
                SagaOutcome::Done => {
                    if let Err(e) = outbox::mark_done(pool, row.id, now).await {
                        tracing::warn!(row_id = row.id, error = %e, "mark_done failed — orphan recovery will cover");
                    }
                    report.calendar_done += 1;
                    tracing::debug!(row_id = row.id, kind = %row.kind, "calendar outbox row done");
                }
                SagaOutcome::Retry(class) => {
                    report.calendar_failed += 1;
                    resolve_failure(pool, &row, attempt, now, &class, &mut report).await;
                }
                SagaOutcome::Dead(class) => {
                    // Terminal saga failures (unknown kind, booking gone)
                    // dead-letter immediately, without consuming backoff.
                    report.calendar_failed += 1;
                    report.dead += 1;
                    let class = sanitize_class(&class);
                    if let Err(e) = outbox::mark_dead(pool, row.id, &class).await {
                        tracing::warn!(row_id = row.id, error = %e, "mark_dead failed — orphan recovery will cover");
                    }
                    tracing::warn!(row_id = row.id, kind = %row.kind, attempt, "calendar outbox row dead");
                }
            }
            continue;
        }
        match render_for_send(pool, cfg, &row).await {
            Err(class) => resolve_failure(pool, &row, attempt, now, &class, &mut report).await,
            Ok(msg) => match snapshot.send(msg).await {
                Ok(()) => {
                    if let Err(e) = outbox::mark_done(pool, row.id, now).await {
                        // Sent, but the row stays 'sending' → the next
                        // boot's orphan recovery dead-letters it (D-22).
                        tracing::warn!(row_id = row.id, error = %e, "mark_done failed — orphan recovery will cover");
                    }
                    report.sent += 1;
                    tracing::debug!(row_id = row.id, kind = %row.kind, "outbox row sent");
                }
                Err(e) => {
                    // TransportError's Display is a static sanitized class
                    // (04-03) — safe to store in last_error as-is (PD-42).
                    resolve_failure(pool, &row, attempt, now, &e.to_string(), &mut report).await;
                }
            },
        }
    }
    Ok(report)
}

/// Render one claimed row into a sendable email. The Err payload is the
/// sanitized `last_error` class (PD-42): static text only — never the
/// recipient, subject, or arbitrary DB content (the kind column is free
/// TEXT, so an unknown kind is logged, never echoed into last_error).
///
/// Every pre-send failure — unknown kind, missing rows, DB load trouble,
/// render errors — takes the SAME retry/dead path: a transient failure
/// must not strand the row in 'sending' (that state is only reachable by
/// a crash between claim and resolution, and orphan recovery owns it).
async fn render_for_send(
    pool: &SqlitePool,
    cfg: &RuntimeConfig,
    row: &outbox::OutboxRow,
) -> Result<OutboundEmail, String> {
    let Some(kind) = RenderKind::from_kind_str(&row.kind) else {
        return Err("render: unknown kind".to_string());
    };
    // The drain holds only the outbox row's booking_id — load the booking
    // unscoped (booking_by_id is the SEC-01 visitor-scoped variant), then
    // its event type by id.
    let booking = models::booking_row_by_id(pool, row.booking_id)
        .await
        .map_err(|e| {
            tracing::warn!(row_id = row.id, error = %e, "booking load failed");
            "render: booking load failed".to_string()
        })?;
    let Some(booking) = booking else {
        return Err("render: booking row missing".to_string());
    };
    let event = models::event_type_by_id(pool, booking.event_type_id)
        .await
        .map_err(|e| {
            tracing::warn!(row_id = row.id, error = %e, "event type load failed");
            "render: event load failed".to_string()
        })?;
    let Some(event) = event else {
        return Err("render: event row missing".to_string());
    };
    // build_context issues the fresh PD-38 token pairs for actionable
    // kinds (confirmation / reminders) and logs ids only.
    let ctx = build_context(pool, &booking, &event, cfg, kind)
        .await
        .map_err(|e| format!("render: {e}"))?;
    let mut msg = render_email(kind, &ctx, cfg).map_err(|e| format!("render: {e}"))?;
    // PD-41 / D-24 (04-07): the host Cc copy — notice kinds (cancellation /
    // reschedule) carry [host].notify_email as Cc when set. ONE message per
    // notice: the Cc is a header, not a second outbox row, so idempotency
    // is untouched. Unset → visitor-only, never an error. Confirmation /
    // reminders stay visitor-only. The Cc necessarily carries the visitor's
    // name/email as recipient-needed (PD-41 recorded acceptance). This is
    // the ONE home for the Cc fill (the renderer deliberately leaves cc
    // None — 04-05 seam note).
    if matches!(kind, RenderKind::Cancellation | RenderKind::Reschedule) {
        msg.cc = cfg.host.notify_email.clone();
    }
    Ok(msg)
}

/// PD-42 truncate cap for `last_error` (the column contract from 04-01).
/// Inputs are already sanitized static classes; the cap is the belt to
/// that braces — nothing longer than 200 chars can ever reach the row.
fn sanitize_class(class: &str) -> String {
    class.chars().take(200).collect()
}

/// Retry-vs-dead for a failed attempt: the 5th consecutive failure
/// (outbox::MAX_ATTEMPTS) marks the row dead with a visible class;
/// attempts 1–4 go back to pending on the outbox::BACKOFF_SECS schedule
/// (mark_retry reads the post-claim attempts and picks the offset).
async fn resolve_failure(
    pool: &SqlitePool,
    row: &outbox::OutboxRow,
    attempt: i64,
    now: DateTime<Utc>,
    class: &str,
    report: &mut DrainedReport,
) {
    // The single chokepoint for EVERY last_error write (PD-42).
    let class = sanitize_class(class);
    if attempt >= outbox::MAX_ATTEMPTS as i64 {
        let outcome = outbox::mark_dead(pool, row.id, &class).await;
        report.dead += 1;
        match outcome {
            Ok(()) => tracing::warn!(
                row_id = row.id,
                kind = %row.kind,
                attempt,
                "outbox row dead after max attempts"
            ),
            Err(e) => tracing::warn!(
                row_id = row.id,
                error = %e,
                "mark_dead failed — orphan recovery will cover"
            ),
        }
    } else {
        let outcome = outbox::mark_retry(pool, row.id, now, &class).await;
        report.failed += 1;
        match outcome {
            Ok(()) => tracing::warn!(
                row_id = row.id,
                kind = %row.kind,
                attempt,
                "outbox send failed — retry scheduled"
            ),
            Err(e) => tracing::warn!(
                row_id = row.id,
                error = %e,
                "mark_retry failed — orphan recovery will cover"
            ),
        }
    }
}

/// PD-32 / D-25 single-flight: the tokio mutex shared by the 60 s drain
/// tick (main.rs) and POST /api/cron/run. `try_lock` means a concurrent
/// caller gets `Ok(None)` — "already running" — instead of stacking a
/// second pass; the guard is held for the whole pass and released on
/// every exit path.
pub struct DrainGate {
    lock: tokio::sync::Mutex<()>,
}

impl Default for DrainGate {
    fn default() -> Self {
        Self::new()
    }
}

impl DrainGate {
    pub fn new() -> Self {
        Self {
            lock: tokio::sync::Mutex::new(()),
        }
    }

    /// One bounded pass under the shared lock. `Ok(None)` = a pass is
    /// already running (callers map this to "already_running"); the
    /// report carries what the pass did otherwise.
    pub async fn try_drain(
        &self,
        pool: &SqlitePool,
        snapshot: &ManagerSnapshot,
        writer: &dyn CalendarWriter,
        cfg: &RuntimeConfig,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Option<DrainedReport>, DbError> {
        let Ok(guard) = self.lock.try_lock() else {
            return Ok(None);
        };
        let report = drain_once(pool, snapshot, writer, cfg, now, limit).await?;
        drop(guard);
        Ok(Some(report))
    }
}
