---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 05
one_liner: "Honest reasons: the pure engine now enforces the per-event rule fields (buffers expand EVERY busy interval, PD-17; min-notice floor + booking window, PD-18; per-event custom weekly hours with global fallback, PD-19) and exposes DayOutcome reason codes (PD-20); the render path projects them into the THREE distinct BOOK-06 states per 02-UI-SPEC/D-14 — calendar-unreachable (exact banner, role=\"status\", zero slots, 60 s htmx self-heal poll), fully-booked (neutral copy + nudge), rules-excluded (neutral copy + derivable reason from the closed enum, TM-P2-19) — never conflated; 178 tests (baseline 158 + 20)"
requirements_completed: [AVAIL-02, AVAIL-04, BOOK-06]
subsystem: availability-engine + public-render
tags: [rust, axum, askama, htmx, availability-engine, dst, bookie-states, fail-closed, tdd, wiremock]

requires:
  - phase: 02 (plan 02-01)
    provides: "migration 0001 availability_rules.event_type_id / date_overrides.event_type_id (NULL = global) — per-event hours need NO new migration; seed_event_types SELECT-then-INSERT idiom"
  - phase: 02 (plan 02-03)
    provides: "busy_read seam (BusyRead/CalendarHealth/ProviderError::variant_name); D-13 fail-closed render core (provider Err or Unreachable ⇒ zero slots all 14 days); SlotPageView fail-closed flag; render_slot as the single page-render seam"
  - phase: 02 (plan 02-04)
    provides: "CaldavProvider resilience (single-flight, ≥1 s request floor, persisted backoff_until/consecutive_failures gate, sticky free_busy_supported via models::set_free_busy_supported) — the 60 s self-heal poll rides behind these caps unchanged"

provides:
  - "bookie::availability::engine — SlotSpec gains 4 fields: { duration_min, slot_increment_min, buffer_before_min: u32, buffer_after_min: u32, min_notice_min: u32, booking_window_days: u32 } (0 = Phase 1 behavior at every construction site). NEW: pub enum RuleReason { BlockedDay, OutsideHours, MinNotice, BookingWindow } (closed — fixed UI copy only, TM-P2-19); pub enum DayOutcome { Slots(Vec<OpenSlot>), FullyBooked { candidates: usize }, RulesExcluded { reason: RuleReason } }; pub fn day_outcome(event_type: &SlotSpec, rules: &[WeeklyRule], overrides: &[DateOverride], busy: &[Interval], day: NaiveDate, zone: &Tz, now: DateTime<Utc>) -> DayOutcome — derivation order: BlockedDay → OutsideHours (no windows OR nothing fits duration) → BookingWindow (day > host_today + N, HOST zone) → MinNotice (utc_start >= now + notice) → FullyBooked (all visible candidates overlap buffer-expanded busy) → Slots. compute_slots is now a thin projection (non-Slots ⇒ empty Vec) — signature UNCHANGED. Module stays PURE (no axum/sqlx/reqwest imports; acceptance grep passes)."
  - "bookie::db::models — NEW: weekly_rules_for_event(exec, event_type_id) -> Result<Vec<WeeklyRuleRow>> (static SQL, .bind()). seed_event_types now ALSO seeds EventTypeDef.hours per event id (delete-then-insert WHERE event_type_id = ?, idempotent on re-run; global NULL rows untouched); INSERT branch returns last_insert_rowid(). weekly_rules/date_overrides_all UNCHANGED (still global-only, event_type_id IS NULL)."
  - "bookie::http::public — NEW: pub enum PageState { Ok, Unreachable } (+ is_unreachable()); pub enum OutcomeKind { Slots, FullyBooked, RulesExcluded, Unavailable }; pub struct DayStateView { outcome_kind: OutcomeKind, reason_copy: Option<&'static str>, title_hint: String } (+ is_fully_booked()/is_rules_excluded()). SlotPageView: calendar_unreachable: bool REPLACED by state: PageState + day_state: DayStateView (selected day). DayView gains state: DayStateView. SlotsPanelView gains state: PageState + day_state: DayStateView (propagation decision — see ## Decisions). render_slot loads event-scoped weekly hours first with global fallback (PD-19, same lookup shape as the submit path). EMPTY_HEADING_COPY/EMPTY_BODY_COPY constants removed (superseded by the three state blocks)."
  - "templates/slots_panel.html — three BOOK-06 state blocks: unreachable banner (exact UI-SPEC §1 copy, role=\"status\" — NOT alert, hx-get self + hx-trigger=\"every 60s\" self-heal poll, 'Try again' reload link), Fully booked (neutral heading + nudge 'Try another day on the strip, or a different event type.'), No availability ('{{day}}: {{reason}}' from the closed enum). Healthy grid markup byte-identical to Phase 1. templates/slot.html — strip gate now `{% if any_slots || state.is_unreachable() %}`; disabled chips carry title/aria-label reason hints. static/css/app.css — .notice rule (surface-2 + border + radius, token-based, light/dark safe; NOT error-red)."
  - "tests/common/mod.rs — FakeProvider { read: BusyRead, calls: AtomicUsize } with constructors healthy()/unreachable()/all_busy()/monday_busy() — canned BusyRead for router-level state tests; CalendarProvider impl counts calls."
---

# 02-05 SUMMARY — Honest Reasons: rules enforcement + the three BOOK-06 states (wave 5)

## What was built

**Task 1 — engine rule enforcement + DayOutcome reason codes + per-event hours (AVAIL-02, AVAIL-04).**

`src/availability/engine.rs` gained the four rule fields on `SlotSpec`
(additive — 0 = Phase 1 behavior at every construction site) and a new pure
pipeline:

- **PD-17 buffers**: `expand_busy` grows EVERY busy interval (calendar busy
  AND taken bookings — one host, one diary) by
  `[start − buffer_before, end + buffer_after]` before the overlap test.
  Zero-valued buffers make it the identity.
- **PD-18 notice + window**: candidates must satisfy
  `utc_start >= now + min_notice_min`; days beyond
  `host_today + booking_window_days` are excluded before candidates are even
  generated (`0 = unlimited`, Phase 1 behavior).
- **PD-20 `DayOutcome`**: `Slots(Vec<OpenSlot>)` /
  `FullyBooked { candidates }` / `RulesExcluded { reason: RuleReason }`
  with a CLOSED reason enum (`BlockedDay`, `OutsideHours`, `MinNotice`,
  `BookingWindow`). Derivation order is first-applicable-wins:
  BlockedDay → OutsideHours → BookingWindow → MinNotice → FullyBooked →
  Slots. `compute_slots` keeps its exact signature and is now a thin
  projection — every existing slot test passes untouched.
- **PD-19 per-event hours**: `models::seed_event_types` now seeds
  `EventTypeDef.hours` into `availability_rules` per event id (idempotent
  delete-then-insert; no migration needed — the `event_type_id` columns have
  existed since 0001). New `models::weekly_rules_for_event`; BOTH the render
  path and the booking-submit claim tx use scoped-then-global lookup, so
  display and submit can never diverge (PITFALLS 3).

`src/availability/rules.rs` + `src/config.rs` stale "inert until Phase 2"
docs removed; `config::parse_day_name` widened to `pub(crate)` for the
seeder. Engine purity invariant re-asserted (acceptance grep for
`use axum|sqlx|reqwest` in `src/availability/` returns nothing).

**Task 2 — the three distinct BOOK-06 no-slot states (BOOK-06, D-13/D-14).**

The render layer now derives state from provider health × `DayOutcome` —
never from string matching or slot-count heuristics (TM-P2-17):

- **State 1 — unreachable** (provider `Err` or `Unreachable`, layered ON TOP
  per D-13): zero slots page-wide, the whole panel is the exact UI-SPEC §1
  banner — "Calendar temporarily unavailable — no slots can be shown right
  now. Please try again shortly." — with `role="status"` (informative, NOT
  an alert, per UI-SPEC accessibility), a plain "Try again" reload link, and
  an `hx-trigger="every 60s"` self-heal poll that re-fetches the fragment so
  the page recovers when the calendar returns. The poll ships behind 02-04's
  backoff/single-flight/request-floor caps — TM-P2-18 test-asserted: 3
  sequential fragment fetches during an outage with expired cache produce
  ≤ 1 provider hit.
- **State 2 — fully booked** (reachable, candidates existed, all overlap
  busy): neutral "Fully booked" heading + nudge "Try another day on the
  strip, or a different event type."
- **State 3 — rules-excluded**: neutral "No availability" + the day label +
  the derivable reason ("Day blocked" / "Outside your available hours" /
  "Booked out of advance window" / "Outside the booking window") — fixed
  `&'static str` copy mapped from the closed `RuleReason` enum in Rust; no
  free text from config or provider can ever reach a banner (TM-P2-19).
- **Day strip**: the gate became `{% if any_slots || state.is_unreachable()
  %}` (the strip renders in the unreachable state with all chips disabled);
  disabled chips carry `title`/`aria-label` reason hints where derivable
  (UI-SPEC day-strip semantics).
- `SlotPageView.calendar_unreachable: bool` was REPLACED by
  `state: PageState` + `day_state: DayStateView` (selected day);
  `SlotsPanelView` gained both fields (see ## Decisions). `.notice` CSS
  added — informative surface-2 card, token-based, light/dark safe, NOT
  error-red (state conveyed by text, never color alone).

Healthy-with-slots rendering is byte-identical to Phase 1 (additive blocks
only) — locked by `healthy_day_output_unchanged_vs_phase1`.

## Test names

`tests/rules_engine.rs` (NEW, 12 — TDD, RED = 12 compile errors against the
not-yet-written API): `buffer_before_after_expand_busy_rejects_adjacent_slots`,
`buffer_zero_is_phase1_behavior`, `min_notice_pushes_first_bookable_slot`,
`min_notice_zero_unchanged`, `booking_window_days_zero_unlimited`,
`booking_window_days_three_blocks_day_four`, `per_event_hours_precedence`,
`blocked_override_day_outcome_is_rules_excluded_blocked`,
`custom_override_replaces_day_hours`,
`day_outcome_fully_booked_when_candidates_all_overlap_busy`,
`day_outcome_slots_when_open`, `dst_gap_exclusion_still_applies_with_rules`.

`tests/book06_states.rs` (NEW, 8 — TDD, RED captured against the
pre-implementation code (`git checkout e8311ba -- src/http/public.rs
templates/ static/css/app.css`): 7/8 FAILED on the expected assertions
("the exact UI-SPEC §1 banner copy must render",
`frag.contains("role=\"status\"")`, missing `Fully booked` / `No
availability` blocks), the 8th — `healthy_day_output_unchanged_vs_phase1` —
passed pre-implementation by design (it locks Phase 1 behavior):
`unreachable_state_renders_exactly_zero_slots_and_status_banner`,
`reachable_busy_day_never_shows_unreachable_banner`,
`fully_booked_neutral_copy`, `rules_excluded_day_shows_reason_copy` (all
four reasons), `day_strip_title_hints_present`,
`self_heal_poll_fires_on_unreachable_fragment`,
`poll_under_outage_stays_within_provider_caps` (real CaldavProvider +
wiremock, free-busy pinned off via `models::set_free_busy_supported`, ≤ 1
HTTP hit over 3 fetches), `healthy_day_output_unchanged_vs_phase1`.

Suite delta: **158 → 178 passed / 0 failed / 0 ignored** (+20). Full gate:
`cargo fmt` exit 0, `cargo clippy --all-targets -- -D warnings` exit 0,
`cargo test` exit 0 (16 binaries).

## Deviations

Out-of-plan files touched (all forced by the plan's own acceptance criteria):

- `src/config.rs` — `parse_day_name` widened to `pub(crate)` (the seeder
  reuses the validated weekday parser); two stale "inert until Phase 2"
  comments updated. No config surface change (AVAIL-03 untouched).
- `static/css/app.css` — `.notice` banner rule (the plan lists templates +
  public.rs but the UI-SPEC banner needs an informative, non-red surface;
  token-based, no new palette).
- `tests/caldav_busy_read.rs` — the two `"No times left"` assertions updated
  to the 02-05 copy (unreachable banner / `Fully booked`); both sites' own
  comments anticipated this ("banners land in 02-05, D-14"). Harness
  behavior untouched.
- `tests/rrule_expansion.rs` — the engine-parity `SlotSpec` literal gained
  the 4 new fields (a 5th construction site the plan's green-state note did
  not list; 0-valued, Phase 1 behavior preserved).
- The task prompt's generalized file list (`src/availability/tz.rs`,
  `tests/slots_3state.rs`, `tests/fixtures/booking_fixtures.rs`) was NOT
  followed — the plan's own `files_modified` frontmatter governs
  (`templates/slots_panel.html`, `tests/book06_states.rs`,
  `tests/common/mod.rs`, `src/booking/service.rs`, `src/db/models.rs`,
  `tests/time_model.rs` are in-plan); `tz.rs` needed no change (DST logic
  untouched), and the two extra test files were never created.

No pre-existing flukes found; no test deleted; `docs/` and
`config.example.toml` untouched (02-06's lane).

## Decisions

- **SlotsPanelView flag propagation (the seam 02-03 left open): PROPAGATE.**
  `SlotsPanelView` now carries `state: PageState` + `day_state: DayStateView`.
  Rationale: the 60 s self-heal poll swaps the `/slots` FRAGMENT itself — if
  the fragment could not distinguish unreachable, a poll during an outage
  would swap the banner away for a generic empty state, and the recovery
  swap could not remove it. The flag is a per-render fact of `render_slot`,
  so both construction sites (`slots_fragment`, the 409 OOB re-render) copy
  it through. `SlotPageView.calendar_unreachable: bool` was replaced (not
  supplemented) by `state: PageState` — the enum is a strict superset and
  the render path sets exactly one source of truth.
- **No migration for per-event hours.** `availability_rules.event_type_id`
  and `date_overrides.event_type_id` exist since migration 0001 (NULL =
  global); PD-19 only needed seeder + query changes.
- **Reason copy lives in Rust, rendered as fixed strings.** `RuleReason` →
  `&'static str` mapping in `public.rs::reason_copy`; templates only print
  it. Free text from config/provider can never reach a banner (TM-P2-19),
  and askama auto-escaping stays on.
- **The self-heal poll lives on the banner element itself**
  (`hx-trigger="every 60s"` on the `role="status"` div) — it survives every
  fragment swap and simply stops rendering (and stops polling) once the
  calendar recovers and a healthy fragment replaces it.
- **`booking_window_days` boundary is inclusive** (`day > today + N`
  excluded): `N = 3` books today..today+3. Tested at the boundary.

## Lessons

- The inline lint tool's `E0670 async fn in Rust 2015` errors are FALSE
  POSITIVES again (it parses without `--edition 2024`) — `cargo` is the
  source of truth; every patch result here carried them and cargo compiled
  clean.
- The patch tool's fuzzy/context_aware strategy silently rewrote a
  `.bind(et.video_url_template...)` line (added a stray `&`) in
  `models.rs` while matching a non-unique `.bind(id)` anchor — ALWAYS
  `git diff` a large edited file before committing; use longer anchors when
  a short one matches twice.
- Bare `contains("Fully booked")` assertions are ambiguous once day-strip
  chips carry `title` hints with the same phrase — assert panel-specific
  markup (the `<h2>` heading or the nudge sentence) instead.
- The 14-day strip starting on a Monday contains TWO weekends (4 disabled
  days), not one — first-draft test math assumed 2.
- `cargo fmt` reflows long lines (the banner assertion in
  `caldav_busy_read.rs` got wrapped) — re-check patch anchors after fmt, and
  run fmt before staging.