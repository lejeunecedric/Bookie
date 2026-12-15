---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 04
one_liner: "Expansion hardened + provider made resilient: PURE src/calendar/rrule.rs (no I/O) owns the §1.4 pipeline — EXDATE value-form matrix (DATE matches by calendar day, UTC/floating/TZID each remove the right occurrence), RECURRENCE-ID/RDATE override merge (RANGE=THISANDFUTURE), occurrence cap 1000 fail-closed (limited ⇒ whole-window busy), DST fixture matrix (Paris/US spring+fall, Kolkata half-hour, UTC-busy vs local-wall-clock-grid agreement); single-flight dedup per (connection, window) so N concurrent pageviews fire ≤1 REPORT (PD-16); ≥1 s per-connection request floor + Retry-After honored + jittered exponential backoff PERSISTED in backoff_until/consecutive_failures (migration-0005 columns, now consumed) so a restart neither re-ramps nor resets (PD-14); free-busy opportunistic fast path with sticky free_busy_supported capability flag + hand-parsed VFREEBUSY — 4xx/5xx sticks flag 0 and falls back to calendar-query, absence NEVER produces Unreachable (PD-15); 158 tests (baseline 132 + 26)"
requirements_completed: [CAL-02, CAL-03]
subsystem: calendar-provider
tags: [rust, caldav, rrule, dst, exdate, single-flight, backoff, free-busy, wiremock, fail-closed, tdd]

requires:
  - phase: 02 (plan 02-01)
    provides: "migrations/0005 columns free_busy_supported INTEGER / backoff_until TEXT / consecutive_failures INTEGER (consumed here, no new migration); Store::connect (0600)"
  - phase: 02 (plan 02-02)
    provides: "calendar::ssrf::pinned_client (request-time resolve-then-pin, Policy::none); SecretString"
  - phase: 02 (plan 02-03)
    provides: "CaldavProvider::new(Arc<Store>, Arc<RuntimeConfig>) + busy_read seam (BusyRead/CalendarHealth/ProviderError::variant_name); cache::{BUSY_CACHE_TTL_SECS=300, format_instant, upsert_busy, cached_busy, has_any_fresh_cache}; models::set_connection_status + BusyCalendarRow + busy_calendars; health aggregation (≥1 failure + no fresh cache ⇒ Unreachable dominates, D-13); boot_provider swap"

provides:
  - "bookie::calendar::rrule — NEW PURE module (no axum/sqlx/reqwest/tokio::net imports; engine-purity invariant): pub fn expand_calendar_data(ics: &str, window: (DateTime<Utc>, DateTime<Utc>), host_zone: &Tz, cap: u32) -> ExpansionOutcome { pub intervals: Vec<Interval>, pub failed_events: usize } — deterministic, machine-zone-independent; pub const MAX_OCCURRENCES: u32 = 1000; merge_intervals is pub(crate). Pipeline: parse → drop CANCELLED/TRANSPARENT → group by UID → masters expand DTSTART-anchored (calendar-tz) → limited ⇒ whole-window busy (PD-13) → RECURRENCE-ID overrides replace the matching occurrence (RANGE=THISANDFUTURE read from the raw property param; unmatched override ADDED) → RDATE adds → Bookie's own EXDATE removal in ALL value forms (rrule 0.14 warns-and-ignores VALUE=DATE and matches exdates by exact instant, so DATE-form-on-DATE-TIME-series matches by calendar day HERE) → DURATION-instead-of-DTEND → all-day VALUE=DATE blocks full host-zone days (PD-11) → unknown TZID/parse failure ⇒ whole-window busy + failed_events += 1 → window re-filter → UTC → merge. failed_events > 0 never changes read health by itself (fail-closed is per-event)."
  - "bookie::db::models — NEW: ConnectionResilience { pub backoff_until: Option<String>, pub consecutive_failures: i64, pub free_busy_supported: Option<bool> } (FromRow); connection_resilience(pool, id) -> Result<Option<ConnectionResilience>>; set_connection_backoff(pool, id, backoff_until: Option<&str>, consecutive_failures: i64) -> Result<()> (one static statement; None clears); set_free_busy_supported(pool, id, supported: Option<bool>) -> Result<()> (sticky tri-state). set_connection_status/BusyCalendarRow/busy_calendars UNCHANGED from 02-03."
  - "bookie::calendar::caldav — CaldavProvider behavior hardened (signatures of the CalendarProvider impl and CaldavProvider::new UNCHANGED): (1) PD-16 single-flight — flights: Mutex<HashMap<(i64, (String, String)), Arc<OnceCell<ConnectionRefresh>>>> keyed per (connection, cache-window); the first caller runs the refresh (cache check → fetch → expansion → cache upsert → status+backoff persistence), concurrent callers await the shared result; N concurrent pageviews fire ≤1 REPORT. (2) PD-14 — per-connection ≥1 s request floor (in-memory, per boot, slot-reserved so concurrent callers queue); on 429/5xx Retry-After is parsed (delta-seconds capped at 5 min, or HTTP-date clamped ≥0) and overrides the computed delay, else min(5 min, 2 s · 2^consecutive) with full jitter (rand 0.10 random_range), floored at 1 s; backoff_until + consecutive_failures persisted — while now < backoff_until the provider is skipped entirely (fresh cache or fail closed D-13), last_error stays set, counter untouched; after 5 consecutive failures of ANY kind (incl. ambiguous 403 — never special-cased) the stop holds until the window expires. (3) PD-15 — free-busy fast path: flag NULL ⇒ probe once (free-busy-query REPORT, hand-parsed VFREEBUSY — no crate dependency); Trusted ⇒ serve + persist flag 1; 4xx/5xx or structurally-malformed body ⇒ persist flag 0 (sticky, never re-probed) + calendar-query fallback; valid periods merely outside the window are a legitimate free answer (Trusted-empty), NOT malformation; transport error keeps the flag and still falls back. Fast-path absence NEVER produces Unreachable (research §1.3). (4) Health aggregation + fail-closed render contract UNCHANGED from 02-03 (SlotPageView.calendar_unreachable semantics intact for 02-05)."
---

# 02-04 SUMMARY — Expansion hardening + provider resilience (wave 4)

## What was built

**Task 1 — pure rrule module: EXDATE value-form matrix, RECURRENCE-ID/RDATE merge, caps, DST matrix (CAL-02).**

New `src/calendar/rrule.rs` (~720 lines, PURE — the acceptance grep for
`use axum|sqlx|reqwest|tokio::net` returns nothing): the §1.4 expansion
pipeline moved out of `caldav.rs` and hardened. The signature is exactly the
plan's: `expand_calendar_data(ics, window, host_zone, cap) ->
ExpansionOutcome { intervals, failed_events }`.

Key design point: **rrule 0.14 does NOT own EXDATE semantics.** Its parser
warns-and-ignores `VALUE=DATE`, its exdate set matches by exact instant
(`BTreeSet<i64>`), and a floating EXDATE resolves against the *machine*
zone. Bookie's module therefore removes exclusions itself over the expanded
`res.dates`, covering all four value forms — DATE (`20261214`, matches by
calendar day on a DATE-TIME series per RFC 5545), DATE-TIME UTC, floating,
TZID-qualified — deterministically, independent of the machine zone.
RECURRENCE-ID overrides merge by UID-grouped replacement (Bookie's own
merge; rrule does not merge overrides), with `RANGE=THISANDFUTURE` read from
the raw property parameter; an override with no matching master instance is
ADDED (conservative — real busy time is never dropped). The occurrence cap
(1000, `RRuleSet::all(limit)`, `all_unchecked` forbidden) fails closed:
`limited ⇒ whole-window busy` (PD-13). Unknown TZID / parse failure ⇒
whole-window busy + `failed_events += 1` (PD-12). All-day `VALUE=DATE`
blocks full host-zone days (PD-11). `caldav.rs` delegates per blob and logs
`failed_events` — no new health semantics.

17 ICS fixtures under `tests/fixtures/caldav/` (Cal.com #30195 shape: weekly
Tuesday over a Monday range ⇒ no phantom; four EXDATE forms; override +
THISANDFUTURE; RDATE; DURATION-no-DTEND; all-day; CANCELLED/TRANSPARENT;
`FREQ=SECONDLY;COUNT=100000` pathological cap; unknown TZID; Paris
spring-forward gap + fall-back ambiguity; US spring + fall; Kolkata
half-hour; a 1000-occurrence agreement series; two VFREEBUSY bodies for
Task 2).

**Task 2 — provider resilience: single-flight, request floor, persisted backoff, free-busy fast path (CAL-03).**

`caldav.rs` grew the resilience layer (plan PD-14/PD-15/PD-16; the three
migration-0005 columns are now consumed — no new migration):

- **PD-16 single-flight** — `flights: Mutex<HashMap<(connection, window),
  Arc<OnceCell<ConnectionRefresh>>>>`; first caller performs the whole
  refresh (cache → fetch → expand → upsert → persist), concurrent callers
  await the shared result, flight retired idempotently (`Arc::ptr_eq`
  guard). 10 concurrent `busy_read` calls ⇒ exactly 1 REPORT (test-asserted
  on a multi-thread runtime).
- **PD-14 backoff** — per-connection ≥1 s request floor (slot-reserved so
  concurrent callers queue); `Retry-After` honored on 429/5xx (delta-seconds
  capped at 5 min, HTTP-date clamped ≥0) overriding the computed
  `min(5 min, 2 s · 2^consecutive)` with full jitter (rand 0.10
  `random_range`), floored at 1 s; `backoff_until` + `consecutive_failures`
  persisted via new models fns — while the window is active the provider is
  skipped entirely (fresh cache or fail closed D-13), `last_error` stays
  set, counter untouched; a restart neither re-ramps nor resets (test-
  asserted across a real store reopen). 5 consecutive failures of any kind
  (incl. iCloud-style ambiguous 403 — never special-cased as auth-revoked)
  halt calls until the window expires.
- **PD-15 free-busy fast path** — flag NULL ⇒ probe once (free-busy-query
  REPORT; VFREEBUSY hand-parsed ~30 lines, strict 16-char UTC instants,
  `PT...` duration ends, clamped to the window, line-unfolded); Trusted ⇒
  serve + persist flag 1; 4xx/5xx or structurally-malformed body ⇒ persist
  flag 0 (sticky — never re-probed) + calendar-query fallback; valid
  periods merely outside the window are a legitimate free answer, not
  malformation; transport error keeps the flag and still falls back.
  Fast-path absence NEVER produces Unreachable (research §1.3).
- `models.rs` gained `ConnectionResilience` + `connection_resilience` +
  `set_connection_backoff` + `set_free_busy_supported` (one static
  statement each, TM-P1-03 compliant).

## Test names (26 new; baseline 132 → 158 passed / 0 failed / 0 ignored)

`tests/rrule_expansion.rs` (18):
calcom_30195_shape_tuesday_event_monday_range_no_phantom;
tuesday_range_yields_exact_occurrence;
exdate_date_form_utc_form_floating_form_tzid_form_each_remove_right_occurrence;
exdate_date_form_on_datetime_series_matches_calendar_day;
recurrence_id_override_replaces_occurrence;
recurrence_id_thisandfuture_semantics;
rdate_adds_occurrence;
duration_without_dtend_end_is_start_plus_duration;
all_day_blocks_full_host_zone_day;
pathological_secondly_series_capped_and_fails_closed_window_busy;
unknown_tzid_fails_closed;
cancelled_and_transparent_never_block;
europe_paris_spring_forward_gap_busy_anchored_0230_no_phantom_slot;
europe_paris_fall_back_ambiguous_excludes_right_instant;
america_new_york_transitions_second_hemisphere;
asia_kolkata_half_hour_offset_no_off_by_30;
dst_agreement_utc_busy_equals_local_wall_clock_grid;
rrule_module_is_pure_no_io_imports.

`tests/caldav_resilience.rs` (8):
concurrent_pageviews_fire_single_report;
request_floor_enforced;
retry_after_honored;
backoff_persisted_across_restart;
five_failures_stop_and_surface_last_error;
freebusy_200_uses_fast_path_then_cached_flag;
freebusy_400_marks_unsupported_and_falls_back_to_calendar_query;
vfreebusy_malformed_falls_back_not_trusted.

Acceptance source assertions verified:
`grep -n "backoff_until\|consecutive_failures" src/calendar/caldav.rs src/db/models.rs`
shows read+write paths for both persisted fields;
`grep -n "free_busy_supported" src/db/models.rs` shows the capability
persistence. `cargo test --test caldav_busy_read` (02-03) still green —
fast-path absence does not change fail-closed outcomes.

TDD evidence — Task 1 RED: `error[E0432]: unresolved import
'bookie::calendar::rrule'` (exit 101) before the module existed; GREEN:
18/18. Task 2 RED: 11 compile errors (`E0425` ×4 for the missing models
API — `connection_resilience`, `set_connection_backoff`,
`set_free_busy_supported`, `ConnectionResilience` — plus wiremock
`insert_header` arity/type mismatches) before implementation; GREEN: 8/8.

## Deviations

- **Out-of-plan file touched: `src/db/models.rs`** — not in the plan's
  `files_modified` list, but the plan's Task 2 action text explicitly
  requires it ("persist `backoff_until` … + `consecutive_failures` … via
  models (extend `set_connection_status` or add `set_connection_backoff`)").
  The plan's `files_modified` also lists `src/calendar/cache.rs`, which
  needed NO change (the existing cache API carried both tasks).
- **Gate-fix commit `135c6df`** — Task 1 was committed after its targeted
  tests (per the commit protocol) but BEFORE any clippy run; the gate's
  `cargo clippy --all-targets -- -D warnings` then surfaced 11 mechanical
  errors (type_complexity → `FlightMap` alias; too_many_arguments →
  `#[allow]` per the existing `insert_booking` convention; collapsible ifs
  → let-chains; manual clamp; for_kv_map → `.values()`; useless
  `.into_iter()` ×2; question_mark → `?`; one unused `TimeZone` import in
  the Task 1 test file). All fixed in a separate chore commit; no behavior
  change (full suite re-verified green after).
- **US fall-back test expectation corrected, not the code** —
  `america_new_york_transitions_second_hemisphere` first failed
  (expected `2027-11-07T06:30:00Z`, got `07:30:00Z`). Root cause: the US
  fall-back repeats the **01:00–01:59 local hour** (EDT→EST at 02:00), so a
  02:30 series is UNAMBIGUOUS on the transition day (already EST = 07:30Z);
  the EU 02:00–02:59 repeat window (the ambiguous case) is pinned by the
  Paris fall test. The implementation was right; the expectation was
  patched with an explanatory comment.
- **VFREEBUSY trust refinement discovered by the fast-path test** — the
  first implementation treated "FREEBUSY entries present, zero trusted
  intervals" as Untrusted, which misfired when a valid VFREEBUSY's periods
  all fell OUTSIDE the requested window (a legitimate free answer). Fixed:
  only ALL-structurally-malformed input is Untrusted; valid-but-outside
  periods are Trusted-empty. Both readings satisfy the plan's
  `vfreebusy_malformed_falls_back_not_trusted`; the refinement is what
  makes `freebusy_200_uses_fast_path_then_cached_flag` correct for window 2.
- No pre-existing flake observed; no sibling fixture broke (all 02-03
  acceptance tests pass unchanged).

## Decisions

- **The pure module owns EXDATE removal, not rrule** — rrule 0.14's parser
  warns-and-ignores `VALUE=DATE`, its exdates match by exact instant, and
  floating EXDATE resolves against the machine zone. RFC 5545 semantics
  (DATE-form EXDATE on a DATE-TIME series matches by calendar day) are
  implemented as an explicit removal pass over `res.dates` in
  `src/calendar/rrule.rs` — deterministic and machine-zone-independent.
- **`limited` is tripped by exact-count series** (`collect_with_error`:
  `usize::from(limit) == list.len()`), so a legitimate series with exactly
  `cap` occurrences fails closed to whole-window busy. Accepted per PD-13
  ("a missing event is time that looks free" — the reverse error is the
  dangerous one). `all_unchecked()` is forbidden (SECURITY.md).
- **Jitter floor at 1 s** — PD-14's "full jitter" window is floored at 1 s
  so a persisted backoff is always observable and never shorter than the
  request floor; the Retry-After path is exact (no jitter) and capped at
  the same 5 min as the computed delay.
- **Free-busy flag sticks to 0 on 4xx/5xx even when already 1** — the plan
  says "4xx/5xx ⇒ flag 0 (sticky)"; applied uniformly, including a
  previously-supported connection that starts rejecting (server policy
  change), so a broken fast path can never resurrect.
- **US vs EU DST ambiguity windows differ** — US falls back at 02:00
  repeating the 01:00–01:59 local hour; Europe/Paris falls back at 03:00
  repeating the 02:00–02:59 local hour. Spring-forward gap occurrences
  shift to the first valid post-transition time preserving the instant.
  Locked by the Paris/US/Kolkata fixtures + the agreement test.
- **Single-flight retire is idempotent** — the flight entry is removed
  only by a caller whose `Arc` still matches the map entry (`ptr_eq`), so
  late waiters can never delete a newer flight.
- **Backoff gate writes nothing** — while `now < backoff_until`, no status
  write and no counter change: `last_error` stays set for the dashboard and
  the counter is not inflated by gated (non-)attempts.

## Lessons

- **rrule 0.14's exdate handling is exact-instant only** — DATE-form EXDATE
  on a DATE-TIME series is silently NOT removed by the crate; any RFC 5545
  exclusion semantics must be a caller-side removal pass. Its
  `collect_with_error` also trips `limited` when the series length EQUALS
  the cap, not only when truncated.
- **US and EU DST transitions repeat DIFFERENT local hours** — writing DST
  fixtures from a single mental model produced one wrong expectation
  (06:30Z vs 07:30Z for NY 02:30 on transition day). Check which local
  hour each zone repeats before asserting ambiguity behavior.
- **wiremock 0.6 `ResponseTemplate::insert_header` takes `(key, value)` as
  two arguments**, not a tuple.
- **rand 0.10 moved `random_range`** — it is a free function
  (`rand::random_range`) / `RngExt` method; the 0.8-era
  `rng.gen_range` does not exist and `use rand::Rng` does not bring the
  method into scope on `ThreadRng`.
- **Run clippy per task, not only at the gate** — Task 1's commit passed
  tests but was the first clippy exposure for the new module; 11 mechanical
  errors surfaced at the gate and needed a follow-up commit.
- **The inline lint tool's E0670 "async fn in Rust 2015" and
  "let chains … 2024 or later" errors are false positives** (it parses
  without `--edition 2024`); `cargo test`/`cargo clippy` are the source of
  truth, per the 02-03 note.
- **`cargo fmt` reflows code between patches** — re-verify patch anchors
  after running fmt (one collapsible-if patch missed its anchor because
  fmt had re-wrapped the anchor line).
- **A working fast path must be tested for the *second* window too** — the
  VFREEBUSY trust bug only appeared when the same fixture body was served
  for a disjoint window (valid periods, all outside ⇒ legitimate free, not
  malformation).