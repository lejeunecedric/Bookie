//! Admin design-system regression tests (polish pass 261219-29a).
//!
//! Written TDD-first against the admin shell contract: CSS isolation between
//! the public booking UI and the admin workspace, shell navigation with a
//! meaningful current-page state, and authenticated behavior. Each assertion
//! was observed RED before the shell, stylesheet and view changes existed.

mod common;

use axum::http::StatusCode;
use bookie::db::Store;
use common::*;

/// Every authenticated admin destination and the nav href that must carry
/// `aria-current="page"` on that page.
const ADMIN_PAGES: &[(&str, &str)] = &[
    ("/admin", "/admin"),
    ("/admin/event_types", "/admin/event_types"),
    ("/admin/availability", "/admin/availability"),
    ("/admin/calendars", "/admin/calendars"),
    ("/admin/smtp", "/admin/smtp"),
    ("/admin/templates", "/admin/templates"),
    ("/admin/branding", "/admin/branding"),
    ("/admin/bookings", "/admin/bookings"),
    ("/admin/troubleshoot", "/admin/troubleshoot"),
];

/// All nine destinations the shell navigation must link.
const NAV_HREFS: &[&str] = &[
    "/admin",
    "/admin/event_types",
    "/admin/availability",
    "/admin/calendars",
    "/admin/smtp",
    "/admin/templates",
    "/admin/branding",
    "/admin/bookings",
    "/admin/troubleshoot",
];

async fn authed_app() -> (axum::Router, String) {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    (app, cookie)
}

// ---------------------------------------------------------------------------
// CSS isolation: two stylesheet systems that never mix
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_pages_load_only_the_admin_stylesheet() {
    let (app, cookie) = authed_app().await;
    for (path, _) in ADMIN_PAGES {
        let page = admin_request(&app, "GET", path, None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "GET {path}");
        assert!(
            page.body.contains("href=\"/static/css/admin.css\""),
            "{path} must load the dedicated admin stylesheet"
        );
        assert!(
            !page.body.contains("/static/css/app.css"),
            "{path} must not load the public stylesheet"
        );
        assert!(
            !page.body.contains("htmx.min.js"),
            "{path} has no htmx hooks; the admin shell stays script-free"
        );
        assert!(
            page.body.contains("<body class=\"admin\">"),
            "{path} must render inside the admin shell body class"
        );
    }
}

#[tokio::test]
async fn public_booking_page_never_loads_admin_assets() {
    let cfg = test_runtime_config();
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("href=\"/static/css/app.css\""), "public css");
    assert!(
        body.contains("src=\"/static/js/htmx.min.js\""),
        "public htmx"
    );
    assert!(
        !body.contains("admin.css"),
        "public booking page must never reference the admin stylesheet"
    );
    assert!(
        !body.contains("<body class=\"admin\">"),
        "public booking page must not render the admin shell"
    );
}

#[tokio::test]
async fn admin_css_is_served_as_a_fixed_route_and_stays_isolated() {
    let cfg = test_runtime_config();
    let app = router_for(memory_store_seeded(&cfg).await, cfg);

    let (status, headers, body) = get_with_headers(&app, "/static/css/admin.css", &[]).await;
    assert_eq!(status, StatusCode::OK, "admin.css served");
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(
        content_type.starts_with("text/css"),
        "admin.css content-type, got {content_type}"
    );
    assert!(
        body.contains(".admin"),
        "admin.css rules are scoped under the .admin body class"
    );

    // The pre-existing fixed routes keep working; unknown keys still 404
    // (TM-P1-04 exact-key contract, now three routes).
    let (status, _) = get(&app, "/static/css/app.css").await;
    assert_eq!(status, StatusCode::OK, "app.css still served");
    let (status, _) = get(&app, "/static/js/htmx.min.js").await;
    assert_eq!(status, StatusCode::OK, "htmx still served");
    let (status, _) = get(&app, "/static/css/evil.css").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // On-disk budget + dark mode contract for the dedicated stylesheet.
    let css = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/static/css/admin.css"))
        .expect("admin.css exists on disk");
    assert!(
        css.len() < 20480,
        "admin.css budget: < 20 KB uncompressed, got {} bytes",
        css.len()
    );
    assert!(
        css.contains("prefers-color-scheme: dark"),
        "admin.css needs a dark theme block"
    );
}

// ---------------------------------------------------------------------------
// Shell navigation and current-page state
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_admin_page_links_all_sections_and_marks_only_its_own_current() {
    let (app, cookie) = authed_app().await;
    for (path, current_href) in ADMIN_PAGES {
        let page = admin_request(&app, "GET", path, None, Some(&cookie)).await;
        assert_eq!(page.status, StatusCode::OK, "GET {path}");

        for href in NAV_HREFS {
            assert!(
                page.body.contains(&format!("href=\"{href}\"")),
                "{path} nav missing link to {href}"
            );
        }
        // Desktop bar + mobile disclosure both mark the current page.
        let marked = page.body.matches("aria-current=\"page\"").count();
        assert_eq!(
            marked, 2,
            "{path} must mark exactly its own section current in both navs"
        );
        assert!(
            page.body
                .contains(&format!("href=\"{current_href}\" aria-current=\"page\"")),
            "{path} must mark {current_href} as the current page"
        );
        // The logout form stays CSRF-protected inside the shell.
        assert!(
            page.body.contains("action=\"/admin/logout\""),
            "{path} shell carries the logout form"
        );
        assert!(
            page.body.contains("name=\"csrf\""),
            "{path} logout form carries the CSRF hidden input"
        );
    }
}

#[tokio::test]
async fn login_page_renders_the_shell_without_authenticated_navigation() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let page = admin_request(&app, "GET", "/admin/login", None, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("href=\"/static/css/admin.css\""),
        "login uses the admin stylesheet"
    );
    assert!(
        !page.body.contains("/static/css/app.css"),
        "login must not load the public stylesheet"
    );
    assert!(
        !page.body.contains("action=\"/admin/logout\""),
        "login page shows no logout form"
    );
    assert!(
        !page.body.contains("aria-current"),
        "login page marks no current section"
    );
    for href in NAV_HREFS {
        assert!(
            !page.body.contains(&format!("href=\"{href}\"")),
            "login page must not link authenticated section {href}"
        );
    }
    assert!(page.body.contains("name=\"password\""), "login form intact");
}

#[tokio::test]
async fn mobile_navigation_is_a_labeled_keyboard_accessible_disclosure() {
    let (app, cookie) = authed_app().await;
    let page = admin_request(&app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    // Native <details>/<summary> disclosure: keyboard-operable with no JS.
    assert!(
        page.body.contains("<details class=\"admin-menu\">"),
        "mobile nav is a details disclosure"
    );
    assert!(
        page.body.contains("<summary class=\"admin-menu-toggle\">"),
        "disclosure carries a labeled summary toggle"
    );
    assert!(page.body.contains(">Menu<"), "toggle is labeled Menu");
    // Both navs share the accessible name.
    assert_eq!(
        page.body.matches("aria-label=\"Host dashboard\"").count(),
        2,
        "desktop and mobile navs are both labeled"
    );
}

// ---------------------------------------------------------------------------
// Authenticated behavior
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unauthenticated_admin_get_redirects_to_the_shell_login() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let anonymous = admin_request(&app, "GET", "/admin/bookings", None, None).await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(
        anonymous.headers.get("location").unwrap(),
        "/admin/login",
        "anonymous admin GET redirects to login"
    );
    let login = admin_request(&app, "GET", "/admin/login", None, None).await;
    assert_eq!(login.status, StatusCode::OK);
    assert!(
        login.body.contains("href=\"/static/css/admin.css\""),
        "redirect target renders the admin shell"
    );
}

#[tokio::test]
async fn cancel_confirmation_marks_bookings_current_and_keeps_its_form_contract() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let booking_id = seed_booking(&store, "Alice").await;

    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let page = admin_request(
        &app,
        "GET",
        &format!("/admin/bookings/{booking_id}/cancel"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("href=\"/admin/bookings\" aria-current=\"page\""),
        "cancel confirmation belongs to the Bookings section"
    );
    assert!(page.body.contains("Cancel booking"), "heading copy");
    assert!(page.body.contains("method=\"post\""), "POST form");
    assert!(page.body.contains("name=\"csrf\""), "CSRF hidden input");
    assert!(
        page.body
            .contains(&format!("action=\"/admin/bookings/{booking_id}/cancel\"")),
        "form action unchanged"
    );
    assert!(
        page.body.contains("href=\"/static/css/admin.css\""),
        "rendered inside the admin shell"
    );
}

/// Test-only fixture: one booking row, same shape dashboard_bookings.rs seeds.
async fn seed_booking(store: &Store, attendee_name: &str) -> i64 {
    let (event_id,): (i64,) = sqlx::query_as("SELECT id FROM event_types WHERE slug = '30min'")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as(
        "INSERT INTO bookings (event_type_id, local_start, local_end, zone_id, utc_start, utc_end, attendee_name, attendee_email) \
         VALUES (?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'Europe/Paris', \
         '2026-12-07T08:00:00Z', '2026-12-07T08:30:00Z', ?, 'alice@example.com') \
         RETURNING id",
    )
    .bind(event_id)
    .bind(attendee_name)
    .fetch_one(store.pool())
    .await
    .unwrap();
    booking_id
}
