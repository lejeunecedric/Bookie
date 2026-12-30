//! Host authentication helpers. HTTP handlers live alongside this module in
//! the admin group; domain code remains independent of Axum.

pub mod auth;
pub mod availability;
pub mod bookings;
pub mod branding;
pub mod calendars;
pub mod event_types;
pub mod smtp;
pub mod templates;
pub mod troubleshoot;

pub use auth::{authenticate, constant_time_eq};

use axum::Router;

use super::AppState;

/// Admin group router: login/logout/dashboard (06-01) plus the authenticated
/// dashboard CRUD surfaces (06-02). Each sub-router applies its own
/// `authenticate` layer; nothing here is mounted unauthenticated.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .merge(auth::router(state.clone()))
        .merge(availability::router(state.clone()))
        .merge(bookings::router(state.clone()))
        .merge(branding::router(state.clone()))
        .merge(calendars::router(state.clone()))
        .merge(event_types::router(state.clone()))
        .merge(smtp::router(state.clone()))
        .merge(templates::router(state.clone()))
        .merge(troubleshoot::router(state))
}
