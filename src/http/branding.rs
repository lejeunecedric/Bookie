//! Public branding surface: the fixed GET route that serves the host logo,
//! plus the raster-image validation shared with the admin upload boundary.
//!
//! TM-P1-04 style contract: ONE fixed route (`/branding/logo`), no path
//! parameters — the request path is never used as a lookup key. The stored
//! content type comes only from magic-byte sniffing at upload time (never
//! from a client-supplied header), and the response always carries
//! `X-Content-Type-Options: nosniff` so a stored byte sequence can never be
//! reinterpreted as active content (SVG is never accepted at upload).
//!
//! Upload validation goes beyond sniffing: [`validate_logo_image`] decodes
//! the image with the `image` crate (PNG/JPEG/WebP only). The dimensions are
//! read from the header and rejected BEFORE any pixel decoding, and the
//! decode itself runs under an allocation cap — so a truncated, corrupt or
//! oversized file is refused before it can reach storage or exhaust memory.

use std::io::Cursor;

use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};

use crate::db::models;

use super::AppState;

/// Maximum accepted logo size: 512 KiB (upload boundary and stored row).
pub const MAX_LOGO_BYTES: usize = 512 * 1024;

/// Maximum accepted logo width or height, in pixels.
pub const MAX_LOGO_DIMENSION: u32 = 2048;

/// Maximum accepted logo area, in pixels (2048 × 2048). Implied by
/// [`MAX_LOGO_DIMENSION`] on both axes; kept as an explicit backstop.
pub const MAX_LOGO_PIXELS: u64 = 4_194_304;

/// Cap on the decoder's allocations during validation (backstop behind the
/// pre-decode dimension check): 64 MiB.
const MAX_DECODE_ALLOC: u64 = 64 * 1024 * 1024;

/// Sniff the raster image kind from magic bytes. Returns the content type
/// to STORE (never the client-supplied one). SVG, HTML, and anything else
/// — including polyglot files whose magic matches nothing here — are
/// rejected by returning `None`.
pub fn sniff_image_content_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Why an uploaded logo was rejected by [`validate_logo_image`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageRejection {
    /// Magic bytes match no accepted raster format (SVG, HTML, garbage).
    Unsupported,
    /// The header cannot be parsed or the pixel data is corrupt/truncated.
    Corrupt,
    /// Width or height exceeds [`MAX_LOGO_DIMENSION`], or the area exceeds
    /// [`MAX_LOGO_PIXELS`].
    TooLarge,
}

/// Enforce the dimension limits on header-declared dimensions. Kept pure so
/// the boundary behaviour is unit-testable without image fixtures.
fn check_dimensions(width: u32, height: u32) -> Result<(), ImageRejection> {
    if width == 0 || height == 0 {
        return Err(ImageRejection::Corrupt);
    }
    if width > MAX_LOGO_DIMENSION
        || height > MAX_LOGO_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_LOGO_PIXELS
    {
        return Err(ImageRejection::TooLarge);
    }
    Ok(())
}

/// Validate an uploaded logo with a real decoder and return the content
/// type to STORE on success.
///
/// Cost order matters: the dimensions are read from the header alone and
/// rejected BEFORE any pixel decoding, so a hostile size never reaches the
/// expensive path; the full decode then runs under an allocation cap and
/// proves the pixel data is intact — a magic-byte prefix alone (e.g. a
/// truncated file) is NOT enough. PNG, JPEG and WebP only; the decoder is
/// chosen from our own sniffing, never from client-supplied headers.
pub fn validate_logo_image(bytes: &[u8]) -> Result<&'static str, ImageRejection> {
    let content_type = sniff_image_content_type(bytes).ok_or(ImageRejection::Unsupported)?;
    let format = match content_type {
        "image/png" => image::ImageFormat::Png,
        "image/jpeg" => image::ImageFormat::Jpeg,
        "image/webp" => image::ImageFormat::WebP,
        _ => return Err(ImageRejection::Unsupported),
    };
    // Header-only pass: cheap, no pixel data is touched.
    let (width, height) = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| ImageRejection::Corrupt)?;
    check_dimensions(width, height)?;
    // Full decode under an allocation cap: proves the pixel data is intact.
    // Only `max_alloc` is set: it is non-strict (honoured or ignored, never
    // a hard failure), whereas the strict width/height decoder limits are
    // not supported by every backend and would fail valid images — the
    // dimension limits are enforced strictly by `check_dimensions` above,
    // before any decoding happens.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    reader.decode().map_err(|_| ImageRejection::Corrupt)?;
    Ok(content_type)
}

/// GET /branding/logo — serve the stored logo, or 404 when none is set.
/// Fixed route inside the public rate-limiter wrap like every public route
/// (TM-P1-02). `Cache-Control: no-cache` so an admin logo change is
/// visible on the next fetch (the URL is fixed by design).
pub async fn logo(State(state): State<AppState>) -> Response {
    let row = match models::branding(state.store.pool()).await {
        Ok(row) => row,
        Err(error) => {
            tracing::error!(error = %error, "branding lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let (Some(bytes), Some(content_type)) = (row.logo_blob, row.logo_content_type) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // content_type is CHECK-constrained to the three sniffed constants;
    // from_str cannot fail on those, but stay total anyway.
    let Ok(content_type) = axum::http::HeaderValue::from_str(&content_type) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, content_type);
    headers.insert(
        axum::http::header::HeaderName::from_static("x-content-type-options"),
        axum::http::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_png_jpeg_webp() {
        assert_eq!(
            sniff_image_content_type(b"\x89PNG\r\n\x1a\n_rest"),
            Some("image/png")
        );
        assert_eq!(
            sniff_image_content_type(b"\xff\xd8\xff\xe0__JFIF"),
            Some("image/jpeg")
        );
        let mut webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ".to_vec();
        assert_eq!(sniff_image_content_type(&webp), Some("image/webp"));
        // too short to hold the WEBP fourcc → rejected
        webp.truncate(8);
        assert_eq!(sniff_image_content_type(&webp), None);
    }

    #[test]
    fn rejects_svg_html_and_empty() {
        assert_eq!(
            sniff_image_content_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\">"),
            None
        );
        assert_eq!(
            sniff_image_content_type(b"<?xml version=\"1.0\"?><svg/>"),
            None
        );
        assert_eq!(sniff_image_content_type(b"<!DOCTYPE html><script>"), None);
        assert_eq!(sniff_image_content_type(b""), None);
        // PNG magic prefix alone is not enough — full 8-byte signature required
        assert_eq!(sniff_image_content_type(b"\x89PNG\r\n"), None);
    }

    #[test]
    fn dimension_limits_accept_the_boundary_and_reject_one_pixel_over() {
        // Exactly 2048 on either axis — and 2048×2048 = 4 194 304 pixels — pass.
        assert_eq!(check_dimensions(2048, 1), Ok(()));
        assert_eq!(check_dimensions(1, 2048), Ok(()));
        assert_eq!(check_dimensions(2048, 2048), Ok(()));
        // One pixel over on either axis is rejected before any decoding.
        assert_eq!(check_dimensions(2049, 1), Err(ImageRejection::TooLarge));
        assert_eq!(check_dimensions(1, 2049), Err(ImageRejection::TooLarge));
        assert_eq!(check_dimensions(2048, 2049), Err(ImageRejection::TooLarge));
        // Wide-but-short: over the width cap (the area cap is implied by the
        // per-axis caps, this just exercises the backstop too).
        assert_eq!(check_dimensions(4096, 1024), Err(ImageRejection::TooLarge));
        // Zero dimensions are corrupt, not merely large.
        assert_eq!(check_dimensions(0, 1), Err(ImageRejection::Corrupt));
        assert_eq!(check_dimensions(1, 0), Err(ImageRejection::Corrupt));
    }

    #[test]
    fn validate_rejects_non_images_and_truncated_files() {
        assert_eq!(
            validate_logo_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\">"),
            Err(ImageRejection::Unsupported)
        );
        assert_eq!(
            validate_logo_image(b"not an image at all"),
            Err(ImageRejection::Unsupported)
        );
        // Magic prefix alone is not enough — the decoder must parse a header.
        assert_eq!(
            validate_logo_image(b"\x89PNG\r\n\x1a\n"),
            Err(ImageRejection::Corrupt)
        );
        assert_eq!(
            validate_logo_image(b"\xff\xd8\xff"),
            Err(ImageRejection::Corrupt)
        );
        assert_eq!(
            validate_logo_image(b"RIFF\x00\x00\x00\x00WEBP"),
            Err(ImageRejection::Corrupt)
        );
    }

    /// Real 4x3 PNG encoded by Pillow (83 bytes, verified decodable).
    const SMALL_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x04\x00\x00\x00\x03\x08\x06\x00\x00\x00\xb4\xf4\xae\xc6\x00\x00\x00\x1a\x49\x44\x41\x54\x78\xda\x63\xbc\xa3\xa1\xf1\x9f\x01\x09\x30\x1a\xa7\xcd\x44\x15\xd0\xb8\x83\xaa\x02\x00\xcb\xcd\x06\x8b\xc7\xdd\x8d\xe6\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
    /// Same PNG with one IDAT byte flipped: header/dimensions intact, pixel
    /// data corrupt (verified rejected by Pillow).
    const CORRUPT_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x04\x00\x00\x00\x03\x08\x06\x00\x00\x00\xb4\xf4\xae\xc6\x00\x00\x00\x1a\x49\x44\x41\x54\x78\xda\x63\xbc\xa3\xa1\xf1\x9f\x01\xf6\x30\x1a\xa7\xcd\x44\x15\xd0\xb8\x83\xaa\x02\x00\xcb\xcd\x06\x8b\xc7\xdd\x8d\xe6\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

    #[test]
    fn validate_accepts_a_real_png_and_rejects_its_corrupted_copy() {
        assert_eq!(validate_logo_image(SMALL_PNG), Ok("image/png"));
        // Dimensions are fine (4x3) — only the pixel data is corrupt, so this
        // proves the full decode runs and refuses corrupt files.
        assert_eq!(
            validate_logo_image(CORRUPT_PNG),
            Err(ImageRejection::Corrupt)
        );
    }
}
