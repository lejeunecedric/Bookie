//! Calendar busy-interval provider seam (ARCHITECTURE: `CalendarProvider`).
//!
//! Phase 1 is calendar-blind: [`NoopProvider`] returns no busy intervals and
//! the trait is injected as `Arc<dyn CalendarProvider>` into `AppState` so
//! Phase 2 can swap in a CalDAV implementation without reshaping (MoriNet
//! `EmailSender` injection precedent).

use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub mod discovery;
pub mod ssrf;

/// A busy interval on the host's calendar, as UTC instants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Interval {
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Self {
        Self { start, end }
    }

    /// Half-open overlap test: `[self.start, self.end) ∩ [other.start, other.end) ≠ ∅`.
    pub fn overlaps(&self, other: &Interval) -> bool {
        self.start < other.end && other.start < self.end
    }
}

/// Source of the host's busy intervals for a UTC time range.
#[async_trait]
pub trait CalendarProvider: Send + Sync {
    /// Busy intervals overlapping `[from, to)`. Implementations must be
    /// fail-closed at the call site: an error means "show no slots", never
    /// "assume free" (ARCHITECTURE Pattern 3).
    async fn busy_intervals(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<Interval>;
}

/// Phase 1 stub: always free (calendar-blind per the phase boundary).
pub struct NoopProvider;

#[async_trait]
impl CalendarProvider for NoopProvider {
    async fn busy_intervals(&self, _from: DateTime<Utc>, _to: DateTime<Utc>) -> Vec<Interval> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[tokio::test]
    async fn noop_provider_returns_no_intervals() {
        let p = NoopProvider;
        let from = Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2026, 12, 8, 0, 0, 0).unwrap();
        assert!(p.busy_intervals(from, to).await.is_empty());
    }

    #[test]
    fn interval_overlap_is_half_open() {
        let a = Interval::new(
            Utc.with_ymd_and_hms(2026, 12, 7, 9, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 7, 9, 30, 0).unwrap(),
        );
        let touching = Interval::new(a.end, Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap());
        assert!(
            !a.overlaps(&touching),
            "back-to-back intervals must not overlap"
        );
        let inside = Interval::new(
            Utc.with_ymd_and_hms(2026, 12, 7, 9, 15, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 7, 9, 45, 0).unwrap(),
        );
        assert!(a.overlaps(&inside));
    }
}
