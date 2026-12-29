//! HTTP integration tests for the i18n lot on the PUBLIC booking flow
//! (run on a separate dev machine — not executed in this environment).
//!
//! For each locale fr/en/de/es, driven by the `bookie_lang` cookie:
//! - GET /h/{host}/{event} — `<html lang>` rewrite, translated chrome
//!   (header line, meta line, tz line, aria labels) with expected values
//!   DERIVED from the src/i18n/copy.rs tables (never hardcoded here), day
//!   chips localized via `format_day_label` and DayPart group headings via
//!   the copy table's `part_*` fields, and preservation of host-entered
//!   content (event title/description, host display name) which must pass
//!   through untranslated by design;
//! - GET …/slots — translated fragment copy (rules-excluded day: heading +
//!   reason; unreachable calendar: banner + try-again link);
//! - GET …/form?slot=… — translated form labels + the selection echo, which
//!   carries the localized weekday/month names (format_day_label), plus the
//!   submit button label and the submitting-state label — both carried in
//!   auto-escaped `data-*` attributes that the hx-on handlers read via
//!   `dataset` and assign via `textContent` (never a raw JS string literal);
//! - the tz prefix rides in an auto-escaped `data-tz-prefix` attribute that
//!   slot.html's inline `bookieApplyTz` reads via `dataset` — the old raw
//!   JS literal "Showing times in " is gone;
//! - an invalid cookie falls back to English and is never persisted;
//! - `?lang=fr` poses the bounded `bookie_lang` cookie;
//! - GET confirmation / cancelled / token-rejected (expired, used,
//!   wrong-action) / 404 — the four remaining public pages, rendered in
//!   each locale with FICTITIOUS attendee data and real tokens minted by
//!   the booking flow (links extracted by href pattern, never by the
//!   localized link text), asserting translated system copy plus
//!   preservation of host-entered and attendee-entered data;
//! - the base.html footer (copy.footer) on the booking page, and the 429
//!   rate-limited page (copy.slow_down_title / slow_down_heading + the
//!   pre-filled slow_down_body built in src/http/middleware.rs) with its
//!   Retry-After header and matching meta refresh — driven through a real
//!   low-limit router per locale (the limiter is TIGHTENED per test,
//!   never loosened).
//!
//! Two expectation styles coexist deliberately: catalog-derived values
//! (fill_markers on the copy.rs strings) for the chrome, and HARDCODED
//! LITERALS (the `lit` table below) for the wired-up render paths — day
//! chips, group headings, button labels, tz prefix — so a catalog edit
//! that drifted from the intended copy fails here, not just in copy.rs's
//! own unit tests.
//!
//! Known limit (deliberately NOT asserted here): htmx fragments carry no
//! `<html lang>` marker (the locale middleware only rewrites full HTML
//! pages).
//!
//! Expected copy is built by direct `{placeholder}` replacement on the
//! copy.rs strings, NOT via `i18n::copy::fill`: this file keeps an
//! independent expectation. `fill`'s key convention (bare keys, wrapped
//! in single braces by the implementation) is pinned by copy.rs's own
//! unit tests and every src call site.

mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use bookie::config::{RuntimeConfig, resolve};
use bookie::i18n::Locale;
use bookie::i18n::copy::{format_day_label, format_day_label_year};
use chrono::NaiveDate;
use common::*;

/// Public booking page on the shared test config (host "host", event "30min").
const PAGE: &str = "/h/host/30min";
/// Host-entered content from tests/common — must NEVER be translated.
const HOST_NAME: &str = "Test Host";
const EVENT_TITLE: &str = "30 Minute Meeting";
const EVENT_DESC: &str = "A quick call.";
/// Monday 2026-12-07 — fixed_now() in tests/common, the auto-selected day.
const MONDAY: &str = "2026-12-07";
/// Saturday 2026-12-12 — no weekly hours, the rules-excluded (OutsideHours) day.
const SATURDAY: &str = "2026-12-12";

fn lang_cookie(code: &str) -> String {
    format!("bookie_lang={code}")
}

/// Fill `{placeholder}` markers of a copy.rs string by direct replacement —
/// an expectation independent of `i18n::copy::fill`'s key convention.
fn fill_markers(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (marker, value) in values {
        out = out.replace(&format!("{{{marker}}}"), value);
    }
    out
}

/// Askama auto-escapes `& < > " '` inside `{{ }}` (`'` → `&#39;`, `"` →
/// `&quot;`, per the src/i18n/copy.rs doc): accept the raw OR the escaped
/// form so a future copy edit introducing an escapable char keeps the
/// assertion meaningful instead of silently missing.
fn assert_copy(body: &str, expected: &str, what: &str, locale: Locale) {
    let escaped = expected
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    assert!(
        body.contains(expected) || body.contains(&escaped),
        "[{}] {what} missing: expected {expected:?}",
        locale.code()
    );
}

/// Healthy router (NoopProvider: reachable, nothing busy) on the seeded
/// memory store — the same fixture every public-flow test uses.
async fn healthy_app() -> axum::Router {
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    router_for(store, cfg)
}

// ── GET /h/{host}/{event} with the bookie_lang cookie ──────────────────────

#[tokio::test]
async fn slot_page_honors_bookie_lang_cookie() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let (status, body) = get_with_cookie(&app, PAGE, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] page status", locale.code());

        // `<html lang>` rewritten by the outermost locale middleware.
        assert!(
            body.contains(&format!("<html lang=\"{}\"", locale.code())),
            "[{}] <html lang> not rewritten",
            locale.code()
        );

        // Translated chrome — expected values derived from src/i18n/copy.rs.
        let header = fill_markers(copy.book_time_with, &[("host", HOST_NAME)]);
        let meta = fill_markers(copy.meta_line, &[("duration", "30"), ("host", HOST_NAME)]);
        assert_copy(&body, &header, "header line", locale);
        assert_copy(&body, &meta, "meta line", locale);
        assert_copy(&body, copy.tz_prefix, "tz prefix", locale);
        assert_copy(
            &body,
            &format!(">{}</a>", copy.tz_change),
            "tz change link",
            locale,
        );
        assert_copy(
            &body,
            &format!("aria-label=\"{}\"", copy.tz_aria),
            "tz aria label",
            locale,
        );
        assert_copy(
            &body,
            &format!("aria-label=\"{}\"", copy.day_strip_aria),
            "day strip aria label",
            locale,
        );

        // Header and meta checks above verify that app-copy placeholders are filled.
        // The script documentation may legitimately contain a literal {host}.

        // Host-entered content passes through untranslated, by design.
        assert!(
            body.contains(EVENT_TITLE),
            "[{}] event title must be preserved",
            locale.code()
        );
        assert!(
            body.contains(EVENT_DESC),
            "[{}] event description must be preserved",
            locale.code()
        );
        assert!(
            body.contains(HOST_NAME),
            "[{}] host display name must be preserved",
            locale.code()
        );

        // No other locale's header line leaks into the chrome.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            let foreign = fill_markers(other.public_copy().book_time_with, &[("host", HOST_NAME)]);
            assert!(
                !body.contains(&foreign),
                "[{}] foreign header leaked from {:?}",
                locale.code(),
                other.code()
            );
        }
    }
}

// ── Invalid cookie → English fallback, never persisted ────────────────────

#[tokio::test]
async fn invalid_cookie_falls_back_to_english_without_persisting() {
    let app = healthy_app().await;
    let en_header = fill_markers(
        Locale::En.public_copy().book_time_with,
        &[("host", HOST_NAME)],
    );
    for bad in [
        "bookie_lang=FR",
        "bookie_lang=fr-FR",
        "bookie_lang=xx",
        "bookie_lang=",
    ] {
        let (status, headers, body) = get_with_headers(&app, PAGE, &[("cookie", bad)]).await;
        assert_eq!(status, StatusCode::OK, "{bad}: status");
        assert!(
            body.contains("<html lang=\"en\""),
            "{bad}: English fallback expected"
        );
        assert!(body.contains(&en_header), "{bad}: English header expected");
        let persisted = headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.starts_with("bookie_lang="));
        assert!(
            !persisted,
            "{bad}: an invalid locale must never be persisted as a cookie"
        );
    }
}

// ── ?lang=<code> poses the bounded cookie ─────────────────────────────────

#[tokio::test]
async fn lang_query_poses_bounded_cookie() {
    let app = healthy_app().await;

    // ?lang=fr without any cookie: choice persisted + page rendered in French.
    let (status, headers, body) = get_with_headers(&app, &format!("{PAGE}?lang=fr"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    let posed = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("bookie_lang=fr;"))
        .expect("?lang=fr must pose the bookie_lang cookie")
        .to_string();
    assert!(
        posed.contains("Max-Age=31536000"),
        "bounded one-year cookie: {posed}"
    );
    assert!(posed.contains("Path=/"), "shared path cookie: {posed}");
    assert!(
        posed.contains("SameSite=Lax"),
        "SameSite=Lax cookie: {posed}"
    );
    assert!(
        body.contains("<html lang=\"fr\""),
        "?lang=fr renders in French"
    );
    let fr_header = fill_markers(
        Locale::Fr.public_copy().book_time_with,
        &[("host", HOST_NAME)],
    );
    assert!(
        body.contains(&fr_header),
        "?lang=fr renders the French header"
    );

    // ?lang=xx: a forbidden code is ignored, never persisted, English fallback.
    let (status, headers, body) = get_with_headers(&app, &format!("{PAGE}?lang=xx"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("<html lang=\"en\""),
        "?lang=xx falls back to English"
    );
    let persisted = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.starts_with("bookie_lang="));
    assert!(!persisted, "?lang=xx must not pose a bookie_lang cookie");
}

// ── GET …/slots fragment with the same cookie ─────────────────────────────

#[tokio::test]
async fn slots_fragment_renders_translated_copy() {
    // (a) Rules-excluded day (Saturday, no weekly hours): localized
    // "no availability" heading + reason copy.
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let uri = format!("{PAGE}/slots?day={SATURDAY}");
        let (status, body) = get_with_cookie(&app, &uri, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] fragment status",
            locale.code()
        );
        assert_copy(
            &body,
            copy.no_availability_heading,
            "no-availability heading",
            locale,
        );
        assert_copy(
            &body,
            copy.reason_outside_hours,
            "outside-hours reason",
            locale,
        );
        if locale != Locale::En {
            assert!(
                !body.contains(Locale::En.public_copy().no_availability_heading),
                "[{}] English heading leaked into the fragment",
                locale.code()
            );
        }
    }

    // (b) Unreachable calendar (fail-closed state): localized banner +
    // try-again link.
    for locale in Locale::ALL {
        let cfg = test_runtime_config();
        let store = memory_store_seeded(&cfg).await;
        let app = router_with_calendar(
            Arc::new(store),
            Arc::new(cfg),
            Arc::new(FakeProvider::unreachable()),
        );
        let copy = locale.public_copy();
        let (status, body) =
            get_with_cookie(&app, &format!("{PAGE}/slots"), &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] fragment status",
            locale.code()
        );
        assert_copy(&body, copy.unreachable_banner, "unreachable banner", locale);
        assert_copy(&body, copy.try_again, "try-again link", locale);
    }
}

// ── GET …/form?slot=… fragment with the same cookie ───────────────────────

#[tokio::test]
async fn form_fragment_labels_and_echo_are_translated() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let uri = format!("{PAGE}/form?slot={MONDAY}T09:00:00");
        let (status, body) = get_with_cookie(&app, &uri, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] form status", locale.code());

        for (expected, what) in [
            (copy.details_heading, "details heading"),
            (copy.name_label, "name label"),
            (copy.email_label, "email label"),
            (copy.notes_label, "notes label"),
            (copy.attendees_label, "attendees label"),
            (copy.attendees_helper, "attendees helper"),
        ] {
            assert_copy(&body, expected, what, locale);
        }

        // Selection echo: the localized weekday + month names
        // (format_day_label) — the same name tables now also drive the
        // page's day-strip chips (asserted with literals below). Slot
        // 09:00 host wall-clock = 09:00–09:30 in the visitor zone, which
        // defaults to the host zone Europe/Paris.
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // a Monday
        let echo = format!(
            "{}, 09:00\u{2013}09:30 (Europe/Paris)",
            format_day_label(locale, day)
        );
        let expected_echo = format!("{}{}", copy.booked_echo_prefix, echo);
        assert_copy(&body, &expected_echo, "selection echo", locale);
    }
}

// ── Hardcoded literal expectations (independent of the copy.rs catalog) ───
//
// These strings are deliberately NOT derived from src/i18n/copy.rs: they
// pin the intended visitor-facing copy for the render paths wired up in
// this lot (day chips, DayPart group headings, submit/progress button
// labels, tz prefix), so a catalog edit that drifted fails here.

struct Lit {
    /// Day-strip chip label for Monday 2026-12-07 (format_day_label).
    chip_monday: &'static str,
    /// DayPart group headings — the fixture's 09:00–17:00 hours yield
    /// Morning + Afternoon buckets only (no Evening slot exists).
    part_morning: &'static str,
    part_afternoon: &'static str,
    /// Submit button label (copy.confirm_button).
    confirm_button: &'static str,
    /// Submitting-state label (copy.booking_progress).
    booking_progress: &'static str,
    /// Tz line prefix (copy.tz_prefix) — note the trailing space.
    tz_prefix: &'static str,
}

fn lit(locale: Locale) -> Lit {
    match locale {
        Locale::Fr => Lit {
            chip_monday: "lun. 7 déc.",
            part_morning: "Matin",
            part_afternoon: "Après-midi",
            confirm_button: "Confirmer la réservation",
            booking_progress: "Réservation…",
            tz_prefix: "Horaires affichés : ",
        },
        Locale::En => Lit {
            chip_monday: "Mon 7 Dec",
            part_morning: "Morning",
            part_afternoon: "Afternoon",
            confirm_button: "Confirm booking",
            booking_progress: "Booking…",
            tz_prefix: "Showing times in ",
        },
        Locale::De => Lit {
            chip_monday: "Mo 7 Dez.",
            part_morning: "Vormittag",
            part_afternoon: "Nachmittag",
            confirm_button: "Buchung bestätigen",
            booking_progress: "Buchung…",
            tz_prefix: "Zeiten in ",
        },
        Locale::Es => Lit {
            chip_monday: "lun. 7 dic.",
            part_morning: "Mañana",
            part_afternoon: "Tarde",
            confirm_button: "Confirmar reserva",
            booking_progress: "Reservando…",
            tz_prefix: "Horarios en ",
        },
    }
}

/// None of these literals contains an Askama-escapable char (& < > " '),
/// so a raw `body.contains` is exact — no escaped-form fallback needed.
#[tokio::test]
async fn day_chips_and_group_headings_render_localized_literals() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let l = lit(locale);
        let (status, body) = get_with_cookie(&app, PAGE, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] page status", locale.code());

        // Day-strip chip of the auto-selected Monday 2026-12-07 — rendered
        // by format_day_label, not chrono's English-only %a %-d %b.
        assert!(
            body.contains(&format!(">{}</a>", l.chip_monday)),
            "[{}] localized day chip {:?} missing",
            locale.code(),
            l.chip_monday
        );
        // DayPart group headings of the selected day's panel — rendered
        // from the copy table's part_* fields, not DayPart::label().
        for (heading, what) in [
            (l.part_morning, "morning group heading"),
            (l.part_afternoon, "afternoon group heading"),
        ] {
            assert!(
                body.contains(&format!(">{heading}</h2>")),
                "[{}] {what} {:?} missing",
                locale.code(),
                heading
            );
        }
        // The grp-* DOM ids stay locale-independent (stable aria wiring).
        assert!(
            body.contains("id=\"grp-morning\"") && body.contains("aria-labelledby=\"grp-morning\""),
            "[{}] stable grp-morning id/aria-labelledby",
            locale.code()
        );

        // No other locale's literals leak into the chrome.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            let ol = lit(other);
            assert!(
                !body.contains(ol.chip_monday),
                "[{}] foreign day chip {:?} leaked from {}",
                locale.code(),
                ol.chip_monday,
                other.code()
            );
            for heading in [ol.part_morning, ol.part_afternoon] {
                assert!(
                    !body.contains(&format!(">{heading}</h2>")),
                    "[{}] foreign group heading {:?} leaked from {}",
                    locale.code(),
                    heading,
                    other.code()
                );
            }
        }
    }
}

#[tokio::test]
async fn form_fragment_button_labels_are_literals_in_data_attributes() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let l = lit(locale);
        let uri = format!("{PAGE}/form?slot={MONDAY}T09:00:00");
        let (status, body) = get_with_cookie(&app, &uri, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] form status", locale.code());

        // Submit button label — from the copy table, not a hardcoded
        // English literal.
        assert!(
            body.contains(&format!(">{}</button>", l.confirm_button)),
            "[{}] submit button label {:?} missing",
            locale.code(),
            l.confirm_button
        );
        // Both dynamic labels ride in auto-escaped data-* attributes.
        assert!(
            body.contains(&format!("data-label-confirm=\"{}\"", l.confirm_button)),
            "[{}] data-label-confirm {:?} missing",
            locale.code(),
            l.confirm_button
        );
        assert!(
            body.contains(&format!("data-label-progress=\"{}\"", l.booking_progress)),
            "[{}] data-label-progress {:?} missing",
            locale.code(),
            l.booking_progress
        );

        // The hx-on handlers read the labels via dataset and assign via
        // textContent — never a raw JS string literal. (Askama escapes '
        // to &#39; inside attribute values, so check both raw forms.)
        assert!(
            body.contains("b.dataset.labelProgress") && body.contains("b.dataset.labelConfirm"),
            "[{}] hx-on handlers must read the data-* labels",
            locale.code()
        );
        assert!(
            !body.contains("textContent='") && !body.contains("textContent=&#39;"),
            "[{}] raw JS string literal in a hx-on handler",
            locale.code()
        );

        // No other locale's button labels leak into the fragment.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            let ol = lit(other);
            for (label, what) in [
                (ol.confirm_button, "confirm label"),
                (ol.booking_progress, "progress label"),
            ] {
                assert!(
                    !body.contains(label),
                    "[{}] foreign {what} {:?} leaked from {}",
                    locale.code(),
                    label,
                    other.code()
                );
            }
        }
    }
}

#[tokio::test]
async fn tz_prefix_rides_in_data_attribute_not_js_literal() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let l = lit(locale);
        let (status, body) = get_with_cookie(&app, PAGE, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] page status", locale.code());

        // The localized prefix is stored in an auto-escaped data attribute
        // on the tz label span…
        assert!(
            body.contains(&format!("data-tz-prefix=\"{}\"", l.tz_prefix)),
            "[{}] data-tz-prefix {:?} missing",
            locale.code(),
            l.tz_prefix
        );
        // …and the inline bookieApplyTz script reads it via dataset +
        // textContent. The old raw JS literal is gone for every locale.
        assert!(
            body.contains("lbl.dataset.tzPrefix"),
            "[{}] bookieApplyTz must read data-tz-prefix via dataset",
            locale.code()
        );
        assert!(
            !body.contains("textContent = \"Showing times in"),
            "[{}] raw JS literal 'Showing times in ' still present",
            locale.code()
        );

        // No other locale's prefix leaks into the data attribute.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            let ol = lit(other);
            assert!(
                !body.contains(&format!("data-tz-prefix=\"{}\"", ol.tz_prefix)),
                "[{}] foreign tz prefix {:?} leaked from {}",
                locale.code(),
                ol.tz_prefix,
                other.code()
            );
        }
    }
}

// ── Confirmation / cancelled / token-rejected / 404 pages ──────────────────
//
// Real GET tests for the four remaining public pages, driven by the
// `bookie_lang` cookie, with FICTITIOUS attendee data and real tokens
// minted by the booking flow. Self-service links are extracted by href
// pattern, never by link text (the link text is localized). Each scenario
// books on a FRESH app: the fixture slot can be claimed only once per
// store, and every confirmation render re-mints the token pair (PD-27),
// so links must be extracted from the render that issued them.

/// Fictitious attendee data booked through the real POST handler.
const ATTENDEE_NAME: &str = "Alice Example";
const ATTENDEE_EMAIL: &str = "alice@example.com";
const ATTENDEE_NOTES: &str = "Bring slides";

/// Book the fixture Monday 10:00 slot with the fictitious attendee
/// through the real POST handler; returns the confirmation Location
/// (carries the ?s= secret).
async fn book_fictitious(app: &axum::Router) -> String {
    let form =
        "name=Alice+Example&email=alice%40example.com&notes=Bring+slides&slot=2026-12-07T10:00:00";
    let (status, _, location) = post_form(app, "/h/host/30min/book", form).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "book POST must redirect");
    location.expect("confirmation Location header")
}

/// Booking id parsed out of a confirmation Location path.
fn booking_id_of(location: &str) -> i64 {
    location
        .split('?')
        .next()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .parse()
        .expect("numeric booking id in Location")
}

/// Extract the href of the link whose URL contains `needle` (e.g.
/// "/cancel?t=") — locale-independent, unlike the localized link text.
fn extract_href(body: &str, needle: &str) -> String {
    let mut search_from = 0;
    while let Some(rel) = body[search_from..].find("href=\"") {
        let href_start = search_from + rel + 6;
        let end = body[href_start..].find('"').expect("href closing quote") + href_start;
        let href = &body[href_start..end];
        if href.contains(needle) {
            return href.to_string();
        }
        search_from = end;
    }
    panic!("no href containing {needle:?} found in body");
}

/// Extract the href of the anchor whose visible text is `link_text`
/// (raw or Askama-escaped form) — the localized link text identifies
/// the anchor, its href is what gets asserted.
fn extract_link_href_by_text(body: &str, link_text: &str) -> String {
    let escaped = link_text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    let pos = body
        .find(&format!(">{link_text}</a>"))
        .or_else(|| body.find(&format!(">{escaped}</a>")))
        .unwrap_or_else(|| panic!("no anchor with text {link_text:?} found in body"));
    let before = &body[..pos];
    let href_at = before
        .rfind("href=\"")
        .expect("back-link anchor carries an href");
    let href_start = href_at + 6;
    let end = before[href_start..].find('"').expect("href closing quote") + href_start;
    before[href_start..end].to_string()
}

/// Neither the raw NOR the Askama-escaped form of `expected` may appear
/// (foreign-locale leak / distinct-state guard).
fn assert_absent(body: &str, expected: &str, what: &str, locale: Locale) {
    let escaped = expected
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    assert!(
        !body.contains(expected) && !body.contains(&escaped),
        "[{}] unexpected {what} present: {expected:?}",
        locale.code()
    );
}

/// The `<html lang>` marker rewritten by the outermost locale middleware
/// (English is the templates' hardcoded default — a byte-identical no-op).
fn assert_lang(body: &str, locale: Locale) {
    assert!(
        body.contains(&format!("<html lang=\"{}\"", locale.code())),
        "[{}] <html lang> not rewritten",
        locale.code()
    );
}

// ── GET confirmation page ─────────────────────────────────────────────────

/// The removed D-05 email-activation notice, hardcoded per locale (it is
/// no longer in the copy.rs catalog): the confirmation page must stay
/// free of it in every language.
fn removed_email_note(locale: Locale) -> &'static str {
    match locale {
        Locale::En => "A confirmation email will arrive at {email} once the host enables email.",
        Locale::Fr => {
            "Un e-mail de confirmation arrivera à {email} une fois que l'hôte aura activé les e-mails."
        }
        Locale::De => {
            "Eine Bestätigungs-E-Mail wird an {email} gesendet, sobald der Gastgeber E-Mail aktiviert."
        }
        Locale::Es => {
            "Un correo de confirmación llegará a {email} cuando el anfitrión active el correo."
        }
    }
}

#[tokio::test]
async fn confirmation_page_renders_translated_copy_and_preserves_data() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] confirmation status",
            locale.code()
        );
        assert_lang(&body, locale);

        // Translated chrome — expected values derived from copy.rs.
        let title = format!("{} · {}", copy.booked_heading, HOST_NAME);
        assert_copy(&body, &title, "title", locale);
        assert_copy(&body, copy.booked_heading, "booked heading", locale);
        for (expected, what) in [
            (copy.when_label, "when label"),
            (copy.host_label, "host label"),
            (copy.you_label, "you label"),
            (copy.video_label, "video label"),
            (copy.conf_notes_label, "notes label"),
        ] {
            assert_copy(&body, &format!(">{expected}<"), what, locale);
        }

        // The when-line date part comes from format_day_label_year (the
        // locale's weekday/month names), not chrono's English-only %a %b.
        // Slot 10:00 host wall-clock, visitor zone defaults to the host
        // zone Europe/Paris → no dual-zone suffix here.
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(); // a Monday
        let when = format!(
            "{}, 10:00\u{2013}10:30 (Europe/Paris)",
            format_day_label_year(locale, day)
        );
        assert_copy(&body, &when, "when line", locale);

        // The D-05 email-activation notice is removed: absent in every
        // locale, while the booking controls below stay rendered.
        let email_note = fill_markers(removed_email_note(locale), &[("email", ATTENDEE_EMAIL)]);
        assert_absent(&body, &email_note, "confirm email note", locale);
        assert_copy(
            &body,
            &format!(">{}</a>", copy.add_to_calendar),
            "add-to-calendar link",
            locale,
        );
        assert_copy(
            &body,
            &format!(">{}</a>", copy.reschedule_link),
            "reschedule link",
            locale,
        );
        assert_copy(
            &body,
            &format!(">{}</a>", copy.cancel_link),
            "cancel link",
            locale,
        );
        let back = fill_markers(copy.back_to_host_page, &[("host", HOST_NAME)]);
        assert_copy(&body, &back, "back-to-host link", locale);

        // Host-entered and attendee-entered data passes through
        // untranslated, by design.
        for (data, what) in [
            (EVENT_TITLE, "event title"),
            (HOST_NAME, "host name"),
            (ATTENDEE_NAME, "attendee name"),
            (ATTENDEE_EMAIL, "attendee email"),
            (ATTENDEE_NOTES, "attendee notes"),
        ] {
            assert!(
                body.contains(data),
                "[{}] {what} must be preserved untranslated",
                locale.code()
            );
        }

        // No other locale's heading leaks into the chrome.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().booked_heading,
                "booked heading",
                locale,
            );
        }
    }
}

/// Dual-zone rule (UI-SPEC Page 2): when the visitor zone differs from
/// the host zone, the host wall-clock start is appended with the
/// copy-table `host_time_suffix`.
#[tokio::test]
async fn confirmation_when_line_localizes_dual_zone_suffix() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        let cookie = format!("{}; bookie_tz=America/New_York", lang_cookie(locale.code()));
        let (status, body) = get_with_cookie(&app, &location, &cookie).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] confirmation status",
            locale.code()
        );
        // 10:00 Europe/Paris (CET, UTC+1) = 04:00 America/New_York
        // (EST, UTC-5) in December; the host start stays 10:00.
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let when = format!(
            "{}, 04:00\u{2013}04:30 (America/New_York) · 10:00 {}",
            format_day_label_year(locale, day),
            copy.host_time_suffix
        );
        assert_copy(&body, &when, "dual-zone when line", locale);
    }
}

// ── GET cancelled page (via the tokenized cancel link) ────────────────────

#[tokio::test]
async fn cancelled_page_renders_translated_copy() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        // One confirmation render mints the self-service pair (PD-27);
        // extract the cancel link from THAT render by href pattern.
        let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK);
        let cancel_url = extract_href(&body, "/cancel?t=");

        let (status, body) = get_with_cookie(&app, &cancel_url, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] cancelled status",
            locale.code()
        );
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.cancelled_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.cancelled_heading),
            "cancelled heading",
            locale,
        );
        assert_copy(
            &body,
            &format!(">{}</a>", copy.back_to_booking),
            "back link",
            locale,
        );
        // The translated sentence renders around the echoed identifier.
        // (cancel_booking currently echoes the event title there — a
        // pre-existing TODO in public.rs, out of this lot's scope — so
        // the structure is asserted, not the echoed value.)
        let mut parts = copy.cancelled_body.splitn(2, "{email}");
        let prefix = parts.next().unwrap();
        let suffix = parts.next().expect("cancelled_body carries {email}");
        assert_copy(&body, prefix, "cancelled body prefix", locale);
        assert_copy(&body, suffix, "cancelled body suffix", locale);

        // Host-entered data echoed by the page passes through untranslated.
        assert!(
            body.contains(EVENT_TITLE),
            "[{}] event title must be preserved",
            locale.code()
        );

        // No other locale's heading leaks into the page.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().cancelled_heading,
                "cancelled heading",
                locale,
            );
        }
    }
}

// ── GET token-rejected pages (distinct D-19 states) ───────────────────────

#[tokio::test]
async fn token_rejected_expired_page_renders_translated_copy() {
    for locale in Locale::ALL {
        let cfg = test_runtime_config();
        let store = memory_store_seeded(&cfg).await;
        let app = router_for(store.clone(), cfg);
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        let bid = booking_id_of(&location);
        let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK);
        let cancel_url = extract_href(&body, "/cancel?t=");
        // Force the cancel token into the past (direct SQL, same seam as
        // tests/self_service.rs) → Expired rejection on GET.
        sqlx::query(
            "UPDATE booking_tokens SET expires_at = '2020-01-01 00:00:00' \
             WHERE booking_id = ? AND kind = 'cancel'",
        )
        .bind(bid)
        .execute(store.pool())
        .await
        .unwrap();

        let (status, body) = get_with_cookie(&app, &cancel_url, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] expired page status",
            locale.code()
        );
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.link_rejected_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.rejected_expired_heading),
            "expired heading",
            locale,
        );
        assert_copy(&body, copy.rejected_expired_body, "expired body", locale);
        assert_copy(
            &body,
            &format!(">{}</a>", copy.back_to_booking),
            "back link",
            locale,
        );
        // Distinct states (PD-29): the used / wrong-action copy must not
        // render on the expired page.
        assert_absent(&body, copy.rejected_used_heading, "used heading", locale);
        assert_absent(
            &body,
            copy.rejected_wrong_heading,
            "wrong-action heading",
            locale,
        );
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().rejected_expired_heading,
                "expired heading",
                locale,
            );
        }
    }
}

#[tokio::test]
async fn token_rejected_used_page_renders_translated_copy() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK);
        let cancel_url = extract_href(&body, "/cancel?t=");
        // First GET consumes the token (and cancels the booking).
        let (status, _) = get_with_cookie(&app, &cancel_url, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK);
        // Replay → Used rejection page (single-use, D-19).
        let (status, body) = get_with_cookie(&app, &cancel_url, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] used page status",
            locale.code()
        );
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.link_rejected_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.rejected_used_heading),
            "used heading",
            locale,
        );
        assert_copy(&body, copy.rejected_used_body, "used body", locale);
        assert_copy(
            &body,
            &format!(">{}</a>", copy.back_to_booking),
            "back link",
            locale,
        );
        assert_absent(
            &body,
            copy.rejected_expired_heading,
            "expired heading",
            locale,
        );
        assert_absent(
            &body,
            copy.rejected_wrong_heading,
            "wrong-action heading",
            locale,
        );
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().rejected_used_heading,
                "used heading",
                locale,
            );
        }
    }
}

#[tokio::test]
async fn token_rejected_wrong_action_page_renders_translated_copy() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let location = book_fictitious(&app).await;
        let bid = booking_id_of(&location);
        let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK);
        let reschedule_url = extract_href(&body, "/reschedule?t=");
        let reschedule_token = reschedule_url.split("t=").nth(1).unwrap();
        // Present the reschedule token on the cancel endpoint →
        // WrongAction rejection (D-19).
        let wrong_url = format!("/h/host/30min/book/{bid}/cancel?t={reschedule_token}");
        let (status, body) = get_with_cookie(&app, &wrong_url, &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "[{}] wrong-action page status",
            locale.code()
        );
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.link_rejected_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.rejected_wrong_heading),
            "wrong-action heading",
            locale,
        );
        // The body is prefix + localized issuing-action + suffix, rendered
        // as three adjacent auto-escaped expressions (escaping is
        // char-wise, so the escaped concatenation matches).
        let expected = format!(
            "{}{}{}",
            copy.rejected_wrong_body_prefix, copy.action_other, copy.rejected_wrong_body_suffix
        );
        assert_copy(&body, &expected, "wrong-action body", locale);
        assert_copy(
            &body,
            &format!(">{}</a>", copy.back_to_booking),
            "back link",
            locale,
        );
        assert_absent(
            &body,
            copy.rejected_expired_heading,
            "expired heading",
            locale,
        );
        assert_absent(&body, copy.rejected_used_heading, "used heading", locale);
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().rejected_wrong_heading,
                "wrong-action heading",
                locale,
            );
        }
    }
}

/// Regression (TDD RED): on the token-rejected page, the `back_to_booking`
/// anchor must href the REAL public event page `/h/{host}/{event}`
/// (`/h/host/30min` on the fixture) — following it must yield 200, never
/// a 404 on a dead route. One locale suffices: the link target is
/// locale-independent.
#[tokio::test]
async fn token_rejected_back_link_targets_real_event_page() {
    let locale = Locale::ALL[0];
    let cfg = test_runtime_config();
    let store = memory_store_seeded(&cfg).await;
    let app = router_for(store.clone(), cfg);
    let copy = locale.public_copy();
    let location = book_fictitious(&app).await;
    let bid = booking_id_of(&location);
    let (status, body) = get_with_cookie(&app, &location, &lang_cookie(locale.code())).await;
    assert_eq!(status, StatusCode::OK);
    let cancel_url = extract_href(&body, "/cancel?t=");
    // Force the cancel token into the past (same seam as the expired-page
    // test above) → Expired rejection on GET.
    sqlx::query(
        "UPDATE booking_tokens SET expires_at = '2020-01-01 00:00:00' \
         WHERE booking_id = ? AND kind = 'cancel'",
    )
    .bind(bid)
    .execute(store.pool())
    .await
    .unwrap();

    let (status, body) = get_with_cookie(&app, &cancel_url, &lang_cookie(locale.code())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "[{}] token-rejected page status",
        locale.code()
    );
    assert_copy(
        &body,
        &format!("<h1>{}</h1>", copy.rejected_expired_heading),
        "expired heading",
        locale,
    );

    // The back_to_booking anchor must target the real event page exactly.
    let back_href = extract_link_href_by_text(&body, copy.back_to_booking);
    assert_eq!(
        back_href.as_str(),
        PAGE,
        "[{}] back link must href the real event page {PAGE:?}, got {back_href:?}",
        locale.code()
    );

    // Following that href must reach the event page — 200, not 404.
    let (status, _) = get_with_cookie(&app, &back_href, &lang_cookie(locale.code())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "[{}] following the back link must not 404, got {status}",
        locale.code()
    );
}

// ── GET 404 page (unmatched path → fallback) ──────────────────────────────

#[tokio::test]
async fn not_found_page_renders_translated_copy() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let (status, body) =
            get_with_cookie(&app, "/definitely-not-a-page", &lang_cookie(locale.code())).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "[{}] 404 status",
            locale.code()
        );
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.not_found_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.not_found_heading),
            "404 heading",
            locale,
        );
        assert_copy(&body, copy.not_found_body, "404 body", locale);
        // The generic back link was removed: no `/` route exists, and a
        // 404 carries no booking context to point back to — the page must
        // contain no dead `href="/"` link at all.
        assert!(
            !body.contains("href=\"/\""),
            "[{}] 404 page must not carry a dead href=\"/\" link",
            locale.code()
        );
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                other.public_copy().not_found_heading,
                "404 heading",
                locale,
            );
        }
    }
}

// ── base.html footer + 429 rate-limited page (this lot) ───────────────────

/// Test config with a deliberately LOW limiter — the shared test config is
/// permissive so the regression spine never trips; here the limiter is
/// TIGHTENED to trip on demand, never loosened (same seam as
/// tests/rate_limit.rs).
fn limiter_cfg(rpm: u32, window_secs: u64) -> RuntimeConfig {
    let mut fc = test_file_config();
    fc.server.rate_limit_rpm = rpm;
    fc.server.rate_limit_window_secs = window_secs;
    resolve(fc).expect("limiter test config resolves")
}

/// The base.html footer renders the visitor-locale copy table on the
/// booking page — and no other locale's footer leaks into the chrome.
#[tokio::test]
async fn booking_page_footer_renders_translated_copy() {
    for locale in Locale::ALL {
        let app = healthy_app().await;
        let copy = locale.public_copy();
        let (status, body) = get_with_cookie(&app, PAGE, &lang_cookie(locale.code())).await;
        assert_eq!(status, StatusCode::OK, "[{}] page status", locale.code());
        assert_copy(
            &body,
            &format!(
                "<footer><a href=\"https://github.com/lejeunecedric/Bookie\">{}</a></footer>",
                copy.footer
            ),
            "footer",
            locale,
        );
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            assert_absent(
                &body,
                &format!(
                    "<footer><a href=\"https://github.com/lejeunecedric/Bookie\">{}</a></footer>",
                    other.public_copy().footer
                ),
                "footer",
                locale,
            );
        }
    }
}

/// UI-SPEC Page 4 in every locale: a real low-limit router (3/60) trips on
/// the 4th GET; the 429 carries Retry-After, the matching meta refresh,
/// and the translated title / heading / body (slow_down_body filled with
/// the SAME seconds as the header — RateLimitedView.body, built in
/// src/http/middleware.rs) plus the localized base.html footer. Each
/// locale gets a FRESH app: oneshot requests without ConnectInfo share
/// the unspecified-IP bucket, so the limiter state must not carry over.
#[tokio::test]
async fn rate_limited_page_renders_translated_copy_with_retry_after() {
    for locale in Locale::ALL {
        let cfg = limiter_cfg(3, 60);
        let store = memory_store_seeded(&cfg).await;
        let app = router_for(store, cfg);
        let copy = locale.public_copy();
        let cookie = lang_cookie(locale.code());

        for i in 1..=3 {
            let (status, _) = get_with_cookie(&app, PAGE, &cookie).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "[{}] request {i} must pass the limit",
                locale.code()
            );
        }
        let (status, headers, body) =
            get_with_headers(&app, PAGE, &[("cookie", cookie.as_str())]).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "[{}] 4th request must be 429",
            locale.code()
        );
        let retry: u64 = headers
            .get("retry-after")
            .expect("429 carries Retry-After")
            .to_str()
            .unwrap()
            .parse()
            .expect("Retry-After is integer seconds");
        assert!(
            retry >= 1,
            "[{}] Retry-After must be >= 1 second, got {retry}",
            locale.code()
        );

        // The outermost locale middleware rewrites <html lang> on the 429
        // page too — it is a full HTML page, unlike htmx fragments.
        assert_lang(&body, locale);

        let title = format!("{} · Bookie", copy.slow_down_title);
        assert_copy(&body, &title, "title", locale);
        assert_copy(
            &body,
            &format!("<h1>{}</h1>", copy.slow_down_heading),
            "heading",
            locale,
        );
        let secs = retry.to_string();
        let expected_body = fill_markers(copy.slow_down_body, &[("n", secs.as_str())]);
        assert_copy(&body, &expected_body, "body", locale);
        // UI-SPEC Page 4: the auto-refresh meta matches Retry-After.
        assert!(
            body.contains(&format!("content=\"{retry}\"")),
            "[{}] meta refresh must match Retry-After {retry}",
            locale.code()
        );
        assert_copy(
            &body,
            &format!(
                "<footer><a href=\"https://github.com/lejeunecedric/Bookie\">{}</a></footer>",
                copy.footer
            ),
            "footer",
            locale,
        );

        // No other locale's copy leaks into the 429 page.
        for other in Locale::ALL {
            if other == locale {
                continue;
            }
            let oc = other.public_copy();
            assert_absent(&body, oc.slow_down_heading, "heading", locale);
            assert_absent(
                &body,
                &format!("<footer>{}</footer>", oc.footer),
                "footer",
                locale,
            );
        }
    }
}
