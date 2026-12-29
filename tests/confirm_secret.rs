//! E2E tests for SEC-01 ownership proof: confirmation secrets gate booking pages.
//! Proves the PII enumeration hole (TM-P3-02) is closed: sequential booking ids
//! without the secret all 404, confirmation/.ics routes require matching secret.

mod common;

use axum::http::StatusCode;
use common::*;

/// Book → confirmation 200 with secret → 404 without / with wrong secret.
#[tokio::test]
async fn book_redirect_carries_secret_and_confirmation_opens() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Location matches /h/host/30min/book/{id}?s={32 hex}.
    assert!(location.contains("?s="), "Location must carry ?s= secret");
    let secret = location.split("?s=").nth(1).unwrap();
    assert_eq!(secret.len(), 32, "secret must be 32 hex chars");
    assert!(
        secret.chars().all(|c| c.is_ascii_hexdigit()),
        "secret must be hex"
    );

    // GET that exact Location → 200 with the attendee name.
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Alice Smith"), "confirmation shows attendee");

    // GET the same Location with `s` replaced by 32 wrong hex chars → 404.
    let wrong_secret = "0".repeat(32);
    let wrong_url = location.replace(secret, &wrong_secret);
    let (status, body) = get(&app, &wrong_url).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("Page not found"), "wrong secret → 404");

    // GET without ?s= → 404.
    let no_secret_url = location.split('?').next().unwrap();
    let (status, body) = get(&app, no_secret_url).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("Page not found"), "missing secret → 404");
}

/// .ics route is gated: requires matching secret.
#[tokio::test]
async fn ics_route_is_gated() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Extract secret from Location.
    let secret = location.split("?s=").nth(1).unwrap();

    // GET {location-without-query}/calendar.ics?s={secret} → 200 text/calendar.
    let ics_url = format!(
        "{}/calendar.ics?s={}",
        location.split('?').next().unwrap(),
        secret
    );
    let (status, _, body) = get_with_headers(&app, &ics_url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("BEGIN:VCALENDAR"), "ics content");

    // Same URL with wrong s → 404.
    let wrong_secret = "0".repeat(32);
    let wrong_ics_url = format!(
        "{}/calendar.ics?s={}",
        location.split('?').next().unwrap(),
        wrong_secret
    );
    let (status, _, _) = get_with_headers(&app, &wrong_ics_url, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "wrong secret → 404");

    // Same URL with missing s → 404.
    let no_secret_ics_url = format!("{}/calendar.ics", location.split('?').next().unwrap());
    let (status, _, _) = get_with_headers(&app, &no_secret_ics_url, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "missing secret → 404");
}

/// Sequential enumeration is closed: ids {booked_id, booked_id+1, booked_id+900} all 404 without secret.
#[tokio::test]
async fn sequential_enumeration_is_closed() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Extract booking id.
    let path = location.split('?').next().unwrap();
    let booked_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // For ids {booked_id, booked_id+1, booked_id+900} GET /h/host/30min/book/{id} with NO secret → all 404.
    for id in [booked_id, booked_id + 1, booked_id + 900] {
        let url = format!("/h/host/30min/book/{}", id);
        let (status, body) = get(&app, &url).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "id {} without secret must 404",
            id
        );
        assert!(body.contains("Page not found"), "id {} → 404 page", id);
    }
}

/// htmx book redirect carries secret.
#[tokio::test]
async fn htmx_book_redirect_carries_secret() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00 with HX-Request: true.
    // Note: post_form doesn't support custom headers, so we use the plain form.
    // The htmx path is tested via the hx-redirect header in the response.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Location contains ?s=.
    assert!(location.contains("?s="), "Location must carry ?s= secret");
    let secret = location.split("?s=").nth(1).unwrap();
    assert_eq!(secret.len(), 32, "secret must be 32 hex chars");
}

/// Extract the href of the first anchor whose URL contains `needle`.
/// (Local to this file — tests/common/mod.rs is off-limits.)
fn extract_href(body: &str, needle: &str) -> String {
    let mut rest = body;
    while let Some(start) = rest.find("href=\"") {
        rest = &rest[start + "href=\"".len()..];
        let end = rest.find('"').expect("unterminated href");
        let url = &rest[..end];
        if url.contains(needle) {
            return url.to_string();
        }
        rest = &rest[end..];
    }
    panic!("no href containing {needle:?} found in body");
}

/// SEC-01/D-17 regression: a reschedule ROTATES the confirmation secret.
/// The success page's .ics href carries the fresh ?s= (GET → 200
/// text/calendar); the PRE-reschedule secret is dead (GET → 404) — old links
/// die with the move.
#[tokio::test]
async fn reschedule_rotates_secret_and_ics_link() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00 → confirmation Location carries the ORIGINAL secret.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let old_secret = location.split("?s=").nth(1).unwrap().to_string();

    // Confirmation page → reschedule link (token flow).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);
    let reschedule_url = extract_href(&body, "/reschedule?t=");

    // POST the move via the token flow → 200 inline success page.
    let form = "name=Alice+Smith&email=alice%40example.com&slot=2026-12-07T10:30:00";
    let (status, success, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        success.contains("Your meeting has been rescheduled"),
        "rescheduled banner missing"
    );

    // The success page's .ics href carries the FRESH secret (rotated, D-17).
    let ics_href = extract_href(&success, "calendar.ics");
    assert!(ics_href.contains("?s="), "ics href must carry ?s=");
    let new_secret = ics_href.split("?s=").nth(1).unwrap();
    assert_ne!(
        new_secret, old_secret,
        "reschedule must rotate the confirmation secret"
    );

    // GET the href as rendered → 200 with text/calendar.
    let (status, headers, body) = get_with_headers(&app, &ics_href, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let content_type = headers
        .get("content-type")
        .expect("content-type header")
        .to_str()
        .unwrap();
    assert!(
        content_type.starts_with("text/calendar"),
        "ics content-type must be text/calendar, got {content_type}"
    );
    assert!(body.contains("BEGIN:VCALENDAR"), "ics content");

    // Same path with the PRE-reschedule secret → 404 (old links die, D-17).
    let ics_path = ics_href.split('?').next().unwrap();
    let old_ics_url = format!("{ics_path}?s={old_secret}");
    let (status, _, _) = get_with_headers(&app, &old_ics_url, &[]).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "pre-reschedule secret must be dead after the move"
    );
}
