//! Durable outbox store layer (plan 04-01) — the seed/claim/due/resolve
//! primitives every Phase-4 side effect rides on (MAIL-05) and the
//! no-double-send mechanism (MAIL-03, D-22 claim-before-send).
//!
//! Data-layer rules (same as `models.rs`): SQL lives here, never in
//! http/booking; this module never imports axum. Datetimes are stored and
//! compared as `DATETIME_FMT` strings — lexicographic order is exact within
//! one format, so every writer here formats through `chrono` instead of
//! SQLite's `datetime('now')` (space separator would sort differently).
//!
//! The dedup and claim verdicts are DATABASE-enforced, not app-enforced:
//! `ux_outbox_one_shot` (migration 0008) makes a duplicate one-shot seed a
//! no-op, and `claim` is an atomic UPDATE gated on status='pending' whose
//! rows_affected is the whole verdict (TM-P4-01).

use chrono::{DateTime, Duration, Utc};
use sqlx::sqlite::SqlitePool;
use sqlx::{Executor, Sqlite};

use super::models::DATETIME_FMT;
use super::{DbError, Result};

/// PD-31 backoff schedule: delay after failed attempt 1..4 (seconds) —
/// 1 min, 5 min, 15 min, 1 h. D-23's fifth listed value (4 h) is
/// SUPERSEDED: the row goes dead at the 5th failed attempt (D-22), so a
/// fifth delay would only precede an attempt that is forbidden.
pub const BACKOFF_SECS: [u64; 4] = [60, 300, 900, 3600];

/// D-22: after this many failed attempts the row is dead, never retried.
pub const MAX_ATTEMPTS: u64 = 5;

/// Phase 8 D9: one pass is capped at 50 with dynamic 25/25 category quotas.
pub const MAX_PASS_ROWS: i64 = 50;
pub const CATEGORY_QUOTA: i64 = 25;

/// One `email_outbox` row as the drain sees it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OutboxRow {
    pub id: i64,
    pub booking_id: i64,
    pub kind: String,
    pub status: String,
    pub attempts: i64,
    pub next_retry_at: String,
    pub last_error: Option<String>,
    pub sent_at: Option<String>,
}

fn fmt(now: DateTime<Utc>) -> String {
    now.format(DATETIME_FMT).to_string()
}

/// Seed a one-shot email (confirmation / reminder_24h / reminder_1h).
///
/// INSERT OR IGNORE against the partial unique index `ux_outbox_one_shot`
/// (0008): a second one-shot seed for the same booking silently no-ops —
/// the index, not application logic, is the arbiter (D-21, TM-P4-01).
/// `next_retry_at` is when the email becomes due (reminders: start − 24 h /
/// start − 1 h; confirmations: immediately).
pub async fn seed_one_shot<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    kind: &str,
    next_retry_at: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO email_outbox (booking_id, kind, next_retry_at) VALUES (?, ?, ?)",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(fmt(next_retry_at))
    .execute(exec)
    .await?;
    Ok(())
}

/// Seed a repeatable notice (cancellation / reschedule) — intentionally
/// NOT covered by the unique index; one booking may generate many
/// (D-21). Takes `now` like the other writers so every stored timestamp
/// uses the single DATETIME_FMT format (lexicographic comparison invariant).
pub async fn seed_notice<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    kind: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query("INSERT INTO email_outbox (booking_id, kind, next_retry_at) VALUES (?, ?, ?)")
        .bind(booking_id)
        .bind(kind)
        .bind(fmt(now))
        .execute(exec)
        .await?;
    Ok(())
}

/// PD-36 (04-07): re-time PENDING reminder rows IN PLACE after a
/// reschedule move — `next_retry_at = new_start − 24 h / − 1 h`. UPDATE,
/// not reseed: preserves attempts history and cannot collide with
/// `ux_outbox_one_shot` (a reseed would). Rides the move's write lock, so
/// it is atomic with the move itself. `done`/`dead` rows are NEVER
/// touched — a fired reminder is not re-sent (TM-P4-20 recorded MVP
/// limitation). NOT enable-flag gated: this is move hygiene, not a seed —
/// a committed move must never leave pending reminders pointing at the
/// old slot. CR-02 (04-REVIEW): a reminder is re-armed ONLY while its new
/// fire time is strictly in the future (`new fire > now` — the PD-37
/// invariant at re-timing time); a row whose new fire time is already past
/// (reschedule to a slot <24 h out) is dead-lettered in the SAME statement
/// with the static class 'reminder stale after reschedule' so it can NEVER
/// fire late with a wrong hardcoded countdown. ONE UPDATE (the executor is
/// move-consumed): re-time the future rows, retire the stale ones. Returns
/// the rows touched (logging only; PD-42: never log row content).
pub async fn retiming_pending_reminders<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    new_start_24h: DateTime<Utc>,
    new_start_1h: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<u64> {
    let t24 = fmt(new_start_24h);
    let t1 = fmt(new_start_1h);
    let now_s = fmt(now);
    // Guard (CR-02 / PD-37): lexicographic compare on the single
    // DATETIME_FMT. `fire` below is the row's NEW fire time:
    // `CASE kind WHEN 'reminder_24h' THEN t24 ELSE t1 END`.
    let result = sqlx::query(
        "UPDATE email_outbox \
         SET next_retry_at = CASE \
                 WHEN CASE kind WHEN 'reminder_24h' THEN ? ELSE ? END > ? \
                 THEN CASE kind WHEN 'reminder_24h' THEN ? ELSE ? END \
                 ELSE next_retry_at \
             END, \
             status = CASE \
                 WHEN CASE kind WHEN 'reminder_24h' THEN ? ELSE ? END <= ? \
                 THEN 'dead' ELSE status \
             END, \
             last_error = CASE \
                 WHEN CASE kind WHEN 'reminder_24h' THEN ? ELSE ? END <= ? \
                 THEN 'reminder stale after reschedule' ELSE last_error \
             END \
         WHERE booking_id = ? \
           AND kind IN ('reminder_24h', 'reminder_1h') \
           AND status = 'pending'",
    )
    .bind(&t24)
    .bind(&t1)
    .bind(&now_s)
    .bind(&t24)
    .bind(&t1)
    .bind(&t24)
    .bind(&t1)
    .bind(&now_s)
    .bind(&t24)
    .bind(&t1)
    .bind(&now_s)
    .bind(booking_id)
    .execute(exec)
    .await?;
    Ok(result.rows_affected())
}

/// CR-01 (04-REVIEW): retire a booking's PENDING reminder rows when the
/// booking is cancelled — status 'dead' + the static class 'booking
/// cancelled' (no interpolation; same last_error discipline as
/// [`recover_orphans`]). Dead, not deleted: visible, never re-selected by
/// the drain — a cancelled booking can never receive a reminder email.
/// `done` rows (already sent) and notice kinds are NEVER touched. Called
/// INSIDE the cancel handler's flip transaction (atomic with the status
/// flip + the cancellation notice seed). Returns the retired count for
/// logging only.
pub async fn cancel_pending_reminders<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE email_outbox SET status = 'dead', last_error = 'booking cancelled' \
         WHERE booking_id = ? \
           AND kind IN ('reminder_24h', 'reminder_1h') \
           AND status = 'pending'",
    )
    .bind(booking_id)
    .execute(exec)
    .await?;
    Ok(result.rows_affected())
}

/// D-28/D-29 seed gate: write-back is enabled iff exactly one calendars
/// row carries write_back = 1 ([`models::write_back_count`] == 1). The
/// single seed-time vocabulary for book/reschedule/cancel (PD-39 applied
/// to the D-28 config): disabled write-back seeds NOTHING — no row, no
/// per-kind flag involved (calendar kinds are governed by this one
/// config; drain-side flags stay email-only). Executor-generic so the
/// gate can read through the surrounding transaction.
pub async fn write_back_enabled<'e, E: Executor<'e, Database = Sqlite>>(exec: E) -> Result<bool> {
    Ok(super::models::write_back_count(exec).await? == 1)
}

/// CR-02 calendar idiom (D-29): retire a booking's PENDING and SENDING
/// create/update calendar rows when the booking is cancelled — status
/// 'dead' + the static class 'booking cancelled'. Dead, not deleted:
/// visible, never re-selected by the drain. A claimed CalDAV call can
/// finish after cancel; its late result cannot re-arm the row. The
/// separately seeded calendar_delete is intentionally not touched.
/// `done`/`dead` rows and EMAIL kinds are NEVER touched. Called INSIDE the
/// cancel transaction (atomic with the status flip + delete seed).
pub async fn cancel_pending_calendar_rows<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE email_outbox SET status = 'dead', last_error = 'booking cancelled' \
         WHERE booking_id = ? \
           AND kind IN ('calendar_create', 'calendar_update') \
           AND status IN ('pending', 'sending')",
    )
    .bind(booking_id)
    .execute(exec)
    .await?;
    Ok(result.rows_affected())
}

/// PD-36 UPDATE-not-reseed for the calendar saga (D-29): re-target a
/// booking's PENDING calendar_create row IN PLACE to calendar_update when
/// a reschedule move commits — preserves attempts history and cannot
/// collide with a reseed; atomic with the move, so a committed move can
/// never leave a row pointing at the old slot. `done`/`dead` rows and
/// EMAIL kinds are NEVER touched. Returns the rows touched (0 ⇒ the
/// caller takes the pointer/update or the re-create leg). Logging only.
pub async fn retarget_pending_calendar_create<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE email_outbox SET kind = 'calendar_update' \
         WHERE booking_id = ? \
           AND kind = 'calendar_create' \
           AND status = 'pending'",
    )
    .bind(booking_id)
    .execute(exec)
    .await?;
    Ok(result.rows_affected())
}

/// D-22 claim-before-send: atomically flip a pending row to 'sending' and
/// bump attempts. The returned rows_affected IS the verdict — 1 means this
/// caller owns the row and may send; 0 means someone else claimed it (or it
/// left 'pending') and the caller MUST skip sending. Never wrap this in a
/// transaction that spans the SMTP call: the claim must commit first.
pub async fn claim(pool: &SqlitePool, id: i64) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE email_outbox SET status='sending', attempts=attempts+1 \
         WHERE id = ? AND status='pending'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Send succeeded: status 'done' + sent_at. Done rows are outside the
/// due-select predicate forever — a sent email is never re-selected.
pub async fn mark_done(pool: &SqlitePool, id: i64, now: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "UPDATE email_outbox SET status='done', sent_at = ? WHERE id = ? AND status='sending'",
    )
    .bind(fmt(now))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Send failed and attempts < MAX_ATTEMPTS: back to 'pending' with
/// next_retry_at = now + BACKOFF_SECS[attempts-1] (PD-31; the index is
/// clamped defensively to the last schedule entry) and last_error set to
/// the caller's sanitized string (never raw SMTP diagnostics with PII).
pub async fn mark_retry(
    pool: &SqlitePool,
    id: i64,
    now: DateTime<Utc>,
    last_error: &str,
) -> Result<()> {
    let (attempts,): (i64,) = sqlx::query_as("SELECT attempts FROM email_outbox WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(DbError::from)?;
    let idx = (attempts - 1).clamp(0, BACKOFF_SECS.len() as i64 - 1) as usize;
    let next = now + Duration::seconds(BACKOFF_SECS[idx] as i64);
    sqlx::query(
        "UPDATE email_outbox SET status='pending', next_retry_at = ?, last_error = ? \
         WHERE id = ? AND status='sending'",
    )
    .bind(fmt(next))
    .bind(last_error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Permanent failure (attempts hit MAX_ATTEMPTS, or an unretryable error):
/// status 'dead' + last_error. Dead rows are never dropped silently (D-23)
/// and never re-selected by the drain.
pub async fn mark_dead(pool: &SqlitePool, id: i64, last_error: &str) -> Result<()> {
    sqlx::query(
        "UPDATE email_outbox SET status='dead', last_error = ? WHERE id = ? AND status='sending'",
    )
    .bind(last_error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Legacy uncategorized drain select, retained for older store callers.
/// Runtime passes use [`due_rows_for_pass`] so D9 quotas and the SMTP guard
/// apply before any claim. Pending rows are oldest first, capped at `limit`.
/// The predicate is status='pending' ONLY — 'sending' rows are
/// excluded forever (D-22: a row mid-send is owned by its claimer, and a
/// restart marks orphans dead instead of re-sending them). Served by
/// ix_outbox_due (status, next_retry_at).
pub async fn due_rows(pool: &SqlitePool, now: DateTime<Utc>, limit: i64) -> Result<Vec<OutboxRow>> {
    let rows = sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox \
         WHERE status='pending' AND next_retry_at <= ? \
         ORDER BY next_retry_at LIMIT ?",
    )
    .bind(fmt(now))
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(DbError::from)?;
    Ok(rows)
}

async fn due_rows_category(
    pool: &SqlitePool,
    now: DateTime<Utc>,
    limit: i64,
    calendar: bool,
) -> Result<Vec<OutboxRow>> {
    let sql = if calendar {
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox \
         WHERE status='pending' AND next_retry_at <= ? AND kind GLOB 'calendar_*' \
         ORDER BY next_retry_at, id LIMIT ?"
    } else {
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox \
         WHERE status='pending' AND next_retry_at <= ? AND kind NOT GLOB 'calendar_*' \
         ORDER BY next_retry_at, id LIMIT ?"
    };
    sqlx::query_as::<_, OutboxRow>(sql)
        .bind(fmt(now))
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(DbError::from)
}

/// D9 selection before ANY claim. With delivery disabled, email rows are not
/// even selected and therefore keep pending status/attempts/retry timestamps.
/// With delivery enabled, reserve 25/25 at the production limit. Below 50,
/// even turns give calendar the extra slot and odd turns give email the extra
/// slot, preventing a sustained backlog from starving either category. Unused
/// quota is always filled from the other category before oldest-due sorting.
pub async fn due_rows_for_pass(
    pool: &SqlitePool,
    now: DateTime<Utc>,
    limit: i64,
    email_enabled: bool,
    pass_turn: u64,
) -> Result<Vec<OutboxRow>> {
    let limit = limit.clamp(0, MAX_PASS_ROWS);
    if limit == 0 {
        return Ok(Vec::new());
    }
    if !email_enabled {
        return due_rows_category(pool, now, limit, true).await;
    }

    let (calendar_quota, email_quota) = if limit == MAX_PASS_ROWS {
        (CATEGORY_QUOTA, CATEGORY_QUOTA)
    } else if pass_turn % 2 == 0 {
        ((limit + 1) / 2, limit / 2)
    } else {
        (limit / 2, (limit + 1) / 2)
    };
    let calendars = due_rows_category(pool, now, limit, true).await?;
    let emails = due_rows_category(pool, now, limit, false).await?;
    let mut selected = Vec::with_capacity(limit as usize);
    selected.extend(calendars.iter().take(calendar_quota as usize).cloned());
    selected.extend(emails.iter().take(email_quota as usize).cloned());

    let mut remainder = limit - selected.len() as i64;
    if remainder > 0 {
        for row in calendars
            .iter()
            .skip(calendar_quota as usize)
            .chain(emails.iter().skip(email_quota as usize))
        {
            selected.push(row.clone());
            remainder -= 1;
            if remainder == 0 {
                break;
            }
        }
    }
    selected.sort_by(|left, right| {
        left.next_retry_at
            .cmp(&right.next_retry_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(selected)
}

/// Boot-time orphan recovery (TM-P4-02): rows stuck in 'sending' mean a
/// previous process died mid-send. Flip them all to 'dead' with a visible
/// last_error — tracked, never auto-retried, so a restart can NEVER
/// double-send (D-22, MAIL-03 restart criterion). Returns the recovered
/// count for the boot log line.
pub async fn recover_orphans(pool: &SqlitePool) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE email_outbox SET status='dead', last_error='interrupted by restart' \
         WHERE status='sending'",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}
