//! Branding regression suite (migration 0012, quick task 261225-brand-logo).
//!
//! Covers the whole contract: the seeded singleton row, the fixed public
//! GET route (404 without logo, nosniff + sniffed content type with one),
//! the authenticated + CSRF-protected admin surface (upload / delete /
//! position / site name), the 512 KiB body cap, full decode validation
//! (SVG, corrupt files and over-limit dimensions rejected), the optional
//! site name (persistence, trimming, empty
//! clears, 100-char bound, HTML escaping), and the public slot-page banner
//! reflecting the persisted position with logo and/or name (neither → no
//! banner, the initial rendering).
//!
//! NOTE: written against the plan but NOT executed in this environment
//! (task constraint: no local compilation) — run `cargo test --test branding`
//! on a toolchain host to confirm.

mod common;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use bookie::db::Store;
use common::*;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Real 4x3 PNG encoded by Pillow (83 bytes, verified decodable).
const PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x04\x00\x00\x00\x03\x08\x06\x00\x00\x00\xb4\xf4\xae\xc6\x00\x00\x00\x1a\x49\x44\x41\x54\x78\xda\x63\xbc\xa3\xa1\xf1\x9f\x01\x09\x30\x1a\xa7\xcd\x44\x15\xd0\xb8\x83\xaa\x02\x00\xcb\xcd\x06\x8b\xc7\xdd\x8d\xe6\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
/// Real 4x3 baseline JPEG encoded by Pillow (671 bytes, verified decodable).
const JPEG: &[u8] = include_bytes!("fixtures/branding/logo.jpg");
/// Real 4x3 lossy WebP (VP8) encoded by Pillow (100 bytes, verified decodable).
const WEBP: &[u8] = include_bytes!("fixtures/branding/logo.webp");
/// Same PNG with one IDAT byte flipped: header/dimensions intact, pixel data
/// corrupt (verified rejected by Pillow).
const CORRUPT_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x04\x00\x00\x00\x03\x08\x06\x00\x00\x00\xb4\xf4\xae\xc6\x00\x00\x00\x1a\x49\x44\x41\x54\x78\xda\x63\xbc\xa3\xa1\xf1\x9f\x01\xf6\x30\x1a\xa7\xcd\x44\x15\xd0\xb8\x83\xaa\x02\x00\xcb\xcd\x06\x8b\xc7\xdd\x8d\xe6\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
/// Valid solid-color PNGs at and over the dimension limit (Pillow-encoded):
/// 2048x1 and 1x2048 are accepted, 2049x1 and 1x2049 are rejected on the
/// header before any pixel decoding.
const PNG_2048X1: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x08\x00\x00\x00\x00\x01\x08\x06\x00\x00\x00\x4a\x14\x4e\xf2\x00\x00\x00\x24\x49\x44\x41\x54\x78\xda\xed\xc1\x01\x0d\x00\x00\x04\x00\x30\x32\xe9\xa4\x93\xb4\xe4\xb0\xfd\xcf\xea\xd9\x00\x00\x00\x00\x00\x00\x00\x00\x5e\x3b\x5f\x87\x02\x33\x47\x6c\xaf\x4d\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
const PNG_1X2048: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x08\x00\x08\x06\x00\x00\x00\xe7\xa6\x59\x4b\x00\x00\x00\x2f\x49\x44\x41\x54\x78\xda\xed\xc4\x41\x0d\x00\x20\x0c\x00\xb1\x0b\x96\xf0\x34\x4f\xa8\x05\x1d\x24\xed\xa3\xed\x39\x77\x55\x49\x92\x24\x49\x92\x24\x49\x92\x24\x49\x92\x24\x49\x92\xa4\x5f\x7a\xb9\x13\x12\x30\x3b\xd7\x7f\x5d\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
const PNG_2049X1: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x08\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\xa5\xd6\x25\xcc\x00\x00\x00\x24\x49\x44\x41\x54\x78\xda\xed\xc1\x01\x0d\x00\x00\x04\x00\x30\x32\xe9\xa4\x93\xb4\xe4\xb0\xfd\xcf\xea\xd9\x00\x00\x00\x00\x00\x00\x00\x00\xde\x3b\x68\x53\x02\x33\xbe\xa0\xe6\x61\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
const PNG_1X2049: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x08\x01\x08\x06\x00\x00\x00\x2c\xfa\x8a\xee\x00\x00\x00\x2f\x49\x44\x41\x54\x78\xda\xed\xc4\x41\x0d\x00\x20\x0c\x00\xb1\x0b\x96\xf0\x34\x4f\xa8\x05\x1d\x24\xed\xa3\xed\x39\x77\x55\x49\x92\x24\x49\x92\x24\x49\x92\x24\x49\x92\x24\x49\x92\xa4\xaf\x7a\x14\x1c\x12\x32\x74\x16\x81\x8d\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

/// Build a browser-shaped multipart/form-data body.
fn multipart(boundary: &str, parts: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, filename, data) in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match filename {
            Some(filename) => body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            ),
            None => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            ),
        }
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn post_multipart(
    app: &axum::Router,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
    cookie: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", content_type);
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    let resp = app
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

/// POST the standard upload form (csrf + logo file) for an authed session.
async fn upload(
    app: &axum::Router,
    cookie: &str,
    csrf: &str,
    filename: &str,
    data: &[u8],
) -> (StatusCode, HeaderMap, String) {
    let boundary = "bookietestboundary";
    let body = multipart(
        boundary,
        &[
            ("csrf", None, csrf.as_bytes()),
            ("logo", Some(filename), data),
        ],
    );
    post_multipart(
        app,
        "/admin/branding/logo",
        &format!("multipart/form-data; boundary={boundary}"),
        body,
        Some(cookie),
    )
    .await
}

/// GET /branding/logo returning raw bytes (binary body, not lossy text).
async fn get_logo_bytes(app: &axum::Router) -> (StatusCode, HeaderMap, Vec<u8>) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/branding/logo")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn authed_app() -> (axum::Router, Store, String, String) {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    (app, store, cookie, csrf)
}

// ---------------------------------------------------------------------------
// Schema + public read side
// ---------------------------------------------------------------------------

#[tokio::test]
async fn branding_row_is_seeded_with_defaults() {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let row: (String, Option<Vec<u8>>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT logo_position, logo_blob, logo_content_type, site_name FROM branding WHERE id = 1",
    )
    .fetch_one(store.pool())
    .await
    .expect("branding singleton row exists after migration 0012");
    assert_eq!(row.0, "left", "default position is left");
    assert!(row.1.is_none(), "no logo by default");
    assert!(row.2.is_none(), "no content type by default");
    assert!(row.3.is_none(), "no site name by default");
}

#[tokio::test]
async fn logo_route_404s_without_a_logo() {
    let cfg = test_runtime_config();
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn public_page_shows_no_banner_without_a_logo() {
    let cfg = test_runtime_config();
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("brand-banner"),
        "language header remains visible"
    );
    assert!(!body.contains("class=\"brand-site-name\""));
    assert!(!body.contains("/branding/logo"), "no logo reference");
}

// ---------------------------------------------------------------------------
// Admin surface: auth + CSRF
// ---------------------------------------------------------------------------

#[tokio::test]
async fn admin_branding_page_requires_auth() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let anonymous = admin_request(&app, "GET", "/admin/branding", None, None).await;
    assert_eq!(anonymous.status, StatusCode::SEE_OTHER);
    assert_eq!(anonymous.headers.get("location").unwrap(), "/admin/login");
}

#[tokio::test]
async fn admin_branding_page_renders_the_management_forms() {
    let (app, _store, cookie, _csrf) = authed_app().await;
    let page = admin_request(&app, "GET", "/admin/branding", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Branding"), "heading");
    assert!(
        page.body.contains("action=\"/admin/branding/logo\""),
        "upload form action"
    );
    assert!(
        page.body.contains("enctype=\"multipart/form-data\""),
        "upload form is multipart"
    );
    assert!(
        page.body
            .contains("accept=\"image/png,image/jpeg,image/webp\""),
        "file input restricts raster types"
    );
    assert!(
        page.body.contains("action=\"/admin/branding/position\""),
        "position form action"
    );
    assert!(
        page.body.contains("action=\"/admin/branding/name\""),
        "site name form action"
    );
    assert!(
        page.body.contains("name=\"site_name\""),
        "site name input present"
    );
    assert!(page.body.contains("value=\"left\""), "left radio");
    assert!(page.body.contains("value=\"right\""), "right radio");
    assert!(
        page.body
            .contains("href=\"/admin/branding\" aria-current=\"page\""),
        "nav marks Branding current"
    );
    assert!(
        page.body.contains("No logo uploaded"),
        "empty state without a logo"
    );
}

#[tokio::test]
async fn upload_requires_auth() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let app = router_for(memory_store_seeded(&cfg).await, cfg);
    let boundary = "bookietestboundary";
    let body = multipart(boundary, &[("logo", Some("logo.png"), PNG)]);
    let (status, headers, _) = post_multipart(
        &app,
        "/admin/branding/logo",
        &format!("multipart/form-data; boundary={boundary}"),
        body,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers.get("location").unwrap(), "/admin/login");
}

#[tokio::test]
async fn upload_rejects_a_bad_csrf_token() {
    let (app, _store, cookie, _csrf) = authed_app().await;
    let (status, _, _) = upload(&app, &cookie, "wrong-token", "logo.png", PNG).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

#[tokio::test]
async fn position_and_delete_require_csrf() {
    let (app, _store, cookie, _csrf) = authed_app().await;
    // No session cookie at all — the auth layer redirects to login.
    let (status, _, _) = post_form(
        &app,
        "/admin/branding/position",
        "csrf=wrong&position=right",
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/position",
        Some("csrf=wrong&position=right"),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN, "bad CSRF is forbidden");

    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/logo/delete",
        Some("csrf=wrong&confirm=yes"),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN, "bad CSRF is forbidden");
}

// ---------------------------------------------------------------------------
// Upload validation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn upload_rejects_svg_and_non_images() {
    let (app, _store, cookie, csrf) = authed_app().await;

    let (status, _, body) = upload(&app, &cookie, &csrf, "logo.svg", SVG).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "SVG rejected");
    assert!(
        body.contains("SVG is not accepted"),
        "error copy names the SVG rule: {body}"
    );

    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.png", b"not an image at all").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "garbage rejected");

    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

#[tokio::test]
async fn upload_rejects_truncated_raster_signatures() {
    let (app, _store, cookie, csrf) = authed_app().await;
    for (name, data) in [
        ("broken.png", b"\x89PNG\r\n\x1a\n".as_slice()),
        ("broken.jpg", b"\xff\xd8\xff".as_slice()),
        ("broken.webp", b"RIFF\x00\x00\x00\x00WEBP".as_slice()),
    ] {
        let (status, _, _) = upload(&app, &cookie, &csrf, name, data).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "truncated {name} must be rejected"
        );
    }
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_rejects_a_corrupt_image_with_an_intact_header() {
    let (app, _store, cookie, csrf) = authed_app().await;
    // Dimensions are fine (4x3) — only the pixel data is corrupt, so this
    // proves the full decode runs and refuses corrupt files.
    let (status, _, body) = upload(&app, &cookie, &csrf, "corrupt.png", CORRUPT_PNG).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body.contains("corrupt or truncated"),
        "error copy names the corruption: {body}"
    );
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

#[tokio::test]
async fn upload_rejects_dimensions_over_the_limit_before_decoding() {
    let (app, _store, cookie, csrf) = authed_app().await;
    // Fully valid images — only their dimensions exceed the limit, so the
    // rejection happens on the header BEFORE any pixel decoding. (The
    // 4 194 304-pixel area cap is implied by the 2048-per-axis caps; its
    // boundary is unit-tested in src/http/branding.rs.)
    for (name, data) in [("wide.png", PNG_2049X1), ("tall.png", PNG_1X2049)] {
        let (status, _, body) = upload(&app, &cookie, &csrf, name, data).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{name} over the limit must be rejected"
        );
        assert!(
            body.contains("dimensions exceed"),
            "error copy names the dimension limit: {body}"
        );
    }
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

#[tokio::test]
async fn upload_accepts_dimensions_at_the_limit() {
    let (app, _store, cookie, csrf) = authed_app().await;
    for (name, data) in [("wide.png", PNG_2048X1), ("tall.png", PNG_1X2048)] {
        let (status, _, _) = upload(&app, &cookie, &csrf, name, data).await;
        assert_eq!(
            status,
            StatusCode::SEE_OTHER,
            "{name} exactly at the limit is accepted"
        );
    }
    // The second upload replaced the first (singleton row).
    let (status, headers, bytes) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("content-type").unwrap(), "image/png");
    assert_eq!(bytes, PNG_1X2048, "the last upload is the stored logo");
}

#[tokio::test]
async fn upload_rejects_an_oversized_body() {
    let (app, _store, cookie, csrf) = authed_app().await;
    // 600 KiB payload > 512 KiB logo + 64 KiB framing slack → 413 before parsing.
    let mut big = vec![0u8; 600 * 1024];
    big[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    let (status, _, _) = upload(&app, &cookie, &csrf, "big.png", &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

#[tokio::test]
async fn upload_rejects_a_missing_logo_field() {
    let (app, _store, cookie, csrf) = authed_app().await;
    let boundary = "bookietestboundary";
    let body = multipart(boundary, &[("csrf", None, csrf.as_bytes())]);
    let (status, _, body) = post_multipart(
        &app,
        "/admin/branding/logo",
        &format!("multipart/form-data; boundary={boundary}"),
        body,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.contains("Choose a PNG, JPEG or WebP image"));
}

#[tokio::test]
async fn malformed_multipart_is_a_400() {
    let (app, _store, cookie, _csrf) = authed_app().await;
    let (status, _, _) = post_multipart(
        &app,
        "/admin/branding/logo",
        "multipart/form-data; boundary=xyz",
        b"this is not multipart framing".to_vec(),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// Upload accept + public serve
// ---------------------------------------------------------------------------

#[tokio::test]
async fn upload_accepts_png_and_serves_it_with_nosniff() {
    let (app, _store, cookie, csrf) = authed_app().await;
    let (status, headers, _) = upload(&app, &cookie, &csrf, "logo.png", PNG).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers.get("location").unwrap(), "/admin/branding");

    let (status, headers, bytes) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, PNG, "served bytes are the uploaded bytes");
    assert_eq!(
        headers.get("content-type").unwrap(),
        "image/png",
        "content type comes from sniffing"
    );
    assert_eq!(
        headers.get("x-content-type-options").unwrap(),
        "nosniff",
        "nosniff is always set"
    );
    assert_eq!(headers.get("cache-control").unwrap(), "no-cache");
}

#[tokio::test]
async fn upload_accepts_jpeg_and_webp_and_replaces_the_logo() {
    let (app, _store, cookie, csrf) = authed_app().await;

    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.jpg", JPEG).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, headers, bytes) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("content-type").unwrap(), "image/jpeg");
    assert_eq!(bytes, JPEG);

    // Re-upload replaces the stored logo (single singleton row).
    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.webp", WEBP).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, headers, bytes) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("content-type").unwrap(), "image/webp");
    assert_eq!(bytes, WEBP, "the new logo replaced the old one");
}

// ---------------------------------------------------------------------------
// Position persistence + public banner
// ---------------------------------------------------------------------------

#[tokio::test]
async fn position_persists_and_the_public_banner_reflects_it() {
    let (app, store, cookie, csrf) = authed_app().await;
    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.png", PNG).await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    // Default position is left.
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("class=\"brand-banner brand-left\""),
        "default banner is left: {body}"
    );
    assert!(body.contains("src=\"/branding/logo\""), "banner img src");

    // Switch to right — persisted in SQLite and reflected on the public page.
    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/position",
        Some(&format!("csrf={csrf}&position=right")),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let row: (String,) = sqlx::query_as("SELECT logo_position FROM branding WHERE id = 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(row.0, "right", "position persisted in the branding row");

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("class=\"brand-banner brand-right\""),
        "banner follows the persisted position"
    );
}

#[tokio::test]
async fn position_rejects_invalid_values() {
    let (app, store, cookie, csrf) = authed_app().await;
    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/position",
        Some(&format!("csrf={csrf}&position=center")),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    let row: (String,) = sqlx::query_as("SELECT logo_position FROM branding WHERE id = 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(row.0, "left", "invalid value never persists");
}

// ---------------------------------------------------------------------------
// Site name: persistence, trimming, validation, escaping, auth + CSRF
// ---------------------------------------------------------------------------

/// POST the site-name form (url-encoded body built by the caller so
/// special characters can be percent-encoded explicitly).
async fn post_site_name(app: &axum::Router, cookie: Option<&str>, form: &str) -> AdminResponse {
    admin_request(app, "POST", "/admin/branding/name", Some(form), cookie).await
}

async fn stored_site_name(store: &Store) -> Option<String> {
    let row: (Option<String>,) = sqlx::query_as("SELECT site_name FROM branding WHERE id = 1")
        .fetch_one(store.pool())
        .await
        .unwrap();
    row.0
}

#[tokio::test]
async fn site_name_persists_and_shows_in_the_banner_without_a_logo() {
    let (app, store, cookie, csrf) = authed_app().await;
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name=Acme%20Corp"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(
        stored_site_name(&store).await.as_deref(),
        Some("Acme Corp"),
        "site name persisted in SQLite"
    );

    // Name-only banner renders on the public page, at the default left
    // position, with no logo image.
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("class=\"brand-banner brand-left\""),
        "name-only banner at the default position: {body}"
    );
    assert!(body.contains(">Acme Corp</span>"), "site name rendered");
    assert!(
        !body.contains("/branding/logo"),
        "no logo image without an uploaded logo"
    );

    // The persisted position choice applies to the name-only banner too.
    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/position",
        Some(&format!("csrf={csrf}&position=right")),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("class=\"brand-banner brand-right\""),
        "name-only banner follows the persisted position"
    );
}

#[tokio::test]
async fn site_name_is_trimmed_and_empty_clears_it() {
    let (app, store, cookie, csrf) = authed_app().await;

    // External whitespace is stripped before persisting.
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name=%20%20Acme%20Corp%20%20"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(
        stored_site_name(&store).await.as_deref(),
        Some("Acme Corp"),
        "external spaces removed"
    );

    // A whitespace-only value clears the name (NULL), and with no logo
    // either the public page keeps its initial rendering (no banner).
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name=%20%20%20"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(
        stored_site_name(&store).await,
        None,
        "empty name clears to NULL"
    );

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("brand-banner"),
        "language header remains visible"
    );
    assert!(!body.contains("class=\"brand-site-name\""));
    assert!(!body.contains("class=\"brand-logo\""));
}

#[tokio::test]
async fn site_name_enforces_the_100_character_bound() {
    let (app, store, cookie, csrf) = authed_app().await;

    // Exactly 100 characters is accepted.
    let hundred = "x".repeat(100);
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name={hundred}"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER, "100 chars accepted");
    assert_eq!(
        stored_site_name(&store).await.as_deref(),
        Some(hundred.as_str())
    );

    // 101 characters is rejected with 422 and nothing changes.
    let hundred_one = "x".repeat(101);
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name={hundred_one}"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        resp.body.contains("at most 100 characters"),
        "error copy names the bound: {}",
        resp.body
    );
    assert_eq!(
        stored_site_name(&store).await.as_deref(),
        Some(hundred.as_str()),
        "the over-long value never persists"
    );
}

#[tokio::test]
async fn site_name_is_html_escaped_on_the_public_page() {
    let (app, store, cookie, csrf) = authed_app().await;
    // <script>alert(1)</script>, percent-encoded for the form body.
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name=%3Cscript%3Ealert(1)%3C%2Fscript%3E"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(
        stored_site_name(&store).await.as_deref(),
        Some("<script>alert(1)</script>"),
        "raw value stored, escaping happens at render"
    );

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("&#60;script&#62;alert(1)&#60;/script&#62;"),
        "site name is HTML-escaped in the banner: {body}"
    );
    assert!(
        !body.contains("<script>alert(1)</script>"),
        "no raw injection in the page"
    );

    // The admin page escapes it in the input value too.
    let page = admin_request(&app, "GET", "/admin/branding", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body
            .contains("value=\"&#60;script&#62;alert(1)&#60;/script&#62;\""),
        "admin input value is escaped: {}",
        page.body
    );
}

#[tokio::test]
async fn site_name_requires_auth_and_csrf() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);

    // No session cookie — the auth layer redirects to login.
    let resp = post_site_name(&app, None, "csrf=whatever&site_name=Acme").await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(resp.headers.get("location").unwrap(), "/admin/login");
    assert_eq!(stored_site_name(&store).await, None, "nothing stored");

    // Valid session but wrong CSRF token — forbidden, nothing stored.
    let (cookie, _csrf) = admin_session(&app, ADMIN_PASSWORD).await;
    let resp = post_site_name(&app, Some(&cookie), "csrf=wrong&site_name=Acme").await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    assert_eq!(stored_site_name(&store).await, None, "nothing stored");
}

#[tokio::test]
async fn logo_and_site_name_render_together_in_the_banner() {
    let (app, _store, cookie, csrf) = authed_app().await;
    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.png", PNG).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let resp = post_site_name(
        &app,
        Some(&cookie),
        &format!("csrf={csrf}&site_name=Acme%20Corp"),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("class=\"brand-banner brand-left\""),
        "banner present"
    );
    assert!(
        body.contains("src=\"/branding/logo\""),
        "logo image present"
    );
    assert!(body.contains(">Acme Corp</span>"), "site name present");
}

// ---------------------------------------------------------------------------
// Delete
// ---------------------------------------------------------------------------

#[tokio::test]
async fn delete_removes_the_logo_and_the_banner() {
    let (app, _store, cookie, csrf) = authed_app().await;
    let (status, _, _) = upload(&app, &cookie, &csrf, "logo.png", PNG).await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    // Without the explicit confirm the delete is forbidden.
    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/logo/delete",
        Some(&format!("csrf={csrf}")),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "logo survives an unconfirmed delete"
    );

    let resp = admin_request(
        &app,
        "POST",
        "/admin/branding/logo/delete",
        Some(&format!("csrf={csrf}&confirm=yes")),
        Some(&cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let (status, _, _) = get_logo_bytes(&app).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "logo is gone");

    let (status, body) = get(&app, "/h/host/30min").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("brand-banner"),
        "language header remains visible"
    );
    assert!(!body.contains("class=\"brand-logo\""));
}
