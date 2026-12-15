//! TTL busy cache (ARCHITECTURE Pattern 3; research §4.2; PD-10).
//!
//! `busy_cache` rows are keyed by the 0005 unique index
//! `(calendar_id, range_start, range_end)`; upserts go through
//! `ON CONFLICT DO UPDATE` (TM-P2-03). The TTL is a code constant, NOT a
//! config key (PD-10 — `busy_cache_ttl_secs` is deferred to Phase 6/02-06).
//! All SQL is static literals + `.bind()` only (TM-P1-03).

use chrono::{DateTime, NaiveDateTime, Utc};
use sqlx::SqlitePool;

use crate::calendar::Interval;
use crate::db::Result;

/// PD-10: the busy cache TTL is a 300 s code constant in this plan.
pub const BUSY_CACHE_TTL_SECS: u64 = 300;

/// Wire format for cached interval pairs and the matching range keys.
const INTERVAL_FMT: &str = "%Y-%m-%dT%H:%M:%SZ";
/// Storage format of `busy_cache.fetched_at` (SQLite `datetime('now')`).
const SQLITE_FMT: &str = "%Y-%m-%d %H:%M:%S";

/// Format a UTC instant for cache keys / `intervals_json` (PD-10 wire format).
#[must_use]
pub fn format_instant(dt: DateTime<Utc>) -> String {
    dt.format(INTERVAL_FMT).to_string()
}

fn ttl_cutoff(ttl_secs: u64) -> NaiveDateTime {
    let secs = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
    Utc::now().naive_utc() - chrono::Duration::seconds(secs)
}

fn serialize(intervals: &[Interval]) -> String {
    let pairs: Vec<[String; 2]> = intervals
        .iter()
        .map(|i| [format_instant(i.start), format_instant(i.end)])
        .collect();
    // `Vec<[String; 2]>` always serializes — the infallible path.
    serde_json::to_string(&pairs).expect("interval pairs serialize to JSON")
}

/// Upsert the merged intervals for one (calendar, range) — idempotent via
/// the 0005 unique index; the latest write wins.
pub async fn upsert_busy(
    pool: &SqlitePool,
    calendar_id: i64,
    range_start: &str,
    range_end: &str,
    intervals: &[Interval],
) -> Result<()> {
    let json = serialize(intervals);
    sqlx::query(
        "INSERT INTO busy_cache (calendar_id, range_start, range_end, fetched_at, intervals_json) \
         VALUES (?1, ?2, ?3, datetime('now'), ?4) \
         ON CONFLICT(calendar_id, range_start, range_end) \
         DO UPDATE SET fetched_at = datetime('now'), intervals_json = ?4",
    )
    .bind(calendar_id)
    .bind(range_start)
    .bind(range_end)
    .bind(&json)
    .execute(pool)
    .await?;
    Ok(())
}

/// Read-through with TTL: `Ok(None)` on miss, expiry, or a malformed row
/// (TM-P2-12: a poisoned `intervals_json` is a cache MISS — never an error,
/// never trusted intervals).
pub async fn cached_busy(
    pool: &SqlitePool,
    calendar_id: i64,
    range_start: &str,
    range_end: &str,
    ttl_secs: u64,
) -> Result<Option<Vec<Interval>>> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT fetched_at, intervals_json FROM busy_cache \
         WHERE calendar_id = ?1 AND range_start = ?2 AND range_end = ?3",
    )
    .bind(calendar_id)
    .bind(range_start)
    .bind(range_end)
    .fetch_optional(pool)
    .await?;
    let Some((fetched_at, json)) = row else {
        return Ok(None);
    };
    let Ok(fetched) = NaiveDateTime::parse_from_str(&fetched_at, SQLITE_FMT) else {
        return Ok(None);
    };
    if fetched < ttl_cutoff(ttl_secs) {
        return Ok(None);
    }
    // `Vec<Vec<String>>` (not `[String; N]` — serde does not deserialize
    // fixed-size arrays); each pair must hold exactly two instants.
    let Ok(pairs) = serde_json::from_str::<Vec<Vec<String>>>(&json) else {
        return Ok(None);
    };
    let mut intervals = Vec::with_capacity(pairs.len());
    for pair in pairs {
        if pair.len() != 2 {
            return Ok(None);
        }
        // RFC 3339 (the wire format ends in Z or an offset) — not a
        // `parse_from_str` with a literal 'Z' (chrono rejects it).
        let Ok(s) = DateTime::parse_from_rfc3339(&pair[0]) else {
            return Ok(None);
        };
        let Ok(e) = DateTime::parse_from_rfc3339(&pair[1]) else {
            return Ok(None);
        };
        intervals.push(Interval::new(s.with_timezone(&Utc), e.with_timezone(&Utc)));
    }
    Ok(Some(intervals))
}

/// True when at least one calendar of the connection has a fresh (within
/// TTL) cache row — the fail-closed decision input (PD-9: fresh cache is
/// the only path that serves intervals while a provider is down).
pub async fn has_any_fresh_cache(
    pool: &SqlitePool,
    connection_id: i64,
    ttl_secs: u64,
) -> Result<bool> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT bc.fetched_at FROM busy_cache bc \
         JOIN calendars c ON bc.calendar_id = c.id \
         WHERE c.connection_id = ?1",
    )
    .bind(connection_id)
    .fetch_all(pool)
    .await?;
    let cutoff = ttl_cutoff(ttl_secs);
    Ok(rows.iter().any(|(fetched_at,)| {
        NaiveDateTime::parse_from_str(fetched_at, SQLITE_FMT)
            .map(|f| f >= cutoff)
            .unwrap_or(false)
    }))
}
