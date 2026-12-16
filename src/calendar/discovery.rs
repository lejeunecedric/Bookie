//! CalDAV discovery chain — 02-02 Task 2 (CAL-01, SEC-02, D-10).
//!
//! Walks the real discovery chain a CalDAV client must perform against an
//! arbitrary server: well-known (RFC 6764) → principal → calendar-home-set →
//! calendar list → per-calendar report capability. Every step is reported
//! individually ([`StepResult`]) so `bookie caldav-test` can tell the user
//! *exactly* which step failed and why — never a generic "failed".
//!
//! Security posture (TM-P2-*):
//! - Every request is SSRF-guarded at request time via
//!   [`ssrf::pinned_client_with_timeouts`] (resolve-then-pin, PD-6): the host
//!   is resolved, EVERY IP is checked against the 02-01 blocklist, and the
//!   connection is pinned to a vetted IP. `allow_private` is the only escape.
//!   An unresolvable host fails closed (D-13); boot only warns.
//! - `Authorization: Basic *** is sent proactively on every request (the single
//!   sanctioned [`SecretString::expose`] call site lives in [`send`]); we never
//!   401-challenge-retry.
//! - Redirects are never followed by the HTTP client. A cross-host `Location`
//!   at the well-known step is a proxy trap (credentials would leak) and is
//!   reported, not followed (TM-P2-07). Discovered hrefs (e.g. iCloud's
//!   cross-host calendar-home-set) are resolved against the URL that answered
//!   and re-pinned through the same SSRF guard.
//!
//! This module is read-only (GET/PROPFIND only) and is deliberately NOT wired
//! into the server yet — the CalDAV-backed provider lands in 02-04.

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::{Method, StatusCode, Url};
use serde::Serialize;

use crate::calendar::ssrf::{self, SsrfBlock};
use crate::secrets::SecretString;

/// The six discovery steps, in order (research §1.1).
const STEPS: [&str; 6] = [
    "normalize",
    "well-known",
    "principal",
    "calendar-home",
    "calendars",
    "report-set",
];

/// One PROPFIND body requesting every property the chain consumes. The DAV:
/// and caldav: namespaces are both declared so vendor servers resolve the
/// caldav-specific component set. `calendar-home-set` is requested in BOTH
/// namespaces: RFC 4791 §5.3.1 defines it as a caldav: property, but strict
/// servers (verified live against Radicale 3.9.3, 2026-12-16) answer an
/// empty 404 propstat for the DAV:-namespaced form — requesting both keeps
/// compliant and lenient servers working (the parser matches by local name).
const PROPFIND_BODY: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>",
    "<d:propfind xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">",
    "<d:prop>",
    "<d:current-user-principal/><d:calendar-home-set/><c:calendar-home-set/>",
    "<d:resourcetype/><d:displayname/>",
    "<d:supported-report-set/>",
    "<c:supported-calendar-component-set/>",
    "</d:prop></d:propfind>"
);

/// Outcome of a single discovery step. Transport-level failures
/// (`Unresolvable`/`Connect`/`Timeout`/`Blocked`) are deliberately distinct
/// from HTTP-status failures (`AuthFailed`/`Forbidden`/`NotFound`/`ProxyTrap`/
/// `ServerQuirk`): a timeout is not a 4xx/5xx.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Ok,
    Unresolvable,
    Connect,
    Timeout,
    Blocked,
    AuthFailed,
    Forbidden,
    NotFound,
    ProxyTrap,
    ServerQuirk,
}

impl StepStatus {
    /// Stable lowercase slug for persistence (`calendar_connections.last_error`)
    /// and logs — never carries payloads, URLs, or secrets (TM-P2-11).
    /// Mirrors the serde `snake_case` names.
    #[must_use]
    pub fn slug(&self) -> &'static str {
        match self {
            StepStatus::Ok => "ok",
            StepStatus::Unresolvable => "unresolvable",
            StepStatus::Connect => "connect",
            StepStatus::Timeout => "timeout",
            StepStatus::Blocked => "blocked",
            StepStatus::AuthFailed => "auth_failed",
            StepStatus::Forbidden => "forbidden",
            StepStatus::NotFound => "not_found",
            StepStatus::ProxyTrap => "proxy_trap",
            StepStatus::ServerQuirk => "server_quirk",
        }
    }
}

/// One step of the discovery chain. `detail` never contains credentials.
#[derive(Debug, Clone, Serialize)]
pub struct StepResult {
    /// 0-based step index (see [`STEPS`]).
    pub step: usize,
    /// Human-readable step name.
    pub name: String,
    /// The URL this step targeted.
    pub url: String,
    pub status: StepStatus,
    /// Resolved location (redirect target, discovered href) when relevant.
    pub resolved_url: Option<String>,
    /// Human-readable detail; never contains credentials.
    pub detail: String,
}

/// Run the full discovery chain against one configured account using the
/// default per-step timeouts. Read-only: only GET/PROPFIND, never writes.
pub async fn discover(
    base: &str,
    username: &str,
    password: &SecretString,
    allow_private: bool,
) -> Vec<StepResult> {
    discover_with_timeouts(
        base,
        username,
        password,
        allow_private,
        ssrf::DEFAULT_CONNECT_TIMEOUT,
        ssrf::DEFAULT_READ_TIMEOUT,
    )
    .await
}

/// Structured discovery outcome (02-03 boot seeding, D-11/D-12): the step
/// trace plus the VEVENT calendars as `(url, display_name)` pairs. The
/// step-4 `detail` string stays human-readable — consumers must never
/// string-split it (02-02 notes).
#[derive(Debug, Clone)]
pub struct DiscoveryOutcome {
    pub steps: Vec<StepResult>,
    /// Empty when the chain did not reach step 4 (any earlier failure).
    pub calendars: Vec<(String, Option<String>)>,
}

/// [`discover_with_timeouts`] plus the structured calendar list — the seam
/// `lib::boot_open` seeds `calendars` rows from.
pub async fn discover_structured(
    base: &str,
    username: &str,
    password: &SecretString,
    allow_private: bool,
) -> DiscoveryOutcome {
    let (steps, calendars) = discover_chain(
        base,
        username,
        password,
        allow_private,
        ssrf::DEFAULT_CONNECT_TIMEOUT,
        ssrf::DEFAULT_READ_TIMEOUT,
    )
    .await;
    DiscoveryOutcome { steps, calendars }
}

/// [`discover`] with explicit connect/read timeouts so tests can inject short
/// deadlines and exercise [`StepStatus::Timeout`] without waiting 30s.
pub async fn discover_with_timeouts(
    base: &str,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Vec<StepResult> {
    discover_chain(base, username, password, allow_private, connect, read)
        .await
        .0
}

/// The chain itself: step trace + structured VEVENT calendars captured at
/// step 4 as `(url, display_name)` pairs. Every early exit returns the
/// trace with an empty calendar list.
#[allow(clippy::too_many_arguments)]
async fn discover_chain(
    base: &str,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> (Vec<StepResult>, Vec<(String, Option<String>)>) {
    let mut out: Vec<StepResult> = Vec::new();
    let mut structured: Vec<(String, Option<String>)> = Vec::new();

    // ---- Step 0: normalize + request-time SSRF resolve-then-pin (PD-6) ----
    let base_url = match Url::parse(base) {
        Ok(u) => ensure_trailing_slash(u),
        Err(e) => {
            out.push(result(
                0,
                StepStatus::ServerQuirk,
                base,
                None,
                format!("unparseable URL: {e}"),
            ));
            return (out, structured);
        }
    };
    if let Err((status, detail)) = client_for(&base_url, allow_private, connect, read) {
        out.push(result(0, status, base_url.as_str(), None, detail));
        return (out, structured);
    }
    out.push(result(
        0,
        StepStatus::Ok,
        base_url.as_str(),
        Some(base_url.as_str().to_string()),
        "configured URL normalized and SSRF-vetted".to_string(),
    ));

    // ---- Step 1: well-known (RFC 6764) ----
    let wk_url = base_url
        .join(".well-known/caldav")
        .expect("base_url is a valid http(s) URL");
    let endpoint = match well_known_endpoint(
        &wk_url,
        &base_url,
        username,
        password,
        allow_private,
        connect,
        read,
    )
    .await
    {
        Ok(Some(url)) => url,
        Ok(None) => {
            // A failure step was already recorded by the helper.
            return (out, structured);
        }
        Err((status, detail)) => {
            out.push(result(1, status, wk_url.as_str(), None, detail));
            return (out, structured);
        }
    };
    let wk_detail = if endpoint == base_url {
        "well-known 404 — using configured URL as DAV endpoint (escape hatch)".to_string()
    } else {
        format!("well-known resolved to {endpoint}")
    };
    out.push(result(
        1,
        StepStatus::Ok,
        wk_url.as_str(),
        Some(endpoint.as_str().to_string()),
        wk_detail,
    ));

    // ---- Step 2: principal (current-user-principal) ----
    let principal_url = match propfind_href(
        &endpoint,
        username,
        password,
        allow_private,
        connect,
        read,
        0,
        |r| r.current_user_principal.as_deref(),
    )
    .await
    {
        HrefOutcome::Found(url) => url,
        HrefOutcome::Missing(status, detail) => {
            out.push(result(2, status, endpoint.as_str(), None, detail));
            return (out, structured);
        }
    };
    out.push(result(
        2,
        StepStatus::Ok,
        endpoint.as_str(),
        Some(principal_url.as_str().to_string()),
        format!("current-user-principal -> {principal_url}"),
    ));

    // ---- Step 3: calendar-home-set (may be cross-host, e.g. iCloud) ----
    let home_url = match propfind_href(
        &principal_url,
        username,
        password,
        allow_private,
        connect,
        read,
        0,
        |r| r.calendar_home_set.as_deref(),
    )
    .await
    {
        HrefOutcome::Found(url) => url,
        HrefOutcome::Missing(status, detail) => {
            out.push(result(3, status, principal_url.as_str(), None, detail));
            return (out, structured);
        }
    };
    out.push(result(
        3,
        StepStatus::Ok,
        principal_url.as_str(),
        Some(home_url.as_str().to_string()),
        format!("calendar-home-set -> {home_url}"),
    ));

    // ---- Step 4: calendar list (Depth 1), filtered to VEVENT calendars ----
    let calendars =
        match list_calendars(&home_url, username, password, allow_private, connect, read).await {
            Ok(list) => list,
            Err((status, detail)) => {
                out.push(result(4, status, home_url.as_str(), None, detail));
                return (out, structured);
            }
        };
    // 02-03: capture the structured (url, display_name) list for boot
    // seeding — the step-4 `detail` string stays human-readable (never
    // string-split it downstream; 02-02 notes).
    structured = calendars
        .calendars
        .iter()
        .map(|c| (c.0.clone(), c.1.clone()))
        .collect();
    let included: Vec<String> = calendars
        .calendars
        .iter()
        .map(|c| match &c.1 {
            Some(name) => format!("{name} <{}>", c.0),
            None => c.0.clone(),
        })
        .collect();
    let skipped = calendars.skipped;
    out.push(result(
        4,
        StepStatus::Ok,
        home_url.as_str(),
        None,
        format!(
            "{} VEVENT calendar(s): {} (skipped {skipped} non-VEVENT/non-calendar collection(s))",
            included.len(),
            included.join(", ")
        ),
    ));

    // ---- Step 5: per-calendar report capability probe (first VEVENT calendar) ----
    match calendars.calendars.first() {
        None => out.push(result(
            5,
            StepStatus::Ok,
            home_url.as_str(),
            None,
            "no VEVENT calendars to probe".to_string(),
        )),
        Some(cal) => {
            let target = match Url::parse(&cal.0) {
                Ok(u) => u,
                Err(e) => {
                    out.push(result(
                        5,
                        StepStatus::ServerQuirk,
                        cal.0.as_str(),
                        None,
                        format!("unparseable calendar URL: {e}"),
                    ));
                    return (out, structured);
                }
            };
            let reports = match probe_reports(
                &target,
                username,
                password,
                allow_private,
                connect,
                read,
            )
            .await
            {
                Ok(r) => r,
                Err((status, detail)) => {
                    out.push(result(5, status, target.as_str(), None, detail));
                    return (out, structured);
                }
            };
            out.push(result(
                5,
                StepStatus::Ok,
                target.as_str(),
                None,
                if reports.is_empty() {
                    "no supported reports advertised".to_string()
                } else {
                    format!("supported reports: {}", reports.join(", "))
                },
            ));
        }
    }

    (out, structured)
}

// ---------------------------------------------------------------------------
// Step helpers.
// ---------------------------------------------------------------------------

/// Resolve the well-known endpoint. `Ok(None)` means a failure step was
/// already pushed by the caller (the helper returns the failure via `Err`).
#[allow(clippy::too_many_arguments)]
async fn well_known_endpoint(
    wk_url: &Url,
    base_url: &Url,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Result<Option<Url>, (StepStatus, String)> {
    let client = client_for(wk_url, allow_private, connect, read)?;
    let resp = send(&client, Method::GET, wk_url, username, password, None, None)
        .await
        .map_err(|status| (status, transport_detail(status)))?;
    let status = resp.status();
    if status == StatusCode::NOT_FOUND {
        // Escape hatch: the configured URL *is* the DAV endpoint.
        return Ok(Some(base_url.clone()));
    }
    if status.is_redirection() {
        let loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok());
        return match loc {
            Some(loc) => match wk_url.join(loc) {
                Ok(target) => {
                    if !same_host(base_url, &target) {
                        Err((
                            StepStatus::ProxyTrap,
                            format!(
                                "cross-host redirect to {} — broken proxy config, not followed (TM-P2-07)",
                                target.host_str().unwrap_or("?")
                            ),
                        ))
                    } else {
                        Ok(Some(target))
                    }
                }
                Err(e) => Err((
                    StepStatus::ProxyTrap,
                    format!("unparseable redirect Location {loc:?}: {e}"),
                )),
            },
            None => Err((
                StepStatus::ProxyTrap,
                "redirect without Location — broken proxy config".to_string(),
            )),
        };
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err((
            StepStatus::AuthFailed,
            "401 at discovery — auth required before redirect".to_string(),
        ));
    }
    if status.is_success() {
        // 200 at well-known: treat the configured URL as the endpoint.
        return Ok(Some(base_url.clone()));
    }
    Err((map_status(status), format!("well-known returned {status}")))
}

enum HrefOutcome {
    Found(Url),
    Missing(StepStatus, String),
}

/// PROPFIND `target` (Depth `depth`) and resolve the first response href for
/// which `pick` yields a value, against `target` (the URL that answered).
#[allow(clippy::too_many_arguments)]
async fn propfind_href(
    target: &Url,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
    depth: u32,
    pick: impl Fn(&DavResponse) -> Option<&str>,
) -> HrefOutcome {
    let responses = match do_propfind(
        target,
        username,
        password,
        allow_private,
        connect,
        read,
        depth,
    )
    .await
    {
        Ok(rs) => rs,
        Err((status, detail)) => return HrefOutcome::Missing(status, detail),
    };
    match responses.iter().find_map(pick) {
        Some(href) => match target.join(href) {
            Ok(url) => HrefOutcome::Found(url),
            Err(e) => HrefOutcome::Missing(
                StepStatus::ServerQuirk,
                format!("unparseable href {href:?}: {e}"),
            ),
        },
        None => HrefOutcome::Missing(
            StepStatus::ServerQuirk,
            "response contained no discoverable href".to_string(),
        ),
    }
}

/// A discovered calendar collection (resolved URL + display name).
struct Calendar(String, Option<String>);

struct CalendarList {
    calendars: Vec<Calendar>,
    skipped: usize,
}

/// Depth-1 PROPFIND of the home; keep only collections that are a `calendar`
/// AND advertise VEVENT (birthday/contact/reminder collections are skipped).
#[allow(clippy::too_many_arguments)]
async fn list_calendars(
    home_url: &Url,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Result<CalendarList, (StepStatus, String)> {
    let responses = do_propfind(
        home_url,
        username,
        password,
        allow_private,
        connect,
        read,
        1,
    )
    .await?;
    let mut calendars = Vec::new();
    let mut skipped = 0;
    for r in &responses {
        let is_vevent_calendar = r.is_calendar && r.components.iter().any(|c| c == "VEVENT");
        match (is_vevent_calendar, r.href.as_deref()) {
            (true, Some(href)) => match home_url.join(href) {
                Ok(url) => calendars.push(Calendar(url.to_string(), r.display_name.clone())),
                Err(_) => skipped += 1,
            },
            _ => skipped += 1,
        }
    }
    Ok(CalendarList { calendars, skipped })
}

#[allow(clippy::too_many_arguments)]
async fn probe_reports(
    target: &Url,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Result<Vec<String>, (StepStatus, String)> {
    let responses =
        do_propfind(target, username, password, allow_private, connect, read, 0).await?;
    let reports: Vec<String> = responses
        .iter()
        .filter(|r| !r.reports.is_empty())
        .flat_map(|r| r.reports.clone())
        .collect();
    Ok(reports)
}

/// The shared PROPFIND: build a pinned client for `target`, send with
/// proactive Basic auth, map the HTTP status, and parse a 207 body.
#[allow(clippy::too_many_arguments)]
async fn do_propfind(
    target: &Url,
    username: &str,
    password: &SecretString,
    allow_private: bool,
    connect: Duration,
    read: Duration,
    depth: u32,
) -> Result<Vec<DavResponse>, (StepStatus, String)> {
    let client = client_for(target, allow_private, connect, read)?;
    // PROPFIND is not an HTTP/1.1 standard method; http::Method::from_bytes
    // validates it (always succeeds for this constant).
    let method = Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid HTTP method");
    let resp = send(
        &client,
        method,
        target,
        username,
        password,
        Some(PROPFIND_BODY),
        Some(depth),
    )
    .await
    .map_err(|status| (status, transport_detail(status)))?;
    let status = resp.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err((
            StepStatus::AuthFailed,
            "401 — authentication failed (check username/password; Google hosts require OAuth2)"
                .to_string(),
        ));
    }
    if status == StatusCode::FORBIDDEN {
        return Err((
            StepStatus::Forbidden,
            "403 — authenticated but not permitted".to_string(),
        ));
    }
    if status == StatusCode::NOT_FOUND {
        return Err((StepStatus::NotFound, "404 — resource not found".to_string()));
    }
    if status.is_redirection() {
        return Err((
            StepStatus::ProxyTrap,
            "PROPFIND redirected — not followed (TM-P2-07)".to_string(),
        ));
    }
    if !status.is_success() {
        return Err((map_status(status), format!("PROPFIND returned {status}")));
    }
    let body = resp.text().await.map_err(|e| {
        (
            StepStatus::ServerQuirk,
            format!("failed to read response body: {e}"),
        )
    })?;
    Ok(parse_multistatus(&body))
}

/// Build a pinned client for `url`, mapping an SSRF verdict to a step status.
fn client_for(
    url: &Url,
    allow_private: bool,
    connect: Duration,
    read: Duration,
) -> Result<reqwest::Client, (StepStatus, String)> {
    ssrf::pinned_client_with_timeouts(url, allow_private, connect, read).map_err(|e| match e {
        SsrfBlock::Blocked { host, offenders } => (
            StepStatus::Blocked,
            format!(
                "host {host} resolves to blocked range(s) {offenders:?} — set allow_private = true only for trusted LAN calendars"
            ),
        ),
        SsrfBlock::Unresolvable { host } => (
            StepStatus::Unresolvable,
            format!("host {host} did not resolve — failing closed (D-13)"),
        ),
    })
}

/// Send one request with proactive Basic auth. **This is the single sanctioned
/// [`SecretString::expose`] call site in the discovery module** (Basic-auth
/// header construction); the password never appears in any `detail` or log.
async fn send(
    client: &reqwest::Client,
    method: Method,
    url: &Url,
    username: &str,
    password: &SecretString,
    body: Option<&str>,
    depth: Option<u32>,
) -> Result<reqwest::Response, StepStatus> {
    let mut req = client
        .request(method, url.clone())
        .basic_auth(username, Some(password.expose()));
    if let Some(d) = depth {
        req = req.header("Depth", d.to_string());
    }
    if let Some(b) = body {
        req = req
            .header(reqwest::header::CONTENT_TYPE, "text/xml; charset=utf-8")
            .body(b.to_string());
    }
    req.send().await.map_err(map_reqwest_error)
}

fn map_reqwest_error(e: reqwest::Error) -> StepStatus {
    if e.is_timeout() {
        StepStatus::Timeout
    } else if e.is_dns() {
        StepStatus::Unresolvable
    } else {
        StepStatus::Connect
    }
}

fn transport_detail(status: StepStatus) -> String {
    match status {
        StepStatus::Timeout => "request timed out (transport, not an HTTP status)".to_string(),
        StepStatus::Unresolvable => "host did not resolve — failing closed (D-13)".to_string(),
        StepStatus::Blocked => "host blocked by the SSRF guard".to_string(),
        _ => "connection failed".to_string(),
    }
}

fn map_status(status: StatusCode) -> StepStatus {
    let _ = status;
    StepStatus::ServerQuirk
}

fn same_host(a: &Url, b: &Url) -> bool {
    a.host_str() == b.host_str()
}

fn ensure_trailing_slash(mut url: Url) -> Url {
    if url.path().is_empty() || !url.path().ends_with('/') {
        let mut p = url.path().to_string();
        p.push('/');
        url.set_path(&p);
    }
    url
}

fn result(
    step: usize,
    status: StepStatus,
    url: &str,
    resolved_url: Option<String>,
    detail: String,
) -> StepResult {
    StepResult {
        step,
        name: STEPS[step].to_string(),
        url: url.to_string(),
        status,
        resolved_url,
        detail,
    }
}

// ---------------------------------------------------------------------------
// DAV multistatus parsing (quick-xml 0.42 — Cow events, no decoder()).
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct DavResponse {
    href: Option<String>,
    current_user_principal: Option<String>,
    calendar_home_set: Option<String>,
    is_collection: bool,
    is_calendar: bool,
    components: Vec<String>,
    reports: Vec<String>,
    display_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HrefKind {
    Response,
    Principal,
    HomeSet,
}

/// Parse a `DAV:multistatus` response body into one [`DavResponse`] per
/// `<d:response>`. Element matching is by local name so namespaced and
/// un-namespaced vendor XML both work.
fn parse_multistatus(xml: &str) -> Vec<DavResponse> {
    let mut reader = Reader::from_str(xml);
    let mut responses = Vec::new();
    let mut current = DavResponse::default();
    let mut in_cup = false;
    let mut in_chs = false;
    let mut in_resourcetype = false;
    let mut in_sccs = false;
    let mut in_report = false;
    let mut awaiting_report_name = false;
    let mut in_displayname = false;
    let mut pending_href: Option<HrefKind> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) => {
                let name = start.local_name().into_inner();
                match name {
                    "response" => {
                        current = DavResponse::default();
                    }
                    "href" => {
                        pending_href = Some(if in_cup {
                            HrefKind::Principal
                        } else if in_chs {
                            HrefKind::HomeSet
                        } else {
                            HrefKind::Response
                        });
                    }
                    "current-user-principal" => in_cup = true,
                    "calendar-home-set" => in_chs = true,
                    "resourcetype" => in_resourcetype = true,
                    "supported-calendar-component-set" => in_sccs = true,
                    "report" => {
                        in_report = true;
                        awaiting_report_name = true;
                    }
                    "getdisplayname" => in_displayname = true,
                    "collection" if in_resourcetype => current.is_collection = true,
                    "calendar" if in_resourcetype => current.is_calendar = true,
                    "comp" if in_sccs => read_comp_name(&start, &mut current),
                    _ => {}
                }
            }
            Ok(Event::Empty(start)) => {
                let name = start.local_name().into_inner();
                if in_resourcetype {
                    if name == "collection" {
                        current.is_collection = true;
                    } else if name == "calendar" {
                        current.is_calendar = true;
                    }
                }
                if in_sccs && name == "comp" {
                    read_comp_name(&start, &mut current);
                }
                if in_report && awaiting_report_name {
                    current.reports.push(name.to_string());
                    awaiting_report_name = false;
                }
            }
            Ok(Event::Text(text)) => {
                let txt = text.as_ref();
                if let Some(kind) = pending_href {
                    let t = txt.trim();
                    if !t.is_empty() {
                        match kind {
                            HrefKind::Response => current.href = Some(t.to_string()),
                            HrefKind::Principal => {
                                current.current_user_principal = Some(t.to_string())
                            }
                            HrefKind::HomeSet => current.calendar_home_set = Some(t.to_string()),
                        }
                    }
                } else if in_displayname {
                    let t = txt.trim();
                    if !t.is_empty() {
                        current.display_name = Some(t.to_string());
                    }
                }
            }
            Ok(Event::End(end)) => {
                let name = end.local_name().into_inner();
                match name {
                    "response" => responses.push(std::mem::take(&mut current)),
                    "href" => pending_href = None,
                    "current-user-principal" => in_cup = false,
                    "calendar-home-set" => in_chs = false,
                    "resourcetype" => in_resourcetype = false,
                    "supported-calendar-component-set" => in_sccs = false,
                    "report" => {
                        in_report = false;
                        awaiting_report_name = false;
                    }
                    "getdisplayname" => in_displayname = false,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    responses
}

/// Read the `name` attribute of a `<c:comp name="VEVENT"/>` element.
fn read_comp_name(start: &quick_xml::events::BytesStart<'_>, current: &mut DavResponse) {
    for attr in start.attributes().flatten() {
        if attr.key.local_name().into_inner() == "name" {
            current.components.push(attr.value.into_owned());
        }
    }
}
