//! Pure availability engine (ARCHITECTURE Pattern 1). No I/O, no async,
//! clock injected. Module convention: never imports axum.

pub mod engine;
pub mod rules;
pub mod tz;

pub use engine::{DayPart, OpenSlot, SlotSpec, compute_slots, group_by_day_part};
pub use tz::{day_boundaries_in_zone, local_to_utc, utc_to_local, visitor_zone_or_default};
