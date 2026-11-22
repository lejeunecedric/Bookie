//! Domain errors for the booking path (SaussuNet error taxonomy: typed
//! thiserror enum in the lib; variants carry only pre-sanitized strings —
//! nothing secret rides Display into logs). HTTP mapping lives in `http`.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum BookingError {
    /// The slot is already claimed by an active booking — the UNIQUE arbiter
    /// (ux_bookings_slot) or the in-transaction overlap re-check said so.
    /// Mapped to 409 in the http layer (UI-SPEC 409 copy).
    #[error("slot already taken")]
    SlotTaken,
    /// Slot is in the past (min-notice / booking-window rules arrive Phase 2).
    #[error("slot is outside the bookable window")]
    OutsideWindow,
    /// Unknown or inactive event slug. Mapped to 404.
    #[error("unknown event type")]
    UnknownEvent,
    /// The requested local time is not a generated slot (off-grid, DST gap,
    /// closed day, or unparseable).
    #[error("invalid slot")]
    InvalidSlot,
    #[error("database error")]
    Db(#[from] crate::db::DbError),
}
