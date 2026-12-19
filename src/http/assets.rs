//! Embedded static assets via rust-embed (compile-time `static/` snapshot).
//!
//! TM-P1-04: assets are served ONLY at the three fixed routes below. The
//! request path is never joined or used as a lookup key — each route looks
//! up one exact key in the compile-time asset set; anything else under
//! /static/* falls through to the router's 404 fallback.

use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "static/"]
struct Assets;

fn serve(key: &str, content_type: &str) -> Response {
    match Assets::get(key) {
        Some(file) => ([(CONTENT_TYPE, content_type)], file.data.to_vec()).into_response(),
        // Asset missing at build time is a deploy bug, not user input.
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// GET /static/css/app.css — the embedded stylesheet (exact key only).
pub async fn app_css() -> Response {
    serve("css/app.css", "text/css; charset=utf-8")
}

/// GET /static/css/admin.css — the admin-only stylesheet (exact key only).
pub async fn admin_css() -> Response {
    serve("css/admin.css", "text/css; charset=utf-8")
}

/// GET /static/js/htmx.min.js — vendored htmx 4.0.2 (exact key only).
pub async fn htmx_js() -> Response {
    serve("js/htmx.min.js", "text/javascript; charset=utf-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// UI-SPEC Registry Safety: the vendored htmx release asset is
    /// integrity-checked. The file carries a 3-line provenance header
    /// (version + source URL + sha256); the checksum below is of the
    /// original release asset, i.e. everything after the header lines.
    #[test]
    fn htmx_vendored_integrity() {
        let raw = Assets::get("js/htmx.min.js").expect("htmx embedded");
        let bytes = &raw.data[..];
        // provenance header must name version + source
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(300)]);
        assert!(head.contains("htmx 4.0.2"), "provenance header: {head}");
        assert!(
            head.contains("github.com/bigskysoftware/htmx/releases/download/v4.0.2"),
            "source URL recorded"
        );
        // strip leading `//` comment lines, hash the release asset itself
        let mut start = 0usize;
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if line.starts_with(b"//") {
                start += line.len();
            } else {
                break;
            }
        }
        let digest = Sha256::digest(&bytes[start..]);
        assert_eq!(
            hex::encode(digest),
            "fd25ba3fe5e44768756f23862a6daa4f928192199a121e825e882e719bc8aabd",
            "vendored htmx 4.0.2 sha256 mismatch"
        );
        assert!(
            bytes[start..].starts_with(b"var htmx="),
            "release asset shape"
        );
    }

    #[test]
    fn css_embedded_and_small() {
        let css = Assets::get("css/app.css").expect("app.css embedded");
        assert!(css.data.len() < 12288, "UI-SPEC budget: < 12 KB");
        let admin = Assets::get("css/admin.css").expect("admin.css embedded");
        assert!(
            admin.data.len() < 20480,
            "admin.css budget: < 20 KB, got {}",
            admin.data.len()
        );
    }
}
