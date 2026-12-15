//! Pure slot generation (ARCHITECTURE Pattern 1, day-per-call variant locked
//! in 01-SKELETON.md): weekly hours in the HOST zone → candidate starts on
//! the slot grid → drop DST-gap slots (tz.rs / D-07) → drop slots the event
//! type's rules exclude (min-notice floor, booking window — PD-18) → drop
//! slots overlapping buffer-expanded busy intervals (PD-17; taken bookings
//! are passed as busy). No I/O, no async, clock injected.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use chrono_tz::Tz;

use crate::calendar::Interval;

use super::rules::{DateOverride, OverrideKind, WeeklyRule};
use super::tz::local_to_utc;

/// The event-type fields the engine needs (decoupled from row/config shapes).
/// The four rule fields default to 0 = Phase 1 behavior (no buffer expansion,
/// past-only exclusion, unlimited booking window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotSpec {
    pub duration_min: u32,
    pub slot_increment_min: u32,
    /// PD-17: minutes every busy interval grows BEFORE its start / AFTER its
    /// end for the overlap test — per event type, applied to calendar busy
    /// AND taken bookings (one host, one diary).
    pub buffer_before_min: u32,
    pub buffer_after_min: u32,
    /// PD-18: a candidate is bookable only when `utc_start >= now + notice`
    /// (0 = Phase 1 past-exclusion only).
    pub min_notice_min: u32,
    /// PD-18: bookable days are restricted to `today..today+N` in the HOST
    /// zone (0 = unlimited — Phase 1's 14-day strip).
    pub booking_window_days: u32,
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

/// Why a day has zero bookable slots for RULE reasons (PD-20). Closed enum:
/// the render path maps each variant to fixed UI copy (TM-P2-19) — no
/// free-text from config or provider ever reaches a banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleReason {
    /// A `Blocked` date override closes the day.
    BlockedDay,
    /// No window exists for the day (no matching weekly rules, or a `Custom`
    /// override without a valid range), or nothing on it fits the event's
    /// duration.
    OutsideHours,
    /// Candidates existed but every one starts before `now + min_notice`
    /// (PD-18; with notice 0 this is Phase 1 past-exclusion).
    MinNotice,
    /// The day is beyond `today + booking_window_days` in the HOST zone
    /// (PD-18).
    BookingWindow,
}

/// One day's engine verdict (PD-20) — the render path never guesses:
/// `Slots` carries the open slots; `FullyBooked` means candidates existed
/// but busy overlap dropped them ALL; `RulesExcluded` means rules dropped
/// them all, with the first applicable [`RuleReason`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DayOutcome {
    Slots(Vec<OpenSlot>),
    FullyBooked { candidates: usize },
    RulesExcluded { reason: RuleReason },
}

/// PD-17: expand EVERY busy interval by the event type's buffers —
/// `[b.start − buffer_before, b.end + buffer_after]` — before the overlap
/// test. Pure: builds a new Vec, the caller's slice is never mutated;
/// zero-valued buffers make it the identity (Phase 1 behavior).
fn expand_busy(busy: &[Interval], buffer_before_min: u32, buffer_after_min: u32) -> Vec<Interval> {
    busy.iter()
        .map(|b| {
            Interval::new(
                b.start - Duration::minutes(buffer_before_min as i64),
                b.end + Duration::minutes(buffer_after_min as i64),
            )
        })
        .collect()
}

/// All grid candidate slots for `day`: the window grid, D-07 DST-gap
/// exclusion (local start AND end must exist), sorted + deduped by UTC
/// start. No time/busy filtering — that is [`compute_slots`] /
/// [`day_outcome`]'s job.
fn candidate_slots(
    event_type: &SlotSpec,
    windows: &[(u32, u32)],
    day: NaiveDate,
    zone: &Tz,
) -> Vec<OpenSlot> {
    let duration = Duration::minutes(event_type.duration_min as i64);
    let mut out: Vec<OpenSlot> = Vec::new();

    for (start_min, end_min) in windows {
        let mut cursor = *start_min;
        // A slot must END inside the window: last start = end - duration.
        while cursor.saturating_add(event_type.duration_min) <= *end_min {
            let (h, m) = (cursor / 60, cursor % 60);
            let Some(time) = NaiveTime::from_hms_opt(h, m, 0) else {
                break;
            };
            let local_start = day.and_time(time);
            let local_end = local_start + duration;

            // D-07: a local start (or end) inside a DST gap is excluded,
            // never shifted.
            if let (Some(utc_start), Some(utc_end)) = (
                local_to_utc(local_start, zone),
                local_to_utc(local_end, zone),
            ) {
                out.push(OpenSlot {
                    local_start,
                    local_end,
                    utc_start,
                    utc_end,
                });
            }
            cursor = cursor.saturating_add(event_type.slot_increment_min);
        }
    }
    out.sort_by_key(|s| s.utc_start);
    out.dedup_by_key(|s| s.utc_start);
    out
}

/// One day's engine verdict (PD-20). Derivation — first applicable reason
/// wins: BlockedDay → OutsideHours → BookingWindow → MinNotice →
/// FullyBooked → Slots. (MinNotice and BookingWindow cannot co-occur in
/// practice: notice drops candidates that are too SOON, the window drops
/// days that are too FAR.)
pub fn day_outcome(
    event_type: &SlotSpec,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    busy: &[Interval],
    day: NaiveDate,
    zone: &Tz,
    now: chrono::DateTime<Utc>,
) -> DayOutcome {
    // 1. A Blocked override closes the day outright.
    if overrides
        .iter()
        .any(|o| o.date == day && o.kind == OverrideKind::Blocked)
    {
        return DayOutcome::RulesExcluded {
            reason: RuleReason::BlockedDay,
        };
    }
    // 2. No window for the day: no matching weekly rules, or a Custom
    //    override without a valid range.
    let windows = windows_for_day(day, rules, overrides);
    if windows.is_empty() {
        return DayOutcome::RulesExcluded {
            reason: RuleReason::OutsideHours,
        };
    }
    // 3. PD-18 booking window: days beyond `today + N` (HOST zone) are not
    //    bookable at all.
    if event_type.booking_window_days > 0 {
        let host_today = now.with_timezone(zone).date_naive();
        if day > host_today + Duration::days(event_type.booking_window_days as i64) {
            return DayOutcome::RulesExcluded {
                reason: RuleReason::BookingWindow,
            };
        }
    }
    // 4. Candidates on the grid (DST-gap excluded, D-07).
    let candidates = candidate_slots(event_type, &windows, day, zone);
    if candidates.is_empty() {
        // Windows exist but nothing fits the event's duration (too short a
        // window, or every candidate falls in a DST gap): no bookable hours.
        return DayOutcome::RulesExcluded {
            reason: RuleReason::OutsideHours,
        };
    }
    // 5. PD-18 min-notice: `utc_start >= now + notice` (0 = Phase 1
    //    past-exclusion only).
    let notice_floor = now + Duration::minutes(event_type.min_notice_min as i64);
    let visible: Vec<OpenSlot> = candidates
        .into_iter()
        .filter(|c| c.utc_start >= notice_floor)
        .collect();
    if visible.is_empty() {
        return DayOutcome::RulesExcluded {
            reason: RuleReason::MinNotice,
        };
    }
    // 6. PD-17 busy overlap: buffers expand EVERY busy interval first —
    //    calendar busy AND taken bookings, one host, one diary.
    let expanded = expand_busy(
        busy,
        event_type.buffer_before_min,
        event_type.buffer_after_min,
    );
    let visible_count = visible.len();
    let open: Vec<OpenSlot> = visible
        .into_iter()
        .filter(|c| {
            let candidate = Interval::new(c.utc_start, c.utc_end);
            !expanded.iter().any(|b| b.overlaps(&candidate))
        })
        .collect();
    if open.is_empty() {
        return DayOutcome::FullyBooked {
            candidates: visible_count,
        };
    }
    DayOutcome::Slots(open)
}

/// Generate the open slots for one host-zone day (see module docs).
/// `busy` are UTC intervals (calendar busy AND already-taken slots).
/// Enforces the event type's rule fields (PD-17/PD-18): buffer-expanded
/// busy overlap, the min-notice floor, the booking window. Zero-valued
/// rule fields = Phase 1 behavior. Thin projection of [`day_outcome`]:
/// the non-`Slots` variants simply have no open slots.
pub fn compute_slots(
    event_type: &SlotSpec,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    busy: &[Interval],
    day: NaiveDate,
    zone: &Tz,
    now: chrono::DateTime<Utc>,
) -> Vec<OpenSlot> {
    match day_outcome(event_type, rules, overrides, busy, day, zone, now) {
        DayOutcome::Slots(slots) => slots,
        DayOutcome::FullyBooked { .. } | DayOutcome::RulesExcluded { .. } => Vec::new(),
    }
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
            // Rule fields 0 = Phase 1 behavior.
            buffer_before_min: 0,
            buffer_after_min: 0,
            min_notice_min: 0,
            booking_window_days: 0,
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
