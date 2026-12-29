//! Authenticated host branding management (migration 0012): upload / delete
//! the raster logo, pick the persistent banner position (left/right), and
//! set the optional public site name (trimmed, 100 characters max, empty
//! clears — shown in the public banner with or without a logo).
//!
//! Security contract:
//! - every route sits behind `authenticate` (session cookie) like the other
//!   admin surfaces;
//! - every POST re-verifies the CSRF token with the same constant-time
//!   sha256 comparison the other admin handlers use;
//! - the upload body is capped DURING parsing (512 KiB logo + 64 KiB
//!   multipart framing slack) via `DefaultBodyLimit` on the upload route —
//!   axum's `Multipart` extractor streams through the limited body, so
//!   unbounded input is never buffered;
//! - the image is validated with a real decoder (PNG/JPEG/WebP only — SVG
//!   and everything else rejected): the dimensions are read from the header
//!   and rejected BEFORE pixel decoding (2048 px per axis, 4 194 304 pixels
//!   total), then the full decode runs under an allocation cap so corrupt or
//!   truncated files are refused; the client-supplied Content-Type is never
//!   trusted or stored;
//! - multipart framing is parsed by axum's `Multipart` extractor (multer,
//!   the proven parser behind the `multipart` feature) instead of a
//!   hand-rolled parser; field discipline (exactly one `csrf` text field
//!   and one `logo` file field, nothing else) is enforced in the handler
//!   on top of it.

use askama::Template;
use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use crate::db::models;
use crate::http::AppState;
use crate::http::branding::{
    ImageRejection, MAX_LOGO_BYTES, MAX_LOGO_DIMENSION, validate_logo_image,
};
use crate::http::templates::{HtmlTemplate, accent_css};
use crate::i18n::AdminCopy;

use super::auth::{AdminSession, authenticate, constant_time_eq};

/// Upload body cap: the 512 KiB logo plus slack for multipart framing
/// (boundaries, part headers, the CSRF field). Enforced by
/// `DefaultBodyLimit` on the upload route — axum's `Multipart` extractor
/// streams through the limited body, so an oversized request fails with
/// 413 mid-parse. The logo field itself is re-checked against
/// MAX_LOGO_BYTES after parsing.
const MAX_UPLOAD_BODY_BYTES: usize = MAX_LOGO_BYTES + 64 * 1024;

#[derive(Template)]
#[template(path = "admin/branding.html")]
struct BrandingView {
    accent_css: String,
    csrf_token: String,
    nav_active: &'static str,
    has_logo: bool,
    logo_content_type: Option<String>,
    position: String,
    /// Current site name for the input value (`""` when unset).
    site_name: String,
    error: Option<String>,
    /// Shell copy table for the request locale (i18n lot).
    t: &'static AdminCopy,
}

#[derive(Deserialize)]
struct PositionForm {
    csrf: String,
    position: String,
}

#[derive(Deserialize)]
struct SiteNameForm {
    csrf: String,
    #[serde(default)]
    site_name: String,
}

#[derive(Deserialize)]
struct DeleteForm {
    csrf: String,
    #[serde(default)]
    confirm: String,
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/admin/branding", get(page))
        .route(
            "/admin/branding/logo",
            post(upload_logo).layer(DefaultBodyLimit::max(MAX_UPLOAD_BODY_BYTES)),
        )
        .route("/admin/branding/logo/delete", post(delete_logo))
        .route("/admin/branding/position", post(set_position))
        .route("/admin/branding/name", post(set_site_name))
        .route_layer(axum::middleware::from_fn_with_state(state, authenticate))
}

fn authorized(session: &AdminSession, csrf: &str) -> bool {
    constant_time_eq(
        models::sha256_hex(csrf).as_bytes(),
        session.row.csrf_hash.as_bytes(),
    )
}

async fn page(State(state): State<AppState>, session: AdminSession) -> Response {
    render(&state, &session, None, StatusCode::OK).await
}

/// POST /admin/branding/logo — multipart upload (fields: `csrf` text,
/// `logo` file). The body is capped by `DefaultBodyLimit` on the route
/// (413 on overflow); framing is parsed by axum's `Multipart` (multer) —
/// its errors map to 400 (malformed) or 413 (limit) via their own
/// `IntoResponse`. Field discipline mirrors the old strict parser:
/// exactly one `csrf` text field and one `logo` file field; unknown,
/// mistyped or duplicate fields are rejected with 400. The image is fully
/// validated with a real decoder (dimensions checked on the header before
/// decoding, then a capped full decode) — never from part headers.
async fn upload_logo(
    State(state): State<AppState>,
    session: AdminSession,
    mut multipart: Multipart,
) -> Response {
    let mut csrf: Option<String> = None;
    let mut logo: Option<Vec<u8>> = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => return error.into_response(),
        };
        let name = field.name().unwrap_or_default().to_string();
        let is_file = field.file_name().is_some();
        let data = match field.bytes().await {
            Ok(data) => data,
            Err(error) => return error.into_response(),
        };
        match (name.as_str(), is_file) {
            ("csrf", false) if csrf.is_none() => {
                csrf = String::from_utf8(data.to_vec()).ok();
            }
            ("logo", true) if logo.is_none() => logo = Some(data.to_vec()),
            // Unknown, mistyped or duplicate fields are rejected outright.
            _ => return StatusCode::BAD_REQUEST.into_response(),
        }
    }
    if !csrf.is_some_and(|csrf| authorized(&session, &csrf)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let Some(logo) = logo else {
        return render(
            &state,
            &session,
            Some(t.branding_error_logo_missing.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    };
    if logo.is_empty() || logo.len() > MAX_LOGO_BYTES {
        return render(
            &state,
            &session,
            Some(t.branding_error_logo_size.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let content_type = match validate_logo_image(&logo) {
        Ok(content_type) => content_type,
        Err(ImageRejection::Unsupported) => {
            return render(
                &state,
                &session,
                Some(t.branding_error_unsupported.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
        Err(ImageRejection::Corrupt) => {
            return render(
                &state,
                &session,
                Some(t.branding_error_corrupt.into()),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
        Err(ImageRejection::TooLarge) => {
            return render(
                &state,
                &session,
                Some(format!(
                    "{}{MAX_LOGO_DIMENSION}x{MAX_LOGO_DIMENSION}{}",
                    t.branding_error_dimensions_prefix, t.branding_error_dimensions_suffix
                )),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
    };
    match models::set_branding_logo(state.store.pool(), content_type, &logo).await {
        Ok(()) => Redirect::to("/admin/branding").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "branding logo save failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// POST /admin/branding/logo/delete — CSRF + explicit confirm, matching the
/// email-template delete contract.
async fn delete_logo(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<DeleteForm>,
) -> Response {
    if !authorized(&session, &form.csrf) || !form.confirm.eq_ignore_ascii_case("yes") {
        return StatusCode::FORBIDDEN.into_response();
    }
    match models::clear_branding_logo(state.store.pool()).await {
        Ok(()) => Redirect::to("/admin/branding").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "branding logo deletion failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// POST /admin/branding/position — persist left/right (validated here; the
/// migration CHECK is the backstop).
async fn set_position(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<PositionForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    if form.position != "left" && form.position != "right" {
        return render(
            &state,
            &session,
            Some(t.branding_error_position.into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    match models::set_branding_position(state.store.pool(), &form.position).await {
        Ok(()) => Redirect::to("/admin/branding").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "branding position save failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// POST /admin/branding/name — persist the optional public site name.
/// External whitespace is trimmed; an empty (or whitespace-only) value
/// clears the name; more than MAX_SITE_NAME_CHARS characters is rejected
/// with 422 and nothing is persisted. The stored value is rendered
/// HTML-escaped by Askama on the public page.
async fn set_site_name(
    State(state): State<AppState>,
    session: AdminSession,
    Form(form): Form<SiteNameForm>,
) -> Response {
    if !authorized(&session, &form.csrf) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let t = session.locale.admin_copy();
    let trimmed = form.site_name.trim();
    if trimmed.chars().count() > models::MAX_SITE_NAME_CHARS {
        return render(
            &state,
            &session,
            Some(format!(
                "{}{}{}",
                t.branding_error_name_prefix,
                models::MAX_SITE_NAME_CHARS,
                t.branding_error_name_suffix
            )),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    }
    let site_name = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    };
    match models::set_branding_site_name(state.store.pool(), site_name).await {
        Ok(()) => Redirect::to("/admin/branding").into_response(),
        Err(error) => {
            tracing::error!(error = %error, "branding site name save failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn render(
    state: &AppState,
    session: &AdminSession,
    error: Option<String>,
    status: StatusCode,
) -> Response {
    let row = match models::branding(state.store.pool()).await {
        Ok(row) => row,
        Err(error) => {
            tracing::error!(error = %error, "branding lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    (
        status,
        HtmlTemplate(BrandingView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            csrf_token: session.csrf_token.clone(),
            nav_active: "branding",
            has_logo: row.logo_blob.is_some(),
            logo_content_type: row.logo_content_type,
            position: row.logo_position,
            site_name: row.site_name.unwrap_or_default(),
            error,
            t: session.locale.admin_copy(),
        }),
    )
        .into_response()
}
