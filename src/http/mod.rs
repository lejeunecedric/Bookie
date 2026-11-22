//! HTTP layer: AppState + router assembly. The only module tree allowed to
//! know about axum besides `main.rs` (module convention from the skeleton).
//! Public group only in Phase 1 — 01-04 wraps this same group with the
//! rate limiter (TM-P1-02), so nothing public may live outside it.

use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Router, http::StatusCode};
use chrono::{DateTime, Utc};

use crate::booking::error::BookingError;
use crate::calendar::CalendarProvider;
use crate::config::RuntimeConfig;
use crate::db::Store;

pub mod public;
pub mod templates;

/// Shared state. `clock` is injected so tests drive a fixed instant
/// (MoriNet injected-clock precedent).
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub cfg: Arc<RuntimeConfig>,
    pub calendar: Arc<dyn CalendarProvider>,
    pub clock: fn() -> DateTime<Utc>,
}

/// Assemble the public router (slot page, book POST, confirmation, .ics)
/// plus the 404 fallback.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/h/{host_slug}/{event_slug}", get(public::slot_page))
        .route("/h/{host_slug}/{event_slug}/book", post(public::book))
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}",
            get(public::confirmation),
        )
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}/calendar.ics",
            get(public::calendar_ics),
        )
        .fallback(public::not_found)
        .with_state(state)
}

/// Domain-error → HTTP mapping (kept out of `booking/` so the domain stays
/// axum-free; SaussuNet error-taxonomy split). SlotTaken is 409 per UI-SPEC;
/// the book handler re-renders the slot page with the inline copy instead of
/// using this fallback, which covers any other call site.
impl IntoResponse for BookingError {
    fn into_response(self) -> Response {
        match self {
            BookingError::SlotTaken => {
                (StatusCode::CONFLICT, public::SLOT_TAKEN_COPY).into_response()
            }
            BookingError::UnknownEvent => public::not_found_response(),
            BookingError::InvalidSlot | BookingError::OutsideWindow => (
                StatusCode::UNPROCESSABLE_ENTITY,
                public::GENERIC_SUBMIT_COPY,
            )
                .into_response(),
            BookingError::Db(e) => {
                // Display carries only sanitized text; never the SQL.
                tracing::error!(error = %e, "booking db error");
                (StatusCode::INTERNAL_SERVER_ERROR, public::SERVER_ERROR_COPY).into_response()
            }
        }
    }
}
