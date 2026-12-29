//! Row structs + runtime `query`/`query_as` (bind-only — TM-P1-03: every value
//! reaches SQL via `.bind()`; query text is static literals only) and the
//! idempotent config→DB seeders (MoriNet `ensure_admin`/`seed_vault` idiom).

use chrono::{DateTime, Duration, NaiveDate, Utc};
use rand::Rng;
use sqlx::sqlite::SqlitePool;
use sqlx::{Executor, FromRow, Sqlite};
use std::collections::BTreeMap;

use crate::config::{CaldavSection, DateOverride, EventTypeDef, OverrideKind, WeeklyHours};

use super::{DbError, Result};

/// A newly issued admin session. Plaintext tokens are returned once; only
/// their hashes are persisted (D-52).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedSession {
    pub token: String,
    pub csrf_token: String,
}

/// Stored session row. Hashes are the only credential material in SQLite.
#[derive(Debug, Clone, FromRow)]
pub struct SessionRow {
    pub token_hash: String,
    pub csrf_hash: String,
    pub created_at: String,
    pub expires_at: String,
}

/// Persistence for opaque, server-side admin sessions.
#[derive(Clone)]
pub struct SessionStore {
    pool: SqlitePool,
}

impl SessionStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Issue independent session and CSRF secrets, returning plaintext once.
    pub async fn create(&self, now: DateTime<Utc>) -> Result<IssuedSession> {
        let token = random_token();
        let csrf_token = random_token();
        let created_at = wire_datetime(now);
        let expires_at = wire_datetime(now + Duration::hours(8));
        sqlx::query(
            "INSERT INTO sessions (token_hash, csrf_hash, created_at, expires_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(sha256_hex(&token))
        .bind(sha256_hex(&csrf_token))
        .bind(&created_at)
        .bind(&expires_at)
        .execute(&self.pool)
        .await
        .map_err(DbError::from)?;
        Ok(IssuedSession { token, csrf_token })
    }

    /// Validate a plaintext cookie token at `now`; expired and unknown tokens
    /// fail closed.
    pub async fn validate(&self, token: &str, now: DateTime<Utc>) -> Result<Option<SessionRow>> {
        let row = sqlx::query_as::<_, SessionRow>(
            "SELECT token_hash, csrf_hash, created_at, expires_at \
             FROM sessions WHERE token_hash = ?",
        )
        .bind(sha256_hex(token))
        .fetch_optional(&self.pool)
        .await
        .map_err(DbError::from)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let expires = chrono::NaiveDateTime::parse_from_str(&row.expires_at, DATETIME_FMT)
            .map(|value| value.and_utc());
        match expires {
            Ok(expires) if now < expires => Ok(Some(row)),
            _ => Ok(None),
        }
    }

    /// Invalidate server-side. Returns whether a live row was deleted.
    pub async fn destroy(&self, token: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(sha256_hex(token))
            .execute(&self.pool)
            .await
            .map_err(DbError::from)?;
        Ok(result.rows_affected() > 0)
    }
}

fn random_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn wire_datetime(value: DateTime<Utc>) -> String {
    value.format(DATETIME_FMT).to_string()
}

/// Wire format for local/UTC datetimes (TIME-01 storage rule).
pub const DATETIME_FMT: &str = "%Y-%m-%dT%H:%M:%S";

#[derive(Debug, Clone, FromRow)]
pub struct EventTypeRow {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub duration_min: i64,
    pub slot_increment_min: i64,
    pub buffer_before_min: i64,
    pub buffer_after_min: i64,
    pub min_notice_min: i64,
    pub booking_window_days: i64,
    pub video_mode: String,
    pub jitsi_host: Option<String>,
    pub video_url_template: Option<String>,
    pub active: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct BookingRow {
    pub id: i64,
    pub event_type_id: i64,
    pub local_start: String,
    pub local_end: String,
    pub zone_id: String,
    pub utc_start: String,
    pub utc_end: String,
    pub attendee_name: String,
    pub attendee_email: String,
    pub attendees_json: String,
    pub notes: String,
    pub video_url: Option<String>,
    pub status: String,
    pub created_at: String,
    pub cancelled_at: Option<String>,
    /// 05-01 (D-27): CalDAV event pointer — NULL until the write-back
    /// saga (05-02) stores it, cleared on cancel-retry (05-05/05-06).
    pub calendar_href: Option<String>,
    /// D-31/TM-P5-04: server ETag stored BYTE-FOR-BYTE, never
    /// re-encoded at the storage layer.
    pub calendar_etag: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct WeeklyRuleRow {
    pub id: i64,
    pub event_type_id: Option<i64>,
    pub day_of_week: i64,
    pub start_hhmm: String,
    pub end_hhmm: String,
}

impl WeeklyRuleRow {
    /// Convert to the engine's typed form; returns None on unparseable rows
    /// (defensive — seeders always write valid "HH:MM").
    pub fn to_hours(&self) -> Option<WeeklyHours> {
        Some(WeeklyHours {
            day_of_week: self.day_of_week.try_into().ok()?,
            start_min: parse_hhmm(&self.start_hhmm)?,
            end_min: parse_hhmm(&self.end_hhmm)?,
        })
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct DateOverrideRow {
    pub id: i64,
    pub event_type_id: Option<i64>,
    pub date: String,
    pub kind: String,
    pub start_hhmm: Option<String>,
    pub end_hhmm: Option<String>,
}

impl DateOverrideRow {
    pub fn to_override(&self) -> Option<DateOverride> {
        use chrono::NaiveDate;
        let date = NaiveDate::parse_from_str(&self.date, "%Y-%m-%d").ok()?;
        let kind = match self.kind.as_str() {
            "blocked" => OverrideKind::Blocked,
            "custom" => OverrideKind::Custom,
            _ => return None,
        };
        Some(DateOverride {
            date,
            kind,
            start_min: self.start_hhmm.as_deref().and_then(parse_hhmm),
            end_min: self.end_hhmm.as_deref().and_then(parse_hhmm),
        })
    }
}

fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let h: u32 = h.parse().ok().filter(|v| *v < 24)?;
    let m: u32 = m.parse().ok().filter(|v| *v < 60)?;
    Some(h * 60 + m)
}

fn hhmm(min: u32) -> String {
    format!("{:02}:{:02}", min / 60, min % 60)
}

// ---------------------------------------------------------------------------
// Reads (generic over Executor so the claim transaction can run them on `tx`)
// ---------------------------------------------------------------------------

pub async fn event_type_by_slug<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    slug: &str,
) -> Result<Option<EventTypeRow>> {
    sqlx::query_as::<_, EventTypeRow>(
        "SELECT id, slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template, active \
         FROM event_types WHERE slug = ? AND active = 1",
    )
    .bind(slug)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

/// 04-06 drain seam: event type by primary key, NO active filter — a
/// booking made while an event type was active must still render its
/// emails after the type is deactivated (the 04-05 handoff note).
pub async fn event_type_by_id<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    event_type_id: i64,
) -> Result<Option<EventTypeRow>> {
    sqlx::query_as::<_, EventTypeRow>(
        "SELECT id, slug, title, description, duration_min, slot_increment_min, \
         buffer_before_min, buffer_after_min, min_notice_min, booking_window_days, \
         video_mode, jitsi_host, video_url_template, active \
         FROM event_types WHERE id = ?",
    )
    .bind(event_type_id)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

pub async fn booking_by_id<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    event_type_id: i64,
) -> Result<Option<BookingRow>> {
    sqlx::query_as::<_, BookingRow>(
        "SELECT id, event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
         attendee_name, attendee_email, attendees_json, notes, video_url, status, \
         created_at, cancelled_at, calendar_href, calendar_etag \
         FROM bookings WHERE id = ? AND event_type_id = ?",
    )
    .bind(booking_id)
    .bind(event_type_id)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

/// 04-06 drain seam: booking lookup by primary key ONLY. `booking_by_id`
/// scopes by event type (the SEC-01 visitor flows); the outbox drain holds
/// only the row's booking_id, so it needs the unscoped variant.
pub async fn booking_row_by_id<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<Option<BookingRow>> {
    sqlx::query_as::<_, BookingRow>(
        "SELECT id, event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
         attendee_name, attendee_email, attendees_json, notes, video_url, status, \
         created_at, cancelled_at, calendar_href, calendar_etag \
         FROM bookings WHERE id = ?",
    )
    .bind(booking_id)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

/// SEC-01: booking lookup scoped by id + event + confirmation secret hash.
/// NULL stored secret (legacy rows) fails closed — the query returns None.
pub async fn booking_by_id_and_secret<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    event_type_id: i64,
    secret_hash: &str,
) -> Result<Option<BookingRow>> {
    sqlx::query_as::<_, BookingRow>(
        "SELECT id, event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
         attendee_name, attendee_email, attendees_json, notes, video_url, status, \
         created_at, cancelled_at, calendar_href, calendar_etag \
         FROM bookings WHERE id = ? AND event_type_id = ? AND confirm_secret_hash = ?",
    )
    .bind(booking_id)
    .bind(event_type_id)
    .bind(secret_hash)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

/// SEC-01: rotate the confirmation secret hash (a reschedule mints a fresh
/// one so the inline success render can link the .ics with a valid ?s=).
/// Runs inside the move tx right after move_booking_in_place locked the row,
/// so exactly one row must be affected — anything else is a bug, not a race:
/// fail loudly (booking id only, never the secret — TM-P3-03).
pub async fn rotate_confirm_secret<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    confirm_secret_hash: &str,
) -> Result<()> {
    let result = sqlx::query("UPDATE bookings SET confirm_secret_hash = ? WHERE id = ?")
        .bind(confirm_secret_hash)
        .bind(booking_id)
        .execute(exec)
        .await
        .map_err(DbError::from)?;
    if result.rows_affected() != 1 {
        return Err(DbError::Sqlx(sqlx::Error::Protocol(format!(
            "rotate_confirm_secret: expected 1 row for booking {booking_id}, got {}",
            result.rows_affected()
        ))));
    }
    Ok(())
}

/// Global weekly rules (event_type_id IS NULL). Per-event custom hours are
/// seeded per event id by `seed_event_types` and read via
/// `weekly_rules_for_event` (PD-19).
pub async fn weekly_rules<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
) -> Result<Vec<WeeklyRuleRow>> {
    sqlx::query_as::<_, WeeklyRuleRow>(
        "SELECT id, event_type_id, day_of_week, start_hhmm, end_hhmm \
         FROM availability_rules WHERE event_type_id IS NULL \
         ORDER BY day_of_week, start_hhmm",
    )
    .fetch_all(exec)
    .await
    .map_err(DbError::from)
}

/// Event-scoped weekly rules (PD-19): the `availability_rules` rows carrying
/// `event_type_id = ?`. The render path AND the booking-submit path use
/// these when non-empty, else fall back to the global [`weekly_rules`] —
/// one lookup shape so display and submit never diverge.
pub async fn weekly_rules_for_event<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    event_type_id: i64,
) -> Result<Vec<WeeklyRuleRow>> {
    sqlx::query_as::<_, WeeklyRuleRow>(
        "SELECT id, event_type_id, day_of_week, start_hhmm, end_hhmm \
         FROM availability_rules WHERE event_type_id = ? \
         ORDER BY day_of_week, start_hhmm",
    )
    .bind(event_type_id)
    .fetch_all(exec)
    .await
    .map_err(DbError::from)
}

pub async fn date_overrides_all<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
) -> Result<Vec<DateOverrideRow>> {
    sqlx::query_as::<_, DateOverrideRow>(
        "SELECT id, event_type_id, date, kind, start_hhmm, end_hhmm \
         FROM date_overrides WHERE event_type_id IS NULL ORDER BY date",
    )
    .fetch_all(exec)
    .await
    .map_err(DbError::from)
}

/// Global overrides plus the event's overrides, keyed by host-zone date.
/// D3 (issue #2 / phase 7.1, decided 2026-12-29): deterministic priority —
/// (1) `blocked` beats `custom` whatever the scope; (2) at equal kind the
/// event's exception beats the global one; (3) exact ties (same kind and
/// scope, legacy duplicates) go to the most recent row (highest id).
/// Unrelated events and other dates never affect this event. Display,
/// booking submission and the admin troubleshooter all use this same domain
/// read, so the priority rule applies identically everywhere.
pub async fn date_overrides_for_event<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    event_type_id: i64,
) -> Result<Vec<DateOverride>> {
    let rows = sqlx::query_as::<_, DateOverrideRow>(
        "SELECT id, event_type_id, date, kind, start_hhmm, end_hhmm \
         FROM date_overrides WHERE event_type_id IS NULL OR event_type_id = ? \
         ORDER BY date, event_type_id",
    )
    .bind(event_type_id)
    .fetch_all(exec)
    .await
    .map_err(DbError::from)?;

    let mut merged: BTreeMap<NaiveDate, (DateOverride, (u8, u8, i64))> = BTreeMap::new();
    for row in rows {
        let Some(override_) = row.to_override() else {
            continue;
        };
        let kind_rank: u8 = match override_.kind {
            OverrideKind::Blocked => 1,
            OverrideKind::Custom => 0,
        };
        let scope_rank: u8 = if row.event_type_id == Some(event_type_id) {
            1
        } else {
            0
        };
        let rank = (kind_rank, scope_rank, row.id);
        let replace = match merged.get(&override_.date) {
            Some((_, current)) => rank > *current,
            None => true,
        };
        if replace {
            merged.insert(override_.date, (override_, rank));
        }
    }
    Ok(merged
        .into_values()
        .map(|(override_, _)| override_)
        .collect())
}

/// D1 (issue #2 / phase 7.1): app metadata key-value store (bootstrap flag).
pub async fn meta_get(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM app_meta WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .map_err(DbError::from)?;
    Ok(row.map(|(value,)| value))
}

/// D1: insert-or-replace an app metadata value.
pub async fn meta_set(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

/// D1: true when availability data already exists (existing installation).
/// Used at boot to avoid re-seeding — and thus wiping — admin-owned data.
pub async fn availability_data_exists(pool: &SqlitePool) -> Result<bool> {
    let (rows,): (i64,) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM event_types) \
         + (SELECT COUNT(*) FROM availability_rules) \
         + (SELECT COUNT(*) FROM date_overrides)",
    )
    .fetch_one(pool)
    .await
    .map_err(DbError::from)?;
    Ok(rows > 0)
}

/// Active bookings whose derived UTC range overlaps `[from, to)` — the busy
/// input for the slot page (cross-event-type: one host, one calendar).
pub async fn active_bookings_between<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    from_utc: &str,
    to_utc: &str,
) -> Result<Vec<BookingRow>> {
    sqlx::query_as::<_, BookingRow>(
        "SELECT id, event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
         attendee_name, attendee_email, attendees_json, notes, video_url, status, \
         created_at, cancelled_at, calendar_href, calendar_etag \
         FROM bookings \
         WHERE status IN ('pending', 'confirmed') AND utc_start < ? AND utc_end > ?",
    )
    .bind(to_utc)
    .bind(from_utc)
    .fetch_all(exec)
    .await
    .map_err(DbError::from)
}

/// Cross-event-type overlap re-check (ARCHITECTURE Pattern 2): any active
/// booking whose local range overlaps `[local_start, local_end)`. Runs inside
/// the claim transaction, where SQLite's single-writer lock makes it race-free.
/// Delegates to [`overlap_exists_except`] with no exclusion (03-01's race
/// tests exercise exactly this path).
pub async fn overlap_exists<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    local_start: &str,
    local_end: &str,
) -> Result<bool> {
    overlap_exists_except(exec, local_start, local_end, None).await
}

/// Self-excluding overlap re-check for the reschedule move (04-02, TM-P4-04):
/// identical to [`overlap_exists`] plus `AND id != ?` when
/// `exclude_booking_id` is Some — a booking never blocks its OWN target slot,
/// but any other active booking still does.
pub async fn overlap_exists_except<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    local_start: &str,
    local_end: &str,
    exclude_booking_id: Option<i64>,
) -> Result<bool> {
    let row: Option<(i64,)> = match exclude_booking_id {
        Some(id) => sqlx::query_as(
            "SELECT 1 FROM bookings \
                 WHERE status IN ('pending', 'confirmed') AND local_start < ? AND local_end > ? \
                   AND id != ? \
                 LIMIT 1",
        )
        .bind(local_end)
        .bind(local_start)
        .bind(id)
        .fetch_optional(exec)
        .await
        .map_err(DbError::from)?,
        None => sqlx::query_as(
            "SELECT 1 FROM bookings \
                 WHERE status IN ('pending', 'confirmed') AND local_start < ? AND local_end > ? \
                 LIMIT 1",
        )
        .bind(local_end)
        .bind(local_start)
        .fetch_optional(exec)
        .await
        .map_err(DbError::from)?,
    };
    Ok(row.is_some())
}

/// In-place move (04-02, D-17): UPDATE the booking row — SAME booking_id,
/// new slot times + video URL. status/attendee/email/confirm_secret_hash
/// untouched; the partial unique index (ux_bookings_slot) remains the arbiter
/// of the move (a UNIQUE violation surfaces to the caller as-is). Returns
/// whether a row was updated — false means the booking was cancelled or
/// removed concurrently (the status guard held).
pub async fn move_booking_in_place<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    local_start: &str,
    local_end: &str,
    utc_start: &str,
    utc_end: &str,
    video_url: Option<&str>,
) -> Result<bool> {
    let result = sqlx::query(
        "UPDATE bookings SET local_start = ?, local_end = ?, utc_start = ?, utc_end = ?, \
         video_url = ? \
         WHERE id = ? AND status IN ('pending', 'confirmed')",
    )
    .bind(local_start)
    .bind(local_end)
    .bind(utc_start)
    .bind(utc_end)
    .bind(video_url)
    .bind(booking_id)
    .execute(exec)
    .await?;
    Ok(result.rows_affected() > 0)
}

// ---------------------------------------------------------------------------
// Idempotent seeders (config is the source of truth in Phase 1; warn-don't-
// abort at the call site in boot_open)
// ---------------------------------------------------------------------------

/// SELECT-then-INSERT/UPDATE per slug (MoriNet `ensure_admin` idiom): re-runs
/// are safe and keep row ids (and booking FKs) stable. Per-event custom
/// weekly hours (PD-19) are delete-then-inserted per event id in the same
/// pass, so re-runs never duplicate them.
pub async fn seed_event_types(pool: &SqlitePool, defs: &[EventTypeDef]) -> Result<()> {
    for et in defs {
        let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM event_types WHERE slug = ?")
            .bind(&et.slug)
            .fetch_optional(pool)
            .await?;
        let id = match existing {
            Some((id,)) => {
                sqlx::query(
                    "UPDATE event_types SET title = ?1, description = ?2, duration_min = ?3, \
                     slot_increment_min = ?4, buffer_before_min = ?5, buffer_after_min = ?6, \
                     min_notice_min = ?7, booking_window_days = ?8, video_mode = ?9, \
                     jitsi_host = ?10, video_url_template = ?11, active = 1 \
                     WHERE id = ?12",
                )
                .bind(&et.title)
                .bind(&et.description)
                .bind(et.duration_min as i64)
                .bind(et.slot_increment_min as i64)
                .bind(et.buffer_before_min as i64)
                .bind(et.buffer_after_min as i64)
                .bind(et.min_notice_min as i64)
                .bind(et.booking_window_days as i64)
                .bind(&et.video)
                .bind(et.jitsi_host.as_deref())
                .bind(et.video_url_template.as_deref())
                .bind(id)
                .execute(pool)
                .await?;
                id
            }
            None => sqlx::query(
                "INSERT INTO event_types (slug, title, description, duration_min, \
                     slot_increment_min, buffer_before_min, buffer_after_min, min_notice_min, \
                     booking_window_days, video_mode, jitsi_host, video_url_template) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&et.slug)
            .bind(&et.title)
            .bind(&et.description)
            .bind(et.duration_min as i64)
            .bind(et.slot_increment_min as i64)
            .bind(et.buffer_before_min as i64)
            .bind(et.buffer_after_min as i64)
            .bind(et.min_notice_min as i64)
            .bind(et.booking_window_days as i64)
            .bind(&et.video)
            .bind(et.jitsi_host.as_deref())
            .bind(et.video_url_template.as_deref())
            .execute(pool)
            .await?
            .last_insert_rowid(),
        };
        // PD-19: per-event custom weekly hours, delete-then-insert per event
        // id (idempotent on re-run; global rows carry NULL and are untouched).
        sqlx::query("DELETE FROM availability_rules WHERE event_type_id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        for w in &et.hours {
            // config validation rejects bad day names/times at resolve(), so
            // the defensive skips here only guard direct seeder callers.
            let Some(day_of_week) = crate::config::parse_day_name(&w.day) else {
                continue;
            };
            let (Some(start_min), Some(end_min)) = (parse_hhmm(&w.start), parse_hhmm(&w.end))
            else {
                continue;
            };
            if start_min >= end_min {
                continue;
            }
            sqlx::query(
                "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(id)
            .bind(day_of_week as i64)
            .bind(hhmm(start_min))
            .bind(hhmm(end_min))
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

/// Global weekly rules are fully derived from config: replace the global set
/// in one pass (idempotent by construction; per-event rules from Phase 2 are
/// untouched because they carry a non-NULL event_type_id).
pub async fn seed_availability(pool: &SqlitePool, weekly: &[WeeklyHours]) -> Result<()> {
    sqlx::query("DELETE FROM availability_rules WHERE event_type_id IS NULL")
        .execute(pool)
        .await?;
    for w in weekly {
        sqlx::query(
            "INSERT INTO availability_rules (event_type_id, day_of_week, start_hhmm, end_hhmm) \
             VALUES (NULL, ?, ?, ?)",
        )
        .bind(w.day_of_week as i64)
        .bind(hhmm(w.start_min))
        .bind(hhmm(w.end_min))
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn seed_date_overrides(pool: &SqlitePool, overrides: &[DateOverride]) -> Result<()> {
    sqlx::query("DELETE FROM date_overrides WHERE event_type_id IS NULL")
        .execute(pool)
        .await?;
    for o in overrides {
        let kind = match o.kind {
            OverrideKind::Blocked => "blocked",
            OverrideKind::Custom => "custom",
        };
        sqlx::query(
            "INSERT INTO date_overrides (event_type_id, date, kind, start_hhmm, end_hhmm) \
             VALUES (NULL, ?, ?, ?, ?)",
        )
        .bind(o.date.format("%Y-%m-%d").to_string())
        .bind(kind)
        .bind(o.start_min.map(hhmm))
        .bind(o.end_min.map(hhmm))
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Seed the [[caldav]] config connections into `calendar_connections` (D-11).
/// Idempotent upsert keyed on `(base_url, username)`: re-runs UPDATE the
/// existing row (keeping its id) instead of duplicating it. `password_bytes`
/// is an OPAQUE BLOB (SEC-04 / V2-07): the SecretString's bytes are
/// encrypted at rest via `crate::crypto::encrypt_stored` before every write —
/// never plaintext in the DB/WAL, never in a TEXT column. Without a
/// provisioned key the write fails closed (no fallback to plaintext).
/// Calendars rows are NOT seeded here: discovery (02-02) owns them.
pub async fn seed_caldav_connections(
    pool: &SqlitePool,
    connections: &[CaldavSection],
) -> Result<()> {
    for cal in connections {
        // SEC-04: encrypt before storage. Fail closed — no key provisioned
        // means the plaintext never reaches the DB/WAL.
        let password_blob = crate::crypto::encrypt_stored(cal.password.expose().as_bytes())
            .map_err(|e| {
                tracing::error!(
                    error = %e,
                    "caldav seed refused: credential encryption unavailable (fail closed)"
                );
                DbError::from(e)
            })?;
        let existing: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM calendar_connections WHERE base_url = ? AND username = ?",
        )
        .bind(&cal.url)
        .bind(&cal.username)
        .fetch_optional(pool)
        .await?;
        match existing {
            Some((id,)) => {
                sqlx::query(
                    "UPDATE calendar_connections SET password_bytes = ?1, allow_private = ?2 WHERE id = ?3",
                )
                .bind(&password_blob)
                .bind(cal.allow_private as i64)
                .bind(id)
                .execute(pool)
                .await?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO calendar_connections (base_url, username, password_bytes, enabled, allow_private) \
                     VALUES (?, ?, ?, 1, ?)",
                )
                .bind(&cal.url)
                .bind(&cal.username)
                .bind(&password_blob)
                .bind(cal.allow_private as i64)
                .execute(pool)
                .await?;
            }
        }
    }
    Ok(())
}

/// D-12 exclusion matching (consumed by 02-02 discovery): an entry excludes
/// a calendar when it equals the display_name (case-insensitive) or is a
/// case-insensitive substring of the calendar URL. Pure function — no DB
/// access — so 02-02 can unit-test the match rules directly.
pub fn excluded_by_list(cal_url: &str, display_name: &str, excludes: &[String]) -> bool {
    let url_lc = cal_url.to_lowercase();
    let name_lc = display_name.to_lowercase();
    excludes.iter().any(|ex| {
        let ex_lc = ex.to_lowercase();
        name_lc == ex_lc || url_lc.contains(&ex_lc)
    })
}

/// 02-03: resolve a configured CalDAV connection to its row id (the seeder
/// keys on `(base_url, username)`); `None` when the row is missing.
pub async fn connection_id_for(
    pool: &SqlitePool,
    base_url: &str,
    username: &str,
) -> Result<Option<i64>> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM calendar_connections WHERE base_url = ? AND username = ?")
            .bind(base_url)
            .bind(username)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(id,)| id))
}

/// 02-03: true when the connection already has calendars rows — the boot
/// discovery seeding is idempotent across restarts.
pub async fn has_calendars_for_connection(pool: &SqlitePool, connection_id: i64) -> Result<bool> {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM calendars WHERE connection_id = ?")
        .bind(connection_id)
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

/// 02-VERIFICATION Gap 1: count ENABLED connections that have ZERO
/// `calendars` rows — the state a failed (or empty) boot discovery leaves
/// behind. The provider treats this as fail-closed (Unreachable), never
/// Healthy/empty: a configured-but-unseeded connection means its busy time
/// is UNKNOWN, and unknown busy time must not render as free slots. A
/// genuinely calendar-less install (no enabled connections at all) and an
/// all-excluded connection (calendars rows exist with `check_busy = 0`)
/// both return 0 and keep the Phase 1 green state.
pub async fn count_enabled_connections_without_calendars(pool: &SqlitePool) -> Result<i64> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM calendar_connections cc \
         WHERE cc.enabled = 1 \
           AND NOT EXISTS (SELECT 1 FROM calendars c WHERE c.connection_id = cc.id)",
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// 02-03 (D-12): seed the calendars discovered for one connection.
/// Idempotent on `(connection_id, url)` — existing rows are updated in
/// place. `check_busy` defaults to 1 and drops to 0 when
/// [`excluded_by_list`] matches the URL (substring) or display name
/// (equality), case-insensitively.
pub async fn seed_calendars_for_connection(
    pool: &SqlitePool,
    connection_id: i64,
    discovered: &[(String, Option<String>)],
    excludes: &[String],
) -> Result<()> {
    for (url, display_name) in discovered {
        let name = display_name.as_deref().unwrap_or("");
        let check_busy: i64 = i64::from(!excluded_by_list(url, name, excludes));
        let existing: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM calendars WHERE connection_id = ? AND url = ?")
                .bind(connection_id)
                .bind(url)
                .fetch_optional(pool)
                .await?;
        match existing {
            Some((id,)) => {
                sqlx::query("UPDATE calendars SET display_name = ?, check_busy = ? WHERE id = ?")
                    .bind(name)
                    .bind(check_busy)
                    .bind(id)
                    .execute(pool)
                    .await?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO calendars (connection_id, url, display_name, check_busy) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(connection_id)
                .bind(url)
                .bind(name)
                .bind(check_busy)
                .execute(pool)
                .await?;
            }
        }
    }
    Ok(())
}

/// 02-03: stamp connection sync status. `last_sync_at`: `Some(ts)` writes
/// the timestamp, `None` leaves the column untouched (COALESCE).
/// `last_error`: `Some(name)` records the failure variant name, `None`
/// CLEARS the column (the success path) — the asymmetry is deliberate so
/// one static statement serves both call sites.
pub async fn set_connection_status(
    pool: &SqlitePool,
    id: i64,
    last_sync_at: Option<&str>,
    last_error: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE calendar_connections SET last_sync_at = COALESCE(?, last_sync_at), last_error = ? \
         WHERE id = ?",
    )
    .bind(last_sync_at)
    .bind(last_error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 02-03: one row per busy-check calendar of every ENABLED connection
/// (`check_busy = 1`), with the connection credentials needed to build the
/// per-request Basic-auth header (TM-P2-11: exposed exactly once, per
/// request — never logged, never cached).
#[derive(Debug, Clone, FromRow)]
pub struct BusyCalendarRow {
    pub connection_id: i64,
    pub base_url: String,
    pub username: String,
    pub password_bytes: Option<Vec<u8>>,
    pub allow_private: bool,
    pub calendar_id: i64,
    pub url: String,
    pub display_name: String,
}

pub async fn busy_calendars(pool: &SqlitePool) -> Result<Vec<BusyCalendarRow>> {
    sqlx::query_as::<_, BusyCalendarRow>(
        "SELECT cc.id AS connection_id, cc.base_url, cc.username, cc.password_bytes, cc.allow_private, \
                c.id AS calendar_id, c.url, c.display_name \
         FROM calendar_connections cc \
         JOIN calendars c ON c.connection_id = cc.id \
         WHERE cc.enabled = 1 AND c.check_busy = 1 \
         ORDER BY cc.id, c.id",
    )
    .fetch_all(pool)
    .await
    .map_err(DbError::from)
}

/// 02-04 (PD-14/PD-15): the persisted resilience state of one connection —
/// the migration-0005 columns 02-01 owns and this plan consumes (no new
/// migration). `backoff_until`: RFC 3339 UTC deadline, `None` = no backoff.
/// `free_busy_supported`: tri-state probe result (NULL = unprobed).
#[derive(Debug, Clone, FromRow)]
pub struct ConnectionResilience {
    pub backoff_until: Option<String>,
    pub consecutive_failures: i64,
    pub free_busy_supported: Option<bool>,
}

/// 02-04: read the persisted backoff/capability state (one static statement).
pub async fn connection_resilience(
    pool: &SqlitePool,
    id: i64,
) -> Result<Option<ConnectionResilience>> {
    sqlx::query_as::<_, ConnectionResilience>(
        "SELECT backoff_until, consecutive_failures, free_busy_supported \
         FROM calendar_connections WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(DbError::from)
}

/// 02-04 (PD-14): persist the backoff deadline (RFC 3339 UTC; `None` clears)
/// and the consecutive-failure counter — one static statement. A restart
/// neither re-ramps instantly nor resets the count.
pub async fn set_connection_backoff(
    pool: &SqlitePool,
    id: i64,
    backoff_until: Option<&str>,
    consecutive_failures: i64,
) -> Result<()> {
    sqlx::query(
        "UPDATE calendar_connections SET backoff_until = ?, consecutive_failures = ? \
         WHERE id = ?",
    )
    .bind(backoff_until)
    .bind(consecutive_failures)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 02-04 (PD-15): persist the free-busy capability flag (sticky tri-state:
/// `None` = unprobed, `Some(true)` = VFREEBUSY trusted, `Some(false)` =
/// fall back to calendar-query permanently for this connection).
pub async fn set_free_busy_supported(
    pool: &SqlitePool,
    id: i64,
    supported: Option<bool>,
) -> Result<()> {
    sqlx::query("UPDATE calendar_connections SET free_busy_supported = ? WHERE id = ?")
        .bind(supported)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Insert one booking inside the claim transaction; returns the full row.
/// `utc_*` are DERIVED columns — the caller computes them via tz::local_to_utc
/// (TIME-01: local + zone is the source of truth).
#[allow(clippy::too_many_arguments)]
pub async fn insert_booking<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    event_type_id: i64,
    local_start: &str,
    local_end: &str,
    zone_id: &str,
    utc_start: &str,
    utc_end: &str,
    attendee_name: &str,
    attendee_email: &str,
    attendees_json: &str,
    notes: &str,
    video_url: Option<&str>,
    confirm_secret_hash: &str,
) -> Result<BookingRow> {
    sqlx::query_as::<_, BookingRow>(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, \
         utc_end, attendee_name, attendee_email, attendees_json, notes, video_url, confirm_secret_hash) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         RETURNING id, event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
         attendee_name, attendee_email, attendees_json, notes, video_url, status, \
         created_at, cancelled_at, calendar_href, calendar_etag",
    )
    .bind(event_type_id)
    .bind(local_start)
    .bind(local_end)
    .bind(zone_id)
    .bind(utc_start)
    .bind(utc_end)
    .bind(attendee_name)
    .bind(attendee_email)
    .bind(attendees_json)
    .bind(notes)
    .bind(video_url)
    .bind(confirm_secret_hash)
    .fetch_one(exec)
    .await
    .map_err(DbError::from)
}

/// True when a sqlx error is a SQLite UNIQUE constraint violation
/// (SQLITE_CONSTRAINT_UNIQUE = 2067; some builds report the parent code 19
/// with a "UNIQUE constraint failed" message).
pub fn is_unique_violation(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::Database(db) => {
            let code_hit = db.code().is_some_and(|c| c == "2067" || c == "19");
            code_hit || db.message().contains("UNIQUE constraint failed")
        }
        _ => false,
    }
}

/// SHA-256 hex digest (SEC-01: confirmation secrets stored hashed, never plaintext).
pub fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// Token row (booking_tokens table, migration 0003).
#[derive(Debug, Clone, FromRow)]
pub struct TokenRow {
    pub id: i64,
    pub booking_id: i64,
    pub kind: String,
    pub token_hash: String,
    pub expires_at: String,
    pub used_at: Option<String>,
}

/// Look up a token by its sha256-hex hash.
pub async fn token_by_hash<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    token_hash: &str,
) -> Result<Option<TokenRow>> {
    sqlx::query_as::<_, TokenRow>(
        "SELECT id, booking_id, kind, token_hash, expires_at, used_at \
         FROM booking_tokens WHERE token_hash = ?",
    )
    .bind(token_hash)
    .fetch_optional(exec)
    .await
    .map_err(DbError::from)
}

/// Tombstone all unused tokens for a booking (PD-27: lazy re-issuance).
pub async fn tombstone_unused_for_booking<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<()> {
    sqlx::query("UPDATE booking_tokens SET used_at = datetime('now') WHERE booking_id = ? AND used_at IS NULL")
        .bind(booking_id)
        .execute(exec)
        .await?;
    Ok(())
}

/// Insert a fresh token row.
pub async fn insert_token<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    kind: &str,
    token_hash: &str,
    expires_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO booking_tokens (booking_id, kind, token_hash, expires_at) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(token_hash)
    .bind(expires_at)
    .execute(exec)
    .await?;
    Ok(())
}

/// Atomic token consumption: UPDATE ... WHERE used_at IS NULL.
/// Returns rows_affected (0 = already used, 1 = success).
pub async fn consume_token<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    token_id: i64,
    used_at: &str,
) -> Result<u64> {
    let result =
        sqlx::query("UPDATE booking_tokens SET used_at = ? WHERE id = ? AND used_at IS NULL")
            .bind(used_at)
            .bind(token_id)
            .execute(exec)
            .await?;
    Ok(result.rows_affected())
}

/// Cancel a booking: mark status='cancelled' + cancelled_at (BOOK-05).
pub async fn cancel_booking<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    cancelled_at: &str,
) -> Result<()> {
    sqlx::query("UPDATE bookings SET status = 'cancelled', cancelled_at = ? WHERE id = ? AND status IN ('pending', 'confirmed')")
        .bind(cancelled_at)
        .bind(booking_id)
        .execute(exec)
        .await?;
    Ok(())
}

// ── 05-01: write-back schema foundation (D-27 / D-28 / D-31) ──────────
// Verbatim discipline (TM-P5-04a): href and etag strings are stored and
// returned BYTE-FOR-BYTE — no whitespace trimming, no re-quoting, no
// quote/W- handling, no case folding at the storage layer.
// Comparison/normalization discipline lives in the writer (05-02), never here.

/// Store the CalDAV event pointer on a booking (05-02 create/update
/// path). Both values pass through untouched — the server's etag must
/// survive byte-identical for a later If-Match to work.
pub async fn set_calendar_pointer<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
    href: &str,
    etag: Option<&str>,
) -> Result<()> {
    sqlx::query("UPDATE bookings SET calendar_href = ?, calendar_etag = ? WHERE id = ?")
        .bind(href)
        .bind(etag)
        .bind(booking_id)
        .execute(exec)
        .await?;
    Ok(())
}

/// Clear the pointer on a booking (the cancel-retry path 05-05/05-06
/// relies on): both columns back to NULL, never a half-cleared pair.
pub async fn clear_calendar_pointer(pool: &SqlitePool, booking_id: i64) -> Result<()> {
    sqlx::query("UPDATE bookings SET calendar_href = NULL, calendar_etag = NULL WHERE id = ?")
        .bind(booking_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Read the pointer back. A NULL href means no resource is known; a NULL
/// etag preserves the href for an unconditional DELETE, while callers must
/// require a non-empty pair before conditional update/delete operations.
pub async fn calendar_pointer<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: i64,
) -> Result<Option<(String, Option<String>)>> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT calendar_href, calendar_etag FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_optional(exec)
            .await?;
    Ok(row.and_then(|(href, etag)| Some((href?, etag))))
}

/// Calendars opted into write-back (D-28): (id, url, display_name)
/// where `write_back = 1`. Empty until the 05-03 seeder flips rows.
pub async fn write_back_calendars(pool: &SqlitePool) -> Result<Vec<(i64, String, Option<String>)>> {
    let rows: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT c.id, c.url, c.display_name \
         FROM calendars c JOIN calendar_connections cc ON cc.id = c.connection_id \
         WHERE c.write_back = 1 AND cc.enabled = 1 ORDER BY c.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ── 05-03: write-back selection (D-28) ────────────────────────────────────

/// 05-03 (D-28): write-back target matching — mirrors [`excluded_by_list`]
/// semantics for a single needle: case-insensitive URL substring OR
/// display_name equality. An empty needle matches nothing. Pure function —
/// no DB access — so the match rules are unit-testable directly. The
/// selector only picks among calendars ALREADY discovered from [[caldav]]
/// connections; it never invents a request target (TM-P5-02s / SEC-02).
pub fn write_back_match(url: &str, display_name: Option<&str>, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let needle_lc = needle.to_lowercase();
    url.to_lowercase().contains(&needle_lc)
        || display_name.is_some_and(|name| name.to_lowercase() == needle_lc)
}

/// 05-03 (D-28): set or clear the write_back flag on one calendars row
/// (the boot selection's only write; executor-friendly like
/// [`set_calendar_pointer`]).
pub async fn set_write_back<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    calendar_id: i64,
    flag: bool,
) -> Result<()> {
    sqlx::query("UPDATE calendars SET write_back = ? WHERE id = ?")
        .bind(i64::from(flag))
        .bind(calendar_id)
        .execute(exec)
        .await?;
    Ok(())
}

/// 05-03 (D-28): how many calendars rows carry write_back = 1 — the
/// post-seed global guard 05-06 also reads (PD-39 seed-time discipline).
pub async fn write_back_count<'e, E: Executor<'e, Database = Sqlite>>(exec: E) -> Result<i64> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM calendars c \
         JOIN calendar_connections cc ON cc.id = c.connection_id \
         WHERE c.write_back = 1 AND cc.enabled = 1",
    )
    .fetch_one(exec)
    .await?;
    Ok(count)
}

/// 05-03 (D-28): clear write_back on EVERY calendars row — the global
/// 0/>1-match fail-safe (D-28: write-back stays disabled for the whole
/// boot, never a coin-flip pick). Returns the number of rows reset.
pub async fn reset_write_back_all<'e, E: Executor<'e, Database = Sqlite>>(exec: E) -> Result<u64> {
    let res = sqlx::query("UPDATE calendars SET write_back = 0")
        .execute(exec)
        .await?;
    Ok(res.rows_affected())
}

/// 05-03 (D-28): every calendars row (id, url, display_name) — the
/// selection input; mirrors [`write_back_calendars`] without the flag
/// filter. The boot selection runs over ALL rows so the exactly-one rule
/// is global across connections, not per-connection.
pub async fn all_calendars(pool: &SqlitePool) -> Result<Vec<(i64, String, Option<String>)>> {
    let rows: Vec<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, url, display_name FROM calendars ORDER BY id")
            .fetch_all(pool)
            .await?;
    Ok(rows)
}

// ── 05-07: reconciliation store helpers (D-32, detection-only) ───────────

/// Upsert one reconciliation issue keyed by the 0009 unique index
/// (COALESCE(booking_id, 0), kind, uid): a re-observed issue refreshes
/// created_at/detail instead of duplicating. Executor-generic so the
/// full-refresh pass runs inside one transaction.
pub async fn upsert_reconcile_issue<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
    booking_id: Option<i64>,
    kind: &str,
    uid: &str,
    detail: &str,
    created_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO calendar_reconcile_issues (booking_id, kind, uid, detail, created_at) \
         VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT (COALESCE(booking_id, 0), kind, uid) DO UPDATE SET \
         created_at = excluded.created_at, detail = excluded.detail",
    )
    .bind(booking_id)
    .bind(kind)
    .bind(uid)
    .bind(detail)
    .bind(created_at)
    .execute(exec)
    .await?;
    Ok(())
}

/// Full-refresh delete of the issues table (the resolve half of the
/// per-pass delete-all-then-upsert, D-32). Returns the deleted count.
pub async fn delete_reconcile_issues<'e, E: Executor<'e, Database = Sqlite>>(
    exec: E,
) -> Result<u64> {
    let res = sqlx::query("DELETE FROM calendar_reconcile_issues")
        .execute(exec)
        .await?;
    Ok(res.rows_affected())
}

/// Live-booking snapshot for the ghost check: (id, status, calendar_href,
/// has_pending_calendar_row) for every NON-CANCELLED booking. The pending
/// flag is an EXISTS over calendar_* outbox rows in ('pending', 'sending')
/// — a booking the saga is still working on is never a ghost (D-32 edge:
/// 'sending' rows are covered by the saga's recover_orphans).
pub async fn reconcile_bookings_snapshot(
    pool: &SqlitePool,
) -> Result<Vec<(i64, String, Option<String>, bool)>> {
    let rows: Vec<(i64, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT b.id, b.status, b.calendar_href, EXISTS( \
           SELECT 1 FROM email_outbox o WHERE o.booking_id = b.id \
           AND o.kind LIKE 'calendar_%' AND o.status IN ('pending', 'sending')) \
         FROM bookings b WHERE b.status != 'cancelled' ORDER BY b.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Branding (0012): singleton row — optional raster logo + banner position +
// optional public site name. The logo bytes are validated at the HTTP upload
// boundary (magic bytes, 512 KiB, PNG/JPEG/WebP only); the site name is
// trimmed and length-checked at the admin boundary. These accessors never
// inspect content.
// ---------------------------------------------------------------------------

/// Maximum accepted site name length, in characters (admin boundary;
/// the migration CHECK is the defense-in-depth backstop).
pub const MAX_SITE_NAME_CHARS: usize = 100;

/// The single branding row (migration 0012 guarantees id = 1 exists).
#[derive(Debug, Clone, FromRow)]
pub struct BrandingRow {
    pub logo_blob: Option<Vec<u8>>,
    pub logo_content_type: Option<String>,
    pub logo_position: String,
    pub site_name: Option<String>,
}

pub async fn branding(pool: &SqlitePool) -> Result<BrandingRow> {
    sqlx::query_as::<_, BrandingRow>(
        "SELECT logo_blob, logo_content_type, logo_position, site_name \
         FROM branding WHERE id = 1",
    )
    .fetch_one(pool)
    .await
    .map_err(DbError::from)
}

/// Replace the stored logo. `content_type` must be one of the sniffed
/// constants (image/png, image/jpeg, image/webp) — enforced by the
/// migration CHECK as defense in depth.
pub async fn set_branding_logo(pool: &SqlitePool, content_type: &str, bytes: &[u8]) -> Result<()> {
    sqlx::query(
        "UPDATE branding SET logo_blob = ?, logo_content_type = ?, \
         updated_at = datetime('now') WHERE id = 1",
    )
    .bind(bytes)
    .bind(content_type)
    .execute(pool)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

pub async fn clear_branding_logo(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        "UPDATE branding SET logo_blob = NULL, logo_content_type = NULL, \
         updated_at = datetime('now') WHERE id = 1",
    )
    .execute(pool)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

/// Persist the banner position. Callers validate against left/right before
/// this; the migration CHECK is the defense-in-depth backstop.
pub async fn set_branding_position(pool: &SqlitePool, position: &str) -> Result<()> {
    sqlx::query("UPDATE branding SET logo_position = ?, updated_at = datetime('now') WHERE id = 1")
        .bind(position)
        .execute(pool)
        .await
        .map_err(DbError::from)?;
    Ok(())
}

/// Persist the optional public site name. Callers trim and length-check
/// before this (`None` clears); the migration CHECK (1..=100 chars, no
/// leading/trailing spaces) is the defense-in-depth backstop.
pub async fn set_branding_site_name(pool: &SqlitePool, site_name: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE branding SET site_name = ?, updated_at = datetime('now') WHERE id = 1")
        .bind(site_name)
        .execute(pool)
        .await
        .map_err(DbError::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unique_violation_detection_matches_index_error() {
        let store = crate::db::Store::connect_memory().await.unwrap();
        seed_event_types(
            store.pool(),
            &[EventTypeDef {
                slug: "t".into(),
                title: "T".into(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
        let first = insert_booking(
            store.pool(),
            1,
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "UTC",
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "A",
            "a@x.com",
            "[]",
            "",
            None,
            "dummy_hash_1",
        )
        .await
        .unwrap();
        assert_eq!(first.status, "confirmed");
        let dup = insert_booking(
            store.pool(),
            1,
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "UTC",
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "B",
            "b@x.com",
            "[]",
            "",
            None,
            "dummy_hash_2",
        )
        .await
        .expect_err("partial unique index must reject the duplicate active slot");
        let sqlx_err = match &dup {
            DbError::Sqlx(e) => e,
            other => panic!("expected sqlx error, got {other}"),
        };
        assert!(
            is_unique_violation(sqlx_err),
            "expected UNIQUE violation, got: {dup}"
        );
    }

    /// 04-02: self-excluding overlap re-check — the reschedule move's own row
    /// must not block its target slot, but any OTHER booking still does.
    #[tokio::test]
    async fn overlap_exists_except_excludes_self() {
        let store = crate::db::Store::connect_memory().await.unwrap();
        seed_event_types(
            store.pool(),
            &[EventTypeDef {
                slug: "t".into(),
                title: "T".into(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
        let b1 = insert_booking(
            store.pool(),
            1,
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "UTC",
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "A",
            "a@x.com",
            "[]",
            "",
            None,
            "dummy_hash_1",
        )
        .await
        .unwrap();
        // Overlapping window: the plain check sees the row...
        assert!(
            overlap_exists(store.pool(), "2026-12-07T09:15:00", "2026-12-07T09:45:00")
                .await
                .unwrap()
        );
        // ...the self-excluding check does not (the move's own row).
        assert!(
            !overlap_exists_except(
                store.pool(),
                "2026-12-07T09:15:00",
                "2026-12-07T09:45:00",
                Some(b1.id)
            )
            .await
            .unwrap()
        );
        // Another booking's row still blocks the move.
        let b2 = insert_booking(
            store.pool(),
            1,
            "2026-12-07T11:00:00",
            "2026-12-07T11:30:00",
            "UTC",
            "2026-12-07T11:00:00",
            "2026-12-07T11:30:00",
            "B",
            "b@x.com",
            "[]",
            "",
            None,
            "dummy_hash_2",
        )
        .await
        .unwrap();
        assert!(
            overlap_exists_except(
                store.pool(),
                "2026-12-07T11:15:00",
                "2026-12-07T11:45:00",
                Some(b1.id)
            )
            .await
            .unwrap()
        );
        // None behaves exactly like the plain check (03-01 race tests' path).
        assert!(
            overlap_exists_except(
                store.pool(),
                "2026-12-07T09:15:00",
                "2026-12-07T09:45:00",
                None
            )
            .await
            .unwrap()
        );
        let _ = b2;
    }

    /// 04-02: in-place move — same booking_id, new slot times + video URL;
    /// a cancelled booking is never moved (arbiter holds).
    #[tokio::test]
    async fn move_booking_in_place_updates_slot_and_respects_status() {
        let store = crate::db::Store::connect_memory().await.unwrap();
        seed_event_types(
            store.pool(),
            &[EventTypeDef {
                slug: "t".into(),
                title: "T".into(),
                ..Default::default()
            }],
        )
        .await
        .unwrap();
        let b1 = insert_booking(
            store.pool(),
            1,
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "UTC",
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            "A",
            "a@x.com",
            "[]",
            "",
            None,
            "dummy_hash_1",
        )
        .await
        .unwrap();
        let moved = move_booking_in_place(
            store.pool(),
            b1.id,
            "2026-12-07T10:00:00",
            "2026-12-07T10:30:00",
            "2026-12-07T08:00:00",
            "2026-12-07T08:30:00",
            Some("https://kmeet.example.org/bookie-t-abc12345"),
        )
        .await
        .unwrap();
        assert!(moved);
        let row: (String, String, Option<String>, String) = sqlx::query_as(
            "SELECT local_start, utc_start, video_url, status FROM bookings WHERE id = ?",
        )
        .bind(b1.id)
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(row.0, "2026-12-07T10:00:00");
        assert_eq!(row.1, "2026-12-07T08:00:00");
        assert_eq!(
            row.2.as_deref(),
            Some("https://kmeet.example.org/bookie-t-abc12345")
        );
        assert_eq!(row.3, "confirmed");
        // Cancelled bookings are never moved.
        cancel_booking(store.pool(), b1.id, "2026-12-07T08:05:00")
            .await
            .unwrap();
        let moved_again = move_booking_in_place(
            store.pool(),
            b1.id,
            "2026-12-07T11:00:00",
            "2026-12-07T11:30:00",
            "2026-12-07T09:00:00",
            "2026-12-07T09:30:00",
            None,
        )
        .await
        .unwrap();
        assert!(!moved_again);
    }
}
