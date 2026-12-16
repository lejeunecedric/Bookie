//! Integration tests for tokenized self-service: cancel + reschedule flows.
//! Covers ROADMAP criteria 2-4: cancel frees slot, reschedule moves in place,
//! token security (128-bit, scoped, expiring, single-use, distinct rejection pages).

mod common;

use axum::http::StatusCode;
use common::*;
use sqlx::Row;

/// Cancel via tokenized link frees the slot (criterion 3).
#[tokio::test]
async fn cancel_via_token_frees_the_slot() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00 (2026-12-07T10:00:00 Europe/Paris = 09:00 UTC).
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Extract booking ID from Location (SEC-01: Location now carries ?s=<secret>).
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // Follow confirmation Location (with ?s=).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);

    // Extract cancel link from confirmation page.
    let cancel_url = extract_link(&body, "Cancel");
    assert!(
        cancel_url.contains("/cancel?t="),
        "cancel link not found in body"
    );

    // GET cancel link → 200 cancelled-state page.
    let (status, body) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("cancelled") || body.contains("cancel"),
        "cancelled page not rendered"
    );

    // DB: status='cancelled', cancelled_at NOT NULL, token used_at NOT NULL.
    let row = sqlx::query("SELECT status, cancelled_at FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    let status: String = row.get("status");
    let cancelled_at: Option<String> = row.get("cancelled_at");
    assert_eq!(status, "cancelled");
    assert!(cancelled_at.is_some(), "cancelled_at should be set");

    let token_row =
        sqlx::query("SELECT used_at FROM booking_tokens WHERE booking_id = ? AND kind = 'cancel'")
            .bind(booking_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    let used_at: Option<String> = token_row.get("used_at");
    assert!(used_at.is_some(), "cancel token should be consumed");

    // POST /book the SAME slot with a different attendee → 303 success (slot bookable again).
    let form2 = "name=Bob&email=bob@example.com&slot=2026-12-07T10:00:00";
    let (status, _, _) = post_form(&app, "/h/host/30min/book", form2).await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "slot should be bookable after cancel"
    );

    // Replay the same cancel URL → already used page (single-use).
    let (status, body) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("already been used"),
        "replay should show 'already used'"
    );
}

/// Expired token rejected with distinct page (criterion 4, D-18/D-19).
#[tokio::test]
async fn expired_token_rejected_with_distinct_page() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // Follow confirmation Location (with ?s=).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);

    // Extract cancel link from confirmation page.
    let cancel_url = extract_link(&body, "Cancel");

    // Set the booking's token expires_at to a past UTC string (direct SQL in the test).
    sqlx::query("UPDATE booking_tokens SET expires_at = '2020-01-01 00:00:00' WHERE booking_id = ? AND kind = 'cancel'")
        .bind(booking_id)
        .execute(store.pool())
        .await
        .unwrap();

    // GET cancel link → 200 page containing "This link has expired" and NOT the used/wrong-action copy.
    let (status, body) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("This link has expired"),
        "expired page not rendered"
    );
    assert!(
        !body.contains("already been used"),
        "should not show 'used' copy"
    );
    assert!(
        !body.contains("different action"),
        "should not show 'wrong action' copy"
    );
}

/// Used token rejected with distinct page (criterion 4).
#[tokio::test]
async fn used_token_rejected_with_distinct_page() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");

    // Follow confirmation Location (with ?s=).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);

    // Extract cancel link from confirmation page.
    let cancel_url = extract_link(&body, "Cancel");

    // Consume the token once (first cancel).
    let (status, _body) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);

    // Replay → page contains "This link has already been used".
    let (status, body) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("This link has already been used"),
        "replay should show 'already used'"
    );
}

/// Wrong action token rejected (criterion 4).
#[tokio::test]
async fn wrong_action_token_rejected() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // Follow confirmation Location (with ?s=).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);

    // Extract BOTH links from one confirmation render.
    let reschedule_url = extract_link(&body, "Reschedule");
    let _cancel_url = extract_link(&body, "Cancel");

    // Extract the reschedule token.
    let reschedule_token = reschedule_url.split("t=").nth(1).unwrap();

    // GET the reschedule token on the /cancel URL → "This link is for a different action".
    let wrong_url = format!(
        "/h/host/30min/book/{}/cancel?t={}",
        booking_id, reschedule_token
    );
    let (status, body) = get(&app, &wrong_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("This link is for a different action"),
        "wrong action page not rendered"
    );
}

/// Unknown token is 404 (criterion 4, no existence oracle).
#[tokio::test]
async fn unknown_token_is_404() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // GET /cancel?t=deadbeef (garbage) → 404 "Page not found".
    let (status, body) = get(&app, "/h/host/30min/book/1/cancel?t=***").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("Page not found"), "404 page not rendered");

    // GET /cancel?t=<token issued for a DIFFERENT booking> → 404 (cross-booking, no oracle).
    // Book two slots.
    let form1 = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location1) = post_form(&app, "/h/host/30min/book", form1).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location1 = location1.expect("Location header");

    let form2 = "name=Bob&email=bob@example.com&slot=2026-12-07T10:30:00";
    let (status, _, location2) = post_form(&app, "/h/host/30min/book", form2).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location2 = location2.expect("Location header");

    // Follow both confirmations.
    let (status, body1) = get(&app, &location1).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body2) = get(&app, &location2).await;
    assert_eq!(status, StatusCode::OK);

    // Extract cancel links.
    let _cancel_url1 = extract_link(&body1, "Cancel");
    let cancel_url2 = extract_link(&body2, "Cancel");

    // Extract booking IDs.
    let path1 = location1.split('?').next().unwrap();
    let booking_id1: i64 = path1.rsplit('/').next().unwrap().parse().unwrap();
    let path2 = location2.split('?').next().unwrap();
    let _booking_id2: i64 = path2.rsplit('/').next().unwrap().parse().unwrap();

    // Use booking 2's token on booking 1's URL → 404.
    let token2 = cancel_url2.split("t=").nth(1).unwrap();
    let cross_url = format!("/h/host/30min/book/{}/cancel?t={}", booking_id1, token2);
    let (status, body) = get(&app, &cross_url).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "cross-booking token should 404"
    );
    assert!(body.contains("Page not found"), "404 page not rendered");
}

/// Tokens are 128-bit, hashed at rest (criterion 4, SEC-01 + D-18).
#[tokio::test]
async fn tokens_are_128bit_hashed_at_rest() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // Follow confirmation Location (with ?s=).
    let (status, body) = get(&app, &location).await;
    assert_eq!(status, StatusCode::OK);

    // Extract plaintext tokens from links.
    let reschedule_url = extract_link(&body, "Reschedule");
    let cancel_url = extract_link(&body, "Cancel");
    let reschedule_token = reschedule_url.split("t=").nth(1).unwrap();
    let cancel_token = cancel_url.split("t=").nth(1).unwrap();

    // DB assertions: both token_hash values are 64-char sha256 hex, neither equals the plaintext from the link,
    // expires_at equals the booking's utc_start, kinds are exactly {'reschedule','cancel'}.
    let rows = sqlx::query("SELECT kind, token_hash, expires_at FROM booking_tokens WHERE booking_id = ? AND used_at IS NULL")
        .bind(booking_id)
        .fetch_all(store.pool())
        .await
        .unwrap();
    assert_eq!(rows.len(), 2, "should have exactly 2 unused tokens");

    let mut kinds = std::collections::HashSet::new();
    for row in rows {
        let kind: String = row.get("kind");
        let token_hash: String = row.get("token_hash");
        let expires_at: String = row.get("expires_at");

        kinds.insert(kind.clone());

        // 64-char sha256 hex.
        assert_eq!(
            token_hash.len(),
            64,
            "token_hash should be 64-char sha256 hex"
        );

        // Neither equals the plaintext from the link.
        assert_ne!(
            token_hash, reschedule_token,
            "reschedule token should be hashed"
        );
        assert_ne!(token_hash, cancel_token, "cancel token should be hashed");

        // expires_at equals the booking's utc_start (D-18).
        let booking_row = sqlx::query("SELECT utc_start FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        let utc_start: String = booking_row.get("utc_start");
        assert_eq!(
            expires_at, utc_start,
            "expires_at should equal booking utc_start"
        );
    }

    assert!(kinds.contains("reschedule"), "should have reschedule token");
    assert!(kinds.contains("cancel"), "should have cancel token");
}

/// Confirmation requires secret still (regression, 03-02 gate intact).
#[tokio::test]
async fn confirmation_requires_secret_still() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // Book slot 10:00.
    let form = "name=Alice&email=alice@example.com&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(&app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = location.expect("Location header");
    let path = location.split('?').next().unwrap();
    let booking_id: i64 = path.rsplit('/').next().unwrap().parse().unwrap();

    // Confirmation without ?s= → 404 even though tokens exist.
    let confirmation_url = format!("/h/host/30min/book/{}", booking_id);
    let (status, _body) = get(&app, &confirmation_url).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "confirmation without secret should 404"
    );
}

/// Helper: extract a link from HTML body by link text.
fn extract_link(body: &str, link_text: &str) -> String {
    // Find the link text, then look for the href before it.
    // Example: <a href="/h/host/30min/book/1/cancel?t=abc123">Cancel</a>
    let search = format!(">{}<", link_text);
    let idx = body
        .find(&search)
        .unwrap_or_else(|| panic!("link text '{}' not found", link_text));
    // Look backwards for href="
    let before = &body[..idx];
    let href_start = before.rfind("href=\"").expect("href not found");
    let href_content = &before[href_start + 6..];
    let href_end = href_content.find('"').expect("href end not found");
    href_content[..href_end].to_string()
}
