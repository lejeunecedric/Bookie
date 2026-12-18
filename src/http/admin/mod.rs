//! Host authentication helpers. HTTP handlers live alongside this module in
//! the admin group; domain code remains independent of Axum.

pub mod auth;

pub use auth::router;
