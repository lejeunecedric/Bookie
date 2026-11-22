//! On-the-fly .ics generation (D-05 read path). PITFALLS 1: the VEVENT is
//! emitted as `DTSTART;TZID=<host zone>:<local wall time>` — never a
//! `Z`-suffixed UTC instant — so the event stays at the host's wall time even
//! if tzdb rules change later.
//!
//! Deviation note: icalendar 0.17 has no VTIMEZONE component builder (open
//! TODO upstream), so we emit the TZID-qualified wall time only; a full
//! VTIMEZONE block ships with the Phase 2 CalDAV write path.

use chrono::{Datelike, NaiveDateTime, Timelike, Utc};
use icalendar::{Calendar, CalendarDateTime, Component, Event, EventLike};

use crate::db::models::{BookingRow, DATETIME_FMT};

/// Build the `text/calendar` payload for one booking.
pub fn build_ics(booking: &BookingRow, event_title: &str, host_name: &str) -> String {
    let local_start = NaiveDateTime::parse_from_str(&booking.local_start, DATETIME_FMT);
    let local_end = NaiveDateTime::parse_from_str(&booking.local_end, DATETIME_FMT);

    let mut event = Event::new();
    event.timestamp(Utc::now());
    let uid = format!("bookie-booking-{}@bookie", booking.id);
    event.uid(&uid);
    event.summary(event_title);
    let desc = format!(
        "Booked with Bookie · host: {host_name}\n{}\n{}",
        booking.attendee_name, booking.attendee_email
    );
    event.description(&desc);
    if let Some(url) = &booking.video_url {
        event.url(url.as_str());
    }

    match (local_start, local_end) {
        (Ok(start), Ok(end)) => {
            // TZID-qualified wall time (never Z). If the stored zone is not a
            // known IANA zone (should be impossible — config validates at the
            // boundary), fall back to floating local time, still never Z.
            match booking.zone_id.parse::<chrono_tz::Tz>() {
                Ok(tz) => {
                    if let (Some(s), Some(e)) = (
                        CalendarDateTime::from_ymd_hm_tzid(
                            start.year(),
                            start.month(),
                            start.day(),
                            start.hour(),
                            start.minute(),
                            tz,
                        ),
                        CalendarDateTime::from_ymd_hm_tzid(
                            end.year(),
                            end.month(),
                            end.day(),
                            end.hour(),
                            end.minute(),
                            tz,
                        ),
                    ) {
                        event.starts(s);
                        event.ends(e);
                    }
                }
                Err(_) => {
                    event.starts(start);
                    event.ends(end);
                }
            }
        }
        _ => {
            // Unparseable stored times: emit the booking without times
            // rather than panic on data.
        }
    }

    let mut calendar = Calendar::new();
    calendar.push(event);
    calendar.done().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_booking() -> BookingRow {
        BookingRow {
            id: 1,
            event_type_id: 1,
            local_start: "2026-12-07T09:00:00".into(),
            local_end: "2026-12-07T09:30:00".into(),
            zone_id: "Europe/Paris".into(),
            utc_start: "2026-12-07T08:00:00".into(),
            utc_end: "2026-12-07T08:30:00".into(),
            attendee_name: "Alice Smith".into(),
            attendee_email: "alice@example.com".into(),
            attendees_json: "[]".into(),
            notes: "Hello there".into(),
            video_url: None,
            status: "confirmed".into(),
            created_at: "2026-12-01 10:00:00".into(),
            cancelled_at: None,
        }
    }

    /// PITFALLS 1 proof: DTSTART is TZID-qualified and NO DTSTART/DTEND line
    /// is a Z-suffixed UTC instant.
    #[test]
    fn ics_is_tzid_qualified_never_z() {
        let ics = build_ics(&sample_booking(), "30 Minute Meeting", "Test Host");
        let dtstart = ics
            .lines()
            .find(|l| l.starts_with("DTSTART"))
            .expect("DTSTART present");
        let dtend = ics
            .lines()
            .find(|l| l.starts_with("DTEND"))
            .expect("DTEND present");
        assert!(dtstart.contains("TZID=Europe/Paris"), "got: {dtstart}");
        assert!(dtend.contains("TZID=Europe/Paris"), "got: {dtend}");
        for line in ics
            .lines()
            .filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND"))
        {
            assert!(!line.trim_end().ends_with('Z'), "Z-suffixed time: {line}");
        }
        assert!(ics.contains("BEGIN:VCALENDAR") && ics.contains("BEGIN:VEVENT"));
        assert!(ics.contains("30 Minute Meeting"));
    }
}
