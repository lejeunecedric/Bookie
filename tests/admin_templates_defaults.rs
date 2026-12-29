//! Quick lot 261225-7k2 (GSD quick): make the embedded default email
//! templates visible and individually reusable from /admin/templates,
//! without ever overwriting stored customizations implicitly.
//!
//! TDD-first: this suite was written BEFORE the implementation. It encodes
//! the lot contract:
//! - every kind exposes a default body in the dashboard override placeholder
//!   vocabulary that passes `validate_override` (so it can be saved verbatim);
//! - GET /admin/templates shows each embedded default plus a per-kind
//!   "load default into editor" link, and writes nothing;
//! - GET /admin/templates/{kind}/use-default pre-fills that kind's editor
//!   with the default and NEVER touches a stored customization;
//! - saving the default body round-trips through the unchanged override
//!   priority (SQLite override shadows the embedded template), and the
//!   existing per-kind delete still restores the embedded fallback.
//!
//! Auth (session redirect) and CSRF (on the save/delete POSTs) are asserted
//! here where this lot adds surface; the pre-existing suites keep covering
//! the rest. Fallback/priority code in `email::render` is untouched.
//!
//! NOTE: compilation is forbidden on this host (dev-machine directive); this
//! suite has NOT been executed here. See
//! .planning/quick/261225-7k2-admin-templates-embedded-defaults/SUMMARY.md.

mod common;

use axum::http::StatusCode;
use bookie::db::models;
use bookie::email::render::{
    RenderKind, build_context, default_override_body, render_email, validate_override,
};
use common::*;

const ALL_KINDS: [RenderKind; 5] = [
    RenderKind::Confirmation,
    RenderKind::Reminder24h,
    RenderKind::Reminder1h,
    RenderKind::Cancellation,
    RenderKind::Reschedule,
];

#[test]
fn default_bodies_are_valid_overrides_and_mirror_the_embedded_templates() {
    for kind in ALL_KINDS {
        let body = default_override_body(kind);
        assert!(
            validate_override(body).is_ok(),
            "{} default must be saveable verbatim as an override",
            kind.as_str()
        );
        assert!(
            body.contains("{{ attendee_name }}"),
            "{} default greets the attendee",
            kind.as_str()
        );
    }
    // The two reminder kinds share one default, like the embedded template.
    assert_eq!(
        default_override_body(RenderKind::Reminder24h),
        default_override_body(RenderKind::Reminder1h)
    );
    // Marker parity with templates/email/*.html so the shown default cannot
    // silently drift from what Bookie actually sends.
    assert!(default_override_body(RenderKind::Confirmation).contains("You're booked!"));
    assert!(default_override_body(RenderKind::Confirmation).contains("{{ reschedule_url }}"));
    assert!(default_override_body(RenderKind::Confirmation).contains("{{ cancel_url }}"));
    assert!(default_override_body(RenderKind::Reminder24h).contains("{{ countdown }}"));
    assert!(
        default_override_body(RenderKind::Cancellation).contains("No further action is needed.")
    );
    assert!(default_override_body(RenderKind::Reschedule).contains("{{ new_when }}"));
}

#[tokio::test]
async fn templates_page_shows_every_embedded_default_without_writing_anything() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    let page = admin_request(&app, "GET", "/admin/templates", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    for kind in ALL_KINDS {
        assert!(
            page.body.contains(&format!(
                "href=\"/admin/templates/{}/use-default\"",
                kind.as_str()
            )),
            "missing per-kind load-default link for {}",
            kind.as_str()
        );
    }
    // The default sources are visible on the page. Placeholder braces are
    // not HTML-escaped, so they survive askama interpolation verbatim.
    assert!(page.body.contains("{{ attendee_name }}"));
    assert!(page.body.contains("{{ countdown }}"));
    assert!(page.body.contains("{{ new_when }}"));
    // A plain GET must never persist anything.
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM email_templates")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn use_default_prefills_the_editor_without_overwriting_stored_customizations() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let custom = "<p>CUSTOM {{ attendee_name }}</p>";
    sqlx::query("INSERT INTO email_templates (kind, body) VALUES ('confirmation', ?)")
        .bind(custom)
        .execute(store.pool())
        .await
        .unwrap();

    // The new GET stays behind the same auth layer as the rest of the admin.
    let anonymous = admin_request(
        &app,
        "GET",
        "/admin/templates/confirmation/use-default",
        None,
        None,
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");

    // Unknown kinds stay 404, like the edit/delete routes.
    let unknown = admin_request(
        &app,
        "GET",
        "/admin/templates/nope/use-default",
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    let page = admin_request(
        &app,
        "GET",
        "/admin/templates/confirmation/use-default",
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Nothing is saved until you click"),
        "prefill notice copy; body:\n{}",
        page.body
    );
    // The stored customization is still intact in the database...
    let (saved,): (String,) =
        sqlx::query_as("SELECT body FROM email_templates WHERE kind = 'confirmation'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(saved, custom);
    // ...and the plain page still edits the customization, not the default.
    let plain = admin_request(&app, "GET", "/admin/templates", None, Some(&cookie)).await;
    assert_eq!(plain.status, StatusCode::OK);
    assert!(plain.body.contains("CUSTOM"));
}

#[tokio::test]
async fn saving_the_default_body_roundtrips_through_priority_and_delete_restores_fallback() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg.clone());
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;

    // Save the shown default verbatim as the confirmation override.
    let default_body = default_override_body(RenderKind::Confirmation);
    let response = admin_request(
        &app,
        "POST",
        "/admin/templates/confirmation/edit",
        Some(&format!("csrf={csrf}&body={}", urlencoding(default_body))),
        Some(&cookie),
    )
    .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);

    let event = models::event_type_by_slug(store.pool(), "30min")
        .await
        .unwrap()
        .unwrap();
    let booking = models::insert_booking(
        store.pool(),
        event.id,
        "2026-12-07T09:00:00",
        "2026-12-07T09:30:00",
        "Europe/Paris",
        "2026-12-07T08:00:00",
        "2026-12-07T08:30:00",
        "Alice",
        "alice@example.com",
        "[]",
        "",
        None,
        &models::sha256_hex("secret"),
    )
    .await
    .unwrap();

    // The saved default shadows the embedded template (priority unchanged)
    // and its placeholders substitute real context values.
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .unwrap();
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).unwrap();
    assert!(email.html.contains("Hi Alice, your meeting is confirmed"));
    assert!(!email.html.contains("{{ attendee_name }}"));

    // The existing per-kind delete still restores the embedded fallback.
    let deleted = admin_request(
        &app,
        "POST",
        "/admin/templates/confirmation/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER);
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM email_templates WHERE kind = 'confirmation'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(count, 0);
    let ctx = build_context(
        store.pool(),
        &booking,
        &event,
        &cfg,
        RenderKind::Confirmation,
    )
    .await
    .unwrap();
    let email = render_email(RenderKind::Confirmation, &ctx, &cfg).unwrap();
    assert!(email.html.contains("You're booked"));
}

/// Same percent-encoding helper as tests/dashboard_crud.rs (test crates do
/// not share private fns).
fn urlencoding(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
