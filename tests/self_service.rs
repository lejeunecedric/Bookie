//! Integration tests for tokenized self-service: cancel + reschedule flows.
//! Covers ROADMAP criteria 2-4: cancel frees slot, reschedule moves in place,
//! token security (128-bit, scoped, expiring, single-use, distinct rejection pages).

mod common;

use axum::Router;
use axum::http::StatusCode;
use bookie::config::resolve;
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

/// Helper: book a slot through the real handler and follow the confirmation
/// Location. Returns (booking_id, confirmation body) — the shared setup for
/// the reschedule suite (local to this file; tests/common/mod.rs is off-limits).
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

/// BOOK-04/D-17 happy path: confirmation reschedule link → picker → POST
/// moves the booking IN PLACE (same id, new slot, fresh pair); the old slot
/// is re-bookable and the old link is dead (PD-29 Used state on replay).
#[tokio::test]
async fn reschedule_moves_booking_in_place() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    assert!(
        reschedule_url.contains("/reschedule?t="),
        "reschedule link not found in confirmation"
    );

    // GET picker → 200 with the event's other slots + the full-path action.
    let (status, picker) = get(&app, &reschedule_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        picker.contains("2026-12-07T10:30:00"),
        "picker should offer the 10:30 slot"
    );
    let token = reschedule_url.split("?t=").nth(1).unwrap();
    let expected_action = format!("/h/host/30min/book/{booking_id}/reschedule?t={token}");
    assert!(
        picker.contains(&format!("action=\"{expected_action}\"")),
        "picker form action must be the full reschedule path"
    );

    // POST the move → 200 inline confirmation (PD-28) with banner + new time.
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T10:30:00";
    let (status, success, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        success.contains("Your meeting has been rescheduled"),
        "rescheduled banner missing"
    );
    assert!(
        success.contains("10:30"),
        "confirmation should show the new time"
    );

    // DB: SAME booking id, local_start 10:30, utc_start updated, still confirmed.
    let row: (String, String, String) =
        sqlx::query_as("SELECT local_start, utc_start, status FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(row.0, "2026-12-07T10:30:00");
    assert_eq!(row.1, "2026-12-07T09:30:00");
    assert_eq!(row.2, "confirmed");

    // Old reschedule token consumed; fresh pair unused, expiring at the NEW
    // utc_start (D-18).
    let old_used: Option<String> = sqlx::query(
        "SELECT used_at FROM booking_tokens WHERE booking_id = ? AND kind = 'reschedule' AND expires_at = '2026-12-07T09:00:00'",
    )
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap()
    .get("used_at");
    assert!(old_used.is_some(), "old reschedule token must be consumed");
    let fresh_unused: i64 = sqlx::query(
        "SELECT COUNT(*) AS c FROM booking_tokens WHERE booking_id = ? AND used_at IS NULL AND expires_at = '2026-12-07T09:30:00'",
    )
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap()
    .get("c");
    assert_eq!(
        fresh_unused, 2,
        "fresh pair must be unused with the new expiry"
    );

    // The OLD 10:00 slot is now bookable by a second attendee (in-place move
    // frees it — no zombie hold).
    let form2 = "name=Bob&email=Bob@example.com&slot=2026-12-07T10:00:00";
    let (status, _, _) = post_form(&app, "/h/host/30min/book", form2).await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "old slot should be re-bookable"
    );

    // Replaying the old reschedule URL → already-used page (single-use).
    let (status, replay) = get(&app, &reschedule_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        replay.contains("already been used"),
        "replay should show the Used state"
    );
}

/// TM-P4-04: a double POST's second submission hits the consumed token →
/// PD-29 Used state (distinct from Expired/Rejected), and the move happened
/// exactly once.
#[tokio::test]
async fn reschedule_double_post_shows_used_page() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");

    // First POST moves.
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T10:30:00";
    let (status, _, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);

    // Second POST (same token) → Used state, NOT the Expired/Rejected copy.
    let (status, second, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        second.contains("already been used"),
        "double POST must show the Used state"
    );
    assert!(
        !second.contains("has expired"),
        "Used must not render the Expired copy (PD-29)"
    );
    assert!(
        !second.contains("different action"),
        "Used must not render the WrongAction copy (PD-29)"
    );

    // The move happened exactly once.
    let local_start: String = sqlx::query("SELECT local_start FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get("local_start");
    assert_eq!(local_start, "2026-12-07T10:30:00");
}

/// TM-P4-04: a POST racing a fresh booking for the same slot loses with the
/// 409 race copy — the booking is UNCHANGED (arbiter held), never both moved.
#[tokio::test]
async fn reschedule_post_racing_fresh_booking_loses() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (alice_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");

    // Bob takes the target slot first (the "fresh booking").
    let bob_form = "name=Bob&email=Bob@example.com&slot=2026-12-07T10:30:00";
    let (status, _, _) = post_form(&app, "/h/host/30min/book", bob_form).await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    // Alice's move onto 10:30 loses with the 409 race copy.
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T10:30:00";
    let (status, conflict, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        conflict.contains("just booked by someone else"),
        "409 race copy missing"
    );

    // DB: Alice UNCHANGED at 10:00 (the UPDATE never happened); Bob holds 10:30.
    let alice_start: String = sqlx::query("SELECT local_start FROM bookings WHERE id = ?")
        .bind(alice_id)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get("local_start");
    assert_eq!(
        alice_start, "2026-12-07T10:00:00",
        "Alice must be unchanged"
    );
    let bob_holds: i64 = sqlx::query(
        "SELECT COUNT(*) AS c FROM bookings WHERE local_start = '2026-12-07T10:30:00' AND status = 'confirmed'",
    )
    .fetch_one(store.pool())
    .await
    .unwrap()
    .get("c");
    assert_eq!(bob_holds, 1, "Bob's fresh booking must be intact");
}

/// Cancelled source booking: the cancel-side state wins — the (still-valid)
/// reschedule link renders the cancelled page with NO form, and a POST moves
/// nothing.
#[tokio::test]
async fn reschedule_cancelled_source_shows_cancelled_page() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    let cancel_url = extract_link(&body, "Cancel");

    // Cancel first — the reschedule token stays untouched by the cancel flow.
    let (status, _) = get(&app, &cancel_url).await;
    assert_eq!(status, StatusCode::OK);

    // GET the reschedule link → cancelled page, NO form.
    let (status, page) = get(&app, &reschedule_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("This booking is cancelled"),
        "cancelled page missing"
    );
    assert!(
        !page.contains("<form"),
        "cancelled booking must not render the picker form"
    );

    // POST → cancelled page, no move.
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T10:30:00";
    let (status, page2, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page2.contains("This booking is cancelled"));

    // DB: unchanged — still cancelled at 10:00.
    let row: (String, String) =
        sqlx::query_as("SELECT local_start, status FROM bookings WHERE id = ?")
            .bind(booking_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(row.0, "2026-12-07T10:00:00");
    assert_eq!(row.1, "cancelled");
}

/// Invalid-slot submission (outside availability) → 422 generic copy, booking
/// unchanged — the same revalidation semantics as booking (D-16).
#[tokio::test]
async fn reschedule_invalid_slot_rejected_no_move() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");

    // 23:00 is outside the Mon–Fri 09:00–17:00 window.
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T23:00:00";
    let (status, page, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        page.contains("Something went wrong"),
        "422 generic copy missing"
    );

    // DB unchanged.
    let local_start: String = sqlx::query("SELECT local_start FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get("local_start");
    assert_eq!(local_start, "2026-12-07T10:00:00");
}

/// D-17: a kmeet event's video URL is REGENERATED on the move (fresh random
/// code, same mode shape) and the success page renders the fresh link.
#[tokio::test]
async fn reschedule_regenerates_video_url() {
    let mut fc = test_file_config();
    fc.event_types[0].video = "kmeet".into();
    fc.video.kmeet_host = Some("kmeet.example.org".into());
    let cfg = resolve(fc).expect("kmeet config resolves");
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let old_url: Option<String> = sqlx::query("SELECT video_url FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get("video_url");
    let old_url = old_url.expect("kmeet booking should carry a room URL");
    assert!(old_url.starts_with("https://kmeet.example.org/bookie-30min-"));

    let reschedule_url = extract_link(&body, "Reschedule");
    let form = "name=Alice&email=Alice@example.com&slot=2026-12-07T10:30:00";
    let (status, success, _) = post_form(&app, &reschedule_url, form).await;
    assert_eq!(status, StatusCode::OK);

    let new_url: Option<String> = sqlx::query("SELECT video_url FROM bookings WHERE id = ?")
        .bind(booking_id)
        .fetch_one(store.pool())
        .await
        .unwrap()
        .get("video_url");
    let new_url = new_url.expect("rescheduled kmeet booking should carry a room URL");
    assert_ne!(
        old_url, new_url,
        "D-17: the video URL must be regenerated on the move"
    );
    assert!(new_url.starts_with("https://kmeet.example.org/bookie-30min-"));
    // The success page renders the fresh link.
    assert!(success.contains(&new_url));
}

/// ROADMAP criterion 4 (Task 1's deferred half): the CANCEL token presented
/// to the reschedule route → WrongAction page; an expired reschedule token →
/// Expired page (D-18/D-19 distinct states).
#[tokio::test]
async fn reschedule_wrong_action_and_expiry() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;

    // The CANCEL token on the reschedule route → WrongAction page.
    let cancel_url = extract_link(&body, "Cancel");
    let cancel_token = cancel_url.split("?t=").nth(1).unwrap();
    let wrong_url = format!("/h/host/30min/book/{booking_id}/reschedule?t={cancel_token}");
    let (status, page) = get(&app, &wrong_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("This link is for a different action"),
        "WrongAction page missing"
    );

    // An expired reschedule token → Expired page.
    let reschedule_url = extract_link(&body, "Reschedule");
    sqlx::query(
        "UPDATE booking_tokens SET expires_at = '2020-01-01T00:00:00' WHERE booking_id = ? AND kind = 'reschedule'",
    )
    .bind(booking_id)
    .execute(store.pool())
    .await
    .unwrap();
    let (status, page) = get(&app, &reschedule_url).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("This link has expired"),
        "Expired page missing"
    );
}

/// TM-P4-05: the confirmation page's rendered reschedule link RESOLVES
/// (200, not the 404 fallback) — the dead-link gap this plan closes.
#[tokio::test]
async fn confirmation_reschedule_link_resolves() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (_booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    assert!(reschedule_url.contains("/reschedule?t="));

    let (status, page) = get(&app, &reschedule_url).await;
    assert_ne!(
        status,
        StatusCode::NOT_FOUND,
        "the confirmation page's reschedule link must not 404"
    );
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("2026-12-07T10:30:00"),
        "picker should render the slot grid"
    );
}

/// form_action regression pin (booking page): the revealed booking form must
/// post to the FULL /h/{host}/{event}/book path — a bare /book default would
/// 404 silently and no pre-04-02 test parsed the action attribute.
#[tokio::test]
async fn booking_form_action_is_full_book_path() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (status, body) = get(&app, "/h/host/30min/form?slot=2026-12-07T10:00:00").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("action=\"/h/host/30min/book\""),
        "form action must be the full /book path"
    );
    assert!(
        body.contains("hx-post=\"/h/host/30min/book\""),
        "hx-post must follow the action"
    );
}

/// form_action regression pin (reschedule picker): the picker's form action
/// and hx-post equal the FULL /book/{id}/reschedule path (incl. ?t=).
#[tokio::test]
async fn reschedule_picker_form_action_is_full_reschedule_path() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    let (status, picker) = get(&app, &reschedule_url).await;
    assert_eq!(status, StatusCode::OK);

    let token = reschedule_url.split("?t=").nth(1).unwrap();
    let expected = format!("/h/host/30min/book/{booking_id}/reschedule?t={token}");
    assert!(
        picker.contains(&format!("action=\"{expected}\"")),
        "picker action must be the full reschedule path"
    );
    assert!(
        picker.contains(&format!("hx-post=\"{expected}\"")),
        "picker hx-post must follow the action"
    );
}

/// The /form fragment revealed from the reschedule picker (htmx slot click
/// carries the picker URL in Referer) must point at the reschedule POST and
/// pre-fill the booking's details — verified with the read-side peek. A
/// forged Referer with a dead token falls back to the DEFAULT /book form
/// (no reschedule context, no PII without a valid token).
#[tokio::test]
async fn form_fragment_reschedule_referer_shows_reschedule_form() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    let (booking_id, body) = book_and_confirm(&app, "2026-12-07T10:00:00", "Alice").await;
    let reschedule_url = extract_link(&body, "Reschedule");
    let token = reschedule_url.split("?t=").nth(1).unwrap();
    let expected = format!("/h/host/30min/book/{booking_id}/reschedule?t={token}");

    let (status, _headers, picker_form) = get_with_headers(
        &app,
        "/h/host/30min/form?slot=2026-12-07T10:30:00",
        &[("referer", reschedule_url.as_str()), ("hx-request", "true")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        picker_form.contains(&format!("action=\"{expected}\"")),
        "fragment from the picker must post to the reschedule URL"
    );
    assert!(
        picker_form.contains("value=\"Alice\""),
        "fragment should pre-fill the attendee name"
    );
    assert!(
        picker_form.contains("value=\"2026-12-07T10:30:00\""),
        "hidden slot input should carry the clicked slot"
    );

    // Negative: dead token in the Referer → DEFAULT /book form, no PII.
    let (status, _headers, default_form) = get_with_headers(
        &app,
        "/h/host/30min/form?slot=2026-12-07T10:30:00",
        &[("referer", "/h/host/30min/book/1/reschedule?t=deadbeef")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(default_form.contains("action=\"/h/host/30min/book\""));
    assert!(!default_form.contains("value=\"Alice\""));
}
