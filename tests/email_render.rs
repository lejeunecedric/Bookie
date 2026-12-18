//! 04-05 acceptance tests: the email RENDER side (MAIL-01 rendering half,
//! MAIL-04 customization) — four askama kinds over one field map (PD-33 dual
//! parts), PD-35 override-dir resolution (all three branches), PD-38 token
//! links via the single emission path, the build_ics .ics attachment reuse,
//! the TM-P4-14 PII whitelist, and the sanitized RenderError.
//!
//! Drives the production seam only: `render::build_context` (pre-loaded rows
//! and the real `tokens::issue_pair` against a memory store) together with
//! `render::render_email`. tests/common/mod.rs stays UNTOUCHED (wave-parallel
//! file discipline vs 04-04) — local helpers only.

mod common;

use bookie::db::Store;
use bookie::db::models;
use bookie::email::render::{RenderError, RenderKind, build_context, render_email};
use common::*;

/// PII probes: the fixture booking carries both strings (TM-P4-14 asserts
/// they never reach an html or text part).
const NOTES: &str = "CONFIDENTIAL-NOTES-9d2";
const OTHER_ATTENDEE: &str = "carol@example.com";

const ALL_KINDS: [RenderKind; 5] = [
    RenderKind::Confirmation,
    RenderKind::Reminder24h,
    RenderKind::Reminder1h,
    RenderKind::Cancellation,
    RenderKind::Reschedule,
];

/// Seeded memory store + the 30min event type + one fixture booking
/// (notes + one additional attendee — the PII-whitelist probe).
async fn fixture() -> (Store, models::EventTypeRow, models::BookingRow) {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let event = models::event_type_by_slug(store.pool(), "30min")
        .await
        .expect("query event type")
        .expect("30min seeded");
    let booking = models::insert_booking(
        store.pool(),
        event.id,
        "2026-12-07T09:00:00",
        "2026-12-07T09:30:00",
        "Europe/Paris",
        "2026-12-07T08:00:00",
        "2026-12-07T08:30:00",
        "Alice Smith",
        "alice@example.com",
        &format!(r#"[\"{}\"]"#, OTHER_ATTENDEE),
        NOTES,
        None,
        &models::sha256_hex("fixture-secret"),
    )
    .await
    .expect("fixture booking");
    (store, event, booking)
}

/// Plan Task 2: all kinds render — subject non-empty + kind-appropriate;
/// html AND text both present and carry attendee name + event title
/// (PD-33: two renderings, one field map).
#[tokio::test]
async fn all_four_kinds_render() {
    let (store, event, booking) = fixture().await;
    let cfg = test_runtime_config();
    for kind in ALL_KINDS {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        assert!(!email.subject.is_empty(), "{kind:?} subject empty");
        let marker = match kind {
            RenderKind::Confirmation => "Your booking",
            RenderKind::Reminder24h | RenderKind::Reminder1h => "Reminder",
            RenderKind::Cancellation => "Cancelled",
            RenderKind::Reschedule => "Rescheduled",
        };
        assert!(
            email.subject.contains(marker),
            "{kind:?} subject {:#?} lacks {marker:?}",
            email.subject
        );
        assert!(
            email.subject.contains("30 Minute Meeting"),
            "{kind:?} subject lacks the event title"
        );
        assert!(!email.html.is_empty(), "{kind:?} html empty");
        assert!(
            email.html.contains("Alice Smith"),
            "{kind:?} html lacks attendee name"
        );
        assert!(
            email.html.contains("30 Minute Meeting"),
            "{kind:?} html lacks event title"
        );
        assert!(!email.text.is_empty(), "{kind:?} text empty");
        assert!(
            email.text.contains("Alice Smith"),
            "{kind:?} text lacks attendee name"
        );
        assert!(
            email.text.contains("30 Minute Meeting"),
            "{kind:?} text lacks event title"
        );
        assert_eq!(email.to, "alice@example.com", "{kind:?} recipient");
    }
}

/// Plan Task 2: confirmation + both reminders carry the .ics attachment —
/// `build_ics` reuse proven by the BEGIN:VCALENDAR marker; cancellation +
/// reschedule notices attach NOTHING (a stale .ics is worse than none).
#[tokio::test]
async fn ics_attachment_on_confirmation_and_reminders() {
    let (store, event, booking) = fixture().await;
    let cfg = test_runtime_config();
    for kind in [
        RenderKind::Confirmation,
        RenderKind::Reminder24h,
        RenderKind::Reminder1h,
    ] {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        let (filename, bytes) = email
            .attachment
            .unwrap_or_else(|| panic!("{kind:?} must attach the .ics"));
        assert!(filename.ends_with(".ics"), "attachment name: {filename}");
        let body = String::from_utf8(bytes).expect("ics payload is utf-8");
        assert!(
            body.starts_with("BEGIN:VCALENDAR"),
            "{kind:?} attachment is not the build_ics output"
        );
    }
    for kind in [RenderKind::Cancellation, RenderKind::Reschedule] {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        assert!(
            email.attachment.is_none(),
            "{kind:?} notices must attach nothing"
        );
    }
}

/// PD-38: confirmation + reminders carry reschedule/cancel links built from
/// base_url + slugs + booking id + a FRESH issue_pair (32-hex token params,
/// the shipped /h/.../reschedule?t= and /cancel?t= shapes); cancellation +
/// reschedule notices are LINK-FREE.
#[tokio::test]
async fn token_links_present_on_actionable_kinds() {
    let (store, event, booking) = fixture().await;
    let cfg = test_runtime_config();
    let base = cfg.server.base_url.trim_end_matches('/');
    for kind in [
        RenderKind::Confirmation,
        RenderKind::Reminder24h,
        RenderKind::Reminder1h,
    ] {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        let reschedule_prefix = format!("{base}/h/host/30min/book/{}/reschedule?t=", booking.id);
        let cancel_prefix = format!("{base}/h/host/30min/book/{}/cancel?t=", booking.id);
        for (label, prefix, part) in [
            ("html reschedule", &reschedule_prefix, &email.html),
            ("html cancel", &cancel_prefix, &email.html),
            ("text reschedule", &reschedule_prefix, &email.text),
            ("text cancel", &cancel_prefix, &email.text),
        ] {
            assert!(
                part.contains(prefix),
                "{kind:?} {label} link missing: {prefix}"
            );
            let after = part
                .split(prefix)
                .nth(1)
                .expect("prefix present per the assert above");
            let token: String = after
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            assert_eq!(
                token.len(),
                32,
                "{kind:?} {label} token param empty or short: {token:?}"
            );
        }
    }
    for kind in [RenderKind::Cancellation, RenderKind::Reschedule] {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        assert!(
            !email.html.contains("?t="),
            "{kind:?} notices must be link-free (html)"
        );
        assert!(
            !email.text.contains("?t="),
            "{kind:?} notices must be link-free (text)"
        );
    }
}

/// PD-35 branch 1 (shadow): an override file in template_dir shadows the
/// embedded template; `{{token}}` placeholders substitute from the SAME
/// field map; the text part is UNAFFECTED (PD-33 builders).
#[tokio::test]
async fn override_dir_shadows_embedded() {
    let (store, event, booking) = fixture().await;
    let dir = temp_dir("email-override-shadow");
    std::fs::write(
        dir.join("confirmation.html"),
        "<p>OVERRIDE-MARKER-7f3a :: {{attendee_name}} :: {{event_title}} :: {{when}}</p>",
    )
    .expect("write override template");
    let mut cfg = test_runtime_config();
    cfg.email.template_dir = Some(dir);
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context builds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("OVERRIDE-MARKER-7f3a"),
        "override template not used: {}",
        email.html
    );
    assert!(
        email.html.contains("Alice Smith"),
        "attendee_name token not substituted"
    );
    assert!(
        email.html.contains("30 Minute Meeting"),
        "event_title token not substituted"
    );
    assert!(
        email.html.contains("Mon 7 Dec 2026"),
        "when token not substituted: {}",
        email.html
    );
    assert!(
        email.text.contains("Your booking is confirmed"),
        "text builder must be unaffected by the override"
    );
    assert!(
        !email.text.contains("OVERRIDE-MARKER-7f3a"),
        "override leaked into the text part"
    );
}

/// PD-35 precedence: a readable file override wins over a SQLite override,
/// including when the stored SQLite override is invalid.
#[tokio::test]
async fn file_override_precedes_sqlite_override_even_when_invalid() {
    let (store, event, booking) = fixture().await;
    let dir = temp_dir("email-override-precedence");
    std::fs::write(
        dir.join("confirmation.html"),
        "<p>FILE-OVERRIDE-9c2 :: {{attendee_name}}</p>",
    )
    .expect("write file override");
    let mut cfg = test_runtime_config();
    cfg.email.template_dir = Some(dir.clone());
    sqlx::query(
        "INSERT INTO email_templates (kind, body) VALUES ('confirmation', '<p>SQLITE-OVERRIDE-9c2</p>')",
    )
    .execute(store.pool())
    .await
    .expect("seed SQLite override");

    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context builds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("FILE-OVERRIDE-9c2"),
        "file override must win: {}",
        email.html
    );
    assert!(!email.html.contains("SQLITE-OVERRIDE-9c2"));

    sqlx::query(
        "UPDATE email_templates SET body = '<p>{{ notes }}</p>' WHERE kind = 'confirmation'",
    )
    .execute(store.pool())
    .await
    .expect("invalidate SQLite override");
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context rebuilds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("FILE-OVERRIDE-9c2"),
        "invalid SQLite override must not mask the file: {}",
        email.html
    );

    std::fs::remove_file(dir.join("confirmation.html")).expect("remove file override");
    sqlx::query(
        "UPDATE email_templates SET body = '<p>SQLITE-FALLBACK-9c2 :: {{attendee_name}}</p>' WHERE kind = 'confirmation'",
    )
    .execute(store.pool())
    .await
    .expect("restore valid SQLite override");
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context rebuilds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("SQLITE-FALLBACK-9c2"),
        "missing file must fall back to valid SQLite override: {}",
        email.html
    );
    assert!(email.html.contains("Alice Smith"));

    sqlx::query(
        "UPDATE email_templates SET body = '<p>{{ notes }}</p>' WHERE kind = 'confirmation'",
    )
    .execute(store.pool())
    .await
    .expect("invalidate SQLite override again");
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context rebuilds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("You're booked"),
        "missing file plus invalid SQLite override must use embedded: {}",
        email.html
    );
}

/// PD-35 branch 2 (missing file): dir exists but the kind file is absent →
/// warn + embedded fallback; rendering NEVER fails on an override problem.
#[tokio::test]
async fn override_dir_missing_file_falls_back() {
    let (store, event, booking) = fixture().await;
    let dir = temp_dir("email-override-empty");
    let mut cfg = test_runtime_config();
    cfg.email.template_dir = Some(dir);
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context builds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg)
        .expect("render must not fail on a missing override file");
    assert!(
        email.html.contains("You're booked"),
        "embedded fallback template missing: {}",
        email.html
    );
    assert!(
        !email.html.contains("OVERRIDE-MARKER"),
        "no override to use"
    );
}

/// PD-35 branch 3 (unset): template_dir None → embedded template (default).
#[tokio::test]
async fn override_dir_unset() {
    let (store, event, booking) = fixture().await;
    let cfg = test_runtime_config();
    assert!(
        cfg.email.template_dir.is_none(),
        "test config must leave template_dir unset"
    );
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .expect("context builds");
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).expect("render succeeds");
    assert!(
        email.html.contains("You're booked"),
        "embedded template missing: {}",
        email.html
    );
}

/// TM-P4-14: visitor notes + additional-attendee emails are EXCLUDED from
/// every body — html AND text, every kind (the field map is a whitelist).
/// (The .ics attachment keeps the shipped ICS content rules — D-14 — and is
/// deliberately not probed here.)
#[tokio::test]
async fn pii_exclusions() {
    let (store, event, booking) = fixture().await;
    let cfg = test_runtime_config();
    assert_eq!(booking.notes, NOTES, "fixture must carry notes");
    for kind in ALL_KINDS {
        let ctx = build_context(store.pool(), &booking, &event, &cfg, kind)
            .await
            .expect("context builds");
        let email = render_email(kind, &ctx, &cfg).expect("render succeeds");
        for (part, label) in [(&email.html, "html"), (&email.text, "text")] {
            assert!(
                !part.contains(NOTES),
                "{kind:?} {label} leaks the visitor notes"
            );
            assert!(
                !part.contains(OTHER_ATTENDEE),
                "{kind:?} {label} leaks an additional attendee"
            );
        }
    }
}

/// TM-P4-14: a forced render failure — a well-formed row whose booking id
/// does NOT exist in the DB (the token-issuance INSERT hits the
/// booking_tokens FK) — yields a sanitized RenderError: Display carries no
/// attendee email, no notes, no booking id.
#[tokio::test]
async fn render_error_sanitized() {
    let (store, event, _booking) = fixture().await;
    let cfg = test_runtime_config();
    let ghost = models::BookingRow {
        id: 999_999,
        event_type_id: event.id,
        local_start: "2026-12-07T09:00:00".into(),
        local_end: "2026-12-07T09:30:00".into(),
        zone_id: "Europe/Paris".into(),
        utc_start: "2026-12-07T08:00:00".into(),
        utc_end: "2026-12-07T08:30:00".into(),
        attendee_name: "Alice Smith".into(),
        attendee_email: "alice@example.com".into(),
        attendees_json: "[]".into(),
        notes: NOTES.into(),
        video_url: None,
        status: "confirmed".into(),
        created_at: "2026-12-01 10:00:00".into(),
        cancelled_at: None,
        calendar_href: None,
        calendar_etag: None,
    };
    let err = build_context(store.pool(), &ghost, &event, &cfg, RenderKind::Confirmation)
        .await
        .expect_err("the ghost booking must fail token issuance (FK)");
    assert!(
        matches!(err, RenderError::Tokens),
        "expected the sanitized Tokens class, got: {err}"
    );
    let shown = err.to_string();
    assert!(
        !shown.contains("alice@example.com"),
        "RenderError Display leaks the attendee email: {shown}"
    );
    assert!(
        !shown.contains(NOTES),
        "RenderError Display leaks notes: {shown}"
    );
    assert!(
        !shown.contains("999999"),
        "RenderError Display leaks the booking id: {shown}"
    );
}
