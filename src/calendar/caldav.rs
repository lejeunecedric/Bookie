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
use std::sync::Arc;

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
pub struct CaldavProvider {
    store: Arc<Store>,
    cfg: Arc<RuntimeConfig>,
}

impl CaldavProvider {
    #[must_use]
    pub fn new(store: Arc<Store>, cfg: Arc<RuntimeConfig>) -> Self {
        Self { store, cfg }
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
            let mut failures = 0usize;
            let mut first_error: Option<ProviderError> = None;
            let mut fetched_any = false;
            for cal in cals {
                // PD-9/PD-10: a fresh cache hit is the ONLY path that serves
                // intervals while a provider is down.
                if let Ok(Some(cached)) = cache::cached_busy(
                    pool,
                    cal.calendar_id,
                    &range_start,
                    &range_end,
                    cache::BUSY_CACHE_TTL_SECS,
                )
                .await
                {
                    all.extend(cached);
                    continue;
                }
                fetched_any = true;
                match fetch_calendar_busy(cal, from, to, host_zone).await {
                    Ok(intervals) => {
                        if let Err(e) = cache::upsert_busy(
                            pool,
                            cal.calendar_id,
                            &range_start,
                            &range_end,
                            &intervals,
                        )
                        .await
                        {
                            tracing::warn!(error = %e, "busy_cache upsert failed — continuing");
                        }
                        all.extend(intervals);
                    }
                    Err(e) => {
                        // Log the variant only — never the URL (TM-P2-11).
                        tracing::warn!(
                            error_variant = e.variant_name(),
                            "calendar fetch failed — health aggregation is fail-closed (D-13)"
                        );
                        failures += 1;
                        first_error.get_or_insert(e);
                    }
                }
            }
            // Connection status write (best effort — never fails the render).
            if failures > 0 {
                let name = first_error
                    .as_ref()
                    .map_or("network", ProviderError::variant_name);
                if let Err(e) =
                    models::set_connection_status(pool, *conn_id, None, Some(name)).await
                {
                    tracing::warn!(error = %e, "set_connection_status(error) failed");
                }
            } else if fetched_any {
                let now = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
                if let Err(e) =
                    models::set_connection_status(pool, *conn_id, Some(&now), None).await
                {
                    tracing::warn!(error = %e, "set_connection_status(sync) failed");
                }
            }
            // Health aggregation (plan Task 2, step 5).
            if failures > 0 {
                failed_total += failures;
                let fresh = cache::has_any_fresh_cache(pool, *conn_id, cache::BUSY_CACHE_TTL_SECS)
                    .await
                    .unwrap_or(false);
                if !fresh {
                    // D-13 strict global: no fresh cache for this connection.
                    let detail = match first_error.as_ref() {
                        Some(e) => e.variant_name().to_string(),
                        None => "unreachable".to_string(),
                    };
                    unreachable_detail.get_or_insert(detail);
                }
            }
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

/// One calendar-query REPORT + the §1.4 expansion pipeline.
async fn fetch_calendar_busy(
    cal: &models::BusyCalendarRow,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    host_zone: Tz,
) -> Result<Vec<Interval>, ProviderError> {
    let url = reqwest::Url::parse(&cal.url)
        .map_err(|_| ProviderError::Network("unparseable calendar URL".into()))?;
    // Request-time resolve-then-pin (PD-6, 02-02): the transport follows no
    // redirects and only reaches vetted IPs; an unresolvable host fails
    // closed here (D-13), never at boot.
    let client = ssrf::pinned_client(&url, cal.allow_private).map_err(|block| match block {
        ssrf::SsrfBlock::Blocked { .. } => {
            ProviderError::Blocked("host resolves to a blocked range".into())
        }
        ssrf::SsrfBlock::Unresolvable { .. } => {
            ProviderError::Network("host did not resolve — failing closed".into())
        }
    })?;
    // REPORT is a WebDAV method, not an HTTP/1.1 standard one.
    let method = reqwest::Method::from_bytes(b"REPORT").expect("REPORT is a valid method name");
    let body = build_report_xml(from, to);
    // TM-P2-11: the password bytes are exposed exactly once, here, to build
    // the Basic-auth header; never logged, never cached, never in errors.
    let password = String::from_utf8_lossy(cal.password_bytes.as_deref().unwrap_or(&[]));
    let mut resp = client
        .request(method, url)
        .header("Depth", "1")
        .header(reqwest::header::CONTENT_TYPE, "application/xml")
        .basic_auth(&cal.username, Some(password.as_ref()))
        .body(body)
        .send()
        .await
        .map_err(map_transport)?;
    let status = resp.status();
    if status != reqwest::StatusCode::MULTI_STATUS {
        return Err(status_to_provider_error(status));
    }
    // TM-P2-10: capped read — Content-Length is a hint, the stream is capped.
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_CALDAV_BODY_BYTES as u64)
    {
        return Err(ProviderError::Parse);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(map_transport)? {
        buf.extend_from_slice(&chunk);
        if buf.len() > MAX_CALDAV_BODY_BYTES {
            return Err(ProviderError::Parse);
        }
    }
    let xml = String::from_utf8(buf).map_err(|_| ProviderError::Parse)?;
    let mut out = Vec::new();
    for blob in parse_multistatus_calendar_data(&xml)? {
        // 02-04: the §1.4 expansion pipeline lives in the PURE rrule module;
        // `failed_events > 0` still yields whole-window coverage via the
        // outcome — no new health semantics (fail-closed is per-event, the
        // read itself stays Healthy unless the transport failed).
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
