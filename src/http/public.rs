//! Public handlers: slot page, book POST (PRG), confirmation, .ics, 404.
//! Slug params are validated against ^[a-z0-9-]{1,64}$ BEFORE any DB lookup
//! (TM-P1-04). Logging carries method/path/status only — never bodies or PII.

use askama::Template;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::{
    HeaderMap, HeaderName, HeaderValue, StatusCode,
    header::{CONTENT_TYPE, SET_COOKIE},
};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{Duration, NaiveDate, NaiveDateTime};
use chrono_tz::Tz;
use serde::Deserialize;
use std::collections::HashMap;
use validator::{Validate, ValidateEmail};

use crate::availability::engine::{
    DayOutcome, OpenSlot, RuleReason, SlotSpec, day_outcome, group_by_day_part,
};
use crate::availability::tz::{day_boundaries_in_zone, local_to_utc, visitor_zone_or_default};
use crate::booking::error::BookingError;
use crate::booking::service::{self, NewBooking, OutboxSeedPolicy, RescheduleError};
use crate::booking::tokens::{self, TokenRejection, TokenRejectionOrNotFound};
use crate::calendar::{CalendarHealth, Interval};
use crate::config::valid_slug;
use crate::db::Result as DbResult;
use crate::db::models::{self, BookingRow, DATETIME_FMT, EventTypeRow};
use crate::db::outbox;
use crate::ics::build_ics;
use sqlx::Connection;

use super::AppState;
use super::templates::{HtmlTemplate, accent_css};

// UI-SPEC copy strings (verbatim, Copywriting Contract).
pub const SLOT_TAKEN_COPY: &str =
    "That slot was just booked by someone else. Pick another time — the list is up to date.";
pub const GENERIC_SUBMIT_COPY: &str = "Something went wrong and your booking wasn't saved. \
    Try again — if it keeps happening, let the host know.";
pub const SERVER_ERROR_COPY: &str = "The server hit an unexpected error. Try again in a moment.";

/// Reschedule success banner (PD-28 inline confirmation, 04-02 Task 2):
/// rendered above the fresh self-service links on the moved booking's
/// inline confirmation.
pub const RESCHEDULED_BANNER: &str = "Your meeting has been rescheduled.";

/// Visitor-timezone cookie name (D-04). Deliberately NOT HttpOnly — see
/// `slot_page`'s Set-Cookie construction.
pub const TZ_COOKIE: &str = "bookie_tz";

/// Read one cookie value from the request's `Cookie` header(s).
fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    headers.get_all("cookie").iter().find_map(|h| {
        h.to_str()
            .ok()?
            .split(';')
            .map(str::trim)
            .find_map(|c| c.strip_prefix(prefix.as_str()))
    })
}

/// Booking form (BOOK-02: name/email/notes + additional attendees).
#[derive(Debug, Deserialize, Validate)]
pub struct BookForm {
    pub slot: String,
    #[validate(length(min = 1, message = "Please tell us your name."))]
    pub name: String,
    #[validate(email(message = "That doesn't look like an email address."))]
    pub email: String,
    #[serde(default)]
    pub notes: String,
    /// Comma-separated additional attendee emails (parsed + validated
    /// separately, stored as a JSON array on the booking row).
    #[serde(default)]
    pub attendees: String,
}

/// One option in the tz selector (curated ~40 zones + current/detected).
#[derive(Debug, Clone)]
pub struct TzOption {
    pub name: String,
    pub selected: bool,
}

/// Booking form state for the booking_panel partial: submit values echoed
/// back on re-render, per-field Copy-table errors, selection echo.
#[derive(Debug, Clone)]
pub struct FormState {
    pub slot: String,
    /// "Mon 7 Dec, 09:00–09:30 (Europe/Paris)" — rendered after "Booked: ".
    pub echo: Option<String>,
    pub name: String,
    pub email: String,
    pub notes: String,
    pub attendees: String,
    pub name_err: Option<String>,
    pub email_err: Option<String>,
    pub attendees_err: Option<String>,
    /// Panel-level error (409 race, generic submit failure).
    pub form_error: Option<String>,
}

/// Slots panel fragment view (hx-get day/tz switches). Fields must stay a
/// subset of `SlotPageView` — slot.html includes the same partial template.
#[derive(Template)]
#[template(path = "slots_panel.html")]
pub struct SlotsPanelView {
    pub host_slug: String,
    pub event_slug: String,
    pub panel: Option<DayPanelView>,
    pub empty_day_label: String,
    pub any_slots: bool,
    /// PD-20 page-level state — the fragment MUST distinguish the
    /// unreachable state on partial refresh (the self-heal poll swaps
    /// this fragment in; the banner has to survive/behave on it).
    pub state: PageState,
    /// The selected day's render state (empty-state block copy).
    pub day_state: DayStateView,
}

/// Booking form fragment view (slot select + error re-renders).
#[derive(Template)]
#[template(path = "booking_panel.html")]
pub struct BookingPanelView {
    pub host_slug: String,
    pub event_slug: String,
    /// FULL endpoint path the form posts to (booking_panel.html action +
    /// hx-post) — 04-02 form_action threading: the booking page passes the
    /// current `/h/{host}/{event}/book` path (byte-identical to the old
    /// hardcoded value); the reschedule picker passes the full
    /// `/h/{host}/{event}/book/{id}/reschedule?t=…` path. A bare `/book`
    /// default would 404 the form silently.
    pub form_action: String,
    pub form: Option<FormState>,
}

/// Curated common IANA zones for the native select popover (UI-SPEC D-04
/// "curated ~40 common zones"; the visitor's detected/current zone is
/// appended by the server or the inline script when missing).
pub const COMMON_ZONES: &[&str] = &[
    "UTC",
    "Africa/Cairo",
    "Africa/Johannesburg",
    "Africa/Lagos",
    "Africa/Nairobi",
    "America/Argentina/Buenos_Aires",
    "America/Bogota",
    "America/Chicago",
    "America/Denver",
    "America/Lima",
    "America/Los_Angeles",
    "America/Mexico_City",
    "America/New_York",
    "America/Sao_Paulo",
    "America/Toronto",
    "America/Vancouver",
    "Asia/Bangkok",
    "Asia/Dhaka",
    "Asia/Dubai",
    "Asia/Hong_Kong",
    "Asia/Jakarta",
    "Asia/Karachi",
    "Asia/Kolkata",
    "Asia/Manila",
    "Asia/Seoul",
    "Asia/Shanghai",
    "Asia/Singapore",
    "Asia/Tokyo",
    "Atlantic/Reykjavik",
    "Australia/Melbourne",
    "Australia/Perth",
    "Australia/Sydney",
    "Europe/Athens",
    "Europe/Berlin",
    "Europe/Brussels",
    "Europe/Copenhagen",
    "Europe/Dublin",
    "Europe/Helsinki",
    "Europe/Istanbul",
    "Europe/Kyiv",
    "Europe/Lisbon",
    "Europe/London",
    "Europe/Madrid",
    "Europe/Moscow",
    "Europe/Oslo",
    "Europe/Paris",
    "Europe/Prague",
    "Europe/Rome",
    "Europe/Stockholm",
    "Europe/Vienna",
    "Europe/Warsaw",
    "Europe/Zurich",
    "Pacific/Auckland",
];

fn tz_options(visitor: Tz, host: Tz) -> Vec<TzOption> {
    let mut names: Vec<&str> = COMMON_ZONES.to_vec();
    for extra in [visitor.name(), host.name()] {
        if !names.contains(&extra) {
            names.push(extra);
        }
    }
    names
        .iter()
        .map(|n| TzOption {
            name: (*n).to_string(),
            selected: *n == visitor.name(),
        })
        .collect()
}

#[derive(Template)]
#[template(path = "slot.html")]
pub struct SlotPageView {
    pub host_slug: String,
    pub event_slug: String,
    pub event_title: String,
    pub event_description: String,
    pub duration_min: i64,
    pub host_name: String,
    /// The VISITOR's active zone (D-08); host zone is the fallback.
    pub zone_label: String,
    /// Host zone IANA name — the inline Intl snippet compares against it.
    pub host_zone: String,
    /// Options for the native tz select popover (D-04).
    pub tz_options: Vec<TzOption>,
    /// The 14-day day strip (visitor-zone calendar days, D-08).
    pub days: Vec<DayView>,
    /// Slots of the selected day, grouped Morning/Afternoon/Evening.
    /// `None` = selected day has zero slots (the BOOK-06 empty states
    /// render instead — see `day_state`).
    pub panel: Option<DayPanelView>,
    /// Display label of the selected day (for the empty-state copy).
    pub empty_day_label: String,
    pub any_slots: bool,
    /// PD-20 page-level state: `Unreachable` = the D-13 fail-closed state
    /// (02-03's provider-health fact) — zero slots page-wide, the whole
    /// page carries the unreachable banner.
    pub state: PageState,
    /// The SELECTED day's render state (empty-state block + strip hints).
    pub day_state: DayStateView,
    pub error: Option<String>,
    /// Booking form state (`None` until a slot is selected — the form is
    /// revealed by the htmx swap into #booking-panel).
    pub form: Option<FormState>,
    /// FULL endpoint path the (revealed) form posts to — the DEFAULT is the
    /// current `/h/{host}/{event}/book` path (byte-compatible with the old
    /// hardcoded template value); the reschedule picker overrides it with the
    /// full `/book/{id}/reschedule?t=…` path (04-02 form_action threading).
    pub form_action: String,
    /// D-06 inline accent :root block (computed in Rust at render time).
    pub accent_css: String,
}

/// One day chip in the strip: plain anchor until 01-03's htmx enhancement.
#[derive(Debug, Clone)]
pub struct DayView {
    pub label: String,
    pub href: String,
    /// Zero-slot days are dimmed and not clickable (UI-SPEC State Matrix).
    pub disabled: bool,
    pub selected: bool,
    /// The day's engine outcome projection (PD-20): disabled chips carry
    /// the derivable reason as `title_hint` (UI-SPEC day-strip semantics).
    pub state: DayStateView,
}

/// One Morning/Afternoon/Evening group on the selected day.
#[derive(Debug, Clone)]
pub struct DayPanelView {
    pub groups: Vec<SlotGroupView>,
}

#[derive(Debug, Clone)]
pub struct SlotGroupView {
    pub name: String,
    pub slots: Vec<SlotView>,
}

#[derive(Debug, Clone)]
pub struct SlotView {
    /// Hidden-field value: host-local naive ISO ('YYYY-MM-DDTHH:MM:SS') —
    /// the submit contract is host wall-clock regardless of display zone.
    pub value: String,
    /// Display label: HH:MM in the VISITOR zone (D-08).
    pub time: String,
}

/// Page-level render state (PD-20). `Unreachable` layers the D-13
/// fail-closed banner over the whole page (02-03's provider-health fact);
/// `Ok` renders the per-day engine outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageState {
    Ok,
    Unreachable,
}

impl PageState {
    pub fn is_unreachable(self) -> bool {
        matches!(self, Self::Unreachable)
    }
}

/// Per-day outcome kind projected for rendering (PD-20). `Unavailable`
/// marks the D-13 fail-closed state: per-day outcomes are NOT computed
/// while the calendar is unreachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Slots,
    FullyBooked,
    RulesExcluded,
    Unavailable,
}

/// One day's render-facing state: which empty-state block the template
/// renders + the day-strip reason hint. `reason_copy` is fixed UI copy
/// from the closed engine enum ([`RuleReason`] → TM-P2-19) — free text
/// from config or provider never reaches a banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayStateView {
    pub outcome_kind: OutcomeKind,
    pub reason_copy: Option<&'static str>,
    pub title_hint: String,
}

impl DayStateView {
    pub fn is_fully_booked(&self) -> bool {
        matches!(self.outcome_kind, OutcomeKind::FullyBooked)
    }

    pub fn is_rules_excluded(&self) -> bool {
        matches!(self.outcome_kind, OutcomeKind::RulesExcluded)
    }
}

/// Day-strip reason hints (UI-SPEC day-strip semantics): fixed copy,
/// never free text (TM-P2-19).
const UNREACHABLE_HINT: &str = "Calendar temporarily unavailable";
const FULLY_BOOKED_HINT: &str = "Fully booked";

/// UI-SPEC §3 reason copy — the closed engine enum mapped to fixed
/// template strings (TM-P2-19).
fn reason_copy(reason: RuleReason) -> &'static str {
    match reason {
        RuleReason::BlockedDay => "Day blocked",
        RuleReason::OutsideHours => "Outside your available hours",
        RuleReason::MinNotice => "Booked out of advance window",
        RuleReason::BookingWindow => "Outside the booking window",
    }
}

/// Project one day's engine verdict (PD-20) into its render state.
fn day_state_view(outcome: &DayOutcome) -> DayStateView {
    match outcome {
        DayOutcome::Slots(_) => DayStateView {
            outcome_kind: OutcomeKind::Slots,
            reason_copy: None,
            title_hint: String::new(),
        },
        DayOutcome::FullyBooked { .. } => DayStateView {
            outcome_kind: OutcomeKind::FullyBooked,
            reason_copy: None,
            title_hint: FULLY_BOOKED_HINT.to_string(),
        },
        DayOutcome::RulesExcluded { reason } => {
            let copy = reason_copy(*reason);
            DayStateView {
                outcome_kind: OutcomeKind::RulesExcluded,
                reason_copy: Some(copy),
                title_hint: copy.to_string(),
            }
        }
    }
}

#[derive(Template)]
#[template(path = "confirmation.html")]
pub struct ConfirmationView {
    pub host_name: String,
    pub event_title: String,
    pub when: String,
    pub you: String,
    pub video: Option<String>,
    pub notes: Option<String>,
    pub ics_url: String,
    pub back_url: String,
    pub email: String,
    pub accent_css: String,
    /// Tokenized self-service links (D-16, BOOK-04, BOOK-05).
    pub reschedule_url: String,
    pub cancel_url: String,
    /// Optional status banner — `Some` only on the reschedule success render
    /// (PD-28 inline confirmation); `None` on the plain confirmation page
    /// keeps every existing render byte-identical.
    pub banner: Option<String>,
}

#[derive(Template)]
#[template(path = "error_404.html")]
pub struct NotFoundView {
    pub accent_css: String,
}

#[derive(Template)]
#[template(path = "token_rejected.html")]
pub struct TokenRejectedView {
    pub accent_css: String,
    pub cause: String,
    pub issuing_action: String,
}

#[derive(Template)]
#[template(path = "cancelled.html")]
pub struct CancelledView {
    pub accent_css: String,
    pub attendee_email: String,
    pub back_url: String,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Build the D-04 tz cookie header value (validated zone only).
/// Deliberately NOT HttpOnly — the inline `Intl` snippet must be able to
/// set it from JS, unlike MoriNet's HttpOnly session cookie
/// (server.rs:472). Same construction minus HttpOnly.
fn tz_cookie_value(visitor: Tz) -> String {
    format!(
        "{TZ_COOKIE}={}; Max-Age=31536000; Path=/; SameSite=Lax",
        visitor.name()
    )
}

fn push_tz_cookie(resp: &mut Response, visitor: Tz) {
    if let Ok(v) = HeaderValue::from_str(&tz_cookie_value(visitor)) {
        resp.headers_mut().append(SET_COOKIE, v);
    }
}

/// GET /h/{host_slug}/{event_slug} — server-rendered slot page.
/// Visitor zone resolution (D-04): `?tz=` query wins over the `bookie_tz`
/// cookie; both are validated against chrono-tz, unknown values fall back to
/// the host zone (TM-P1-04: the value never reaches SQL or any path surface).
pub async fn slot_page(
    State(state): State<AppState>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let tz_query = params.get("tz").map(String::as_str);
    let visitor = visitor_zone_or_default(
        tz_query.or_else(|| cookie_value(&headers, TZ_COOKIE)),
        state.cfg.host.timezone,
    );
    // `day` is parsed as a strict YYYY-MM-DD NaiveDate or ignored (TM-P1-04).
    let selected = params
        .get("day")
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    match render_slot(&state, &et, None, visitor, selected).await {
        Ok(view) => {
            let mut resp = HtmlTemplate(view).into_response();
            if tz_query.is_some() {
                push_tz_cookie(&mut resp, visitor);
            }
            resp
        }
        Err(e) => {
            tracing::error!(error = %e, "slot page query failed");
            server_error_response()
        }
    }
}

/// GET …/slots — slots panel fragment for htmx day/tz switches
/// (`hx-get hx-target="#slots-panel"`). HX-Request is optional, not
/// required: the same fragment serves any fragment caller. Lives inside
/// the same public Router group so 01-04's limiter covers it (TM-P1-02).
pub async fn slots_fragment(
    State(state): State<AppState>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let tz_query = params.get("tz").map(String::as_str);
    let visitor = visitor_zone_or_default(
        tz_query.or_else(|| cookie_value(&headers, TZ_COOKIE)),
        state.cfg.host.timezone,
    );
    let selected = params
        .get("day")
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    match render_slot(&state, &et, None, visitor, selected).await {
        Ok(view) => {
            let frag = SlotsPanelView {
                host_slug: view.host_slug,
                event_slug: view.event_slug,
                panel: view.panel,
                empty_day_label: view.empty_day_label,
                any_slots: view.any_slots,
                state: view.state,
                day_state: view.day_state.clone(),
            };
            let mut resp = HtmlTemplate(frag).into_response();
            if tz_query.is_some() {
                push_tz_cookie(&mut resp, visitor);
            }
            resp
        }
        Err(e) => {
            tracing::error!(error = %e, "slots fragment query failed");
            server_error_response()
        }
    }
}

/// GET …/form?slot=YYYY-MM-DDTHH:MM:SS — booking form fragment revealed
/// on slot select (UI-SPEC "Slot selection → form reveal"). The slot is
/// host wall-clock (submit contract); the echo renders in visitor zone.
pub async fn form_fragment(
    State(state): State<AppState>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let visitor = visitor_zone_or_default(
        params
            .get("tz")
            .map(String::as_str)
            .or_else(|| cookie_value(&headers, TZ_COOKIE)),
        state.cfg.host.timezone,
    );
    // Strict parse only — an off-contract slot value is a 404, never SQL.
    let Some(raw) = params.get("slot") else {
        return not_found_view(&state);
    };
    let Ok(local_start) = NaiveDateTime::parse_from_str(raw, DATETIME_FMT) else {
        return not_found_view(&state);
    };
    let echo = selection_echo(&et, local_start, state.cfg.host.timezone, visitor);
    // 04-02 reschedule context: a slot click on the reschedule picker
    // carries the picker URL (incl. ?t=) in Referer — verify it with the
    // read-side peek and, when valid, point the revealed form at the
    // reschedule POST and pre-fill the booking's details. A forged or dead
    // Referer falls through to the DEFAULT /book form: no reschedule
    // context, no PII without a valid token. TM-P3-06: never log the
    // Referer or the token.
    let mut form_action = format!("/h/{}/{}/book", state.cfg.host.slug, event_slug);
    let mut prefill: Option<(String, String, String, String)> = None;
    if let Some(referer) = headers.get("referer").and_then(|v| v.to_str().ok())
        && let Some((bid, token)) = parse_reschedule_referer(referer)
    {
        // Read-side peek — the SAME classify rules as the POST-side arbiter.
        let peek = matches!(
            tokens::verify_token(
                state.store.pool(),
                &token,
                bid,
                "reschedule",
                (state.clock)()
            )
            .await,
            Ok(Ok(()))
        );
        if peek
            && let Ok(Some(booking)) = models::booking_by_id(state.store.pool(), bid, et.id).await
            && booking.status != "cancelled"
        {
            form_action = format!(
                "/h/{}/{}/book/{}/reschedule?t={}",
                state.cfg.host.slug, event_slug, bid, token
            );
            prefill = Some((
                booking.attendee_name.clone(),
                booking.attendee_email.clone(),
                booking.notes.clone(),
                attendees_csv(&booking.attendees_json),
            ));
        }
    }
    let (name, email, notes, attendees) = prefill.unwrap_or_default();
    let view = BookingPanelView {
        host_slug: state.cfg.host.slug.clone(),
        event_slug: et.slug.clone(),
        form_action,
        form: Some(FormState {
            slot: raw.clone(),
            echo: Some(echo),
            name,
            email,
            notes,
            attendees,
            name_err: None,
            email_err: None,
            attendees_err: None,
            form_error: None,
        }),
    };
    HtmlTemplate(view).into_response()
}

/// "Mon 7 Dec, 09:00–09:30 (Europe/Paris)" — Copy-table selection echo.
/// The submitted slot value is HOST wall-clock (submit contract); the echo
/// displays it in the visitor zone (D-08) and labels that zone.
fn selection_echo(et: &EventTypeRow, local_start: NaiveDateTime, host: Tz, visitor: Tz) -> String {
    let mins = Duration::minutes(et.duration_min);
    // Gap fallback (shouldn't happen — the grid excludes gap slots): show
    // the raw wall clock rather than nothing.
    let (s, e) = match local_to_utc(local_start, &host) {
        Some(utc) => (
            utc.with_timezone(&visitor),
            (utc + mins).with_timezone(&visitor),
        ),
        None => (
            local_start.and_utc().with_timezone(&visitor),
            (local_start + mins).and_utc().with_timezone(&visitor),
        ),
    };
    format!(
        "{}, {}–{} ({})",
        s.format("%a %-d %b"),
        s.format("%H:%M"),
        e.format("%H:%M"),
        visitor.name()
    )
}

/// True when the request carries htmx's `HX-Request: true` marker.
fn is_htmx(headers: &HeaderMap) -> bool {
    headers
        .get("hx-request")
        .is_some_and(|v| v.to_str().is_ok_and(|s| s.eq_ignore_ascii_case("true")))
}

/// Parse the comma-separated additional-attendees field into validated
/// emails. `Err(())` when any entry is not an email (Copy-table email error
/// is shown on the attendees field). Empty entries are ignored.
fn parse_attendees(raw: &str) -> Result<Vec<String>, ()> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if !p.validate_email() {
            return Err(());
        }
        out.push(p.to_string());
    }
    Ok(out)
}

/// Per-field Copy-table error messages from validator (name, email).
fn field_errors(form: &BookForm) -> (Option<String>, Option<String>) {
    let Err(errs) = form.validate() else {
        return (None, None);
    };
    let msg = |field: &str| match errs.errors().get(field) {
        Some(validator::ValidationErrorsKind::Field(kinds)) => kinds
            .first()
            .and_then(|e| e.message.clone())
            .map(|m| m.to_string()),
        _ => None,
    };
    (msg("name"), msg("email"))
}

/// Render the booking panel partial with the submitted values echoed back.
fn panel_html(
    state: &AppState,
    event_slug: &str,
    form: &BookForm,
    errors: (Option<String>, Option<String>, Option<String>),
    form_error: Option<String>,
    echo: Option<String>,
    form_action: String,
) -> String {
    let view = BookingPanelView {
        host_slug: state.cfg.host.slug.clone(),
        event_slug: event_slug.to_string(),
        form_action,
        form: Some(FormState {
            slot: form.slot.clone(),
            echo,
            name: form.name.clone(),
            email: form.email.clone(),
            notes: form.notes.clone(),
            attendees: form.attendees.clone(),
            name_err: errors.0,
            email_err: errors.1,
            attendees_err: errors.2,
            form_error,
        }),
    };
    view.render().unwrap_or_default()
}

/// POST /h/{host_slug}/{event_slug}/book — claim + PRG redirect to the
/// confirmation page. Plain (no-JS) POSTs keep full-page semantics: SlotTaken
/// re-renders the slot page with the inline 409 copy, validation errors
/// re-render with inline field copy. htmx POSTs get partials: HX-Redirect on
/// success, the form partial with per-field errors on 422, and on 409 the
/// form swaps to the danger copy while the slot grid re-renders without the
/// taken slot via out-of-band swap (UI-SPEC race contract, TM-P1-01).
pub async fn book(
    State(state): State<AppState>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<BookForm>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let is_hx = is_htmx(&headers);
    // 04-02 form_action: the FULL /book endpoint path — the value
    // booking_panel.html hardcoded before parameterization.
    let book_action = format!("/h/{}/{}/book", state.cfg.host.slug, event_slug);
    // Re-renders keep the visitor's zone (cookie only — a POST carries no
    // ?tz= query; the form action is zone-agnostic by design).
    let visitor =
        visitor_zone_or_default(cookie_value(&headers, TZ_COOKIE), state.cfg.host.timezone);
    let echo = NaiveDateTime::parse_from_str(&form.slot, DATETIME_FMT)
        .ok()
        .map(|ls| selection_echo(&et, ls, state.cfg.host.timezone, visitor));

    // Server-side validation (no JS validation in Phase 1).
    let (name_err, email_err) = field_errors(&form);
    let attendees_err = match parse_attendees(&form.attendees) {
        Ok(_) => None,
        Err(()) => Some("That doesn't look like an email address.".to_string()),
    };
    if name_err.is_some() || email_err.is_some() || attendees_err.is_some() {
        if is_hx {
            let html = panel_html(
                &state,
                &event_slug,
                &form,
                (name_err, email_err, attendees_err),
                None,
                echo,
                book_action.clone(),
            );
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                [(CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response();
        }
        let msg = name_err
            .or(email_err)
            .or(attendees_err)
            .unwrap_or_else(|| GENERIC_SUBMIT_COPY.to_string());
        return with_status(
            render_slot(&state, &et, Some(msg), visitor, None).await,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    let Ok(local_start) = NaiveDateTime::parse_from_str(&form.slot, DATETIME_FMT) else {
        if is_hx {
            let html = panel_html(
                &state,
                &event_slug,
                &form,
                (None, None, None),
                Some(GENERIC_SUBMIT_COPY.to_string()),
                None,
                book_action.clone(),
            );
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                [(CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response();
        }
        return with_status(
            render_slot(
                &state,
                &et,
                Some(GENERIC_SUBMIT_COPY.to_string()),
                visitor,
                None,
            )
            .await,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    };
    let now = (state.clock)();
    // Validation above guarantees parse_attendees succeeds here.
    let attendees = parse_attendees(&form.attendees).unwrap_or_default();
    let attendees_json = serde_json::to_string(&attendees).unwrap_or_else(|_| "[]".to_string());
    let req = NewBooking {
        event_type: &et,
        local_start,
        attendee_name: form.name.clone(),
        attendee_email: form.email.clone(),
        attendees_json,
        notes: form.notes.clone(),
    };
    let _redirect = format!("/h/{}/{}/book/{}", state.cfg.host.slug, event_slug, "{id}");
    // 04-04 / PD-39: the seed policy is derived from the [email] config
    // section HERE, at the http boundary — disabled kinds create no rows.
    let seed_policy = OutboxSeedPolicy::from_email_section(&state.cfg.email);
    match service::book(
        state.store.pool(),
        req,
        &state.cfg.host.timezone,
        now,
        state.cfg.video.kmeet_host.as_deref(),
        seed_policy,
    )
    .await
    {
        Ok(claimed) => {
            // SEC-01: the confirmation secret rides as ?s= on the redirect.
            // TM-P3-03: never log the query string — tracing fields carry
            // method/path/status/booking-id only.
            let location = format!(
                "/h/{}/{}/book/{}?s={}",
                state.cfg.host.slug, event_slug, claimed.row.id, claimed.confirm_secret
            );
            if is_hx {
                // htmx navigates on HX-Redirect; 204 keeps noSwap semantics.
                return (
                    StatusCode::NO_CONTENT,
                    [(HeaderName::from_static("hx-redirect"), location)],
                )
                    .into_response();
            }
            Redirect::to(&location).into_response()
        }
        Err(BookingError::SlotTaken) => {
            if is_hx {
                // Race contract: form area swaps to the danger copy and the
                // slot grid re-renders without the taken slot (OOB swap).
                let panel = panel_html(
                    &state,
                    &event_slug,
                    &form,
                    (None, None, None),
                    Some(SLOT_TAKEN_COPY.to_string()),
                    echo,
                    book_action.clone(),
                );
                let oob = match render_slot(&state, &et, None, visitor, Some(local_start.date()))
                    .await
                {
                    Ok(view) => {
                        let frag = SlotsPanelView {
                            host_slug: view.host_slug,
                            event_slug: view.event_slug,
                            panel: view.panel,
                            empty_day_label: view.empty_day_label,
                            any_slots: view.any_slots,
                            state: view.state,
                            day_state: view.day_state.clone(),
                        };
                        match frag.render() {
                            Ok(html) => format!(
                                "<div id=\"slots-panel\" class=\"stack-xs\" aria-live=\"polite\" hx-swap-oob=\"true\">{html}</div>"
                            ),
                            Err(e) => {
                                tracing::error!(error = %e, "409 oob render failed");
                                String::new()
                            }
                        }
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "409 slot re-render failed");
                        String::new()
                    }
                };
                return (
                    StatusCode::CONFLICT,
                    [(CONTENT_TYPE, "text/html; charset=utf-8")],
                    format!("{panel}{oob}"),
                )
                    .into_response();
            }
            with_status(
                render_slot(
                    &state,
                    &et,
                    Some(SLOT_TAKEN_COPY.to_string()),
                    visitor,
                    None,
                )
                .await,
                StatusCode::CONFLICT,
            )
        }
        Err(BookingError::UnknownEvent) => not_found_view(&state),
        Err(BookingError::InvalidSlot | BookingError::OutsideWindow) => {
            if is_hx {
                let html = panel_html(
                    &state,
                    &event_slug,
                    &form,
                    (None, None, None),
                    Some(GENERIC_SUBMIT_COPY.to_string()),
                    echo,
                    book_action.clone(),
                );
                return (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    [(CONTENT_TYPE, "text/html; charset=utf-8")],
                    html,
                )
                    .into_response();
            }
            with_status(
                render_slot(
                    &state,
                    &et,
                    Some(GENERIC_SUBMIT_COPY.to_string()),
                    visitor,
                    None,
                )
                .await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
        }
        Err(BookingError::Db(e)) => {
            tracing::error!(error = %e, "booking write failed");
            if is_hx {
                let html = panel_html(
                    &state,
                    &event_slug,
                    &form,
                    (None, None, None),
                    Some(GENERIC_SUBMIT_COPY.to_string()),
                    echo,
                    book_action.clone(),
                );
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    [(CONTENT_TYPE, "text/html; charset=utf-8")],
                    html,
                )
                    .into_response();
            }
            with_status(
                render_slot(
                    &state,
                    &et,
                    Some(GENERIC_SUBMIT_COPY.to_string()),
                    visitor,
                    None,
                )
                .await,
                StatusCode::INTERNAL_SERVER_ERROR,
            )
        }
    }
}

/// GET /h/{host}/{event}/book/{booking_id} — confirmation page.
/// SEC-01: requires ?s=<32-hex-chars> matching the booking's stored hash.
pub async fn confirmation(
    State(state): State<AppState>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let visitor =
        visitor_zone_or_default(cookie_value(&headers, TZ_COOKIE), state.cfg.host.timezone);
    let secret = query.get("s").map(|s| s.as_str());
    let Some(view) = confirmation_view(
        &state,
        &host_slug,
        &event_slug,
        &booking_id,
        visitor,
        secret,
    )
    .await
    else {
        return not_found_view(&state);
    };
    HtmlTemplate(view).into_response()
}

/// GET …/book/{booking_id}/calendar.ics — TZID-qualified VEVENT (never Z).
/// SEC-01: requires ?s=<32-hex-chars> matching the booking's stored hash.
pub async fn calendar_ics(
    State(state): State<AppState>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_response();
    };
    let Some(booking_id) = booking_id.parse::<i64>().ok() else {
        return not_found_response();
    };
    // SEC-01: secret must be present and 32 hex chars; compute hash and look up.
    let Some(secret) = query.get("s").map(|s| s.as_str()) else {
        return not_found_response();
    };
    if secret.len() != 32 || !secret.chars().all(|c| c.is_ascii_hexdigit()) {
        return not_found_response();
    }
    let secret_hash = models::sha256_hex(secret);
    let booking =
        match models::booking_by_id_and_secret(state.store.pool(), booking_id, et.id, &secret_hash)
            .await
        {
            Ok(Some(b)) => b,
            Ok(None) => return not_found_response(),
            Err(e) => {
                tracing::error!(error = %e, "booking lookup failed");
                return server_error_response();
            }
        };
    let ics = build_ics(&booking, &et.title, &state.cfg.host.display_name);
    // Filename from the validated slug + numeric id only (TM-P1-04).
    let disposition = format!(
        "attachment; filename=\"bookie-{}-{}.ics\"",
        event_slug, booking.id
    );
    (
        [
            (CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                HeaderName::from_static("content-disposition"),
                disposition.as_str(),
            ),
        ],
        ics,
    )
        .into_response()
}

/// GET …/book/{booking_id}/cancel?t=<token> — cancel via tokenized link (BOOK-05).
/// ONE BEGIN IMMEDIATE around EVERYTHING (CR-03/CR-01, 04-REVIEW; TM-P4-04
/// parity with service::reschedule): token verify + consume-in-tx, the status
/// flip, the pending-reminder retirement (CR-01) and the cancellation notice
/// seed all commit or roll back TOGETHER (04-07, MAIL-02, TM-P4-11) — a
/// committed cancel ALWAYS has its notice row and retired reminders; a failed
/// cancel NEVER consumes the token (the link stays retryable). PD-39 gates
/// the seed on [email.cancellation].enabled. TM-P3-06: never log the ?t=
/// query string.
pub async fn cancel_booking(
    State(state): State<AppState>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_response();
    };
    let Ok(booking_id) = booking_id.parse::<i64>() else {
        return not_found_response();
    };
    let Some(token) = query.get("t").map(|s| s.as_str()) else {
        return not_found_response();
    };
    let now = (state.clock)();
    // CR-03 (04-REVIEW): acquire + BEGIN IMMEDIATE FIRST, token gate inside
    // the same write lock (TM-P4-04 parity with service::reschedule): a
    // failed flip rolls the consumption back — the visitor's link stays
    // retryable. The rejection/NotFound arms simply drop the tx (rollback;
    // nothing was consumed on those paths anyway).
    let mut conn = match state.store.pool().acquire().await {
        Ok(conn) => conn,
        Err(e) => {
            tracing::error!(error = %e, "cancel_booking: pool acquire failed");
            return server_error_response();
        }
    };
    let mut tx = match conn.begin_with("BEGIN IMMEDIATE").await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::error!(error = %e, "cancel_booking: BEGIN IMMEDIATE failed");
            return server_error_response();
        }
    };
    match tokens::verify_and_consume_in_tx(&mut tx, token, booking_id, "cancel", now).await {
        Ok(Ok(_consumed)) => {
            // Token valid: cancel the booking. TM-P4-11 atomicity (04-07) +
            // CR-03: the status flip, the pending-reminder retirement
            // (CR-01) and the cancellation notice seed commit in THIS ONE
            // BEGIN IMMEDIATE — the same one that consumed the token.
            // PD-39: [email.cancellation] false → no row, no send, no Cc.
            // TM-P4-13: log booking id + kind + counts only.
            let now_str = now.format(DATETIME_FMT).to_string();
            let cancel_seed = state.cfg.email.cancellation.enabled;
            let flip = async {
                models::cancel_booking(&mut *tx, booking_id, &now_str).await?;
                // CR-01 (04-REVIEW): retire the pending reminders — a
                // cancelled booking never receives a reminder email (.ics
                // included); dead rows are visible, never re-selected.
                let retired = outbox::cancel_pending_reminders(&mut *tx, booking_id).await?;
                if cancel_seed {
                    outbox::seed_notice(&mut *tx, booking_id, "cancellation", now).await?;
                    tracing::debug!(
                        booking_id,
                        kind = "cancellation",
                        "cancellation notice seeded in cancel transaction"
                    );
                }
                tracing::debug!(
                    booking_id,
                    retired,
                    "pending reminders retired in cancel transaction (CR-01)"
                );
                // D-29 (05-06): the calendar legs join the SAME flip
                // transaction, gated at seed time by the D-28 write-back
                // config (PD-39). calendar_delete is seeded
                // unconditionally-within-gate (the saga's no-pointer leg
                // makes it an honest no-op); pending calendar rows are
                // retired to 'dead' (CR-01 idiom) so a cancelled booking
                // can never write its event. Disabled write-back ⇒ no
                // calendar leg (D-33).
                if outbox::write_back_enabled(&mut *tx).await? {
                    outbox::seed_notice(&mut *tx, booking_id, "calendar_delete", now).await?;
                    let retired_calendar =
                        outbox::cancel_pending_calendar_rows(&mut *tx, booking_id).await?;
                    tracing::debug!(
                        booking_id,
                        retired_calendar,
                        "pending calendar rows retired + calendar_delete seeded in cancel transaction (CR-01, D-29)"
                    );
                }
                tx.commit().await?;
                Ok::<(), crate::db::DbError>(())
            }
            .await;
            if let Err(e) = flip {
                tracing::error!(error = %e, "cancel_booking failed");
                return server_error_response();
            }
            // Render cancelled-state page.
            HtmlTemplate(CancelledView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                attendee_email: et.title.clone(), // TODO: fetch booking to get email
                back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
            })
            .into_response()
        }
        Ok(Err(TokenRejectionOrNotFound::Rejection(rejection))) => {
            // Friendly rejection page (D-19: distinct states).
            let (cause, issuing_action) = match rejection {
                TokenRejection::Expired => ("expired", "reschedule or cancel"),
                TokenRejection::Used => ("used", "reschedule or cancel"),
                TokenRejection::WrongAction => ("wrong_action", "the other action"),
            };
            HtmlTemplate(TokenRejectedView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                cause: cause.to_string(),
                issuing_action: issuing_action.to_string(),
            })
            .into_response()
        }
        Ok(Err(TokenRejectionOrNotFound::NotFound(_))) => {
            // Unknown/garbage token or cross-booking → 404 (no existence oracle).
            not_found_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "token verification failed");
            server_error_response()
        }
    }
}

// ---------------------------------------------------------------------------
// Reschedule flow (BOOK-04 catch-up, 04-02; D-17/D-19, PD-27/PD-28/PD-29).
// TM-P3-06: the reschedule handlers' tracing fields carry method/path/status
// only — NEVER the ?t= query string or a token value (rule pinned here).
// ---------------------------------------------------------------------------

/// Flatten the stored attendees JSON array into the form's comma-separated
/// contract (BOOK-02). Unparseable or empty → empty string.
fn attendees_csv(attendees_json: &str) -> String {
    serde_json::from_str::<Vec<String>>(attendees_json)
        .map(|v| v.join(", "))
        .unwrap_or_default()
}

/// Parse a reschedule picker URL from the browser `Referer` header into
/// (booking_id, token). The htmx slot click on the picker carries the picker
/// URL (incl. ?t=) in Referer — that is how the revealed /form fragment
/// learns it belongs to a reschedule (04-02 Task 2). Shape:
/// /h/host/event/book/id/reschedule with a t= query pair. Only the shape is
/// trusted here — the token is verified with the read-side peek before any
/// reschedule context is used, so a forged Referer with a dead token falls
/// back to the DEFAULT /book form (no PII without a valid token).
fn parse_reschedule_referer(referer: &str) -> Option<(i64, String)> {
    // Referers may be absolute URLs — take the path from "/h/" on.
    let rest = &referer[referer.find("/h/")?..];
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, q),
        None => (rest, ""),
    };
    let segs: Vec<&str> = path.split('/').collect();
    // ["", "h", host, event, "book", id, "reschedule"]
    if segs.len() != 7 || segs[1] != "h" || segs[4] != "book" || segs[6] != "reschedule" {
        return None;
    }
    let booking_id = segs[5].parse().ok()?;
    let token = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("t="))?
        .to_string();
    if token.is_empty() {
        return None;
    }
    Some((booking_id, token))
}

/// PD-29 distinct rejection pages for the reschedule routes (D-19): Expired /
/// Used / WrongAction each get their own copy; unknown-or-cross-booking → 404
/// (no existence oracle). Shared by GET (peek) and POST (consume) — both go
/// through the SAME classify rules in tokens.rs, so the two sides can never
/// diverge.
fn reschedule_rejected_response(state: &AppState, rejection: TokenRejectionOrNotFound) -> Response {
    match rejection {
        TokenRejectionOrNotFound::Rejection(rejection) => {
            let (cause, issuing_action) = match rejection {
                TokenRejection::Expired => ("expired", "reschedule or cancel"),
                TokenRejection::Used => ("used", "reschedule or cancel"),
                TokenRejection::WrongAction => ("wrong_action", "the other action"),
            };
            HtmlTemplate(TokenRejectedView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                cause: cause.to_string(),
                issuing_action: issuing_action.to_string(),
            })
            .into_response()
        }
        TokenRejectionOrNotFound::NotFound(_) => not_found_response(),
    }
}

/// The reschedule picker view (04-02 Task 2): the event's slot grid for the
/// booking's day through the EXISTING `render_slot` machinery, with the form
/// action pointed at the reschedule POST URL (incl. ?t=) and the booking's
/// details pre-filled. The hidden slot input carries the CURRENT slot, so a
/// no-JS submit is a valid no-op move. Error re-renders (409 race copy / 422
/// generic copy) use the SAME surface — the grid re-renders without the taken
/// slot because busy intervals come from the engine. Returns the view so the
/// callers can apply their own status via `with_status`.
async fn reschedule_picker(
    state: &AppState,
    et: &EventTypeRow,
    booking: &BookingRow,
    action: String,
    error: Option<String>,
    visitor: Tz,
) -> DbResult<SlotPageView> {
    let day = NaiveDate::parse_from_str(
        booking.local_start.get(..10).unwrap_or_default(),
        "%Y-%m-%d",
    )
    .ok();
    let mut view = render_slot(state, et, error, visitor, day).await?;
    view.form_action = action;
    let Ok(local_start) = NaiveDateTime::parse_from_str(&booking.local_start, DATETIME_FMT) else {
        // Defensive: booking rows are written in DATETIME_FMT by book()/the
        // move — an unparseable value means corruption, not user input.
        // Surfaced as a DB error (with_status maps it to the 500 copy); no
        // new DbError variant — src/db/mod.rs is outside this plan's files.
        tracing::error!("reschedule booking local_start not in DATETIME_FMT");
        return Err(crate::db::DbError::Sqlx(sqlx::Error::RowNotFound));
    };
    view.form = Some(FormState {
        slot: booking.local_start.clone(),
        echo: Some(selection_echo(
            et,
            local_start,
            state.cfg.host.timezone,
            visitor,
        )),
        name: booking.attendee_name.clone(),
        email: booking.attendee_email.clone(),
        notes: booking.notes.clone(),
        attendees: attendees_csv(&booking.attendees_json),
        name_err: None,
        email_err: None,
        attendees_err: None,
        form_error: None,
    });
    Ok(view)
}

/// GET /h/host/event/book/id/reschedule?t=… — the reschedule picker
/// (BOOK-04 / TM-P4-05): the token-gated slot grid for ONE booking through
/// the EXISTING slot template. Read-side peek only ([tokens::verify_token] —
/// a picker reload never burns the token; consumption is POST-side). PD-29:
/// distinct rejection pages; cancelled source → the cancelled page with NO
/// form (the cancel-side state wins, 04-02 Task 2). TM-P3-06: never log ?t=.
pub async fn reschedule_page(
    State(state): State<AppState>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let Ok(bid) = booking_id.parse::<i64>() else {
        return not_found_view(&state);
    };
    let Some(token) = query.get("t").map(String::as_str) else {
        return not_found_view(&state);
    };
    let now = (state.clock)();
    // Read-side peek — the SAME classify rules as the POST-side arbiter, so
    // the picker can never show a state the POST would not honour.
    match tokens::verify_token(state.store.pool(), token, bid, "reschedule", now).await {
        Ok(Ok(())) => {}
        Ok(Err(rejection)) => return reschedule_rejected_response(&state, rejection),
        Err(e) => {
            tracing::error!(error = %e, "reschedule token peek failed");
            return server_error_response();
        }
    }
    // The booking row (event-scoped): missing → 404 (no existence oracle).
    let booking = match models::booking_by_id(state.store.pool(), bid, et.id).await {
        Ok(Some(b)) => b,
        Ok(None) => return not_found_view(&state),
        Err(e) => {
            tracing::error!(error = %e, "reschedule booking lookup failed");
            return server_error_response();
        }
    };
    let visitor =
        visitor_zone_or_default(cookie_value(&headers, TZ_COOKIE), state.cfg.host.timezone);
    // Cancelled source → the cancel-side state wins: the cancelled page,
    // NO picker form (04-02 Task 2).
    if booking.status == "cancelled" {
        return HtmlTemplate(CancelledView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            attendee_email: booking.attendee_email.clone(),
            back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
        })
        .into_response();
    }
    let action = format!(
        "/h/{}/{}/book/{}/reschedule?t={}",
        state.cfg.host.slug, event_slug, bid, token
    );
    match reschedule_picker(&state, &et, &booking, action, None, visitor).await {
        Ok(view) => HtmlTemplate(view).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "reschedule picker render failed");
            server_error_response()
        }
    }
}

/// POST /h/host/event/book/id/reschedule?t=… — the move (BOOK-04, D-17):
/// form field `slot` (BookForm — the shared booking-form contract; the
/// 03-03 Task 2 spec names the same field) → service::reschedule — ONE
/// BEGIN IMMEDIATE around token gate → revalidation → in-place UPDATE →
/// fresh pair (TM-P4-04). Success renders ConfirmationView INLINE (200,
/// PD-28 — no redirect) with the rescheduled banner + the fresh links from
/// the move transaction (single emission path, PD-27/D-17). Error taxonomy
/// mirrors book(): SlotTaken → 409 race copy on the picker re-render,
/// InvalidSlot/OutsideWindow → 422 generic copy, token states → PD-29 pages /
/// 404, cancelled source → cancelled page. The move preserves the original
/// attendee/email (D-17) — the form's detail fields are display-only here.
/// TM-P3-06: never log ?t=.
pub async fn reschedule_submit(
    State(state): State<AppState>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    Form(form): Form<BookForm>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state);
    };
    let Ok(bid) = booking_id.parse::<i64>() else {
        return not_found_view(&state);
    };
    let Some(token) = query.get("t").map(String::as_str) else {
        return not_found_view(&state);
    };
    let now = (state.clock)();
    let visitor =
        visitor_zone_or_default(cookie_value(&headers, TZ_COOKIE), state.cfg.host.timezone);
    let action = format!(
        "/h/{}/{}/book/{}/reschedule?t={}",
        state.cfg.host.slug, event_slug, bid, token
    );

    // The booking row — drives the picker re-renders + the cancelled page.
    let booking = match models::booking_by_id(state.store.pool(), bid, et.id).await {
        Ok(Some(b)) => b,
        Ok(None) => return not_found_view(&state),
        Err(e) => {
            tracing::error!(error = %e, "reschedule booking lookup failed");
            return server_error_response();
        }
    };

    // Slot parse — unparseable → 422 generic copy on the picker (spec).
    let Ok(local_start) = NaiveDateTime::parse_from_str(&form.slot, DATETIME_FMT) else {
        return with_status(
            reschedule_picker(
                &state,
                &et,
                &booking,
                action.clone(),
                Some(GENERIC_SUBMIT_COPY.to_string()),
                visitor,
            )
            .await,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    };

    // The move — host zone: the slot value is host wall-clock (submit
    // contract), exactly as service::book receives it.
    match service::reschedule(
        state.store.pool(),
        &et,
        token,
        bid,
        local_start,
        now,
        &state.cfg.host.timezone,
        state.cfg.video.kmeet_host.as_deref(),
        &state.cfg.email,
    )
    .await
    {
        Ok(res) => {
            // PD-28: inline confirmation (200) — the fresh pair minted in the
            // move transaction renders here (no redirect, no second issuance).
            HtmlTemplate(ConfirmationView {
                host_name: state.cfg.host.display_name.clone(),
                event_title: et.title.clone(),
                when: format_when(&res.row, visitor),
                you: format!("{} <{}>", res.row.attendee_name, res.row.attendee_email),
                video: res.row.video_url.clone(),
                notes: {
                    let n = res.row.notes.trim();
                    if n.is_empty() {
                        None
                    } else {
                        Some(res.row.notes.clone())
                    }
                },
                ics_url: format!(
                    "/h/{}/{}/book/{}/calendar.ics",
                    state.cfg.host.slug, event_slug, res.row.id
                ),
                back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
                email: res.row.attendee_email.clone(),
                accent_css: accent_css(&state.cfg.server.accent_color),
                reschedule_url: format!(
                    "/h/{}/{}/book/{}/reschedule?t={}",
                    state.cfg.host.slug, event_slug, res.row.id, res.reschedule_token
                ),
                cancel_url: format!(
                    "/h/{}/{}/book/{}/cancel?t={}",
                    state.cfg.host.slug, event_slug, res.row.id, res.cancel_token
                ),
                banner: Some(RESCHEDULED_BANNER.to_string()),
            })
            .into_response()
        }
        Err(RescheduleError::Token(rejection)) => reschedule_rejected_response(&state, rejection),
        Err(RescheduleError::Cancelled) => HtmlTemplate(CancelledView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            attendee_email: booking.attendee_email.clone(),
            back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
        })
        .into_response(),
        Err(RescheduleError::Booking(BookingError::SlotTaken)) => {
            // Race contract (same UX as book): 409 + the race copy; the grid
            // re-renders without the taken slot (busy comes from the engine).
            with_status(
                reschedule_picker(
                    &state,
                    &et,
                    &booking,
                    action,
                    Some(SLOT_TAKEN_COPY.to_string()),
                    visitor,
                )
                .await,
                StatusCode::CONFLICT,
            )
        }
        Err(RescheduleError::Booking(BookingError::InvalidSlot | BookingError::OutsideWindow)) => {
            with_status(
                reschedule_picker(
                    &state,
                    &et,
                    &booking,
                    action,
                    Some(GENERIC_SUBMIT_COPY.to_string()),
                    visitor,
                )
                .await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
        }
        Err(RescheduleError::Booking(BookingError::Db(e))) => {
            tracing::error!(error = %e, "reschedule move failed");
            server_error_response()
        }
        Err(RescheduleError::Booking(BookingError::UnknownEvent)) => not_found_view(&state),
    }
}

/// Fallback for every unmatched path (and every rejected slug).
pub async fn not_found(State(state): State<AppState>) -> Response {
    not_found_view(&state)
}

/// 404 page carrying the host's accent tokens (D-06).
pub fn not_found_view(state: &AppState) -> Response {
    let mut resp = HtmlTemplate(NotFoundView {
        accent_css: accent_css(&state.cfg.server.accent_color),
    })
    .into_response();
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

/// 404 page without app state (UI-SPEC Page 3 copy; default accent).
pub fn not_found_response() -> Response {
    let mut resp = HtmlTemplate(NotFoundView {
        accent_css: accent_css("#2563eb"),
    })
    .into_response();
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

fn server_error_response() -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, SERVER_ERROR_COPY).into_response()
}

// ---------------------------------------------------------------------------
// Internals
// ---------------------------------------------------------------------------

/// Slug-shape validation + host match + seeded event lookup. Any miss is the
/// 404 page; invalid slugs never reach the DB (TM-P1-04).
async fn resolve_event(
    state: &AppState,
    host_slug: &str,
    event_slug: &str,
) -> Option<EventTypeRow> {
    if !valid_slug(host_slug) || !valid_slug(event_slug) {
        return None;
    }
    if host_slug != state.cfg.host.slug {
        return None;
    }
    models::event_type_by_slug(state.store.pool(), event_slug)
        .await
        .ok()
        .flatten()
}

/// Build the slot page view: a 14-day window starting at TODAY IN THE
/// VISITOR ZONE (D-08), engine-generated slots per host-zone day (the SAME
/// engine the claim tx re-runs — `compute_slots` projects `day_outcome`,
/// PITFALLS 3, one availability function), rendered in the visitor zone.
/// busy = calendar provider + taken bookings. The three BOOK-06 states
/// (PD-20) derive from provider health × DayOutcome — never heuristics.
async fn render_slot(
    state: &AppState,
    et: &EventTypeRow,
    error: Option<String>,
    visitor: Tz,
    selected: Option<NaiveDate>,
) -> DbResult<SlotPageView> {
    let now = (state.clock)();
    let host_zone = state.cfg.host.timezone;
    let pool = state.store.pool();

    // PD-19: event-scoped weekly hours first, global fallback — the SAME
    // lookup shape the booking-submit path uses (PITFALLS 3: display and
    // submit never diverge).
    let mut rule_rows = models::weekly_rules_for_event(pool, et.id).await?;
    if rule_rows.is_empty() {
        rule_rows = models::weekly_rules(pool).await?;
    }
    let rules: Vec<_> = rule_rows.iter().filter_map(|r| r.to_hours()).collect();
    let overrides: Vec<_> = models::date_overrides_all(pool)
        .await?
        .iter()
        .filter_map(|o| o.to_override())
        .collect();

    // D-08: the day strip's calendar-day boundaries are visitor-zone days;
    // the busy-query window edges are HOST-zone day boundaries (PITFALLS 3)
    // because slots are generated per host-zone day.
    let today = now.with_timezone(&visitor).date_naive();
    let last = today + Duration::days(13);
    let win_from = day_boundaries_in_zone(today, &host_zone).0;
    let win_to = day_boundaries_in_zone(last + Duration::days(1), &host_zone).0;

    // Taken slots are busy intervals (cross-event-type: one host, one diary).
    let taken = models::active_bookings_between(
        pool,
        &win_from.format(DATETIME_FMT).to_string(),
        &win_to.format(DATETIME_FMT).to_string(),
    )
    .await?;
    let taken_busy: Vec<Interval> = taken
        .iter()
        .filter_map(|b| {
            let s = NaiveDateTime::parse_from_str(&b.utc_start, DATETIME_FMT).ok()?;
            let e = NaiveDateTime::parse_from_str(&b.utc_end, DATETIME_FMT).ok()?;
            Some(Interval::new(
                chrono::DateTime::from_naive_utc_and_offset(s, chrono::Utc),
                chrono::DateTime::from_naive_utc_and_offset(e, chrono::Utc),
            ))
        })
        .collect();
    // Calendar provider (02-03, PD-8): busy_read carries the health verdict.
    // D-13 strict global fail-closed (TM-P2-09): Err or Unreachable forces
    // the WHOLE page to zero slots — never "assume free", never a stale
    // window. Fresh cache within TTL is the only path that serves intervals
    // while a provider is down (that decision is made inside the provider).
    let (provider_busy, calendar_unreachable) = match state
        .calendar
        .busy_read(win_from, win_to)
        .await
    {
        Ok(br)
            if matches!(
                br.health,
                CalendarHealth::Healthy | CalendarHealth::Partial { .. }
            ) =>
        {
            (br.intervals, false)
        }
        Ok(br) => {
            if let CalendarHealth::Unreachable { detail } = &br.health {
                tracing::warn!(
                    detail = %detail,
                    "calendar unreachable with no fresh cache — rendering zero slots (fail-closed, D-13)"
                );
            }
            (Vec::new(), true)
        }
        Err(e) => {
            // Log the variant only — never URLs or credentials (TM-P2-11).
            tracing::warn!(
                error_variant = e.variant_name(),
                "calendar provider failed — rendering zero slots (fail-closed, D-13)"
            );
            (Vec::new(), true)
        }
    };
    let mut busy = taken_busy;
    busy.extend(provider_busy);

    let spec = SlotSpec {
        duration_min: et.duration_min as u32,
        slot_increment_min: et.slot_increment_min as u32,
        buffer_before_min: et.buffer_before_min as u32,
        buffer_after_min: et.buffer_after_min as u32,
        min_notice_min: et.min_notice_min as u32,
        booking_window_days: et.booking_window_days as u32,
    };
    // PD-20: per-day engine verdicts — the render path never guesses the
    // empty-state kind. Unreachable is a provider-health fact layered ON
    // TOP (D-13): zero slots page-wide, outcomes NOT computed.
    let (per_day, day_states): (Vec<Vec<OpenSlot>>, Vec<DayStateView>) = if calendar_unreachable {
        // TM-P2-09: fail-closed applies PAGE-WIDE — zero slots, all
        // 14 days, the whole page carries the unreachable banner.
        (
            (0..=13).map(|_| Vec::new()).collect(),
            (0..=13)
                .map(|_| DayStateView {
                    outcome_kind: OutcomeKind::Unavailable,
                    reason_copy: None,
                    title_hint: UNREACHABLE_HINT.to_string(),
                })
                .collect(),
        )
    } else {
        (0..=13)
            .map(|i| {
                let day = today + Duration::days(i);
                let outcome = day_outcome(&spec, &rules, &overrides, &busy, day, &host_zone, now);
                let state = day_state_view(&outcome);
                let slots = match outcome {
                    DayOutcome::Slots(v) => v,
                    DayOutcome::FullyBooked { .. } | DayOutcome::RulesExcluded { .. } => Vec::new(),
                };
                (slots, state)
            })
            .unzip()
    };
    let any_slots = per_day.iter().any(|s| !s.is_empty());

    // Selected day: ?day= when inside the window; otherwise the first day
    // that has slots (the default page shows something bookable); otherwise
    // day 0 with the single-day empty copy.
    let sel_idx = selected
        .filter(|d| *d >= today && *d <= last)
        .map(|d| d.signed_duration_since(today).num_days() as usize)
        .or_else(|| per_day.iter().position(|s| !s.is_empty()))
        .unwrap_or(0);

    // Plain anchors until 01-03's htmx enhancement (full-page loads).
    let tz_suffix = if visitor != host_zone {
        format!("&tz={}", visitor.name().replace('/', "%2F"))
    } else {
        String::new()
    };
    let days: Vec<DayView> = per_day
        .iter()
        .enumerate()
        .map(|(i, slots)| {
            let day = today + Duration::days(i as i64);
            DayView {
                label: day.format("%a %-d %b").to_string(),
                href: format!("?day={}{}", day.format("%Y-%m-%d"), tz_suffix),
                disabled: slots.is_empty(),
                selected: i == sel_idx,
                state: day_states[i].clone(),
            }
        })
        .collect();

    let sel_slots = &per_day[sel_idx];
    let empty_day_label = days[sel_idx].label.clone();
    let day_state = day_states[sel_idx].clone();
    let panel = (!sel_slots.is_empty()).then(|| DayPanelView {
        groups: group_by_day_part(sel_slots)
            .into_iter()
            .map(|(part, ss)| SlotGroupView {
                name: part.label().to_string(),
                slots: ss
                    .iter()
                    .map(|s| SlotView {
                        // Submit contract: host wall-clock, unchanged.
                        value: s.local_start.format(DATETIME_FMT).to_string(),
                        // D-08: the DISPLAY label is the visitor-zone time.
                        time: s
                            .utc_start
                            .with_timezone(&visitor)
                            .format("%H:%M")
                            .to_string(),
                    })
                    .collect(),
            })
            .collect(),
    });

    Ok(SlotPageView {
        host_slug: state.cfg.host.slug.clone(),
        event_slug: et.slug.clone(),
        event_title: et.title.clone(),
        event_description: et.description.clone(),
        duration_min: et.duration_min,
        host_name: state.cfg.host.display_name.clone(),
        zone_label: visitor.name().to_string(),
        host_zone: host_zone.name().to_string(),
        tz_options: tz_options(visitor, host_zone),
        days,
        panel,
        empty_day_label,
        any_slots,
        state: if calendar_unreachable {
            PageState::Unreachable
        } else {
            PageState::Ok
        },
        day_state,
        error,
        form: None,
        // 04-02 form_action default: the FULL current /book endpoint path,
        // byte-identical to the value booking_panel.html hardcoded before.
        form_action: format!("/h/{}/{}/book", state.cfg.host.slug, et.slug),
        accent_css: accent_css(&state.cfg.server.accent_color),
    })
}

/// Shared lookup for confirmation + .ics: slug checks, event, booking scoped
/// to that event (a booking id from another event is a 404, not a leak).
/// SEC-01: requires a secret matching the booking's stored hash (NULL = fail closed).
async fn confirmation_view(
    state: &AppState,
    host_slug: &str,
    event_slug: &str,
    booking_id: &str,
    visitor: Tz,
    secret: Option<&str>,
) -> Option<ConfirmationView> {
    let et = resolve_event(state, host_slug, event_slug).await?;
    let booking_id = booking_id.parse::<i64>().ok()?;
    // SEC-01: secret must be present and 32 hex chars; compute hash and look up.
    let secret = secret?;
    if secret.len() != 32 || !secret.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let secret_hash = models::sha256_hex(secret);
    let booking =
        models::booking_by_id_and_secret(state.store.pool(), booking_id, et.id, &secret_hash)
            .await
            .ok()??;
    let when = format_when(&booking, visitor);
    // PD-27: lazy token issuance on every successful confirmation render.
    // Tombstones old unused tokens, inserts fresh reschedule+cancel pair.
    let (reschedule_token, cancel_token) =
        crate::booking::tokens::issue_pair(state.store.pool(), booking.id, &booking.utc_start)
            .await
            .ok()?;
    let reschedule_url = format!(
        "/h/{}/{}/book/{}/reschedule?t={}",
        state.cfg.host.slug, event_slug, booking.id, reschedule_token
    );
    let cancel_url = format!(
        "/h/{}/{}/book/{}/cancel?t={}",
        state.cfg.host.slug, event_slug, booking.id, cancel_token
    );
    Some(ConfirmationView {
        host_name: state.cfg.host.display_name.clone(),
        event_title: et.title.clone(),
        when,
        you: format!("{} <{}>", booking.attendee_name, booking.attendee_email),
        video: booking.video_url.clone(),
        notes: {
            let n = booking.notes.trim();
            if n.is_empty() {
                None
            } else {
                Some(booking.notes.clone())
            }
        },
        ics_url: format!(
            "/h/{}/{}/book/{}/calendar.ics",
            state.cfg.host.slug, event_slug, booking.id
        ),
        back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
        email: booking.attendee_email.clone(),
        accent_css: accent_css(&state.cfg.server.accent_color),
        reschedule_url,
        cancel_url,
        banner: None,
    })
}

/// "Mon 7 Dec 2026, 09:00–09:30 (Europe/Paris)" — rendered in the
/// visitor's zone (D-08); when the visitor zone differs from the host
/// zone, the host wall-clock start is appended as `· 09:00 host time`
/// (UI-SPEC Page 2 dual-zone rule).
fn format_when(booking: &BookingRow, visitor: Tz) -> String {
    let parse = |s: &str| NaiveDateTime::parse_from_str(s, DATETIME_FMT);
    let Ok(host) = booking.zone_id.parse::<Tz>() else {
        return format!("{} ({})", booking.local_start, booking.zone_id);
    };
    match (parse(&booking.local_start), parse(&booking.local_end)) {
        (Ok(s), Ok(e)) => {
            let vs = local_to_utc(s, &host).map(|u| u.with_timezone(&visitor));
            let ve = local_to_utc(e, &host).map(|u| u.with_timezone(&visitor));
            match (vs, ve) {
                (Some(vs), Some(ve)) => {
                    let mut out = format!(
                        "{}, {}–{} ({})",
                        vs.format("%a %-d %b %Y"),
                        vs.format("%H:%M"),
                        ve.format("%H:%M"),
                        visitor.name()
                    );
                    if visitor != host {
                        out.push_str(&format!(" · {} host time", s.format("%H:%M")));
                    }
                    out
                }
                _ => format!("{} ({})", booking.local_start, booking.zone_id),
            }
        }
        _ => format!("{} ({})", booking.local_start, booking.zone_id),
    }
}

fn with_status(view: DbResult<SlotPageView>, status: StatusCode) -> Response {
    match view {
        Ok(view) => {
            let mut resp = HtmlTemplate(view).into_response();
            *resp.status_mut() = status;
            resp
        }
        Err(e) => {
            tracing::error!(error = %e, "slot re-render failed");
            (status, SERVER_ERROR_COPY).into_response()
        }
    }
}
