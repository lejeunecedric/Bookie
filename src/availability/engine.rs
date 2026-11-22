//! Pure slot generation (ARCHITECTURE Pattern 1, day-per-call variant locked
//! in 01-SKELETON.md): weekly hours in the HOST zone → candidate starts on
//! the slot grid → drop DST-gap slots (tz.rs / D-07) → drop past slots →
//! drop slots overlapping busy intervals (taken bookings are passed as busy).
//! No I/O, no async, clock injected.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use chrono_tz::Tz;

use crate::calendar::Interval;

use super::rules::{DateOverride, OverrideKind, WeeklyRule};
use super::tz::local_to_utc;

/// The event-type fields the engine needs (decoupled from row/config shapes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSpec {
    pub duration_min: u32,
    pub slot_increment_min: u32,
}

/// One bookable opening, host wall-clock + derived UTC instants (TIME-01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSlot {
    pub local_start: NaiveDateTime,
    pub local_end: NaiveDateTime,
    pub utc_start: chrono::DateTime<Utc>,
    pub utc_end: chrono::DateTime<Utc>,
}

/// Open minute-windows for `day`: the date override when present ('custom'
/// replaces, 'blocked' closes the day), else the matching weekly rules.
fn windows_for_day(
    day: NaiveDate,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
) -> Vec<(u32, u32)> {
    if let Some(o) = overrides.iter().find(|o| o.date == day) {
        return match o.kind {
            OverrideKind::Blocked => Vec::new(),
            OverrideKind::Custom => match (o.start_min, o.end_min) {
                (Some(s), Some(e)) if s < e => vec![(s, e)],
                _ => Vec::new(),
            },
        };
    }
    let dow = day.weekday().num_days_from_monday();
    rules
        .iter()
        .filter(|r| r.day_of_week == dow)
        .map(|r| (r.start_min, r.end_min))
        .collect()
}

/// Generate the open slots for one host-zone day (see module docs).
/// `busy` are UTC intervals (calendar busy AND already-taken slots).
/// min-notice / booking-window rules are Phase 2 (inert per D-01); the only
/// time filter here is "not in the past" (`utc_start >= now`).
pub fn compute_slots(
    event_type: &SlotSpec,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    busy: &[Interval],
    day: NaiveDate,
    zone: &Tz,
    now: chrono::DateTime<Utc>,
) -> Vec<OpenSlot> {
    let duration = Duration::minutes(event_type.duration_min as i64);
    let mut out: Vec<OpenSlot> = Vec::new();

    for (start_min, end_min) in windows_for_day(day, rules, overrides) {
        let mut cursor = start_min;
        // A slot must END inside the window: last start = end - duration.
        while cursor.saturating_add(event_type.duration_min) <= end_min {
            let (h, m) = (cursor / 60, cursor % 60);
            let Some(time) = NaiveTime::from_hms_opt(h, m, 0) else {
                break;
            };
            let local_start = day.and_time(time);
            let local_end = local_start + duration;

            // D-07: a local start inside a DST gap is excluded, never shifted.
            if let (Some(utc_start), Some(utc_end)) = (
                local_to_utc(local_start, zone),
                local_to_utc(local_end, zone),
            ) {
                let candidate = Interval::new(utc_start, utc_end);
                if utc_start >= now && !busy.iter().any(|b| b.overlaps(&candidate)) {
                    out.push(OpenSlot {
                        local_start,
                        local_end,
                        utc_start,
                        utc_end,
                    });
                }
            }
            cursor += event_type.slot_increment_min;
        }
    }
    out.sort_by_key(|s| s.utc_start);
    out.dedup_by_key(|s| s.utc_start);
    out
}

/// Time-of-day bucket for the slot grid (UI-SPEC group headings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayPart {
    Morning,
    Afternoon,
    Evening,
}

impl DayPart {
    /// UI-SPEC Copy table group heading.
    pub fn label(self) -> &'static str {
        match self {
            DayPart::Morning => "Morning",
            DayPart::Afternoon => "Afternoon",
            DayPart::Evening => "Evening",
        }
    }

    /// Bucket a HOST-local wall-clock start: morning < 12:00,
    /// afternoon 12:00–17:00 (inclusive), evening > 17:00.
    fn of(local: &NaiveDateTime) -> Self {
        let min = local.time().num_seconds_from_midnight() / 60;
        if min < 12 * 60 {
            DayPart::Morning
        } else if min <= 17 * 60 {
            DayPart::Afternoon
        } else {
            DayPart::Evening
        }
    }
}

/// Group already-sorted slots into Morning/Afternoon/Evening buckets
/// (host-local wall clock, per the plan; display conversion to the visitor
/// zone happens at the template boundary). Empty buckets are omitted;
/// input order within a bucket is preserved.
pub fn group_by_day_part(slots: &[OpenSlot]) -> Vec<(DayPart, Vec<OpenSlot>)> {
    const ORDER: [DayPart; 3] = [DayPart::Morning, DayPart::Afternoon, DayPart::Evening];
    ORDER
        .iter()
        .map(|part| {
            (
                *part,
                slots
                    .iter()
                    .filter(|s| DayPart::of(&s.local_start) == *part)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, ss)| !ss.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::str::FromStr;

    fn spec(duration: u32, increment: u32) -> SlotSpec {
        SlotSpec {
            duration_min: duration,
            slot_increment_min: increment,
        }
    }

    fn hours(day_of_week: u32, start: u32, end: u32) -> WeeklyRule {
        WeeklyRule {
            day_of_week,
            start_min: start,
            end_min: end,
        }
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    const PARIS: &str = "Europe/Paris";

    /// Mon..Fri 09:00-17:00, 30-min slots on a 15-min grid → 09:00..16:30
    /// inclusive = 31 slots; last slot ends exactly at 17:00.
    #[test]
    fn weekday_grid_bounds() {
        let paris = Tz::from_str(PARIS).unwrap();
        let rules = vec![hours(0, 9 * 60, 17 * 60)]; // Monday
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // a Monday
        let slots = compute_slots(
            &spec(30, 15),
            &rules,
            &[],
            &[],
            day,
            &paris,
            utc(2026, 12, 7, 8, 0), // 09:00 Paris
        );
        assert_eq!(slots.len(), 31);
        assert_eq!(slots[0].local_start.to_string(), "2026-12-07 09:00:00");
        assert_eq!(
            slots.last().unwrap().local_start.to_string(),
            "2026-12-07 16:30:00"
        );
        assert_eq!(slots[0].utc_start, utc(2026, 12, 7, 8, 0));
    }

    /// Busy (taken) intervals remove exactly the overlapping slots; a slot
    /// touching the busy edge stays (half-open intervals).
    #[test]
    fn busy_intervals_drop_overlapping_slots() {
        let paris = Tz::from_str(PARIS).unwrap();
        let rules = vec![hours(0, 9 * 60, 10 * 60)];
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let busy = vec![Interval::new(
            utc(2026, 12, 7, 8, 15),
            utc(2026, 12, 7, 8, 45),
        )];
        let slots = compute_slots(
            &spec(30, 15),
            &rules,
            &[],
            &busy,
            day,
            &paris,
            utc(2026, 12, 7, 8, 0),
        );
        // 09:00 overlaps busy; 09:30 (09:30-10:00 local = 08:30-09:00 UTC) overlaps too.
        let starts: Vec<String> = slots
            .iter()
            .map(|s| s.local_start.format("%H:%M").to_string())
            .collect();
        assert_eq!(
            starts,
            Vec::<String>::new(),
            "both slots overlap the busy block"
        );
    }

    /// A slot whose local start falls in the spring-forward gap is excluded
    /// (D-07 through the engine, not just tz.rs). A slot whose local END is
    /// in the gap is excluded too: its wall-clock end time does not exist and
    /// D-07 forbids silently shifting it.
    #[test]
    fn gap_slots_are_excluded() {
        let paris = Tz::from_str(PARIS).unwrap();
        // 2026-03-29 is a Sunday; Paris springs forward 02:00→03:00.
        let rules = vec![hours(6, 60, 4 * 60)];
        let day = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap();
        let slots = compute_slots(
            &spec(30, 30),
            &rules,
            &[],
            &[],
            day,
            &paris,
            utc(2026, 1, 1, 0, 0),
        );
        let starts: Vec<String> = slots
            .iter()
            .map(|s| s.local_start.format("%H:%M").to_string())
            .collect();
        assert!(
            !starts.contains(&"02:00".to_string()),
            "gap slot 02:00 must be excluded: {starts:?}"
        );
        assert!(
            !starts.contains(&"02:30".to_string()),
            "gap slot 02:30 must be excluded: {starts:?}"
        );
        assert!(
            !starts.contains(&"01:30".to_string()),
            "slot whose wall-clock END (02:00) is in the gap is also excluded: {starts:?}"
        );
        assert!(
            starts.contains(&"01:00".to_string()),
            "pre-gap slots must survive: {starts:?}"
        );
        assert!(starts.contains(&"03:00".to_string()));
    }
}
