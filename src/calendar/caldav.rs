//! The real CalDAV provider (02-03; research §1.2/§1.4, PD-8..PD-12).
//!
//! `busy_read` per calendar: TTL cache read-through ([`super::cache`], PD-10)
//! → `calendar-query` REPORT via the 02-02 resolve-then-pin client →
//! 207 multistatus parse (quick-xml 0.42, discovery's idiom) → the
//! research §1.4 expansion pipeline (drop CANCELLED, drop TRANSPARENT,
//! DTSTART-anchored RRULE expansion via the icalendar `recurrence` feature,
//! capped at [`MAX_OCCURRENCES`]) → merged UTC intervals → cache upsert +
//! connection status write. Failures fail closed (D-13): the health
//! aggregation decides `Healthy` / `Partial` / `Unreachable` for the render
//! path, and an unparseable event or unknown TZID blocks the whole window
//! (PD-12 — "a missing event is time that looks free").
//!
//! Server-side time-range filtering is never trusted (Radicale time-range
//! bugs, Zoho empty `calendar-data`): every occurrence is re-filtered
//! client-side to `[from, to)`.

use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use icalendar::{CalendarDateTime, Component, DatePerhapsTime};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::calendar::{
    BusyRead, CalendarHealth, CalendarProvider, Interval, ProviderError, cache, ssrf,
};
use crate::config::RuntimeConfig;
use crate::db::{Store, models};

/// TM-P2-10: REPORT response bodies are capped — larger bodies are a Parse
/// error (fail-closed), never a buffer bomb. Content-Length is a hint; the
/// stream is capped regardless.
pub const MAX_CALDAV_BODY_BYTES: usize = 10 * 1024 * 1024;

/// PD-12 minimal form: per-event occurrence cap. `limited` beyond the cap
/// (or a failed expansion) ⇒ the event covers the whole requested window.
const MAX_OCCURRENCES: u16 = 1000;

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
            intervals: merge_intervals(all),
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
        out.extend(expand_calendar_data(&blob, from, to, host_zone));
    }
    Ok(merge_intervals(out))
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

/// The research §1.4 pipeline (PD-12 minimal form): parse → drop CANCELLED
/// → drop TRANSPARENT → expand (capped) → filter to `[from, to)` → convert
/// to UTC → merge. An unparseable blob fails closed as whole-window busy
/// (PD-12: "a missing event is time that looks free").
fn expand_calendar_data(
    ics: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    host_zone: Tz,
) -> Vec<Interval> {
    let Ok(parsed) = icalendar::parser::read_calendar(ics) else {
        return vec![Interval::new(from, to)];
    };
    let calendar: icalendar::Calendar = parsed.into();
    let mut intervals = Vec::new();
    for ce in calendar.calendar_events() {
        let event = ce.event();
        // §1.4 order: drop CANCELLED and TRANSPARENT before anything else.
        if matches!(event.get_status(), Some(icalendar::EventStatus::Cancelled)) {
            continue;
        }
        if event
            .property_value("TRANSP")
            .is_some_and(|v| v.eq_ignore_ascii_case("transparent"))
        {
            continue;
        }
        intervals.extend(expand_event(&ce, from, to, host_zone));
    }
    intervals
}

/// The resolved shape + duration of one VEVENT, decided BEFORE expansion so
/// every fail-closed check happens without iteration.
enum Shape {
    /// PD-11: an all-day event blocks full host-zone day(s).
    AllDay {
        span_days: i64,
    },
    Timed {
        duration: chrono::Duration,
    },
}

/// Expand one VEVENT. Every fail-closed path (PD-12) returns the whole
/// window: missing DTSTART, unknown TZID, missing end, unparseable series,
/// or a capped (`limited`) series.
fn expand_event(
    ce: &icalendar::CalendarEvent<'_>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    host_zone: Tz,
) -> Vec<Interval> {
    let whole_window = || vec![Interval::new(from, to)];
    let Some(start) = ce.get_start() else {
        return whole_window();
    };

    let shape = match start {
        DatePerhapsTime::Date(day) => {
            let span_days = match ce.get_end() {
                Some(DatePerhapsTime::Date(end_day)) => {
                    let n = (end_day - day).num_days();
                    if n < 1 {
                        return whole_window(); // DTEND before DTSTART: malformed
                    }
                    n
                }
                // DATE DTSTART with a DATE-TIME DTEND is a mixed form
                // (RFC 5545 forbids it) — fail closed.
                Some(DatePerhapsTime::DateTime(_)) => return whole_window(),
                // No DTEND: the universal convention is a one-day block.
                None => 1,
            };
            Shape::AllDay { span_days }
        }
        DatePerhapsTime::DateTime(start_cdt) => {
            let Some(start_utc) = cdt_to_utc(&start_cdt, host_zone) else {
                return whole_window();
            };
            let end_utc = match ce.get_end() {
                Some(DatePerhapsTime::DateTime(end_cdt)) => match cdt_to_utc(&end_cdt, host_zone) {
                    Some(e) => e,
                    None => return whole_window(),
                },
                // DURATION instead of DTEND (plan Task 2, step 4).
                _ => match ce.property_value("DURATION") {
                    Some(raw) => match parse_iso_duration(raw) {
                        Some(dur) => start_utc + dur,
                        None => return whole_window(),
                    },
                    None => return whole_window(),
                },
            };
            let duration = end_utc - start_utc;
            if duration <= chrono::Duration::zero() {
                return whole_window();
            }
            Shape::Timed { duration }
        }
    };

    // DTSTART-anchored expansion (research §1.4 — the Cal.com #30195
    // phantom-busy fix): the set is built from the event's OWN
    // DTSTART/RRULE/RDATE/EXDATE, never from the query range. The cap
    // bounds the work; `limited` fails closed (PD-12).
    let Ok(set) = ce.get_recurrence() else {
        // Unknown TZID / malformed RRULE: fail closed (PD-12, research §8 Q5).
        return whole_window();
    };
    let res = set.all(MAX_OCCURRENCES);
    if res.limited {
        // Pathological series (PD-12): the event covers the whole window.
        return whole_window();
    }

    let mut out = Vec::new();
    for occ in &res.dates {
        let Some((occ_start, occ_end)) = occurrence_interval(occ, &shape, host_zone) else {
            return whole_window();
        };
        // Client-side double filter: server time-range support is not
        // trusted (Radicale bugs, Zoho empty calendar-data).
        if occ_start < to && from < occ_end {
            out.push(Interval::new(occ_start, occ_end));
        }
    }
    out
}

/// One occurrence → `(start_utc, end_utc)`. All-day events block the full
/// host-zone day (PD-11); timed events keep their own zone's wall clock
/// (exact conversion). A midnight that does not exist in the host zone
/// fails closed for the whole event.
fn occurrence_interval(
    occ: &chrono::DateTime<icalendar::Tz>,
    shape: &Shape,
    host_zone: Tz,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    match shape {
        Shape::AllDay { span_days } => {
            let day = occ.date_naive();
            let start_utc = host_day_start(day, host_zone)?;
            let end_utc = host_day_start(day + chrono::Duration::days(*span_days), host_zone)?;
            Some((start_utc, end_utc))
        }
        Shape::Timed { duration } => {
            // TZID/UTC-anchored occurrences convert exactly; a machine-local
            // anchor (defensive — the shape step fails closed on Floating
            // DTSTART) re-anchors the wall clock in the HOST zone, never
            // the machine zone (D-07/D-08).
            let start_utc = if occ.timezone().is_local() {
                local_to_host_utc(&occ.naive_local(), host_zone)?
            } else {
                occ.with_timezone(&Utc)
            };
            Some((start_utc, start_utc + *duration))
        }
    }
}

/// A DATE-TIME property to a UTC instant. Unknown TZIDs fail closed
/// (research §8 Q5 — they cannot be resolved); floating values are read in
/// the HOST zone (the scheduler's reference frame) — never the machine zone.
fn cdt_to_utc(cdt: &CalendarDateTime, host_zone: Tz) -> Option<DateTime<Utc>> {
    match cdt {
        CalendarDateTime::Utc(dt) => Some(*dt),
        CalendarDateTime::WithTimezone { date_time, tzid } => {
            let zone: Tz = tzid.parse().ok()?;
            local_to_host_utc(date_time, zone)
        }
        CalendarDateTime::Floating(naive) => local_to_host_utc(naive, host_zone),
    }
}

/// Resolve a naive local date-time in a zone to a UTC instant (earliest
/// offset for ambiguous local times; `None` for nonexistent ones — callers
/// fail closed).
fn local_to_host_utc(naive: &chrono::NaiveDateTime, zone: Tz) -> Option<DateTime<Utc>> {
    zone.from_local_datetime(naive)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Midnight of a host-zone calendar day as a UTC instant (PD-11).
fn host_day_start(day: NaiveDate, host_zone: Tz) -> Option<DateTime<Utc>> {
    local_to_host_utc(&day.and_hms_opt(0, 0, 0)?, host_zone)
}

/// Minimal RFC 5545 §3.3.6 duration subset: `P(nW)(nD)[T(nH)(nM)(nS)]`,
/// case-insensitive, no years/months (ambiguous lengths — fail closed).
fn parse_iso_duration(raw: &str) -> Option<chrono::Duration> {
    let s = raw.trim();
    let s = s.strip_prefix(['P', 'p'])?;
    let (date_side, time_side) = match s.find(['T', 't']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let mut secs: i64 = 0;
    let mut digits = String::new();
    for ch in date_side.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if (ch == 'W' || ch == 'w') && !digits.is_empty() {
            secs += digits.parse::<i64>().ok()? * 604_800;
            digits.clear();
        } else if (ch == 'D' || ch == 'd') && !digits.is_empty() {
            secs += digits.parse::<i64>().ok()? * 86_400;
            digits.clear();
        } else {
            return None;
        }
    }
    for ch in time_side.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if ch == 'H' || ch == 'h' {
            secs += digits.parse::<i64>().ok()? * 3_600;
            digits.clear();
        } else if ch == 'M' || ch == 'm' {
            secs += digits.parse::<i64>().ok()? * 60;
            digits.clear();
        } else if ch == 'S' || ch == 's' {
            secs += digits.parse::<i64>().ok()?;
            digits.clear();
        } else {
            return None;
        }
    }
    if !digits.is_empty() || (date_side.is_empty() && time_side.is_empty()) {
        return None;
    }
    Some(chrono::Duration::seconds(secs))
}

/// Sort + merge overlapping/touching intervals (the merged UTC pairs the
/// busy_cache stores and the engine consumes).
fn merge_intervals(mut ivs: Vec<Interval>) -> Vec<Interval> {
    ivs.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    let mut out: Vec<Interval> = Vec::with_capacity(ivs.len());
    for iv in ivs {
        match out.last_mut() {
            Some(last) if iv.start <= last.end => {
                if iv.end > last.end {
                    last.end = iv.end;
                }
            }
            _ => out.push(iv),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn parses_iso_durations() {
        assert_eq!(
            parse_iso_duration("PT30M").unwrap(),
            chrono::Duration::seconds(1800)
        );
        assert_eq!(
            parse_iso_duration("PT1H30M").unwrap(),
            chrono::Duration::seconds(5400)
        );
        assert_eq!(
            parse_iso_duration("P1D").unwrap(),
            chrono::Duration::seconds(86_400)
        );
        assert_eq!(
            parse_iso_duration("P1DT12H").unwrap(),
            chrono::Duration::seconds(129_600)
        );
        assert_eq!(
            parse_iso_duration("P2W").unwrap(),
            chrono::Duration::seconds(1_209_600)
        );
        assert_eq!(
            parse_iso_duration("pt1h").unwrap(),
            chrono::Duration::seconds(3_600)
        );
        assert_eq!(
            parse_iso_duration("PT0S").unwrap(),
            chrono::Duration::seconds(0)
        );
        assert!(parse_iso_duration("P").is_none());
        assert!(parse_iso_duration("PT").is_none());
        assert!(parse_iso_duration("P1Y").is_none());
        assert!(parse_iso_duration("-PT30M").is_none());
        assert!(parse_iso_duration("").is_none());
        assert!(parse_iso_duration("PT3X").is_none());
    }

    #[test]
    fn merges_and_sorts_intervals() {
        let a = Interval::new(utc("2026-12-08T10:00:00Z"), utc("2026-12-08T10:30:00Z"));
        let touching = Interval::new(utc("2026-12-08T10:30:00Z"), utc("2026-12-08T11:00:00Z"));
        let far = Interval::new(utc("2026-12-08T09:00:00Z"), utc("2026-12-08T09:15:00Z"));
        let merged = merge_intervals(vec![a, touching, far]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], far);
        assert_eq!(
            merged[1],
            Interval::new(utc("2026-12-08T10:00:00Z"), utc("2026-12-08T11:00:00Z"))
        );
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

    #[test]
    fn host_day_start_is_midnight_in_the_host_zone() {
        let start = host_day_start(
            NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
            "Europe/Paris".parse().unwrap(),
        )
        .unwrap();
        // CET = UTC+1 in December.
        assert_eq!(start, utc("2026-12-07T23:00:00Z"));
    }
}
