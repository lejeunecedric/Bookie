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
use crate::calendar::writer::CalendarWriter;
use crate::config::RuntimeConfig;
use crate::db::Store;
use crate::email::drain::DrainGate;
use crate::email::manager::SmtpManager;

pub mod admin;
pub mod assets;
pub mod branding;
pub mod cron;
pub mod healthz;
pub mod middleware;
pub mod public;
pub mod templates;

/// Shared state. `clock` is injected so tests drive a fixed instant
/// (MoriNet injected-clock precedent). `rate` is the SEC-03 limiter map —
/// one shared fixed-window counter for every clone of the public Router.
/// `smtp_manager` owns the hot-swappable settings+transport snapshots.
/// Each drain/cron pass freezes one coherent snapshot; tests inject a manager
/// built around FakeTransport, never live SMTP. `drain_gate` is the PD-32
/// single-flight home shared by the 60 s tick (main.rs) and POST /api/cron/run.
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub cfg: Arc<RuntimeConfig>,
    pub calendar: Arc<dyn CalendarProvider>,
    pub clock: fn() -> DateTime<Utc>,
    pub rate: Arc<middleware::RateState>,
    pub login_rate: Arc<middleware::RateState>,
    pub smtp_manager: Arc<SmtpManager>,
    pub smtp_admin: Arc<admin::smtp::SmtpAdminState>,
    /// 05-05 write-back seam: one stateless writer shared by the drain
    /// tick and the cron endpoint (tests inject NoopWriter/FakeWriter).
    pub calendar_writer: Arc<dyn CalendarWriter>,
    pub drain_gate: Arc<DrainGate>,
}

/// Assemble the public router (slot page, book POST, confirmation, .ics,
/// htmx fragments, embedded assets) plus the 404 fallback. Everything
/// public lives in this single Router — the per-IP limiter wraps it here,
/// so no route may escape it (TM-P1-02). `/healthz` is the one exception:
/// it is merged AFTER the limiter layer so infrastructure probes are never
/// rate-limited (D-69).
pub fn build_router(state: AppState) -> Router {
    let limiter_state = state.clone();
    let limited = Router::new()
        // Embedded assets: three FIXED routes, exact-key lookup only
        // (TM-P1-04 — no path-parameter route under /static).
        .route("/static/css/app.css", get(assets::app_css))
        .route("/static/css/admin.css", get(assets::admin_css))
        .route("/static/js/htmx.min.js", get(assets::htmx_js))
        // 0012: the host logo — one FIXED route, exact lookup only
        // (TM-P1-04 style: no path parameter, nosniff on the response).
        .route("/branding/logo", get(branding::logo))
        .route("/h/{host_slug}/{event_slug}", get(public::slot_page))
        .route(
            "/h/{host_slug}/{event_slug}/slots",
            get(public::slots_fragment),
        )
        .route(
            "/h/{host_slug}/{event_slug}/form",
            get(public::form_fragment),
        )
        .route("/h/{host_slug}/{event_slug}/book", post(public::book))
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}",
            get(public::confirmation),
        )
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}/calendar.ics",
            get(public::calendar_ics),
        )
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}/cancel",
            get(public::cancel_booking),
        )
        // BOOK-04 catch-up (04-02): the confirmation page's tokenized
        // reschedule link (D-20 single emission path) resolves here — GET
        // renders the picker (read-side peek), POST performs the move.
        // Inside the limiter wrap like every public route (TM-P1-02).
        .route(
            "/h/{host_slug}/{event_slug}/book/{booking_id}/reschedule",
            get(public::reschedule_page).post(public::reschedule_submit),
        )
        // 04-06 / D-25: the operator drain trigger — inside the limiter
        // wrap like every route; auth is the handler's own (PD-40:
        // constant-time CRON_SECRET compare, 503-when-unset, bare 401).
        .route("/api/cron/run", post(cron::cron_run))
        .merge(admin::router(state.clone()))
        .fallback(public::not_found)
        .with_state(state.clone());
    // SEC-03: the limiter is the OUTERMOST layer on the whole public Router —
    // it runs before every handler and before any DB write. /static/* is kept
    // inside the wrap on purpose: one wrap means no route can escape the
    // limit (TM-P1-02); the fixed assets are cheap and browsers fetch them
    // once per cache lifetime, so 30 req/60 s never binds real visitors.
    let limited = limited.layer(axum::middleware::from_fn_with_state(
        limiter_state,
        middleware::rate_limit,
    ));
    // i18n lot: locale resolution is the OUTERMOST layer — applied last so
    // it runs before the rate limiter (even the 429 page carries the
    // visitor's exact `lang`) and wraps the admin group merged above:
    // public and admin pages share the one bounded `bookie_lang` cookie.
    let limited = limited.layer(axum::middleware::from_fn(middleware::locale));
    // D-69: /healthz is OUTSIDE the rate limiter — infrastructure probes
    // (k8s liveness/readiness, load balancers) must never be rate-limited.
    // It is also unauthenticated: probes carry no credentials.
    Router::new()
        .route("/healthz", get(healthz::healthz))
        .with_state(state)
        .merge(limited)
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
