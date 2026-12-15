//! 02-05 Task 1 acceptance (AVAIL-02, AVAIL-04): the pure engine enforces
//! the per-event rule fields — buffers expand busy intervals (PD-17),
//! min-notice and the booking window filter candidates (PD-18), per-event
//! custom weekly hours take precedence over the global set (PD-19) — and
//! `day_outcome` derives the PD-20 reason codes the render path consumes.
//!
//! Engine tests are pure (no I/O, fixed clock). The precedence test drives
//! the real seeder through the in-memory store.

use bookie::availability::engine::{
    DayOutcome, OpenSlot, RuleReason, SlotSpec, compute_slots, day_outcome,
};
use bookie::availability::rules::{DateOverride, OverrideKind, WeeklyRule};
use bookie::calendar::Interval;
use bookie::config::{EventTypeDef, WeeklyHours, WeeklyHoursRaw};
use bookie::db::{Store, models};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use std::str::FromStr;

fn tz() -> Tz {
    Tz::from_str("Europe/Paris").unwrap()
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

fn day(y: i32, mo: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, mo, d).unwrap()
}

/// Zero-valued rule fields = Phase 1 behavior.
fn spec(duration: u32, increment: u32) -> SlotSpec {
    SlotSpec {
        duration_min: duration,
        slot_increment_min: increment,
        buffer_before_min: 0,
        buffer_after_min: 0,
        min_notice_min: 0,
        booking_window_days: 0,
    }
}

fn spec_full(
    duration: u32,
    increment: u32,
    buffer_before: u32,
    buffer_after: u32,
    min_notice: u32,
    booking_window: u32,
) -> SlotSpec {
    SlotSpec {
        duration_min: duration,
        slot_increment_min: increment,
        buffer_before_min: buffer_before,
        buffer_after_min: buffer_after,
        min_notice_min: min_notice,
        booking_window_days: booking_window,
    }
}

fn hours(day_of_week: u32, start: u32, end: u32) -> WeeklyRule {
    WeeklyRule {
        day_of_week,
        start_min: start,
        end_min: end,
    }
}

/// Mon..Fri 09:00-17:00 (the standard test shape: 31 slots on a 15-min grid).
fn mon_fri() -> Vec<WeeklyRule> {
    (0..5).map(|d| hours(d, 9 * 60, 17 * 60)).collect()
}

fn start_strings(slots: &[OpenSlot]) -> Vec<String> {
    slots
        .iter()
        .map(|s| s.local_start.format("%H:%M").to_string())
        .collect()
}

fn slots_of(outcome: DayOutcome) -> Vec<OpenSlot> {
    match outcome {
        DayOutcome::Slots(v) => v,
        other => panic!("expected Slots, got {other:?}"),
    }
}

// ── PD-17: buffers expand EVERY busy interval before the overlap test ─────

#[test]
fn buffer_before_after_expand_busy_rejects_adjacent_slots() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)]; // Monday
    let monday = day(2026, 12, 7);
    let now = utc(2026, 12, 7, 8, 0); // 09:00 Paris
    // Busy 10:00-11:00 Paris = 09:00-10:00 UTC.
    let busy = vec![Interval::new(
        utc(2026, 12, 7, 9, 0),
        utc(2026, 12, 7, 10, 0),
    )];

    // 30/30 buffers expand the busy block to 08:30-10:30 UTC.
    let s = spec_full(30, 15, 30, 30, 0, 0);
    let starts = start_strings(&compute_slots(&s, &rules, &[], &busy, monday, &paris, now));
    // Slots ADJACENT to the busy block are rejected by the expansion:
    // 09:15 (08:15-08:45Z) and 09:30 (08:30-09:00Z) overlap the expanded
    // block; 11:15 (10:15-10:45Z) overlaps its expanded tail.
    assert!(
        !starts.contains(&"09:15".to_string()),
        "09:15 must be rejected by the 30-min before-buffer: {starts:?}"
    );
    assert!(
        !starts.contains(&"09:30".to_string()),
        "09:30 must be rejected by the 30-min before-buffer: {starts:?}"
    );
    assert!(
        !starts.contains(&"11:15".to_string()),
        "11:15 must be rejected by the 30-min after-buffer: {starts:?}"
    );
    // Half-open contract: 09:00 (08:00-08:30Z) TOUCHES the expanded start
    // and stays; 11:30 (10:30-11:00Z) touches the expanded end and stays.
    assert!(
        starts.contains(&"09:00".to_string()),
        "a slot ending exactly at the expanded buffer start stays: {starts:?}"
    );
    assert!(
        starts.contains(&"11:30".to_string()),
        "a slot starting exactly at the expanded buffer end stays: {starts:?}"
    );
}

#[test]
fn buffer_zero_is_phase1_behavior() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)];
    let monday = day(2026, 12, 7);
    let now = utc(2026, 12, 7, 8, 0);
    let busy = vec![Interval::new(
        utc(2026, 12, 7, 9, 0),
        utc(2026, 12, 7, 10, 0),
    )];

    // Zero buffers = identity expansion: only direct overlap (09:45-10:45
    // Paris starts) is rejected — exactly the Phase 1 slot set.
    let starts = start_strings(&compute_slots(
        &spec(30, 15),
        &rules,
        &[],
        &busy,
        monday,
        &paris,
        now,
    ));
    assert!(starts.contains(&"09:15".to_string()));
    assert!(starts.contains(&"09:30".to_string()));
    assert!(!starts.contains(&"09:45".to_string()));
    assert!(starts.contains(&"11:00".to_string()));
    assert_eq!(
        starts.len(),
        26,
        "31 grid slots minus the 5 direct-overlap slots"
    );
}

// ── PD-18: min-notice and booking window ──────────────────────────────────

#[test]
fn min_notice_pushes_first_bookable_slot() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)];
    let monday = day(2026, 12, 7);
    let now = utc(2026, 12, 7, 8, 0); // 09:00 Paris

    // 60-min notice: the floor is 09:00Z = 10:00 Paris.
    let s = spec_full(30, 15, 0, 0, 60, 0);
    let starts = start_strings(&compute_slots(&s, &rules, &[], &[], monday, &paris, now));
    // Boundary INCLUSIVE: a slot starting exactly at now + notice stays.
    assert_eq!(starts.first().map(String::as_str), Some("10:00"));
    // One grid step before the floor is out.
    assert!(!starts.contains(&"09:45".to_string()));
    assert_eq!(starts.len(), 27, "10:00..16:30 on a 15-min grid");
}

#[test]
fn min_notice_zero_unchanged() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)];
    let monday = day(2026, 12, 7);
    let now = utc(2026, 12, 7, 8, 0);

    // notice = 0: the floor is `now` itself — Phase 1 past-exclusion only.
    let s = spec_full(30, 15, 0, 0, 0, 0);
    let starts = start_strings(&compute_slots(&s, &rules, &[], &[], monday, &paris, now));
    assert_eq!(starts.first().map(String::as_str), Some("09:00"));
    assert_eq!(starts.len(), 31);
}

#[test]
fn booking_window_days_zero_unlimited() {
    let paris = tz();
    let now = utc(2026, 12, 7, 8, 0); // host today = Mon 2026-12-07
    // 30 days out = Wed 2027-01-06, well beyond any 14-day strip.
    let far = day(2027, 1, 6);
    let rules = vec![hours(2, 9 * 60, 17 * 60)]; // Wednesday

    // window = 0 → unlimited: the far day still generates its full grid.
    let s = spec_full(30, 15, 0, 0, 0, 0);
    let slots = slots_of(day_outcome(&s, &rules, &[], &[], far, &paris, now));
    assert_eq!(slots.len(), 31);
}

#[test]
fn booking_window_days_three_blocks_day_four() {
    let paris = tz();
    let now = utc(2026, 12, 7, 8, 0); // host today = Mon 2026-12-07
    let rules = mon_fri();
    let s = spec_full(30, 15, 0, 0, 0, 3);

    // today + 3 = Thu 2026-12-10 → still bookable (boundary inclusive).
    let d3 = slots_of(day_outcome(
        &s,
        &rules,
        &[],
        &[],
        day(2026, 12, 10),
        &paris,
        now,
    ));
    assert_eq!(d3.len(), 31);
    // today + 4 = Fri 2026-12-11 → zero candidates, reason BookingWindow.
    assert_eq!(
        day_outcome(&s, &rules, &[], &[], day(2026, 12, 11), &paris, now),
        DayOutcome::RulesExcluded {
            reason: RuleReason::BookingWindow
        }
    );
    assert!(compute_slots(&s, &rules, &[], &[], day(2026, 12, 11), &paris, now).is_empty());
}

// ── PD-19: per-event hours precedence (seeder + engine) ───────────────────

#[tokio::test]
async fn per_event_hours_precedence() {
    let store = Store::connect_memory().await.unwrap();
    let pool = store.pool();

    let plain = EventTypeDef {
        slug: "plain".into(),
        title: "Plain Meeting".into(),
        ..Default::default()
    };
    let custom = EventTypeDef {
        slug: "custom".into(),
        title: "Custom Hours Meeting".into(),
        hours: vec![WeeklyHoursRaw {
            day: "monday".into(),
            start: "10:00".into(),
            end: "12:00".into(),
        }],
        ..Default::default()
    };

    models::seed_event_types(pool, &[plain.clone(), custom.clone()])
        .await
        .unwrap();
    models::seed_availability(
        pool,
        &(0..5)
            .map(|d| WeeklyHours {
                day_of_week: d,
                start_min: 9 * 60,
                end_min: 17 * 60,
            })
            .collect::<Vec<_>>(),
    )
    .await
    .unwrap();

    let plain_row = models::event_type_by_slug(pool, "plain")
        .await
        .unwrap()
        .unwrap();
    let custom_row = models::event_type_by_slug(pool, "custom")
        .await
        .unwrap()
        .unwrap();

    // Event-scoped rows exist ONLY for the event that declared them.
    let scoped = models::weekly_rules_for_event(pool, custom_row.id)
        .await
        .unwrap();
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].event_type_id, Some(custom_row.id));
    assert_eq!(scoped[0].day_of_week, 0);
    assert_eq!(scoped[0].start_hhmm, "10:00");
    assert_eq!(scoped[0].end_hhmm, "12:00");
    assert!(
        models::weekly_rules_for_event(pool, plain_row.id)
            .await
            .unwrap()
            .is_empty()
    );
    // The global set is untouched by per-event seeding.
    assert_eq!(models::weekly_rules(pool).await.unwrap().len(), 5);

    // Idempotent on re-run: no duplicate scoped rows.
    models::seed_event_types(pool, &[plain.clone(), custom.clone()])
        .await
        .unwrap();
    assert_eq!(
        models::weekly_rules_for_event(pool, custom_row.id)
            .await
            .unwrap()
            .len(),
        1
    );

    // Engine: scoped hours REPLACE the global hours for that event — the
    // render/submit paths use the scoped rows when non-empty (PD-19).
    let paris = tz();
    let monday = day(2026, 12, 7);
    let now = utc(2026, 12, 7, 8, 0);
    let s = spec(30, 15);
    let scoped_rules: Vec<_> = scoped.iter().filter_map(|r| r.to_hours()).collect();
    let global_rules: Vec<_> = models::weekly_rules(pool)
        .await
        .unwrap()
        .iter()
        .filter_map(|r| r.to_hours())
        .collect();

    let starts = start_strings(&slots_of(day_outcome(
        &s,
        &scoped_rules,
        &[],
        &[],
        monday,
        &paris,
        now,
    )));
    assert_eq!(starts.len(), 7, "10:00..11:30 on a 15-min grid");
    assert_eq!(starts.first().map(String::as_str), Some("10:00"));
    assert_eq!(starts.last().map(String::as_str), Some("11:30"));

    let global_starts = start_strings(&slots_of(day_outcome(
        &s,
        &global_rules,
        &[],
        &[],
        monday,
        &paris,
        now,
    )));
    assert_eq!(
        global_starts.len(),
        31,
        "the global set still yields the full day"
    );
}

// ── PD-20: DayOutcome reason codes ────────────────────────────────────────

#[test]
fn blocked_override_day_outcome_is_rules_excluded_blocked() {
    let paris = tz();
    let rules = mon_fri();
    let overrides = vec![DateOverride {
        date: day(2026, 12, 9),
        kind: OverrideKind::Blocked,
        start_min: None,
        end_min: None,
    }];
    let now = utc(2026, 12, 7, 8, 0);

    assert_eq!(
        day_outcome(
            &spec(30, 15),
            &rules,
            &overrides,
            &[],
            day(2026, 12, 9),
            &paris,
            now
        ),
        DayOutcome::RulesExcluded {
            reason: RuleReason::BlockedDay
        }
    );
    // The block is day-scoped: the adjacent day is unaffected.
    assert_eq!(
        slots_of(day_outcome(
            &spec(30, 15),
            &rules,
            &overrides,
            &[],
            day(2026, 12, 10),
            &paris,
            now
        ))
        .len(),
        31
    );
}

#[test]
fn custom_override_replaces_day_hours() {
    let paris = tz();
    let rules = mon_fri();
    // Mon 2026-12-07 replaced by a 10:00-12:00 special-hours window.
    let overrides = vec![DateOverride {
        date: day(2026, 12, 7),
        kind: OverrideKind::Custom,
        start_min: Some(10 * 60),
        end_min: Some(12 * 60),
    }];
    let now = utc(2026, 12, 7, 8, 0);

    let starts = start_strings(&slots_of(day_outcome(
        &spec(30, 15),
        &rules,
        &overrides,
        &[],
        day(2026, 12, 7),
        &paris,
        now,
    )));
    assert_eq!(starts.len(), 7, "10:00..11:30 replaces the 09:00-17:00 day");
    assert_eq!(starts.first().map(String::as_str), Some("10:00"));
    assert_eq!(starts.last().map(String::as_str), Some("11:30"));

    // The following Monday keeps the weekly hours (override is day-scoped).
    assert_eq!(
        slots_of(day_outcome(
            &spec(30, 15),
            &rules,
            &overrides,
            &[],
            day(2026, 12, 14),
            &paris,
            now
        ))
        .len(),
        31
    );
}

#[test]
fn day_outcome_fully_booked_when_candidates_all_overlap_busy() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)];
    // Busy covers the whole Paris Monday (2026-12-06 23:00Z .. 2026-12-07
    // 23:00Z = CET day boundaries).
    let busy = vec![Interval::new(
        utc(2026, 12, 6, 23, 0),
        utc(2026, 12, 7, 23, 0),
    )];
    let now = utc(2026, 12, 7, 8, 0);

    assert_eq!(
        day_outcome(
            &spec(30, 15),
            &rules,
            &[],
            &busy,
            day(2026, 12, 7),
            &paris,
            now
        ),
        DayOutcome::FullyBooked { candidates: 31 }
    );
}

#[test]
fn day_outcome_slots_when_open() {
    let paris = tz();
    let rules = vec![hours(0, 9 * 60, 17 * 60)];
    let now = utc(2026, 12, 7, 8, 0);

    let slots = slots_of(day_outcome(
        &spec(30, 15),
        &rules,
        &[],
        &[],
        day(2026, 12, 7),
        &paris,
        now,
    ));
    assert_eq!(slots.len(), 31);
    assert_eq!(slots[0].local_start.format("%H:%M").to_string(), "09:00");
    assert_eq!(slots[30].local_start.format("%H:%M").to_string(), "16:30");
    // Sort/dedup contract: strictly increasing UTC starts.
    assert!(slots.windows(2).all(|w| w[0].utc_start < w[1].utc_start));
}

#[test]
fn dst_gap_exclusion_still_applies_with_rules() {
    let paris = tz();
    // 2026-03-29 is a Sunday; Paris springs forward 02:00 → 03:00 (D-07).
    let rules = vec![hours(6, 0, 24 * 60)]; // full Sunday
    let now = utc(2026, 1, 1, 0, 0);

    let starts = start_strings(&slots_of(day_outcome(
        &spec(30, 30),
        &rules,
        &[],
        &[],
        day(2026, 3, 29),
        &paris,
        now,
    )));
    assert!(
        !starts.contains(&"02:00".to_string()),
        "gap start excluded: {starts:?}"
    );
    assert!(
        !starts.contains(&"02:30".to_string()),
        "gap start excluded: {starts:?}"
    );
    assert!(
        !starts.contains(&"01:30".to_string()),
        "gap END excluded too: {starts:?}"
    );
    assert!(
        starts.contains(&"01:00".to_string()),
        "pre-gap survives: {starts:?}"
    );
    assert!(
        starts.contains(&"03:00".to_string()),
        "post-gap survives: {starts:?}"
    );
}
