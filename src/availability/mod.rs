//! Pure availability engine (ARCHITECTURE Pattern 1). No I/O, no async,
//! clock injected. Module convention: never imports axum.

pub mod engine;
pub mod rules;
pub mod tz;

pub use engine::{OpenSlot, SlotSpec, compute_slots};
pub use tz::local_to_utc;
