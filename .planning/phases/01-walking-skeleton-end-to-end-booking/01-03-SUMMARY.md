---
phase: 01-walking-skeleton-end-to-end-booking
plan: 03
one_liner: "Full UI-SPEC contract: embedded assets + token CSS + htmx day strip/tz popover + booking form partial with selection echo, dual-zone confirmation with .ics (TZID + hand-rolled VTIMEZONE) + D-09 video + attendees; 65 tests"
requirements_completed: [AVAIL-01, BOOK-01, BOOK-02, TIME-03]
subsystem: booking-core
tags: [rust, axum, askama, htmx, rust-embed, icalendar, css, wcag]

requires:
  - phase: 01 (plan 01-01)
    provides: claim tx, Store/models, boot_open, test harness (router_for, post_form)
  - phase: 01 (plan 01-02)
    provides: visitor_zone_or_default, day strip partial seams, bookie_tz cookie, DayPart grouping, video_url_for

provides:
  - http::assets::{app_css, htmx_js} — rust-embed fixed-route assets (exact-key only, TM-P1-04)
  - http::templates::accent_css — D-06 inline :root block (WCAG contrast-winner, dark variant, 12% soft)
  - htmx fragment routes /h/{host}/{event}/slots and /form inside the public Router group
  - htmx-aware book handler: HX-Redirect on success, 422 form partial, 409 partial + OOB slots-panel swap
  - attendees_json persisted end-to-end (form → validate → JSON array → row → .ics ATTENDEE lines)
  - ics::build_ics — TZID-qualified VEVENT + hand-rolled VTIMEZONE + ATTENDEE + attachment disposition
  - vendored htmx 4.0.2 (static/js/htmx.min.js, sha256 fd25ba3f…aabd asserted in tests)
  - static/css/app.css — UI-SPEC token system, <12 KB, dark mode
  - test helpers get_with_headers / get_with_cookie (tests/common/mod.rs)
affects: [01-04, phase-2-calendar, phase-6-dashboard]

tech-stack:
  added:
    - rust-embed 8 (axum-ex) serving two fixed routes
    - vendored htmx 4.0.2 (no npm, no build step)
  patterns:
    - "HX-Request header branching in one handler: HX gets partials (422/409 HTML fragments, HX-Redirect), no-JS POST keeps full-page PRG semantics"
    - "shared askama partials (slots_panel.html, booking_panel.html) rendered both via {% include %} for SSR and standalone fragment views for htmx swaps"
    - "VTIMEZONE hand-rolled from chrono-tz offset probes (binary-search transitions, RDATE-listed) because icalendar 0.17 has no builder"

key-files:
  created:
    - tests/ui_contract.rs (10 contract tests)
    - static/css/app.css (~8.3 KB)
    - static/js/htmx.min.js (vendored, provenance header)
    - src/http/assets.rs
    - templates/slots_panel.html
    - templates/booking_panel.html
  modified:
    - src/http/public.rs (fragments, tz popover data, HX-aware book, attendees, dual-zone confirmation, .ics disposition)
    - src/http/templates.rs (accent_css + unit tests)
    - src/http/mod.rs (assets module + fragment routes, single public Router)
    - src/ics.rs (VTIMEZONE, ATTENDEE, DESCRIPTION, fold)
    - src/booking/service.rs + src/db/models.rs (attendees_json through the claim tx)
    - templates/base.html / slot.html / confirmation.html (UI-SPEC rebuild)
    - tests/walking_skeleton.rs (confirmation_video_attendees_ics_and_foreign_404)
    - tests/common/mod.rs (get_with_headers, get_with_cookie)

key-decisions:
  - "TDD: contract suite committed RED (700987c, 9 failed/1 passed) before any implementation"
  - "Submitting state via hx-on::before/after:request (hx-disable does not exist in htmx 4); asserted hx-disable never appears"
  - "Accent contrast = WCAG contrast-ratio winner (white vs black/#0b0d10), not a luminance threshold; dark accent = 30% lighten toward white, precomputed in Rust"
  - "COMMON_ZONES = 53 curated IANA zones (plan said ~40); visitor's Intl-detected zone appended if missing"
  - "409 race contract for HX: booking panel swaps to the danger copy AND the slots panel re-renders without the taken slot via hx-swap-oob"
  - "bookie_tz cookie stays non-HttpOnly (inline Intl script must set it); Intl auto-detect fires exactly one re-request when detected ≠ host"

deviations:
  - "icalendar 0.17 has no VTIMEZONE builder (TODO upstream confirmed in 0.17.17 src/lib.rs): VTIMEZONE is hand-rolled from chrono-tz probes with RDATE transitions ±1 year around the booking year; plan's 'icalendar chrono-tz feature' parenthetical was aspirational"
  - "UID is bookie-booking-{int-id}@bookie (bookings have integer ids; plan said bookie-{booking-uuid})"
  - "Spine selector adjustment: ics_is_tzid_qualified_never_z now targets 'DTSTART;' lines because the VTIMEZONE block legitimately contains bare DTSTART lines (test-side only; behavior stricter than before)"
  - "Contract test asserts the HTML-escaped email error copy (doesn&#39;t) — askama escaping is correct behavior"
  - "Attendee emails are validated but not deduped against the primary attendee (Phase 1 scope)"

performance-notes:
  - "VTIMEZONE probe = ~6 binary searches × ~17 chrono-tz lookups per .ics render — negligible"

red-green-evidence:
  red: "700987c — cargo test --test ui_contract: 9 failed / 1 passed (templates_never_use_safe_filters only)"
  green-task-1: "ebfc6de — 61 passed / 0 failed (lib 33, ui_contract 10, time_model 10, walking_skeleton 8)"
  green-task-2: "9a0520f — 65 passed / 0 failed (lib 36, ui_contract 10, time_model 10, walking_skeleton 9); clippy --all-targets -D warnings clean; negative grep format!(SELECT|INSERT empty"

test-summary:
  baseline: 44
  final: 65
  added:
    - ui_contract (10): assets_served_at_two_fixed_routes_only, css_token_system_under_12kb, slot_page_day_strip_contract, slot_page_tz_selector_contract, base_page_contract, slots_fragment_returns_for_day_and_tz, form_fragment_renders_with_selection_echo, hx_invalid_submit_returns_form_partial_with_errors, no_js_plain_form_post_completes_booking, templates_never_use_safe_filters
    - walking_skeleton (1): confirmation_video_attendees_ics_and_foreign_404
    - ics unit (3): ics_carries_vtimezone_across_dst_boundary, ics_vtimezone_for_fixed_offset_zone, ics_lists_attendees_and_description_carries_notes_video
    - accent unit (5): default_accent_gets_white_contrast, light_accent_picks_black_text, contrast_winner_beats_luminance_threshold, invalid_accent_falls_back_to_default, short_hex_expands
---

# Plan 01-03 — Full UI-SPEC contract

## What was built

**Task 1 (ebfc6de)** — Page 1 rebuilt to UI-SPEC: vendored htmx 4.0.2
(sha256 asserted in tests), embedded `app.css` token system (<12 KB,
`prefers-color-scheme` dark mode), rust-embed fixed-route assets, inline
accent `:root` block computed in Rust (D-06), 14-day hx-get day strip with
no-JS fallback links, `#slots-panel` aria-live, tz popover (native select,
53 zones + Intl auto-detect one-shot re-request), booking form partial with
selection echo (host→visitor conversion), per-field errors, and the
`Booking…` submitting state via `hx-on::before/after:request`. The `book`
handler branches on `HX-Request`: HX gets `HX-Redirect` (204), 422 form
partials, and the 409 race contract (form danger copy + OOB slots-panel
re-render); plain POSTs keep full-page PRG semantics untouched.

**Task 2 (9a0520f)** — attendees end-to-end (comma-separated emails →
validated → `attendees_json` JSON array on the row → `.ics` ATTENDEE
lines); confirmation page per Page 2 (checkmark SVG, `dl.detail`, When in
the visitor zone with `· HH:MM host time` parenthetical, video link, D-05
note); `.ics` route now TZID-qualified **with a VTIMEZONE block** (hand-rolled
— see deviations), `Content-Disposition: attachment; filename=bookie-{slug}-{id}.ics`
from validated slug + numeric id only; foreign booking id → accent-aware 404
with Page 3 copy. D-09 video generation was already wired into the claim tx
(01-02 seam) and is now proven end-to-end by the acceptance test.

## Verification

- `cargo test`: **65 passed / 0 failed / 0 ignored** (baseline 44, +21)
- `cargo clippy --all-targets -- -D warnings`: clean
- `cargo fmt --check`: clean
- Negative greps: `format!(.*SELECT|format!(.*INSERT` in src/ → empty;
  `|safe` in templates → empty; `hx-disable` → absent
- `grep -F "You're booked!"` / `"once the host enables email"` in
  confirmation.html → match

## Notes for 01-04 (rate limiter)

- `build_router(state)` is the single public Router — assets, fragments,
  slot page, book POST, confirmation, .ics, and the 404 fallback all live
  in it, so wrapping this one Router covers every public route (TM-P1-02).
- `AppState` unchanged: `{ store: Arc<Store>, cfg: Arc<RuntimeConfig>,
  calendar: Arc<dyn CalendarProvider>, clock: fn() -> DateTime<Utc> }`.
- The 429 page (UI-SPEC) is NOT built yet — 01-04 owns it; the limiter must
  also decide whether `/static/*` counts against the budget (assets are
  two fixed routes, ~45 KB total).
- Test helpers `get_with_headers` / `get_with_cookie` exist in
  tests/common/mod.rs for header-asserting limiter tests; `post_form_hx`
  in tests/ui_contract.rs shows the HX-Request header pattern.
