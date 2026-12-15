//! The pure RRULE expansion module (02-04 Task 1; research §1.4, §7.3/§7.4,
//! PD-11/PD-12/PD-13, TM-P2-13/TM-P2-15).
//!
//! This module is the engine-purity invariant made explicit: it turns
//! calendar-data TEXT into busy UTC intervals and does nothing else — no
//! I/O, no async, no database, no HTTP. The `calendar/` module convention
//! (never imports axum) holds a fortiori here.
//!
//! The pipeline (plan Task 1, research §1.4):
//! parse → drop CANCELLED → drop TRANSPARENT → group VEVENTs by UID →
//! masters expand DTSTART-anchored (the Cal.com #30195 phantom-busy fix) →
//! a capped (`limited`) series contributes whole-window busy (PD-13) →
//! RECURRENCE-ID override VEVENTs replace the matching occurrence (Bookie's
//! UID-grouped merge — the recurrence crate does not merge overrides) →
//! RDATE additions → EXDATE removal in EVERY value form (the recurrence
//! crate's parser reinterprets `VALUE=DATE` and resolves floating values
//! against the machine zone, so Bookie removes them itself) →
//! DURATION-instead-of-DTEND → all-day VALUE=DATE blocks full host-zone
//! days (PD-11) → unknown/unresolvable TZID or parse failure fails closed
//! as whole-window busy (PD-12) → filter to the window → merge.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use icalendar::{CalendarDateTime, Component, DatePerhapsTime, Event, EventLike};

use crate::calendar::Interval;

/// PD-13: per-event occurrence cap. A series that reaches the cap is
/// `limited` and fails closed as whole-window busy — a pathological
/// `FREQ=SECONDLY;COUNT=100000` series is never silently truncated to look
/// free (TM-P2-13).
pub const MAX_OCCURRENCES: u32 = 1000;

/// The expansion result: merged busy intervals plus the number of events
/// that failed closed (whole-window contributions). `failed_events > 0`
/// never changes the read's health by itself — the read stays Healthy
/// unless the transport failed; the fail-closed coverage is per-event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpansionOutcome {
    /// Merged, sorted, window-filtered busy intervals.
    pub intervals: Vec<Interval>,
    /// Events that contributed whole-window busy instead of real
    /// occurrences (parse failure, unknown TZID, cap hit, malformed shape).
    pub failed_events: usize,
}

/// One expanded occurrence: UTC instants plus the occurrence's calendar day
/// in its expressed zone (the anchor day DATE-form EXDATE / RECURRENCE-ID
/// values match against).
#[derive(Debug, Clone, Copy)]
struct Occurrence {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    anchor_date: NaiveDate,
}

/// The resolved shape + duration of one VEVENT, decided BEFORE expansion so
/// every fail-closed check happens without iteration.
enum Shape {
    /// PD-11: an all-day event blocks full host-zone day(s).
    AllDay {
        span_days: i64,
    },
    Timed {
        duration: chrono::Duration,
    },
}

/// A raw EXDATE/RDATE/RECURRENCE-ID value with its value form. Shape-based
/// classification (not the `VALUE` parameter) is what makes the value-form
/// matrix robust: `VALUE=DATE` and bare 8-digit values both land here as
/// [`ValueSpec::Date`].
enum ValueSpec {
    /// `20261214` — a DATE value.
    Date(NaiveDate),
    /// `20261214T090000Z` — a UTC DATE-TIME value.
    DateTimeUtc(DateTime<Utc>),
    /// `20261214T090000` — a floating or TZID-qualified DATE-TIME value
    /// (the optional TZID rides along; `None` = floating).
    LocalNaive(NaiveDateTime, Option<String>),
    /// Anything else — unparseable, fails closed at resolution.
    Unparseable,
}

/// A [`ValueSpec`] resolved to a calendar day or a UTC instant.
enum Resolved {
    Date(NaiveDate),
    Instant(DateTime<Utc>),
}

/// A RECURRENCE-ID match key (day form or instant form).
enum RidKey {
    Day(NaiveDate),
    Instant(DateTime<Utc>),
}

/// The EXDATE/RDATE value forms of one event (collected BEFORE the
/// recurrence set is built, because the set is built from a stripped clone).
struct ValueSpecs {
    rdates: Vec<ValueSpec>,
    exdates: Vec<ValueSpec>,
}

/// Expand one calendar-data payload into busy intervals for `window`.
///
/// Pure: the same inputs always produce the same output, independent of the
/// machine zone, the clock, and any ambient state. `host_zone` is the
/// scheduler's reference frame (D-07/D-08): floating values and all-day
/// blocks are read in it, never in the machine zone.
#[must_use]
pub fn expand_calendar_data(
    ics: &str,
    window: (DateTime<Utc>, DateTime<Utc>),
    host_zone: &Tz,
    cap: u32,
) -> ExpansionOutcome {
    let (from, to) = window;
    let Ok(parsed) = icalendar::parser::read_calendar(ics) else {
        // PD-12: an unparseable blob fails closed as whole-window busy —
        // "a missing event is time that looks free".
        return ExpansionOutcome {
            intervals: vec![Interval::new(from, to)],
            failed_events: 1,
        };
    };
    let calendar: icalendar::Calendar = parsed.into();

    // §1.4 order: drop CANCELLED and TRANSPARENT before anything else.
    let mut survivors: Vec<icalendar::CalendarEvent<'_>> = Vec::new();
    for ce in calendar.calendar_events() {
        let event = ce.event();
        if matches!(event.get_status(), Some(icalendar::EventStatus::Cancelled)) {
            continue;
        }
        if event
            .property_value("TRANSP")
            .is_some_and(|v| v.eq_ignore_ascii_case("transparent"))
        {
            continue;
        }
        survivors.push(ce);
    }

    // UID grouping: masters (no RECURRENCE-ID) and override VEVENTs (same
    // UID + RECURRENCE-ID) merge per group; the recurrence crate does not
    // merge overrides — this module does (research §1.4). Events without a
    // UID cannot participate in override matching: each is standalone.
    let mut by_uid: BTreeMap<
        String,
        (
            Vec<icalendar::CalendarEvent<'_>>,
            Vec<icalendar::CalendarEvent<'_>>,
        ),
    > = BTreeMap::new();
    let mut standalone: Vec<icalendar::CalendarEvent<'_>> = Vec::new();
    for ce in survivors {
        let is_override = ce.event().properties().contains_key("RECURRENCE-ID");
        match ce.event().get_uid() {
            Some(uid) if !uid.is_empty() => {
                let entry = by_uid.entry(uid.to_string()).or_default();
                if is_override {
                    entry.1.push(ce);
                } else {
                    entry.0.push(ce);
                }
            }
            _ => standalone.push(ce),
        }
    }

    let whole = Occurrence {
        start: from,
        end: to,
        anchor_date: from.date_naive(),
    };
    let mut occurrences: Vec<Occurrence> = Vec::new();
    let mut failed = 0usize;

    for ce in standalone {
        match expand_series(&ce, window, host_zone, cap) {
            Ok(mut occs) => occurrences.append(&mut occs),
            Err(()) => {
                occurrences.push(whole);
                failed += 1;
            }
        }
    }
    for (_uid, (masters, overrides)) in &by_uid {
        let mut group: Vec<Occurrence> = Vec::new();
        for m in masters {
            match expand_series(m, window, host_zone, cap) {
                Ok(mut occs) => group.append(&mut occs),
                Err(()) => {
                    group.push(whole);
                    failed += 1;
                }
            }
        }
        for ov in overrides {
            match apply_override(ov, &mut group, window, host_zone, cap) {
                Ok(()) => {}
                Err(()) => {
                    group.push(whole);
                    failed += 1;
                }
            }
        }
        occurrences.extend(group);
    }

    // Client-side double filter (server time-range support is not trusted)
    // + merge/sort/dedupe.
    let filtered: Vec<Interval> = occurrences
        .into_iter()
        .filter(|o| o.start < to && from < o.end)
        .map(|o| Interval::new(o.start, o.end))
        .collect();
    ExpansionOutcome {
        intervals: merge_intervals(filtered),
        failed_events: failed,
    }
}

/// Expand one VEVENT (master or override) into its occurrences. `Err` = the
/// event fails closed and contributes whole-window busy (PD-12/PD-13).
fn expand_series(
    ce: &icalendar::CalendarEvent<'_>,
    window: (DateTime<Utc>, DateTime<Utc>),
    host_zone: &Tz,
    cap: u32,
) -> Result<Vec<Occurrence>, ()> {
    let (from, to) = window;
    let Some(start) = ce.get_start() else {
        return Err(()); // missing DTSTART: malformed
    };
    let shape = shape_of(ce.event(), &start, host_zone).ok_or(())?;

    // EXDATE/RDATE value forms are handled by THIS module (the recurrence
    // crate's parser warns and reinterprets `VALUE=DATE`, and floating
    // values resolve against the machine zone), so they are stripped from
    // the clone before the set is built.
    let specs = collect_value_specs(ce.event());
    let mut stripped = ce.event().clone();
    stripped.remove_multi_property("EXDATE");
    stripped.remove_multi_property("RDATE");
    stripped.remove_property("EXDATE");
    stripped.remove_property("RDATE");
    let Ok(set) = stripped.get_recurrence() else {
        // Unknown TZID / malformed RRULE: fail closed (PD-12, research §8 Q5).
        return Err(());
    };

    // DTSTART-anchored expansion (the Cal.com #30195 phantom-busy fix): the
    // set is built from the event's OWN DTSTART/RRULE, never from the query
    // range. The cap bounds the work; `limited` fails closed (PD-13).
    let cap16 = u16::try_from(cap).unwrap_or(u16::MAX);
    let res = set.all(cap16);
    if res.limited {
        return Err(());
    }

    let mut occurrences: Vec<Occurrence> = Vec::new();
    for occ in &res.dates {
        occurrences.push(occurrence_from_dt(occ, &shape, host_zone).ok_or(())?);
    }

    // RDATE additions, then EXDATE removal (§1.4 order). The cap bounds the
    // TOTAL (rrule part + RDATE additions), not just the rrule part — an
    // RDATE-heavy monster fails closed too (TM-P2-13).
    occurrences.extend(rdate_occurrences(&specs.rdates, &shape, host_zone)?);
    if occurrences.len() > usize::try_from(cap).unwrap_or(usize::MAX) {
        return Err(());
    }
    remove_exdates(&mut occurrences, &specs.exdates, host_zone)?;

    occurrences.retain(|o| o.start < to && from < o.end);
    Ok(occurrences)
}

/// One override VEVENT: resolve its RECURRENCE-ID + RANGE, expand it as its
/// own series, then replace (THISONE) or replace-and-extend (THISANDFUTURE)
/// the matching master occurrences in `group`.
fn apply_override(
    ov: &icalendar::CalendarEvent<'_>,
    group: &mut Vec<Occurrence>,
    window: (DateTime<Utc>, DateTime<Utc>),
    host_zone: &Tz,
    cap: u32,
) -> Result<(), ()> {
    let rid = ov.event().get_recurrence_id().ok_or(())?;
    let rid_key = match rid {
        DatePerhapsTime::Date(d) => RidKey::Day(d),
        DatePerhapsTime::DateTime(cdt) => RidKey::Instant(cdt_to_utc(&cdt, host_zone).ok_or(())?),
    };
    // RANGE parameter (RFC 5545 §3.8.4.4): absent or unknown = THISONE.
    let this_and_future = ov
        .event()
        .properties()
        .get("RECURRENCE-ID")
        .and_then(|p| p.params().get("RANGE"))
        .is_some_and(|par| par.value().eq_ignore_ascii_case("THISANDFUTURE"));

    // The override expands as its own series (it may carry its own
    // RRULE/RDATE/EXDATE — the THISANDFUTURE replacement-series pattern).
    let ov_occs = expand_series(ov, window, host_zone, cap)?;

    match rid_key {
        RidKey::Day(d) if this_and_future => {
            group.retain(|o| o.anchor_date < d);
            group.extend(ov_occs);
        }
        RidKey::Instant(i) if this_and_future => {
            group.retain(|o| o.start < i);
            group.extend(ov_occs);
        }
        RidKey::Day(d) => match group.iter().position(|o| o.anchor_date == d) {
            // THISONE: replace exactly the matching instance. An orphan
            // override (no matching master instance) is ADDED — conservative:
            // real busy time is never dropped.
            Some(pos) => {
                group.splice(pos..pos + 1, ov_occs.into_iter());
            }
            None => group.extend(ov_occs),
        },
        RidKey::Instant(i) => match group.iter().position(|o| o.start == i) {
            Some(pos) => {
                group.splice(pos..pos + 1, ov_occs.into_iter());
            }
            None => group.extend(ov_occs),
        },
    }
    Ok(())
}

/// The shape + duration of one VEVENT, from DTSTART/DTEND/DURATION. `None` =
/// fail closed (missing DTEND+DURATION, mixed forms, unknown TZID,
/// non-positive duration).
fn shape_of(event: &Event, start: &DatePerhapsTime, host_zone: &Tz) -> Option<Shape> {
    match start {
        DatePerhapsTime::Date(day) => {
            let span_days = match event.get_end() {
                Some(DatePerhapsTime::Date(end_day)) => {
                    let n = (end_day - *day).num_days();
                    if n < 1 {
                        return None; // DTEND before DTSTART: malformed
                    }
                    n
                }
                // DATE DTSTART with a DATE-TIME DTEND is a mixed form
                // (RFC 5545 forbids it) — fail closed.
                Some(DatePerhapsTime::DateTime(_)) => return None,
                // No DTEND: the universal convention is a one-day block.
                None => 1,
            };
            Some(Shape::AllDay { span_days })
        }
        DatePerhapsTime::DateTime(start_cdt) => {
            let start_utc = cdt_to_utc(start_cdt, host_zone)?;
            let end_utc = match event.get_end() {
                Some(DatePerhapsTime::DateTime(end_cdt)) => cdt_to_utc(&end_cdt, host_zone)?,
                // DURATION instead of DTEND.
                _ => match event.property_value("DURATION") {
                    Some(raw) => start_utc + parse_iso_duration(raw)?,
                    None => return None,
                },
            };
            let duration = end_utc - start_utc;
            if duration <= chrono::Duration::zero() {
                return None;
            }
            Some(Shape::Timed { duration })
        }
    }
}

/// One rrule occurrence → an [`Occurrence`]. All-day events block the full
/// host-zone day (PD-11); timed events keep their own zone's wall clock
/// (exact conversion). A midnight that does not exist in the host zone
/// fails closed for the whole event.
fn occurrence_from_dt(
    occ: &DateTime<icalendar::Tz>,
    shape: &Shape,
    host_zone: &Tz,
) -> Option<Occurrence> {
    match shape {
        Shape::AllDay { span_days } => {
            let day = occ.date_naive();
            let start_utc = host_day_start(day, host_zone)?;
            let end_utc = host_day_start(day + chrono::Duration::days(*span_days), host_zone)?;
            Some(Occurrence {
                start: start_utc,
                end: end_utc,
                anchor_date: day,
            })
        }
        Shape::Timed { duration } => {
            // TZID/UTC-anchored occurrences convert exactly; a machine-local
            // anchor (floating DTSTART) re-anchors the wall clock in the
            // HOST zone, never the machine zone (D-07/D-08).
            let start_utc = if occ.timezone().is_local() {
                local_to_host_utc(&occ.naive_local(), host_zone)?
            } else {
                occ.with_timezone(&Utc)
            };
            Some(Occurrence {
                start: start_utc,
                end: start_utc + *duration,
                anchor_date: occ.date_naive(),
            })
        }
    }
}

/// A DATE-TIME property to a UTC instant. Unknown TZIDs fail closed
/// (research §8 Q5 — they cannot be resolved); floating values are read in
/// the HOST zone (the scheduler's reference frame) — never the machine zone.
fn cdt_to_utc(cdt: &CalendarDateTime, host_zone: &Tz) -> Option<DateTime<Utc>> {
    match cdt {
        CalendarDateTime::Utc(dt) => Some(*dt),
        CalendarDateTime::WithTimezone { date_time, tzid } => {
            let zone: Tz = tzid.parse().ok()?;
            local_to_host_utc(date_time, &zone)
        }
        CalendarDateTime::Floating(naive) => local_to_host_utc(naive, host_zone),
    }
}

/// Resolve a naive local date-time in a zone to a UTC instant (earliest
/// offset for ambiguous local times; `None` for nonexistent ones — callers
/// fail closed).
fn local_to_host_utc(naive: &NaiveDateTime, zone: &Tz) -> Option<DateTime<Utc>> {
    zone.from_local_datetime(naive)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Midnight of a host-zone calendar day as a UTC instant (PD-11).
fn host_day_start(day: NaiveDate, host_zone: &Tz) -> Option<DateTime<Utc>> {
    local_to_host_utc(&day.and_hms_opt(0, 0, 0)?, host_zone)
}

/// Collect the RDATE/EXDATE value forms of one event. The parser routes
/// both to `multi_properties`; the single-property slot is checked too
/// (defensive — some builders may place a lone value there).
fn collect_value_specs(event: &Event) -> ValueSpecs {
    let mut specs = ValueSpecs {
        rdates: Vec::new(),
        exdates: Vec::new(),
    };
    for (name, target) in [("RDATE", &mut specs.rdates), ("EXDATE", &mut specs.exdates)] {
        if let Some(props) = event.multi_properties().get(name) {
            for p in props {
                parse_property_values(p, target);
            }
        }
        if let Some(p) = event.properties().get(name) {
            parse_property_values(p, target);
        }
    }
    specs
}

/// Split one property's comma-separated value list into [`ValueSpec`]s.
fn parse_property_values(p: &icalendar::Property, out: &mut Vec<ValueSpec>) {
    let tzid = p.params().get("TZID").map(|par| par.value().to_string());
    for raw in p.value().split(',') {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        out.push(classify_value(s, tzid.as_deref()));
    }
}

/// Shape-based value-form classification (the `VALUE` parameter is NOT
/// trusted — `VALUE=DATE` and bare 8-digit values are the same form).
fn classify_value(s: &str, tzid: Option<&str>) -> ValueSpec {
    if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
        return match NaiveDate::parse_from_str(s, "%Y%m%d") {
            Ok(d) => ValueSpec::Date(d),
            Err(_) => ValueSpec::Unparseable,
        };
    }
    if s.len() == 16 && s.ends_with('Z') {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&s[..15], "%Y%m%dT%H%M%S") {
            return ValueSpec::DateTimeUtc(naive.and_utc());
        }
        return ValueSpec::Unparseable;
    }
    if s.len() == 15 {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S") {
            return ValueSpec::LocalNaive(naive, tzid.map(str::to_string));
        }
    }
    ValueSpec::Unparseable
}

/// Resolve a [`ValueSpec`] to a day or an instant. `None` = unresolvable
/// (unknown TZID, malformed value, or a local time that does not exist in
/// its zone) — callers fail closed.
fn resolve_spec(spec: &ValueSpec, host_zone: &Tz) -> Option<Resolved> {
    match spec {
        ValueSpec::Date(d) => Some(Resolved::Date(*d)),
        ValueSpec::DateTimeUtc(dt) => Some(Resolved::Instant(*dt)),
        ValueSpec::LocalNaive(naive, tzid) => {
            let zone: Tz = match tzid {
                Some(t) => t.parse().ok()?,
                // Floating: the HOST zone is the reference frame (D-07/D-08).
                None => *host_zone,
            };
            zone.from_local_datetime(naive)
                .earliest()
                .map(|dt| Resolved::Instant(dt.with_timezone(&Utc)))
        }
        ValueSpec::Unparseable => None,
    }
}

/// The calendar day a value form WRITES as (its expressed zone's day) — the
/// anchor day for day-form matching of RDATE-added occurrences.
fn written_date_of(spec: &ValueSpec) -> Option<NaiveDate> {
    match spec {
        ValueSpec::Date(d) => Some(*d),
        ValueSpec::DateTimeUtc(dt) => Some(dt.naive_utc().date()),
        ValueSpec::LocalNaive(naive, _) => Some(naive.date()),
        ValueSpec::Unparseable => None,
    }
}

/// RDATE additions: the value form must match the series shape (DATE-form
/// for all-day series, DATE-TIME for timed series); a mixed form is RFC
/// 5545-invalid and fails closed, like every other malformed input.
fn rdate_occurrences(
    specs: &[ValueSpec],
    shape: &Shape,
    host_zone: &Tz,
) -> Result<Vec<Occurrence>, ()> {
    specs
        .iter()
        .map(|spec| {
            let resolved = resolve_spec(spec, host_zone).ok_or(())?;
            let written = written_date_of(spec).ok_or(())?;
            match (shape, resolved) {
                (Shape::AllDay { span_days }, Resolved::Date(d)) => {
                    let start = host_day_start(d, host_zone).ok_or(())?;
                    let end_day = d
                        .checked_add_signed(chrono::Duration::days(*span_days))
                        .ok_or(())?;
                    let end = host_day_start(end_day, host_zone).ok_or(())?;
                    Ok(Occurrence {
                        start,
                        end,
                        anchor_date: d,
                    })
                }
                (Shape::Timed { duration }, Resolved::Instant(i)) => Ok(Occurrence {
                    start: i,
                    end: i + *duration,
                    anchor_date: written,
                }),
                // DATE RDATE on a timed series, or DATE-TIME RDATE on an
                // all-day series: mixed form — fail closed.
                _ => Err(()),
            }
        })
        .collect()
}

/// EXDATE removal in EVERY value form. The DATE form matches by CALENDAR
/// DAY (RFC 5545 semantics on DATE-TIME series — an exact-instant matcher
/// cannot do this); the DATE-TIME forms match the occurrence's start
/// instant exactly. An unresolvable EXDATE fails the whole event closed.
fn remove_exdates(
    occs: &mut Vec<Occurrence>,
    specs: &[ValueSpec],
    host_zone: &Tz,
) -> Result<(), ()> {
    for spec in specs {
        let resolved = resolve_spec(spec, host_zone).ok_or(())?;
        match resolved {
            Resolved::Date(d) => occs.retain(|o| o.anchor_date != d),
            Resolved::Instant(i) => occs.retain(|o| o.start != i),
        }
    }
    Ok(())
}

/// Minimal RFC 5545 §3.3.6 duration subset: `P(nW)(nD)[T(nH)(nM)(nS)]`,
/// case-insensitive, no years/months (ambiguous lengths — fail closed).
pub(crate) fn parse_iso_duration(raw: &str) -> Option<chrono::Duration> {
    let s = raw.trim();
    let s = s.strip_prefix(['P', 'p'])?;
    let (date_side, time_side) = match s.find(['T', 't']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let mut secs: i64 = 0;
    let mut digits = String::new();
    for ch in date_side.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if (ch == 'W' || ch == 'w') && !digits.is_empty() {
            secs += digits.parse::<i64>().ok()? * 604_800;
            digits.clear();
        } else if (ch == 'D' || ch == 'd') && !digits.is_empty() {
            secs += digits.parse::<i64>().ok()? * 86_400;
            digits.clear();
        } else {
            return None;
        }
    }
    for ch in time_side.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if ch == 'H' || ch == 'h' {
            secs += digits.parse::<i64>().ok()? * 3_600;
            digits.clear();
        } else if ch == 'M' || ch == 'm' {
            secs += digits.parse::<i64>().ok()? * 60;
            digits.clear();
        } else if ch == 'S' || ch == 's' {
            secs += digits.parse::<i64>().ok()?;
            digits.clear();
        } else {
            return None;
        }
    }
    if !digits.is_empty() || (date_side.is_empty() && time_side.is_empty()) {
        return None;
    }
    Some(chrono::Duration::seconds(secs))
}

/// Sort + merge overlapping/touching intervals (the merged UTC pairs the
/// busy_cache stores and the engine consumes).
pub(crate) fn merge_intervals(mut ivs: Vec<Interval>) -> Vec<Interval> {
    ivs.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    let mut out: Vec<Interval> = Vec::with_capacity(ivs.len());
    for iv in ivs {
        match out.last_mut() {
            Some(last) if iv.start <= last.end => {
                if iv.end > last.end {
                    last.end = iv.end;
                }
            }
            _ => out.push(iv),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn parses_iso_durations() {
        assert_eq!(
            parse_iso_duration("PT30M").unwrap(),
            chrono::Duration::seconds(1800)
        );
        assert_eq!(
            parse_iso_duration("PT1H30M").unwrap(),
            chrono::Duration::seconds(5400)
        );
        assert_eq!(
            parse_iso_duration("P1D").unwrap(),
            chrono::Duration::seconds(86_400)
        );
        assert_eq!(
            parse_iso_duration("P1DT12H").unwrap(),
            chrono::Duration::seconds(129_600)
        );
        assert_eq!(
            parse_iso_duration("P2W").unwrap(),
            chrono::Duration::seconds(1_209_600)
        );
        assert_eq!(
            parse_iso_duration("pt1h").unwrap(),
            chrono::Duration::seconds(3_600)
        );
        assert_eq!(
            parse_iso_duration("PT0S").unwrap(),
            chrono::Duration::seconds(0)
        );
        assert!(parse_iso_duration("P").is_none());
        assert!(parse_iso_duration("PT").is_none());
        assert!(parse_iso_duration("P1Y").is_none());
        assert!(parse_iso_duration("-PT30M").is_none());
        assert!(parse_iso_duration("").is_none());
        assert!(parse_iso_duration("PT3X").is_none());
    }

    #[test]
    fn merges_and_sorts_intervals() {
        let a = Interval::new(utc("2026-12-08T10:00:00Z"), utc("2026-12-08T10:30:00Z"));
        let touching = Interval::new(utc("2026-12-08T10:30:00Z"), utc("2026-12-08T11:00:00Z"));
        let far = Interval::new(utc("2026-12-08T09:00:00Z"), utc("2026-12-08T09:15:00Z"));
        let merged = merge_intervals(vec![a, touching, far]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], far);
        assert_eq!(
            merged[1],
            Interval::new(utc("2026-12-08T10:00:00Z"), utc("2026-12-08T11:00:00Z"))
        );
    }

    #[test]
    fn host_day_start_is_midnight_in_the_host_zone() {
        let start = host_day_start(
            NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
            &"Europe/Paris".parse().unwrap(),
        )
        .unwrap();
        // CET = UTC+1 in December.
        assert_eq!(start, utc("2026-12-07T23:00:00Z"));
    }
}
