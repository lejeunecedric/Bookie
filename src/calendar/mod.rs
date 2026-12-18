//! Calendar busy-interval provider seam (ARCHITECTURE: `CalendarProvider`).
//!
//! Phase 1 is calendar-blind: [`NoopProvider`] returns no busy intervals and
//! the trait is injected as `Arc<dyn CalendarProvider>` into `AppState` so
//! Phase 2 can swap in a CalDAV implementation without reshaping (MoriNet
//! `EmailSender` injection precedent).
//!
//! Phase 2 (02-03) evolves the seam per research §4.3 / correction C5: the
//! Phase 1 Vec-returning provider signature cannot express the
//! BOOK-06 fail-closed states (D-13), so the trait method is now
//! [`CalendarProvider::busy_read`] returning `Result<BusyRead, ProviderError>`
//! — intervals plus a [`CalendarHealth`] verdict the call site must honor.
//! The injection seam itself is unchanged.

use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub mod cache;
pub mod caldav;
pub mod discovery;
pub mod reconcile;
pub mod rrule;
pub mod saga;
pub mod ssrf;
/// 05-02 (CAL-05): the write-back seam — a SEPARATE trait from the read
/// seam above (PD-45), so `CalendarProvider`'s fail-closed contract (D-13)
/// and its wiremock tests stay untouched. Exports: `CalendarWriter`,
/// `CaldavWriter`, `WriteOutcome`, `ReadOutcome`, `NoopWriter`.
pub mod writer;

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

/// Connection health behind a [`BusyRead`], per research §4.3 (PD-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarHealth {
    /// Every busy-calendar read succeeded (or was served from fresh cache).
    Healthy,
    /// At least one enabled connection failed with no fresh cache backing —
    /// the call site MUST fail closed (D-13 strict global: zero slots).
    Unreachable { detail: String },
    /// Some calendars failed, but fresh cache/intervals keep the page honest.
    Partial { failed: usize },
}

/// The result of one busy read: merged UTC intervals plus the health verdict.
#[derive(Debug, Clone)]
pub struct BusyRead {
    pub intervals: Vec<Interval>,
    pub health: CalendarHealth,
}

/// Provider failures. `Display` and `Debug` NEVER embed URLs with userinfo
/// or credentials (TM-P2-11): the `String` payloads are constructed by
/// bookie code from status codes and SSRF verdicts only.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("calendar authentication failed (401)")]
    Auth,
    #[error("calendar not found (404)")]
    NotFound,
    #[error("calendar access forbidden (403)")]
    Forbidden,
    #[error("calendar request timed out")]
    Timeout,
    #[error("calendar response could not be parsed")]
    Parse,
    #[error("calendar server rate-limited the request (429)")]
    RateLimited,
    #[error("calendar request blocked by the SSRF guard: {0}")]
    Blocked(String),
    #[error("calendar network failure: {0}")]
    Network(String),
}

impl ProviderError {
    /// Short stable name persisted to `calendar_connections.last_error` —
    /// never carries payloads (TM-P2-11: no URLs, no headers, no secrets).
    #[must_use]
    pub fn variant_name(&self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::Timeout => "timeout",
            Self::Parse => "parse",
            Self::RateLimited => "rate_limited",
            Self::Blocked(_) => "blocked",
            Self::Network(_) => "network",
        }
    }
}

/// Source of the host's busy intervals for a UTC time range.
#[async_trait]
pub trait CalendarProvider: Send + Sync {
    /// Busy intervals overlapping `[from, to)` plus the health verdict.
    ///
    /// Fail-closed contract (D-13 / BOOK-06, ARCHITECTURE Pattern 3): an
    /// `Err` or [`CalendarHealth::Unreachable`] means "show no slots",
    /// never "assume free". The old Phase 1 Vec-returning signature could
    /// not express those states (research §4.3 / C5).
    async fn busy_read(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<BusyRead, ProviderError>;
}

/// Phase 1 stub, kept as the calendar-less provider: always free, healthy.
pub struct NoopProvider;

#[async_trait]
impl CalendarProvider for NoopProvider {
    async fn busy_read(
        &self,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<BusyRead, ProviderError> {
        Ok(BusyRead {
            intervals: Vec::new(),
            health: CalendarHealth::Healthy,
        })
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
        let read = p.busy_read(from, to).await.expect("noop never fails");
        assert!(read.intervals.is_empty());
        assert_eq!(read.health, CalendarHealth::Healthy);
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
