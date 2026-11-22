//! Availability vocab: weekly hours + date overrides.
//!
//! The typed forms live in `config` (single source of truth for both the
//! resolver and the engine); this module re-exports them under the engine's
//! names so `availability` stays self-describing without duplicating types.

/// Weekly hours in the host zone: `day_of_week` 0 = Monday .. 6 = Sunday,
/// `start_min`/`end_min` are minutes since midnight (host wall-clock).
pub use crate::config::WeeklyHours as WeeklyRule;
pub use crate::config::{DateOverride, OverrideKind};
