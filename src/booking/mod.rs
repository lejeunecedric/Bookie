//! Booking domain: the ONLY writer of bookings lives in `service`.
//! Module convention: never imports axum (HTTP mapping is in `http`).

pub mod error;
pub mod service;
pub mod tokens;
