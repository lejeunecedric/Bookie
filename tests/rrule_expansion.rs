//! 02-04 Task 1 acceptance: the PURE RRULE expansion module
//! (`bookie::calendar::rrule`) locked by the Cal.com #30195 fixture shape,
//! the EXDATE value-form matrix, RECURRENCE-ID/RDATE override merge,
//! occurrence caps, and the DST fixture matrix (research §1.4/§7.3/§7.4,
//! PITFALLS 8, PD-11/PD-12/PD-13).
//!
//! Fixtures only — never real servers, never real credentials.

use bookie::availability::{SlotSpec, compute_slots, local_to_utc};
use bookie::calendar::Interval;
use bookie::calendar::rrule::{MAX_OCCURRENCES, expand_calendar_data};
use bookie::config::WeeklyHours;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;

const WEEKLY_TUESDAY: &str = include_str!("fixtures/caldav/weekly_tuesday.ics");
const EXDATE_FORMS: &str = include_str!("fixtures/caldav/exdate_forms.ics");
const RECURRENCE_OVERRIDE: &str = include_str!("fixtures/caldav/recurrence_override.ics");
const RECURRENCE_THISANDFUTURE: &str = include_str!("fixtures/caldav/recurrence_thisandfuture.ics");
const RDATE_ADDS: &str = include_str!("fixtures/caldav/rdate_adds.ics");
const DURATION_NO_DTEND: &str = include_str!("fixtures/caldav/duration_no_dtend.ics");
const ALL_DAY: &str = include_str!("fixtures/caldav/all_day.ics");
const CANCELLED_TRANSPARENT: &str = include_str!("fixtures/caldav/cancelled_transparent.ics");
const PATHOLOGICAL_SECONDLY: &str = include_str!("fixtures/caldav/pathological_secondly.ics");
const UNKNOWN_TZID: &str = include_str!("fixtures/caldav/unknown_tzid.ics");
const DST_PARIS_SPRING: &str = include_str!("fixtures/caldav/dst_paris_spring.ics");
const DST_PARIS_FALL: &str = include_str!("fixtures/caldav/dst_paris_fall.ics");
const DST_NEW_YORK: &str = include_str!("fixtures/caldav/dst_new_york.ics");
const DST_KOLKATA: &str = include_str!("fixtures/caldav/dst_kolkata.ics");
const DST_AGREEMENT_1000: &str = include_str!("fixtures/caldav/dst_agreement_1000.ics");

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn paris() -> Tz {
    "Europe/Paris".parse().unwrap()
}

/// Fixtures are stored with LF; RFC 5545 lines are CRLF — normalize.
fn crlf(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn iv(start: &str, end: &str) -> Interval {
    Interval::new(utc(start), utc(end))
}

fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

// ── The Cal.com #30195 shape (research §7.3, PITFALLS 8) ────────────────
// A weekly Tuesday event queried over a Monday range yields NO phantom
// busy; over a Tuesday range it yields exactly the occurrence. This is the
// DTSTART-anchoring regression the whole expansion module exists for.

#[test]
fn calcom_30195_shape_tuesday_event_monday_range_no_phantom() {
    let ics = crlf(WEEKLY_TUESDAY);
    let window = (utc("2026-12-07T00:00:00Z"), utc("2026-12-08T00:00:00Z")); // Monday
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    assert!(
        outcome.intervals.is_empty(),
        "a Tuesday event must not phantom-busy a Monday range: {:?}",
        outcome.intervals
    );
}

#[test]
fn tuesday_range_yields_exact_occurrence() {
    let ics = crlf(WEEKLY_TUESDAY);
    let window = (utc("2026-12-08T00:00:00Z"), utc("2026-12-09T00:00:00Z")); // Tuesday
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-08T08:00:00Z", "2026-12-08T08:30:00Z")]
    );
}

// ── EXDATE value-form matrix (RFC 5545 §3.8.5.1) ────────────────────────
// rrule does NOT honor DATE-form EXDATE on DATE-TIME series (it warns and
// reinterprets), and floating EXDATEs resolve against the machine zone —
// so the module removes EXDATEs itself, in every value form.

#[test]
fn exdate_date_form_utc_form_floating_form_tzid_form_each_remove_right_occurrence() {
    let ics = crlf(EXDATE_FORMS);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Four daily series — A 09:00, B 10:00, C 11:00, D 12:00 Paris
    // (= 08:00/09:00/10:00/11:00Z, CET) — each with ONE EXDATE form:
    // A: EXDATE:20261216 (DATE), B: EXDATE:20261216T090000Z (UTC),
    // C: EXDATE:20261216T110000 (floating → host Paris), D:
    // EXDATE;TZID=Europe/Paris:20261216T120000. Each removes exactly the
    // 2026-12-16 occurrence of its own series: 4 series x 4 surviving days.
    let expected: Vec<Interval> = [14u32, 15, 17, 18]
        .iter()
        .flat_map(|day| {
            [8u32, 9, 10, 11].iter().map(move |hour| {
                iv(
                    &format!("2026-12-{day:02}T{hour:02}:00:00Z"),
                    &format!("2026-12-{day:02}T{hour:02}:30:00Z"),
                )
            })
        })
        .collect();
    assert_eq!(outcome.intervals, expected);
}

#[test]
fn exdate_date_form_on_datetime_series_matches_calendar_day() {
    let ics = crlf(EXDATE_FORMS);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Event A (daily 09:00 Paris = 08:00Z) carries the bare DATE-form
    // EXDATE:20261216. RFC 5545 day matching removes the occurrence whose
    // CALENDAR DAY is 2026-12-16 — the 08:00Z instance, not midnight. A
    // midnight-instant misreading would leave it in place.
    let a_days: Vec<u32> = outcome
        .intervals
        .iter()
        .filter(|iv| iv.start.hour() == 8)
        .map(|iv| iv.start.day())
        .collect();
    assert_eq!(a_days, vec![14, 15, 17, 18]);
    assert!(
        !outcome
            .intervals
            .iter()
            .any(|iv| iv.start == utc("2026-12-16T08:00:00Z"))
    );
}

// ── RECURRENCE-ID / RDATE override merge (RFC 5545 §3.8.5.2/§3.8.5.1) ───
// rrule does not merge overrides — the module's UID-grouped merge does.

#[test]
fn recurrence_id_override_replaces_occurrence() {
    let ics = crlf(RECURRENCE_OVERRIDE);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Master: daily 09:00-09:30 Paris (08:00Z), COUNT=3. The default-RANGE
    // (THISONE) override moves the 2026-12-15 instance to 14:00 Paris
    // (13:00Z) — exactly one occurrence is replaced, the others stand.
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2026-12-14T08:00:00Z", "2026-12-14T08:30:00Z"),
            iv("2026-12-15T13:00:00Z", "2026-12-15T13:30:00Z"),
            iv("2026-12-16T08:00:00Z", "2026-12-16T08:30:00Z"),
        ]
    );
}

#[test]
fn recurrence_id_thisandfuture_semantics() {
    let ics = crlf(RECURRENCE_THISANDFUTURE);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Master: daily 09:00 Paris COUNT=5 (12-14..18). The RANGE=THISANDFUTURE
    // override at 2026-12-16 09:00 Paris replaces that instance AND every
    // subsequent one with its own daily 15:00 Paris series (COUNT=2).
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2026-12-14T08:00:00Z", "2026-12-14T08:30:00Z"),
            iv("2026-12-15T08:00:00Z", "2026-12-15T08:30:00Z"),
            iv("2026-12-16T14:00:00Z", "2026-12-16T14:30:00Z"),
            iv("2026-12-17T14:00:00Z", "2026-12-17T14:30:00Z"),
        ]
    );
}

#[test]
fn rdate_adds_occurrence() {
    let ics = crlf(RDATE_ADDS);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Daily 09:00 Paris COUNT=3 (12-14..16) plus two RDATE additions:
    // 20261218T080000Z (UTC form) and 20261219T090000 (floating → host
    // Paris = 08:00Z). Both land on the 08:00Z grid slot.
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2026-12-14T08:00:00Z", "2026-12-14T08:30:00Z"),
            iv("2026-12-15T08:00:00Z", "2026-12-15T08:30:00Z"),
            iv("2026-12-16T08:00:00Z", "2026-12-16T08:30:00Z"),
            iv("2026-12-18T08:00:00Z", "2026-12-18T08:30:00Z"),
            iv("2026-12-19T08:00:00Z", "2026-12-19T08:30:00Z"),
        ]
    );
}

// ── Duration / all-day / drop rules ──────────────────────────────────────

#[test]
fn duration_without_dtend_end_is_start_plus_duration() {
    let ics = crlf(DURATION_NO_DTEND);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-14T08:00:00Z", "2026-12-14T08:45:00Z")]
    );
    assert_eq!(
        outcome.intervals[0].end - outcome.intervals[0].start,
        Duration::minutes(45)
    );
}

#[test]
fn all_day_blocks_full_host_zone_day() {
    let ics = crlf(ALL_DAY);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // PD-11: DTSTART;VALUE=DATE:20261214 .. DTEND;VALUE=DATE:20261216 with
    // host Paris (CET) blocks full host-zone days 12-14 + 12-15:
    // 2026-12-13T23:00Z .. 2026-12-15T23:00Z.
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-13T23:00:00Z", "2026-12-15T23:00:00Z")]
    );
}

#[test]
fn cancelled_and_transparent_never_block() {
    let ics = crlf(CANCELLED_TRANSPARENT);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Only the plain event (11:00 Paris = 10:00Z) blocks; the CANCELLED
    // series and the TRANSPARENT event contribute nothing.
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-14T10:00:00Z", "2026-12-14T10:30:00Z")]
    );
}

// ── Caps + fail-closed (PD-12/PD-13, TM-P2-13) ──────────────────────────

#[test]
fn pathological_secondly_series_capped_and_fails_closed_window_busy() {
    let ics = crlf(PATHOLOGICAL_SECONDLY);
    let window = (utc("2026-12-14T00:00:00Z"), utc("2026-12-15T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    // FREQ=SECONDLY;COUNT=100000 hits the per-event cap → `limited` → the
    // event covers the WHOLE window; it is never silently truncated to look
    // free (PD-13).
    assert_eq!(outcome.failed_events, 1);
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-14T00:00:00Z", "2026-12-15T00:00:00Z")]
    );
}

#[test]
fn unknown_tzid_fails_closed() {
    let ics = crlf(UNKNOWN_TZID);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    // An unresolvable TZID cannot be placed on the timeline: whole-window
    // busy, never skip-and-log (PD-12).
    assert_eq!(outcome.failed_events, 1);
    assert_eq!(
        outcome.intervals,
        vec![iv("2026-12-01T00:00:00Z", "2027-01-01T00:00:00Z")]
    );
}

// ── DST fixture matrix (research §7.4, D-07/D-08 carry-forward) ─────────

#[test]
fn europe_paris_spring_forward_gap_busy_anchored_0230_no_phantom_slot() {
    let ics = crlf(DST_PARIS_SPRING);
    let window = (utc("2027-03-01T00:00:00Z"), utc("2027-04-15T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Daily 02:30 Paris across the 2027-03-28 spring-forward (02:00 → 03:00,
    // CET → CEST). CET days resolve to 01:30Z; the gap day's 02:30 does not
    // exist — the occurrence anchors to the first valid post-transition time
    // (03:30 CEST = 01:30Z, instant preserved), never a phantom; the days
    // after the transition shift one hour earlier (00:30Z).
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2027-03-26T01:30:00Z", "2027-03-26T02:00:00Z"),
            iv("2027-03-27T01:30:00Z", "2027-03-27T02:00:00Z"),
            iv("2027-03-28T01:30:00Z", "2027-03-28T02:00:00Z"),
            iv("2027-03-29T00:30:00Z", "2027-03-29T01:00:00Z"),
            iv("2027-03-30T00:30:00Z", "2027-03-30T01:00:00Z"),
        ]
    );
}

#[test]
fn europe_paris_fall_back_ambiguous_excludes_right_instant() {
    let ics = crlf(DST_PARIS_FALL);
    let window = (utc("2027-10-01T00:00:00Z"), utc("2027-11-15T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Daily 02:30 Paris across the 2027-10-31 fall-back (03:00 → 02:00,
    // CEST → CET). The ambiguous 2027-10-31 02:30 resolves to the EARLIEST
    // offset (CEST, 00:30Z); the TZID-qualified EXDATE resolves to the same
    // instant, so the exclusion lands on the right one — and the post-
    // transition days (01:30Z, CET) are untouched.
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2027-10-29T00:30:00Z", "2027-10-29T01:00:00Z"),
            iv("2027-10-30T00:30:00Z", "2027-10-30T01:00:00Z"),
            iv("2027-11-01T01:30:00Z", "2027-11-01T02:00:00Z"),
            iv("2027-11-02T01:30:00Z", "2027-11-02T02:00:00Z"),
        ]
    );
    assert!(
        outcome
            .intervals
            .iter()
            .all(|iv| iv.start != utc("2027-10-31T00:30:00Z"))
    );
}

#[test]
fn america_new_york_transitions_second_hemisphere() {
    let ics = crlf(DST_NEW_YORK);
    let window = (utc("2027-03-01T00:00:00Z"), utc("2027-12-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Both US 2027 transitions, daily 02:30 America/New_York series:
    // spring-forward 2027-03-14 (EST→EDT) — the gap day anchors to 03:30
    // EDT = 07:30Z (instant preserved) and later days shift to 06:30Z.
    // Fall-back 2027-11-07 (EDT→EST) repeats the 01:00–01:59 LOCAL hour,
    // so a 02:30 series is unambiguous there: the transition day is already
    // EST (07:30Z) and later days follow. (The EU 02:00–02:59 repeat window
    // — the ambiguous case — is pinned by the Paris fall test.)
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2027-03-12T07:30:00Z", "2027-03-12T08:00:00Z"),
            iv("2027-03-13T07:30:00Z", "2027-03-13T08:00:00Z"),
            iv("2027-03-14T07:30:00Z", "2027-03-14T08:00:00Z"),
            iv("2027-03-15T06:30:00Z", "2027-03-15T07:00:00Z"),
            iv("2027-03-16T06:30:00Z", "2027-03-16T07:00:00Z"),
            iv("2027-11-05T06:30:00Z", "2027-11-05T07:00:00Z"),
            iv("2027-11-06T06:30:00Z", "2027-11-06T07:00:00Z"),
            iv("2027-11-07T07:30:00Z", "2027-11-07T08:00:00Z"),
            iv("2027-11-08T07:30:00Z", "2027-11-08T08:00:00Z"),
            iv("2027-11-09T07:30:00Z", "2027-11-09T08:00:00Z"),
        ]
    );
}

#[test]
fn asia_kolkata_half_hour_offset_no_off_by_30() {
    let ics = crlf(DST_KOLKATA);
    let window = (utc("2026-12-01T00:00:00Z"), utc("2027-01-01T00:00:00Z"));
    let outcome = expand_calendar_data(&ics, window, &paris(), MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);
    // Daily 09:30 Asia/Kolkata (UTC+5:30, no DST) = 04:00Z sharp — the
    // half-hour offset must not leak into the minute field.
    assert_eq!(
        outcome.intervals,
        vec![
            iv("2026-12-07T04:00:00Z", "2026-12-07T04:30:00Z"),
            iv("2026-12-08T04:00:00Z", "2026-12-08T04:30:00Z"),
            iv("2026-12-09T04:00:00Z", "2026-12-09T04:30:00Z"),
        ]
    );
}

#[test]
fn dst_agreement_utc_busy_equals_local_wall_clock_grid() {
    let ics = crlf(DST_AGREEMENT_1000);
    let window = (utc("2027-03-01T00:00:00Z"), utc("2027-04-15T00:00:00Z"));
    let paris = paris();
    let outcome = expand_calendar_data(&ics, window, &paris, MAX_OCCURRENCES);
    assert_eq!(outcome.failed_events, 0);

    // Path B: the same busy expressed directly from the local wall-clock
    // grid (D-07/D-08): daily 10:00-10:30 Paris resolved per-day through
    // local_to_utc across the 2027-03-28 transition.
    let day0 = ymd(2027, 3, 26);
    let path_b: Vec<Interval> = (0..6i64)
        .filter_map(|offset| {
            let day = day0.checked_add_signed(Duration::days(offset))?;
            let start = local_to_utc(day.and_hms_opt(10, 0, 0)?, &paris)?;
            let end = local_to_utc(day.and_hms_opt(10, 30, 0)?, &paris)?;
            Some(Interval::new(start, end))
        })
        .collect();

    // The two paths must agree instant-for-instant (research §7.4).
    assert_eq!(outcome.intervals, path_b);

    // And the engine consumes both identically: same busy in, same slots out.
    let rules: Vec<WeeklyHours> = (0..7)
        .map(|d| WeeklyHours {
            day_of_week: d,
            start_min: 9 * 60,
            end_min: 17 * 60,
        })
        .collect();
    let spec = SlotSpec {
        duration_min: 30,
        slot_increment_min: 15,
        // Rule fields 0 = Phase 1 behavior (02-05 Task 1).
        buffer_before_min: 0,
        buffer_after_min: 0,
        min_notice_min: 0,
        booking_window_days: 0,
    };
    let now = utc("2027-03-01T00:00:00Z");
    for offset in 0..6i64 {
        let day = day0.checked_add_signed(Duration::days(offset)).unwrap();
        let slots_a = compute_slots(&spec, &rules, &[], &outcome.intervals, day, &paris, now);
        let slots_b = compute_slots(&spec, &rules, &[], &path_b, day, &paris, now);
        assert_eq!(slots_a, slots_b, "engine disagreement on {day}");
        assert!(!slots_a.is_empty(), "expected bookable slots on {day}");
    }
}

// ── Engine-purity invariant (Task 1 acceptance, source-level) ────────────

#[test]
fn rrule_module_is_pure_no_io_imports() {
    // The acceptance grep, hardened into the suite: the pure module never
    // references axum/sqlx/reqwest/tokio::net (engine-purity invariant —
    // availability/, booking/, db/, calendar/ never import axum).
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/calendar/rrule.rs");
    let src = std::fs::read_to_string(path).expect("src/calendar/rrule.rs must exist");
    for forbidden in ["use axum", "sqlx", "reqwest", "tokio::net"] {
        assert!(
            !src.contains(forbidden),
            "rrule.rs must not reference {forbidden:?} (purity invariant)"
        );
    }
}
