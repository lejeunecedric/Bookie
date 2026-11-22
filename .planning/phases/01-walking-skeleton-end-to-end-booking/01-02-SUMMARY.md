---
phase: 01-walking-skeleton-end-to-end-booking
plan: 02
one_liner: "DST-safe time model end-to-end: D-07 policy locked by EU/US/Kolkata suite, pure engine surfaced on the slot page in the visitor's timezone (bookie_tz cookie + ?tz=, visitor-zone 14-day strip); 44 tests"
requirements_completed: [AVAIL-01, AVAIL-03, BOOK-01, TIME-01, TIME-02, TIME-03]
subsystem: booking-core
tags: [rust, axum, chrono-tz, askama, dst, timezone]

requires:
  - phase: 01 (plan 01-01)
    provides: compute_slots + local_to_utc seams, Store, claim tx, slot page, 31-test spine

provides:
  - availability::tz::{visitor_zone_or_default, day_boundaries_in_zone} (validated visitor-zone resolution + host-zone day edges)
  - availability::engine::{DayPart, group_by_day_part} (Morning/Afternoon/Evening buckets, host-local)
  - availability::rules::override_for (override inspection helper)
  - slot page renders in visitor zone (bookie_tz cookie / ?tz=, visitor-zone 14-day day strip, zero-slot days disabled)
  - tests/time_model.rs — the D-07 lock suite (ROADMAP success criterion 4)
  - cross-zone acceptance tests in the walking-skeleton spine
affects: [01-03, 01-04, phase-2-calendar]

tech-stack:
  added: []
  patterns:
    - "one availability fn for display + claim (PITFALLS 3): claim tx re-runs the same compute_slots; unchanged and re-proven by cross-zone test"
    - "visitor zone is a pure conversion parameter — never cached, never in SQL (bind-only untouched)"
    - "cookie construction without HttpOnly, deliberately, with the why in code"

key-files:
  created: [tests/time_model.rs]
  modified:
    - src/availability/tz.rs (visitor_zone_or_default, day_boundaries_in_zone, policy doc)
    - src/availability/engine.rs (DayPart, group_by_day_part)
    - src/availability/rules.rs (override_for, inert-fields doc)
    - src/availability/mod.rs (re-exports)
    - src/http/public.rs (tz query/cookie, Set-Cookie, visitor-zone window + rendering, day strip, groups)
    - templates/slot.html (day strip + grouped panel + UI-SPEC copy)
    - tests/walking_skeleton.rs (3 additive acceptance tests)

key-decisions:
  - "day-part buckets are HOST-local wall clock (plan wording); visitor-zone conversion happens at the display boundary only"
  - "busy-query window edges stay HOST-zone day boundaries (slots generate per host-zone day); only the day-strip day numbers are visitor-zone days (D-08)"
  - "day_boundaries_in_zone gap-at-midnight fallback: naive-UTC reading, documented — query window only, never a stored instant (no zone in scope shifts at 00:00 in the Phase 1 test matrix)"
  - "unknown ?tz= falls back to host zone AND is never written to the cookie (test asserts)"
  - "day chip hrefs carry &tz= when visitor != host so day switches keep the zone; 'change' link is href='?tz=' (empty -> host zone) until 01-03's selector"
  - "confirmation page keeps host wall-clock + zone (format_when); visitor-zone confirmation rendering deferred to 01-03 UI work"

requirements-completed: [AVAIL-01, AVAIL-03, BOOK-01, TIME-01, TIME-02, TIME-03]

duration: ~1.5h
completed: 2026-11-22
---

# Phase 1 Plan 02: DST-Safe Time Model + Real Availability Engine, Surfaced on the Page

**The slot page is now time-honest end-to-end: the D-07 gap/ambiguous policy is locked by an explicit EU/US/Kolkata suite, and the same pure engine behind the claim tx renders in the visitor's timezone with a visitor-zone 14-day day strip — a New York visitor books a Paris 09:00 promise that is stored unchanged as `2026-12-07T09:00:00` + `Europe/Paris`.**

## What was built

### Task 1 — D-07 policy + engine completion (`1233416`, `76d3c56`)
- **tz.rs**: `visitor_zone_or_default(Option<&str>, host_zone) -> Tz` (chrono-tz validation, host fallback — PITFALLS 1 boundary rule); `day_boundaries_in_zone(day, &Tz) -> (Utc, Utc)` half-open host-zone day edges (ambiguous midnight → earliest, gap-at-midnight documented fallback; never server-local/UTC midnight — PITFALLS 3). Module doc quotes the D-07 policy and names the locking tests.
- **engine.rs**: `DayPart` + `group_by_day_part(&[OpenSlot]) -> Vec<(DayPart, Vec<OpenSlot>)>` (morning < 12:00, afternoon 12:00–17:00 inclusive, evening > 17:00, host-local; empty buckets omitted). Overrides/gap/busy/increment paths were already complete from 01-01 — now locked by tests instead of smoke coverage.
- **rules.rs**: `override_for` helper + doc marking buffer/min-notice/window fields parsed-but-inert until Phase 2 (D-01).

### Task 2 — visitor-timezone slot page (`6baf20e`)
- `slot_page`: `?tz=` query wins over `bookie_tz` cookie, both validated; `?tz=` present ⇒ `Set-Cookie: *** (1 year, SameSite=Lax, Path=/) — **deliberately NOT HttpOnly** with the why in a code comment (01-03 inline Intl script must set it; contrast MoriNet `server.rs:472`). `day=` strict `YYYY-MM-DD` parse (TM-P1-04).
- 14-day window starts **today in the visitor zone** (D-08); zero-slot days render as `aria-disabled` spans; day chips are plain `?day=` anchors (htmx in 01-03); slot groups Morning/Afternoon/Evening; slot labels `HH:MM` in visitor zone while the submitted value stays host wall-clock. UI-SPEC copy verbatim: `Showing times in {zone} — change`, `Nothing open on {day}. Try another day.`, `No times left`.
- `book` POST re-renders resolve the visitor zone from the cookie. Claim tx already re-validated via the same `compute_slots` + `tz::local_to_utc` utc_* derivation (01-01 seam) — verified, unchanged.

## Tests

`cargo test` totals: **44 passed, 0 failed, 0 ignored** (lib 26 + time_model 10 + walking_skeleton 8 + bin/doc 0) vs 31 baseline (+13).

- **tests/time_model.rs** (new): `dst_gap_eu_excluded`, `dst_ambiguous_eu_keeps_first`, `dst_gap_us_excluded`, `dst_ambiguous_us_keeps_first`, `kolkata_halfhour_roundtrip`, `non_dst_zones_full_days`, `day_boundaries_use_host_zone`, `visitor_zone_validation_falls_back_to_host`, `date_overrides_blocked_and_custom`, `day_part_grouping_boundaries`.
- **tests/walking_skeleton.rs** (additive only; spine tests untouched): `cross_zone_booking_stores_host_wall_clock` (NY visitor sees 03:00 for the 09:00 Paris slot; stored row `local_start=2026-12-07T09:00:00`, `zone_id=Europe/Paris`, `utc_start=2026-12-07T08:00:00`), `visitor_day_boundaries` (clock 04:30 UTC: NY strip starts Sun 6 Dec, Paris strip starts Mon 7 Dec and excludes Sun 6 Dec), `tz_cookie_set_on_query` (Max-Age/SameSite/no-HttpOnly; invalid tz never stored).

### RED/GREEN evidence
- Task 1 RED (honest compile failure): `cargo test --test time_model` → `unresolved imports DayPart, group_by_day_part, day_boundaries_in_zone, visitor_zone_or_default`. GREEN: 10/10.
- Task 2 RED (assertion failures): `cargo test --test walking_skeleton` → `3 failed; 5 passed` (page ignored tz: "Showing times in America/New_York" missing, no Set-Cookie, strip started in host zone). GREEN: 8/8.
- Gates: `cargo build` ✓, `cargo fmt` ✓, `cargo clippy --all-targets -- -D warnings` exit 0 ✓, full `cargo test` 44/0/0 ✓.
- Negative greps (exit 1 = pass): `grep -rn "Local::now\|chrono::Local" src/availability/` empty; `grep -rn "query_as!\|query!\|sqlx.toml" src/` empty; `grep -n "sqlx\|\.await" src/availability/engine.rs` empty (engine purity).
- Manual proof: `./target/debug/bookie serve --config <tmp>/config.toml` + `curl -i "localhost:3000/h/host/30min?tz=Asia%2FKolkata"` → `set-cookie: ***` (no HttpOnly), tz line `Showing times in Asia/Kolkata`, slot labels converted (10:00 Paris rendered as 14:30 IST).

## Deviations from plan

1. **`src/http/mod.rs` and `src/booking/service.rs` unmodified** (plan listed them): the claim tx already re-ran the same engine and derived utc_* via tz.rs (01-01); "ensure" held with no code change — the cross-zone test proves it.
2. **`tests/time_model.rs` is an integration file, not inline `#[cfg(test)]`** — the plan allowed either ("or inline per plan"); integration layout keeps the D-07 lock suite separate from unit smokes and exercises the public API surface.
3. **Extra test `tz_cookie_set_on_query`** beyond the two named acceptance tests — the plan's cookie acceptance criteria (no-HttpOnly + comment + invalid-tz rejection) needed a runtime proof, not just a source grep.
4. **`visitor_day_boundaries` builds its own router** (custom clock) instead of touching `tests/common/mod.rs` — kept the harness file out of the plan's file list; additive-only elsewhere.

## Decisions worth carrying

- Day-part grouping is host-local (plan wording); only labels convert. If 01-03 wants visitor-local grouping, `group_by_day_part` takes `&[OpenSlot]` — swap to bucketing on `utc_start.with_timezone(visitor)` at the template boundary.
- The visitor-zone day strip and host-zone generation day are the same day *number*; a visitor west of the host sees today with past slots filtered out (empty, disabled) — correct per D-08, visible as a dimmed first chip.

## Lessons

- Check weekday-of-date facts in DST tests against the calendar (2026-12-06 is a Sunday — a test asserting "Sat 6 Dec" was the only RED-after-impl failure, and the page was right).
- A rustc ICE can piggyback on an unrelated E0382 under incremental compilation; fix the real error first, the ICE evaporates.
- Askama escapes `&` in `href` (`&#38;`) — harmless, browsers decode it.

## notes_for_next_executor (01-03 seams)

- `availability::tz::visitor_zone_or_default(raw: Option<&str>, host_zone: Tz) -> Tz`; `day_boundaries_in_zone(day: NaiveDate, &Tz) -> (Utc, Utc)` (half-open).
- `availability::engine::group_by_day_part(&[OpenSlot]) -> Vec<(DayPart, Vec<OpenSlot>)>`; `DayPart::label()` → "Morning"/"Afternoon"/"Evening" (uppercase styling is CSS).
- `SlotPageView` now: `zone_label` (visitor zone), `days: Vec<DayView{label,href,disabled,selected}>`, `panel: Option<DayPanelView{groups}>`, `empty_day_label`, `any_slots`. The day strip `<nav class="day-strip">`, `.day.is-disabled`, `.day.is-selected`, `.group` headings and `.tz-change` anchor are the partial seams for 01-03's htmx swap + tz selector (`href="?tz="` placeholder today).
- `public::TZ_COOKIE` const; cookie parse in `cookie_value()`; Set-Cookie construction in `slot_page` (query-only). The Intl snippet must set `document.cookie = "bookie_tz=<zone>; max-age=31536000; path=/; samesite=lax"` then re-request `?tz=` — server side already handles both.
- Handler signatures changed: `slot_page(State, Path, Query<HashMap<String,String>>, HeaderMap)`, `book(State, Path, HeaderMap, Form)` — `build_router` signature unchanged (01-04 limiter wrap unaffected).
- Day-chip hrefs embed `&tz=` when visitor ≠ host; keep that when converting chips to `hx-get`.
