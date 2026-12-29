//! The real CalDAV provider (02-03; research §1.2/§1.4, PD-8..PD-12).
//!
//! `busy_read` per calendar: TTL cache read-through ([`super::cache`], PD-10)
//! → `calendar-query` REPORT via the 02-02 resolve-then-pin client →
//! 207 multistatus parse (quick-xml 0.42, discovery's idiom) → the §1.4
//! expansion pipeline, delegated to the PURE [`super::rrule`] module (02-04:
//! EXDATE value forms, RECURRENCE-ID/RDATE merge, occurrence caps, DST
//! anchoring) → merged UTC intervals → cache upsert + connection status
//! write. Failures fail closed (D-13): the health aggregation decides
//! `Healthy` / `Partial` / `Unreachable` for the render path, and an
//! unparseable event or unknown TZID blocks the whole window (PD-12 — "a
//! missing event is time that looks free").
//!
//! Server-side time-range filtering is never trusted (Radicale time-range
//! bugs, Zoho empty `calendar-data`): every occurrence is re-filtered
//! client-side to `[from, to)`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::calendar::{
    BusyRead, CalendarHealth, CalendarProvider, Interval, ProviderError, cache, rrule, ssrf,
};
use crate::config::RuntimeConfig;
use crate::db::{Store, models};

/// TM-P2-10: REPORT response bodies are capped — larger bodies are a Parse
/// error (fail-closed), never a buffer bomb. Content-Length is a hint; the
/// stream is capped regardless.
pub const MAX_CALDAV_BODY_BYTES: usize = 10 * 1024 * 1024;

/// TM-P2-10: XML event budget on top of the body cap — bounds parse work.
const MAX_XML_EVENTS: u64 = 1_000_000;

/// Real provider: reads the host's busy calendars from CalDAV.
/// PD-16: in-flight refreshes per (connection, window) — the single-flight
/// dedup map. A type alias keeps the struct field readable (clippy:
/// `type_complexity`).
type FlightMap = HashMap<(i64, (String, String)), Arc<tokio::sync::OnceCell<ConnectionRefresh>>>;

pub struct CaldavProvider {
    store: Arc<Store>,
    cfg: Arc<RuntimeConfig>,
    /// PD-16: single-flight dedup — one in-flight refresh per
    /// (connection, window); N concurrent pageviews fire ≤1 REPORT.
    flights: tokio::sync::Mutex<FlightMap>,
    /// PD-14: per-connection last provider-request instant (in-memory, per
    /// boot) — enforces the ≥1 s request floor (iCloud quirk). The persisted
    /// backoff (`backoff_until`) is separate and survives restarts.
    last_request: tokio::sync::Mutex<HashMap<i64, Instant>>,
}

impl CaldavProvider {
    #[must_use]
    pub fn new(store: Arc<Store>, cfg: Arc<RuntimeConfig>) -> Self {
        Self {
            store,
            cfg,
            flights: tokio::sync::Mutex::new(HashMap::new()),
            last_request: tokio::sync::Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl CalendarProvider for CaldavProvider {
    /// See the trait contract: `Err`/`Unreachable` ⇒ fail closed (D-13).
    async fn busy_read(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<BusyRead, ProviderError> {
        let pool = self.store.pool();
        // 02-VERIFICATION Gap 1 (fail-closed on boot-discovery failure): an
        // ENABLED connection with ZERO calendars rows means boot discovery
        // failed (or yielded nothing) — its busy time is UNKNOWN, and the
        // page must NOT render stale-open slots. CaldavProvider is only
        // booted when [[caldav]] is configured, so this check IS the gap's
        // fix; D-13 strict-global applies page-wide. Genuinely calendar-less
        // installs (no enabled connections) and all-excluded connections
        // (calendars rows exist with check_busy = 0) keep the green state.
        let unseeded = models::count_enabled_connections_without_calendars(pool)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "enabled-connection-without-calendars check failed");
                ProviderError::Network("database unavailable".into())
            })?;
        if unseeded > 0 {
            return Ok(BusyRead {
                intervals: Vec::new(),
                health: CalendarHealth::Unreachable {
                    detail: "discovery_incomplete".to_string(),
                },
            });
        }
        let rows = models::busy_calendars(pool).await.map_err(|e| {
            tracing::warn!(error = %e, "busy_calendars query failed");
            ProviderError::Network("database unavailable".into())
        })?;
        if rows.is_empty() {
            // Green-state guarantee: calendar-less installs behave exactly
            // like Phase 1 (empty busy, Healthy).
            return Ok(BusyRead {
                intervals: Vec::new(),
                health: CalendarHealth::Healthy,
            });
        }
        let host_zone = self.cfg.host.timezone;
        let range_start = cache::format_instant(from);
        let range_end = cache::format_instant(to);

        // Group by connection (query order is stable) for per-connection
        // status writes and health aggregation.
        let mut groups: Vec<(i64, Vec<&models::BusyCalendarRow>)> = Vec::new();
        for row in &rows {
            match groups.iter_mut().find(|(id, _)| *id == row.connection_id) {
                Some((_, cals)) => cals.push(row),
                None => groups.push((row.connection_id, vec![row])),
            }
        }

        let mut all: Vec<Interval> = Vec::new();
        let mut failed_total = 0usize;
        let mut unreachable_detail: Option<String> = None;

        for (conn_id, cals) in &groups {
            // PD-16 single-flight: N concurrent pageviews on one
            // (connection, window) fire ≤1 REPORT — the first caller performs
            // the refresh (cache check, fetch, expansion, cache upsert,
            // status + backoff persistence); concurrent callers await the
            // shared result.
            let refresh = self
                .refresh_shared(
                    pool,
                    *conn_id,
                    cals,
                    from,
                    to,
                    host_zone,
                    &range_start,
                    &range_end,
                )
                .await;
            // Health aggregation (D-13): failures + no fresh cache ⇒
            // Unreachable dominates; failures + fresh cache ⇒ Partial.
            if refresh.failures > 0 {
                failed_total += refresh.failures;
                let fresh = cache::has_any_fresh_cache(pool, *conn_id, cache::BUSY_CACHE_TTL_SECS)
                    .await
                    .unwrap_or(false);
                if !fresh {
                    // D-13 strict global: no fresh cache for this connection.
                    unreachable_detail.get_or_insert(
                        refresh
                            .first_error_variant
                            .unwrap_or("unreachable")
                            .to_string(),
                    );
                }
            }
            all.extend(refresh.intervals);
        }

        let health = if let Some(detail) = unreachable_detail {
            CalendarHealth::Unreachable { detail }
        } else if failed_total > 0 {
            CalendarHealth::Partial {
                failed: failed_total,
            }
        } else {
            CalendarHealth::Healthy
        };
        Ok(BusyRead {
            intervals: rrule::merge_intervals(all),
            health,
        })
    }
}

/// PD-14: per-connection minimum spacing between provider requests
/// (in-memory, per boot; the persisted backoff is separate).
const REQUEST_FLOOR: Duration = Duration::from_secs(1);

/// One per-connection refresh result, shared by all single-flight waiters
/// (PD-16). `intervals` are the merged window intervals (fresh or cached);
/// `failures` + `first_error_variant` feed the health aggregation.
#[derive(Clone)]
struct ConnectionRefresh {
    intervals: Vec<Interval>,
    failures: usize,
    /// `ProviderError::variant_name()` of the FIRST failure — the stable
    /// identifier, never a URL (TM-P2-11).
    first_error_variant: Option<&'static str>,
}

/// A per-calendar fetch failure with the parsed `Retry-After` (PD-14) when
/// the provider sent one with a 429/5xx.
struct FetchFailure {
    error: ProviderError,
    retry_after: Option<Duration>,
}

/// What one calendar's fetch produced, plus the updated free-busy capability
/// flag (PD-15) after this fetch.
struct CalendarFetch {
    intervals: Vec<Interval>,
    free_busy_supported: Option<bool>,
}

/// Verdict of one free-busy-query attempt (PD-15): only `Trusted` intervals
/// may be served; `Rejected` (4xx/5xx) sticks the capability flag to 0;
/// `Untrusted` (200 but unparseable/empty-from-non-empty input) falls back
/// without sticking the flag to 1; `Transient` keeps the flag as-is.
enum FreeBusyVerdict {
    Trusted(Vec<Interval>),
    Untrusted,
    Rejected,
    Transient,
}

impl CaldavProvider {
    /// PD-16: single-flight wrapper — the first caller for a
    /// (connection, window) key performs `refresh_once`; concurrent callers
    /// await the same shared result. The flight is retired once resolved
    /// (idempotently — only by a caller that still owns the entry).
    #[allow(clippy::too_many_arguments)]
    async fn refresh_shared(
        &self,
        pool: &sqlx::sqlite::SqlitePool,
        conn_id: i64,
        cals: &[&models::BusyCalendarRow],
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        host_zone: Tz,
        range_start: &str,
        range_end: &str,
    ) -> ConnectionRefresh {
        let key = (conn_id, (range_start.to_string(), range_end.to_string()));
        let cell = {
            let mut map = self.flights.lock().await;
            map.entry(key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new()))
                .clone()
        };
        let result = cell
            .get_or_init(|| async {
                self.refresh_once(
                    pool,
                    conn_id,
                    cals,
                    from,
                    to,
                    host_zone,
                    range_start,
                    range_end,
                )
                .await
            })
            .await;
        {
            let mut map = self.flights.lock().await;
            if map
                .get(&key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &cell))
            {
                map.remove(&key);
            }
        }
        result.clone()
    }

    /// The leader's work (PD-14 + PD-15): gate on the persisted backoff,
    /// then per calendar serve from cache or fetch (free-busy fast path →
    /// calendar-query fallback), upsert the cache, and persist the
    /// resilience state. Single-flight ⇒ exactly one caller runs this.
    #[allow(clippy::too_many_arguments)]
    async fn refresh_once(
        &self,
        pool: &sqlx::sqlite::SqlitePool,
        conn_id: i64,
        cals: &[&models::BusyCalendarRow],
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        host_zone: Tz,
        range_start: &str,
        range_end: &str,
    ) -> ConnectionRefresh {
        let resilience = models::connection_resilience(pool, conn_id)
            .await
            .unwrap_or(None);
        // PD-14 gate: while `now < backoff_until`, skip the provider entirely
        // — serve fresh cache or fail closed (D-13). No status write and no
        // counter change: `last_error` stays set for the dashboard.
        if let Some(until) = resilience.as_ref().and_then(|r| r.backoff_until.as_deref())
            && let Ok(until_dt) = DateTime::parse_from_rfc3339(until)
            && until_dt.with_timezone(&Utc) > Utc::now()
        {
            let mut intervals = Vec::new();
            let mut failures = 0usize;
            for cal in cals {
                match cache::cached_busy(
                    pool,
                    cal.calendar_id,
                    range_start,
                    range_end,
                    cache::BUSY_CACHE_TTL_SECS,
                )
                .await
                {
                    Ok(Some(cached)) => intervals.extend(cached),
                    _ => failures += 1,
                }
            }
            return ConnectionRefresh {
                intervals,
                failures,
                first_error_variant: None,
            };
        }
        // Normal path: per calendar, cache first (PD-9/PD-10: a fresh cache
        // hit is the ONLY path that serves while a provider is down), then
        // fetch.
        let mut all: Vec<Interval> = Vec::new();
        let mut failures = 0usize;
        let mut first_variant: Option<&'static str> = None;
        let mut first_retry_after: Option<Duration> = None;
        let mut fetched_any = false;
        let mut flag = resilience.as_ref().and_then(|r| r.free_busy_supported);
        for cal in cals {
            if let Ok(Some(cached)) = cache::cached_busy(
                pool,
                cal.calendar_id,
                range_start,
                range_end,
                cache::BUSY_CACHE_TTL_SECS,
            )
            .await
            {
                all.extend(cached);
                continue;
            }
            fetched_any = true;
            match self
                .fetch_busy_for_calendar(cal, from, to, host_zone, flag)
                .await
            {
                Ok(fetched) => {
                    flag = fetched.free_busy_supported;
                    if let Err(e) = cache::upsert_busy(
                        pool,
                        cal.calendar_id,
                        range_start,
                        range_end,
                        &fetched.intervals,
                    )
                    .await
                    {
                        tracing::warn!(error = %e, "busy_cache upsert failed — continuing");
                    }
                    all.extend(fetched.intervals);
                }
                Err(f) => {
                    // Log the variant only — never the URL (TM-P2-11).
                    tracing::warn!(
                        error_variant = f.error.variant_name(),
                        "calendar fetch failed — health aggregation is fail-closed (D-13)"
                    );
                    failures += 1;
                    if first_variant.is_none() {
                        first_variant = Some(f.error.variant_name());
                        first_retry_after = f.retry_after;
                    }
                }
            }
        }
        // Persist the resilience state (best effort — never fails the render;
        // single-flight ⇒ exactly one writer per connection per flight).
        if failures > 0 {
            let consecutive = resilience
                .as_ref()
                .map_or(1, |r| r.consecutive_failures.saturating_add(1));
            let delay = backoff_delay(consecutive, first_retry_after);
            let until = Utc::now()
                + chrono::Duration::try_seconds(delay.as_secs() as i64).unwrap_or_default();
            let until_str = until.format("%Y-%m-%dT%H:%M:%SZ").to_string();
            if let Err(e) =
                models::set_connection_backoff(pool, conn_id, Some(&until_str), consecutive).await
            {
                tracing::warn!(error = %e, "set_connection_backoff failed");
            }
            let name = first_variant.unwrap_or("network");
            if let Err(e) = models::set_connection_status(pool, conn_id, None, Some(name)).await {
                tracing::warn!(error = %e, "set_connection_status(error) failed");
            }
        } else if fetched_any {
            if let Err(e) = models::set_connection_backoff(pool, conn_id, None, 0).await {
                tracing::warn!(error = %e, "set_connection_backoff reset failed");
            }
            let now = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            if let Err(e) = models::set_connection_status(pool, conn_id, Some(&now), None).await {
                tracing::warn!(error = %e, "set_connection_status(sync) failed");
            }
        }
        ConnectionRefresh {
            intervals: all,
            failures,
            first_error_variant: first_variant,
        }
    }

    /// One calendar's fetch: the free-busy fast path when the capability
    /// flag allows it (PD-15), otherwise calendar-query. A failed fast path
    /// falls back to calendar-query, so its absence NEVER produces
    /// Unreachable (research §1.3).
    async fn fetch_busy_for_calendar(
        &self,
        cal: &models::BusyCalendarRow,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        host_zone: Tz,
        flag: Option<bool>,
    ) -> Result<CalendarFetch, FetchFailure> {
        if flag == Some(false) {
            // Sticky unsupported: calendar-query only, never re-probe.
            let intervals = self.fetch_calendar_busy(cal, from, to, host_zone).await?;
            return Ok(CalendarFetch {
                intervals,
                free_busy_supported: Some(false),
            });
        }
        // Fast path: VFREEBUSY (probe when the flag is still NULL).
        match self.fetch_free_busy(cal, from, to).await {
            FreeBusyVerdict::Trusted(intervals) => {
                if flag.is_none()
                    && let Err(e) = models::set_free_busy_supported(
                        self.store.pool(),
                        cal.connection_id,
                        Some(true),
                    )
                    .await
                {
                    tracing::warn!(error = %e, "free_busy_supported persist failed");
                }
                Ok(CalendarFetch {
                    intervals,
                    free_busy_supported: Some(true),
                })
            }
            FreeBusyVerdict::Rejected | FreeBusyVerdict::Untrusted => {
                // 4xx/5xx or an untrustworthy body ⇒ stick the flag to 0
                // and fall back to calendar-query (PD-15).
                if let Err(e) = models::set_free_busy_supported(
                    self.store.pool(),
                    cal.connection_id,
                    Some(false),
                )
                .await
                {
                    tracing::warn!(error = %e, "free_busy_supported persist failed");
                }
                let intervals = self.fetch_calendar_busy(cal, from, to, host_zone).await?;
                Ok(CalendarFetch {
                    intervals,
                    free_busy_supported: Some(false),
                })
            }
            FreeBusyVerdict::Transient => {
                // Transport error: keep the flag as-is, still fall back.
                let intervals = self.fetch_calendar_busy(cal, from, to, host_zone).await?;
                Ok(CalendarFetch {
                    intervals,
                    free_busy_supported: flag,
                })
            }
        }
    }

    /// The free-busy-query fast path (PD-15): one REPORT with the
    /// `free-busy-query` comp-filter; the VFREEBUSY body is hand-parsed
    /// (no dependency on unverified crate behavior).
    async fn fetch_free_busy(
        &self,
        cal: &models::BusyCalendarRow,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> FreeBusyVerdict {
        let url = match reqwest::Url::parse(&cal.url) {
            Ok(u) => u,
            Err(_) => return FreeBusyVerdict::Transient,
        };
        let client = match ssrf::pinned_client(&url, cal.allow_private) {
            Ok(c) => c,
            Err(_) => return FreeBusyVerdict::Transient,
        };
        // REPORT is a WebDAV method, not an HTTP/1.1 standard one.
        let method = reqwest::Method::from_bytes(b"REPORT").expect("REPORT is a valid method name");
        let body = build_free_busy_query_xml(from, to);
        // SEC-04: decrypt the stored blob before use. Fail closed — a missing
        // key, legacy plaintext, or tampered blob yields Transient (never a
        // plaintext fallback).
        let password_bytes = match cal.password_bytes.as_deref() {
            Some(blob) => match crate::crypto::decrypt_stored(blob) {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(error = %e, "caldav free-busy: credential decryption failed (fail closed)");
                    return FreeBusyVerdict::Transient;
                }
            },
            None => Vec::new(),
        };
        // TM-P2-11: the password bytes are exposed exactly once, here, to
        // build the Basic-auth header; never logged, never cached.
        let password = String::from_utf8_lossy(&password_bytes);
        // PD-14: per-connection ≥1 s request floor (in-memory, per boot).
        self.wait_for_floor(cal.connection_id).await;
        let mut resp = match client
            .request(method, url)
            .header(reqwest::header::CONTENT_TYPE, "application/xml")
            .basic_auth(&cal.username, Some(password.as_ref()))
            .body(body)
            .send()
            .await
        {
            Ok(r) => r,
            // Never log the error — it can carry the URL (TM-P2-11).
            Err(_) => return FreeBusyVerdict::Transient,
        };
        let status = resp.status();
        if status.is_client_error() || status.is_server_error() {
            // PD-15: 4xx/5xx ⇒ sticky unsupported (the iCloud shape).
            return FreeBusyVerdict::Rejected;
        }
        if status != reqwest::StatusCode::OK {
            // Unexpected 2xx/3xx: don't trust, don't stick.
            return FreeBusyVerdict::Untrusted;
        }
        // TM-P2-10: capped read — Content-Length is a hint, the stream is capped.
        if resp
            .content_length()
            .is_some_and(|len| len > MAX_CALDAV_BODY_BYTES as u64)
        {
            return FreeBusyVerdict::Untrusted;
        }
        let mut buf: Vec<u8> = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    buf.extend_from_slice(&chunk);
                    if buf.len() > MAX_CALDAV_BODY_BYTES {
                        return FreeBusyVerdict::Untrusted;
                    }
                }
                Ok(None) => break,
                Err(_) => return FreeBusyVerdict::Transient,
            }
        }
        let text = String::from_utf8(buf).unwrap_or_default();
        parse_vfreebusy(&text, from, to)
    }

    /// PD-14: per-connection ≥1 s floor between provider requests
    /// (in-memory, per boot). Reserves the slot so concurrent callers
    /// queue up instead of firing together.
    async fn wait_for_floor(&self, conn_id: i64) {
        let slot = {
            let mut map = self.last_request.lock().await;
            let now = Instant::now();
            let next = map
                .get(&conn_id)
                .map_or(now, |last| (*last + REQUEST_FLOOR).max(now));
            map.insert(conn_id, next);
            next
        };
        let now = Instant::now();
        if slot > now {
            tokio::time::sleep(slot - now).await;
        }
    }

    /// One calendar-query REPORT + the §1.4 expansion pipeline (the pure
    /// rrule module does the expansion; `failed_events > 0` still yields
    /// whole-window coverage via the outcome — fail-closed is per-event,
    /// the read itself stays Healthy unless the transport failed).
    async fn fetch_calendar_busy(
        &self,
        cal: &models::BusyCalendarRow,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        host_zone: Tz,
    ) -> Result<Vec<Interval>, FetchFailure> {
        let url = reqwest::Url::parse(&cal.url).map_err(|_| FetchFailure {
            error: ProviderError::Network("unparseable calendar URL".into()),
            retry_after: None,
        })?;
        // Request-time resolve-then-pin (PD-6, 02-02): the transport follows no
        // redirects and only reaches vetted IPs; an unresolvable host fails
        // closed here (D-13), never at boot.
        let client = ssrf::pinned_client(&url, cal.allow_private).map_err(|block| match block {
            ssrf::SsrfBlock::Blocked { .. } => FetchFailure {
                error: ProviderError::Blocked("host resolves to a blocked range".into()),
                retry_after: None,
            },
            ssrf::SsrfBlock::Unresolvable { .. } => FetchFailure {
                error: ProviderError::Network("host did not resolve — failing closed".into()),
                retry_after: None,
            },
        })?;
        // REPORT is a WebDAV method, not an HTTP/1.1 standard one.
        let method = reqwest::Method::from_bytes(b"REPORT").expect("REPORT is a valid method name");
        let body = build_report_xml(from, to);
        // SEC-04: decrypt the stored blob before use. Fail closed — a missing
        // key, legacy plaintext, or tampered blob fails the fetch (never a
        // plaintext fallback).
        let password_bytes = match cal.password_bytes.as_deref() {
            Some(blob) => crate::crypto::decrypt_stored(blob).map_err(|e| {
                tracing::warn!(error = %e, "caldav calendar-query: credential decryption failed (fail closed)");
                FetchFailure {
                    error: ProviderError::Network("credential decryption failed".into()),
                    retry_after: None,
                }
            })?,
            None => Vec::new(),
        };
        // TM-P2-11: the password bytes are exposed exactly once, here, to build
        // the Basic-auth header; never logged, never cached, never in errors.
        let password = String::from_utf8_lossy(&password_bytes);
        // PD-14: per-connection ≥1 s request floor (in-memory, per boot).
        self.wait_for_floor(cal.connection_id).await;
        let mut resp = client
            .request(method, url)
            .header("Depth", "1")
            .header(reqwest::header::CONTENT_TYPE, "application/xml")
            .basic_auth(&cal.username, Some(password.as_ref()))
            .body(body)
            .send()
            .await
            .map_err(|e| FetchFailure {
                error: map_transport(e),
                retry_after: None,
            })?;
        let status = resp.status();
        if status != reqwest::StatusCode::MULTI_STATUS {
            // PD-14: honor Retry-After on 429/5xx when present.
            let retry_after =
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    resp.headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| parse_retry_after(v, Utc::now()))
                } else {
                    None
                };
            return Err(FetchFailure {
                error: status_to_provider_error(status),
                retry_after,
            });
        }
        // TM-P2-10: capped read — Content-Length is a hint, the stream is capped.
        if resp
            .content_length()
            .is_some_and(|len| len > MAX_CALDAV_BODY_BYTES as u64)
        {
            return Err(FetchFailure {
                error: ProviderError::Parse,
                retry_after: None,
            });
        }
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| FetchFailure {
            error: map_transport(e),
            retry_after: None,
        })? {
            buf.extend_from_slice(&chunk);
            if buf.len() > MAX_CALDAV_BODY_BYTES {
                return Err(FetchFailure {
                    error: ProviderError::Parse,
                    retry_after: None,
                });
            }
        }
        let xml = String::from_utf8(buf).map_err(|_| FetchFailure {
            error: ProviderError::Parse,
            retry_after: None,
        })?;
        let mut out = Vec::new();
        for blob in parse_multistatus_calendar_data(&xml).map_err(|e| FetchFailure {
            error: e,
            retry_after: None,
        })? {
            let outcome =
                rrule::expand_calendar_data(&blob, (from, to), &host_zone, rrule::MAX_OCCURRENCES);
            if outcome.failed_events > 0 {
                tracing::warn!(
                    failed_events = outcome.failed_events,
                    "calendar-data expansion failed closed — whole-window busy (PD-12/PD-13)"
                );
            }
            out.extend(outcome.intervals);
        }
        Ok(rrule::merge_intervals(out))
    }
}

/// Map a transport error WITHOUT embedding the reqwest error string (it can
/// carry the URL — TM-P2-11).
fn map_transport(err: reqwest::Error) -> ProviderError {
    if err.is_timeout() {
        ProviderError::Timeout
    } else if err.is_connect() {
        ProviderError::Network("connection failed".into())
    } else {
        ProviderError::Network("request failed".into())
    }
}

fn status_to_provider_error(status: reqwest::StatusCode) -> ProviderError {
    match status.as_u16() {
        401 => ProviderError::Auth,
        403 => ProviderError::Forbidden,
        404 => ProviderError::NotFound,
        429 => ProviderError::RateLimited,
        s if (500..=599).contains(&s) => ProviderError::Network(format!("server returned {s}")),
        s => ProviderError::Network(format!("unexpected status {s}")),
    }
}

/// The free-busy-query REPORT body (research §1.3): the `free-busy-query`
/// comp-filter with a %Y%m%dT%H%M%SZ time-range. The body carries the
/// literal `free-busy-query` — tests distinguish the two REPORT shapes by it.
fn build_free_busy_query_xml(from: DateTime<Utc>, to: DateTime<Utc>) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<C:free-busy-query xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><C:time-range start=\"{}\" end=\"{}\"/></C:free-busy-query>",
        from.format("%Y%m%dT%H%M%SZ"),
        to.format("%Y%m%dT%H%M%SZ")
    )
}

/// Hand-parse a VFREEBUSY body (PD-15 — ~30 lines, fixture-tested; no
/// dependency on unverified crate behavior). Strict UTC format only; periods
/// are clamped to the requested window; malformed lines are dropped. A
/// response whose FREEBUSY entries are ALL structurally malformed is
/// `Untrusted` — never a phantom-free empty calendar (TM-P2-15). Valid
/// periods that merely fall outside the requested window are a legitimate
/// "free" answer, not malformation.
fn parse_vfreebusy(body: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> FreeBusyVerdict {
    // Structural check: a VFREEBUSY component must be present.
    let upper = body.to_ascii_uppercase();
    if !upper.contains("BEGIN:VFREEBUSY") || !upper.contains("END:VFREEBUSY") {
        return FreeBusyVerdict::Untrusted;
    }
    // Unfold RFC 5545 §3.1 line folding (CRLF/LF + single whitespace).
    let unfolded = body
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    let mut entries = 0usize;
    let mut malformed = 0usize;
    let mut intervals = Vec::new();
    for line in unfolded.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        // RFC 5545 §3.1: a property name may carry parameters before the
        // colon — Radicale 3.9.3 (verified live 2026-12-16) sends
        // `FREEBUSY;FBTYPE=BUSY:<start>/<end>`. Compare the NAME segment
        // only; a parameter value containing a colon degrades the period to
        // Malformed (→ Untrusted → calendar-query fallback), never to a
        // phantom-free empty busy set (TM-P2-15).
        let name = key.split(';').next().unwrap_or(key);
        if !name.eq_ignore_ascii_case("FREEBUSY") {
            continue;
        }
        for period in value.split(',') {
            entries += 1;
            match parse_freebusy_period(period.trim(), from, to) {
                FreeBusyPeriod::Malformed => malformed += 1,
                FreeBusyPeriod::Outside => {}
                FreeBusyPeriod::Span(iv) => intervals.push(iv),
            }
        }
    }
    if entries == 0 {
        // A VFREEBUSY without FREEBUSY lines = legitimately free.
        return FreeBusyVerdict::Trusted(Vec::new());
    }
    if malformed == entries {
        // Non-empty input, zero structurally valid periods ⇒ don't trust.
        return FreeBusyVerdict::Untrusted;
    }
    FreeBusyVerdict::Trusted(intervals)
}

/// One FREEBUSY period's fate: `Malformed` (strict-format violation),
/// `Outside` (valid but no overlap with the requested window), or a clamped
/// interval.
enum FreeBusyPeriod {
    Malformed,
    Outside,
    Span(Interval),
}

/// One FREEBUSY period: `start/end` with a strict 16-char UTC instant, or a
/// `PT...` duration end; clamped to `[from, to)`.
fn parse_freebusy_period(period: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> FreeBusyPeriod {
    let Some((start_s, end_s)) = period.split_once('/') else {
        return FreeBusyPeriod::Malformed;
    };
    let Some(start) = parse_vfreebusy_utc(start_s) else {
        return FreeBusyPeriod::Malformed;
    };
    let end = if end_s.len() == 16 && end_s.ends_with('Z') {
        match parse_vfreebusy_utc(end_s) {
            Some(e) => e,
            None => return FreeBusyPeriod::Malformed,
        }
    } else {
        match rrule::parse_iso_duration(end_s) {
            Some(d) => start + d,
            None => return FreeBusyPeriod::Malformed,
        }
    };
    let s = start.max(from);
    let e = end.min(to);
    if s < e {
        FreeBusyPeriod::Span(Interval::new(s, e))
    } else {
        FreeBusyPeriod::Outside
    }
}

/// Strict UTC instant: exactly 16 chars, `YYYYMMDDTHHMMSSZ` (PD-15).
fn parse_vfreebusy_utc(s: &str) -> Option<DateTime<Utc>> {
    if s.len() != 16 || !s.ends_with('Z') {
        return None;
    }
    let naive = chrono::NaiveDateTime::parse_from_str(&s[..15], "%Y%m%dT%H%M%S").ok()?;
    Some(naive.and_utc())
}

/// PD-14: the backoff delay — `Retry-After` (when present and parseable)
/// overrides the computed delay, capped at 5 min like the computed one; else
/// `min(5 min, 2 s · 2^consecutive)` with full jitter (rand 0.10
/// `random_range`). The jittered window is floored at 1 s so a persisted
/// backoff is always observable and never shorter than the request floor.
fn backoff_delay(consecutive: i64, retry_after: Option<Duration>) -> Duration {
    const CAP_SECS: u64 = 300;
    if let Some(ra) = retry_after {
        return ra.min(Duration::from_secs(CAP_SECS));
    }
    let exp = 2u64.saturating_mul(2u64.pow(consecutive.clamp(1, 16) as u32));
    let capped = exp.clamp(1, CAP_SECS);
    // Full jitter, floored at 1 s: a persisted backoff is always observable
    // and never shorter than the request floor.
    let jittered: u64 = rand::random_range(1..=capped);
    Duration::from_secs(jittered)
}

/// PD-14: `Retry-After` — delta-seconds (capped at 5 min like the computed
/// delay) or HTTP-date (IMF-fixdate); past dates clamp to zero, garbage is
/// `None` (the computed delay applies).
fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let s = value.trim();
    if let Ok(secs) = s.parse::<u64>() {
        return Some(Duration::from_secs(secs.min(300)));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        let secs = (dt.with_timezone(&Utc) - now).num_seconds().max(0);
        return Some(Duration::from_secs(secs as u64));
    }
    None
}

/// The calendar-query REPORT body (research §1.2): VCALENDAR/VEVENT
/// comp-filter with a %Y%m%dT%H%M%SZ time-range. Server-side filtering is
/// a convenience only — expansion re-filters client-side (Radicale/Zoho
/// quirks).
fn build_report_xml(from: DateTime<Utc>, to: DateTime<Utc>) -> String {
    format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n",
            "<C:calendar-query xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">\n",
            "  <D:prop>\n",
            "    <D:getetag/>\n",
            "    <C:calendar-data/>\n",
            "  </D:prop>\n",
            "  <C:filter>\n",
            "    <C:comp-filter name=\"VCALENDAR\">\n",
            "      <C:comp-filter name=\"VEVENT\">\n",
            "        <C:time-range start=\"{}\" end=\"{}\"/>\n",
            "      </C:comp-filter>\n",
            "    </C:comp-filter>\n",
            "  </C:filter>\n",
            "</C:calendar-query>\n",
        ),
        from.format("%Y%m%dT%H%M%SZ"),
        to.format("%Y%m%dT%H%M%SZ"),
    )
}

/// Extract every `C:calendar-data` payload from a 207 multistatus body.
/// quick-xml 0.42 idiom (02-02 lesson): plain `Reader::from_str` (NOT
/// NsReader — `local_name()` must stay namespace-free), Cow events, no
/// `decoder()`. Text content is XML-unescaped here (servers escape the raw
/// iCalendar text); an event budget bounds the parse work on top of the
/// body cap (TM-P2-10).
fn parse_multistatus_calendar_data(xml: &str) -> Result<Vec<String>, ProviderError> {
    let mut reader = Reader::from_str(xml);
    let mut blobs: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut events: u64 = 0;
    loop {
        events += 1;
        if events > MAX_XML_EVENTS {
            return Err(ProviderError::Parse);
        }
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) if start.local_name().into_inner() == "calendar-data" => {
                if current.is_some() {
                    // Nested calendar-data: malformed for a REPORT body.
                    return Err(ProviderError::Parse);
                }
                current = Some(String::new());
            }
            Ok(Event::End(end)) if end.local_name().into_inner() == "calendar-data" => {
                if let Some(blob) = current.take() {
                    blobs.push(blob);
                }
            }
            Ok(Event::Empty(start)) if start.local_name().into_inner() == "calendar-data" => {
                // `<C:calendar-data/>`: an empty payload (server quirk) —
                // expansion fails it closed as whole-window busy.
                blobs.push(String::new());
            }
            Ok(Event::Text(text)) if current.is_some() => {
                // Text events carry only the plain runs around character
                // references (the reader splits text at every `&`); the
                // refs themselves arrive as GeneralRef events below.
                current
                    .as_mut()
                    .expect("guarded by current.is_some()")
                    .push_str(text.as_ref());
            }
            Ok(Event::GeneralRef(reference)) if current.is_some() => {
                // quick-xml 0.42 emits `&ref;` as its own event (Text
                // events carry only the plain runs around it). The
                // BytesRef holds the reference NAME without `&`/`;` —
                // reassemble and decode; an unknown entity stays raw
                // (fail-safe: never drop data silently).
                let name = reference.xml10_content();
                let mut raw = String::with_capacity(name.len() + 2);
                raw.push('&');
                raw.push_str(&name);
                raw.push(';');
                let decoded =
                    quick_xml::escape::unescape(&raw).map_or_else(|_| raw.clone(), Cow::into_owned);
                current
                    .as_mut()
                    .expect("guarded by current.is_some()")
                    .push_str(&decoded);
            }
            Ok(Event::CData(cdata)) if current.is_some() => {
                current
                    .as_mut()
                    .expect("guarded by current.is_some()")
                    .push_str(cdata.as_ref());
            }
            Ok(_) => {}
            Err(_) => return Err(ProviderError::Parse),
        }
    }
    if current.is_some() {
        return Err(ProviderError::Parse); // unterminated calendar-data
    }
    Ok(blobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn report_xml_carries_the_time_range() {
        let xml = build_report_xml(utc("2026-12-06T23:00:00Z"), utc("2026-12-20T23:00:00Z"));
        assert!(xml.contains(r#"start="20261206T230000Z""#));
        assert!(xml.contains(r#"end="20261220T230000Z""#));
        assert!(xml.contains("calendar-data"));
    }

    #[test]
    fn parses_radicale_style_freebusy_with_parameters() {
        // Live Radicale 3.9.3 (2026-12-16) sends property parameters on the
        // FREEBUSY line: `FREEBUSY;FBTYPE=BUSY:<start>/<end>`. Comparing the
        // whole key silently dropped every period -> Trusted(empty) ->
        // phantom-free slots. The NAME segment must match, parameters ignored.
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\nDTSTART:20261215T230000Z\r\nFREEBUSY;FBTYPE=BUSY:20261217T090000Z/20261217T100000Z\r\nFREEBUSY;FBTYPE=BUSY:20261218T130000Z/20261218T140000Z\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let verdict = parse_vfreebusy(
            body,
            utc("2026-12-15T23:00:00Z"),
            utc("2026-12-30T22:59:00Z"),
        );
        match verdict {
            FreeBusyVerdict::Trusted(ivs) => {
                assert_eq!(ivs.len(), 2, "both FBTYPE-parameterized periods must parse");
                assert_eq!(ivs[0].start, utc("2026-12-17T09:00:00Z"));
                assert_eq!(ivs[0].end, utc("2026-12-17T10:00:00Z"));
            }
            other => panic!("expected Trusted, got {:?}", std::mem::discriminant(&other)),
        }
    }

    #[test]
    fn freebusy_line_with_colon_in_parameter_degrades_to_untrusted() {
        // A parameter value containing a colon splits the line at the wrong
        // colon; the resulting garbage period must NOT be silently trusted —
        // Untrusted forces the calendar-query fallback (fail-closed, TM-P2-15).
        let body = "BEGIN:VFREEBUSY\r\nFREEBUSY;X-NOTE=a:b:20261217T090000Z/20261217T100000Z\r\nEND:VFREEBUSY\r\n";
        let verdict = parse_vfreebusy(
            body,
            utc("2026-12-15T23:00:00Z"),
            utc("2026-12-30T22:59:00Z"),
        );
        assert!(
            !matches!(verdict, FreeBusyVerdict::Trusted(_)),
            "garbled period must not be trusted as free"
        );
    }

    #[test]
    fn parses_escaped_calendar_data() {
        // Servers XML-escape the raw iCalendar text; the reader splits the
        // text around `&ref;` into GeneralRef events, and the parser must
        // reassemble the decoded payload.
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:propstat><d:prop>
    <c:calendar-data xmlns:c="urn:ietf:params:xml:ns:caldav">SUMMARY:A &amp; B</c:calendar-data>
  </d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let blobs = parse_multistatus_calendar_data(xml).unwrap();
        assert_eq!(blobs, vec!["SUMMARY:A & B".to_string()]);
    }
}
