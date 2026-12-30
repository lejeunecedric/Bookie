//! 05-04 acceptance (CAL-04, D-30, TM-P5-03v): RFC 5545 escaping +
//! write-back VEVENT builder. Task 1: pure-function escape tests.
//! Task 2 (appended below): UID/TZID/ORGANIZER/ATTENDEE/DESCRIPTION
//! assertions + injection tests. Fixtures only — no store, no servers.

use bookie::db::models::BookingRow;
use bookie::ics::{build_writeback_vevent, escape_rfc5545};

#[test]
fn escape_backslash_first() {
    // Ordering proof (TM-P5-03v): a literal backslash-semicolon must become
    // `\\` + `\;` — the backslash is escaped FIRST so pre-existing
    // escapes are never double-escaped the wrong way.
    assert_eq!(escape_rfc5545(r"a\b"), r"a\\b");
    assert_eq!(escape_rfc5545(r"a\;b"), r"a\\\;b");
    assert_eq!(escape_rfc5545(r"a\\b"), r"a\\\\b");
}

#[test]
fn escape_semicolon_comma() {
    assert_eq!(escape_rfc5545("a;b,c"), "a\\;b\\,c");
    assert_eq!(escape_rfc5545(";,"), "\\;\\,");
}

#[test]
fn escape_crlf_folded() {
    assert_eq!(escape_rfc5545("a\r\nb"), "a\\nb");
    assert_eq!(escape_rfc5545("a\nb"), "a\\nb");
    assert_eq!(escape_rfc5545("a\rb"), "a\\nb");
    // Injection shape (TM-P5-03v): no raw CR/LF survives escaping.
    let out = escape_rfc5545("X\r\nBEGIN:VEVENT");
    assert!(!out.contains('\r') && !out.contains('\n'));
    assert_eq!(out, "X\\nBEGIN:VEVENT");
}

fn booking() -> BookingRow {
    BookingRow {
        id: 42,
        event_type_id: 1,
        local_start: "2026-12-07T09:00:00".into(),
        local_end: "2026-12-07T09:30:00".into(),
        zone_id: "Europe/Paris".into(),
        utc_start: "2026-12-07T08:00:00".into(),
        utc_end: "2026-12-07T08:30:00".into(),
        attendee_name: "Alice Smith".into(),
        attendee_email: "alice@example.test".into(),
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

/// PD-50 probe (removed after the Task-1 run): the icalendar 0.17 serializer
/// escapes TEXT values itself (`a,b;c\d\ne` → `a\,b\;c\\d\ne`), emits
/// `DTSTART;TZID=<zone>:<wall>`, and VTIMEZONE DTSTARTs carry no Z — so
/// build_ics needs NO escaping retrofit (it would double-escape); the
/// residual (hand-spliced ATTENDEE lines in build_ics stay raw) is recorded
/// in the 05-04 SUMMARY.

#[test]
fn uid_is_bookie_prefix_and_machine_generated() {
    let ics = build_writeback_vevent(
        &booking(),
        "30 Minute Meeting",
        "Test Host",
        "host@example.test",
    );
    // D-30: the reconciliation UID is the machine-generated integer id.
    assert!(ics.contains("UID:bookie-42@bookie"), "got:\n{ics}");
    // The attachment UID must never leak into the write-back VEVENT.
    assert!(
        !ics.contains("bookie-booking-"),
        "attachment UID leaked: {ics}"
    );
}

#[test]
fn times_are_tzid_qualified_never_z() {
    let ics = build_writeback_vevent(
        &booking(),
        "30 Minute Meeting",
        "Test Host",
        "host@example.test",
    );
    // Host-zone wall time from the booking row (09:00–09:30 Europe/Paris).
    assert!(
        ics.contains("DTSTART;TZID=Europe/Paris:20261207T090000"),
        "TZID-qualified start: {ics}"
    );
    assert!(
        ics.contains("DTEND;TZID=Europe/Paris:20261207T093000"),
        "TZID-qualified end: {ics}"
    );
    // PITFALLS 1 lock (existing convention test pattern): no Z-suffixed
    // DTSTART/DTEND anywhere — VTIMEZONE lines included.
    for line in ics
        .lines()
        .filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND"))
    {
        assert!(!line.trim_end().ends_with('Z'), "Z-suffixed time: {line}");
    }
    let vt = ics.find("BEGIN:VTIMEZONE").expect("VTIMEZONE present");
    let ve = ics.find("BEGIN:VEVENT").expect("VEVENT present");
    assert!(vt < ve, "VTIMEZONE must precede VEVENT");
}

#[test]
fn organizer_and_attendees_present() {
    let mut b = booking();
    b.attendees_json = r#"["bob@example.test","carol@example.test"]"#.into();
    let ics = build_writeback_vevent(&b, "30 Minute Meeting", "Test Host", "host@example.test");
    // Production callers pass the canonical sender from the frozen
    // `ManagerSnapshot`.
    assert!(
        ics.contains("ORGANIZER:mailto:host@example.test"),
        "organizer: {ics}"
    );
    // Visitor + one ATTENDEE line per attendees_json extra (folded
    // continuations start with a space, so the prefix count is exact).
    assert_eq!(
        ics.lines().filter(|l| l.starts_with("ATTENDEE")).count(),
        3,
        "visitor + 2 extras: {ics}"
    );
    for email in [
        "alice@example.test",
        "bob@example.test",
        "carol@example.test",
    ] {
        assert!(
            ics.contains(&format!("mailto:{email}")),
            "missing {email}: {ics}"
        );
    }
    // Visitor CN comes from the booking row's name column.
    assert!(ics.contains(r#"CN="Alice Smith""#), "visitor CN: {ics}");
}

#[test]
fn organizer_mailto_percent_encodes_canonical_components() {
    let cases = [
        (
            r#""a,b"@example.com"#,
            "ORGANIZER:mailto:%22a%2Cb%22@example.com",
        ),
        (
            r#""a@b"@example.com"#,
            "ORGANIZER:mailto:%22a%40b%22@example.com",
        ),
        ("user@[192.0.2.1]", "ORGANIZER:mailto:user@%5B192.0.2.1%5D"),
        ("host@example.test", "ORGANIZER:mailto:host@example.test"),
    ];

    for (organizer, expected) in cases {
        let ics = build_writeback_vevent(&booking(), "30 Minute Meeting", "Test Host", organizer);
        let unfolded = ics.replace("\r\n ", "");
        assert!(
            unfolded.contains(expected),
            "organizer {organizer:?}: {unfolded}"
        );
    }
}

#[test]
fn display_name_or_invalid_organizer_is_omitted() {
    for organizer in [
        "Host <host@example.test>",
        "<host@example.test>",
        "not-an-email",
        " host@example.test ",
    ] {
        let ics = build_writeback_vevent(&booking(), "30 Minute Meeting", "Test Host", organizer);
        assert!(
            !ics.contains("ORGANIZER"),
            "organizer {organizer:?} must be omitted: {ics}"
        );
        assert!(
            !ics.contains(organizer),
            "raw organizer {organizer:?} must not be spliced: {ics}"
        );
    }
}

#[test]
fn description_carries_notes_and_video() {
    let mut b = booking();
    b.notes = "Ping, pong; done".into();
    b.video_url = Some("https://meet.example.test/j/123".into());
    let ics = build_writeback_vevent(&b, "30 Minute Meeting", "Test Host", "host@example.test");
    let unfolded = ics.replace("\r\n ", "");
    assert!(
        unfolded.contains(r"Ping\, pong\; done"),
        "escaped notes: {unfolded}"
    );
    assert!(
        unfolded.contains("Video: https://meet.example.test/j/123"),
        "video link: {unfolded}"
    );
    assert!(
        unfolded.contains("Booked with Bookie · host: Test Host"),
        "host line: {unfolded}"
    );
    assert!(
        !unfolded.contains("Ping, pong;"),
        "raw notes must not reach DESCRIPTION"
    );
}

#[test]
fn crafted_attendee_cannot_inject() {
    let mut b = booking();
    // TM-P5-03v: crafted name attempting CRLF + property-structure injection.
    b.attendee_name = "Evil, Inc.;X-INJECTED:pwned\r\nBEGIN:VEVENT".into();
    let ics = build_writeback_vevent(&b, "30 Minute Meeting", "Test Host", "host@example.test");
    // Exactly one ATTENDEE property (folding continuations start with a space).
    assert_eq!(
        ics.lines().filter(|l| l.starts_with("ATTENDEE")).count(),
        1,
        "got:\n{ics}"
    );
    // Zero injected property lines, zero extra VEVENT boundaries.
    assert!(
        !ics.lines().any(|l| l.starts_with("X-INJECTED")),
        "got:\n{ics}"
    );
    assert_eq!(
        ics.lines().filter(|l| *l == "BEGIN:VEVENT").count(),
        1,
        "got:\n{ics}"
    );
    // The payload survives only as escaped TEXT inside the quoted CN —
    // backslash-first escaping, CRLF folded to the literal `\n` sequence.
    let unfolded = ics.replace("\r\n ", "");
    assert!(
        unfolded.contains(r#"CN="Evil\, Inc.\;X-INJECTED:pwned\nBEGIN:VEVENT""#),
        "escaped CN: {unfolded}"
    );
    // No raw CRLF ever reaches a property value.
    assert!(!ics.contains("pwned\r\nBEGIN:VEVENT"), "raw CRLF injected");
}

#[test]
fn malformed_attendees_json_is_skipped_not_fatal() {
    let mut b = booking();
    b.attendees_json = "not json".into();
    let ics = build_writeback_vevent(&b, "30 Minute Meeting", "Test Host", "host@example.test");
    // PD-42: defensive parse — the builder still emits a valid VEVENT with
    // the visitor ATTENDEE only; the malformed field is skipped, never panic.
    assert!(
        ics.contains("BEGIN:VEVENT") && ics.contains("END:VEVENT"),
        "valid VEVENT: {ics}"
    );
    assert_eq!(
        ics.lines().filter(|l| l.starts_with("ATTENDEE")).count(),
        1,
        "visitor only: {ics}"
    );
    assert!(ics.contains("mailto:alice@example.test"), "got:\n{ics}");
}

#[test]
fn empty_organizer_degrades_to_no_organizer_line() {
    let ics = build_writeback_vevent(&booking(), "30 Minute Meeting", "Test Host", "");
    // Empty canonical sender → no ORGANIZER line + warn.
    assert!(!ics.contains("ORGANIZER"), "no ORGANIZER line: {ics}");
    assert!(
        ics.contains("UID:bookie-42@bookie") && ics.contains("BEGIN:VEVENT"),
        "builder still succeeds: {ics}"
    );
}
