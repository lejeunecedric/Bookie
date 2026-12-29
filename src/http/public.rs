//! Public handlers: slot page, book POST (PRG), confirmation, .ics, 404.
//! Slug params are validated against ^[a-z0-9-]{1,64}$ BEFORE any DB lookup
//! (TM-P1-04). Logging carries method/path/status only — never bodies or PII.

use askama::Template;
use axum::Extension;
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
    DayOutcome, DayPart, OpenSlot, RuleReason, SlotSpec, day_outcome, group_by_day_part,
};
use crate::availability::tz::{day_boundaries_in_zone, local_to_utc, visitor_zone_or_default};
use crate::booking::error::BookingError;
use crate::booking::service::{self, NewBooking, OutboxSeedPolicy, RescheduleError};
use crate::booking::tokens::{self, TokenRejection, TokenRejectionOrNotFound};
use crate::calendar::{CalendarHealth, Interval};
use crate::config::valid_slug;
use crate::db::Result as DbResult;
use crate::db::models::{self, BookingRow, DATETIME_FMT, EventTypeRow};
use crate::i18n::copy::{fill, format_day_label, format_day_label_year};
use crate::i18n::{Locale, PublicCopy};
use crate::ics::build_ics;
use sqlx::Connection;

use super::AppState;
use super::templates::{HtmlTemplate, accent_css};

// UI-SPEC copy strings (verbatim, Copywriting Contract). These English
// constants remain the canonical reference for context-free fallbacks
// (BookingError::into_response, template-render failure) and are pinned
// byte-identical to the English `PublicCopy` table by unit tests; all
// request-scoped rendering uses the visitor's `PublicCopy` instead.
pub const SLOT_TAKEN_COPY: &str =
    "That slot was just booked by someone else. Pick another time — the list is up to date.";
pub const GENERIC_SUBMIT_COPY: &str = "Something went wrong and your booking wasn't saved. \
    Try again — if it keeps happening, let the host know.";
pub const SERVER_ERROR_COPY: &str = "The server hit an unexpected error. Try again in a moment.";

/// Reschedule success banner (PD-28 inline confirmation, 04-02 Task 2):
/// rendered above the fresh self-service links on the moved booking's
/// inline confirmation. English canonical form — request-scoped renders
/// use `PublicCopy::rescheduled_banner`.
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
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
    /// `fully_booked_body` filled with the selected day's label.
    pub fully_booked_body: String,
    /// Day strip rendered out-of-band by the fragment: the OOB nav
    /// replaces the page's #day-strip with the newly selected day.
    pub days: Vec<DayView>,
    /// True only for standalone fragment renders; the SSR include of
    /// slot.html resolves this field from the parent (SlotPageView,
    /// where it is always false).
    pub is_fragment: bool,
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
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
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

/// Branding banner state for the public slot page (0012): the header
/// ALWAYS renders (REQ-HL-01) — it carries the language menu, which stays
/// visible with neither logo nor site name; the logo/name themselves
/// remain conditional inside it. `position` is the persisted left/right
/// choice (CHECK-constrained in the branding table, auto-escaped at
/// render); the site name is trimmed/length-checked at the admin boundary
/// and HTML-escaped by Askama at render.
#[derive(Debug, Clone)]
pub struct BrandingBanner {
    pub position: String,
    pub has_logo: bool,
    pub site_name: Option<String>,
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
    /// Always false on full-page renders — slot.html includes
    /// slots_panel.html, which resolves this field from the parent;
    /// only the standalone fragment sets it true (OOB day-strip +
    /// booking-panel clear).
    pub is_fragment: bool,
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
    /// 0012 + REQ-HL-01: the booking header always renders — it carries the
    /// language menu (visible even with neither logo nor site name). A
    /// branding lookup failure falls back to the default left position
    /// without logo/name (warn-and-continue).
    pub branding: BrandingBanner,
    /// REQ-HL-03: query pairs the no-JS language links must keep — the
    /// visitor's `?day=` and (mirroring the day chips) `&tz=` when the
    /// visitor zone differs from the host zone; the reschedule picker
    /// replaces this with its `?t=` token. Pre-encoded and &-terminated (""
    /// when there is nothing to preserve) so the template emits
    /// `href="?…&lang=xx"` without conditionals.
    pub lang_prefix: String,
    /// The visitor's locale code, uppercased — the header menu's summary
    /// label (FR/EN/DE/ES).
    pub lang_code: String,
    /// Visitor-locale copy table (resolved by the `locale` middleware;
    /// host-entered content above is never translated).
    pub t: &'static PublicCopy,
    /// `book_time_with` filled with the host display name.
    pub header_line: String,
    /// `meta_line` filled with the duration and host display name.
    pub meta_line: String,
    /// `fully_booked_body` filled with the selected day's label.
    pub fully_booked_body: String,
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
    /// Localized display heading (copy table `part_*`).
    pub name: String,
    /// Locale-independent lowercase key for the heading id /
    /// aria-labelledby (`grp-morning` …) — the DOM id stays byte-stable
    /// across locales.
    pub key: &'static str,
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

/// UI-SPEC §3 reason copy — the closed engine enum mapped to fixed
/// template strings (TM-P2-19), in the visitor's locale. Free text from
/// config or provider never reaches a banner.
fn reason_copy(locale: Locale, reason: RuleReason) -> &'static str {
    let copy = locale.public_copy();
    match reason {
        RuleReason::BlockedDay => copy.reason_day_blocked,
        RuleReason::OutsideHours => copy.reason_outside_hours,
        RuleReason::MinNotice => copy.reason_min_notice,
        RuleReason::BookingWindow => copy.reason_booking_window,
    }
}

/// Localized DayPart group heading from the visitor's copy table
/// (`part_morning` / `part_afternoon` / `part_evening`).
fn day_part_label(copy: &PublicCopy, part: DayPart) -> &'static str {
    match part {
        DayPart::Morning => copy.part_morning,
        DayPart::Afternoon => copy.part_afternoon,
        DayPart::Evening => copy.part_evening,
    }
}

/// Locale-independent group key — the heading id / aria-labelledby suffix
/// (`grp-morning` …) never changes with the visitor's locale.
fn day_part_key(part: DayPart) -> &'static str {
    match part {
        DayPart::Morning => "morning",
        DayPart::Afternoon => "afternoon",
        DayPart::Evening => "evening",
    }
}

/// Project one day's engine verdict (PD-20) into its render state.
fn day_state_view(outcome: &DayOutcome, locale: Locale) -> DayStateView {
    let copy = locale.public_copy();
    match outcome {
        DayOutcome::Slots(_) => DayStateView {
            outcome_kind: OutcomeKind::Slots,
            reason_copy: None,
            title_hint: String::new(),
        },
        DayOutcome::FullyBooked { .. } => DayStateView {
            outcome_kind: OutcomeKind::FullyBooked,
            reason_copy: None,
            title_hint: copy.hint_fully_booked.to_string(),
        },
        DayOutcome::RulesExcluded { reason } => {
            let reason = reason_copy(locale, *reason);
            DayStateView {
                outcome_kind: OutcomeKind::RulesExcluded,
                reason_copy: Some(reason),
                title_hint: reason.to_string(),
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
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
    /// `confirm_email_note` filled with the attendee email.
    pub confirm_email_note: String,
    /// `back_to_host_page` filled with the host display name.
    pub back_to_host_page: String,
}

#[derive(Template)]
#[template(path = "error_404.html")]
pub struct NotFoundView {
    pub accent_css: String,
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
}

#[derive(Template)]
#[template(path = "token_rejected.html")]
pub struct TokenRejectedView {
    pub accent_css: String,
    /// URL of the real booking page (`/h/{host}/{event}`).
    pub back_url: String,
    pub cause: String,
    /// Localized issuing-action label (`action_reschedule_or_cancel` /
    /// `action_other` from the copy table).
    pub issuing_action: String,
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
}

#[derive(Template)]
#[template(path = "cancelled.html")]
pub struct CancelledView {
    pub accent_css: String,
    /// Attendee identifier echoed by cancelled.html.
    pub attendee_email: String,
    pub back_url: String,
    /// Visitor-locale copy table (resolved by the `locale` middleware).
    pub t: &'static PublicCopy,
    /// `cancelled_body` filled with the booking's attendee identifier.
    pub cancelled_body: String,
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
/// The visitor locale arrives via the outermost `locale` middleware
/// (request extensions) — `?lang=`/cookie resolution happens there only.
pub async fn slot_page(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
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
    match render_slot(&state, &et, None, visitor, selected, locale).await {
        Ok(view) => {
            let mut resp = HtmlTemplate(view).into_response();
            if tz_query.is_some() {
                push_tz_cookie(&mut resp, visitor);
            }
            resp
        }
        Err(e) => {
            tracing::error!(error = %e, "slot page query failed");
            server_error_response(locale)
        }
    }
}

/// GET …/slots — slots panel fragment for htmx day/tz switches
/// (`hx-get hx-target="#slots-panel"`). HX-Request is optional, not
/// required: the same fragment serves any fragment caller. Lives inside
/// the same public Router group so 01-04's limiter covers it (TM-P1-02).
/// The browser carries the `bookie_lang` cookie on htmx requests, so the
/// fragment renders in the same locale as the page that triggered it.
pub async fn slots_fragment(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let tz_query = params.get("tz").map(String::as_str);
    let visitor = visitor_zone_or_default(
        tz_query.or_else(|| cookie_value(&headers, TZ_COOKIE)),
        state.cfg.host.timezone,
    );
    let selected = params
        .get("day")
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    match render_slot(&state, &et, None, visitor, selected, locale).await {
        Ok(view) => {
            let frag = SlotsPanelView {
                host_slug: view.host_slug,
                event_slug: view.event_slug,
                panel: view.panel,
                empty_day_label: view.empty_day_label,
                any_slots: view.any_slots,
                state: view.state,
                day_state: view.day_state.clone(),
                t: view.t,
                fully_booked_body: view.fully_booked_body,
                days: view.days,
                is_fragment: true,
            };
            let mut resp = HtmlTemplate(frag).into_response();
            if tz_query.is_some() {
                push_tz_cookie(&mut resp, visitor);
            }
            resp
        }
        Err(e) => {
            tracing::error!(error = %e, "slots fragment query failed");
            server_error_response(locale)
        }
    }
}

/// GET …/form?slot=YYYY-MM-DDTHH:MM:SS — booking form fragment revealed
/// on slot select (UI-SPEC "Slot selection → form reveal"). The slot is
/// host wall-clock (submit contract); the echo renders in visitor zone.
pub async fn form_fragment(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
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
        return not_found_view(&state, locale);
    };
    let Ok(local_start) = NaiveDateTime::parse_from_str(raw, DATETIME_FMT) else {
        return not_found_view(&state, locale);
    };
    let echo = selection_echo(&et, local_start, state.cfg.host.timezone, visitor, locale);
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
        t: locale.public_copy(),
    };
    HtmlTemplate(view).into_response()
}

/// "Mon 7 Dec, 09:00–09:30 (Europe/Paris)" — Copy-table selection echo,
/// in the visitor's locale. The submitted slot value is HOST wall-clock
/// (submit contract); the echo displays it in the visitor zone (D-08) and
/// labels that zone.
fn selection_echo(
    et: &EventTypeRow,
    local_start: NaiveDateTime,
    host: Tz,
    visitor: Tz,
    locale: Locale,
) -> String {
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
        format_day_label(locale, s.date_naive()),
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

/// Per-field Copy-table error messages, in the visitor's locale. The
/// validator's own (English) messages stay internal — the surfaced copy
/// comes from the locale's `PublicCopy` table keyed by field name.
fn field_errors(form: &BookForm, copy: &'static PublicCopy) -> (Option<String>, Option<String>) {
    let Err(errs) = form.validate() else {
        return (None, None);
    };
    let failed = |field: &str| errs.errors().contains_key(field);
    (
        failed("name").then(|| copy.err_name_required.to_string()),
        failed("email").then(|| copy.err_email_invalid.to_string()),
    )
}

/// Render the booking panel partial with the submitted values echoed back.
#[allow(clippy::too_many_arguments)]
fn panel_html(
    state: &AppState,
    event_slug: &str,
    form: &BookForm,
    errors: (Option<String>, Option<String>, Option<String>),
    form_error: Option<String>,
    echo: Option<String>,
    form_action: String,
    copy: &'static PublicCopy,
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
        t: copy,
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
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug)): Path<(String, String)>,
    headers: HeaderMap,
    Form(form): Form<BookForm>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let copy = locale.public_copy();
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
        .map(|ls| selection_echo(&et, ls, state.cfg.host.timezone, visitor, locale));

    // Server-side validation (no JS validation in Phase 1).
    let (name_err, email_err) = field_errors(&form, copy);
    let attendees_err = match parse_attendees(&form.attendees) {
        Ok(_) => None,
        Err(()) => Some(copy.err_email_invalid.to_string()),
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
                copy,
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
            .unwrap_or_else(|| copy.err_generic_submit.to_string());
        return with_status(
            render_slot(&state, &et, Some(msg), visitor, None, locale).await,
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
                Some(copy.err_generic_submit.to_string()),
                None,
                book_action.clone(),
                copy,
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
                Some(copy.err_generic_submit.to_string()),
                visitor,
                None,
                locale,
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
                    Some(copy.err_slot_taken.to_string()),
                    echo,
                    book_action.clone(),
                    copy,
                );
                let oob = match render_slot(
                    &state,
                    &et,
                    None,
                    visitor,
                    Some(local_start.date()),
                    locale,
                )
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
                            t: view.t,
                            fully_booked_body: view.fully_booked_body,
                            days: view.days,
                            is_fragment: true,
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
                    Some(copy.err_slot_taken.to_string()),
                    visitor,
                    None,
                    locale,
                )
                .await,
                StatusCode::CONFLICT,
            )
        }
        Err(BookingError::UnknownEvent) => not_found_view(&state, locale),
        Err(BookingError::InvalidSlot | BookingError::OutsideWindow) => {
            if is_hx {
                let html = panel_html(
                    &state,
                    &event_slug,
                    &form,
                    (None, None, None),
                    Some(copy.err_generic_submit.to_string()),
                    echo,
                    book_action.clone(),
                    copy,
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
                    Some(copy.err_generic_submit.to_string()),
                    visitor,
                    None,
                    locale,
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
                    Some(copy.err_generic_submit.to_string()),
                    echo,
                    book_action.clone(),
                    copy,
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
                    Some(copy.err_generic_submit.to_string()),
                    visitor,
                    None,
                    locale,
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
    Extension(locale): Extension<Locale>,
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
        locale,
    )
    .await
    else {
        return not_found_view(&state, locale);
    };
    HtmlTemplate(view).into_response()
}

/// GET …/book/{booking_id}/calendar.ics — TZID-qualified VEVENT (never Z).
/// SEC-01: requires ?s=<32-hex-chars> matching the booking's stored hash.
pub async fn calendar_ics(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let Some(booking_id) = booking_id.parse::<i64>().ok() else {
        return not_found_view(&state, locale);
    };
    // SEC-01: secret must be present and 32 hex chars; compute hash and look up.
    let Some(secret) = query.get("s").map(|s| s.as_str()) else {
        return not_found_view(&state, locale);
    };
    if secret.len() != 32 || !secret.chars().all(|c| c.is_ascii_hexdigit()) {
        return not_found_view(&state, locale);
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
                return server_error_response(locale);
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
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let Ok(booking_id) = booking_id.parse::<i64>() else {
        return not_found_view(&state, locale);
    };
    let Some(token) = query.get("t").map(|s| s.as_str()) else {
        return not_found_view(&state, locale);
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
            return server_error_response(locale);
        }
    };
    let mut tx = match conn.begin_with("BEGIN IMMEDIATE").await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::error!(error = %e, "cancel_booking: BEGIN IMMEDIATE failed");
            return server_error_response(locale);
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
            let flip = async {
                service::cancel_in_tx(
                    &mut tx,
                    booking_id,
                    now,
                    state.cfg.email.cancellation.enabled,
                )
                .await?;
                tx.commit().await?;
                Ok::<(), crate::db::DbError>(())
            }
            .await;
            if let Err(e) = flip {
                tracing::error!(error = %e, "cancel_booking failed");
                return server_error_response(locale);
            }
            // Render cancelled-state page.
            HtmlTemplate(CancelledView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                attendee_email: et.title.clone(), // TODO: fetch booking to get email
                back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
                t: locale.public_copy(),
                cancelled_body: fill(locale.public_copy().cancelled_body, &[("email", &et.title)]),
            })
            .into_response()
        }
        Ok(Err(TokenRejectionOrNotFound::Rejection(rejection))) => {
            // Friendly rejection page (D-19: distinct states), in the
            // visitor's locale — the issuing-action label comes from the
            // copy table (action_reschedule_or_cancel / action_other).
            let copy = locale.public_copy();
            let (cause, issuing_action) = match rejection {
                TokenRejection::Expired => ("expired", copy.action_reschedule_or_cancel),
                TokenRejection::Used => ("used", copy.action_reschedule_or_cancel),
                TokenRejection::WrongAction => ("wrong_action", copy.action_other),
            };
            HtmlTemplate(TokenRejectedView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
                cause: cause.to_string(),
                issuing_action: issuing_action.to_string(),
                t: copy,
            })
            .into_response()
        }
        Ok(Err(TokenRejectionOrNotFound::NotFound(_))) => {
            // Unknown/garbage token or cross-booking → 404 (no existence oracle).
            not_found_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "token verification failed");
            server_error_response(locale)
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
fn reschedule_rejected_response(
    state: &AppState,
    rejection: TokenRejectionOrNotFound,
    locale: Locale,
    event_slug: &str,
) -> Response {
    match rejection {
        TokenRejectionOrNotFound::Rejection(rejection) => {
            // Same localized labels as the cancel-side rejection page.
            let copy = locale.public_copy();
            let (cause, issuing_action) = match rejection {
                TokenRejection::Expired => ("expired", copy.action_reschedule_or_cancel),
                TokenRejection::Used => ("used", copy.action_reschedule_or_cancel),
                TokenRejection::WrongAction => ("wrong_action", copy.action_other),
            };
            HtmlTemplate(TokenRejectedView {
                accent_css: accent_css(&state.cfg.server.accent_color),
                back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
                cause: cause.to_string(),
                issuing_action: issuing_action.to_string(),
                t: copy,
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
    locale: Locale,
) -> DbResult<SlotPageView> {
    let day = NaiveDate::parse_from_str(
        booking.local_start.get(..10).unwrap_or_default(),
        "%Y-%m-%d",
    )
    .ok();
    let mut view = render_slot(state, et, error, visitor, day, locale).await?;
    view.form_action = action;
    // REQ-HL-03: the picker URL is token-gated (…/reschedule?t=…) — the
    // no-JS language links must carry ?t= or the switch 404s. The picker
    // URL carries no ?day=/?tz= (the booking's day and the cookie zone
    // decide), so the preserved query is the token alone, extracted from
    // the form action both callers build as "…/reschedule?t={token}"
    // (32 lowercase hex — URL-safe).
    if let Some((_, token)) = view.form_action.rsplit_once("?t=") {
        view.lang_prefix = format!("t={token}&");
    }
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
            locale,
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
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let Ok(bid) = booking_id.parse::<i64>() else {
        return not_found_view(&state, locale);
    };
    let Some(token) = query.get("t").map(String::as_str) else {
        return not_found_view(&state, locale);
    };
    let now = (state.clock)();
    // Read-side peek — the SAME classify rules as the POST-side arbiter, so
    // the picker can never show a state the POST would not honour.
    match tokens::verify_token(state.store.pool(), token, bid, "reschedule", now).await {
        Ok(Ok(())) => {}
        Ok(Err(rejection)) => {
            return reschedule_rejected_response(&state, rejection, locale, &event_slug);
        }
        Err(e) => {
            tracing::error!(error = %e, "reschedule token peek failed");
            return server_error_response(locale);
        }
    }
    // The booking row (event-scoped): missing → 404 (no existence oracle).
    let booking = match models::booking_by_id(state.store.pool(), bid, et.id).await {
        Ok(Some(b)) => b,
        Ok(None) => return not_found_view(&state, locale),
        Err(e) => {
            tracing::error!(error = %e, "reschedule booking lookup failed");
            return server_error_response(locale);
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
            t: locale.public_copy(),
            cancelled_body: fill(
                locale.public_copy().cancelled_body,
                &[("email", &booking.attendee_email)],
            ),
        })
        .into_response();
    }
    let action = format!(
        "/h/{}/{}/book/{}/reschedule?t={}",
        state.cfg.host.slug, event_slug, bid, token
    );
    match reschedule_picker(&state, &et, &booking, action, None, visitor, locale).await {
        Ok(view) => HtmlTemplate(view).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "reschedule picker render failed");
            server_error_response(locale)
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
    Extension(locale): Extension<Locale>,
    Path((host_slug, event_slug, booking_id)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    Form(form): Form<BookForm>,
) -> Response {
    let Some(et) = resolve_event(&state, &host_slug, &event_slug).await else {
        return not_found_view(&state, locale);
    };
    let Ok(bid) = booking_id.parse::<i64>() else {
        return not_found_view(&state, locale);
    };
    let Some(token) = query.get("t").map(String::as_str) else {
        return not_found_view(&state, locale);
    };
    let now = (state.clock)();
    let visitor =
        visitor_zone_or_default(cookie_value(&headers, TZ_COOKIE), state.cfg.host.timezone);
    let action = format!(
        "/h/{}/{}/book/{}/reschedule?t={}",
        state.cfg.host.slug, event_slug, bid, token
    );
    let copy = locale.public_copy();

    // The booking row — drives the picker re-renders + the cancelled page.
    let booking = match models::booking_by_id(state.store.pool(), bid, et.id).await {
        Ok(Some(b)) => b,
        Ok(None) => return not_found_view(&state, locale),
        Err(e) => {
            tracing::error!(error = %e, "reschedule booking lookup failed");
            return server_error_response(locale);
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
                Some(copy.err_generic_submit.to_string()),
                visitor,
                locale,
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
                when: format_when(&res.row, visitor, locale),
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
                    "/h/{}/{}/book/{}/calendar.ics?s={}",
                    state.cfg.host.slug, event_slug, res.row.id, res.confirm_secret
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
                banner: Some(copy.rescheduled_banner.to_string()),
                t: copy,
                confirm_email_note: fill(
                    copy.confirm_email_note,
                    &[("email", &res.row.attendee_email)],
                ),
                back_to_host_page: fill(
                    copy.back_to_host_page,
                    &[("host", &state.cfg.host.display_name)],
                ),
            })
            .into_response()
        }
        Err(RescheduleError::Token(rejection)) => {
            reschedule_rejected_response(&state, rejection, locale, &event_slug)
        }
        Err(RescheduleError::Cancelled) => HtmlTemplate(CancelledView {
            accent_css: accent_css(&state.cfg.server.accent_color),
            attendee_email: booking.attendee_email.clone(),
            back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
            t: copy,
            cancelled_body: fill(copy.cancelled_body, &[("email", &booking.attendee_email)]),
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
                    Some(copy.err_slot_taken.to_string()),
                    visitor,
                    locale,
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
                    Some(copy.err_generic_submit.to_string()),
                    visitor,
                    locale,
                )
                .await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
        }
        Err(RescheduleError::Booking(BookingError::Db(e))) => {
            tracing::error!(error = %e, "reschedule move failed");
            server_error_response(locale)
        }
        Err(RescheduleError::Booking(BookingError::UnknownEvent)) => not_found_view(&state, locale),
    }
}

/// Fallback for every unmatched path (and every rejected slug).
pub async fn not_found(
    State(state): State<AppState>,
    Extension(locale): Extension<Locale>,
) -> Response {
    not_found_view(&state, locale)
}

/// 404 page carrying the host's accent tokens (D-06), in the visitor's
/// locale (resolved by the outermost `locale` middleware).
pub fn not_found_view(state: &AppState, locale: Locale) -> Response {
    let mut resp = HtmlTemplate(NotFoundView {
        accent_css: accent_css(&state.cfg.server.accent_color),
        t: locale.public_copy(),
    })
    .into_response();
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

/// 404 page without app state or request context (domain-error fallback,
/// `BookingError::into_response`): default-locale copy, default accent.
pub fn not_found_response() -> Response {
    let mut resp = HtmlTemplate(NotFoundView {
        accent_css: accent_css("#2563eb"),
        t: Locale::default().public_copy(),
    })
    .into_response();
    *resp.status_mut() = StatusCode::NOT_FOUND;
    resp
}

fn server_error_response(locale: Locale) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        locale.public_copy().err_server,
    )
        .into_response()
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
    locale: Locale,
) -> DbResult<SlotPageView> {
    let copy = locale.public_copy();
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
    let overrides = models::date_overrides_for_event(pool, et.id).await?;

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
                    title_hint: copy.hint_unreachable.to_string(),
                })
                .collect(),
        )
    } else {
        (0..=13)
            .map(|i| {
                let day = today + Duration::days(i);
                let outcome = day_outcome(&spec, &rules, &overrides, &busy, day, &host_zone, now);
                let state = day_state_view(&outcome, locale);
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
    // REQ-HL-03: the no-JS language links keep the visitor's day and zone —
    // the same pairs the day chips embed (?day= plus &tz= when the visitor
    // zone differs from the host zone, %-encoded exactly like tz_suffix).
    // &-terminated so the template emits href="?…&lang=xx" with no
    // conditional; the reschedule picker replaces this with its ?t= token.
    let mut lang_pairs: Vec<String> = Vec::new();
    if let Some(d) = selected {
        lang_pairs.push(format!("day={}", d.format("%Y-%m-%d")));
    }
    if visitor != host_zone {
        lang_pairs.push(format!("tz={}", visitor.name().replace('/', "%2F")));
    }
    let lang_prefix = if lang_pairs.is_empty() {
        String::new()
    } else {
        format!("{}&", lang_pairs.join("&"))
    };
    let days: Vec<DayView> = per_day
        .iter()
        .enumerate()
        .map(|(i, slots)| {
            let day = today + Duration::days(i as i64);
            DayView {
                label: format_day_label(locale, day),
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
                name: day_part_label(copy, part).to_string(),
                key: day_part_key(part),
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

    // 0012 + REQ-HL-01: the booking header ALWAYS renders — it carries the
    // language menu, which stays visible with neither logo nor site name
    // (the logo/name themselves remain conditional inside it). A branding
    // lookup failure must never break the booking page (warn-and-continue,
    // like the boot seeders): fall back to the default left position.
    let branding = match models::branding(pool).await {
        Ok(row) => BrandingBanner {
            position: row.logo_position,
            has_logo: row.logo_blob.is_some(),
            site_name: row.site_name,
        },
        Err(e) => {
            tracing::warn!(
                error = %e,
                "branding lookup failed — rendering the header without logo/name"
            );
            BrandingBanner {
                position: "left".to_string(),
                has_logo: false,
                site_name: None,
            }
        }
    };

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
        is_fragment: false,
        panel,
        empty_day_label: empty_day_label.clone(),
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
        branding,
        lang_prefix,
        lang_code: locale.code().to_uppercase(),
        t: copy,
        header_line: fill(
            copy.book_time_with,
            &[("host", &state.cfg.host.display_name)],
        ),
        meta_line: fill(
            copy.meta_line,
            &[
                ("duration", &et.duration_min.to_string()),
                ("host", &state.cfg.host.display_name),
            ],
        ),
        fully_booked_body: fill(copy.fully_booked_body, &[("day", &empty_day_label)]),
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
    locale: Locale,
) -> Option<ConfirmationView> {
    let copy = locale.public_copy();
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
    let when = format_when(&booking, visitor, locale);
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
            "/h/{}/{}/book/{}/calendar.ics?s={}",
            state.cfg.host.slug, event_slug, booking.id, secret
        ),
        back_url: format!("/h/{}/{}", state.cfg.host.slug, event_slug),
        email: booking.attendee_email.clone(),
        accent_css: accent_css(&state.cfg.server.accent_color),
        reschedule_url,
        cancel_url,
        banner: None,
        t: copy,
        confirm_email_note: fill(
            copy.confirm_email_note,
            &[("email", &booking.attendee_email)],
        ),
        back_to_host_page: fill(
            copy.back_to_host_page,
            &[("host", &state.cfg.host.display_name)],
        ),
    })
}

/// "Mon 7 Dec 2026, 09:00–09:30 (Europe/Paris)" — rendered in the
/// visitor's zone (D-08) with the locale's weekday/month names
/// (`format_day_label_year` replaces chrono's English-only
/// `%a %-d %b %Y`; the English output is byte-identical). When the
/// visitor zone differs from the host zone, the host wall-clock start is
/// appended as `· 09:00 host time` (UI-SPEC Page 2 dual-zone rule), the
/// suffix coming from the copy table's `host_time_suffix`.
fn format_when(booking: &BookingRow, visitor: Tz, locale: Locale) -> String {
    let copy = locale.public_copy();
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
                        format_day_label_year(locale, vs.date_naive()),
                        vs.format("%H:%M"),
                        ve.format("%H:%M"),
                        visitor.name()
                    );
                    if visitor != host {
                        out.push_str(&format!(
                            " · {} {}",
                            s.format("%H:%M"),
                            copy.host_time_suffix
                        ));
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
