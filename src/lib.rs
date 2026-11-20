//! Bookie — self-hosted meeting scheduler library root.
//!
//! Module convention (from the SaussuNet "lib has zero HTTP deps" rule):
//! `availability/`, `booking/`, `db/`, `calendar/` never import axum; only
//! `http/` and the binary do.

pub mod calendar;
pub mod config;
pub mod secrets;
