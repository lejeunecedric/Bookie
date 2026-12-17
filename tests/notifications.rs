//! 04-07 phase e2e close-out (MAIL-02): ROADMAP success criteria 1+2
//! proven END-TO-END through the REAL router with FakeTransport (the
//! 04-06 seam) — no live SMTP, no sleeping:
//!
//! - criterion 1: book → drain → confirmation email carrying the .ics
//!   attachment AND the live tokenized self-service links
//!   (`confirmation_e2e_phase_close`).
//! - criterion 2: cancel → drain → cancellation notice to the visitor
//!   (+ host Cc when `[host].notify_email` is set, PD-41); reschedule →
//!   move + notice + pending-reminder re-timing to the new start (PD-36);
//!   a disabled kind produces NO row and NO send (PD-39 seed-time).
//!
//! TM-P4-21 accepted residual (recorded, not silently dropped): once
//! links are EMAILed (D-20 — the confirmation page's tokenized links ARE
//! the emailed links), email scanners/prefetchers may consume the
//! single-use GET cancel/reschedule tokens before the human clicks.
//! Bounded: tokens are single-use, booking-scoped, expire at meeting
//! start, and sit behind the per-IP rate limiter (D-08); a
//! prefetch-induced false cancel is VISIBLE (cancelled page + notice
//! emails to visitor and host) and the slot frees for re-booking.
//! POST-based cancel / confirm-step hardening is recorded as future
//! work — changing GET semantics now would break Phase-3-shipped tests.

mod common;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use bookie::db::models::DATETIME_FMT;
use bookie::db::outbox::OutboxRow;
use bookie::email::drain::{DRAIN_LIMIT, drain_once};
use common::*;
use sqlx::sqlite::SqlitePool;

/// Query the outbox rows for one booking + kind (house style: SQL via
/// the pool, same pattern as tests/drain.rs).
async fn outbox_rows(pool: &SqlitePool, booking_id: i64, kind: &str) -> Vec<OutboxRow> {
    sqlx::query_as::<_, OutboxRow>(
        "SELECT id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE booking_id = ? AND kind = ?",
    )
    .bind(booking_id)
    .bind(kind)
    .fetch_all(pool)
    .await
    .expect("outbox query")
}

/// Book through the REAL handler; returns (booking_id, confirmation
/// body). Same pattern as tests/self_service.rs — local to this file.
async fn book_and_confirm(app: &Router, slot: &str, name: &str) -> (i64, String) {
    let form = format!("name={name}&email={name}@example.com&slot={slot}");
    let (status, _, location) = post_form(app, "/h/host/30min/book", &form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();
    let (status, body) = get(app, &location).await;
    assert_eq!(status, StatusCode::OK);
    (booking_id, body)
}

/// Extract the href belonging to a link-text marker (">Cancel<" /
/// ">Reschedule<") — the confirmation-page pattern from self_service.
fn extract_link(body: &str, link_text: &str) -> String {
    let search = format!(">{link_text}<");
    let idx = body
        .find(&search)
        .unwrap_or_else(|| panic!("link text '{link_text}' not found"));
    let before = &body[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let href_content = &before[href_start + 6..];
    let href_end = href_content.find('"').expect("href end not found");
    href_content[..href_end].to_string()
}

/// Extract the full href value whose content contains `marker` — used
/// for the ABSOLUTE links inside the confirmation EMAIL.
fn href_containing(body: &str, marker: &str) -> String {
    let idx = body.find(marker).expect("marker not found");
    let before = &body[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let value = &body[href_start + 6..];
    let value_end = value.find('"').expect("href end not found");
    value[..value_end].to_string()
}

/// MAIL-02 / ROADMAP criterion 2: cancel via the tokenized link seeds
/// the cancellation notice ATOMICALLY with the flip (one transaction);
/// one drain delivers it — visitor-only To (notify_email unset → Cc
/// None, D-24), link-free and attachment-free (PD-38), row lands done.
#[tokio::test]
async fn cancellation_notice_delivered() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());

    // Far slot (Wed 2026-12-09 10:00 Paris): the confirmation is due
    // immediately; both reminder fire times are still in the future.
    let (booking_id, body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;

    // Cancel via the confirmation page's tokenized link (the page-issued
    // token is still the live pair — no drain has re-issued it yet).
    let cancel_url = extract_link(&body, "Cancel");
    assert!(cancel_url.contains("/cancel?t="), "cancel link not found");
    let (status, page) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("cancelled") || page.contains("cancel"),
        "cancelled page not rendered"
    );

    // ONE drain: the pending confirmation AND the cancellation notice are
    // both due — the notice is asserted by subject; the confirmation
    // rides along (criterion 1 delivered through the same pass).
    let now = fixed_now();
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 2, "confirmation + cancellation notice");

    let sends = mail.recorded();
    let notices: Vec<_> = sends
        .iter()
        .filter(|m| m.subject.contains("Cancelled"))
        .collect();
    assert_eq!(notices.len(), 1, "exactly one cancellation notice");
    let msg = notices[0];
    assert_eq!(msg.to, "Alice@example.com", "visitor is the To");
    assert_eq!(msg.cc, None, "notify_email unset → visitor-only (D-24)");
    assert!(msg.html.contains("30 Minute Meeting"), "event in html");
    assert!(
        msg.html.to_lowercase().contains("cancelled"),
        "cancellation in html"
    );
    assert!(
        msg.text.to_lowercase().contains("cancelled"),
        "cancellation in text"
    );
    // PD-38: notices are link-free and attachment-free.
    assert!(
        !msg.html.contains("?t=") && !msg.text.contains("?t="),
        "notice must carry no token links"
    );
    assert!(msg.attachment.is_none(), "notice carries no attachment");

    let rows = outbox_rows(&pool, booking_id, "cancellation").await;
    assert_eq!(rows.len(), 1, "one notice row");
    assert_eq!(rows[0].status, "done");
    assert!(rows[0].sent_at.is_some(), "sent_at stamped");
}

/// D-24 / PD-41: with `[host].notify_email` set, the notice is ONE
/// message — visitor as To, host as Cc — and still ONE row / ONE send
/// (idempotency untouched: the Cc is a header, not a second outbox row).
#[tokio::test]
async fn cancellation_notice_cc_host() {
    let mut cfg = test_runtime_config();
    cfg.host.notify_email = Some("ops@example.com".to_string());
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());

    let (booking_id, body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;
    let cancel_url = extract_link(&body, "Cancel");
    let (status, _) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);

    let now = fixed_now();
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 2, "confirmation + ONE notice message");

    let sends = mail.recorded();
    let notices: Vec<_> = sends
        .iter()
        .filter(|m| m.subject.contains("Cancelled"))
        .collect();
    assert_eq!(notices.len(), 1, "ONE message — not a second row/send");
    assert_eq!(notices[0].to, "Alice@example.com");
    assert_eq!(
        notices[0].cc.as_deref(),
        Some("ops@example.com"),
        "host Cc when configured (PD-41)"
    );
    let rows = outbox_rows(&pool, booking_id, "cancellation").await;
    assert_eq!(rows.len(), 1, "ONE outbox row for the notice");
}

/// MAIL-02 + PD-36 + TM-P4-20: reschedule via token → the move
/// transaction seeds the notice AND re-times PENDING reminders in place
/// to the NEW start − offsets; a reminder that already fired (done) is
/// NEVER re-armed and NEVER re-sent; the notice is link-free /
/// attachment-free and shows the new time (old_when stays None by
/// design — the 04-02 move updates in place, the old slot is not
/// recoverable from the row).
#[tokio::test]
async fn reschedule_notice_delivered_and_reminders_retimed() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());
    let now = fixed_now();

    // Slot 2+ days out → confirmation + BOTH reminder rows seed.
    let (booking_id, body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;
    assert_eq!(
        outbox_rows(&pool, booking_id, "reminder_24h").await.len(),
        1,
        "reminder_24h seeded"
    );
    assert_eq!(
        outbox_rows(&pool, booking_id, "reminder_1h").await.len(),
        1,
        "reminder_1h seeded"
    );

    // TM-P4-20: simulate a reminder that already fired — the move must
    // not re-arm it.
    sqlx::query(
        "UPDATE email_outbox SET status = 'done', sent_at = ? \
         WHERE booking_id = ? AND kind = 'reminder_24h'",
    )
    .bind(now.format(DATETIME_FMT).to_string())
    .bind(booking_id)
    .execute(&pool)
    .await
    .expect("mark reminder done");
    let done_row = outbox_rows(&pool, booking_id, "reminder_24h").await;
    let done_retry = done_row[0].next_retry_at.clone();

    // Reschedule via the confirmation page's token to a new far slot
    // (Fri 2026-12-11 14:00 Paris = 13:00Z). No drain ran yet — the
    // page-issued token is still the live pair.
    let reschedule_url = extract_link(&body, "Reschedule");
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-11T14:00:00";
    let (status, page, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Your meeting has been rescheduled"));

    // PD-36: the PENDING reminder is re-timed IN PLACE to new start
    // (2026-12-11T13:00Z) − 1 h; the done row is untouched.
    let pending = outbox_rows(&pool, booking_id, "reminder_1h").await;
    assert_eq!(pending[0].status, "pending");
    assert_eq!(
        pending[0].next_retry_at, "2026-12-11T12:00:00",
        "reminder_1h re-timed to new_start − 1 h"
    );
    let after = outbox_rows(&pool, booking_id, "reminder_24h").await;
    assert_eq!(after[0].status, "done", "done row never re-armed");
    assert_eq!(
        after[0].next_retry_at, done_retry,
        "done row time untouched"
    );

    // Drain: confirmation + reschedule notice due; the re-timed reminder
    // (2026-12-11T12:00Z) and the done row are NOT due.
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 2, "confirmation + reschedule notice only");

    let sends = mail.recorded();
    assert!(
        sends.iter().all(|m| !m.subject.starts_with("Reminder")),
        "the fired reminder is never re-sent"
    );
    let notices: Vec<_> = sends
        .iter()
        .filter(|m| m.subject.contains("Rescheduled"))
        .collect();
    assert_eq!(notices.len(), 1, "exactly one reschedule notice");
    let msg = notices[0];
    assert_eq!(msg.to, "Alice@example.com");
    assert_eq!(msg.cc, None, "notify_email unset → visitor-only");
    assert!(msg.text.contains("New time:"), "new-time line in text");
    assert!(msg.text.contains("14:00"), "new slot in text");
    assert!(msg.html.contains("14:00"), "new slot in html");
    assert!(
        !msg.html.contains("?t=") && !msg.text.contains("?t="),
        "notice must carry no token links"
    );
    assert!(msg.attachment.is_none(), "notice carries no attachment");

    let rows = outbox_rows(&pool, booking_id, "reschedule").await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "done");
}

/// The 04-02 double-POST Used-state flow: the rejected second POST seeds
/// NOTHING — exactly ONE reschedule notice row and ONE delivered notice
/// (the token arbiter rejects before the move, the move seeds once).
#[tokio::test]
async fn reschedule_then_double_post_no_second_notice() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());

    let (booking_id, body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-11T14:00:00";
    let (status, _, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK, "first POST moves");
    let (status, second, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        second.contains("already been used"),
        "second POST → Used state"
    );

    let now = fixed_now();
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 2, "confirmation + exactly one notice");

    let sends = mail.recorded();
    assert_eq!(
        sends
            .iter()
            .filter(|m| m.subject.contains("Rescheduled"))
            .count(),
        1,
        "exactly ONE reschedule notice delivered"
    );
    let rows = outbox_rows(&pool, booking_id, "reschedule").await;
    assert_eq!(rows.len(), 1, "the rejected POST seeded no row");
    assert_eq!(rows[0].status, "done");
}

/// PD-39 seed-time enforcement at the notice layer: a disabled kind
/// produces NO row and NO send — while the move still re-times pending
/// reminders (the PD-36 UPDATE is move hygiene, not a seed; TM-P4-20).
#[tokio::test]
async fn disabled_kinds_no_delivery() {
    let mut cfg = test_runtime_config();
    cfg.email.cancellation.enabled = false;
    cfg.email.reschedule.enabled = false;
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());

    // Cancellation disabled: the cancel still flips, but seeds NOTHING.
    let (cancel_id, body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;
    let cancel_url = extract_link(&body, "Cancel");
    let (status, _) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        outbox_rows(&pool, cancel_id, "cancellation")
            .await
            .is_empty(),
        "disabled kind → no row"
    );

    // Reschedule disabled: the move still happens (and still re-times the
    // pending reminder — 2026-12-14T14:00 Paris = 13:00Z → −1 h = 12:00Z),
    // but seeds NOTHING.
    let (move_id, body2) = book_and_confirm(&app, "2026-12-10T10:00:00", "Bob").await;
    let reschedule_url = extract_link(&body2, "Reschedule");
    let form = "name=Bob&email=Bob@example.com&slot=2026-12-14T14:00:00";
    let (status, _, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        outbox_rows(&pool, move_id, "reschedule").await.is_empty(),
        "disabled kind → no row"
    );
    let retimed = outbox_rows(&pool, move_id, "reminder_1h").await;
    assert_eq!(
        retimed[0].next_retry_at, "2026-12-14T12:00:00",
        "reminder re-timing is not gated by the notice flag"
    );

    // Drain: only the two confirmations deliver.
    let now = fixed_now();
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 2, "confirmations only");
    let sends = mail.recorded();
    assert!(
        sends
            .iter()
            .all(|m| !m.subject.contains("Cancelled") && !m.subject.contains("Rescheduled")),
        "no disabled-kind send"
    );
}

/// ROADMAP criterion 1 — the phase headline: book → drain → confirmation
/// email carrying the .ics attachment AND the live tokenized links
/// (base_url + `?t=` params). The emailed cancel link is then driven
/// through the real router to prove it is LIVE end-to-end.
#[tokio::test]
async fn confirmation_e2e_phase_close() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let pool = store.pool().clone();
    let mail = fake_transport();
    let app = router_with_mail(Arc::new(store.clone()), Arc::new(cfg.clone()), mail.clone());

    let (booking_id, _body) = book_and_confirm(&app, "2026-12-09T10:00:00", "Alice").await;
    let now = fixed_now();
    let report = drain_once(&pool, &*mail, &cfg, now, DRAIN_LIMIT)
        .await
        .expect("drain pass");
    assert_eq!(report.sent, 1, "the confirmation is the only due email");

    let sends = mail.recorded();
    assert_eq!(sends.len(), 1);
    let msg = &sends[0];
    assert_eq!(msg.to, "Alice@example.com");
    assert_eq!(msg.cc, None, "confirmation is visitor-only (D-24)");
    assert!(msg.subject.contains("Your booking"));

    // The .ics attachment (criterion 1).
    let (filename, bytes) = msg.attachment.clone().expect(".ics attached");
    assert!(filename.ends_with(".ics"), "ics filename: {filename}");
    assert!(
        String::from_utf8_lossy(&bytes).starts_with("BEGIN:VCALENDAR"),
        "ics content"
    );

    // Live tokenized links — absolute, base_url-prefixed, ?t= params.
    let base = cfg.server.base_url.trim_end_matches('/').to_string();
    assert!(
        msg.html.contains(&format!(
            "{base}/h/host/30min/book/{booking_id}/reschedule?t="
        )),
        "reschedule link in html"
    );
    assert!(
        msg.html
            .contains(&format!("{base}/h/host/30min/book/{booking_id}/cancel?t=")),
        "cancel link in html"
    );
    assert!(
        msg.text.contains("/reschedule?t=") && msg.text.contains("/cancel?t="),
        "links in text part"
    );

    // The emailed cancel link is LIVE: drive it through the real router.
    let url = href_containing(&msg.html, "/cancel?t=");
    let path = url
        .strip_prefix(base.as_str())
        .expect("emailed link sits under base_url");
    let (status, page) = get(&app, path).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("cancelled") || page.contains("cancel"),
        "emailed cancel link cancels"
    );
}
