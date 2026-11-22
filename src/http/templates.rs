//! askama 0.16 → axum bridge. askama 0.16 has NO axum/IntoResponse feature
//! (verified against the published crates.io feature list 2026-11-20), so we
//! ship the thin `HtmlTemplate` newtype the skeleton locked.

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

/// Render an askama template as `text/html`; a render failure is a 500 with
/// the UI-SPEC generic error copy (never a blank page, never a panic).
pub struct HtmlTemplate<T: Template>(pub T);

impl<T: Template> IntoResponse for HtmlTemplate<T> {
    fn into_response(self) -> Response {
        match self.0.render() {
            Ok(html) => Html(html).into_response(),
            Err(e) => {
                tracing::error!(error = %e, "template render failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    crate::http::public::SERVER_ERROR_COPY,
                )
                    .into_response()
            }
        }
    }
}
