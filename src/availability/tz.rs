//! D-07 wall-clock → UTC conversion policy (PITFALLS 1 + 2).
//!
//! Policy (locked by D-07, test suite `tests/time_model.rs`):
//! - A local time inside a spring-forward GAP has no instant → `None`
//!   (the slot is EXCLUDED from generation, never silently shifted).
//! - A fall-back AMBIGUOUS local time keeps the FIRST (earlier-offset)
//!   occurrence, deterministically.
//! - Normal times convert 1:1, verified by round-trip.
//!
//! Locked by: dst_gap_eu_excluded, dst_ambiguous_eu_keeps_first,
//! dst_gap_us_excluded, dst_ambiguous_us_keeps_first,
//! kolkata_halfhour_roundtrip, non_dst_zones_full_days,
//! day_boundaries_use_host_zone.

use chrono::{LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use chrono_tz::Tz;

/// Convert a host-zone wall-clock time to a UTC instant, applying the D-07
/// policy. `None` only for gap (nonexistent) local times.
pub fn local_to_utc(local: NaiveDateTime, zone: &Tz) -> Option<chrono::DateTime<chrono::Utc>> {
    match zone.from_local_datetime(&local) {
        // Gap: the local time does not exist. Belt-and-braces round-trip
        // check guards against tz-library quirks (PITFALLS 2 detection rule).
        LocalResult::None => None,
        // Ambiguous (fall-back): earliest() = the first occurrence, i.e.
        // the earlier-offset (pre-transition) instant — the D-07 pick.
        LocalResult::Ambiguous(earliest, _latest) => Some(earliest.with_timezone(&chrono::Utc)),
        LocalResult::Single(dt) if dt.naive_local() == local => {
            Some(dt.with_timezone(&chrono::Utc))
        }
        LocalResult::Single(_) => None, // round-trip mismatch → treat as gap
    }
}

/// Inverse of [`local_to_utc`] (UTC instant → host wall-clock). Lossless.
pub fn utc_to_local(utc: chrono::DateTime<chrono::Utc>, zone: &Tz) -> NaiveDateTime {
    utc.with_timezone(zone).naive_local()
}

/// Resolve the visitor's timezone from a `?tz=` query or `bookie_tz` cookie
/// value, validating against chrono-tz (PITFALLS 1 boundary rule: unknown
/// zones are rejected at the boundary, never passed through). Absent or
/// invalid input falls back to the host zone — the page must always render.
pub fn visitor_zone_or_default(raw: Option<&str>, host_zone: Tz) -> Tz {
    raw.and_then(|s| s.parse::<Tz>().ok()).unwrap_or(host_zone)
}

/// The half-open UTC instants `[start, end)` bounding a calendar `day`
/// **in the given zone** — never server-local, never UTC midnight
/// (PITFALLS 3: a UTC-day window silently shifts the day by the offset).
///
/// Edge cases: if local midnight is ambiguous (fall-back at 00:00 in some
/// zones) the FIRST occurrence wins, matching [`local_to_utc`]'s D-07 pick;
/// if local midnight falls in a spring-forward gap (rare zones, e.g. some
/// zones shift at 00:00) we fall back to the naive-UTC reading of the
/// boundary — an approximation bounded by the gap width, used only as a
/// query window that callers widen/filter, never as a stored instant.
pub fn day_boundaries_in_zone(
    day: NaiveDate,
    zone: &Tz,
) -> (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) {
    let midnight = |d: NaiveDate| d.and_time(NaiveTime::MIN);
    let start_of = |d: NaiveDate| {
        zone.from_local_datetime(&midnight(d))
            .earliest()
            .or_else(|| zone.from_local_datetime(&midnight(d)).latest())
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .unwrap_or_else(|| {
                chrono::DateTime::from_naive_utc_and_offset(midnight(d), chrono::Utc)
            })
    };
    let next = day
        .succ_opt()
        .unwrap_or_else(|| day + chrono::Duration::days(1));
    (start_of(day), start_of(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::str::FromStr;

    fn naive(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap()
    }

    /// Smoke test 1 — spring-forward gap is EXCLUDED (D-07).
    /// Europe/Paris springs forward 2026-03-29 02:00 → 03:00: 02:30 never
    /// happened on the wall clock.
    #[test]
    fn gap_local_time_is_excluded() {
        let paris = Tz::from_str("Europe/Paris").unwrap();
        assert_eq!(local_to_utc(naive("2026-03-29T02:30:00"), &paris), None);
        // just before/after the gap still convert
        assert!(local_to_utc(naive("2026-03-29T01:30:00"), &paris).is_some());
        assert!(local_to_utc(naive("2026-03-29T03:30:00"), &paris).is_some());
    }

    /// Smoke test 2 — fall-back ambiguity keeps the FIRST (earlier-offset)
    /// occurrence (D-07). Europe/Paris falls back 2026-10-25 03:00→02:00:
    /// local 02:30 happens twice; the first is CEST (+02:00) = 00:30 UTC.
    #[test]
    fn ambiguous_local_time_picks_first_occurrence() {
        let paris = Tz::from_str("Europe/Paris").unwrap();
        let got = local_to_utc(naive("2026-10-25T02:30:00"), &paris)
            .expect("ambiguous must resolve, not exclude");
        let expected = Utc.with_ymd_and_hms(2026, 10, 25, 0, 30, 0).unwrap();
        assert_eq!(got, expected, "must pick the earlier-offset occurrence");
    }

    #[test]
    fn normal_time_round_trips() {
        let paris = Tz::from_str("Europe/Paris").unwrap();
        let local = naive("2026-12-07T09:00:00");
        let utc = local_to_utc(local, &paris).unwrap();
        assert_eq!(utc, Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 0).unwrap());
        assert_eq!(utc_to_local(utc, &paris), local);
    }
}
