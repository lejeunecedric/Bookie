//! On-the-fly .ics generation (D-05 read path). PITFALLS 1: the VEVENT is
//! emitted as `DTSTART;TZID=<host zone>:<local wall time>` — never a
//! `Z`-suffixed UTC instant — so the event stays at the host's wall time even
//! if tzdb rules change later.
//!
//! Deviation note: icalendar 0.17 has no VTIMEZONE component builder (open
//! TODO upstream — confirmed in icalendar-0.17.17 src/lib.rs), so the
//! VTIMEZONE block is hand-rolled from chrono-tz offset probes (binary
//! search for DST transitions around the booking year, RDATE-listed). The
//! block is spliced into the generated calendar after BEGIN:VCALENDAR, and
//! ATTENDEE lines before END:VEVENT, because the crate exposes neither.

use chrono::{Datelike, FixedOffset, NaiveDate, NaiveDateTime, Offset, TimeZone, Timelike, Utc};
use chrono_tz::{OffsetName, Tz};
use icalendar::{Calendar, CalendarDateTime, Component, Event, EventLike};
use lettre::message::Mailbox;

use crate::db::models::{BookingRow, DATETIME_FMT};

fn offset_at(tz: Tz, utc: NaiveDateTime) -> FixedOffset {
    tz.offset_from_utc_datetime(&utc).fix()
}

fn fmt_off(off: FixedOffset) -> String {
    let secs = off.local_minus_utc();
    let sign = if secs < 0 { '-' } else { '+' };
    let secs = secs.abs();
    format!("{sign}{:02}{:02}", secs / 3600, (secs % 3600) / 60)
}

fn fmt_local(dt: NaiveDateTime) -> String {
    dt.format("%Y%m%dT%H%M%S").to_string()
}

fn abbreviation(tz: Tz, utc: NaiveDateTime) -> String {
    tz.offset_from_utc_datetime(&utc)
        .abbreviation()
        .unwrap_or("TZ")
        .to_string()
}

fn midnight_utc(y: i32, m: u32, d: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(y, m, d)
        .expect("valid date")
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
}

/// Binary-search the UTC instant in `(lo, hi]` where the zone's offset
/// changes from its value at `lo`; `None` when the offset is stable.
fn find_transition(tz: Tz, lo: NaiveDateTime, hi: NaiveDateTime) -> Option<NaiveDateTime> {
    let base = offset_at(tz, lo);
    if offset_at(tz, hi) == base {
        return None;
    }
    let (mut a, mut b) = (lo, hi);
    while (b - a).num_seconds() > 1 {
        let mid = a + chrono::Duration::seconds((b - a).num_seconds() / 2);
        if offset_at(tz, mid) == base {
            a = mid;
        } else {
            b = mid;
        }
    }
    Some(b)
}

/// All offset transitions in `[year-1, year+1]` (both hemispheres covered by
/// the Jan/Jul/Jan windows).
fn transitions(tz: Tz, year: i32) -> Vec<NaiveDateTime> {
    let mut out = Vec::new();
    for y in (year - 1)..=(year + 1) {
        let jan = midnight_utc(y, 1, 1);
        let jul = midnight_utc(y, 7, 1);
        let next_jan = midnight_utc(y + 1, 1, 1);
        out.extend(find_transition(tz, jan, jul));
        out.extend(find_transition(tz, jul, next_jan));
    }
    out.sort();
    out
}

/// RFC 5545 VTIMEZONE block for `tz` around `year`. DST-observing zones get
/// DAYLIGHT + STANDARD subcomponents with RDATE-listed transitions (local
/// time in the FROM offset per RFC 5545 §3.6.5); fixed-offset zones get a
/// single STANDARD component.
fn vtimezone_block(tz: Tz, year: i32) -> String {
    let jan = midnight_utc(year, 1, 15);
    let jul = midnight_utc(year, 7, 15);
    let std_off = offset_at(tz, jan);
    let dst_off = offset_at(tz, jul);
    let mut lines: Vec<String> = vec!["BEGIN:VTIMEZONE".into(), format!("TZID:{}", tz.name())];
    if std_off == dst_off {
        lines.extend([
            "BEGIN:STANDARD".into(),
            format!("TZOFFSETFROM:{}", fmt_off(std_off)),
            format!("TZOFFSETTO:{}", fmt_off(std_off)),
            format!("TZNAME:{}", abbreviation(tz, jan)),
            format!("DTSTART:{}", fmt_local(jan + std_off)),
            "END:STANDARD".into(),
        ]);
    } else {
        let ts = transitions(tz, year);
        for (name, to, from) in [
            ("DAYLIGHT", dst_off, std_off),
            ("STANDARD", std_off, dst_off),
        ] {
            let list: Vec<NaiveDateTime> = ts
                .iter()
                .copied()
                .filter(|t| offset_at(tz, *t) == to)
                .collect();
            let Some((first, rest)) = list.split_first() else {
                continue;
            };
            lines.extend([
                format!("BEGIN:{name}"),
                format!("TZOFFSETFROM:{}", fmt_off(from)),
                format!("TZOFFSETTO:{}", fmt_off(to)),
                format!("TZNAME:{}", abbreviation(tz, *first)),
                format!("DTSTART:{}", fmt_local(*first + from)),
            ]);
            if !rest.is_empty() {
                let rdates: Vec<String> = rest.iter().map(|t| fmt_local(*t + from)).collect();
                lines.push(format!("RDATE:{}", rdates.join(",")));
            }
            lines.push(format!("END:{name}"));
        }
    }
    lines.push("END:VTIMEZONE".into());
    let mut block = lines.join("\r\n");
    block.push_str("\r\n");
    block
}

/// Fold a content line to <=75 octets per RFC 5545 (space-prefixed
/// continuation), for the hand-inserted ATTENDEE lines.
fn fold_ics_line(line: &str) -> String {
    if line.len() <= 74 {
        return line.to_string();
    }
    let mut out = String::new();
    let mut remaining = line;
    let mut first = true;
    while !remaining.is_empty() {
        let target = if first { 74 } else { 73 };
        // split at a char boundary near the target width
        let mut cut = target.min(remaining.len());
        while cut > 0 && !remaining.is_char_boundary(cut) {
            cut -= 1;
        }
        let (head, tail) = remaining.split_at(cut);
        if !first {
            out.push_str("\r\n ");
        }
        out.push_str(head);
        remaining = tail;
        first = false;
    }
    out
}

/// RFC 5545 §3.3.11 TEXT escaping (SEC-03 / TM-P5-03v): backslash FIRST so
/// pre-existing escapes are never double-escaped, then `;`, `,`, and CR/LF
/// folded to the literal `\n` sequence — no raw CRLF ever reaches a value.
pub fn escape_rfc5545(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

/// Percent-encode one mailto addr-spec component as UTF-8. Only RFC 3986
/// unreserved ASCII characters remain literal; in particular, quotes, `@`,
/// commas, brackets and colons must not survive from a quoted local-part or
/// domain literal.
fn percent_encode_mailto_component(component: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";

    let mut encoded = String::with_capacity(component.len());
    for byte in component.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

/// Build an already-encoded mailto URI only from the exact canonical
/// addr-spec accepted by the SMTP settings boundary. Display names, angle
/// addresses, surrounding whitespace and parser normalizations are rejected
/// rather than spliced into an iCalendar property.
fn encode_mailto_uri(value: &str) -> Option<String> {
    let mailbox: Mailbox = value.parse().ok()?;
    if mailbox.name.is_some() || mailbox.email.to_string() != value {
        return None;
    }

    let user = percent_encode_mailto_component(mailbox.email.user());
    let domain = percent_encode_mailto_component(mailbox.email.domain());
    Some(format!("mailto:{user}@{domain}"))
}

/// PD-50 shared VEVENT field map: the time/summary/description/video
/// assembly both the email-attachment builder (`build_ics`) and the
/// calendar write-back builder (`build_writeback_vevent`) emit — extracted
/// so the two cannot drift. Values are raw; each builder owns escaping of
/// its hand-spliced lines (see `escape_rfc5545`).
struct WritebackFields {
    summary: String,
    description: String,
    video_url: Option<String>,
    local_start: Option<NaiveDateTime>,
    local_end: Option<NaiveDateTime>,
    zone: Option<Tz>,
    year: i32,
}

fn writeback_fields(booking: &BookingRow, event_title: &str, host_name: &str) -> WritebackFields {
    let local_start = NaiveDateTime::parse_from_str(&booking.local_start, DATETIME_FMT).ok();
    let local_end = NaiveDateTime::parse_from_str(&booking.local_end, DATETIME_FMT).ok();
    // DESCRIPTION carries the host line + notes + video link.
    let mut description = format!("Booked with Bookie · host: {host_name}");
    let notes = booking.notes.trim();
    if !notes.is_empty() {
        description.push_str(&format!("\nNotes: {notes}"));
    }
    if let Some(url) = &booking.video_url {
        description.push_str(&format!("\nVideo: {url}"));
    }
    WritebackFields {
        summary: event_title.to_string(),
        description,
        video_url: booking.video_url.clone(),
        local_start,
        local_end,
        zone: booking.zone_id.parse::<Tz>().ok(),
        year: local_start.map(|s| s.year()).unwrap_or(2026),
    }
}

/// Apply the shared field map to an icalendar `Event` (PD-50). Property
/// insertion order mirrors the pre-extraction `build_ics` exactly:
/// summary, description, video URL, then times — TZID-qualified host-zone
/// wall time (never Z; floating local time when the stored zone does not
/// parse — should be impossible, config validates at the boundary).
fn apply_writeback_fields(event: &mut Event, fields: &WritebackFields) {
    event.summary(fields.summary.as_str());
    event.description(&fields.description);
    if let Some(url) = &fields.video_url {
        event.url(url.as_str());
    }
    match (fields.zone, fields.local_start, fields.local_end) {
        (Some(z), Some(start), Some(end)) => {
            // TZID-qualified wall time (never Z). If the TZID conversion
            // fails (should be impossible — config validates zones at the
            // boundary), no times are set, matching pre-extraction behavior.
            if let (Some(s), Some(e)) = (
                CalendarDateTime::from_ymd_hm_tzid(
                    start.year(),
                    start.month(),
                    start.day(),
                    start.hour(),
                    start.minute(),
                    z,
                ),
                CalendarDateTime::from_ymd_hm_tzid(
                    end.year(),
                    end.month(),
                    end.day(),
                    end.hour(),
                    end.minute(),
                    z,
                ),
            ) {
                event.starts(s);
                event.ends(e);
            }
        }
        (None, Some(start), Some(end)) => {
            // Unknown zone: floating local time, still never Z.
            event.starts(start);
            event.ends(end);
        }
        _ => {}
    }
}

/// Splice the hand-rolled VTIMEZONE block right after BEGIN:VCALENDAR
/// (icalendar 0.17 cannot emit one; TZID references must resolve —
/// PITFALLS 1). Shared by both builders — no duplicated splice logic.
fn splice_vtimezone(out: &mut String, zone: Option<Tz>, year: i32) {
    if let Some(z) = zone
        && out.starts_with("BEGIN:VCALENDAR")
        && let Some(pos) = out.find("\r\n")
    {
        out.insert_str(pos + 2, &vtimezone_block(z, year));
    }
}

/// Build the `text/calendar` payload for one booking.
pub fn build_ics(booking: &BookingRow, event_title: &str, host_name: &str) -> String {
    let fields = writeback_fields(booking, event_title, host_name);

    let mut event = Event::new();
    event.timestamp(Utc::now());
    let uid = format!("bookie-booking-{}@bookie", booking.id);
    event.uid(&uid);
    // PD-50: shared field map — attachment and write-back cannot drift.
    apply_writeback_fields(&mut event, &fields);

    let mut calendar = Calendar::new();
    calendar.push(event);
    let mut out = calendar.done().to_string();

    // Splice the VTIMEZONE block right after BEGIN:VCALENDAR (icalendar 0.17
    // cannot emit one; TZID references must resolve — PITFALLS 1).
    splice_vtimezone(&mut out, fields.zone, fields.year);

    // ATTENDEE lines: primary attendee (with CN) + attendees_json emails.
    let mut emails: Vec<String> = vec![booking.attendee_email.clone()];
    if let Ok(extra) = serde_json::from_str::<Vec<String>>(&booking.attendees_json) {
        emails.extend(extra);
    }
    let attendees: String = emails
        .iter()
        .map(|e| {
            fold_ics_line(&format!(
                "ATTENDEE;CN=\"{}\";RSVP=TRUE:mailto:{e}",
                booking.attendee_name
            )) + "\r\n"
        })
        .collect();
    if let Some(pos) = out.rfind("END:VEVENT") {
        out.insert_str(pos, &attendees);
    }
    out
}

/// The write-back VEVENT (D-30 / CAL-04): the payload the 05-05 saga PUTs
/// to the host's calendar. Same shared field map as the email attachment
/// (PD-50 — `writeback_fields`), but with the machine-generated
/// reconciliation UID `bookie-{booking.id}@bookie` (integer id from the
/// DB, never user-controlled), an ORGANIZER line from the caller-passed
/// canonical sender (from the frozen `ManagerSnapshot` in production), and
/// escaped ATTENDEE lines for the visitor + every attendees_json extra.
///
/// TM-P5-03v: every free-text value reaching a hand-spliced line goes
/// through `escape_rfc5545` (backslash first); ORGANIZER is instead a
/// canonical, percent-encoded mailto URI. The crate-serialized
/// SUMMARY/DESCRIPTION/times are escaped by icalendar itself (PD-50 probe,
/// recorded in the 05-04 SUMMARY). attendees_json is parsed defensively
/// (PD-42): malformed JSON or non-string entries are skipped with a
/// counted warn — counts only, never values, never panic.
pub fn build_writeback_vevent(
    booking: &BookingRow,
    event_title: &str,
    host_name: &str,
    organizer: &str,
) -> String {
    let fields = writeback_fields(booking, event_title, host_name);

    let mut event = Event::new();
    event.timestamp(Utc::now());
    // D-30: the reconciliation key — machine-generated from the integer id.
    let uid = format!("bookie-{}@bookie", booking.id);
    event.uid(&uid);
    apply_writeback_fields(&mut event, &fields);

    let mut calendar = Calendar::new();
    calendar.push(event);
    let mut out = calendar.done().to_string();

    // Splice the VTIMEZONE block right after BEGIN:VCALENDAR — the same
    // helper build_ics uses (no duplicated time-formatting logic).
    splice_vtimezone(&mut out, fields.zone, fields.year);

    // Hand-spliced tail (the crate exposes neither property): ORGANIZER +
    // ATTENDEE lines before END:VEVENT. ORGANIZER is a URI, not RFC 5545
    // TEXT: its canonical addr-spec is percent-encoded by encode_mailto_uri.
    // ATTENDEE values retain their TEXT escaping (TM-P5-03v), and all lines
    // are folded per RFC 5545 (fold_ics_line convention).
    let mut tail = String::new();
    if organizer.is_empty() {
        // An empty canonical sender omits ORGANIZER and logs a warning.
        tracing::warn!("write-back organizer empty — ORGANIZER line omitted");
    } else if let Some(mailto) = encode_mailto_uri(organizer) {
        tail.push_str(&fold_ics_line(&format!("ORGANIZER:{mailto}")));
        tail.push_str("\r\n");
    } else {
        // Never splice an unparsable or non-canonical value into the URI.
        // Keep the warning static so the rejected address cannot leak into logs.
        tracing::warn!("write-back organizer is not canonical — ORGANIZER line omitted");
    }

    // Visitor ATTENDEE first — CN from the booking row's name column.
    tail.push_str(&fold_ics_line(&format!(
        "ATTENDEE;CN=\"{}\";RSVP=TRUE:mailto:{}",
        escape_rfc5545(&booking.attendee_name),
        escape_rfc5545(&booking.attendee_email)
    )));
    tail.push_str("\r\n");

    // Extras from attendees_json — the stored shape is a JSON array of
    // email strings (book() validates via parse_attendees). PD-42
    // defensive parse: malformed JSON or non-string entries are skipped,
    // warned with counts only — never values, never panic.
    let mut extras: Vec<String> = Vec::new();
    let mut skipped = 0usize;
    match serde_json::from_str::<serde_json::Value>(&booking.attendees_json) {
        Ok(serde_json::Value::Array(items)) => {
            for item in items {
                match item.as_str() {
                    Some(email) => extras.push(email.to_string()),
                    None => skipped += 1,
                }
            }
        }
        // Malformed JSON or a non-array value: skip the whole field.
        Ok(_) | Err(_) => skipped = 1,
    }
    if skipped > 0 {
        tracing::warn!(skipped, "write-back attendees_json entries skipped");
    }
    for email in &extras {
        tail.push_str(&fold_ics_line(&format!(
            "ATTENDEE;RSVP=TRUE:mailto:{}",
            escape_rfc5545(email)
        )));
        tail.push_str("\r\n");
    }

    if let Some(pos) = out.rfind("END:VEVENT") {
        out.insert_str(pos, &tail);
    }
    out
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
            calendar_href: None,
            calendar_etag: None,
        }
    }

    /// PITFALLS 1 proof: DTSTART is TZID-qualified and NO DTSTART/DTEND line
    /// is a Z-suffixed UTC instant.
    #[test]
    fn ics_is_tzid_qualified_never_z() {
        let ics = build_ics(&sample_booking(), "30 Minute Meeting", "Test Host");
        // The VEVENT's TZID-qualified lines (VTIMEZONE has its own bare
        // DTSTART lines by RFC 5545 — those must also never carry Z).
        let dtstart = ics
            .lines()
            .find(|l| l.starts_with("DTSTART;"))
            .expect("DTSTART present");
        let dtend = ics
            .lines()
            .find(|l| l.starts_with("DTEND;"))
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

    /// PITFALLS 1 lock: a VTIMEZONE block ships for the zone, with both
    /// STANDARD and DAYLIGHT subcomponents for a DST-observing zone across a
    /// DST boundary date (Europe/Paris, 2026-03-29).
    #[test]
    fn ics_carries_vtimezone_across_dst_boundary() {
        let mut b = sample_booking();
        b.local_start = "2026-03-29T09:00:00".into();
        b.local_end = "2026-03-29T09:30:00".into();
        let ics = build_ics(&b, "30 Minute Meeting", "Test Host");
        assert!(ics.contains("BEGIN:VTIMEZONE"), "got:\n{ics}");
        assert!(ics.contains("TZID:Europe/Paris"));
        assert!(ics.contains("BEGIN:DAYLIGHT") && ics.contains("END:DAYLIGHT"));
        assert!(ics.contains("BEGIN:STANDARD") && ics.contains("END:STANDARD"));
        assert!(ics.contains("TZOFFSETTO:+0200"), "CEST offset present");
        assert!(ics.contains("TZOFFSETTO:+0100"), "CET offset present");
        assert!(ics.contains("END:VTIMEZONE"));
        // VTIMEZONE must precede the VEVENT (RFC 5545 convention).
        assert!(
            ics.find("BEGIN:VTIMEZONE").unwrap() < ics.find("BEGIN:VEVENT").unwrap(),
            "VTIMEZONE before VEVENT"
        );
    }

    /// Non-DST zone: single STANDARD component, no DAYLIGHT.
    #[test]
    fn ics_vtimezone_for_fixed_offset_zone() {
        let mut b = sample_booking();
        b.zone_id = "Asia/Kolkata".into();
        let ics = build_ics(&b, "30 Minute Meeting", "Test Host");
        assert!(ics.contains("BEGIN:VTIMEZONE"));
        assert!(ics.contains("TZID:Asia/Kolkata"));
        assert!(ics.contains("TZOFFSETTO:+0530"));
        assert!(!ics.contains("BEGIN:DAYLIGHT"));
    }

    /// ATTENDEE lines for the primary attendee plus attendees_json entries,
    /// and DESCRIPTION carrying notes + video link (plan Task 2).
    #[test]
    fn ics_lists_attendees_and_description_carries_notes_video() {
        let mut b = sample_booking();
        b.attendees_json = r#"["bob@example.com","carol@example.com"]"#.into();
        b.video_url = Some("https://meet.jit.si/bookie-30min-123456".into());
        let ics = build_ics(&b, "30 Minute Meeting", "Test Host");
        assert!(ics.contains("mailto:alice@example.com"), "got:\n{ics}");
        assert!(ics.contains("mailto:bob@example.com"));
        assert!(ics.contains("mailto:carol@example.com"));
        assert!(ics.contains("Hello there"), "notes in DESCRIPTION");
        assert!(
            ics.contains("meet.jit.si/bookie-30min-123456"),
            "video link"
        );
    }
}
