//! D-07 DST policy lock suite (plan 01-02, TIME-02).
//!
//! Policy under test (quoted from D-07 / tz.rs):
//! - A slot whose local start falls in a spring-forward gap is EXCLUDED.
//! - Fall-back ambiguous times keep the FIRST (earlier-offset) occurrence.
//!
//! Covers EU transitions (2026-03-29 / 2026-10-25), US transitions
//! (2026-03-08 / 2026-11-01), the half-hour-offset zone Asia/Kolkata, and
//! non-DST sanity zones (PITFALLS 2 test matrix).

use std::str::FromStr;

use bookie::availability::engine::{DayPart, SlotSpec, compute_slots, group_by_day_part};
use bookie::availability::rules::{DateOverride, OverrideKind, WeeklyRule};
use bookie::availability::tz::{
    day_boundaries_in_zone, local_to_utc, utc_to_local, visitor_zone_or_default,
};
use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

fn naive(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap()
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

fn tz(name: &str) -> Tz {
    Tz::from_str(name).unwrap()
}

/// Full-day rule (00:00–24:00) for the given weekday (0 = Monday).
fn full_day(dow: u32) -> WeeklyRule {
    WeeklyRule {
        day_of_week: dow,
        start_min: 0,
        end_min: 24 * 60,
    }
}

fn spec(duration: u32, increment: u32) -> SlotSpec {
    SlotSpec {
        duration_min: duration,
        slot_increment_min: increment,
        // Rule fields 0 = Phase 1 behavior (02-05 Task 1).
        buffer_before_min: 0,
        buffer_after_min: 0,
        min_notice_min: 0,
        booking_window_days: 0,
    }
}

fn starts(slots: &[bookie::availability::OpenSlot]) -> Vec<String> {
    slots
        .iter()
        .map(|s| s.local_start.format("%H:%M").to_string())
        .collect()
}

/// Far-past clock so nothing is filtered as "in the past".
fn epoch() -> chrono::DateTime<Utc> {
    utc(2026, 1, 1, 0, 0)
}

// ---------------------------------------------------------------------------
// EU transitions (Europe/Paris)
// ---------------------------------------------------------------------------

/// 2026-03-29: Europe/Paris springs forward 02:00 → 03:00. Local starts
/// 02:00 and 02:30 do not exist and must be EXCLUDED (never shifted);
/// 03:00 must be present. (01:30 is also excluded by the 01-01 END-in-gap
/// rule: its wall-clock end 02:00 does not exist.)
#[test]
fn dst_gap_eu_excluded() {
    let paris = tz("Europe/Paris");
    let day = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap(); // Sunday
    let slots = compute_slots(
        &spec(30, 30),
        &[full_day(6)],
        &[],
        &[],
        day,
        &paris,
        epoch(),
    );
    let s = starts(&slots);
    assert!(
        !s.contains(&"02:00".to_string()),
        "gap start 02:00 leaked: {s:?}"
    );
    assert!(
        !s.contains(&"02:30".to_string()),
        "gap start 02:30 leaked: {s:?}"
    );
    assert!(
        s.contains(&"03:00".to_string()),
        "post-gap 03:00 missing: {s:?}"
    );
    assert!(
        s.contains(&"01:00".to_string()),
        "pre-gap 01:00 missing: {s:?}"
    );
    // tz.rs-level proof: the gap instants convert to None (round-trip rule).
    assert_eq!(local_to_utc(naive("2026-03-29T02:00:00"), &paris), None);
    assert_eq!(local_to_utc(naive("2026-03-29T02:30:00"), &paris), None);
}

/// 2026-10-25: Europe/Paris falls back 03:00 → 02:00. Local 02:30 happens
/// twice; D-07 keeps the FIRST (earlier-offset, CEST +02:00) occurrence and
/// the slot appears exactly once.
#[test]
fn dst_ambiguous_eu_keeps_first() {
    let paris = tz("Europe/Paris");
    let day = NaiveDate::from_ymd_opt(2026, 10, 25).unwrap(); // Sunday
    let slots = compute_slots(
        &spec(30, 30),
        &[full_day(6)],
        &[],
        &[],
        day,
        &paris,
        epoch(),
    );
    let s = starts(&slots);
    let hits = s.iter().filter(|t| t.as_str() == "02:30").count();
    assert_eq!(hits, 1, "ambiguous 02:30 must appear exactly once: {s:?}");
    let slot = slots
        .iter()
        .find(|sl| sl.local_start.format("%H:%M").to_string() == "02:30")
        .unwrap();
    // First occurrence = CEST (+02:00) → 00:30 UTC.
    assert_eq!(slot.utc_start, utc(2026, 10, 25, 0, 30));
    // tz.rs-level proof of the same pick.
    assert_eq!(
        local_to_utc(naive("2026-10-25T02:30:00"), &paris),
        Some(utc(2026, 10, 25, 0, 30))
    );
}

// ---------------------------------------------------------------------------
// US transitions (America/New_York)
// ---------------------------------------------------------------------------

/// 2026-03-08: America/New_York springs forward 02:00 → 03:00. Same policy
/// as the EU case: 02:00 and 02:30 excluded, 03:00 present.
#[test]
fn dst_gap_us_excluded() {
    let ny = tz("America/New_York");
    let day = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap(); // Sunday
    let slots = compute_slots(&spec(30, 30), &[full_day(6)], &[], &[], day, &ny, epoch());
    let s = starts(&slots);
    assert!(
        !s.contains(&"02:00".to_string()),
        "gap start 02:00 leaked: {s:?}"
    );
    assert!(
        !s.contains(&"02:30".to_string()),
        "gap start 02:30 leaked: {s:?}"
    );
    assert!(
        s.contains(&"03:00".to_string()),
        "post-gap 03:00 missing: {s:?}"
    );
    assert_eq!(local_to_utc(naive("2026-03-08T02:15:00"), &ny), None);
}

/// 2026-11-01: America/New_York falls back 02:00 → 01:00. Local 01:30 is
/// ambiguous; D-07 keeps the FIRST (EDT, UTC-4) occurrence → 05:30 UTC,
/// appearing exactly once.
#[test]
fn dst_ambiguous_us_keeps_first() {
    let ny = tz("America/New_York");
    let day = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(); // Sunday
    let slots = compute_slots(&spec(30, 30), &[full_day(6)], &[], &[], day, &ny, epoch());
    let s = starts(&slots);
    let hits = s.iter().filter(|t| t.as_str() == "01:30").count();
    assert_eq!(hits, 1, "ambiguous 01:30 must appear exactly once: {s:?}");
    let slot = slots
        .iter()
        .find(|sl| sl.local_start.format("%H:%M").to_string() == "01:30")
        .unwrap();
    // First occurrence = EDT (UTC-4) → 05:30 UTC.
    assert_eq!(slot.utc_start, utc(2026, 11, 1, 5, 30));
    assert_eq!(
        local_to_utc(naive("2026-11-01T01:30:00"), &ny),
        Some(utc(2026, 11, 1, 5, 30))
    );
}

// ---------------------------------------------------------------------------
// Half-hour-offset + non-DST zones
// ---------------------------------------------------------------------------

/// Asia/Kolkata (+05:30, no DST): the half-hour offset survives the
/// local → UTC → local round-trip, and the engine generates a full day.
#[test]
fn kolkata_halfhour_roundtrip() {
    let kolkata = tz("Asia/Kolkata");
    let local = naive("2026-12-07T09:00:00");
    let u = local_to_utc(local, &kolkata).expect("normal time converts");
    assert_eq!(u, utc(2026, 12, 7, 3, 30), "+05:30 offset");
    assert_eq!(utc_to_local(u, &kolkata), local, "round-trip is lossless");

    let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // Monday
    let slots = compute_slots(
        &spec(30, 30),
        &[full_day(0)],
        &[],
        &[],
        day,
        &kolkata,
        epoch(),
    );
    assert_eq!(slots.len(), 48, "full 24h day of 30-min slots");
    assert_eq!(slots[18].utc_start, utc(2026, 12, 7, 3, 30)); // 09:00 IST
}

/// Non-DST sanity: Asia/Tokyo and America/Phoenix produce full slot days on
/// the EU DST-transition dates (no phantom gap, no missing hour).
#[test]
fn non_dst_zones_full_days() {
    for zone_name in ["Asia/Tokyo", "America/Phoenix"] {
        let zone = tz(zone_name);
        // 2026-03-29 (Sun) and 2026-10-25 (Sun): EU transition days.
        for (day, dow) in [
            (NaiveDate::from_ymd_opt(2026, 3, 29).unwrap(), 6u32),
            (NaiveDate::from_ymd_opt(2026, 10, 25).unwrap(), 6u32),
        ] {
            let slots = compute_slots(
                &spec(60, 60),
                &[full_day(dow)],
                &[],
                &[],
                day,
                &zone,
                epoch(),
            );
            assert_eq!(
                slots.len(),
                24,
                "{zone_name} {day} must be a full 24-slot day"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Visitor-zone day boundaries + tz validation (PITFALLS 3, PITFALLS 1)
// ---------------------------------------------------------------------------

/// Day boundaries are computed in the HOST zone, never UTC/server-local:
/// for a UTC+2 host on a UTC server, the UTC instants bounding the local day
/// fall on a DIFFERENT UTC calendar date than the local day (PITFALLS 3).
#[test]
fn day_boundaries_use_host_zone() {
    let paris = tz("Europe/Paris");
    let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // CET, UTC+1
    let (from, to) = day_boundaries_in_zone(day, &paris);
    assert_eq!(
        from,
        utc(2026, 12, 6, 23, 0),
        "Paris midnight = 23:00Z prev day"
    );
    assert_eq!(to, utc(2026, 12, 7, 23, 0), "next Paris midnight");
    assert_ne!(
        from.date_naive(),
        day,
        "UTC date of the start boundary must differ from the local day"
    );

    // Summer (UTC+2) and the half-hour zone both honored.
    let summer = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
    let (sf, st) = day_boundaries_in_zone(summer, &paris);
    assert_eq!((sf, st), (utc(2026, 6, 30, 22, 0), utc(2026, 7, 1, 22, 0)));
    let kolkata = tz("Asia/Kolkata");
    let (kf, kt) = day_boundaries_in_zone(day, &kolkata);
    assert_eq!(
        (kf, kt),
        (utc(2026, 12, 6, 18, 30), utc(2026, 12, 7, 18, 30))
    );
}

/// `visitor_zone_or_default` validates against chrono-tz and falls back to
/// the host zone for unknown/absent input (PITFALLS 1 boundary rule —
/// unknown zones are rejected at the boundary, never passed through).
#[test]
fn visitor_zone_validation_falls_back_to_host() {
    let host = tz("Europe/Paris");
    assert_eq!(
        visitor_zone_or_default(Some("Asia/Kolkata"), host),
        tz("Asia/Kolkata")
    );
    assert_eq!(
        visitor_zone_or_default(Some("Mars/Olympus_Mons"), host),
        host
    );
    assert_eq!(visitor_zone_or_default(Some(""), host), host);
    assert_eq!(visitor_zone_or_default(None, host), host);
}

// ---------------------------------------------------------------------------
// Engine completeness: overrides + day-part grouping
// ---------------------------------------------------------------------------

/// `blocked` override closes the day; `custom` replaces that day's hours.
#[test]
fn date_overrides_blocked_and_custom() {
    let paris = tz("Europe/Paris");
    let rules = vec![WeeklyRule {
        day_of_week: 0,
        start_min: 9 * 60,
        end_min: 17 * 60,
    }];
    let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // Monday

    let blocked = vec![DateOverride {
        date: day,
        kind: OverrideKind::Blocked,
        start_min: None,
        end_min: None,
    }];
    let slots = compute_slots(&spec(30, 30), &rules, &blocked, &[], day, &paris, epoch());
    assert!(slots.is_empty(), "blocked override must close the day");

    let custom = vec![DateOverride {
        date: day,
        kind: OverrideKind::Custom,
        start_min: Some(13 * 60),
        end_min: Some(14 * 60),
    }];
    let slots = compute_slots(&spec(30, 30), &rules, &custom, &[], day, &paris, epoch());
    assert_eq!(
        starts(&slots),
        vec!["13:00".to_string(), "13:30".to_string()]
    );
}

/// Day-part buckets: morning < 12:00, afternoon 12:00–17:00, evening > 17:00
/// (host-local wall clock), empty groups omitted, order preserved.
#[test]
fn day_part_grouping_boundaries() {
    let paris = tz("Europe/Paris");
    let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // Monday
    let rules = vec![WeeklyRule {
        day_of_week: 0,
        start_min: 9 * 60,
        end_min: 19 * 60,
    }];
    let slots = compute_slots(&spec(60, 60), &rules, &[], &[], day, &paris, epoch());
    let groups = group_by_day_part(&slots);
    let names: Vec<&str> = groups.iter().map(|(p, _)| p.label()).collect();
    assert_eq!(names, vec!["Morning", "Afternoon", "Evening"]);
    let at = |part: DayPart| -> Vec<String> {
        groups
            .iter()
            .find(|(p, _)| *p == part)
            .map(|(_, ss)| starts(ss))
            .unwrap_or_default()
    };
    assert_eq!(at(DayPart::Morning), vec!["09:00", "10:00", "11:00"]);
    // 12:00 and 17:00 land in Afternoon (12:00–17:00 inclusive); 18:00 Evening.
    assert_eq!(
        at(DayPart::Afternoon),
        vec!["12:00", "13:00", "14:00", "15:00", "16:00", "17:00"]
    );
    assert_eq!(at(DayPart::Evening), vec!["18:00"]);
}
