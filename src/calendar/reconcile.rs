//! 05-07: detection-only reconciliation (D-32, CAL-06, ROADMAP criterion 4).
//!
//! One pass per counter-gated tick (PD-49: `RECONCILE_EVERY_TICKS = 60` at
//! the 60 s drain tick ⇒ hourly) sweeps the write-back collection with a
//! Depth-1 PROPFIND and records what it finds in the LOCAL
//! `calendar_reconcile_issues` table (05-01, migration 0009):
//!
//! - ORPHAN: a `bookie-*` event on the server with no matching live
//!   (non-cancelled) booking row — recorded with booking_id NULL.
//! - GHOST: a live confirmed booking whose calendar_href pointer is NULL
//!   AND that has no pending/sending calendar outbox row (its write never
//!   landed and nothing is retrying it) — recorded with its booking_id.
//!
//! DETECTION-ONLY (TM-P5-08r): this module issues EXACTLY ONE HTTP method
//! — PROPFIND, a read. There is no writer-seam call and no CalDAV
//! DELETE/PUT/POST anywhere in it (grep-provable); auto-deletion of
//! orphans is Phase 6+ with dashboard confirmation. The only writes are
//! to the local issues table, and a pass that ERRORS (network) deletes
//! NOTHING — the previous state is preserved (TM-P5-05r).
//!
//! PII discipline (TM-P5-07r / PD-42): issue rows carry uid + kind + a
//! static detail class only; log lines carry counts and the
//! machine-generated `bookie-{id}@bookie` UIDs — never attendee content,
//! never server bodies. The PROPFIND target comes exclusively from the
//! write-back calendars row seeded from DISCOVERED calendars (TM-P5-02r:
//! reconcile accepts no URL parameter).

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use quick_xml::Reader;
use quick_xml::events::Event;
use sqlx::sqlite::SqlitePool;

use crate::calendar::caldav::MAX_CALDAV_BODY_BYTES;
use crate::calendar::ssrf;
use crate::config::RuntimeConfig;
use crate::db::DbError;
use crate::db::models;

/// PD-49: the pass rides the 60 s drain tick, counter-gated — hourly.
pub const RECONCILE_EVERY_TICKS: u64 = 60;

/// Static sanitized detail classes (PD-42: never server bodies, never PII).
const DETAIL_NO_LIVE_BOOKING: &str = "no-live-booking";
const DETAIL_UNPARSEABLE_UID: &str = "unparseable-uid";
const DETAIL_WRITE_NEVER_LANDED: &str = "write-never-landed";

/// The pass error vocabulary — sanitized static classes only (PD-42):
/// never server body text, never URLs with userinfo, never credentials.
#[derive(Debug, thiserror::Error)]
pub enum ReconcileError {
    #[error("calendar store error")]
    Store(#[from] DbError),
    #[error("calendar store error")]
    Sqlx(#[from] sqlx::Error),
    #[error("calendar write-back target unavailable")]
    NoTarget,
    #[error("calendar reconcile PROPFIND failed: {0}")]
    Request(&'static str),
}

/// Report of one reconcile pass — counts only; it feeds the tick log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReconcileReport {
    pub orphans: usize,
    pub ghosts: usize,
}

/// Counter-gate helper (PD-49): increments `counter` and reports whether
/// THIS tick fires. The first pass fires at tick `every` (not tick 0 — a
/// fresh boot's first minute belongs to the drain/backlog).
pub fn reconcile_due(counter: &AtomicU64, every: u64) -> bool {
    let prev = counter.fetch_add(1, Ordering::SeqCst);
    (prev + 1).is_multiple_of(every)
}

/// One PROPFIND body requesting a single property — the pass only needs
/// the response hrefs (calendar-data parsing is NOT required for
/// detection, D-32).
const PROPFIND_BODY: &str =
    "<d:propfind xmlns:d=\"DAV:\"><d:prop><d:getetag/></d:prop></d:propfind>";

/// Run one reconciliation pass. Gated on write-back being enabled (the
/// 05-03 exactly-one gate); disabled ⇒ an empty report and NO HTTP.
///
/// `now` is injected like the drain's (tests drive a controlled instant);
/// it timestamps the refreshed issue rows. The pass takes NO writer
/// parameter — it is PROPFIND-only by construction.
pub async fn reconcile_once(
    pool: &SqlitePool,
    _cfg: &RuntimeConfig,
    now: DateTime<Utc>,
) -> Result<ReconcileReport, ReconcileError> {
    // (1) The gate: exactly one calendar carries write_back = 1 (05-03).
    if models::write_back_count(pool).await? != 1 {
        return Ok(ReconcileReport::default());
    }

    // (2) The write-back collection + its connection credentials — the
    // saga's single-exposure-point pattern (password bytes bound to a
    // LOCAL, passed once to the Basic-auth header; TM-P5-01d).
    let targets = models::write_back_calendars(pool).await?;
    let Some((calendar_id, calendar_url, _display_name)) = targets.into_iter().next() else {
        return Ok(ReconcileReport::default());
    };
    let creds: Option<(String, Option<Vec<u8>>, bool)> = sqlx::query_as(
        "SELECT cc.username, cc.password_bytes, cc.allow_private \
         FROM calendars c JOIN calendar_connections cc ON cc.id = c.connection_id \
         WHERE c.id = ? AND cc.enabled = 1",
    )
    .bind(calendar_id)
    .fetch_optional(pool)
    .await?;
    let Some((username, password_bytes, allow_private)) = creds else {
        return Err(ReconcileError::NoTarget);
    };
    let password_bytes = match password_bytes {
        Some(blob) => crate::crypto::decrypt_stored(&blob)
            .map_err(|_| ReconcileError::Request("credential-decryption"))?,
        None => Vec::new(),
    };

    // (3) The PROPFIND sweep — the ONLY HTTP call of the pass (a read).
    let server_uids =
        propfind_bookie_uids(&calendar_url, &username, &password_bytes, allow_private).await?;

    // (4) Detection against the live-booking snapshot.
    let snapshot = models::reconcile_bookings_snapshot(pool).await?;
    let live_ids: HashSet<i64> = snapshot.iter().map(|row| row.0).collect();
    let mut report = ReconcileReport::default();
    // (booking_id, kind, uid, detail) — orphans carry booking_id NULL.
    let mut observed: Vec<(Option<i64>, &'static str, String, &'static str)> = Vec::new();

    for uid in &server_uids {
        match parse_bookie_uid(uid) {
            Some(id) if live_ids.contains(&id) => {}
            Some(_) => {
                report.orphans += 1;
                observed.push((None, "orphan", uid.clone(), DETAIL_NO_LIVE_BOOKING));
            }
            None => {
                report.orphans += 1;
                observed.push((None, "orphan", uid.clone(), DETAIL_UNPARSEABLE_UID));
            }
        }
    }
    for (id, status, href, has_pending) in &snapshot {
        if status == "confirmed" && href.is_none() && !has_pending {
            report.ghosts += 1;
            observed.push((
                Some(*id),
                "ghost",
                format!("bookie-{id}@bookie"),
                DETAIL_WRITE_NEVER_LANDED,
            ));
        }
    }

    // (5) Record: full refresh in ONE transaction — delete-all-then-upsert
    // keeps the table at CURRENT state. A PROPFIND failure returned at
    // step (3) deletes NOTHING (previous state preserved).
    let created_at = now.format(models::DATETIME_FMT).to_string();
    let mut tx = pool.begin().await?;
    models::delete_reconcile_issues(&mut *tx).await?;
    for (booking_id, kind, uid, detail) in &observed {
        models::upsert_reconcile_issue(&mut *tx, *booking_id, kind, uid, detail, &created_at)
            .await?;
    }
    tx.commit().await?;

    // Counts + machine-generated UIDs only (TM-P5-07r).
    let uids: Vec<&str> = observed.iter().map(|row| row.2.as_str()).collect();
    tracing::debug!(
        orphans = report.orphans,
        ghosts = report.ghosts,
        uids = ?uids,
        "calendar reconcile sweep"
    );
    Ok(report)
}

/// Depth-1 PROPFIND of the write-back collection; returns the UID set of
/// `bookie-*` resources (PD-47: the resource name IS the UID). Read-only:
/// the only HTTP method this module ever issues.
async fn propfind_bookie_uids(
    base_url: &str,
    username: &str,
    password_bytes: &[u8],
    allow_private: bool,
) -> Result<HashSet<String>, ReconcileError> {
    let url = reqwest::Url::parse(base_url)
        .map_err(|_| ReconcileError::Request("unparseable calendar URL"))?;
    // Request-time resolve-then-pin (the read path's SSRF discipline).
    let client = ssrf::pinned_client(&url, allow_private)
        .map_err(|_| ReconcileError::Request("host blocked by the SSRF guard"))?;
    // PROPFIND is a WebDAV method, not an HTTP/1.1 standard one.
    let method = reqwest::Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid method name");
    // TM-P2-11: the password bytes are exposed exactly once, here, to
    // build the Basic-auth header; never logged, never cached.
    let password = String::from_utf8_lossy(password_bytes);
    let mut resp = client
        .request(method, url)
        .header("Depth", "1")
        .header(reqwest::header::CONTENT_TYPE, "application/xml")
        .basic_auth(username, Some(password.as_ref()))
        .body(PROPFIND_BODY)
        .send()
        .await
        .map_err(|_| ReconcileError::Request("calendar network failure"))?;
    let status = resp.status();
    if !status.is_success() {
        // Never log the body — it can carry server content (TM-P2-11).
        return Err(ReconcileError::Request("PROPFIND returned an error status"));
    }
    // TM-P2-10: capped read — Content-Length is a hint, the stream is capped.
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_CALDAV_BODY_BYTES as u64)
    {
        return Err(ReconcileError::Request("PROPFIND response too large"));
    }
    let mut buf: Vec<u8> = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                buf.extend_from_slice(&chunk);
                if buf.len() > MAX_CALDAV_BODY_BYTES {
                    return Err(ReconcileError::Request("PROPFIND response too large"));
                }
            }
            Ok(None) => break,
            Err(_) => return Err(ReconcileError::Request("calendar network failure")),
        }
    }
    let text = String::from_utf8(buf)
        .map_err(|_| ReconcileError::Request("PROPFIND response not UTF-8"))?;
    Ok(bookie_uids_from_hrefs(&parse_hrefs(&text)))
}

/// Bare-`href` extraction from a DAV:multistatus body — the discovery
/// module's local-name matching pattern (plain `Reader::from_str`, no
/// namespace-aware reader): garbage inside text content is tolerated, the
/// multistatus wrapper itself must stay valid XML.
fn parse_hrefs(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut hrefs = Vec::new();
    let mut in_response = false;
    let mut in_href = false;
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) => match start.local_name().into_inner() {
                "response" => in_response = true,
                "href" if in_response => in_href = true,
                _ => {}
            },
            Ok(Event::Text(text)) => {
                if in_href {
                    let t = text.as_ref().trim();
                    if !t.is_empty() {
                        hrefs.push(t.to_string());
                    }
                }
            }
            Ok(Event::End(end)) => match end.local_name().into_inner() {
                "response" => in_response = false,
                "href" => in_href = false,
                _ => {}
            },
            _ => {}
        }
    }
    hrefs
}

/// PD-47: keep hrefs whose last path segment starts with `bookie-` and
/// strip the `.ics` suffix — the writer's PUT target name IS the UID.
fn bookie_uids_from_hrefs(hrefs: &[String]) -> HashSet<String> {
    hrefs
        .iter()
        .filter_map(|href| {
            let name = href.rsplit('/').next().unwrap_or(href.as_str());
            if !name.starts_with("bookie-") {
                return None;
            }
            Some(name.strip_suffix(".ics").unwrap_or(name).to_string())
        })
        .collect()
}

/// `bookie-{id}@bookie` → `Some(id)`; anything else → `None` (recorded as
/// an orphan with the 'unparseable-uid' detail class).
fn parse_bookie_uid(uid: &str) -> Option<i64> {
    uid.strip_prefix("bookie-")?
        .strip_suffix("@bookie")?
        .parse()
        .ok()
}
