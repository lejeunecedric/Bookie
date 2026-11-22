//! Availability vocab: weekly hours + date overrides.
//!
//! The typed forms live in `config` (single source of truth for both the
//! resolver and the engine); this module re-exports them under the engine's
//! names so `availability` stays self-describing without duplicating types.
//!
//! Inert until Phase 2 (D-01): the event-type rule fields `buffer_before_min`
//! / `buffer_after_min` / `min_notice_min` / `booking_window_days` are parsed
//! and stored but NOT applied by the engine — the engine's only time filters
//! are DST-gap exclusion, past-slot exclusion, and busy overlap.

/// Weekly hours in the host zone: `day_of_week` 0 = Monday .. 6 = Sunday,
/// `start_min`/`end_min` are minutes since midnight (host wall-clock).
pub use crate::config::WeeklyHours as WeeklyRule;
pub use crate::config::{DateOverride, OverrideKind};

/// The date override that applies to `day`, if any. `Blocked` closes the
/// day; `Custom` replaces that day's weekly hours (engine's `windows_for_day`
/// is the application point — this helper exists for callers that need to
/// inspect the override, e.g. admin surfaces).
pub fn override_for<'a>(
    overrides: &'a [DateOverride],
    day: chrono::NaiveDate,
) -> Option<&'a DateOverride> {
    overrides.iter().find(|o| o.date == day)
}
